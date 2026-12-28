//! Textures for library thumbnails, full-size previews and web images (model previews, the
//! cloud gallery). Decoding and downloading happen on worker threads; the newest request is
//! served first (what the user scrolled to), and the least recently used textures are dropped.
//! Downloads have workers of their own: a file server that hangs must not keep the pictures on
//! this computer from showing. A web image that failed is asked for again after a while.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use egui::{ColorImage, TextureHandle, TextureOptions};
use superimage_api::Api;
use superimage_core::ImageId;
use superimage_library::{DiskCache, Library, Rgba, decode_rgba};

/// Decoding threads.
const WORKERS: usize = 4;
/// Downloading threads.
const FETCHERS: usize = 6;
/// The waits before a web image that failed is tried again while it is on show; the last one
/// repeats.
const RETRY_AFTER: [Duration; 3] = [Duration::from_secs(20), Duration::from_secs(60), Duration::from_secs(300)];
/// Textures kept before the least recently used are dropped.
const CAPACITY: usize = 500;
/// Texture memory kept (RGBA bytes): a full-size preview is 16 MB, a thumbnail ~0.6 MB, so a
/// count alone could hold gigabytes of previews.
const BUDGET_BYTES: usize = 256 * 1024 * 1024;
/// Requests waiting for a decoder. Scrolling fast past thousands of pictures asks for each one
/// it passes; the oldest of those are not on screen any more and are dropped (asked again if
/// they come back into view).
const MAX_PENDING: usize = 192;
/// Longest side of a full-size preview texture.
const FULL_SIDE: u32 = 2048;
/// The sizes library thumbnails are held at. The smallest that covers the largest tile on screen
/// is used: hundreds of small tiles do not need hundreds of large textures.
const THUMB_SIDES: [u32; 6] = [128, 256, 384, 512, 768, 1024];
/// Longest side of a web image texture (cards, cloud gallery).
const WEB_SIDE: u32 = 640;
/// Largest web image downloaded.
const WEB_MAX_BYTES: u64 = 25 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ImageKey {
    Thumb(ImageId),
    Full(ImageId),
    /// A tiny, blurred copy of a library picture: the large view's backdrop.
    Backdrop(ImageId),
    Web(u64),
    /// A web image decoded at full preview size (the large view of a cloud picture).
    WebFull(u64),
    /// The blurred backdrop of a web image.
    WebBackdrop(u64),
}

enum Slot {
    Loading,
    /// The texture, and the side it was decoded for.
    Ready(TextureHandle, u32),
    Failed,
}

/// What a worker says about a request.
enum Outcome {
    Loaded(ColorImage),
    Failed(String),
    /// Given up unserved, for newer ones (asked again if it comes back into view).
    Dropped,
}

/// A request's key and side, and what became of it.
type Results = Sender<(ImageKey, u32, Outcome)>;
type SharedQueue = Arc<(Mutex<Queue>, Condvar)>;

struct Request {
    key: ImageKey,
    url: Option<String>,
    /// For a thumbnail: how large it is shown at most.
    side: u32,
}

#[derive(Default)]
struct Queue {
    stack: Vec<Request>,
    stop: bool,
}

pub struct ImageCache {
    slots: HashMap<ImageKey, Slot>,
    /// RGBA bytes of the ready textures.
    bytes: usize,
    recent: VecDeque<ImageKey>,
    /// The frame each key was asked for last: what is on screen is not dropped, or it would be
    /// decoded again and again.
    used: HashMap<ImageKey, u64>,
    frame: u64,
    /// The side thumbnails are decoded for now, and the largest asked for in this frame.
    thumb_side: u32,
    asked_side: u32,
    /// Thumbnails that are shown but too small by now: a larger one is on its way.
    refining: HashSet<ImageKey>,
    /// Web images that failed: when to try again, and how often that was tried.
    retries: HashMap<ImageKey, (Instant, usize)>,
    queue: SharedQueue,
    /// Web images that are not in the cache on disk.
    downloads: SharedQueue,
    results: Receiver<(ImageKey, u32, Outcome)>,
}

