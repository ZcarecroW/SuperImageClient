//! The queue runner: one background thread that sends queued jobs (within the write budget and
//! the parallel-jobs setting), polls running batches, downloads results into the library, and
//! scans watch folders. It never holds the queue lock during a network call.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Map, Value};
use superimage_api::{Api, ApiError, ImageQuery, MAX_DOWNLOAD_BYTES};
use superimage_core::library::SpendEvent;
use superimage_core::remote::{RemoteStatus, Submitted};
use superimage_core::request::{ControlNet, Img2Img};
use superimage_core::settings::{GenerationSettings, WatchFolder};
use superimage_core::{Cost, ImageId, ImageRef, Job, JobId, JobRequest, JobState, LibraryImage, MediaKind, RemoteId, now_millis};
use superimage_library::{AddOptions, Library};

use crate::events::Event;

/// Largest input image read from disk for a request.
const MAX_INPUT_BYTES: u64 = 50 * 1024 * 1024;
/// Submission attempts for errors worth retrying.
const MAX_ATTEMPTS: u32 = 3;
/// Finished jobs kept in the persisted queue.
const KEEP_FINISHED: usize = 300;
/// How often watch folders are scanned.
const WATCH_INTERVAL_MS: i64 = 4000;
/// File types a watch folder picks up.
const WATCH_EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];

/// The queue, shared by the session (which adds, cancels and reads) and the runner.
#[derive(Default)]
pub(crate) struct QueueState {
    pub jobs: Vec<Job>,
    pub next_id: u64,
    pub paused: bool,
    next_poll: HashMap<JobId, i64>,
    retry_at: HashMap<JobId, i64>,
    pub dirty: bool,
}

impl QueueState {
    pub fn job(&self, id: JobId) -> Option<&Job> {
        self.jobs.iter().find(|job| job.id == id)
    }

    pub fn job_mut(&mut self, id: JobId) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.id == id)
    }

    /// Adds a job with a fresh id and returns the id.
    pub fn push(&mut self, mut job: Job) -> JobId {
        self.next_id = self.next_id.max(1);
        job.id = JobId(self.next_id);
        self.next_id += 1;
        let id = job.id;
        self.jobs.push(job);
        self.dirty = true;
        id
    }

    /// The jobs worth saving: everything unfinished and the most recent finished ones.
    pub fn persistable(&self) -> Vec<Job> {
        let finished: Vec<&Job> = self.jobs.iter().filter(|job| job.state.is_finished()).collect();
        let skip = finished.len().saturating_sub(KEEP_FINISHED);
        let keep: HashSet<JobId> = finished.iter().skip(skip).map(|job| job.id).collect();
        self.jobs.iter().filter(|job| !job.state.is_finished() || keep.contains(&job.id)).cloned().collect()
    }

    /// Takes jobs saved by an earlier run. Jobs that were being sent are marked failed (the API
    /// may or may not have accepted them); queued ones are held until the user resumes.
    pub fn restore(&mut self, mut jobs: Vec<Job>) -> usize {
        let mut held = 0;
        for job in &mut jobs {
            job.state = match std::mem::take(&mut job.state) {
                JobState::Submitting => JobState::Failed {
                    error: "The app closed while this job was being sent. Check the cloud gallery before sending it again.".into(),
                },
                JobState::Downloading { batch_id } => JobState::Running { batch_id, since: now_millis() },
                JobState::Queued | JobState::Held { .. } => {
                    held += 1;
                    JobState::Held { reason: "Restored after a restart. Resume the queue to send it.".into() }
                }
                other => other,
            };
        }
        self.next_id = jobs.iter().map(|job| job.id.0).max().unwrap_or(0) + 1;
        self.jobs = jobs;
        if held > 0 {
            self.paused = true;
        }
        held
    }
}

/// What the runner needs from the settings; the session updates it when they change.
#[derive(Clone, Default)]
pub(crate) struct RunnerConfig {
    pub generation: GenerationSettings,
    pub embed_metadata: bool,
    pub profile_id: String,
    pub watch_folders: Vec<WatchFolder>,
    /// Poll without waiting between checks (tests that step the runner by hand).
    pub poll_now: bool,
}

