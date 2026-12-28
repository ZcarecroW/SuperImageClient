//! Cloud sync: connections that copy the Supermachine gallery to this computer, one way (the API
//! cannot upload), and the cache of cloud pictures.
//!
//! - Commands `sync.list | add | update | remove | run | stop` and `cache.status | clear`.
//! - [`tick`]: the window calls it every frame. It runs the automatic connections of the active
//!   account at start, every [`AUTO_INTERVAL_MINUTES`] and after generating (once the queue is
//!   idle), one run at a time, in a background task, and keeps the cache within its limit.
//! - A run lists the synced cloud folders page by page within the read budget (it leaves
//!   [`READ_RESERVE`] reads of every minute to the queue), copies what is new, moves copies whose
//!   picture moved to another folder and, for mirroring connections, sends copies whose picture is
//!   gone to the recycle bin. What a connection delivered is kept per connection
//!   ([`SyncManifest`] in the library's cache table): a copy the user deleted is not made again.
//! - A run is a cloud task: an account change cancels it, and every answer that arrives after
//!   the cancellation is dropped, so one account's gallery never reaches another's copies.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use superimage_api::{Api, ApiError, ImageQuery, RateBudget};
use superimage_core::naming::{self, NameFields};
use superimage_core::remote::{Folder, FolderSort, RemoteImage};
use superimage_core::settings::WatchFolder;
use superimage_core::sync::{
    self as plan_sync, AUTO_INTERVAL_MINUTES, SyncConnection, SyncDeletions, SyncManifest, SyncReport, SyncTarget, SyncedItem,
};
use superimage_core::{ImageId, JobId, JobState, RemoteId, now_millis};
use superimage_library::{CacheUsage, DiskCache, SaveSource, name_fields, save_file};

use crate::commands::{CLOUD_FOLDERS, CommandSpec, Params, always, needs_key};
use crate::commands::{Downloader, Hiccups, Remote, Trouble};
use crate::runner::Shared;
use crate::tasks::{TaskId, TaskKind, TaskOutput};
use crate::{CommandError, Session};

/// The folder id a job (or `draft.set {folderId}`) uses to say "outside folders".
pub use crate::cloud_folder::NO_FOLDER as NO_CLOUD_FOLDER;

pub const SYNC_LIST: &str = "sync.list";
pub const SYNC_ADD: &str = "sync.add";
pub const SYNC_UPDATE: &str = "sync.update";
pub const SYNC_REMOVE: &str = "sync.remove";
pub const SYNC_RUN: &str = "sync.run";
pub const SYNC_STOP: &str = "sync.stop";
pub const CACHE_STATUS: &str = "cache.status";
pub const CACHE_CLEAR: &str = "cache.clear";

/// Reads of every minute a sync leaves to the queue (status checks of running jobs).
pub const READ_RESERVE: u32 = 20;
/// Pictures per gallery page: the most the API sends.
const PER_PAGE: u32 = 100;
/// The most pages listed of one folder (10,000 pictures).
const MAX_PAGES: u32 = 100;
/// The first automatic run waits this long after the window opened.
const START_DELAY: Duration = Duration::from_secs(8);
/// After a generation finished, the automatic run waits this long for more results.
const AFTER_GENERATION_DELAY: Duration = Duration::from_secs(20);
/// How often [`tick`] looks at the clock and the queue.
const TICK_INTERVAL: Duration = Duration::from_secs(1);
/// Most pictures a mirroring run asks for one by one before it recycles their copies; the rest
/// waits for the next run.
const MAX_GONE_CHECKS: usize = 200;
/// The manifest is saved after this many new copies (a crash repeats at most this many).
const SAVE_EVERY: usize = 20;
/// Bytes in a MB of the cache setting.
const MB: u64 = 1024 * 1024;

/// What the sync panel says about pictures outside folders.
pub const OUTSIDE_FOLDERS_NOTE: &str = "Pictures outside folders are not synced: Supermachine lists only the 10 newest of them. Move older pictures into a folder on supermachine.art to sync them.";

const fn spec(
    id: &'static str,
    label: &'static str,
    help: &'static str,
    params: &'static str,
    query: bool,
    run: crate::commands::Run,
) -> CommandSpec {
    CommandSpec { id, label, group: "Cloud", help, shortcut: None, params, query, spends: false, enabled: always, run }
}

pub(crate) const SPECS: &[CommandSpec] = &[
    spec(
        SYNC_LIST,
        "List sync connections",
        "The cloud sync connections of the active account, with their status, last and next run.",
        "{}",
        true,
        list,
    ),
    spec(
        SYNC_ADD,
        "Add a sync connection",
        "Adds a connection that copies the Supermachine gallery to this computer (one way: the API cannot upload). scope: all folders or chosen ones; target: the library or a folder (one subfolder per cloud folder); deletions: keep local copies or mirror them to the recycle bin; auto: at start, every 15 minutes and after generating.",
        "{name?, scope?: all|folders, folders?: [folder id], target?: library|folder, path?: absolute folder, deletions?: keep|mirror, auto?}",
        false,
        add,
    ),
    spec(
        SYNC_UPDATE,
        "Change a sync connection",
        "Changes a sync connection. A new target starts its copies afresh.",
        "{id, name?, scope?, folders?, target?, path?, deletions?, auto?}",
        false,
        update,
    ),
    spec(SYNC_REMOVE, "Remove a sync connection", "Removes a sync connection. The copies it made stay on this computer.", "{id}", false, remove),
    CommandSpec {
        enabled: needs_key,
        ..spec(SYNC_RUN, "Sync now", "Runs one sync connection now, or (no id) every connection of the active account.", "{id?}", false, run)
    },
    spec(SYNC_STOP, "Stop syncing", "Stops the running sync; what was copied stays.", "{}", false, stop),
    spec(
        CACHE_STATUS,
        "Cloud cache size",
        "How much disk space the cache of cloud pictures takes, and its limit (Settings → Library). Measuring a large cache the first time runs as a task.",
        "{}",
        true,
        cache_status,
    ),
    spec(
        CACHE_CLEAR,
        "Clear the cloud cache",
        "Deletes the cached cloud thumbnails and pictures; they are downloaded again when shown.",
        "{}",
        false,
        cache_clear,
    ),
];

