//! The queue runner: a background thread that decides what is due and hands it to short-lived
//! worker threads, so a call that hangs holds up nothing but itself:
//!
//! - one sender at a time, which sends the queued jobs in order (within the write budget and the
//!   parallel-jobs setting);
//! - one thread per running job that is checked: it asks for the batch and downloads the results
//!   into the library (and where a watch folder says).
//!
//! While Supermachine does not answer ([`superimage_api::Health`]) nothing paid is sent; a free
//! call asks now and then whether it is back. The runner also keeps the watch folders' watcher
//! (`watch.rs`) in step with the settings. Nobody holds the queue lock during a network call.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Map, Value};
use superimage_api::{Api, ApiError, ImageQuery, MAX_DOWNLOAD_BYTES};
use superimage_core::library::SpendEvent;
use superimage_core::naming::{self, NameFields};
use superimage_core::remote::{RemoteStatus, Submitted};
use superimage_core::request::{ClassicRequest, ControlNet, GemRequest, Img2Img, ToolRequest};
use superimage_core::settings::{GenerationSettings, WatchFolder};
use superimage_core::{Cost, ImageId, ImageRef, Job, JobId, JobRequest, JobState, LibraryImage, MediaKind, RemoteId, now_millis};
use superimage_library::{AddOptions, Library, SaveSource};

use crate::events::{Event, Notice};
use crate::watch::Delivery;

/// Job parameter listing the remote ids a chained job's batch held before it was sent.
const EXISTING_KEY: &str = "chainedExisting";
/// Largest input image read from disk for a request.
const MAX_INPUT_BYTES: u64 = 50 * 1024 * 1024;
/// Pictures of a batch asked for at once. A batch that was continued holds older ones too.
const BATCH_PAGE: u32 = 100;
/// A batch that holds this many is not continued: new pictures might not be on the page asked for.
const BATCH_FULL: usize = BATCH_PAGE as usize - 20;
/// Submission attempts for errors worth retrying.
const MAX_ATTEMPTS: u32 = 3;
/// Finished jobs kept in the persisted queue.
const KEEP_FINISHED: usize = 300;
/// The longest wait for the write budget to come back, a window and a little. A reset time further
/// off only says that this computer's clock is wrong.
const MAX_BUDGET_WAIT_MS: i64 = 65_000;
/// Running jobs checked (and downloaded) at the same time.
const MAX_CHECKS: usize = 12;
/// A picture written this long ago would have a job of its own if the watcher took it for a new one.
const WATCHER_HAS_SAID: Duration = Duration::from_secs(60);
const WATCH_RETRY_MS: i64 = 10_000;
/// The first wait before Supermachine is asked whether it is back; each further one doubles.
const FIRST_PROBE_MS: i64 = 5_000;
const MAX_PROBE_MS: i64 = 60_000;
/// Wait this long before a result that could not be downloaded is tried again.
const DOWNLOAD_RETRY_MS: i64 = 10_000;
/// How long closing waits for a job that is being sent (its answer says what was paid for), and
/// for anything else (which goes on at the next start).
const CLOSE_WAIT_SENDING: Duration = Duration::from_secs(3);
const CLOSE_WAIT: Duration = Duration::from_millis(500);
/// Said about a job whose request got no usable answer.
const MAYBE_CHARGED: &str = "It may still have been charged: check the cloud gallery before you retry.";

/// The queue, shared by the session (which adds, cancels and reads) and the runner.
#[derive(Default)]
pub(crate) struct QueueState {
    pub jobs: Vec<Job>,
    pub next_id: u64,
    pub paused: bool,
    next_poll: HashMap<JobId, i64>,
    retry_at: HashMap<JobId, i64>,
    /// Jobs a worker thread checks right now.
    checking: HashSet<JobId>,
    /// A worker thread sends jobs right now.
    sending: bool,
    pub dirty: bool,
}

impl QueueState {
    pub fn job(&self, id: JobId) -> Option<&Job> {
        self.jobs.iter().find(|job| job.id == id)
    }