pub(crate) struct Shared {
    pub queue: Mutex<QueueState>,
    pub config: Mutex<RunnerConfig>,
    signal: Mutex<bool>,
    wake: Condvar,
    pub stop: AtomicBool,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            queue: Mutex::new(QueueState::default()),
            config: Mutex::new(RunnerConfig::default()),
            signal: Mutex::new(false),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
        }
    }

    pub fn queue(&self) -> MutexGuard<'_, QueueState> {
        self.queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn config(&self) -> RunnerConfig {
        self.config.lock().map(|config| config.clone()).unwrap_or_default()
    }

    pub fn set_config(&self, config: RunnerConfig) {
        if let Ok(mut slot) = self.config.lock() {
            *slot = config;
        }
        self.wake();
    }

    /// Wakes the runner now (a job was added or resumed).
    pub fn wake(&self) {
        if let Ok(mut flag) = self.signal.lock() {
            *flag = true;
        }
        self.wake.notify_all();
    }

    fn sleep(&self, timeout: Duration) {
        let Ok(flag) = self.signal.lock() else { return };
        if let Ok((mut flag, _)) = self.wake.wait_timeout_while(flag, timeout, |woken| !*woken) {
            *flag = false;
        }
    }
}

/// One downloadable result of a batch.
struct Item {
    remote_id: RemoteId,
    url: Option<String>,
    thumbnail: Option<String>,
    status: RemoteStatus,
    error: Option<String>,
    prompt: String,
    negative_prompt: String,
    model_slug: String,
    seed: Option<u64>,
    width: u32,
    height: u32,
    folder_id: Option<RemoteId>,
}

pub(crate) struct Runner {
    pub shared: Arc<Shared>,
    pub api: Arc<dyn Api>,
    pub library: Arc<Library>,
    pub events: Sender<Event>,
    watch_seen: HashMap<String, HashMap<PathBuf, u64>>,
    watch_pending: HashMap<PathBuf, u64>,
    last_watch: i64,
    /// Unix ms when this runner started: files that appear later are new.
    started_at: i64,
}

impl Runner {
    pub fn new(shared: Arc<Shared>, api: Arc<dyn Api>, library: Arc<Library>, events: Sender<Event>) -> Self {
        Self { shared, api, library, events, watch_seen: HashMap::new(), watch_pending: HashMap::new(), last_watch: 0, started_at: now_millis() }
    }

