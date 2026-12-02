//! Textures for library thumbnails, full-size previews and web images (model previews, the
//! cloud gallery). Decoding and downloading happen on worker threads; the newest request is
//! served first (what the user scrolled to), and the least recently used textures are dropped.

use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex};

use egui::{ColorImage, TextureHandle, TextureOptions};
use superimage_api::Api;
use superimage_core::ImageId;
use superimage_library::{DiskCache, Library, Rgba, decode_rgba};

/// Decoding threads.
const WORKERS: usize = 4;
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
    Ready(TextureHandle),
    Failed,
}

struct Request {
    key: ImageKey,
    url: Option<String>,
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
    queue: Arc<(Mutex<Queue>, Condvar)>,
    results: Receiver<(ImageKey, Result<ColorImage, String>)>,
}

impl ImageCache {
    pub fn new(library: Arc<Library>, api: Arc<dyn Api>, cache_dir: PathBuf, ctx: egui::Context) -> Self {
        let queue: Arc<(Mutex<Queue>, Condvar)> = Arc::default();
        let (sender, results) = channel();
        // The cache of web images is capped by its size on disk (Settings → Library).
        let cache = DiskCache::at(&cache_dir);
        for index in 0..WORKERS {
            let worker = Worker { library: library.clone(), api: api.clone(), cache: cache.clone(), sender: sender.clone(), ctx: ctx.clone() };
            let queue = queue.clone();
            let _ = std::thread::Builder::new().name(format!("superimage-images-{index}")).spawn(move || worker.run(&queue));
        }
        Self { slots: HashMap::new(), bytes: 0, recent: VecDeque::new(), queue, results }
    }

    /// The texture, if loaded; otherwise asks for it and returns `None` for now.
    pub fn get(&mut self, key: ImageKey) -> Option<TextureHandle> {
        self.touch(key);
        match self.slots.get(&key) {
            Some(Slot::Ready(texture)) => Some(texture.clone()),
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
        if !url.starts_with("https://") {
            return None;
        }
        let key = ImageKey::Web(hash(url));
        self.touch(key);
        match self.slots.get(&key) {
            Some(Slot::Ready(texture)) => Some(texture.clone()),
            Some(_) => None,
            None => {
                self.request(key, Some(url.to_owned()));
                None
            }
        }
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
        match self.slots.get(&key) {
            Some(Slot::Ready(texture)) => Some(texture.clone()),
            Some(_) => None,
            None => {
                self.request(key, Some(url.to_owned()));
                None
            }
        }
    }

    /// Whether loading this key failed (shown as a placeholder, not retried).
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
        if let Some(Slot::Ready(texture)) = self.slots.remove(key) {
            self.bytes = self.bytes.saturating_sub(texture_bytes(&texture));
        }
    }

    /// Takes finished decodes and turns them into textures. Call once per frame.
    pub fn pump(&mut self, ctx: &egui::Context) {
        while let Ok((key, result)) = self.results.try_recv() {
            let slot = match result {
                Ok(image) => {
                    let texture = ctx.load_texture(format!("{key:?}"), image, TextureOptions::LINEAR);
                    self.bytes += texture_bytes(&texture);
                    Slot::Ready(texture)
                }
                Err(error) => {
                    log::debug!("image {key:?} failed: {error}");
                    Slot::Failed
                }
            };
            self.remove(&key);
            self.slots.insert(key, slot);
        }
        // The least recently shown go first; what was drawn last frame is at the back.
        while self.slots.len() > CAPACITY || self.bytes > BUDGET_BYTES {
            let Some(oldest) = self.recent.pop_front() else { break };
            if !matches!(self.slots.get(&oldest), Some(Slot::Loading)) {
                self.remove(&oldest);
            }
        }
    }

    fn touch(&mut self, key: ImageKey) {
        if let Some(position) = self.recent.iter().rposition(|recent| *recent == key) {
            if position + 1 == self.recent.len() {
                return;
            }
            self.recent.remove(position);
        }
        self.recent.push_back(key);
        // A key that falls out of the order is dropped too, or nothing could evict it later.
        if self.recent.len() > CAPACITY * 2
            && let Some(oldest) = self.recent.pop_front()
            && !matches!(self.slots.get(&oldest), Some(Slot::Loading))
        {
            self.remove(&oldest);
        }
    }

    fn request(&mut self, key: ImageKey, url: Option<String>) {
        self.slots.insert(key, Slot::Loading);
        let (lock, wake) = &*self.queue;
        let dropped: Vec<ImageKey> = match lock.lock() {
            Ok(mut queue) => {
                queue.stack.push(Request { key, url });
                wake.notify_one();
                let excess = queue.stack.len().saturating_sub(MAX_PENDING);
                queue.stack.drain(..excess).map(|request| request.key).collect()
            }
            Err(_) => Vec::new(),
        };
        for key in dropped {
            self.slots.remove(&key);
        }
    }
}

impl Drop for ImageCache {
    fn drop(&mut self) {
        let (lock, wake) = &*self.queue;
        if let Ok(mut queue) = lock.lock() {
            queue.stop = true;
            wake.notify_all();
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

fn color_image(rgba: Rgba) -> ColorImage {
    ColorImage::from_rgba_unmultiplied([rgba.width as usize, rgba.height as usize], &rgba.pixels)
}

/// The large view's backdrop: a 64 px wide, heavily blurred copy (egui has no backdrop blur).
fn backdrop(rgba: Rgba) -> Result<ColorImage, String> {
    let image = image::RgbaImage::from_raw(rgba.width, rgba.height, rgba.pixels).ok_or("bad image size")?;
    Ok(crate::fx::lightbox::backdrop_image(&image))
}

struct Worker {
    library: Arc<Library>,
    api: Arc<dyn Api>,
    /// `<data>/cache`; web images are its `web/` files.
    cache: Arc<DiskCache>,
    sender: Sender<(ImageKey, Result<ColorImage, String>)>,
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
            let result =
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.load(&request))).unwrap_or_else(|_| Err("decoder stopped".into()));
            if self.sender.send((request.key, result)).is_err() {
                return;
            }
            self.ctx.request_repaint();
        }
    }

    fn load(&self, request: &Request) -> Result<ColorImage, String> {
        match request.key {
            ImageKey::Thumb(id) => {
                let image = self.library.get(id).map_err(|error| error.to_string())?.ok_or("gone")?;
                self.library.thumbnail_rgba(&image).map(color_image).map_err(|error| error.to_string())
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

    /// A web image's bytes from the download cache, downloading it the first time. Every key of
    /// one URL shares the cached file; the cache evicts the files used longest ago when full.
    fn web_bytes(&self, key: u64, request: &Request) -> Result<Vec<u8>, String> {
        let url = request.url.as_deref().ok_or("no url")?;
        let name = format!("web/{key:016x}");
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