    pub fn job_mut(&mut self, id: JobId) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|job| job.id == id)
    }

    /// Puts `job` right after the job `after` (at the end when that is gone), with a fresh id.
    pub fn insert_after(&mut self, after: JobId, mut job: Job) -> JobId {
        self.next_id = self.next_id.max(1);
        job.id = JobId(self.next_id);
        self.next_id += 1;
        let id = job.id;
        let position = self.jobs.iter().position(|existing| existing.id == after).map_or(self.jobs.len(), |index| index + 1);
        self.jobs.insert(position, job);
        self.dirty = true;
        id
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
        let held = Self::settle(&mut jobs);
        self.next_id = jobs.iter().map(|job| job.id.0).max().unwrap_or(0) + 1;
        self.jobs = jobs;
        if held > 0 {
            self.paused = true;
        }
        held
    }

    /// Takes over jobs of another session, after the ones that are here (with ids of their own).
    /// Returns how many are held; the queue itself goes on.
    pub fn adopt(&mut self, mut jobs: Vec<Job>) -> usize {
        let held = Self::settle(&mut jobs);
        for job in jobs {
            self.push(job);
        }
        held
    }

    /// What became of jobs whose session is gone; returns how many are held.
    fn settle(jobs: &mut [Job]) -> usize {
        let mut held = 0;
        for job in jobs {
            job.state = match std::mem::take(&mut job.state) {
                JobState::Submitting => JobState::Failed {
                    error: "The app closed while this job was being sent. Check the cloud gallery before sending it again.".into(),
                },
                // The time the app was closed does not count against the job.
                JobState::Running { batch_id, .. } | JobState::Downloading { batch_id } => JobState::Running { batch_id, since: now_millis() },
                JobState::Queued | JobState::Held { .. } => {
                    held += 1;
                    JobState::Held { reason: "Restored after a restart. Resume the queue to send it.".into() }
                }
                other => other,
            };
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
    /// Every account there is: a job of one that was removed cannot go on.
    pub profiles: Vec<String>,
    pub watch_folders: Vec<WatchFolder>,
    /// Where the app itself puts pictures (the library, the folders of the cloud sync): never
    /// watched.
    pub own_folders: Vec<PathBuf>,
    /// Poll without waiting between checks (tests that step the runner by hand).
    pub poll_now: bool,
    /// The cloud folder new pictures go into unless a job names one (empty: none).
    pub cloud_folder: String,
}

impl RunnerConfig {
    /// Whether `job` belongs to the account in use: no other account's key can send it (that
    /// account would pay) or ask for its results.
    pub fn serves(&self, job: &Job) -> bool {
        job.profile_id.is_empty() || self.profile_id.is_empty() || job.profile_id == self.profile_id
    }
}

pub(crate) struct Shared {
    pub queue: Mutex<QueueState>,
    pub config: Mutex<RunnerConfig>,
    /// Whether this session looks after the saved queue (`crate::ownership`).
    pub owns_queue: AtomicBool,
    signal: Mutex<bool>,
    wake: Condvar,
    pub stop: AtomicBool,
    /// Wakes the window when the watch folders report something (`Session::set_waker`).
    waker: crate::watch::Waker,
    /// The watch folders are to be listed again (`watch.rescan`).
    rescan: AtomicBool,
    /// The app's cloud folder for new pictures, as found or created.
    pub cloud_folder: crate::cloud_folder::FolderCache,
    /// Unix ms when Supermachine came back last: jobs get their time again from there.
    recovered_at: AtomicI64,
    /// One writer of the saved queue at a time, so an older copy never replaces a newer one.
    saving: Mutex<()>,
    /// What each account had left when Supermachine said so last: the only way to learn what a job
    /// without a published price did cost.
    balances: Mutex<HashMap<String, Cost>>,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            queue: Mutex::new(QueueState::default()),
            config: Mutex::new(RunnerConfig::default()),
            owns_queue: AtomicBool::new(false),
            signal: Mutex::new(false),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
            waker: Arc::new(Mutex::new(None)),
            rescan: AtomicBool::new(false),
            cloud_folder: Default::default(),
            recovered_at: AtomicI64::new(0),
            saving: Mutex::new(()),
            balances: Mutex::default(),
        }
    }

    /// Notes what `profile` has left now; returns what was known before.
    pub fn note_balance(&self, profile: &str, credits: Option<f64>, gems: Option<f64>) -> Option<Cost> {
        let mut balances = self.balances.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let before = balances.get(profile).copied();
        if let (Some(credits), Some(gems)) = (credits.or(before.map(|cost| cost.credits)), gems.or(before.map(|cost| cost.gems))) {
            balances.insert(profile.to_owned(), Cost { credits, gems });
        }
        before
    }

    fn forget_balance(&self, profile: &str) {
        self.balances.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(profile);
    }

    /// The batches of jobs that are not finished yet.
    pub fn busy_batches(&self) -> HashSet<RemoteId> {
        self.queue().jobs.iter().filter_map(|job| batch_of(&job.state).cloned()).collect()
    }

    /// Lets an idle window look at what changed.
    fn wake_window(&self) {
        if let Ok(waker) = self.waker.lock()
            && let Some(wake) = waker.as_ref()
        {
            wake();
        }
    }

    pub fn set_waker(&self, wake: Box<dyn Fn() + Send>) {
        if let Ok(mut slot) = self.waker.lock() {
            *slot = Some(wake);
        }
    }

    /// Asks the runner to list every watch folder again now.
    pub fn rescan_watch_folders(&self) {
        self.rescan.store(true, Ordering::Relaxed);
        self.wake();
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

/// Does the work on one job at a time; every worker thread shares one.
pub(crate) struct Worker {
    pub shared: Arc<Shared>,
    pub api: Arc<dyn Api>,
    pub library: Arc<Library>,
    pub events: Sender<Event>,
    /// The next `{n}` per output folder of the watch folders.
    watch_numbers: Mutex<HashMap<PathBuf, usize>>,
    /// Results already saved into a watch folder's output folder by a check that could not
    /// fetch them all, so the next one does not save them twice.
    delivered: Mutex<HashMap<JobId, HashMap<RemoteId, PathBuf>>>,
}

pub(crate) struct Runner {
    worker: Arc<Worker>,
    /// Finds new pictures in the watch folders (started on the first tick).
    watcher: Option<crate::watch::Watcher>,
    /// Unix ms when this runner started: pictures that appear in watch folders later are new.
    started_at: i64,
    /// While Supermachine is down: when to ask next, and the wait before that.
    next_probe: Option<(i64, i64)>,
    probing: Arc<AtomicBool>,
}

/// Runs its closure when a worker thread ends, however it ends.
struct OnEnd<F: FnMut()>(F);

impl<F: FnMut()> Drop for OnEnd<F> {
    fn drop(&mut self) {
        (self.0)();
    }
}

impl Runner {
    pub fn new(shared: Arc<Shared>, api: Arc<dyn Api>, library: Arc<Library>, events: Sender<Event>) -> Self {
        let worker = Worker { shared, api, library, events, watch_numbers: Mutex::default(), delivered: Mutex::default() };
        Self { worker: Arc::new(worker), watcher: None, started_at: now_millis(), next_probe: None, probing: Arc::default() }
    }

    /// What the session needs to save the queue and to wait for the workers when it closes.
    pub fn worker(&self) -> Arc<Worker> {
        self.worker.clone()
    }

    /// Runs on its own thread until the session stops it.
    pub fn spawn(mut self) {
        let spawned = std::thread::Builder::new().name("superimage-queue".into()).spawn(move || {
            while !self.worker.stopping() {
                let busy = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.tick())).unwrap_or_else(|_| {
                    log::error!("the queue runner recovered from an internal error");
                    false
                });
                self.worker.shared.sleep(Duration::from_millis(if busy { 150 } else { 700 }));
            }
        });
        if let Err(error) = spawned {
            log::error!("the queue runner could not start: {error}");
        }
    }

    /// One round of work. Returns whether anything happened. A runner stepped by hand (tests)
    /// does the work itself instead of handing it to threads.
    pub fn tick(&mut self) -> bool {
        let now = now_millis();
        let config = self.worker.shared.config();
        let mut busy = self.worker.drop_orphans(&config);
        let down = self.watch_health(now);
        if config.poll_now {
            while let Some(job) = self.worker.next_to_submit(&config, now) {
                busy = true;
                self.worker.submit(job, &config);
            }
        } else {
            busy |= self.start_sender(&config, now);
        }
        // While Supermachine is down only the probe asks: checks would pile up waiting.
        if !down {
            for job in self.worker.due_for_check(&config, now) {
                busy = true;
                if config.poll_now {
                    self.worker.check(job, &config);
                } else {
                    self.start_check(job, config.clone());
                }
            }
        }
        // The watch folders: a thread of their own, or listed on every step of a runner stepped by
        // hand (tests).
        let shared = &self.worker.shared;
        let watcher = self
            .watcher
            .get_or_insert_with(|| crate::watch::Watcher::new(self.worker.events.clone(), !config.poll_now, shared.waker.clone(), self.started_at));
        watcher.sync(&config.watch_folders, &config.own_folders);
        if shared.rescan.swap(false, Ordering::Relaxed) {
            watcher.rescan();
        }
        busy |= watcher.step();
        self.worker.persist();
        busy
    }

    /// Whether Supermachine is down; asks it now and then whether it is back.
    fn watch_health(&mut self, now: i64) -> bool {
        let shared = &self.worker.shared;
        if self.worker.api.health().outage.is_none() {
            if self.next_probe.take().is_some() {
                shared.recovered_at.store(now, Ordering::Relaxed);
                shared.wake_window();
            }
            return false;
        }
        if self.next_probe.is_none() {
            shared.wake_window();
        }
        let (at, wait) = *self.next_probe.get_or_insert((now + FIRST_PROBE_MS, FIRST_PROBE_MS));
        if now >= at && !self.probing.swap(true, Ordering::Relaxed) {
            let wait = (wait * 2).min(MAX_PROBE_MS);
            self.next_probe = Some((now + wait, wait));
            let (worker, probing) = (self.worker.clone(), self.probing.clone());
            let spawned = std::thread::Builder::new().name("superimage-probe".into()).spawn(move || {
                let _end = OnEnd(|| probing.store(false, Ordering::Relaxed));
                if let Err(error) = worker.api.probe() {
                    log::debug!("asked whether Supermachine is back: {error}");
                }
                worker.shared.wake();
            });
            if spawned.is_err() {
                self.probing.store(false, Ordering::Relaxed);
            }
        }
        true
    }

    /// Starts the sender if there is something to send and none is at work. One at a time, in
    /// order: a job that continues another one's batch must see what that one added.
    fn start_sender(&self, config: &RunnerConfig, now: i64) -> bool {
        let shared = &self.worker.shared;
        if self.worker.next_to_submit(config, now).is_none() || std::mem::replace(&mut shared.queue().sending, true) {
            return false;
        }
        let worker = self.worker.clone();
        let spawned = std::thread::Builder::new().name("superimage-send".into()).spawn(move || {
            let _end = OnEnd(|| {
                worker.shared.queue().sending = false;
                worker.shared.wake();
            });
            loop {
                // As the settings and the account are now: the send before may have taken long.
                let config = worker.shared.config();
                let Some(job) = worker.next_to_submit(&config, now_millis()) else { break };
                if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker.submit(job.clone(), &config))).is_err() {
                    log::error!("sending {} stopped with an internal error", job.label);
                    worker.finish(&job, JobState::Failed { error: format!("Sending stopped with an internal error. {MAYBE_CHARGED}") });
                }
                worker.persist();
            }
        });
        if spawned.is_err() {
            shared.queue().sending = false;
            return false;
        }
        true
    }

    fn start_check(&self, job: Job, config: RunnerConfig) {
        let id = job.id;
        self.worker.shared.queue().checking.insert(id);
        let worker = self.worker.clone();
        let spawned = std::thread::Builder::new().name("superimage-check".into()).spawn(move || {
            let _end = OnEnd(|| {
                worker.shared.queue().checking.remove(&id);
                worker.shared.wake();
            });
            if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| worker.check(job.clone(), &config))).is_err() {
                log::error!("checking {} stopped with an internal error", job.label);
                let error = "Fetching the result stopped with an internal error. It may be in your cloud gallery.".to_owned();
                worker.finish(&job, JobState::Failed { error });
            }
            worker.persist();
        });
        if spawned.is_err() {
            self.worker.shared.queue().checking.remove(&id);
        }
    }
}