// --- State -----------------------------------------------------------------------------------

/// A connection's state, as the window and scripts see it.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub running: bool,
    /// What it does now ("Listing Trips", "Copying 12 of 40").
    pub phase: String,
    pub done: u64,
    pub total: u64,
    /// Unix ms when the last run ended (0: never).
    pub last_run: i64,
    pub last_report: Option<SyncReport>,
}

/// What is kept of a connection's last run between starts.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct LastRun {
    at: i64,
    report: Option<SyncReport>,
}

type Statuses = Arc<Mutex<BTreeMap<String, SyncStatus>>>;

/// How often what a connection delivered was forgotten (another target, removed), by connection: a
/// run from before that must not write its record any more. Held while a record is written or
/// removed, which can take a moment: the statuses, read by the window in every frame, are apart.
type Forgotten = Arc<Mutex<BTreeMap<String, u64>>>;

/// The session's sync state: statuses, the run in progress, the schedule.
#[derive(Default)]
pub struct SyncState {
    statuses: Statuses,
    forgotten: Forgotten,
    task: Option<TaskId>,
    /// The profile whose statuses were read from the library.
    loaded_for: Option<String>,
    /// Cloud tasks that are not listings (sync runs, downloads): the gallery shows no "loading"
    /// for them.
    background: HashSet<TaskId>,
    next_tick: Option<Instant>,
    opened: Option<Instant>,
    /// The account the schedule belongs to (`Session::cloud_epoch`).
    epoch: u64,
    started_once: bool,
    last_run: Option<Instant>,
    /// The newest finished job seen, and when a newer one appeared.
    newest_done: Option<JobId>,
    generated_at: Option<Instant>,
    /// The cache limit last applied, in bytes.
    cache_limit: u64,
    /// Cloud folders the queue created, as last seen.
    folders_created: u64,
}

impl SyncState {
    pub(crate) fn note_background(&mut self, task: TaskId) {
        self.background.insert(task);
    }

    fn statuses(&self) -> std::sync::MutexGuard<'_, BTreeMap<String, SyncStatus>> {
        self.statuses.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Whose sync connections a session without a profile but with `SUPERIMAGE_API_KEY` sees.
const ENVIRONMENT_OWNER: &str = "environment";

impl Session {
    /// Whose sync connections these are: the active profile, or the key from the environment
    /// when there is no profile (empty: no key at all).
    pub(crate) fn sync_owner(&self) -> String {
        let profile = self.active_profile_id();
        if profile.is_empty() && self.has_key() { ENVIRONMENT_OWNER.to_owned() } else { profile }
    }

    /// The sync connections of the active account.
    pub fn sync_connections(&self) -> Vec<SyncConnection> {
        let profile = self.sync_owner();
        self.settings.library.sync_connections.iter().filter(|connection| connection.profile_id == profile).cloned().collect()
    }

    /// A connection's state (running, progress, last run).
    pub fn sync_status(&self, id: &str) -> SyncStatus {
        self.sync.statuses().get(id).cloned().unwrap_or_default()
    }

    /// The sync run in progress, if any.
    pub fn sync_task(&self) -> Option<TaskId> {
        self.sync.task.filter(|task| self.task(*task).is_some_and(|record| record.outcome.is_none()))
    }

    /// When the next automatic run starts (Unix ms), if a connection runs on its own.
    pub fn sync_next_run(&self) -> Option<i64> {
        if !self.sync_connections().iter().any(|connection| connection.auto) || self.sync_task().is_some() {
            return None;
        }
        let now = Instant::now();
        let at = match (self.sync.started_once, self.sync.last_run, self.sync.opened) {
            (false, _, Some(opened)) => opened + START_DELAY,
            (_, Some(last), _) => last + auto_interval(),
            _ => now,
        };
        let at = self.sync.generated_at.map_or(at, |generated| at.min(generated + AFTER_GENERATION_DELAY));
        Some(now_millis() + i64::try_from(at.saturating_duration_since(now).as_millis()).unwrap_or(0))
    }

    /// How full the cache of cloud pictures is, when known without waiting.
    pub fn cache_usage(&self) -> Option<CacheUsage> {
        self.disk_cache().usage_now()
    }

    /// Whether a cloud listing (folders, pictures, videos) is on its way. Sync runs and
    /// downloads are cloud tasks too, but nothing waits for them to show the gallery.
    pub fn cloud_listing_busy(&self) -> bool {
        self.tasks().any(|task| task.kind == TaskKind::Cloud && task.outcome.is_none() && !self.sync.background.contains(&task.id))
    }