impl ImageCache {
    pub fn new(library: Arc<Library>, api: Arc<dyn Api>, cache_dir: PathBuf, ctx: egui::Context) -> Self {
        let (queue, downloads) = (SharedQueue::default(), SharedQueue::default());
        let (sender, results) = channel();
        // The cache of web images is capped by its size on disk (Settings → Library).
        let cache = DiskCache::at(&cache_dir);
        for index in 0..WORKERS + FETCHERS {
            let worker = Worker {
                library: library.clone(),
                api: api.clone(),
                cache: cache.clone(),
                downloads: downloads.clone(),
                fetches: index >= WORKERS,
                sender: sender.clone(),
                ctx: ctx.clone(),
            };
            let queue = if worker.fetches { downloads.clone() } else { queue.clone() };
            let _ = std::thread::Builder::new().name(format!("superimage-images-{index}")).spawn(move || worker.run(&queue));
        }
        Self {
            slots: HashMap::new(),
            bytes: 0,
            recent: VecDeque::new(),
            used: HashMap::new(),
            frame: 0,
            thumb_side: THUMB_SIDES[2],
            asked_side: 0,
            refining: HashSet::new(),
            retries: HashMap::new(),
            queue,
            downloads,
            results,
        }
    }

    /// Thumbnails are drawn up to `side` pixels large in this frame.
    pub fn show_thumbs_at(&mut self, side: f32) {
        let fitting = THUMB_SIDES.into_iter().find(|step| *step as f32 >= side).unwrap_or(THUMB_SIDES[THUMB_SIDES.len() - 1]);
        self.asked_side = self.asked_side.max(fitting);
    }

    /// The texture, if loaded; otherwise asks for it and returns `None` for now.
    pub fn get(&mut self, key: ImageKey) -> Option<TextureHandle> {
        self.touch(key);
        match self.slots.get(&key) {
            Some(Slot::Ready(texture, side)) => {
                let texture = texture.clone();
                // The tiles have grown: this one stays until the larger one is there.
                if matches!(key, ImageKey::Thumb(_)) && *side < self.thumb_side && self.refining.insert(key) {
                    self.send(Request { key, url: None, side: self.thumb_side });
                }
                Some(texture)
            }
            Some(Slot::Loading | Slot::Failed) => None,
            None => {
                self.request(key, None);
                None
            }
        }
    }

    pub fn thumb(&mut self, id: ImageId) -> Option<TextureHandle> {
        self.get(ImageKey::Thumb(id))
    }

    /// The full-size preview, falling back to the thumbnail while it loads.
    pub fn full(&mut self, id: ImageId) -> Option<TextureHandle> {
        self.get(ImageKey::Full(id)).or_else(|| self.get(ImageKey::Thumb(id)))
    }

    /// A web image by URL.
    pub fn web(&mut self, url: &str) -> Option<TextureHandle> {
        self.web_keyed(url, ImageKey::Web)
    }

    /// The blurred backdrop of a library picture (the large view's background).
    pub fn backdrop(&mut self, id: ImageId) -> Option<TextureHandle> {
        self.get(ImageKey::Backdrop(id))
    }

    /// A web image at full preview size, falling back to the card-sized one while it loads.
    pub fn web_full(&mut self, url: &str) -> Option<TextureHandle> {
        self.web_keyed(url, ImageKey::WebFull).or_else(|| self.web(url))
    }

    /// The blurred backdrop of a web image.
    pub fn web_backdrop(&mut self, url: &str) -> Option<TextureHandle> {
        self.web_keyed(url, ImageKey::WebBackdrop)
    }

