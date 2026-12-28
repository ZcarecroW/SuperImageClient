//! The engine (layer 2: no UI): the session and the command registry.
//!
//! Every change goes through a command with a stable id ([`Session::execute`]), so the window,
//! the CLI, the MCP server and tests can all do the same things. The workspace (the Create form,
//! presets, snippets, wildcard lists) is the undoable document; settings, the library, the queue
//! and the cloud gallery change through commands too, without undo.
//!
//! Network and disk work happens off the calling thread: the queue runner thread works through
//! jobs, and one-off tasks run on their own threads. Both report through a channel that
//! [`Session::pump`] drains (the UI calls it every frame; the CLI while it waits).
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod catalog;
mod cloud_folder;
pub mod commands;
mod events;
mod history;
mod ownership;
pub mod planning;
mod runner;
mod services;
mod state;
/// Cloud sync connections and the cache of cloud pictures.
pub mod sync;
mod tasks;
mod watch;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::time::{Duration, Instant};

use jiff::ZonedDateTime;
use jiff::civil::Date;
use jiff::tz::TimeZone;
use serde_json::{Value, json};
use superimage_core::budget::Spent;
use superimage_core::{Account, Cost, ImageId, Job, JobId, RemoteId, Settings, Workspace, now_millis};
use superimage_library::Library;

pub use catalog::Catalog;
pub use commands::{CommandSpec, catalog as command_catalog, find, list};
use events::Event;
pub use events::{Notice, NoticeKind};
use history::History;
use ownership::Ownership;
pub use ownership::Role;
pub use planning::Plan;
use runner::{Runner, RunnerConfig, Shared, Worker};
pub use services::{RealOptions, Services, library_database, real as real_services, use_library_folder};
pub use state::{ClaudeState, CloudState, DirectorState, FeatureSpend, Selection};
use tasks::TaskOutput;
pub use tasks::{TaskId, TaskKind, TaskRecord};

/// Save the workspace this long after the last change.
const WORKSPACE_SAVE_DELAY: Duration = Duration::from_millis(1500);
/// Look for library entries added by another process this often.
const LIBRARY_CHECK_INTERVAL: Duration = Duration::from_secs(3);

/// How long closing waits for Claude Code to end.
const CLAUDE_CLOSE_WAIT: Duration = Duration::from_millis(1500);

/// Why a command did not run. The `Display` text is shown to users.
#[derive(Debug, thiserror::Error, PartialEq)]
pub enum CommandError {
    #[error("Unknown command `{0}`.")]
    Unknown(String),
    #[error("{why}")]
    Disabled { command: &'static str, why: &'static str },
    #[error("`{command}` needs `{name}`: {expected}.")]
    BadParam { command: &'static str, name: &'static str, expected: &'static str },
    #[error("{0}")]
    UnknownParam(String),
    /// Above the confirmation threshold: ask, then run again with `confirm: true`.
    #[error("{reason}")]
    NeedsConfirmation { command: &'static str, reason: String, cost: Cost },
    /// A budget limit or the balance stops it.
    #[error("{0}")]
    Blocked(String),
    /// Over the monthly limit: only the user, in the window, can let it through once.
    #[error("{reason}")]
    OverMonthlyLimit { command: &'static str, reason: String, cost: Cost },
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Failed(String),
}

impl CommandError {
    /// A short machine-readable code for scripts.
    pub fn code(&self) -> &'static str {
        match self {
            CommandError::Unknown(_) => "UNKNOWN_COMMAND",
            CommandError::Disabled { .. } => "DISABLED",
            CommandError::BadParam { .. } | CommandError::UnknownParam(_) => "BAD_PARAM",
            CommandError::NeedsConfirmation { .. } => "NEEDS_CONFIRMATION",
            CommandError::Blocked(_) => "BLOCKED",
            CommandError::OverMonthlyLimit { .. } => "OVER_MONTHLY_LIMIT",
            CommandError::NotFound(_) => "NOT_FOUND",
            CommandError::Failed(_) => "FAILED",
        }
    }
}

/// Everything about the open work. One per window (or CLI run).
pub struct Session {
    workspace: Workspace,
    history: History,
    revision: u64,
    saved_revision: u64,
    changed_at: Option<Instant>,
    pub(crate) selection: Selection,
    pub(crate) settings: Settings,
    settings_revision: u64,
    /// The settings and the workspace as they are on disk, as far as this session knows: another
    /// program (the window, a command, an agent's server) may write there too.
    settings_on_disk: OnDisk<Settings>,
    workspace_on_disk: OnDisk<Workspace>,
    pub(crate) services: Services,
    pub(crate) catalog: Catalog,
    pub(crate) account: Option<Account>,
    pub(crate) account_error: Option<String>,
    pub(crate) shared: Arc<Shared>,
    manual_runner: Option<Runner>,
    ownership: Ownership,
    /// The first job id that is this session's own (lower ones came from the saved queue).
    first_own_job: u64,
    /// Until the session is shut down.
    worker: Option<Arc<Worker>>,
    pub(crate) events_tx: Sender<Event>,
    events_rx: Receiver<Event>,
    pub(crate) tasks: BTreeMap<TaskId, TaskRecord>,
    next_task: u64,
    pub(crate) claude: ClaudeState,
    pub(crate) cloud: CloudState,
    /// Cloud sync: statuses, the run in progress, the schedule.
    pub(crate) sync: sync::SyncState,
    /// Counts account changes: pages that keep their own cloud state reset it when this moves.
    cloud_epoch: u64,
    notices: Vec<Notice>,
    pub(crate) spent_session: Cost,
    /// Counts recorded spending: `spent` reads the library again only when this or the day moved.
    pub(crate) spend_revision: u64,
    spent_today: std::sync::Mutex<Option<SpentKey>>,
    /// The user said "this time anyway" in the window for the spend that runs now: the monthly
    /// limit lets it through. Only the window sets it, around one command (never MCP or CLI).
    over_limit_once: bool,
    /// The month warning given last: the budget month and the limits it was about, and the
    /// level in %.
    month_warned: (MonthLimits, u8),
    /// The spending the queued jobs were last checked against the limits with.
    limits_checked: u64,
    library_revision: u64,
    last_library_check: Option<Instant>,
    latest_library_id: Option<ImageId>,
    /// Random state for seeds and prompt sampling.
    pub(crate) random: superimage_core::wildcards::SplitMix64,
}

impl Session {
    /// Opens the session: settings, workspace, cached catalog, the saved queue; starts the runner.
    pub fn open(mut services: Services) -> Session {
        let (events_tx, events_rx) = std::sync::mpsc::channel();
        services.claude = Arc::new(services::Metered { inner: services.claude.clone(), events: events_tx.clone() });
        let (settings, settings_notice) = if services.persist { load_settings(&services.config_dir) } else { (Settings::default(), None) };
        let (workspace, workspace_notice) = if services.persist { load_workspace(&services.data_dir) } else { (Workspace::default(), None) };
        let shared = Arc::new(Shared::new());
        let settings_on_disk = OnDisk { stamp: stamp_of(&services.config_dir.join(SETTINGS_FILE)), content: settings.clone() };
        let workspace_on_disk = OnDisk { stamp: stamp_of(&services.data_dir.join(WORKSPACE_FILE)), content: workspace.clone() };
        let mut session = Session {
            workspace,
            history: History::default(),
            revision: 0,
            saved_revision: 0,
            changed_at: None,
            selection: Selection::default(),
            settings,
            settings_revision: 0,
            settings_on_disk,
            workspace_on_disk,
            services: services.clone(),
            catalog: Catalog::default(),
            account: None,
            account_error: None,
            shared: shared.clone(),
            manual_runner: None,
            ownership: Ownership::new(services.role, services.library.root()),
            first_own_job: 1,
            worker: None,
            events_tx: events_tx.clone(),
            events_rx,
            tasks: BTreeMap::new(),
            next_task: 1,
            claude: ClaudeState::default(),
            cloud: CloudState::default(),
            sync: sync::SyncState::default(),
            cloud_epoch: 0,
            notices: settings_notice.into_iter().chain(workspace_notice).collect(),
            spent_session: Cost::ZERO,
            spend_revision: 0,
            spent_today: std::sync::Mutex::new(None),
            over_limit_once: false,
            month_warned: Default::default(),
            limits_checked: 0,
            library_revision: 0,
            last_library_check: None,
            latest_library_id: None,
            random: superimage_core::wildcards::SplitMix64(now_millis() as u64 ^ 0x5EED),
        };
        session.services.library.set_thumbnail_size(session.settings.library.thumbnail_size);
        session.load_cached_catalog();
        if session.ownership.take() {
            shared.owns_queue.store(true, Ordering::Relaxed);
            session.restore_queue();
        } else if services.role == Role::Command && !services.background {
            // Only to look at: nothing runs here, and nothing is saved.
            session.restore_queue();
        }
        session.apply_key();
        session.update_runner_config();
        let runner = Runner::new(shared, services.api.clone(), services.library.clone(), events_tx);
        session.worker = Some(runner.worker());
        if services.background {
            runner.spawn();
        } else {
            session.manual_runner = Some(runner);
        }
        session.latest_library_id = session.services.library.latest_id().ok().flatten();
        session
    }

    // --- Commands ----------------------------------------------------------------------------

    /// Runs a command. `params` is a JSON object, or `Null` for defaults: a command never asks.
    /// A panic inside a command is caught and reported as a failure.
    pub fn execute(&mut self, id: &str, params: &Value) -> Result<Value, CommandError> {
        let spec = find(id).ok_or_else(|| CommandError::Unknown(id.to_owned()))?;
        if let Err(why) = (spec.enabled)(self) {
            return Err(CommandError::Disabled { command: spec.id, why });
        }
        let params = if params.is_null() { Value::Object(Default::default()) } else { params.clone() };
        let run = spec.run;
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(self, &params))) {
            Ok(result) => result,
            Err(_) => {
                log::error!("command {id} panicked");
                Err(CommandError::Failed(format!("Something went wrong in {id}.")))
            }
        }
    }