    fn disk_cache(&self) -> Arc<DiskCache> {
        DiskCache::at(&self.services.data_dir.join("cache"))
    }
}

fn auto_interval() -> Duration {
    Duration::from_secs(AUTO_INTERVAL_MINUTES * 60)
}

fn status_key(id: &str) -> String {
    format!("sync.{id}.last")
}

fn manifest_key(id: &str) -> String {
    format!("sync.{id}")
}

/// Where the records of connections that copy into a folder are (`<id>.json`), below the data
/// folder: such a connection goes on where it was when the library moves somewhere else.
const RECORDS_DIR: &str = "sync";

fn record_file(records: &Path, id: &str) -> PathBuf {
    records.join(format!("{}.json", naming::sanitize_file_name(id)))
}

// --- Schedule --------------------------------------------------------------------------------

/// Starts what is due. The window calls it every frame; it looks at most once a second.
pub fn tick(session: &mut Session) {
    let now = Instant::now();
    if session.sync.next_tick.is_some_and(|at| now < at) {
        return;
    }
    session.sync.next_tick = Some(now + TICK_INTERVAL);
    let opened = *session.sync.opened.get_or_insert(now);
    apply_cache_limit(session);
    let finished: Vec<TaskId> =
        session.sync.background.iter().copied().filter(|id| session.task(*id).is_none_or(|task| task.outcome.is_some())).collect();
    for id in finished {
        session.sync.background.remove(&id);
    }
    if session.sync_task().is_none() {
        session.sync.task = None;
    }
    // The queue made the app's cloud folder: a folder list on show gets it.
    let created = session.shared.cloud_folder.created();
    if created != session.sync.folders_created {
        session.sync.folders_created = created;
        if session.cloud.folders_loaded {
            let _ = session.execute(CLOUD_FOLDERS, &Value::Null);
        }
    }
    // Another account: its own schedule, from a run at start.
    if session.sync.epoch != session.cloud_epoch() {
        session.sync.epoch = session.cloud_epoch();
        session.sync.started_once = false;
        session.sync.last_run = None;
        session.sync.generated_at = None;
    }
    load_statuses(session);
    note_generations(session, now);
    // While Supermachine does not answer, a run could only report that; it starts once it is back.
    if !session.has_key() || session.sync.task.is_some() || session.health().outage.is_some() {
        return;
    }
    let auto: Vec<SyncConnection> =
        session.sync_connections().into_iter().filter(|connection| connection.auto && connection.problem().is_none()).collect();
    if auto.is_empty() {
        return;
    }
    let (running, waiting) = session.queue_counts();
    let due = if !session.sync.started_once {
        now >= opened + START_DELAY
    } else if session.sync.generated_at.is_some_and(|at| now >= at + AFTER_GENERATION_DELAY) && running + waiting == 0 {
        true
    } else {
        session.sync.last_run.is_some_and(|at| now >= at + auto_interval())
    };
    if due {
        start(session, auto);
    }
}

/// Notes when a job finished since the last look (a sync follows once the queue is idle).
fn note_generations(session: &mut Session, now: Instant) {
    let newest = session.shared.queue().jobs.iter().filter(|job| matches!(job.state, JobState::Done { .. })).map(|job| job.id).max();
    if newest > session.sync.newest_done {
        // The first look only learns what was there.
        if session.sync.newest_done.is_some() || session.sync.started_once {
            session.sync.generated_at = Some(now);
        }
        session.sync.newest_done = newest;
    }
}

/// Reads the last runs of the active account's connections (once per account).
fn load_statuses(session: &mut Session) {
    let profile = session.sync_owner();
    if session.sync.loaded_for.as_deref() == Some(profile.as_str()) {
        return;
    }
    session.sync.loaded_for = Some(profile);
    let library = session.services.library.clone();
    let connections = session.sync_connections();
    let mut statuses = session.sync.statuses();
    for connection in connections {
        let last: LastRun =
            library.cache_get(&status_key(&connection.id)).ok().flatten().and_then(|(json, _)| serde_json::from_str(&json).ok()).unwrap_or_default();
        let status = statuses.entry(connection.id.clone()).or_default();
        if !status.running && status.last_run == 0 {
            status.last_run = last.at;
            status.last_report = last.report;
        }
    }
}

/// Keeps the cache within the limit set in the settings.
fn apply_cache_limit(session: &mut Session) {
    let limit = u64::from(session.settings.library.cache_limit_mb) * MB;
    if limit == session.sync.cache_limit {
        return;
    }
    session.sync.cache_limit = limit;
    let cache = session.disk_cache();
    if cache.set_limit(limit) {
        session.start_task(TaskKind::Other("cache".into()), "Making room in the cloud cache", move |_| {
            let freed = cache.trim();
            Ok(TaskOutput::Done(json!({ "freed": freed })))
        });
    }
}

/// Starts one run over `connections`, one after the other.
fn start(session: &mut Session, connections: Vec<SyncConnection>) -> TaskId {
    {
        let mut statuses = session.sync.statuses();
        for connection in &connections {
            let status = statuses.entry(connection.id.clone()).or_default();
            status.running = true;
            status.phase = "Waiting".to_owned();
            status.done = 0;
            status.total = 0;
        }
    }
    let worker = Worker {
        downloader: Downloader::new(session, &[]),
        template: session.settings.export.name_template.clone(),
        statuses: session.sync.statuses.clone(),
        forgotten: session.sync.forgotten.clone(),
        shared: session.shared.clone(),
        records: session.services.data_dir.join(RECORDS_DIR),
    };
    let label = match connections.as_slice() {
        [one] => format!("Syncing {}", display_name(one)),
        _ => "Syncing the cloud gallery".to_owned(),
    };
    let id = session.start_task(TaskKind::Cloud, &label, move |cancel| {
        let mut answer = Vec::new();
        let mut changed = false;
        for connection in &connections {
            let (report, library_changed) = worker.run(connection, &cancel);
            changed |= library_changed;
            answer.push(json!({ "id": connection.id, "report": report }));
        }
        Ok(TaskOutput::Done(json!({ "connections": answer, "libraryChanged": changed })))
    });
    session.sync.task = Some(id);
    session.sync.background.insert(id);
    session.sync.started_once = true;
    session.sync.last_run = Some(Instant::now());
    session.sync.generated_at = None;
    id
}

/// The name shown for a connection: its own, or what it copies where.
pub fn display_name(connection: &SyncConnection) -> String {
    if !connection.name.is_empty() {
        return connection.name.clone();
    }
    match connection.target {
        SyncTarget::Library => "Cloud to library".to_owned(),
        SyncTarget::Folder => {
            let path = Path::new(connection.path.trim());
            let name = path.file_name().map_or_else(|| connection.path.clone(), |name| name.to_string_lossy().into_owned());
            format!("Cloud to {name}")
        }
    }
}

// --- Commands --------------------------------------------------------------------------------

fn connection_json(session: &Session, connection: &SyncConnection) -> Value {
    let mut value = serde_json::to_value(connection).unwrap_or_default();
    value["displayName"] = json!(display_name(connection));
    value["status"] = serde_json::to_value(session.sync_status(&connection.id)).unwrap_or_default();
    value["problem"] = json!(connection.problem());
    value
}

fn list(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    load_statuses(session);
    let connections: Vec<Value> = session.sync_connections().iter().map(|connection| connection_json(session, connection)).collect();
    Ok(json!({
        "connections": connections,
        "running": session.sync_task().is_some(),
        "nextRun": session.sync_next_run(),
        "note": OUTSIDE_FOLDERS_NOTE,
    }))
}

/// Reads the connection fields of `params` into `connection`.
fn read_fields(command: &'static str, params: &Value, connection: &mut SyncConnection) -> Result<(), CommandError> {
    let p = Params::new(command, params);
    let bad = |name: &'static str, expected: &'static str| CommandError::BadParam { command, name, expected };
    if let Some(name) = p.opt_str("name")? {
        connection.name = name;
    }
    if let Some(scope) = p.opt_str("scope")? {
        connection.scope = serde_json::from_value(json!(scope)).map_err(|_| bad("scope", "all or folders"))?;
    }
    if p.get("folders").is_some() {
        connection.folders = p.strings("folders")?.into_iter().map(RemoteId::from).collect();
    }
    if let Some(target) = p.opt_str("target")? {
        connection.target = serde_json::from_value(json!(target)).map_err(|_| bad("target", "library or folder"))?;
    }
    if p.get("path").is_some() {
        connection.path = p.opt_folder("path")?.map(|path| path.to_string_lossy().into_owned()).unwrap_or_default();
    }
    if let Some(deletions) = p.opt_str("deletions")? {
        connection.deletions = serde_json::from_value(json!(deletions)).map_err(|_| bad("deletions", "keep or mirror"))?;
    }
    connection.auto = p.bool_or("auto", connection.auto)?;
    connection.repair();
    if let Some(problem) = connection.problem() {
        return Err(CommandError::Failed(problem.to_owned()));
    }
    Ok(())
}

/// Refuses a target folder that a watch folder lies in: the copies would be new pictures there, and
/// what the tool makes of them comes back through the cloud.
fn check_not_watched(connection: &SyncConnection, watched: &[WatchFolder]) -> Result<(), CommandError> {
    let path = Path::new(connection.path.trim());
    let watched = watched.iter().find(|folder| folder.enabled && crate::watch::inside(Path::new(folder.path.trim()), path));
    match watched.filter(|_| connection.target == SyncTarget::Folder) {
        Some(folder) => {
            Err(CommandError::Failed(format!("{} is a watch folder: every copy would be processed. Choose another folder.", folder.path.trim())))
        }
        None => Ok(()),
    }
}

fn add(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let profile = session.sync_owner();
    if profile.is_empty() {
        return Err(CommandError::Failed("Add a Supermachine account first (Settings → Accounts).".into()));
    }
    let mut connection = SyncConnection { profile_id: profile, created_at: now_millis(), ..SyncConnection::default() };
    read_fields(SYNC_ADD, params, &mut connection)?;
    check_not_watched(&connection, &session.settings.watch_folders)?;
    let taken: HashSet<&str> = session.settings.library.sync_connections.iter().map(|known| known.id.as_str()).collect();
    let mut n = now_millis();
    while taken.contains(format!("sync-{n:x}").as_str()) {
        n += 1;
    }
    connection.id = format!("sync-{n:x}");
    let mut settings = session.settings.clone();
    settings.library.sync_connections.push(connection.clone());
    session.set_settings(settings);
    Ok(connection_json(session, &connection))
}

fn find_connection(session: &Session, command: &'static str, params: &Value) -> Result<SyncConnection, CommandError> {
    let id = Params::new(command, params).str("id")?;
    session
        .sync_connections()
        .into_iter()
        .find(|connection| connection.id == id)
        .ok_or_else(|| CommandError::NotFound(format!("There is no sync connection {id} for this account.")))
}

fn update(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let before = find_connection(session, SYNC_UPDATE, params)?;
    let mut connection = before.clone();
    read_fields(SYNC_UPDATE, params, &mut connection)?;
    // Copies in another place are not this target's: it starts afresh, and a run that still fills
    // the old one stops.
    if connection.target != before.target || connection.path != before.path {
        check_not_watched(&connection, &session.settings.watch_folders)?;
        if let Some(task) = session.sync_task() {
            session.cancel_task(task);
        }
        forget(session, &connection.id);
    }
    let mut settings = session.settings.clone();
    if let Some(slot) = settings.library.sync_connections.iter_mut().find(|known| known.id == connection.id) {
        *slot = connection.clone();
    }
    session.set_settings(settings);
    Ok(connection_json(session, &connection))
}

fn remove(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let connection = find_connection(session, SYNC_REMOVE, params)?;
    // A run that includes it stops; the copies stay.
    if let Some(task) = session.sync_task() {
        session.cancel_task(task);
    }
    forget(session, &connection.id);
    let mut settings = session.settings.clone();
    settings.library.sync_connections.retain(|known| known.id != connection.id);
    session.set_settings(settings);
    Ok(json!({ "removed": connection.id }))
}

/// Forgets what a connection delivered and how its last run went.
fn forget(session: &Session, id: &str) {
    let library = &session.services.library;
    // Held until the record is gone, so a run that ends now does not write it again after that.
    let mut forgotten = session.sync.forgotten.lock().unwrap_or_else(PoisonError::into_inner);
    *forgotten.entry(id.to_owned()).or_default() += 1;
    {
        let mut statuses = session.sync.statuses();
        let status = statuses.entry(id.to_owned()).or_default();
        *status = SyncStatus { running: status.running, ..SyncStatus::default() };
    }
    let file = record_file(&session.services.data_dir.join(RECORDS_DIR), id);
    if let Err(error) = std::fs::remove_file(&file)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("couldn't reset the sync record {}: {error}", file.display());
    }
    for key in [manifest_key(id), status_key(id)] {
        if let Err(error) = library.cache_put(&key, "{}") {
            log::warn!("couldn't reset the sync record {key}: {error}");
        }
    }
}