    fn web_keyed(&mut self, url: &str, key: fn(u64) -> ImageKey) -> Option<TextureHandle> {
        if !url.starts_with("https://") {
            return None;
        }
        let key = key(hash(url));
        self.touch(key);
        let due = self.retries.get(&key).is_none_or(|(at, _)| Instant::now() >= *at);
        match self.slots.get(&key) {
            Some(Slot::Ready(texture, _)) => Some(texture.clone()),
            Some(Slot::Loading) => None,
            Some(Slot::Failed) if !due => None,
            Some(Slot::Failed) | None => {
                self.request(key, Some(url.to_owned()));
                None
            }
        }
    }

    /// Whether a web image is not to be had (for now: a failed one is tried again later).
    pub fn web_failed(&self, url: &str) -> bool {
        !url.starts_with("https://") || self.failed(ImageKey::Web(hash(url)))
    }

    /// Whether loading this key failed (shown as a placeholder; a library picture is not tried
    /// again until something about it changes).
    pub fn failed(&self, key: ImageKey) -> bool {
        matches!(self.slots.get(&key), Some(Slot::Failed))
    }

    /// Forgets an image (after an edit or delete) so it is loaded again when shown.
    pub fn forget(&mut self, id: ImageId) {
        self.remove(&ImageKey::Thumb(id));
        self.remove(&ImageKey::Full(id));
        self.remove(&ImageKey::Backdrop(id));
    }

    /// Texture memory held now (RGBA bytes), for tests and the frame statistics.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    fn remove(&mut self, key: &ImageKey) {
        if let Some(Slot::Ready(texture, _)) = self.slots.remove(key) {
            self.bytes = self.bytes.saturating_sub(texture_bytes(&texture));
        }
    }

    /// Takes finished decodes and turns them into textures. Call once per frame.
    pub fn pump(&mut self, ctx: &egui::Context) {
        self.frame += 1;
        if self.asked_side > 0 {
            self.thumb_side = std::mem::take(&mut self.asked_side);
        }
        while let Ok((key, side, outcome)) = self.results.try_recv() {
            let refined = self.refining.remove(&key);
            let slot = match outcome {
                Outcome::Dropped => {
                    self.given_up(key);
                    continue;
                }
                // The smaller one is still good.
                Outcome::Failed(error) if refined && matches!(self.slots.get(&key), Some(Slot::Ready(..))) => {
                    log::debug!("image {key:?}: no larger one: {error}");
                    continue;
                }
                Outcome::Loaded(image) => {
                    self.retries.remove(&key);
                    let texture = ctx.load_texture(format!("{key:?}"), image, TextureOptions::LINEAR);
                    self.bytes += texture_bytes(&texture);
                    Slot::Ready(texture, side)
                }
                Outcome::Failed(error) => {
                    log::debug!("image {key:?} failed: {error}");
                    if matches!(key, ImageKey::Web(_) | ImageKey::WebFull(_) | ImageKey::WebBackdrop(_)) {
                        let tries = self.retries.get(&key).map_or(0, |(_, tries)| *tries);
                        let wait = RETRY_AFTER[tries.min(RETRY_AFTER.len() - 1)];
                        self.retries.insert(key, (Instant::now() + wait, tries + 1));
                        // An idle window looks again then.
                        ctx.request_repaint_after(wait + Duration::from_millis(50));
                    }
                    Slot::Failed
                }
            };
            self.remove(&key);
            self.slots.insert(key, slot);
        }
        // The least recently shown go first, but never what the last frame drew.
        while self.slots.len() > CAPACITY || self.bytes > BUDGET_BYTES {
            let Some(oldest) = self.recent.front().copied() else { break };
            if self.used.get(&oldest).is_some_and(|used| used + 1 >= self.frame) {
                break;
            }
            self.recent.pop_front();
            self.used.remove(&oldest);
            if !matches!(self.slots.get(&oldest), Some(Slot::Loading)) {
                self.remove(&oldest);
            }
        }
    }

    fn touch(&mut self, key: ImageKey) {
        self.used.insert(key, self.frame);
        if let Some(position) = self.recent.iter().rposition(|recent| *recent == key) {
            if position + 1 == self.recent.len() {
                return;
            }
            self.recent.remove(position);
        }
        self.recent.push_back(key);
        // A key that falls out of the order is dropped too, or nothing could evict it later.
        if self.recent.len() > CAPACITY * 2
            && self.recent.front().is_some_and(|oldest| self.used.get(oldest).is_none_or(|used| used + 1 < self.frame))
            && let Some(oldest) = self.recent.pop_front()
        {
            self.used.remove(&oldest);
            if !matches!(self.slots.get(&oldest), Some(Slot::Loading)) {
                self.remove(&oldest);
            }
        }
    }

    fn request(&mut self, key: ImageKey, url: Option<String>) {
        self.slots.insert(key, Slot::Loading);
        self.send(Request { key, url, side: self.thumb_side });
    }

    fn send(&mut self, request: Request) {
        for key in push(&self.queue, request) {
            self.refining.remove(&key);
            self.given_up(key);
        }
    }

    /// A request that will not be served: asked again when the picture is shown again. One that is
    /// shown already (only a larger one was wanted) stays.
    fn given_up(&mut self, key: ImageKey) {
        if matches!(self.slots.get(&key), Some(Slot::Loading)) {
            self.slots.remove(&key);
        }
    }
}