    /// [`Session::execute`] for whoever writes the parameters by hand (the command line, an agent, a
    /// script through the control channel): one the command does not have is an error.
    pub fn request(&mut self, id: &str, params: &Value) -> Result<Value, CommandError> {
        let check = |id: &str, params: &Value| {
            let Some((name, names)) = find(id).and_then(|spec| spec.unknown_param(params)) else { return Ok(()) };
            let takes = if names.is_empty() { "it takes none".to_owned() } else { format!("it takes {}", names.join(", ")) };
            Err(CommandError::UnknownParam(format!("`{id}` has no parameter `{name}`: {takes}.")))
        };
        check(id, params)?;
        if id == commands::GENERATE_REQUESTS {
            let requests = params.get("requests").and_then(Value::as_array);
            requests.into_iter().flatten().try_for_each(|request| check(commands::GENERATE_REQUEST, request))?;
        }
        self.execute(id, params)
    }

    /// Whether `id` would run now.
    pub fn enabled(&self, id: &str) -> bool {
        find(id).is_some_and(|spec| (spec.enabled)(self).is_ok())
    }

    /// Why `id` cannot run now, if it cannot.
    pub fn disabled_reason(&self, id: &str) -> Option<&'static str> {
        find(id).and_then(|spec| (spec.enabled)(self).err())
    }

    // --- Workspace and undo ------------------------------------------------------------------

    pub fn workspace(&self) -> &Workspace {
        &self.workspace
    }

    pub fn draft(&self) -> &superimage_core::Draft {
        &self.workspace.draft
    }

    /// Counts every workspace change; the UI compares it to know when to refresh.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Changes the workspace as one undo step labelled `label`. An error restores it; a change
    /// that changed nothing leaves no step. Inside a gesture the gesture is the step.
    pub fn edit<T>(&mut self, label: &str, change: impl FnOnce(&mut Workspace) -> Result<T, CommandError>) -> Result<T, CommandError> {
        let before = self.workspace.clone();
        match change(&mut self.workspace) {
            Ok(answer) => {
                if self.workspace != before {
                    self.history.record(label, before);
                    self.touch();
                }
                Ok(answer)
            }
            Err(error) => {
                self.workspace = before;
                Err(error)
            }
        }
    }

    fn touch(&mut self) {
        self.revision += 1;
        self.changed_at = Some(Instant::now());
    }

    /// Starts a gesture (typing in the prompt, dragging a slider): every edit until
    /// [`Session::commit_gesture`] is one undo step; [`Session::cancel_gesture`] takes them back.
    pub fn begin_gesture(&mut self, label: &str) {
        self.commit_gesture();
        self.history.begin_gesture(label, &self.workspace);
    }

    pub fn commit_gesture(&mut self) {
        self.history.commit_gesture(&self.workspace);
    }

    pub fn cancel_gesture(&mut self) {
        if let Some(start) = self.history.cancel_gesture()
            && start != self.workspace
        {
            self.workspace = start;
            self.touch();
        }
    }

    pub fn in_gesture(&self) -> bool {
        self.history.in_gesture()
    }

    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.history.undo_label()
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.history.redo_label()
    }

    pub(crate) fn undo(&mut self) -> bool {
        self.commit_gesture();
        match self.history.undo(&self.workspace) {
            Some(previous) => {
                self.workspace = previous;
                self.touch();
                true
            }
            None => false,
        }
    }

    pub(crate) fn redo(&mut self) -> bool {
        self.commit_gesture();
        match self.history.redo(&self.workspace) {
            Some(next) => {
                self.workspace = next;
                self.touch();
                true
            }
            None => false,
        }
    }

    /// Writes the workspace if it changed and has been quiet for a moment (or `force`).
    pub fn save_workspace(&mut self, force: bool) {
        if !self.services.persist || self.revision == self.saved_revision {
            return;
        }
        let quiet = self.changed_at.is_none_or(|at| at.elapsed() >= WORKSPACE_SAVE_DELAY);
        if !force && (!quiet || self.in_gesture()) {
            return;
        }
        self.adopt_workspace();
        let path = self.services.data_dir.join(WORKSPACE_FILE);
        match self.workspace.write(env!("CARGO_PKG_VERSION")) {
            Ok(bytes) => match superimage_platform::write_atomic(&path, &bytes) {
                Ok(()) => {
                    self.saved_revision = self.revision;
                    self.workspace_on_disk = OnDisk { stamp: stamp_of(&path), content: self.workspace.clone() };
                }
                Err(error) => log::warn!("couldn't save the workspace: {error}"),
            },
            Err(error) => log::warn!("couldn't save the workspace: {error}"),
        }
    }

    /// Takes over presets, snippets and wildcard lists another program saved meanwhile. The form
    /// of a window is its own; a command's follows the file while nobody touched it there.
    fn adopt_workspace(&mut self) {
        let path = self.services.data_dir.join(WORKSPACE_FILE);
        let stamp = stamp_of(&path);
        if !self.services.persist || stamp == self.workspace_on_disk.stamp {
            return;
        }
        self.workspace_on_disk.stamp = stamp;
        let Some(theirs) = std::fs::read(&path).ok().and_then(|bytes| Workspace::read(&bytes).ok()) else { return };
        let base = std::mem::replace(&mut self.workspace_on_disk.content, theirs.clone());
        let before = self.workspace.clone();
        self.workspace.adopt(&base, &theirs, self.ownership.role != Role::App);
        self.history.each(|step| step.adopt(&base, &theirs, false));
        if self.workspace != before {
            self.revision += 1;
            // Only what is not in the file yet is worth saving.
            if self.workspace == theirs {
                self.saved_revision = self.revision;
            }
        }
    }

    // --- Settings ----------------------------------------------------------------------------

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn settings_revision(&self) -> u64 {
        self.settings_revision
    }

    /// Replaces the settings, applies what changed and saves them. What another program wrote
    /// meanwhile stays.
    pub(crate) fn set_settings(&mut self, settings: Settings) {
        let path = self.services.config_dir.join(SETTINGS_FILE);
        let theirs = (self.services.persist && stamp_of(&path) != self.settings_on_disk.stamp).then(|| read_settings(&path)).flatten();
        let own_switch = settings.active_profile != self.settings.active_profile;
        let settings = theirs.map_or(settings.clone(), |theirs| theirs.with_changes(&self.settings_on_disk.content, &settings));
        let mut applied = settings.clone();
        let kept = !own_switch && self.keep_account(&mut applied);
        self.apply_settings(applied);
        if self.services.persist {
            match superimage_platform::write_atomic(&path, &settings.to_json()) {
                Ok(()) => {
                    let stamp = if kept { None } else { stamp_of(&path) };
                    self.settings_on_disk = OnDisk { stamp, content: self.settings.clone() };
                }
                Err(error) => self.notice(Notice::error("Couldn't save the settings", error.to_string())),
            }
        }
    }

    /// The window switched the account while this command or agent still has jobs: they were made
    /// for the one it uses, and nothing else could send them or fetch their results. It follows when
    /// they are done. Returns whether the account of `next` was put back to the one in use.
    fn keep_account(&self, next: &mut Settings) -> bool {
        let account = &self.settings.active_profile;
        let busy = || self.shared.queue().jobs.iter().any(|job| job.state.is_active() || job.state == superimage_core::JobState::Queued);
        let keep = self.ownership.role != Role::App
            && next.active_profile != *account
            && next.profiles.iter().any(|profile| profile.id == *account)
            && busy();
        if keep {
            next.active_profile.clone_from(account);
        }
        keep
    }

    /// Reads the settings again when another program changed them: an agent's server that runs
    /// for hours must keep to the limits and the account the user chose in the window meanwhile.
    pub(crate) fn refresh_settings(&mut self) {
        let path = self.services.config_dir.join(SETTINGS_FILE);
        let stamp = stamp_of(&path);
        if !self.services.persist || stamp == self.settings_on_disk.stamp {
            return;
        }
        self.settings_on_disk.stamp = stamp;
        if let Some(mut theirs) = read_settings(&path) {
            if self.keep_account(&mut theirs) {
                // Looked at again until the jobs are done.
                self.settings_on_disk.stamp = None;
            }
            // Also as the state changes are counted from: the account kept back is no change of mine.
            self.settings_on_disk.content = theirs.clone();
            if theirs != self.settings {
                self.apply_settings(theirs);
            }
        }
    }

    fn apply_settings(&mut self, settings: Settings) {
        let key_changed = settings.active_profile != self.settings.active_profile;
        let claude_path_changed = settings.claude.cli_path != self.settings.claude.cli_path;
        self.settings = settings;
        self.settings_revision += 1;
        self.services.library.set_thumbnail_size(self.settings.library.thumbnail_size);
        // First the runner, then the key: a job of the old account must not go out with the new key.
        self.update_runner_config();
        if key_changed {
            self.apply_key();
        }
        if claude_path_changed {
            self.claude.status = None;
        }
        self.hold_over_limits();
    }

    pub(crate) fn own_folders(&self) -> watch::OwnFolders {
        let synced =
            self.settings.library.sync_connections.iter().filter(|connection| connection.target == superimage_core::sync::SyncTarget::Folder);
        let synced = synced.map(|connection| connection.path.trim()).filter(|path| !path.is_empty()).map(PathBuf::from).collect();
        // Not the whole library folder: an inbox beside the library's own folders is fine.
        let root = self.services.library.root();
        watch::OwnFolders { library: superimage_library::OWN_FOLDERS.iter().map(|folder| root.join(folder)).collect(), synced }
    }

    pub(crate) fn update_runner_config(&self) {
        let profile_id = self.settings.active().map(|profile| profile.id.clone()).unwrap_or_default();
        self.shared.set_config(RunnerConfig {
            generation: self.settings.generation.clone(),
            embed_metadata: self.settings.library.embed_metadata,
            profile_id,
            profiles: self.settings.profiles.iter().map(|profile| profile.id.clone()).collect(),
            // Two programs watching one folder would pay for every picture twice.
            watch_folders: if self.ownership.role == Role::App && self.ownership.owns() { self.settings.watch_folders.clone() } else { Vec::new() },
            own_folders: self.own_folders(),
            poll_now: !self.services.background,
            cloud_folder: self.settings.library.cloud_folder.clone(),
        });
    }

    /// Gives the API client the active profile's key (the environment variable wins).
    pub(crate) fn apply_key(&mut self) {
        // Whatever went wrong with the previous key is not about this one, and the cloud gallery
        // shown belongs to the previous account: listings still on their way are dropped.
        self.account_error = None;
        self.cloud = CloudState::default();
        self.cloud_epoch += 1;
        for task in self.tasks.values().filter(|task| task.kind == TaskKind::Cloud && task.outcome.is_none()) {
            task.cancel.store(true, Ordering::Relaxed);
        }
        let from_env = std::env::var(superimage_platform::ENV_API_KEY).ok().filter(|key| !key.trim().is_empty());
        let key = from_env.or_else(|| {
            let profile = self.settings.active()?;
            match self.services.keys.get(&profile.id) {
                Ok(key) => key,
                Err(error) => {
                    self.account_error = Some(error.to_string());
                    None
                }
            }
        });
        self.services.api.set_key(key.map(|key| key.trim().to_owned()));
        self.account = None;
    }

    pub fn has_key(&self) -> bool {
        self.services.api.has_key()
    }

    pub fn active_profile_id(&self) -> String {
        self.settings.active().map(|profile| profile.id.clone()).unwrap_or_default()
    }

    // --- Catalog, account --------------------------------------------------------------------

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
    }

    pub fn account(&self) -> Option<&Account> {
        self.account.as_ref()
    }

    pub fn account_error(&self) -> Option<&str> {
        self.account_error.as_deref()
    }

    fn load_cached_catalog(&mut self) {
        if let Ok(Some((json, at))) = self.services.library.cache_get("catalog")
            && let Ok(mut catalog) = serde_json::from_str::<Catalog>(&json)
        {
            // The catalog is saved again when a limit is learned: its own time is the fetch's.
            if catalog.fetched_at <= 0 {
                catalog.fetched_at = at;
            }
            self.catalog = catalog;
        }
    }

    /// Keeps the catalog (with what was learned about its models) for the next start.
    pub(crate) fn save_catalog(&self) {
        if let Ok(json) = serde_json::to_string(&self.catalog)
            && let Err(error) = self.services.library.cache_put("catalog", &json)
        {
            log::warn!("couldn't cache the catalog: {error}");
        }
    }

    /// Whether the catalog should be fetched again.
    pub fn catalog_is_stale(&self) -> bool {
        self.catalog.is_empty() || now_millis() - self.catalog.fetched_at > catalog::MAX_AGE_MS
    }

    // --- Selection ---------------------------------------------------------------------------

    pub fn selection(&self) -> &Selection {
        &self.selection
    }

    /// The image commands act on when given none: the focused one, else the first selected.
    pub fn focused_image(&self) -> Option<ImageId> {
        self.selection.focus.or_else(|| self.selection.images.first().copied())
    }

    // --- Queue -------------------------------------------------------------------------------

    /// A copy of every job in the queue (newest last).
    pub fn jobs(&self) -> Vec<Job> {
        self.shared.queue().jobs.clone()
    }

    pub fn job(&self, id: JobId) -> Option<Job> {
        self.shared.queue().job(id).cloned()
    }

    pub fn queue_paused(&self) -> bool {
        self.shared.queue().paused
    }

    /// Jobs being sent, generated or downloaded, and jobs waiting (queued or held), counted
    /// without copying the queue.
    pub fn queue_counts(&self) -> (usize, usize) {
        let queue = self.shared.queue();
        let running = queue.jobs.iter().filter(|job| job.state.is_active()).count();
        let waiting =
            queue.jobs.iter().filter(|job| matches!(job.state, superimage_core::JobState::Queued | superimage_core::JobState::Held { .. })).count();
        (running, waiting)
    }

    /// Unfinished jobs and their estimated cost.
    pub fn queue_summary(&self) -> (usize, Cost) {
        let queue = self.shared.queue();
        (queue.jobs.iter().filter(|job| !job.state.is_finished()).count(), runner::pending_cost(&queue))
    }

    /// Whether Supermachine answers at the moment, as the app's last calls saw it.
    pub fn health(&self) -> superimage_api::Health {
        self.services.api.health()
    }

    /// The account a waiting or running job belongs to, when another one is in use: the job goes
    /// on once the user switches back.
    pub fn job_waits_for_account(&self, job: &Job) -> Option<&str> {
        if job.state.is_finished() || self.shared.config().serves(job) {
            return None;
        }
        self.settings.profiles.iter().find(|profile| profile.id == job.profile_id).map(|profile| profile.name.as_str())
    }

    pub fn rate_status(&self) -> superimage_api::RateStatus {
        self.services.api.rate_status()
    }

    fn saved_jobs(&self) -> Vec<Job> {
        let saved = self.services.library.cache_get(ownership::SAVED).ok().flatten();
        saved.and_then(|(json, _)| serde_json::from_str(&json).ok()).unwrap_or_default()
    }

    /// Whether this session looks after the saved queue (else another program does).
    pub fn owns_queue(&self) -> bool {
        self.ownership.owns()
    }

    /// Takes the queue over when its owner is gone, and takes on what other sessions left.
    fn look_after_queue(&mut self) {
        // Only the window goes on for long enough to do more than it was started for.
        if self.ownership.role != Role::App {
            return;
        }
        let mut jobs = Vec::new();
        if self.ownership.take() {
            jobs = self.saved_jobs();
            self.shared.owns_queue.store(true, Ordering::Relaxed);
            self.update_runner_config();
        }
        if !self.ownership.owns() {
            return;
        }
        let (left, keys) = ownership::handed_over(&self.services.library);
        jobs.extend(left);
        if jobs.is_empty() && keys.is_empty() {
            return;
        }
        let held = self.shared.queue().adopt(jobs);
        if let Some(worker) = &self.worker {
            worker.persist();
        }
        ownership::forget(&self.services.library, &keys);
        self.shared.wake();
        if held > 0 {
            self.notice(Notice::info(
                "Jobs on hold",
                format!("{held} job(s) of another SuperImage session are on hold. Resume the queue to send them."),
            ));
        }
    }

    fn restore_queue(&mut self) {
        let jobs = self.saved_jobs();
        let held = {
            let mut queue = self.shared.queue();
            let held = queue.restore(jobs);
            self.first_own_job = queue.next_id;
            // A command sends its own job; what was waiting stays on hold.
            queue.paused &= self.ownership.role == Role::App;
            held
        };
        if held > 0 {
            self.notice(Notice::info("Queue paused", format!("{held} job(s) from the last session are on hold. Resume the queue to send them.")));
        }
    }

    /// A copy of `job` that the account in use now pays for. A cloud folder of another account
    /// means nothing to this one.
    pub(crate) fn renewed(&self, job: &Job) -> Job {
        let mut copy = job.fresh(now_millis());
        let active = self.active_profile_id();
        if copy.profile_id != active {
            copy.profile_id = active;
            match &mut copy.request {
                superimage_core::JobRequest::Classic { request, .. } => request.folder_id = None,
                superimage_core::JobRequest::Gem { request, .. } => request.folder_id = None,
                superimage_core::JobRequest::Tool { request, .. } => request.folder_id = None,
            }
        }
        // What the runner noted while it sent the original does not apply to the copy.
        if let Value::Object(params) = &mut copy.params {
            for noted in ["taskId", "chainedExisting", OVER_LIMIT] {
                params.remove(noted);
            }
        }
        copy
    }

    pub(crate) fn queue_jobs(&mut self, mut jobs: Vec<Job>) -> Vec<JobId> {
        if self.over_limit_once {
            for params in jobs.iter_mut().filter_map(|job| job.params.as_object_mut()) {
                params.insert(OVER_LIMIT.into(), Value::Bool(true));
            }
        }
        let ids = {
            let mut queue = self.shared.queue();
            jobs.into_iter().map(|job| queue.push(job)).collect()
        };
        self.shared.wake();
        ids
    }

    /// Holds queued jobs that would pass a spending limit by now: it was lowered, or something
    /// cost more than was listed. Resuming the queue looks again.
    pub(crate) fn hold_over_limits(&mut self) {
        let budget = &self.settings.budget;
        let limits =
            [budget.daily_credits, budget.daily_gems, budget.session_credits, budget.session_gems, budget.monthly_credits, budget.monthly_gems];
        self.limits_checked = self.spend_revision;
        if limits.iter().all(Option::is_none) {
            return;
        }
        let mut spent = self.spent();
        let profile = self.active_profile_id();
        let mut held = 0;
        {
            use superimage_core::JobState;
            use superimage_core::budget::{BudgetCheck, check};
            let mut queue = self.shared.queue();
            let mut waiting: Vec<&mut Job> = queue.jobs.iter_mut().filter(|job| job.profile_id.is_empty() || job.profile_id == profile).collect();
            // One being sent is as good as paid.
            waiting.sort_by_key(|job| job.state != JobState::Submitting);
            for job in waiting.into_iter().filter(|job| matches!(job.state, JobState::Submitting | JobState::Queued)) {
                let waived = job.params.get(OVER_LIMIT).and_then(Value::as_bool) == Some(true);
                let reason = match check(budget, spent, &job.estimate) {
                    BudgetCheck::Blocked { reason } => Some(reason),
                    BudgetCheck::OverMonthlyLimit { reason } if !waived => Some(reason),
                    _ => None,
                };
                if let Some(reason) = reason.filter(|_| job.state == JobState::Queued) {
                    job.state = JobState::Held { reason: format!("{reason} Then resume the queue.") };
                    held += 1;
                } else {
                    let cost = job.estimate.cost;
                    spent = Spent { today: spent.today + cost, session: spent.session + cost, month: spent.month + cost };
                }
            }
            queue.dirty |= held > 0;
        }
        if held > 0 {
            self.notice(Notice::info(
                "Jobs on hold",
                format!("{held} job(s) would pass a spending limit and wait on the Queue page. Settings → Costs changes the limits."),
            ));
        }
    }

    /// The same as [`Session::spent`], read from the library now: other programs spend too, and
    /// a decision about money must not rest on what was so a moment ago.
    pub(crate) fn spent_now(&self) -> Result<Spent, superimage_library::LibraryError> {
        let profile = self.active_profile_id();
        let since = |start| self.services.library.spent_since(start, Some(&profile));
        Ok(Spent {
            today: since(start_of_today())?,
            month: since(start_of_budget_month(self.settings.budget.month_start_day))?,
            session: self.spent_session,
        })
    }

    /// What has been spent today (this profile, from the library's records) and this session.
    /// Cheap enough to call every frame: the library is asked once per day, profile and spend.
    pub fn spent(&self) -> Spent {
        // The library revision moves when another process (the CLI, the MCP server) added results.
        let month_start = start_of_budget_month(self.settings.budget.month_start_day);
        let key = (start_of_today(), month_start, self.spend_revision, self.library_revision, self.active_profile_id());
        let mut cache = self.spent_today.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (today, month) = match cache.as_ref() {
            Some((cached, costs)) if *cached == key => *costs,
            _ => {
                let today = self.services.library.spent_since(key.0, Some(&key.4)).unwrap_or(Cost::ZERO);
                let month = self.services.library.spent_since(key.1, Some(&key.4)).unwrap_or(Cost::ZERO);
                *cache = Some((key, (today, month)));
                (today, month)
            }
        };
        Spent { today, session: self.spent_session, month }
    }

    /// Lets the next guarded spend pass the monthly limit, once: for the window's "this time
    /// anyway", set around exactly one command and cleared after it. Not a command, so neither
    /// MCP nor the CLI can reach it.
    pub fn allow_over_limit_once(&mut self, allow: bool) {
        self.over_limit_once = allow;
    }

    pub(crate) fn over_limit_allowed(&self) -> bool {
        self.over_limit_once
    }

    /// Warns once per budget month at 75 %, 90 % and 100 % of the monthly limit.
    fn warn_about_month(&mut self) {
        let budget = self.settings.budget.clone();
        let used = self.spent().month;
        let Some(share) = superimage_core::budget::month_share(&budget, used) else { return };
        let Some(level) = superimage_core::budget::month_warning(share) else { return };
        let about = MonthLimits { start: start_of_budget_month(budget.month_start_day), credits: budget.monthly_credits, gems: budget.monthly_gems };
        let (warned_about, warned_level) = &self.month_warned;
        if *warned_about == about && *warned_level >= level {
            return;
        }
        self.month_warned = (about, level);
        let of = |used: f64, limit: Option<f64>, unit: &str| {
            limit.map(|limit| format!("{} of {} {unit}", superimage_core::cost::amount(used), superimage_core::cost::amount(limit)))
        };
        let detail = [of(used.credits, budget.monthly_credits, "credits"), of(used.gems, budget.monthly_gems, "gems")]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
        let notice = if level >= 100 {
            Notice {
                kind: NoticeKind::Error,
                title: "This month's limit is reached".into(),
                body: format!(
                    "{detail} this budget month. Nothing paid starts unless you say \"this time anyway\"; Settings → Costs changes the limit."
                ),
                desktop: true,
            }
        } else {
            Notice {
                kind: NoticeKind::Info,
                title: format!("{level} % of this month's limit used"),
                body: format!("{detail} this budget month. At 100 % nothing paid starts without your OK."),
                desktop: level >= 90,
            }
        };
        self.notice(notice);
    }

    /// Steps the runner once when it has no thread of its own (tests).
    pub fn step_runner(&mut self) -> bool {
        // A command that only asks something leaves the queue alone.
        match self.manual_runner.as_mut().filter(|_| self.ownership.role == Role::App) {
            Some(runner) => runner.tick(),
            None => false,
        }
    }

    /// Called by background threads (watch folders) after they reported something, so a window
    /// that is idle looks at it: the desktop app passes `ctx.request_repaint`.
    pub fn set_waker(&mut self, wake: Box<dyn Fn() + Send>) {
        self.shared.set_waker(wake);
    }

    // --- Background tasks --------------------------------------------------------------------

    pub(crate) fn start_task(
        &mut self,
        kind: TaskKind,
        label: &str,
        work: impl FnOnce(Arc<AtomicBool>) -> Result<TaskOutput, String> + Send + 'static,
    ) -> TaskId {
        let id = TaskId(self.next_task);
        self.next_task += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.tasks.insert(id, TaskRecord { id, kind: kind.clone(), label: label.to_owned(), outcome: None, cancel: cancel.clone() });
        let name = match &kind {
            TaskKind::Claude(_) => "claude",
            TaskKind::Cloud => "cloud",
            _ => "work",
        };
        // What Claude answers on this thread is booked to the feature (Usage page).
        let feature = if let TaskKind::Claude(task) = &kind { Some(*task) } else { None };
        tasks::spawn(self.events_tx.clone(), id, name, move || {
            services::meter_as(feature);
            work(cancel)
        });
        id
    }

    pub fn tasks(&self) -> impl Iterator<Item = &TaskRecord> {
        self.tasks.values()
    }

    /// Whether a task of this kind is still running.
    pub fn busy(&self, kind: &TaskKind) -> bool {
        self.tasks.values().any(|task| &task.kind == kind && task.outcome.is_none())
    }

    /// Why the latest task of this kind failed, if it did. What a page loads on its own must
    /// not be asked for again right after it failed: that would never end.
    pub fn last_failure(&self, kind: &TaskKind) -> Option<&str> {
        let latest = self.tasks.values().rev().find(|task| &task.kind == kind)?;
        latest.outcome.as_ref()?.as_ref().err().map(String::as_str)
    }

    pub fn task(&self, id: TaskId) -> Option<&TaskRecord> {
        self.tasks.get(&id)
    }

    pub fn cancel_task(&mut self, id: TaskId) {
        if let Some(task) = self.tasks.get(&id) {
            task.cancel.store(true, Ordering::Relaxed);
        }
    }

    // --- Claude, cloud -----------------------------------------------------------------------

    pub fn claude(&self) -> &ClaudeState {
        &self.claude
    }

    pub fn cloud(&self) -> &CloudState {
        &self.cloud
    }

    /// Moves on every account change (see [`Session::cloud`]).
    pub fn cloud_epoch(&self) -> u64 {
        self.cloud_epoch
    }

    // --- Library -----------------------------------------------------------------------------

    pub fn library(&self) -> &Arc<Library> {
        &self.services.library
    }

    /// Counts library changes (new results, edits, entries from another process).
    pub fn library_revision(&self) -> u64 {
        self.library_revision
    }

    pub(crate) fn library_changed(&mut self) {
        self.library_revision += 1;
        self.latest_library_id = self.services.library.latest_id().ok().flatten();
    }

    pub fn services(&self) -> &Services {
        &self.services
    }

    // --- Events and notices ------------------------------------------------------------------

    pub(crate) fn notice(&mut self, notice: Notice) {
        self.notices.push(notice);
    }

    /// Notices since the last call: toasts and desktop notifications for the window.
    pub fn take_notices(&mut self) -> Vec<Notice> {
        std::mem::take(&mut self.notices)
    }

    /// Applies what worker threads reported. Returns whether anything changed (repaint).
    pub fn pump(&mut self) -> bool {
        let mut changed = false;
        while let Ok(event) = self.events_rx.try_recv() {
            changed = true;
            self.handle(event);
        }
        if self.last_library_check.is_none_or(|at| at.elapsed() >= LIBRARY_CHECK_INTERVAL) {
            self.last_library_check = Some(Instant::now());
            self.refresh_settings();
            self.adopt_workspace();
            let latest = self.services.library.latest_id().ok().flatten();
            if latest != self.latest_library_id {
                self.latest_library_id = latest;
                self.library_revision += 1;
                changed = true;
            }
            self.look_after_queue();
        }
        self.save_workspace(false);
        if self.limits_checked != self.spend_revision {
            self.hold_over_limits();
        }
        self.warn_about_month();
        changed
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::JobChanged => {}
            Event::JobFinished { ok, label, images, error } => {
                if ok {
                    let body = if images == 1 { label } else { format!("{label} ({images} images)") };
                    self.notice(Notice { kind: NoticeKind::Success, title: "Ready".into(), body, desktop: true });
                } else if let Some(error) = error {
                    self.notice(Notice { kind: NoticeKind::Error, title: format!("Failed: {label}"), body: error, desktop: true });
                }
            }
            Event::ModelLimit { model, max_images } => {
                self.catalog.limits.max_images.insert(model, max_images);
                self.save_catalog();
            }
            Event::ModelUnavailable { model } => {
                self.catalog.limits.unavailable.insert(model, now_millis());
                self.save_catalog();
            }
            Event::Spent { cost, credits_left, gems_left } => {
                self.spent_session += cost;
                self.spend_revision += 1;
                if let Some(account) = self.account.as_mut() {
                    if let Some(credits) = credits_left {
                        account.credits = credits;
                    } else {
                        account.credits -= cost.credits;
                    }
                    if let Some(gems) = gems_left {
                        account.gems = gems;
                    } else {
                        account.gems -= cost.gems;
                    }
                }
            }
            Event::Refunded { cost, profile } => {
                self.spent_session =
                    Cost { credits: (self.spent_session.credits - cost.credits).max(0.0), gems: (self.spent_session.gems - cost.gems).max(0.0) };
                self.spend_revision += 1;
                if profile == self.active_profile_id()
                    && let Some(account) = self.account.as_mut()
                {
                    account.credits += cost.credits;
                    account.gems += cost.gems;
                }
            }
            Event::LibraryChanged => self.library_changed(),
            Event::Task { id, result } => self.task_finished(id, result),
            Event::Stream(event) => self.claude.director.log.push(event),
            Event::ClaudeSpent(cost, feature) => self.claude.book(cost, feature),
            Event::WatchFound { folder, path, stamp } => commands::watch_found(self, &folder, path, stamp),
            Event::WatchRenamed { from, to } => commands::watch_renamed(self, &from, &to),
            Event::Notice(notice) => self.notice(notice),
        }
    }

    fn task_finished(&mut self, id: TaskId, result: Result<TaskOutput, String>) {
        let outcome = match result {
            Ok(output) => commands::apply_task_output(self, id, output),
            Err(error) => {
                // A listing or balance stopped by an account change says nothing about the account
                // in use now. Everything else reports its end, also when the user stopped it.
                let task = self.tasks.get(&id);
                let stale = task.is_some_and(|task| {
                    task.cancel.load(Ordering::Relaxed) && matches!(task.kind, TaskKind::Cloud | TaskKind::Account | TaskKind::Catalog)
                });
                if let Some(kind) = task.map(|task| task.kind.clone()).filter(|_| !stale) {
                    commands::task_failed(self, &kind, &error);
                }
                Err(error)
            }
        };
        if let Some(task) = self.tasks.get_mut(&id) {
            task.outcome = Some(outcome);
        }
        // Keep the record list short: finished tasks older than the last 100 are dropped.
        if self.tasks.len() > 150 {
            let finished: Vec<TaskId> = self.tasks.values().filter(|task| task.outcome.is_some()).map(|task| task.id).collect();
            for old in finished.iter().take(finished.len().saturating_sub(100)) {
                self.tasks.remove(old);
            }
        }
    }

    // --- Waiting (CLI, MCP) ------------------------------------------------------------------

    /// Pumps until the task finished or `timeout` passed; returns its outcome.
    pub fn wait_task(&mut self, id: TaskId, timeout: Duration) -> Option<Result<Value, String>> {
        let start = Instant::now();
        loop {
            self.pump();
            if let Some(outcome) = self.tasks.get(&id).and_then(|task| task.outcome.clone()) {
                return Some(outcome);
            }
            if start.elapsed() >= timeout {
                return None;
            }
            if !self.step_runner() {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }

    /// Pumps until every job is finished or `timeout` passed; returns the jobs.
    pub fn wait_jobs(&mut self, ids: &[JobId], timeout: Duration) -> Vec<Job> {
        let start = Instant::now();
        loop {
            self.pump();
            let jobs: Vec<Job> = ids.iter().filter_map(|id| self.job(*id)).collect();
            if jobs.iter().all(|job| job.state.is_settled()) || start.elapsed() >= timeout {
                return jobs;
            }
            if !self.step_runner() {
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    }

    /// A summary for scripts and agents.
    pub fn inspect(&self) -> Value {
        let (pending, pending_cost) = self.queue_summary();
        json!({
            "profile": self.settings.active(),
            "account": self.account,
            "hasKey": self.has_key(),
            "models": self.catalog.models.len(),
            "draft": self.workspace.draft,
            "queue": {"pending": pending, "pendingCost": pending_cost, "paused": self.queue_paused()},
            "selection": self.selection,
            "spent": self.spent(),
            "canUndo": self.can_undo(),
            "canRedo": self.can_redo(),
        })
    }

    /// Stops the background threads and saves. Called when the window closes, so it never waits
    /// for the network: a call that hangs ends with the process (a job being sent gets a moment).
    pub fn shutdown(&mut self) {
        let Some(worker) = self.worker.take() else { return };
        self.commit_gesture();
        self.save_workspace(true);
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.wake();
        for task in self.tasks.values() {
            task.cancel.store(true, Ordering::Relaxed);
        }
        self.claude.director.cancel.store(true, Ordering::Relaxed);
        // Claude Code runs as a process of its own: let the workers end it, or it goes on (and
        // costs) after the window is gone.
        let started = Instant::now();
        while started.elapsed() < CLAUDE_CLOSE_WAIT
            && self.tasks.values().any(|task| matches!(task.kind, TaskKind::Claude(_)) && task.outcome.is_none())
        {
            self.pump();
            std::thread::sleep(Duration::from_millis(20));
        }
        worker.wind_down();
        if !self.owns_queue() {
            let mine = |job: &&Job| !job.state.is_finished() && job.id.0 >= self.first_own_job;
            let left: Vec<Job> = self.shared.queue().jobs.iter().filter(mine).cloned().collect();
            ownership::hand_over(&self.services.library, &left);
        }
    }

    /// The path of the `superimage-cli` binary agents use, if known.
    pub fn cli_exe(&self) -> Option<PathBuf> {
        self.services.cli_exe.clone()
    }

    /// The models Claude may advise on or use (classic and premium image models).
    pub(crate) fn model_by_key(&self, key: &str) -> Option<&superimage_core::Model> {
        self.catalog.find(key)
    }

    /// The model of the form.
    pub fn draft_model(&self) -> Option<&superimage_core::Model> {
        self.workspace.draft.model_id.as_ref().and_then(|id| self.catalog.model(id))
    }

    pub(crate) fn remote_id_of(&self, image: ImageId) -> Option<RemoteId> {
        self.services.library.get(image).ok().flatten().and_then(|image| image.remote_id)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The settings file, or the defaults; when the file was damaged, also what to tell the user
/// (the damaged file is kept beside it).
fn load_settings(dir: &std::path::Path) -> (Settings, Option<Notice>) {
    let path = dir.join(SETTINGS_FILE);
    match std::fs::read(&path) {
        Ok(bytes) => match Settings::from_json(&bytes) {
            Ok(settings) => (settings, None),
            Err(error) => {
                let aside = dir.join(format!("settings.broken-{}.json", now_millis()));
                let _ = std::fs::rename(&path, &aside);
                log::warn!("settings could not be read ({error}); using defaults");
                let notice = Notice::error(
                    "The settings could not be read",
                    format!(
                        "SuperImage Studio started with its default settings; add your account again in Settings → Accounts. The damaged file was kept as {}.",
                        aside.display()
                    ),
                );
                (Settings::default(), Some(notice))
            }
        },
        Err(_) => (Settings::default(), None),
    }
}

fn load_workspace(dir: &std::path::Path) -> (Workspace, Option<Notice>) {
    let path = dir.join(WORKSPACE_FILE);
    match std::fs::read(&path) {
        Ok(bytes) => match Workspace::read(&bytes) {
            Ok(workspace) => (workspace, None),
            Err(error) => {
                let aside = dir.join(format!("workspace.broken-{}.json", now_millis()));
                let _ = std::fs::rename(&path, &aside);
                log::warn!("the workspace could not be read ({error}); starting fresh");
                let notice = Notice::error(
                    "The form and presets could not be read",
                    format!("They start fresh. The damaged file was kept as {}.", aside.display()),
                );
                (Workspace::default(), Some(notice))
            }
        },
        Err(_) => (Workspace::default(), None),
    }
}

const SETTINGS_FILE: &str = "settings.json";
const WORKSPACE_FILE: &str = "workspace.json";
/// Marks a job the user let pass the monthly limit ("this time anyway").
const OVER_LIMIT: &str = "overLimit";

/// A file as this session last read or wrote it, and what tells that state from a later one.
struct OnDisk<T> {
    stamp: Option<(u64, std::time::SystemTime)>,
    content: T,
}

fn stamp_of(path: &std::path::Path) -> Option<(u64, std::time::SystemTime)> {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}

fn read_settings(path: &std::path::Path) -> Option<Settings> {
    let bytes = std::fs::read(path).ok()?;
    Settings::from_json(&bytes).map_err(|error| log::warn!("the changed settings could not be read: {error}")).ok()
}

/// The budget month a warning was about, with its limits: a raised limit warns again.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct MonthLimits {
    start: i64,
    credits: Option<f64>,
    gems: Option<f64>,
}

/// What `Session::spent` cached: (start of the day, start of the budget month, spend and library
/// revisions, profile) and the amounts (today, this budget month).
type SpentKey = ((i64, i64, u64, u64, String), (Cost, Cost));

/// The budget month that holds `today`: its first and last day, for a month that starts on
/// `start_day` (the billing day, say; in shorter months it starts on their last day).
pub fn budget_month(today: Date, start_day: u32) -> (Date, Date) {
    let start_in = |month: Date| -> Date {
        let day = i8::try_from(start_day).unwrap_or(i8::MAX).clamp(1, month.days_in_month());
        month.with().day(day).build().unwrap_or(month)
    };
    let this_start = start_in(today);
    let first = if today >= this_start { this_start } else { today.first_of_month().yesterday().map_or(this_start, start_in) };
    let next = first.last_of_month().tomorrow().map_or(first, start_in);
    (first, next.yesterday().unwrap_or(next))
}

/// Unix ms of local midnight on the first day of the current budget month.
pub fn start_of_budget_month(start_day: u32) -> i64 {
    let (first, _) = budget_month(today(), start_day);
    start_of_day(first)
}

/// Unix ms of local midnight today.
pub fn start_of_today() -> i64 {
    start_of_day(today())
}

/// Today's local date.
pub fn today() -> Date {
    ZonedDateTime::now().date()
}

/// Unix ms of a local day's first moment (after midnight where the clocks skip it).
pub fn start_of_day(day: Date) -> i64 {
    day.to_zoned_datetime(TimeZone::system()).map_or(0, |start| start.timestamp().as_millisecond())
}