fn run(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    if session.sync_task().is_some() {
        return Err(CommandError::Failed("A sync is running already.".into()));
    }
    let id = Params::new(SYNC_RUN, params).opt_str("id")?;
    let connections: Vec<SyncConnection> = match id {
        Some(_) => vec![find_connection(session, SYNC_RUN, params)?],
        None => session.sync_connections(),
    };
    if let Some(problem) = connections.iter().find_map(SyncConnection::problem) {
        return Err(CommandError::Failed(problem.to_owned()));
    }
    if connections.is_empty() {
        return Err(CommandError::Failed("There is no sync connection yet. Add one in the cloud tab of the Library.".into()));
    }
    load_statuses(session);
    let task = start(session, connections);
    Ok(json!({ "task": task }))
}

fn stop(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let task = session.sync_task();
    if let Some(task) = task {
        session.cancel_task(task);
    }
    Ok(json!({ "stopped": task.is_some() }))
}

fn cache_status(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let cache = session.disk_cache();
    cache.set_limit(u64::from(session.settings.library.cache_limit_mb) * MB);
    if let Some(usage) = cache.usage_now() {
        return Ok(serde_json::to_value(usage).unwrap_or_default());
    }
    let task = session.start_task(TaskKind::Other("cache".into()), "Measuring the cloud cache", move |_| {
        Ok(TaskOutput::Done(serde_json::to_value(cache.usage()).unwrap_or_default()))
    });
    Ok(json!({ "task": task }))
}