/// Puts a request on top; returns the oldest ones that had to make room.
fn push(queue: &SharedQueue, request: Request) -> Vec<ImageKey> {
    let (lock, wake) = &**queue;
    let Ok(mut queue) = lock.lock() else { return Vec::new() };
    queue.stack.push(request);
    wake.notify_one();
    let excess = queue.stack.len().saturating_sub(MAX_PENDING);
    queue.stack.drain(..excess).map(|request| request.key).collect()
}

impl Drop for ImageCache {
    fn drop(&mut self) {
        for queue in [&self.queue, &self.downloads] {
            let (lock, wake) = &**queue;
            if let Ok(mut queue) = lock.lock() {
                queue.stop = true;
                wake.notify_all();
            }
        }
    }
}

fn texture_bytes(texture: &TextureHandle) -> usize {
    let [width, height] = texture.resolution();
    width * height * 4
}

fn hash(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// `rgba` with its shorter side at most `side` pixels: a tile is a square cut from the middle.
fn at_most(rgba: Rgba, side: u32) -> Rgba {
    let (width, height) = (rgba.width, rgba.height);
    let shorter = width.min(height);
    if shorter <= side || side == 0 {
        return rgba;
    }
    let scaled = |length: u32| (u64::from(length) * u64::from(side) / u64::from(shorter)).max(1) as u32;
    match image::RgbaImage::from_raw(width, height, rgba.pixels) {
        Some(image) => {
            let small = image::imageops::resize(&image, scaled(width), scaled(height), image::imageops::FilterType::Triangle);
            Rgba { width: small.width(), height: small.height(), pixels: small.into_raw() }
        }
        // Cannot happen (the pixels fit the size): nothing to show rather than a panic.
        None => Rgba { width: 1, height: 1, pixels: vec![0; 4] },
    }
}

fn color_image(rgba: Rgba) -> ColorImage {
    ColorImage::from_rgba_unmultiplied([rgba.width as usize, rgba.height as usize], &rgba.pixels)
}

/// The large view's backdrop: a 64 px wide, heavily blurred copy (egui has no backdrop blur).
fn backdrop(rgba: Rgba) -> Result<ColorImage, String> {
    let image = image::RgbaImage::from_raw(rgba.width, rgba.height, rgba.pixels).ok_or("bad image size")?;
    Ok(crate::fx::lightbox::backdrop_image(&image))
}

fn cache_name(key: u64) -> String {
    format!("web/{key:016x}")
}

struct Worker {
    library: Arc<Library>,
    api: Arc<dyn Api>,
    /// `<data>/cache`; web images are its `web/` files.
    cache: Arc<DiskCache>,
    /// Where a decoding worker hands on what has to be downloaded first.
    downloads: SharedQueue,
    /// Whether this worker downloads.
    fetches: bool,
    sender: Results,
    ctx: egui::Context,
}

impl Worker {
    fn run(&self, queue: &(Mutex<Queue>, Condvar)) {
        let (lock, wake) = queue;
        loop {
            let request = {
                let Ok(mut guard) = lock.lock() else { return };
                loop {
                    if guard.stop {
                        return;
                    }
                    // Newest first: the last thing scrolled to is what the user looks at.
                    if let Some(request) = guard.stack.pop() {
                        break request;
                    }
                    guard = match wake.wait(guard) {
                        Ok(guard) => guard,
                        Err(_) => return,
                    };
                }
            };
            if !self.fetches && request.url.is_some() && !self.cached(request.key) {
                for key in push(&self.downloads, request) {
                    if self.sender.send((key, 0, Outcome::Dropped)).is_err() {
                        return;
                    }
                }
                continue;
            }
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.load(&request))).unwrap_or_else(|_| Err("decoder stopped".into()));
            if self.sender.send((request.key, request.side, result.map_or_else(Outcome::Failed, Outcome::Loaded))).is_err() {
                return;
            }
            self.ctx.request_repaint();
        }
    }

    fn load(&self, request: &Request) -> Result<ColorImage, String> {
        match request.key {
            ImageKey::Thumb(id) => {
                let image = self.library.get(id).map_err(|error| error.to_string())?.ok_or("gone")?;
                self.library.thumbnail_rgba(&image).map(|rgba| color_image(at_most(rgba, request.side))).map_err(|error| error.to_string())
            }
            ImageKey::Full(id) => {
                let image = self.library.get(id).map_err(|error| error.to_string())?.ok_or("gone")?;
                if image.is_video() {
                    return self.library.thumbnail_rgba(&image).map(color_image).map_err(|error| error.to_string());
                }
                self.library.image_rgba(&image, FULL_SIDE).map(color_image).map_err(|error| error.to_string())
            }
            ImageKey::Backdrop(id) => {
                let image = self.library.get(id).map_err(|error| error.to_string())?.ok_or("gone")?;
                backdrop(self.library.thumbnail_rgba(&image).map_err(|error| error.to_string())?)
            }
            ImageKey::Web(key) => decode_rgba(&self.web_bytes(key, request)?, WEB_SIDE).map(color_image).map_err(|error| error.to_string()),
            ImageKey::WebFull(key) => decode_rgba(&self.web_bytes(key, request)?, FULL_SIDE).map(color_image).map_err(|error| error.to_string()),
            ImageKey::WebBackdrop(key) => backdrop(decode_rgba(&self.web_bytes(key, request)?, WEB_SIDE).map_err(|error| error.to_string())?),
        }
    }

    /// Whether a web image is in the download cache.
    fn cached(&self, key: ImageKey) -> bool {
        match key {
            ImageKey::Web(key) | ImageKey::WebFull(key) | ImageKey::WebBackdrop(key) => self.cache.contains(&cache_name(key)),
            _ => true,
        }
    }

    /// A web image's bytes from the download cache, downloading it the first time. Every key of
    /// one URL shares the cached file; the cache evicts the files used longest ago when full.
    fn web_bytes(&self, key: u64, request: &Request) -> Result<Vec<u8>, String> {
        let url = request.url.as_deref().ok_or("no url")?;
        let name = cache_name(key);
        if let Some(bytes) = self.cache.read(&name) {
            return Ok(bytes);
        }
        let bytes = self.api.download(url, WEB_MAX_BYTES).map_err(|error| error.to_string())?;
        if let Err(error) = self.cache.write(&name, &bytes) {
            log::debug!("couldn't cache {url}: {error}");
        }
        Ok(bytes)
    }
}