/// A job's request, ready to go out.
enum Ready {
    Classic(ClassicRequest),
    Gem(GemRequest),
    Tool(ToolRequest),
}

/// The batch a job under way waits for.
fn batch_of(state: &JobState) -> Option<&RemoteId> {
    match state {
        JobState::Running { batch_id, .. } | JobState::Downloading { batch_id } => Some(batch_id),
        _ => None,
    }
}

/// How a job's results were fetched: what is here, what is not, and whether trying again helps.
#[derive(Default)]
struct Fetched {
    stored: Vec<ImageId>,
    saved: Vec<PathBuf>,
    missing: usize,
    error: Option<String>,
    again: bool,
}

/// A result that did not arrive, and whether that may pass (a hiccup) or will not (a full disk).
struct NotFetched {
    message: String,
    passing: bool,
}

impl NotFetched {
    fn for_good(error: impl ToString) -> Self {
        Self { message: error.to_string(), passing: false }
    }
}

impl Worker {
    /// Waits for work under way when the app closes, but only briefly: no call is worth a window
    /// that does not close. Saves the queue as it is then.
    pub fn wind_down(&self) {
        let started = std::time::Instant::now();
        loop {
            let (sending, checking) = {
                let queue = self.shared.queue();
                (queue.jobs.iter().any(|job| job.state == JobState::Submitting), !queue.checking.is_empty())
            };
            let limit = if sending { CLOSE_WAIT_SENDING } else { CLOSE_WAIT };
            if !(sending || checking) || started.elapsed() >= limit {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.persist();
    }

    fn stopping(&self) -> bool {
        self.shared.stop.load(Ordering::Relaxed)
    }

    /// Ends jobs whose account was removed: no key can send them or ask for their results.
    fn drop_orphans(&self, config: &RunnerConfig) -> bool {
        if config.profiles.is_empty() {
            return false;
        }
        let orphans: Vec<Job> = {
            let queue = self.shared.queue();
            let gone = |job: &&Job| !job.state.is_finished() && !job.profile_id.is_empty() && !config.profiles.contains(&job.profile_id);
            queue.jobs.iter().filter(gone).filter(|job| job.state != JobState::Submitting && !queue.checking.contains(&job.id)).cloned().collect()
        };
        for job in &orphans {
            self.finish(job, JobState::Failed { error: "The account this job belongs to was removed from the app.".into() });
        }
        !orphans.is_empty()
    }

    fn due_for_check(&self, config: &RunnerConfig, now: i64) -> Vec<Job> {
        let queue = self.shared.queue();
        let room = MAX_CHECKS.saturating_sub(queue.checking.len());
        queue
            .jobs
            .iter()
            .filter(|job| matches!(job.state, JobState::Running { .. }) && config.serves(job))
            .filter(|job| !queue.checking.contains(&job.id) && queue.next_poll.get(&job.id).is_none_or(|at| *at <= now))
            .take(room)
            .cloned()
            .collect()
    }

    fn next_to_submit(&self, config: &RunnerConfig, now: i64) -> Option<Job> {
        if self.stopping() || self.api.health().outage.is_some() {
            return None;
        }
        let writes = self.api.rate_status().writes;
        let wait = writes.reset_at.saturating_mul(1000).saturating_sub(now);
        if writes.limit > 0 && writes.remaining == 0 && (1..=MAX_BUDGET_WAIT_MS).contains(&wait) {
            return None;
        }
        let queue = self.shared.queue();
        if queue.paused {
            return None;
        }
        let active = queue.jobs.iter().filter(|job| job.state.is_active() && config.serves(job)).count();
        if active >= config.generation.parallel_jobs as usize {
            return None;
        }
        let ready = |job: &&Job| job.state == JobState::Queued && config.serves(job) && queue.retry_at.get(&job.id).is_none_or(|at| *at <= now);
        queue.jobs.iter().find(ready).cloned()
    }

    /// Whether the job is still there and not cancelled.
    fn still_wanted(&self, id: JobId) -> bool {
        self.shared.queue().job(id).is_some_and(|job| !job.state.is_finished())
    }

    /// Changes a job's state unless the user cancelled it meanwhile. Returns whether it changed.
    fn set_state(&self, id: JobId, state: JobState) -> bool {
        let changed = {
            let mut queue = self.shared.queue();
            match queue.job_mut(id) {
                Some(job) if job.state != JobState::Cancelled => {
                    job.enter(state, now_millis());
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
        {
            let mut queue = self.shared.queue();
            queue.next_poll.remove(&job.id);
            queue.retry_at.remove(&job.id);
        }
        if let Ok(mut delivered) = self.delivered.lock() {
            delivered.remove(&job.id);
        }
        let (ok, images, error) = match &state {
            // A result saved only as a file (a watch folder's output) is one result too.
            JobState::Done { images, .. } => (true, images.len().max(1), None),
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
        // On disk before it goes out: if the app dies now, the next start must not send (and pay
        // for) it again.
        if !self.persist() {
            let reason =
                "The queue could not be saved (is the disk full?), so nothing is sent: it might be paid for twice. Resume the queue to try again.";
            self.set_state(job.id, JobState::Held { reason: reason.into() });
            let _ = self.events.send(Event::Notice(Notice::error("Jobs on hold", reason)));
            return;
        }
        let job = match self.with_current_original(job) {
            Some(job) => job,
            None => return,
        };
        let job = crate::cloud_folder::with_cloud_folder(job, self.api.as_ref(), &self.shared.cloud_folder, &config.cloud_folder, &config.profile_id);
        let ready = match self.prepare(&job) {
            Ok(ready) => ready,
            // Nothing was sent, so nothing was charged, whatever went wrong.
            Err(error) => {
                let passing = error.is_outage() || error.is_retryable();
                if !(passing && self.try_later(&job, &error)) {
                    self.finish(&job, JobState::Failed { error: describe_api_error(&error) });
                }
                return;
            }
        };
        if !job.estimate.exact {
            self.look_at_balance(&config.profile_id);
        }
        // Looking up the folder and fetching the input pictures takes a while when Supermachine is
        // slow, and nothing is sent yet: the job waits if the app closes, Supermachine is gone, or
        // another account came into use (which would pay for this one's job).
        if self.stopping() || self.api.health().outage.is_some() || !self.shared.config().serves(&job) {
            self.set_state(job.id, JobState::Queued);
            return;
        }
        if !self.still_wanted(job.id) {
            return;
        }
        let answer = match &ready {
            Ready::Classic(request) => self.api.generate(request),
            Ready::Gem(request) => self.api.generate_gem(request),
            Ready::Tool(request) => self.api.tool(request),
        };
        match answer {
            Ok(submitted) => {
                let now = now_millis();
                // A premium task id lets later work on its results continue it (previousTaskId).
                if let Some(task) = submitted.task_id.as_ref().filter(|task| !task.is_empty()) {
                    let mut queue = self.shared.queue();
                    if let Some(stored) = queue.job_mut(job.id)
                        && let Value::Object(params) = &mut stored.params
                    {
                        params.insert("taskId".into(), Value::from(task.clone()));
                        queue.dirty = true;
                    }
                }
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
                self.persist();
                self.record_spend(&job, &submitted, config);
            }
            Err(error) => {
                if self.refused_by_model(&job, &error) || (error.is_retryable() && self.try_later(&job, &error)) {
                    return;
                }
                let mut why = describe_api_error(&error);
                // Never sent again on its own: Supermachine may have charged it already. (An answer
                // that cannot be read came after it was accepted.)
                if matches!(error, ApiError::Server { .. } | ApiError::NoAnswer(_) | ApiError::Decode(_) | ApiError::TooLarge(_)) {
                    why = format!("{why} {MAYBE_CHARGED}");
                }
                self.finish(&job, JobState::Failed { error: why });
            }
        }
    }

    /// Looks after a watch folder's job whose picture was replaced since it was found. When the newer
    /// picture has a job of its own, this one is cancelled; when the watcher may still report it,
    /// this one waits a little; else (it was replaced while the app was closed, say) this job takes
    /// the picture as it is now. `None`: not to be sent now.
    fn with_current_original(&self, job: Job) -> Option<Job> {
        let Some(mut delivery) = Delivery::of(&job).filter(|delivery| !delivery.source_unchanged()) else { return Some(job) };
        let newer =
            |other: &Job| other.id > job.id && !other.state.is_finished() && Delivery::of(other).is_some_and(|it| it.source == delivery.source);
        if self.shared.queue().jobs.iter().any(newer) {
            self.finish(&job, JobState::Cancelled);
            let notice =
                Notice::info("Watch folder", format!("{}: the picture was replaced before its turn; the newer one is processed.", job.label));
            let _ = self.events.send(Event::Notice(notice));
            return None;
        }
        if delivery.source_is_fresh(WATCHER_HAS_SAID) {
            self.shared.queue().retry_at.insert(job.id, now_millis() + WATCH_RETRY_MS);
            self.set_state(job.id, JobState::Queued);
            return None;
        }
        delivery.restamp();
        let mut queue = self.shared.queue();
        let stored = queue.job_mut(job.id)?;
        if let Value::Object(params) = &mut stored.params {
            params.insert(crate::watch::PARAM.into(), serde_json::to_value(&delivery).unwrap_or_default());
        }
        let job = stored.clone();
        queue.dirty = true;
        Some(job)
    }

    /// Puts a job that could not be sent back in the queue for a later try. Returns false when it
    /// was tried often enough.
    fn try_later(&self, job: &Job, error: &ApiError) -> bool {
        {
            let mut queue = self.shared.queue();
            let attempts = queue.job(job.id).map_or(0, |job| job.attempts) + 1;
            if let Some(stored) = queue.job_mut(job.id) {
                stored.attempts = attempts;
            }
            if attempts >= MAX_ATTEMPTS {
                return false;
            }
            let wait = match error {
                ApiError::RateLimited { retry_after_secs } => *retry_after_secs as i64 * 1000,
                _ => 4000 * i64::from(attempts),
            };
            queue.retry_at.insert(job.id, now_millis() + wait);
        }
        self.set_state(job.id, JobState::Queued);
        true
    }

    /// Handles the two refusals the model listing does not predict (nothing was charged):
    /// more images than the model renders per request (the job is split and sent again) and a
    /// listed model the API does not know (the job fails with a clear reason). The session
    /// learns both. Returns whether the error was one of them.
    fn refused_by_model(&self, job: &Job, error: &ApiError) -> bool {
        let ApiError::Invalid { message, .. } = error else { return false };
        let Some(model) = job.model_id.clone() else { return false };
        if let Some(max) = max_images_in(message) {
            let JobRequest::Classic { request, .. } = &job.request else { return false };
            if request.count <= max {
                return false;
            }
            let mut parts = crate::planning::split_job(job.clone(), max).into_iter();
            {
                let mut queue = self.shared.queue();
                let Some(stored) = queue.job_mut(job.id) else { return true };
                if stored.state == JobState::Cancelled {
                    return true;
                }
                if let Some(first) = parts.next() {
                    *stored = Job { id: job.id, state: JobState::Queued, ..first };
                }
                let mut after = job.id;
                for part in parts {
                    after = queue.insert_after(after, Job { state: JobState::Queued, ..part });
                }
                queue.dirty = true;
            }
            let _ = self.events.send(Event::ModelLimit { model, max_images: max });
            let _ = self.events.send(Event::JobChanged);
            self.shared.wake();
            return true;
        }
        if message.trim().eq_ignore_ascii_case("model not found") {
            let _ = self.events.send(Event::ModelUnavailable { model });
            let title = if job.model_title.is_empty() { "This model".to_owned() } else { job.model_title.clone() };
            self.finish(
                job,
                JobState::Failed {
                    error: format!(
                        "Supermachine does not offer {title} through its API at the moment (it answers \"model not found\"). Nothing was charged; choose another model."
                    ),
                },
            );
            return true;
        }
        false
    }

    /// Where only the balance will tell what a job cost, it has to be the balance right before it:
    /// what was spent on supermachine.art meanwhile is not this job's.
    fn look_at_balance(&self, profile: &str) {
        match self.api.account() {
            Ok(account) => {
                self.shared.note_balance(profile, Some(account.credits), Some(account.gems));
            }
            // The price known at least counts then.
            Err(error) => {
                log::debug!("no balance before a job without a fixed price: {error}");
                self.shared.forget_balance(profile);
            }
        }
    }

    /// What the job was charged: Supermachine's own figure where it names one, the price list
    /// where that is exact, else what left the balance (at least the price known).
    fn charged(&self, job: &Job, submitted: &Submitted, profile: &str) -> Cost {
        let listed = job.estimate.cost;
        let before = self.shared.note_balance(profile, submitted.credits_remaining, submitted.gems_remaining);
        let taken = |listed: f64, before: Option<f64>, left: Option<f64>| match (before, left) {
            (Some(before), Some(left)) if !job.estimate.exact && listed > 0.0 => (before - left).max(listed),
            _ => listed,
        };
        Cost {
            credits: submitted.credits_cost.unwrap_or_else(|| taken(listed.credits, before.map(|cost| cost.credits), submitted.credits_remaining)),
            gems: taken(listed.gems, before.map(|cost| cost.gems), submitted.gems_remaining),
        }
    }

    fn record_spend(&self, job: &Job, submitted: &Submitted, config: &RunnerConfig) {
        let cost = self.charged(job, submitted, &config.profile_id);
        let event = SpendEvent {
            at: now_millis(),
            profile_id: config.profile_id.clone(),
            kind: job.request.spend_kind(),
            model_title: job.model_title.clone(),
            credits: cost.credits,
            gems: cost.gems,
            images: job.expected,
        };
        let recorded = self.library.record_spend(&event);
        if let Err(error) = &recorded {
            log::warn!("couldn't record spending: {error}");
        }
        {
            let mut queue = self.shared.queue();
            if let Some(stored) = queue.job_mut(job.id) {
                // Also for a job that was cancelled while it was sent: it was accepted.
                stored.timing.started_at.get_or_insert(now_millis());
                stored.timing.charged = Some(cost);
                stored.timing.spend = recorded.ok();
                queue.dirty = true;
            }
        }
        if let Some(model) = &job.model_id
            && let Err(error) = self.library.touch_model(model)
        {
            log::warn!("couldn't record model use: {error}");
        }
        let _ = self.events.send(Event::Spent { cost, credits_left: submitted.credits_remaining, gems_left: submitted.gems_remaining });
    }

    /// Books back what Supermachine refunds: `failed` of the `total` results of a job it accepted.
    fn refund(&self, job: &Job, failed: usize, total: usize) {
        if failed == 0 || total == 0 {
            return;
        }
        let share = failed.min(total) as f64 / total as f64;
        let charged = {
            let mut queue = self.shared.queue();
            let Some(stored) = queue.job_mut(job.id) else { return };
            let Some(charged) = stored.timing.charged.filter(|_| !stored.timing.refunded) else { return };
            stored.timing.charged = Some(charged * (1.0 - share));
            stored.timing.refunded = true;
            queue.dirty = true;
            charged
        };
        // Noted before it is booked: if the app ends in between, it is not booked back twice.
        self.persist();
        let back = charged * share;
        if back.is_zero() {
            return;
        }
        if let Some(spend) = job.timing.spend
            && let Err(error) = self.library.refund_spend(spend, back, u32::try_from(failed).unwrap_or(u32::MAX))
        {
            log::warn!("couldn't book back a refund: {error}");
        }
        let _ = self.events.send(Event::Refunded { cost: back, profile: job.profile_id.clone() });
    }

    /// The library image this job continues, for `previousBatchId` / `previousTaskId`: the
    /// batch it came from on Supermachine and the premium task that made it.
    fn chained_from(&self, job: &Job) -> (Option<RemoteId>, Option<String>) {
        let Some(parent) = job.parent.and_then(|id| self.library.get(id).ok().flatten()) else { return (None, None) };
        // Old gallery items carry batch 0: that links to nothing. A batch another job still waits
        // for is not continued either: each would take the other's pictures for its own.
        let taken = |batch: &RemoteId| self.shared.queue().jobs.iter().any(|other| other.id != job.id && batch_of(&other.state) == Some(batch));
        let batch = parent.batch_id.filter(|batch| !batch.is_empty() && batch.as_str() != "0" && !taken(batch));
        let task = parent.params.get("taskId").and_then(Value::as_str).filter(|task| !task.is_empty()).map(str::to_owned);
        (batch, task)
    }

    /// The job's request with its input images read and encoded. Nothing paid is sent here.
    fn prepare(&self, job: &Job) -> Result<Ready, ApiError> {
        match &job.request {
            JobRequest::Classic { request, img2img, controlnet } => {
                let mut request = request.clone();
                if request.previous_batch_id.is_none() {
                    request.previous_batch_id = self.chained_from(job).0;
                }
                // A chained request adds its pictures to that batch: what is there now is not
                // this job's result. Without that list the request goes out unchained.
                if let Some(previous) = request.previous_batch_id.clone()
                    && !self.remember_existing(job, &previous, false)
                {
                    request.previous_batch_id = None;
                }
                if let Some(source) = img2img {
                    let strength = request.img2img.as_ref().map_or(0.6, |input| input.strength);
                    request.img2img = Some(Img2Img { image: self.encode(source)?, strength });
                }
                if let Some(source) = controlnet {
                    let kind = request.controlnet.as_ref().map_or_else(|| "canny".to_owned(), |control| control.kind.clone());
                    request.controlnet = Some(ControlNet { image: self.encode(source)?, module_id: 1, kind });
                }
                Ok(Ready::Classic(request))
            }
            JobRequest::Gem { request, video } => {
                let mut request = request.clone();
                if request.previous_task_id.is_none() {
                    let (batch, task) = self.chained_from(job);
                    // As above: the earlier task's batch may get the new results too.
                    request.previous_task_id = task.filter(|_| batch.as_ref().is_some_and(|batch| self.remember_existing(job, batch, *video)));
                }
                let mut values = Map::new();
                for (name, value) in std::mem::take(&mut request.form_values) {
                    values.insert(name, self.encode_value(value)?);
                }
                request.form_values = values;
                Ok(Ready::Gem(request))
            }
            JobRequest::Tool { request, image, second_image } => {
                let mut request = request.clone();
                request.image = self.encode(image)?;
                if let Some(second) = second_image {
                    request.second_image = Some(self.encode(second)?);
                }
                Ok(Ready::Tool(request))
            }
        }
    }

    /// Notes in the job which results `batch` holds before a request chained to it is sent, so
    /// polling leaves them out. Returns false when the batch could not be listed, or is so full
    /// that new results might not show.
    fn remember_existing(&self, job: &Job, batch: &RemoteId, video: bool) -> bool {
        let items = if video { self.video_items(batch) } else { self.image_items(batch) };
        let Some(items) = items.ok().filter(|items| items.len() < BATCH_FULL) else { return false };
        let ids: Vec<Value> = items.into_iter().map(|item| Value::from(item.remote_id.0)).collect();
        let mut queue = self.shared.queue();
        let Some(stored) = queue.job_mut(job.id) else { return false };
        if !stored.params.is_object() {
            stored.params = Value::Object(Map::new());
        }
        if let Value::Object(params) = &mut stored.params {
            params.insert(EXISTING_KEY.into(), Value::Array(ids));
        }
        queue.dirty = true;
        true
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

    /// Looks how a running job is doing; fetches its results when they are there.
    fn check(&self, job: Job, config: &RunnerConfig) {
        let JobState::Running { batch_id, since } = job.state.clone() else { return };
        let interval = i64::from(if config.poll_now {
            0
        } else if job.request.is_video() {
            config.generation.video_poll_secs
        } else {
            config.generation.poll_secs
        });
        let schedule = |delay_ms: i64| {
            self.shared.queue().next_poll.insert(job.id, now_millis() + delay_ms);
        };
        // Time Supermachine was away does not count against the job.
        let counted_from = since.max(self.shared.recovered_at.load(Ordering::Relaxed));
        let patience_ms = i64::from(config.generation.timeout_minutes) * 60_000;
        let out_of_time = || now_millis() - counted_from > patience_ms;
        let items = if job.request.is_video() { self.video_items(&batch_id) } else { self.image_items(&batch_id) };
        // Another account came into use while this asked: its key sees none of this job's results.
        if !self.shared.config().serves(&job) {
            return;
        }
        let mut items = match items {
            Ok(items) => items,
            Err(error) if !error.is_outage() && out_of_time() => {
                self.finish(&job, JobState::Failed { error: format!("Gave up checking this job: {}", describe_api_error(&error)) });
                return;
            }
            Err(error) => {
                schedule(match &error {
                    ApiError::RateLimited { retry_after_secs } => *retry_after_secs as i64 * 1000,
                    _ => interval * 2000,
                });
                return;
            }
        };
        // A chained job's batch also lists what was in it before (see `remember_existing`).
        let existing: Vec<&str> =
            job.params.get(EXISTING_KEY).and_then(Value::as_array).map(|ids| ids.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        items.retain(|item| !existing.contains(&item.remote_id.as_str()));
        let unfinished = items.iter().filter(|item| matches!(item.status, RemoteStatus::Generating | RemoteStatus::Unknown)).count();
        let completed: Vec<&Item> = items.iter().filter(|item| item.status == RemoteStatus::Completed && item.url.is_some()).collect();
        if items.is_empty() || unfinished > 0 {
            if !out_of_time() {
                schedule(interval * 1000);
                return;
            }
            // Out of time, but what is ready was paid for too: that is fetched below.
            if completed.is_empty() {
                let minutes = config.generation.timeout_minutes;
                let error = format!("Supermachine did not finish within {minutes} minutes. The results may still appear in your cloud gallery.");
                self.finish(&job, JobState::Failed { error });
                return;
            }
        }
        if !self.set_state(job.id, JobState::Downloading { batch_id: batch_id.clone() }) {
            return;
        }
        // A watch folder's job delivers where the folder says (watch.rs).
        let delivery = Delivery::of(&job);
        let mut fetched = self.fetch(&job, &completed, items.len(), delivery.as_ref(), config);
        if !fetched.stored.is_empty() {
            let _ = self.events.send(Event::LibraryChanged);
        }
        if !self.still_wanted(job.id) || (self.stopping() && fetched.missing > 0) {
            return;
        }
        if fetched.again && !out_of_time() {
            log::debug!("{}: {} of {} results not downloaded yet; trying again", job.label, fetched.missing, completed.len());
            schedule(if config.poll_now { 0 } else { DOWNLOAD_RETRY_MS });
            self.set_state(job.id, JobState::Running { batch_id, since });
            return;
        }
        let first_error = items.iter().find_map(|item| item.error.clone());
        let (total, failed) = (items.len(), items.len() - completed.len() - unfinished);
        self.refund(&job, failed, total);
        if fetched.stored.is_empty() && fetched.saved.is_empty() {
            let error = fetched.error.or(first_error).unwrap_or_else(|| "Supermachine reported the job as failed without a reason.".to_owned());
            self.finish(&job, JobState::Failed { error });
            return;
        }
        let mut lines = Vec::new();
        if let Some(delivery) = &delivery {
            lines.push(self.deliver(delivery, &fetched.stored, &mut fetched.saved));
        }
        // Some of a set came, some did not: say so.
        if failed > 0 {
            lines.push(format!("{failed} of {total} failed: {}.", first_error.as_deref().unwrap_or("no reason given").trim_end_matches('.')));
        }
        if unfinished > 0 {
            lines.push(format!("{unfinished} of {total} did not finish in time and may still appear in your cloud gallery."));
        }
        if let Some(error) = fetched.error.filter(|_| fetched.missing > 0) {
            lines.push(format!("{} of {total} not saved here (look in your cloud gallery): {error}", fetched.missing));
        }
        lines.retain(|line| !line.is_empty());
        self.finish(&job, JobState::Done { images: fetched.stored, text: (!lines.is_empty()).then(|| lines.join(" ")) });
    }

    /// Downloads the finished results of a job into the library or its watch folder's output.
    /// `results`: how many the job was charged for, also those that failed: each picture carries its
    /// share of the price.
    fn fetch(&self, job: &Job, completed: &[&Item], results: usize, delivery: Option<&Delivery>, config: &RunnerConfig) -> Fetched {
        let mut fetched = Fetched::default();
        for (index, item) in completed.iter().enumerate() {
            if self.stopping() || !self.still_wanted(job.id) {
                fetched.missing += completed.len() - index;
                break;
            }
            // Already in the library (a download finished before the app closed): no second copy.
            if let Ok(Some(known)) = self.library.by_remote_id(&item.remote_id) {
                fetched.stored.push(known.id);
                continue;
            }
            let outcome = match delivery.filter(|delivery| !delivery.library) {
                Some(delivery) => self.save_once(job, item, delivery).map(|path| fetched.saved.push(path)),
                None => self.store(job, item, (index, completed.len()), results, config).map(|id| fetched.stored.push(id)),
            };
            if let Err(error) = outcome {
                fetched.missing += 1;
                fetched.again |= error.passing;
                fetched.error = Some(error.message);
            }
        }
        fetched
    }

    /// [`Worker::save_output`], unless an earlier check of this job saved this result already.
    fn save_once(&self, job: &Job, item: &Item, delivery: &Delivery) -> Result<PathBuf, NotFetched> {
        let before = self.delivered.lock().ok().and_then(|delivered| delivered.get(&job.id)?.get(&item.remote_id).cloned());
        if let Some(path) = before {
            return Ok(path);
        }
        let path = self.save_output(job, item, delivery)?;
        if let Ok(mut delivered) = self.delivered.lock() {
            delivered.entry(job.id).or_default().insert(item.remote_id.clone(), path.clone());
        }
        Ok(path)
    }

    fn image_items(&self, batch: &RemoteId) -> Result<Vec<Item>, ApiError> {
        let page = self.api.images(&ImageQuery { batch_id: Some(batch.clone()), folder_id: None, page: 1, per_page: BATCH_PAGE })?;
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

    fn download(&self, url: &str) -> Result<Vec<u8>, NotFetched> {
        self.api.download(url, MAX_DOWNLOAD_BYTES).map_err(|error| NotFetched {
            message: format!("Couldn't download the result: {}", describe_download_error(&error)),
            passing: error.is_outage() || matches!(error, ApiError::RateLimited { .. }),
        })
    }

    /// Downloads one result and files it in the library.
    fn store(&self, job: &Job, item: &Item, (index, count): (usize, usize), results: usize, config: &RunnerConfig) -> Result<ImageId, NotFetched> {
        let url = item.url.clone().unwrap_or_default();
        let bytes = self.download(&url)?;
        let share = 1.0 / results.max(1) as f64;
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
            cost_credits: job.timing.charged.unwrap_or(job.estimate.cost).credits * share,
            cost_gems: job.timing.charged.unwrap_or(job.estimate.cost).gems * share,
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
            return self.library.add_video(&bytes, extension, still.as_deref(), record).map(|stored| stored.id).map_err(NotFetched::for_good);
        }
        let options = AddOptions { embed_metadata: config.embed_metadata, extension_hint: None };
        self.library.add(&bytes, record, &options).map(|stored| stored.id).map_err(NotFetched::for_good)
    }

    /// Saves the queue if it changed (and is this session's to save). Returns false when that
    /// failed: what is on disk is older than what is here.
    pub fn persist(&self) -> bool {
        if !self.shared.owns_queue.load(Ordering::Relaxed) {
            return true;
        }
        let _one_at_a_time = self.shared.saving.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let jobs = {
            let mut queue = self.shared.queue();
            if !queue.dirty {
                return true;
            }
            queue.dirty = false;
            queue.persistable()
        };
        let saved = serde_json::to_string(&jobs)
            .map_err(|error| error.to_string())
            .and_then(|json| self.library.cache_put(crate::ownership::SAVED, &json).map_err(|error| error.to_string()));
        if let Err(error) = &saved {
            log::warn!("couldn't save the queue: {error}");
            self.shared.queue().dirty = true;
        }
        saved.is_ok()
    }

    // --- Watch folder results ------------------------------------------------------------------

    /// A watch folder result kept out of the library: downloaded and saved straight into the
    /// output folder under the folder's file-name template.
    fn save_output(&self, job: &Job, item: &Item, delivery: &Delivery) -> Result<PathBuf, NotFetched> {
        let dir = delivery.output_dir().ok_or_else(|| NotFetched::for_good("The watch folder has no output folder."))?;
        std::fs::create_dir_all(&dir)
            .map_err(|error| NotFetched::for_good(format!("Couldn't create the output folder {}: {error}", dir.display())))?;
        let bytes = self.download(item.url.as_deref().unwrap_or_default())?;
        let extension = superimage_library::sniff_extension(&bytes).unwrap_or("png");
        let (date, time) = superimage_library::local_date_time(now_millis());
        let fields = NameFields {
            prompt: item.prompt.clone(),
            model: job.model_title.clone(),
            seed: item.seed,
            width: item.width,
            height: item.height,
            date,
            time,
            id: item.remote_id.to_string(),
            name: String::new(),
            tool: naming::tool_name(job.request.media_kind()).to_owned(),
        };
        let name = crate::watch::output_name(delivery, fields, self.next_number(&dir), extension);
        superimage_library::save_file(&dir, &name, SaveSource::Bytes(&bytes)).map_err(|error| NotFetched::for_good(error.message))
    }

    /// Saves copies of a watch folder job's library results into its output folder, then deals
    /// with the original once the result is everywhere it should be. Returns what happened, for
    /// the job's result line (empty when there is nothing to say).
    fn deliver(&self, delivery: &Delivery, stored: &[ImageId], saved: &mut Vec<PathBuf>) -> String {
        let mut lines = Vec::new();
        if delivery.library
            && let Some(dir) = delivery.output_dir()
        {
            if let Err(error) = std::fs::create_dir_all(&dir) {
                lines.push(format!("Couldn't create the output folder {}: {error}", dir.display()));
            }
            for id in stored {
                let Ok(Some(image)) = self.library.get(*id) else { continue };
                let extension = Path::new(&image.file).extension().map(|extension| extension.to_string_lossy().into_owned()).unwrap_or_default();
                let name = crate::watch::output_name(delivery, superimage_library::name_fields(&image), self.next_number(&dir), &extension);
                match superimage_library::save_file(&dir, &name, SaveSource::File(&self.library.file_path(&image))) {
                    Ok(path) => saved.push(path),
                    Err(error) => lines.push(format!("Not saved in the output folder: {}", error.message)),
                }
            }
        }
        match saved.as_slice() {
            [] => {}
            [one] => lines.insert(0, format!("Saved as {}.", one.display())),
            many => lines.insert(0, format!("{} files saved in {}.", many.len(), delivery.output.trim())),
        }
        // The original goes only once the result is everywhere it should be.
        let delivered = (!delivery.library || !stored.is_empty()) && (delivery.output_dir().is_none() || !saved.is_empty());
        if delivered {
            match crate::watch::finish_original(delivery, &self.library) {
                Ok(Some(text)) => lines.push(text),
                Ok(None) => {}
                Err(error) => lines.push(error),
            }
        }
        lines.join(" ")
    }

    /// The next `{n}` for a file in `dir`: it starts after the files already there.
    fn next_number(&self, dir: &Path) -> usize {
        let Ok(mut numbers) = self.watch_numbers.lock() else { return 1 };
        let next = numbers.entry(dir.to_path_buf()).or_insert_with(|| std::fs::read_dir(dir).map_or(0, Iterator::count) + 1);
        let current = *next;
        *next += 1;
        current
    }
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

/// N from the API's "<model> renders at most N images per request".
pub(crate) fn max_images_in(message: &str) -> Option<u32> {
    let lower = message.to_lowercase();
    if !lower.contains("images per request") {
        return None;
    }
    let rest = &lower[lower.find("at most ")? + "at most ".len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|max| *max > 0)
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

/// The same for a file download: it comes from a file server, not from Supermachine's API.
fn describe_download_error(error: &ApiError) -> String {
    match error {
        ApiError::Network(why) => format!("the file server could not be reached ({why})"),
        ApiError::NoAnswer(why) => format!("the file server stopped answering ({why})"),
        ApiError::Server { message, .. } => message.clone(),
        other => describe_api_error(other),
    }
}

/// What the jobs not sent yet will take from `profile`'s balance (one being sent counts: its
/// answer says whether it is paid). Jobs under way are paid already; those on hold are checked
/// again when the queue is resumed, and until then they stand in nobody's way.
pub(crate) fn unpaid_cost(queue: &QueueState, profile: &str) -> Cost {
    let unpaid = |job: &&Job| matches!(job.state, JobState::Queued | JobState::Submitting);
    queue.jobs.iter().filter(unpaid).filter(|job| job.profile_id.is_empty() || job.profile_id == profile).map(|job| job.estimate.cost).sum()
}

/// Total estimated cost of unfinished jobs.
pub(crate) fn pending_cost(queue: &QueueState) -> Cost {
    queue.jobs.iter().filter(|job| !job.state.is_finished()).map(|job| job.estimate.cost).sum()
}