fn cache_clear(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let cache = session.disk_cache();
    let task = session.start_task(TaskKind::Other("cache".into()), "Clearing the cloud cache", move |_| {
        let (files, bytes) = cache.clear();
        Ok(TaskOutput::Done(json!({ "files": files, "bytes": bytes })))
    });
    Ok(json!({ "task": task }))
}

// --- The read budget -------------------------------------------------------------------------

/// Why a run stopped listing.
pub(crate) enum Stop {
    Cancelled,
    Failed(String),
}

/// How long to wait before the next read so [`READ_RESERVE`] reads stay for the queue: until
/// the budget's window resets (plus a second of slack), when it is that low.
pub fn reserve_wait(reads: &RateBudget, now_secs: f64) -> Option<Duration> {
    if reads.limit == 0 || reads.remaining > READ_RESERVE.min(reads.limit / 2) {
        return None;
    }
    let wait = reads.reset_at as f64 + 1.0 - now_secs;
    (wait > 0.0).then(|| Duration::from_secs_f64(wait.min(61.0)))
}

/// One read for a sync, see [`answer`].
fn read<T>(api: &dyn Api, cancel: &AtomicBool, call: impl FnOnce() -> Result<T, ApiError>) -> Result<T, Stop> {
    answer(api, cancel, call).ok_or(Stop::Cancelled)?.map_err(|error| Stop::Failed(error.to_string()))
}

/// Waits for the reserve first, and drops the answer (`None`) when the run was cancelled
/// meanwhile: an account change sets the flag before it changes the key.
fn answer<T>(api: &dyn Api, cancel: &AtomicBool, call: impl FnOnce() -> Result<T, ApiError>) -> Option<Result<T, ApiError>> {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return None;
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |since| since.as_secs_f64());
        match reserve_wait(&api.rate_status().reads, now) {
            Some(wait) => std::thread::sleep(wait.min(Duration::from_millis(250))),
            None => break,
        }
    }
    let result = call();
    (!cancel.load(Ordering::Relaxed)).then_some(result)
}

/// Every picture of a cloud folder, page by page within the read budget (`cloud.download` of a
/// whole folder).
pub(crate) fn list_folder(api: &dyn Api, folder: &RemoteId, cancel: &AtomicBool) -> Result<Vec<RemoteImage>, String> {
    let mut images = Vec::new();
    for page in 1..=MAX_PAGES {
        let query = ImageQuery { batch_id: None, folder_id: Some(folder.clone()), page, per_page: PER_PAGE };
        let listed = match read(api, cancel, || api.images(&query)) {
            Ok(listed) => listed,
            Err(Stop::Cancelled) => return Err("Cancelled.".to_owned()),
            Err(Stop::Failed(error)) => return Err(error),
        };
        let more = listed.pagination.has_next() && !listed.items.is_empty();
        images.extend(listed.items);
        if !more {
            break;
        }
    }
    Ok(images)
}

// --- A run -----------------------------------------------------------------------------------

/// Why a picture was not copied: only this one, or the folder takes nothing (full, read-only).
enum NotCopied {
    Item(Trouble),
    Folder(String),
}

/// What a run needs, gathered on the calling thread.
struct Worker {
    downloader: Downloader,
    template: String,
    statuses: Statuses,
    forgotten: Forgotten,
    /// The queue: pictures its jobs still wait for are theirs to fetch.
    shared: Arc<Shared>,
    /// [`RECORDS_DIR`] below the data folder.
    records: PathBuf,
}

impl Worker {
    fn set(&self, id: &str, change: impl FnOnce(&mut SyncStatus)) {
        let mut statuses = self.statuses.lock().unwrap_or_else(PoisonError::into_inner);
        change(statuses.entry(id.to_owned()).or_default());
    }

    fn phase(&self, id: &str, phase: String, done: usize, total: usize) {
        self.set(id, |status| {
            status.phase = phase;
            status.done = done as u64;
            status.total = total as u64;
        });
    }

    /// What the connection delivered so far. A record that is there but cannot be read ends the
    /// run: without it, everything would be copied a second time.
    fn load_manifest(&self, connection: &SyncConnection) -> Result<SyncManifest, String> {
        let unreadable = |error: String| {
            format!(
                "The record of what was copied could not be read, so nothing was copied (it would all be there twice): {error}. Try again; if it stays like this, remove the connection and add it again."
            )
        };
        if connection.target == SyncTarget::Folder {
            match std::fs::read(record_file(&self.records, &connection.id)) {
                Ok(json) => return serde_json::from_slice(&json).map_err(|error| unreadable(error.to_string())),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(unreadable(error.to_string())),
            }
        }
        match self.downloader.library.cache_get(&manifest_key(&connection.id)) {
            Ok(Some((json, _))) => serde_json::from_str(&json).map_err(|error| unreadable(error.to_string())),
            Ok(None) => Ok(SyncManifest::default()),
            Err(error) => Err(unreadable(error.to_string())),
        }
    }