    /// Runs on its own thread until the session stops it.
    pub fn spawn(mut self) -> Option<std::thread::JoinHandle<()>> {
        std::thread::Builder::new()
            .name("superimage-queue".into())
            .spawn(move || {
                while !self.shared.stop.load(Ordering::Relaxed) {
                    let busy = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.tick())).unwrap_or_else(|_| {
                        log::error!("the queue runner recovered from an internal error");
                        false
                    });
                    self.shared.sleep(Duration::from_millis(if busy { 150 } else { 700 }));
                }
            })
            .ok()
    }

    /// One round of work. Returns whether anything happened (tests call this directly).
    pub fn tick(&mut self) -> bool {
        let now = now_millis();
        let config = self.shared.config();
        let mut busy = false;
        while let Some(job) = self.next_to_submit(&config, now) {
            busy = true;
            self.submit(job, &config);
        }
        let due: Vec<Job> = {
            let queue = self.shared.queue();
            queue
                .jobs
                .iter()
                .filter(|job| matches!(job.state, JobState::Running { .. }) && queue.next_poll.get(&job.id).is_none_or(|at| *at <= now))
                .cloned()
                .collect()
        };
        for job in due {
            busy = true;
            self.poll(job, &config);
        }
        // A runner stepped by hand (tests) scans on every step.
        if now - self.last_watch >= WATCH_INTERVAL_MS || config.poll_now {
            self.last_watch = now;
            self.scan_watch_folders(&config.watch_folders);
        }
        self.persist();
        busy
    }

    fn next_to_submit(&self, config: &RunnerConfig, now: i64) -> Option<Job> {
        let queue = self.shared.queue();
        if queue.paused {
            return None;
        }
        let active = queue.jobs.iter().filter(|job| job.state.is_active()).count();
        if active >= config.generation.parallel_jobs as usize {
            return None;
        }
        let status = self.api.rate_status();
        if status.writes.limit > 0 && status.writes.remaining == 0 && status.writes.reset_at * 1000 > now {
            return None;
        }
        queue.jobs.iter().find(|job| job.state == JobState::Queued && queue.retry_at.get(&job.id).is_none_or(|at| *at <= now)).cloned()
    }

    /// Changes a job's state unless the user cancelled it meanwhile. Returns whether it changed.
    fn set_state(&self, id: JobId, state: JobState) -> bool {
        let changed = {
            let mut queue = self.shared.queue();
            match queue.job_mut(id) {
                Some(job) if job.state != JobState::Cancelled => {
                    job.state = state;
                    queue.dirty = true;
                    true
                }
                _ => false,
            }
        };
        if changed {
            let _ = self.events.send(Event::JobChanged);
        }
        changed
    }

    fn finish(&self, job: &Job, state: JobState) {
        let (ok, images, error) = match &state {
            JobState::Done { images, .. } => (true, images.len(), None),
            JobState::Failed { error } => (false, 0, Some(error.clone())),
            _ => (false, 0, None),
        };
        if self.set_state(job.id, state) {
            let _ = self.events.send(Event::JobFinished { ok, label: job.label.clone(), images, error });
        }
    }

    fn submit(&self, job: Job, config: &RunnerConfig) {
        if !self.set_state(job.id, JobState::Submitting) {
            return;
        }
        match self.send(&job) {
            Ok(submitted) => {
                let now = now_millis();
                let interval = if config.poll_now {
                    0
                } else if job.request.is_video() {
                    config.generation.video_poll_secs
                } else {
                    config.generation.poll_secs
                };
                {
                    let mut queue = self.shared.queue();
                    queue.next_poll.insert(job.id, now + i64::from(interval) * 1000);
                    queue.retry_at.remove(&job.id);
                }
                let running = JobState::Running { batch_id: submitted.batch_id.clone(), since: now };
                self.set_state(job.id, running);
                self.record_spend(&job, &submitted, config);
            }
            Err(error) => {
                let retry = {
                    let mut queue = self.shared.queue();
                    let attempts = queue.job(job.id).map_or(0, |job| job.attempts) + 1;
                    if let Some(stored) = queue.job_mut(job.id) {
                        stored.attempts = attempts;
                    }
                    let retry = error.is_retryable() && attempts < MAX_ATTEMPTS;
                    if retry {
                        let wait = match &error {
                            ApiError::RateLimited { retry_after_secs } => *retry_after_secs as i64 * 1000,
                            _ => 4000 * i64::from(attempts),
                        };
                        queue.retry_at.insert(job.id, now_millis() + wait);
                    }
                    retry
                };
                if retry {
                    self.set_state(job.id, JobState::Queued);
                } else {
                    self.finish(&job, JobState::Failed { error: describe_api_error(&error) });
                }
            }
        }
    }

    fn record_spend(&self, job: &Job, submitted: &Submitted, config: &RunnerConfig) {
        let cost = job.estimate.cost;
        let event = SpendEvent {
            at: now_millis(),
            profile_id: config.profile_id.clone(),
            kind: job.request.spend_kind(),
            model_title: job.model_title.clone(),
            credits: cost.credits,
            gems: cost.gems,
            images: job.expected,
        };
        if let Err(error) = self.library.record_spend(&event) {
            log::warn!("couldn't record spending: {error}");
        }
        if let Some(model) = &job.model_id
            && let Err(error) = self.library.touch_model(model)
        {
            log::warn!("couldn't record model use: {error}");
        }
        let _ = self.events.send(Event::Spent { cost, credits_left: submitted.credits_remaining, gems_left: submitted.gems_remaining });
    }

    /// Sends the job's request, with its input images read and encoded.
    fn send(&self, job: &Job) -> Result<Submitted, ApiError> {
        match &job.request {
            JobRequest::Classic { request, img2img, controlnet } => {
                let mut request = request.clone();
                if let Some(source) = img2img {
                    let strength = request.img2img.as_ref().map_or(0.6, |input| input.strength);
                    request.img2img = Some(Img2Img { image: self.encode(source)?, strength });
                }
                if let Some(source) = controlnet {
                    let kind = request.controlnet.as_ref().map_or_else(|| "canny".to_owned(), |control| control.kind.clone());
                    request.controlnet = Some(ControlNet { image: self.encode(source)?, module_id: 1, kind });
                }
                self.api.generate(&request)
            }
            JobRequest::Gem { request, .. } => {
                let mut request = request.clone();
                let mut values = Map::new();
                for (name, value) in std::mem::take(&mut request.form_values) {
                    values.insert(name, self.encode_value(value)?);
                }
                request.form_values = values;
                self.api.generate_gem(&request)
            }
            JobRequest::Tool { request, image, second_image } => {
                let mut request = request.clone();
                request.image = self.encode(image)?;
                if let Some(second) = second_image {
                    request.second_image = Some(self.encode(second)?);
                }
                self.api.tool(&request)
            }
        }
    }

    /// Replaces image references inside a form value with base64 (lists too).
    fn encode_value(&self, value: Value) -> Result<Value, ApiError> {
        if let Ok(image) = serde_json::from_value::<ImageRef>(value.clone()) {
            return Ok(Value::from(self.encode(&image)?));
        }
        match value {
            Value::Array(items) => Ok(Value::Array(items.into_iter().map(|item| self.encode_value(item)).collect::<Result<_, _>>()?)),
            other => Ok(other),
        }
    }

    fn encode(&self, image: &ImageRef) -> Result<String, ApiError> {
        let bytes = read_image(&self.library, self.api.as_ref(), image)?;
        Ok(base64::engine::general_purpose::STANDARD.encode(bytes))
    }

    fn poll(&self, job: Job, config: &RunnerConfig) {
        let JobState::Running { batch_id, since } = job.state.clone() else { return };
        let now = now_millis();
        let interval = if config.poll_now {
            0
        } else if job.request.is_video() {
            config.generation.video_poll_secs
        } else {
            config.generation.poll_secs
        };
        let schedule = |delay_ms: i64| {
            self.shared.queue().next_poll.insert(job.id, now_millis() + delay_ms);
        };
        let items = if job.request.is_video() { self.video_items(&batch_id) } else { self.image_items(&batch_id) };
        let timeout_ms = i64::from(config.generation.timeout_minutes) * 60_000;
        let items = match items {
            Ok(items) => items,
            Err(error) => {
                if now - since > timeout_ms {
                    self.finish(&job, JobState::Failed { error: format!("Gave up checking this job: {}", describe_api_error(&error)) });
                } else {
                    let delay = match &error {
                        ApiError::RateLimited { retry_after_secs } => *retry_after_secs as i64 * 1000,
                        _ => i64::from(interval) * 2000,
                    };
                    schedule(delay);
                }
                return;
            }
        };
        let generating = items.is_empty() || items.iter().any(|item| matches!(item.status, RemoteStatus::Generating | RemoteStatus::Unknown));
        if generating {
            if now - since > timeout_ms {
                self.finish(
                    &job,
                    JobState::Failed {
                        error: format!(
                            "Supermachine did not finish within {} minutes. The results may still appear in your cloud gallery.",
                            config.generation.timeout_minutes
                        ),
                    },
                );
            } else {
                schedule(i64::from(interval) * 1000);
            }
            return;
        }
        if !self.set_state(job.id, JobState::Downloading { batch_id: batch_id.clone() }) {
            return;
        }
        let completed: Vec<&Item> = items.iter().filter(|item| item.status == RemoteStatus::Completed && item.url.is_some()).collect();
        let first_error = items.iter().find_map(|item| item.error.clone());
        let mut stored = Vec::new();
        let mut download_error = None;
        for (index, item) in completed.iter().enumerate() {
            match self.store(&job, item, index, completed.len(), config) {
                Ok(id) => stored.push(id),
                Err(error) => download_error = Some(error),
            }
        }
        if !stored.is_empty() {
            let _ = self.events.send(Event::LibraryChanged);
            self.finish(&job, JobState::Done { images: stored, text: None });
        } else {
            let error = download_error.or(first_error).unwrap_or_else(|| "Supermachine reported the job as failed without a reason.".to_owned());
            self.finish(&job, JobState::Failed { error });
        }
    }

    fn image_items(&self, batch: &RemoteId) -> Result<Vec<Item>, ApiError> {
        let page = self.api.images(&ImageQuery { batch_id: Some(batch.clone()), folder_id: None, page: 1, per_page: 20 })?;
        Ok(page
            .items
            .into_iter()
            .map(|image| Item {
                remote_id: image.id,
                url: image.url.filter(|url| !url.is_empty()),
                thumbnail: None,
                status: image.status,
                error: image.error,
                prompt: image.prompt,
                negative_prompt: image.negative_prompt,
                model_slug: image.model,
                seed: image.seed,
                width: image.width,
                height: image.height,
                folder_id: image.folder_id,
            })
            .collect())
    }

    fn video_items(&self, batch: &RemoteId) -> Result<Vec<Item>, ApiError> {
        let page = self.api.videos(Some(batch), 1)?;
        Ok(page
            .items
            .into_iter()
            .map(|video| Item {
                remote_id: video.id,
                url: video.url.filter(|url| !url.is_empty()),
                thumbnail: video.thumbnail,
                status: video.status,
                error: video.error,
                prompt: video.prompt,
                negative_prompt: String::new(),
                model_slug: video.model,
                seed: None,
                width: 0,
                height: 0,
                folder_id: None,
            })
            .collect())
    }

    /// Downloads one result and files it in the library.
    fn store(&self, job: &Job, item: &Item, index: usize, count: usize, config: &RunnerConfig) -> Result<ImageId, String> {
        let url = item.url.clone().unwrap_or_default();
        let bytes =
            self.api.download(&url, MAX_DOWNLOAD_BYTES).map_err(|error| format!("Couldn't download the result: {}", describe_api_error(&error)))?;
        let share = 1.0 / count.max(1) as f64;
        let params = &job.params;
        let text = |key: &str| params.get(key).and_then(Value::as_str).map(str::to_owned);
        let mut record = LibraryImage {
            remote_id: Some(item.remote_id.clone()),
            batch_id: match &job.state {
                JobState::Running { batch_id, .. } | JobState::Downloading { batch_id } => Some(batch_id.clone()),
                _ => None,
            },
            kind: job.request.media_kind(),
            url: Some(url),
            width: item.width,
            height: item.height,
            prompt: if item.prompt.is_empty() { text("prompt").unwrap_or_default() } else { item.prompt.clone() },
            negative_prompt: if item.negative_prompt.is_empty() { text("negativePrompt").unwrap_or_default() } else { item.negative_prompt.clone() },
            model_id: job.model_id.clone(),
            model_title: if job.model_title.is_empty() { item.model_slug.clone() } else { job.model_title.clone() },
            params: params.clone(),
            seed: item.seed,
            cost_credits: job.estimate.cost.credits * share,
            cost_gems: job.estimate.cost.gems * share,
            created_at: now_millis(),
            title: text("title").map(|title| if count > 1 { format!("{title} ({})", index + 1) } else { title }).unwrap_or_default(),
            parent_id: job.parent,
            folder_id: item.folder_id.clone(),
            profile_id: job.profile_id.clone(),
            grid: job.grid.clone(),
            ..LibraryImage::default()
        };
        if record.kind == MediaKind::Video {
            let still = item.thumbnail.as_ref().and_then(|thumbnail| self.api.download(thumbnail, 32 * 1024 * 1024).ok());
            let extension = superimage_library::sniff_extension(&bytes).unwrap_or("mp4");
            record.width = record.width.max(1);
            return self.library.add_video(&bytes, extension, still.as_deref(), record).map(|stored| stored.id).map_err(|error| error.to_string());
        }
        let options = AddOptions { embed_metadata: config.embed_metadata, extension_hint: None };
        self.library.add(&bytes, record, &options).map(|stored| stored.id).map_err(|error| error.to_string())
    }

    fn persist(&self) {
        let jobs = {
            let mut queue = self.shared.queue();
            if !queue.dirty {
                return;
            }
            queue.dirty = false;
            queue.persistable()
        };
        match serde_json::to_string(&jobs) {
            Ok(json) => {
                if let Err(error) = self.library.cache_put("jobs", &json) {
                    log::warn!("couldn't save the queue: {error}");
                }
            }
            Err(error) => log::warn!("couldn't save the queue: {error}"),
        }
    }

    /// Reports image files that appeared in watch folders since the last scan, once each file's
    /// size has stopped changing. The first scan of a folder records what was there before the
    /// folder was added (or the app started); a file created after that is new, even when it
    /// arrived before this first scan.
    fn scan_watch_folders(&mut self, folders: &[WatchFolder]) {
        for folder in folders.iter().filter(|folder| folder.enabled && !folder.path.trim().is_empty()) {
            let Ok(entries) = std::fs::read_dir(folder.path.trim()) else { continue };
            // Size and creation time (a copy gets a new creation time, keeps its modified time).
            let files: Vec<(PathBuf, u64, i64)> = entries
                .filter_map(Result::ok)
                .filter(|entry| {
                    entry
                        .path()
                        .extension()
                        .and_then(|extension| extension.to_str())
                        .is_some_and(|extension| WATCH_EXTENSIONS.contains(&extension.to_lowercase().as_str()))
                })
                .filter_map(|entry| {
                    let metadata = entry.metadata().ok()?;
                    let born = metadata.created().or_else(|_| metadata.modified()).ok().map_or(0, unix_ms);
                    Some((entry.path(), metadata.len(), born))
                })
                .collect();
            let current: HashMap<PathBuf, u64> = files.iter().map(|(path, size, _)| (path.clone(), *size)).collect();
            let Some(seen) = self.watch_seen.get_mut(&folder.id) else {
                let cutoff = self.started_at.max(folder.added_at);
                let before: HashMap<PathBuf, u64> =
                    files.iter().filter(|(_, _, born)| *born < cutoff).map(|(path, size, _)| (path.clone(), *size)).collect();
                self.watch_seen.insert(folder.id.clone(), before);
                // The newer ones are picked up from the next scan on, once their size is stable.
                continue;
            };
            for (path, size) in &current {
                if seen.contains_key(path) {
                    continue;
                }
                // Wait for the size to settle: a file being copied grows between scans.
                if self.watch_pending.get(path) == Some(size) && *size > 0 {
                    self.watch_pending.remove(path);
                    seen.insert(path.clone(), *size);
                    let _ = self.events.send(Event::WatchFound { folder: folder.id.clone(), path: path.clone() });
                } else {
                    self.watch_pending.insert(path.clone(), *size);
                }
            }
            seen.retain(|path, _| current.contains_key(path));
        }
    }
}