    /// `as_of`: [`Forgotten`] when the run began.
    fn save_manifest(&self, connection: &SyncConnection, manifest: &SyncManifest, as_of: u64) {
        let id = connection.id.as_str();
        // Not while the connection is being reset, and not after.
        let forgotten = self.forgotten.lock().unwrap_or_else(PoisonError::into_inner);
        if forgotten.get(id).copied().unwrap_or(0) != as_of {
            return;
        }
        let saved = serde_json::to_string(manifest).map_err(|error| error.to_string()).and_then(|json| match connection.target {
            SyncTarget::Folder => {
                superimage_platform::write_atomic(&record_file(&self.records, id), json.as_bytes()).map_err(|error| error.to_string())
            }
            SyncTarget::Library => self.downloader.library.cache_put(&manifest_key(id), &json).map_err(|error| error.to_string()),
        });
        if let Err(error) = saved {
            log::warn!("couldn't save the sync record of {id}: {error}");
        }
    }

    /// Runs one connection. Returns its report and whether the library changed.
    fn run(&self, connection: &SyncConnection, cancel: &AtomicBool) -> (SyncReport, bool) {
        let mut report = SyncReport::default();
        let mut changed = false;
        self.phase(&connection.id, "Starting".to_owned(), 0, 0);
        if let Err(error) = self.run_inner(connection, cancel, &mut report, &mut changed) {
            report.error(error);
        }
        report.cancelled |= cancel.load(Ordering::Relaxed);
        let at = now_millis();
        let last = LastRun { at, report: Some(report.clone()) };
        if let Ok(json) = serde_json::to_string(&last)
            && let Err(error) = self.downloader.library.cache_put(&status_key(&connection.id), &json)
        {
            log::warn!("couldn't save the sync status: {error}");
        }
        self.set(&connection.id, |status| {
            status.running = false;
            status.phase.clear();
            status.last_run = at;
            status.last_report = Some(report.clone());
        });
        (report, changed)
    }

    fn run_inner(&self, connection: &SyncConnection, cancel: &AtomicBool, report: &mut SyncReport, changed: &mut bool) -> Result<(), String> {
        if let Some(problem) = connection.problem() {
            return Err(problem.to_owned());
        }
        let id = connection.id.as_str();
        let api = self.downloader.api.as_ref();
        let root = match connection.target {
            SyncTarget::Folder => {
                let root = PathBuf::from(connection.path.trim());
                std::fs::create_dir_all(&root).map_err(|error| format!("Couldn't create {}: {error}", root.display()))?;
                Some(root)
            }
            SyncTarget::Library => None,
        };
        let as_of = self.forgotten.lock().unwrap_or_else(PoisonError::into_inner).get(id).copied().unwrap_or(0);
        let mut manifest = self.load_manifest(connection)?;
        // 1. The synced folders.
        self.phase(id, "Listing the cloud folders".to_owned(), 0, 0);
        let folders = match read(api, cancel, || api.folders(FolderSort::Oldest)) {
            Ok(folders) => folders,
            Err(Stop::Cancelled) => return Ok(()),
            Err(Stop::Failed(error)) => return Err(format!("The cloud folders could not be listed: {error}")),
        };
        let synced: Vec<Folder> = folders.into_iter().filter(|folder| connection.includes(&folder.id)).collect();
        report.folders = synced.len() as u64;
        // 2. Their pictures, page by page.
        let mut listing: Vec<(RemoteId, Vec<RemoteImage>)> = Vec::new();
        let mut complete = true;
        for (index, folder) in synced.iter().enumerate() {
            let mut images = Vec::new();
            for page in 1..=MAX_PAGES {
                self.phase(id, format!("Listing {}", folder.name), index, synced.len());
                let query = ImageQuery { batch_id: None, folder_id: Some(folder.id.clone()), page, per_page: PER_PAGE };
                match read(api, cancel, || api.images(&query)) {
                    Ok(listed) => {
                        let more = listed.pagination.has_next() && !listed.items.is_empty();
                        images.extend(listed.items);
                        if !more {
                            break;
                        }
                        if page == MAX_PAGES {
                            complete = false;
                            report.error(format!("{}: more than {} pictures; the rest is copied by later runs.", folder.name, MAX_PAGES * PER_PAGE));
                        }
                    }
                    Err(Stop::Cancelled) => return Ok(()),
                    Err(Stop::Failed(error)) => {
                        complete = false;
                        report.error(format!("{}: {error}", folder.name));
                        break;
                    }
                }
            }
            report.listed += images.len() as u64;
            listing.push((folder.id.clone(), images));
        }
        // 3. What to do.
        let plan = plan_sync::plan(&manifest, &listing, complete);
        report.pending = plan.pending;
        if let Some(root) = &root {
            arrange_dirs(root, &synced, &mut manifest);
        }
        // 4. New copies.
        let total = plan.new.len();
        let mut unsaved = 0;
        let mut hiccups = Hiccups::default();
        for (index, (folder, image)) in plan.new.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            // One the queue is about to fetch gets its settings, its cost and its place in a grid
            // from its job: a later run finds it in the library.
            if self.shared.busy_batches().contains(&image.batch_id) {
                report.pending += 1;
                continue;
            }
            self.phase(id, format!("Copying {} of {total}", index + 1), index, total);
            match self.deliver(root.as_deref(), &manifest, folder, image, index + 1, total) {
                Ok((item, copied)) => {
                    hiccups = Hiccups::default();
                    if copied {
                        report.downloaded += 1;
                        *changed |= item.image.is_some();
                    }
                    manifest.items.insert(image.id.0.clone(), item);
                }
                Err(NotCopied::Folder(error)) => {
                    report.error(format!("{}: {error}", short(image)));
                    break;
                }
                Err(NotCopied::Item(trouble)) => {
                    report.error(format!("{}: {}", short(image), trouble.message));
                    hiccups.note::<()>(&Err(trouble));
                    if let Some(why) = hiccups.stop(total - index - 1) {
                        report.error(why);
                        break;
                    }
                }
            }
            unsaved += 1;
            if unsaved >= SAVE_EVERY {
                self.save_manifest(connection, &manifest, as_of);
                unsaved = 0;
            }
        }
        // 5. Pictures that moved to another synced folder.
        for (remote, folder) in &plan.moved {
            if let Some(item) = manifest.items.get_mut(remote) {
                match &root {
                    Some(root) => move_copy(root, &manifest.dirs, item, folder, report),
                    None => {
                        if let Some(image) = item.image
                            && self.downloader.library.set_folder(ImageId(image), Some(folder)).is_ok()
                        {
                            *changed = true;
                        }
                    }
                }
                item.folder = folder.clone();
                report.moved += 1;
            }
        }
        for remote in &plan.back {
            if let Some(item) = manifest.items.get_mut(remote) {
                item.gone = false;
            }
        }
        // 6. Pictures no synced folder lists any more.
        if !plan.gone.is_empty() && !cancel.load(Ordering::Relaxed) {
            if report.listed == 0 {
                // Nothing at all listed looks like a fault, not like an emptied gallery.
                report.held = plan.gone.len() as u64;
            } else {
                let gone = self.really_gone(connection, &plan.gone, &manifest, cancel, report);
                *changed |= self.handle_gone(connection, root.as_deref(), &gone, &mut manifest, report);
            }
        }
        self.save_manifest(connection, &manifest, as_of);
        Ok(())
    }

    /// Which pictures that were not listed have left the synced folders. Folders are listed one
    /// after another, so one that moved meanwhile shows in none of them: before a copy goes to the
    /// recycle bin (with its rating and notes, in the library), Supermachine is asked for the
    /// picture itself.
    fn really_gone(
        &self,
        connection: &SyncConnection,
        gone: &[String],
        manifest: &SyncManifest,
        cancel: &AtomicBool,
        report: &mut SyncReport,
    ) -> Vec<String> {
        if connection.deletions != SyncDeletions::Mirror {
            return gone.to_vec();
        }
        let api = self.downloader.api.as_ref();
        let mut sure = Vec::new();
        let mut asked = 0;
        for (index, remote) in gone.iter().enumerate() {
            if manifest.items.get(remote).is_none_or(|item| !item.owned) {
                sure.push(remote.clone());
                continue;
            }
            if asked == MAX_GONE_CHECKS {
                report.held += 1;
                continue;
            }
            asked += 1;
            self.phase(&connection.id, format!("Checking {asked} of {} that are gone", gone.len().min(MAX_GONE_CHECKS)), asked, gone.len());
            match answer(api, cancel, || api.image(&RemoteId::from(remote.as_str()))) {
                None => break,
                Some(Err(ApiError::NotFound(_))) => sure.push(remote.clone()),
                Some(Ok(image)) if image.id.is_empty() || image.folder_id.as_ref().is_none_or(|folder| !connection.includes(folder)) => {
                    sure.push(remote.clone())
                }
                // Still there in a synced folder (the next run finds it), or nobody knows.
                Some(Ok(_)) => {}
                // Supermachine does not answer: each further question would wait for minutes.
                Some(Err(error)) if error.is_outage() => {
                    let rest = gone[index..].iter().filter(|remote| manifest.items.get(*remote).is_some_and(|item| item.owned));
                    report.held += rest.count() as u64;
                    break;
                }
                Some(Err(_)) => report.held += 1,
            }
        }
        sure
    }

    /// Copies one picture. Returns the record and whether a copy was made (a library target
    /// counts a picture that is in the library already as delivered, without a copy).
    fn deliver(
        &self,
        root: Option<&Path>,
        manifest: &SyncManifest,
        folder: &RemoteId,
        image: &RemoteImage,
        n: usize,
        total: usize,
    ) -> Result<(SyncedItem, bool), NotCopied> {
        let library = &self.downloader.library;
        let local = library.by_remote_id(&image.id).ok().flatten();
        let Some(root) = root else {
            if let Some(entry) = local {
                return Ok((SyncedItem { folder: folder.clone(), image: Some(entry.id.0), ..SyncedItem::default() }, false));
            }
            let fetched = self.downloader.fetch(Remote::Image(image.clone())).map_err(NotCopied::Item)?;
            let stored = self.downloader.store(&fetched).map_err(|error| NotCopied::Item(error.into()))?;
            return Ok((SyncedItem { folder: folder.clone(), image: Some(stored.id.0), owned: true, ..SyncedItem::default() }, true));
        };
        let dir_name = manifest.dirs.get(folder.as_str()).cloned().unwrap_or_else(|| naming::sanitize_file_name(folder.as_str()));
        let dir = root.join(&dir_name);
        std::fs::create_dir_all(&dir).map_err(|error| NotCopied::Folder(format!("Couldn't create {}: {error}", dir.display())))?;
        let saved = match local.filter(|entry| library.file_path(entry).is_file()) {
            // In the library already (made in the app): copied from there.
            Some(entry) => {
                let extension = Path::new(&entry.file).extension().map(|extension| extension.to_string_lossy().into_owned()).unwrap_or_default();
                let fields = NameFields { id: image.id.to_string(), ..name_fields(&entry) };
                let name = naming::file_name(&self.template, &fields, n, total, &extension);
                save_file(&dir, &name, SaveSource::File(&library.file_path(&entry)))
            }
            None => {
                let fetched = self.downloader.fetch(Remote::Image(image.clone())).map_err(NotCopied::Item)?;
                let extension = superimage_library::sniff_extension(&fetched.bytes).unwrap_or("png");
                let name = naming::file_name(&self.template, &self.downloader.name_fields(&fetched.item), n, total, extension);
                save_file(&dir, &name, SaveSource::Bytes(&fetched.bytes))
            }
        };
        let path = saved.map_err(|error| if error.fatal { NotCopied::Folder(error.message) } else { NotCopied::Item(error.message.into()) })?;
        let file = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        Ok((SyncedItem { folder: folder.clone(), path: format!("{dir_name}/{file}"), owned: true, ..SyncedItem::default() }, true))
    }

    /// Keeps or recycles the copies of pictures that are gone. Returns whether the library
    /// changed.
    fn handle_gone(
        &self,
        connection: &SyncConnection,
        root: Option<&Path>,
        gone: &[String],
        manifest: &mut SyncManifest,
        report: &mut SyncReport,
    ) -> bool {
        let library = &self.downloader.library;
        let mirror = connection.deletions == SyncDeletions::Mirror;
        let mut recycle_paths: Vec<(String, PathBuf)> = Vec::new();
        let mut recycle_images: Vec<(String, ImageId)> = Vec::new();
        for remote in gone {
            let Some(item) = manifest.items.get_mut(remote) else { continue };
            match (mirror && item.owned, root, item.image) {
                (true, Some(root), _) if !item.path.is_empty() => recycle_paths.push((remote.clone(), root.join(&item.path))),
                (true, None, Some(image)) => recycle_images.push((remote.clone(), ImageId(image))),
                _ => {
                    item.gone = true;
                    report.kept += 1;
                }
            }
        }
        let mut changed = false;
        if !recycle_paths.is_empty() {
            let paths: Vec<PathBuf> = recycle_paths.iter().map(|(_, path)| path.clone()).collect();
            for ((remote, _), result) in recycle_paths.iter().zip(library.recycle(&paths)) {
                match result {
                    Ok(()) => {
                        manifest.items.remove(remote);
                        report.recycled += 1;
                    }
                    Err(error) => report.error(error),
                }
            }
        }
        if !recycle_images.is_empty() {
            let ids: Vec<ImageId> = recycle_images.iter().map(|(_, id)| *id).collect();
            // Entries the user removed already have nothing left to recycle.
            let present: HashSet<ImageId> =
                library.get_many(&ids).map(|images| images.into_iter().map(|image| image.id).collect()).unwrap_or_default();
            match library.recycle_images(&ids) {
                Ok((removed, errors)) => {
                    for (remote, id) in &recycle_images {
                        if removed.contains(id) || !present.contains(id) {
                            manifest.items.remove(remote);
                        }
                    }
                    report.recycled += removed.len() as u64;
                    changed = !removed.is_empty();
                    for error in errors {
                        report.error(error);
                    }
                }
                Err(error) => report.error(error.to_string()),
            }
        }
        changed
    }
}