/// A file time as Unix milliseconds (0 before 1970).
fn unix_ms(time: std::time::SystemTime) -> i64 {
    time.duration_since(std::time::UNIX_EPOCH).map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
}

/// Reads the bytes of an input image (library, file or URL), with a size limit.
pub(crate) fn read_image(library: &Library, api: &dyn Api, image: &ImageRef) -> Result<Vec<u8>, ApiError> {
    match image {
        ImageRef::Library(id) => {
            library.read_file(*id).map_err(|error| ApiError::Invalid { message: error.to_string(), available_resolutions: Vec::new() })
        }
        ImageRef::File(path) => {
            let size = std::fs::metadata(path)
                .map_err(|error| ApiError::Invalid { message: format!("Couldn't read {path}: {error}"), available_resolutions: Vec::new() })?
                .len();
            if size > MAX_INPUT_BYTES {
                return Err(ApiError::TooLarge(MAX_INPUT_BYTES));
            }
            std::fs::read(path)
                .map_err(|error| ApiError::Invalid { message: format!("Couldn't read {path}: {error}"), available_resolutions: Vec::new() })
        }
        ImageRef::Url(url) => api.download(url, MAX_INPUT_BYTES),
    }
}

/// The text shown for an API error: its own message, with a hint for size errors.
pub(crate) fn describe_api_error(error: &ApiError) -> String {
    match error {
        ApiError::Invalid { message, available_resolutions } if !available_resolutions.is_empty() => {
            format!("{message} Sizes it offers: {}.", available_resolutions.iter().take(8).cloned().collect::<Vec<_>>().join(", "))
        }
        other => other.to_string(),
    }
}

/// Total estimated cost of unfinished jobs.
pub(crate) fn pending_cost(queue: &QueueState) -> Cost {
    queue.jobs.iter().filter(|job| !job.state.is_finished()).map(|job| job.estimate.cost).sum()
}