/// Gives each synced cloud folder its subfolder, renaming the subfolder on disk when the cloud
/// folder was renamed (when the new name is free; otherwise the old one stays).
fn arrange_dirs(root: &Path, folders: &[Folder], manifest: &mut SyncManifest) {
    let mut dirs = plan_sync::folder_dirs(folders, &manifest.dirs);
    for (folder, dir) in dirs.iter_mut() {
        let Some(old) = manifest.dirs.get(folder).filter(|old| *old != dir) else { continue };
        let (from, to) = (root.join(old), root.join(dir.as_str()));
        if !from.is_dir() {
            continue;
        }
        if to.exists() || std::fs::rename(&from, &to).is_err() {
            *dir = old.clone();
            continue;
        }
        let prefix = format!("{old}/");
        for item in manifest.items.values_mut() {
            if let Some(rest) = item.path.strip_prefix(&prefix) {
                item.path = format!("{dir}/{rest}");
            }
        }
    }
    manifest.dirs.extend(dirs);
}

/// Moves a copy into the subfolder of its new cloud folder (a free name; a copy the user
/// deleted is only recorded as moved).
fn move_copy(root: &Path, dirs: &BTreeMap<String, String>, item: &mut SyncedItem, folder: &RemoteId, report: &mut SyncReport) {
    let Some(dir) = dirs.get(folder.as_str()) else { return };
    let from = root.join(&item.path);
    if !from.is_file() {
        return;
    }
    let target = root.join(dir);
    let name = from.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let moved = std::fs::create_dir_all(&target).and_then(|()| {
        let to = free_name(&target, &name);
        std::fs::rename(&from, &to).map(|()| to)
    });
    match moved {
        Ok(to) => {
            let file = to.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            item.path = format!("{dir}/{file}");
        }
        Err(error) => report.error(format!("{}: {error}", from.display())),
    }
}

/// `dir/name`, or `dir/stem (2).ext` … when taken.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let (stem, extension) = name.rsplit_once('.').map_or((name, None), |(stem, extension)| (stem, Some(extension)));
    (1..10_000u32)
        .map(|n| match (n, extension) {
            (1, _) => dir.join(name),
            (_, Some(extension)) => dir.join(format!("{stem} ({n}).{extension}")),
            (_, None) => dir.join(format!("{stem} ({n})")),
        })
        .find(|candidate| !candidate.exists())
        .unwrap_or_else(|| dir.join(name))
}

/// A picture as an error line names it.
fn short(image: &RemoteImage) -> String {
    let prompt: String = image.prompt.trim().chars().take(40).collect();
    if prompt.is_empty() { image.id.to_string() } else { format!("{prompt} ({})", image.id) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sync_waits_only_when_the_reads_left_reach_the_reserve() {
        let budget = |remaining| RateBudget { limit: 60, remaining, reset_at: 1_000 };
        assert_eq!(reserve_wait(&RateBudget::default(), 990.0), None, "unknown budget: go");
        assert_eq!(reserve_wait(&budget(40), 990.0), None, "plenty left");
        let wait = reserve_wait(&budget(READ_RESERVE), 990.0).unwrap();
        assert!(wait >= Duration::from_secs(10) && wait <= Duration::from_secs(12), "{wait:?}");
        assert_eq!(reserve_wait(&budget(0), 1_005.0), None, "the window has reset");
        assert!(reserve_wait(&budget(0), -1e9).unwrap() <= Duration::from_secs(61), "never longer than a window");
    }

    #[test]
    fn a_copy_moves_under_a_free_name() {
        let dir = std::env::temp_dir().join(format!("superimage-sync-free-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.png"), b"x").unwrap();
        assert_eq!(free_name(&dir, "a.png"), dir.join("a (2).png"));
        assert_eq!(free_name(&dir, "b.png"), dir.join("b.png"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
