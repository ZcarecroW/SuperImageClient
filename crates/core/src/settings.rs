//! Preferences that are not part of the undoable workspace. Saved as JSON in the config folder.
//! Secrets are never here: API keys live in the OS keychain.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::request::ToolKind;

/// The settings file version this build writes.
pub const SETTINGS_VERSION: u32 = 1;

/// A Supermachine account the app knows. The key is in the keychain under `id`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Profile {
    /// Stable, generated; the keychain entry's user name.
    pub id: String,
    pub name: String,
    /// The account's e-mail as last reported by `GET /user`, to tell profiles apart.
    pub email: String,
    /// The last characters of the key, for display ("…r17rto").
    pub key_hint: String,
}

/// What Claude is used for. Each task has its own model and switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ClaudeTask {
    Ideas,
    Enhance,
    Translate,
    Critique,
    Tagging,
    Advisor,
    Storyboard,
    Chat,
    Director,
}

impl ClaudeTask {
    pub const ALL: [ClaudeTask; 9] = [
        ClaudeTask::Ideas,
        ClaudeTask::Enhance,
        ClaudeTask::Translate,
        ClaudeTask::Critique,
        ClaudeTask::Tagging,
        ClaudeTask::Advisor,
        ClaudeTask::Storyboard,
        ClaudeTask::Chat,
        ClaudeTask::Director,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ClaudeTask::Ideas => "Idea to prompts",
            ClaudeTask::Enhance => "Improve prompt",
            ClaudeTask::Translate => "Translate prompt",
            ClaudeTask::Critique => "Critique image",
            ClaudeTask::Tagging => "Auto-tag images",
            ClaudeTask::Advisor => "Model advisor",
            ClaudeTask::Storyboard => "Storyboard planner",
            ClaudeTask::Chat => "Chat",
            ClaudeTask::Director => "Creative director",
        }
    }

    pub fn help(self) -> &'static str {
        match self {
            ClaudeTask::Ideas => "Turns a few words (in any language) into ready-to-use English prompts for the chosen model.",
            ClaudeTask::Enhance => "Rewrites the current prompt: more detail, shorter, another style, or for another model.",
            ClaudeTask::Translate => "Translates a prompt into English, which the image models understand best.",
            ClaudeTask::Critique => {
                "Shows Claude a result and your intent; Claude says what is off and proposes a better prompt. Sends the image, which costs more tokens."
            }
            ClaudeTask::Tagging => {
                "Lets Claude look at library images and give them a title and tags for search. Sends images, which costs tokens per image."
            }
            ClaudeTask::Advisor => "Recommends models for what you want to make, from the catalog and your own ratings.",
            ClaudeTask::Storyboard => "Plans a series of consistent images (a story, a comic, a product set) as a list of prompts.",
            ClaudeTask::Chat => "A chat beside your work that knows the current prompt and, if you allow it, the selected image.",
            ClaudeTask::Director => "An agent that plans, generates, looks at results and iterates on its own, within a credit budget you set.",
        }
    }

    /// Whether the task sends pictures to Claude (and so is off until the user turns it on).
    pub fn sends_images(self) -> bool {
        matches!(self, ClaudeTask::Critique | ClaudeTask::Tagging | ClaudeTask::Director)
    }

    pub fn default_model(self) -> &'static str {
        match self {
            ClaudeTask::Translate | ClaudeTask::Tagging => "haiku",
            ClaudeTask::Director => "opus",
            _ => "sonnet",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ClaudeTaskSettings {
    pub enabled: bool,
    /// A Claude Code model alias (fable, opus, sonnet, haiku) or a full model name.
    pub model: String,
    /// low, medium, high, xhigh, max; empty: the CLI's default.
    pub effort: String,
}

impl Default for ClaudeTaskSettings {
    fn default() -> Self {
        Self { enabled: true, model: "sonnet".into(), effort: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ClaudeSettings {
    /// Master switch for everything Claude.
    pub enabled: bool,
    /// Path to the `claude` executable; empty: search the PATH.
    pub cli_path: String,
    pub tasks: BTreeMap<ClaudeTask, ClaudeTaskSettings>,
    /// Longest side of an image sent to Claude, in pixels. Smaller is cheaper.
    pub image_max_side: u32,
    /// Seconds before a Claude call is given up.
    pub timeout_secs: u32,
    /// Extra instructions added to every prompt-writing task (house style, things to avoid).
    pub house_style: String,
    /// How many prompts "Idea to prompts" writes.
    pub idea_count: u32,
}

impl Default for ClaudeSettings {
    fn default() -> Self {
        let tasks = ClaudeTask::ALL
            .iter()
            .map(|task| (*task, ClaudeTaskSettings { enabled: !task.sends_images(), model: task.default_model().to_owned(), effort: String::new() }))
            .collect();
        Self { enabled: true, cli_path: String::new(), tasks, image_max_side: 768, timeout_secs: 180, house_style: String::new(), idea_count: 4 }
    }
}

impl ClaudeSettings {
    /// The settings of one task (defaults when the file lacks it).
    pub fn task(&self, task: ClaudeTask) -> ClaudeTaskSettings {
        self.tasks.get(&task).cloned().unwrap_or_else(|| ClaudeTaskSettings {
            enabled: !task.sends_images(),
            model: task.default_model().to_owned(),
            effort: String::new(),
        })
    }

    pub fn is_enabled(&self, task: ClaudeTask) -> bool {
        self.enabled && self.task(task).enabled
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BudgetSettings {
    /// Ask before a request (or batch) that costs more than this many credits. 0: never ask.
    pub confirm_above_credits: f64,
    /// Ask before anything that costs more than this many gems. 0: never ask.
    pub confirm_above_gems: f64,
    /// Stop when this many credits were spent today. `None`: no limit.
    pub daily_credits: Option<f64>,
    pub daily_gems: Option<f64>,
    /// Stop when this many credits were spent since the app started.
    pub session_credits: Option<f64>,
    pub session_gems: Option<f64>,
    /// At this many credits spent in the budget month, nothing paid starts unless the user says
    /// "this time anyway" in the window (agents cannot). Warnings come at 75 % and 90 %.
    /// `None`: no monthly limit.
    pub monthly_credits: Option<f64>,
    pub monthly_gems: Option<f64>,
    /// The day of the month a budget month starts, such as the billing day (1–31; in shorter
    /// months the last day).
    pub month_start_day: u32,
}

impl Default for BudgetSettings {
    fn default() -> Self {
        Self {
            confirm_above_credits: 20.0,
            confirm_above_gems: 1.0,
            daily_credits: None,
            daily_gems: None,
            session_credits: None,
            session_gems: None,
            monthly_credits: None,
            monthly_gems: None,
            month_start_day: 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LibrarySettings {
    /// Where images are stored; empty: `<Pictures>/SuperImage Studio`.
    pub dir: String,
    /// Write the generation parameters into each PNG (a `parameters` text chunk).
    pub embed_metadata: bool,
    /// Longest side of a thumbnail, in pixels.
    pub thumbnail_size: u32,
    /// The order of the Supermachine folders in the cloud gallery.
    pub cloud_folder_sort: crate::remote::FolderSort,
    /// Most disk space the cache of cloud pictures takes, in MB (the oldest go first).
    pub cache_limit_mb: u32,
    /// The Supermachine folder the app's own new pictures go into (created when missing), so
    /// the gallery API can list them. Empty: no folder.
    pub cloud_folder: String,
    /// Cloud sync connections (Supermachine → this computer).
    pub sync_connections: Vec<crate::sync::SyncConnection>,
}

impl LibrarySettings {
    /// The default cache size: 1 GB.
    pub const DEFAULT_CACHE_MB: u32 = 1024;
    /// The smallest and largest cache allowed, in MB.
    pub const CACHE_MB_RANGE: std::ops::RangeInclusive<u32> = 100..=100_000;
    /// The default cloud folder for new pictures.
    pub const DEFAULT_CLOUD_FOLDER: &'static str = "SuperImage Studio";
    /// Longest cloud folder name kept.
    pub const MAX_CLOUD_FOLDER_CHARS: usize = 100;

    /// Repairs the cloud and sync fields (hand-edited files, old versions).
    fn repair_cloud(&mut self) {
        self.cache_limit_mb = self.cache_limit_mb.clamp(*Self::CACHE_MB_RANGE.start(), *Self::CACHE_MB_RANGE.end());
        self.cloud_folder =
            self.cloud_folder.trim().chars().filter(|c| !c.is_control()).take(Self::MAX_CLOUD_FOLDER_CHARS).collect::<String>().trim().to_owned();
        let mut seen = std::collections::BTreeSet::new();
        self.sync_connections.retain(|connection| !connection.id.is_empty() && seen.insert(connection.id.clone()));
        for connection in &mut self.sync_connections {
            connection.repair();
        }
    }
}

impl Default for LibrarySettings {
    fn default() -> Self {
        Self {
            dir: String::new(),
            embed_metadata: true,
            thumbnail_size: 384,
            cloud_folder_sort: crate::remote::FolderSort::default(),
            cache_limit_mb: Self::DEFAULT_CACHE_MB,
            cloud_folder: Self::DEFAULT_CLOUD_FOLDER.to_owned(),
            sync_connections: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NotificationSettings {
    pub enabled: bool,
    pub sound: bool,
    /// Only notify while the window is not focused.
    pub only_in_background: bool,
}

impl Default for NotificationSettings {
    fn default() -> Self {
        Self { enabled: true, sound: false, only_in_background: true }
    }
}

/// A folder whose new images are sent through a tool automatically.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WatchFolder {
    pub id: String,
    pub path: String,
    pub enabled: bool,
    pub tool: ToolKind,
    /// The tool's settings (see `ToolRequest::settings`).
    pub settings: Map<String, Value>,
    /// Unix ms when it was added: files created after it count as new on the first scan, even
    /// before the queue runner has looked at the folder.
    pub added_at: i64,
    /// A folder each result is saved into as well ("" = none). Never the watched folder itself:
    /// the results would be processed again.
    pub output_folder: String,
    /// Keeps the results in the library. Off needs an output folder.
    pub to_library: bool,
    /// The names of the files in the output folder, as a `naming` template ("" = the default
    /// [`WatchFolder::DEFAULT_TEMPLATE`]). A prefix or suffix is a template around `{name}`.
    pub name_template: String,
    /// What happens to the original picture once its result is saved.
    pub original: WatchOriginal,
    /// Watches the folders inside it too.
    pub subfolders: bool,
    /// Network drive: lists the folder every [`WatchFolder::poll_secs`] seconds instead of
    /// waiting for change events, which shares (SMB, NFS) do not deliver reliably.
    pub poll: bool,
    pub poll_secs: u32,
}

/// What happens to a watch folder's original picture after its result is saved.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WatchOriginal {
    /// It stays where it is.
    #[default]
    Leave,
    /// It moves into the subfolder `processed` of the watched folder.
    Processed,
    /// It goes to the recycle bin (the trash), from where it can be restored.
    RecycleBin,
}

impl WatchOriginal {
    pub const ALL: [WatchOriginal; 3] = [WatchOriginal::Leave, WatchOriginal::Processed, WatchOriginal::RecycleBin];

    pub fn label(self) -> &'static str {
        match self {
            WatchOriginal::Leave => "Leave it",
            WatchOriginal::Processed => "Move to processed",
            WatchOriginal::RecycleBin => "Recycle bin",
        }
    }
}

impl WatchFolder {
    /// File names in the output folder when no template is set: `photo.png` → `photo_upscaled.png`.
    pub const DEFAULT_TEMPLATE: &str = "{name}_{tool}";
    /// The subfolder originals move into.
    pub const PROCESSED: &str = "processed";
    /// Seconds between two looks at a network folder when none is set, and the allowed range.
    pub const POLL_SECS: u32 = 5;
    pub const POLL_RANGE: std::ops::RangeInclusive<u32> = 2..=60;

    /// The output file-name template in effect.
    pub fn template(&self) -> &str {
        if self.name_template.trim().is_empty() { Self::DEFAULT_TEMPLATE } else { self.name_template.trim() }
    }

    /// Seconds between two looks at a network folder, within [`WatchFolder::POLL_RANGE`].
    pub fn poll_interval(&self) -> u32 {
        if self.poll_secs == 0 { Self::POLL_SECS } else { self.poll_secs.clamp(*Self::POLL_RANGE.start(), *Self::POLL_RANGE.end()) }
    }
}

impl Default for WatchFolder {
    fn default() -> Self {
        Self {
            id: String::new(),
            path: String::new(),
            enabled: true,
            tool: ToolKind::Upscale,
            settings: Map::new(),
            added_at: 0,
            output_folder: String::new(),
            to_library: true,
            name_template: String::new(),
            original: WatchOriginal::Leave,
            subfolders: false,
            poll: false,
            poll_secs: Self::POLL_SECS,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GenerationSettings {
    /// Seconds between status checks of a running image job.
    pub poll_secs: u32,
    /// Seconds between status checks of a running video job.
    pub video_poll_secs: u32,
    /// Give up on a job that has not finished after this many minutes.
    pub timeout_minutes: u32,
    /// Jobs submitted at the same time (the API allows 10 writes a minute).
    pub parallel_jobs: u32,
}

impl Default for GenerationSettings {
    fn default() -> Self {
        Self { poll_secs: 3, video_poll_secs: 12, timeout_minutes: 20, parallel_jobs: 4 }
    }
}

/// How images leave the library: file names and the folders saved to recently.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ExportSettings {
    /// File-name template (see `naming::PLACEHOLDERS`), e.g. `{prompt}_{date}_{n}`.
    pub name_template: String,
    /// Folders saved to recently, newest first, at most [`ExportSettings::MAX_RECENT_FOLDERS`].
    pub recent_folders: Vec<String>,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self { name_template: crate::naming::DEFAULT_TEMPLATE.to_owned(), recent_folders: Vec::new() }
    }
}

impl ExportSettings {
    pub const MAX_RECENT_FOLDERS: usize = 5;

    /// Puts `folder` first in the recent folders (moving it if it is already listed, also when
    /// it is written differently: a trailing separator, or other letter case on Windows).
    /// Returns whether anything changed.
    pub fn remember_folder(&mut self, folder: &str) -> bool {
        let folder = trim_folder(folder);
        if folder.is_empty() {
            return false;
        }
        let before = self.recent_folders.clone();
        self.recent_folders.retain(|known| !same_folder(known, folder));
        self.recent_folders.insert(0, folder.to_owned());
        self.recent_folders.truncate(Self::MAX_RECENT_FOLDERS);
        self.recent_folders != before
    }

    fn repair(&mut self) {
        self.name_template = crate::naming::normalize_template(&self.name_template);
        let mut folders: Vec<String> = Vec::new();
        for folder in &self.recent_folders {
            let folder = trim_folder(folder);
            if !folder.is_empty() && !folders.iter().any(|known| same_folder(known, folder)) {
                folders.push(folder.to_owned());
            }
        }
        folders.truncate(Self::MAX_RECENT_FOLDERS);
        self.recent_folders = folders;
    }
}

/// A folder path without surrounding white space or trailing separators (a root such as `/` or
/// `C:\` keeps its separator).
fn trim_folder(folder: &str) -> &str {
    let folder = folder.trim();
    let trimmed = folder.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed.ends_with(':') { folder } else { trimmed }
}

fn same_folder(a: &str, b: &str) -> bool {
    // Windows and macOS file systems ignore case by default; Linux does not.
    if cfg!(any(windows, target_os = "macos")) { a.to_lowercase() == b.to_lowercase() } else { a == b }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UpdateSettings {
    pub check_on_start: bool,
    /// Download a new version found by the automatic check in the background and install it when
    /// the app closes (or with "Restart to update").
    pub auto_install: bool,
    /// Unix seconds of the last check.
    pub last_check: i64,
    /// A version the user chose to skip.
    pub skipped_version: String,
    /// The newest version found. While it is newer than the running one it is not installed yet, so
    /// every start looks again (and finds the download, if it got that far).
    pub found_version: String,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self { check_on_start: true, auto_install: true, last_check: 0, skipped_version: String::new(), found_version: String::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Settings {
    pub version: u32,
    pub profiles: Vec<Profile>,
    pub active_profile: String,
    pub claude: ClaudeSettings,
    pub budget: BudgetSettings,
    pub library: LibrarySettings,
    pub notifications: NotificationSettings,
    pub watch_folders: Vec<WatchFolder>,
    pub generation: GenerationSettings,
    pub updates: UpdateSettings,
    pub export: ExportSettings,
    /// Models the user starred, by id.
    pub favorite_models: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            profiles: Vec::new(),
            active_profile: String::new(),
            claude: ClaudeSettings::default(),
            budget: BudgetSettings::default(),
            library: LibrarySettings::default(),
            notifications: NotificationSettings::default(),
            watch_folders: Vec::new(),
            generation: GenerationSettings::default(),
            updates: UpdateSettings::default(),
            export: ExportSettings::default(),
            favorite_models: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SettingsError {
    #[error("the settings file is not valid: {0}")]
    Invalid(String),
    #[error("the settings were written by a newer version ({0})")]
    Newer(u32),
    #[error("the change is not valid: {0}")]
    BadPatch(String),
}

impl Settings {
    pub fn active(&self) -> Option<&Profile> {
        self.profiles.iter().find(|profile| profile.id == self.active_profile).or_else(|| self.profiles.first())
    }

    /// Reads a settings file. Out-of-range values are repaired.
    pub fn from_json(bytes: &[u8]) -> Result<Self, SettingsError> {
        if bytes.len() > 4 * 1024 * 1024 {
            return Err(SettingsError::Invalid("the file is too large".into()));
        }
        let mut settings: Settings = serde_json::from_slice(bytes).map_err(|error| SettingsError::Invalid(error.to_string()))?;
        if settings.version > SETTINGS_VERSION {
            return Err(SettingsError::Newer(settings.version));
        }
        settings.repair();
        Ok(settings)
    }

    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec_pretty(self).unwrap_or_default()
    }

    /// Applies a JSON merge patch (RFC 7386) and repairs the result. Used by `settings.update`.
    /// A name that is no setting is an error: whoever sets a limit with a typo in its name must not
    /// believe that it holds.
    pub fn patched(&self, patch: &Value) -> Result<Settings, SettingsError> {
        let settings = self.merged(patch)?;
        let value = |settings: &Settings| serde_json::to_value(settings).unwrap_or_default();
        match unknown_name(patch, &value(self), &value(&settings)) {
            Some(name) => Err(SettingsError::BadPatch(format!("there is no setting \"{name}\""))),
            None => Ok(settings),
        }
    }

    fn merged(&self, patch: &Value) -> Result<Settings, SettingsError> {
        let mut value = serde_json::to_value(self).map_err(|error| SettingsError::BadPatch(error.to_string()))?;
        merge(&mut value, patch);
        let mut settings: Settings = serde_json::from_value(value).map_err(|error| SettingsError::BadPatch(error.to_string()))?;
        settings.repair();
        Ok(settings)
    }

    fn repair(&mut self) {
        self.version = SETTINGS_VERSION;
        let generation = &mut self.generation;
        generation.poll_secs = generation.poll_secs.clamp(1, 60);
        generation.video_poll_secs = generation.video_poll_secs.clamp(5, 120);
        generation.timeout_minutes = generation.timeout_minutes.clamp(1, 180);
        generation.parallel_jobs = generation.parallel_jobs.clamp(1, 10);
        self.library.thumbnail_size = self.library.thumbnail_size.clamp(128, 1024);
        self.library.repair_cloud();
        self.claude.image_max_side = self.claude.image_max_side.clamp(256, 2048);
        self.claude.timeout_secs = self.claude.timeout_secs.clamp(20, 1800);
        self.claude.idea_count = self.claude.idea_count.clamp(1, 12);
        self.export.repair();
        let budget = &mut self.budget;
        for value in [&mut budget.confirm_above_credits, &mut budget.confirm_above_gems] {
            if !value.is_finite() || *value < 0.0 {
                *value = 0.0;
            }
        }
        for limit in [
            &mut budget.daily_credits,
            &mut budget.daily_gems,
            &mut budget.session_credits,
            &mut budget.session_gems,
            &mut budget.monthly_credits,
            &mut budget.monthly_gems,
        ] {
            if limit.is_some_and(|value| !value.is_finite() || value < 0.0) {
                *limit = None;
            }
        }
        self.profiles.retain(|profile| !profile.id.is_empty());
        if self.active().is_none_or(|profile| profile.id != self.active_profile) {
            self.active_profile = self.profiles.first().map(|profile| profile.id.clone()).unwrap_or_default();
        }
    }
}

impl Settings {
    /// These settings with what `mine` changed since `base`: the window and a command can both
    /// change the file, and neither may undo what the other did.
    pub fn with_changes(&self, base: &Settings, mine: &Settings) -> Settings {
        let (Ok(base), Ok(changed)) = (serde_json::to_value(base), serde_json::to_value(mine)) else { return mine.clone() };
        self.merged(&difference(&base, &changed)).unwrap_or_else(|_| mine.clone())
    }
}

/// The merge patch that turns `from` into `to` (see [`merge`]).
pub fn difference(from: &Value, to: &Value) -> Value {
    let (Value::Object(from), Value::Object(to)) = (from, to) else { return to.clone() };
    let mut patch = Map::new();
    for (key, value) in to {
        match from.get(key) {
            Some(before) if before == value => {}
            Some(before) => {
                patch.insert(key.clone(), difference(before, value));
            }
            None => {
                patch.insert(key.clone(), value.clone());
            }
        }
    }
    for key in from.keys().filter(|key| !to.contains_key(*key)) {
        patch.insert(key.clone(), Value::Null);
    }
    Value::Object(patch)
}

/// The first name in `patch` that neither the settings before nor after it have, with its groups.
fn unknown_name(patch: &Value, before: &Value, after: &Value) -> Option<String> {
    patch.as_object()?.iter().find_map(|(name, change)| match (before.get(name), after.get(name)) {
        (None, None) => Some(name.clone()),
        (before, after) => unknown_name(change, before.unwrap_or(&Value::Null), after.unwrap_or(&Value::Null)).map(|inner| format!("{name}.{inner}")),
    })
}

/// RFC 7386 JSON merge patch: objects merge, `null` removes, anything else replaces.
pub fn merge(target: &mut Value, patch: &Value) {
    match patch {
        Value::Object(changes) => {
            if !target.is_object() {
                *target = Value::Object(Map::new());
            }
            if let Value::Object(map) = target {
                for (key, change) in changes {
                    if change.is_null() {
                        map.remove(key);
                    } else {
                        merge(map.entry(key.clone()).or_insert(Value::Null), change);
                    }
                }
            }
        }
        other => *target = other.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_sending_claude_tasks_start_switched_off() {
        let settings = Settings::default();
        for task in ClaudeTask::ALL {
            assert_eq!(settings.claude.is_enabled(task), !task.sends_images(), "{task:?}");
        }
    }

    #[test]
    fn a_patch_changes_only_what_it_names_and_repairs_nonsense() {
        let settings = Settings::default();
        let patched = settings.patched(&serde_json::json!({"generation": {"pollSecs": 0}, "budget": {"dailyCredits": 50}})).unwrap();
        assert_eq!(patched.generation.poll_secs, 1, "clamped");
        assert_eq!(patched.budget.daily_credits, Some(50.0));
        assert_eq!(patched.claude, settings.claude);
        assert!(settings.patched(&serde_json::json!({"generation": {"pollSecs": "fast"}})).is_err());
        // Taking a limit away and naming a Claude task are fine, a typo is not.
        assert_eq!(patched.patched(&serde_json::json!({"budget": {"dailyCredits": null}})).unwrap().budget.daily_credits, None);
        assert!(settings.patched(&serde_json::json!({"claude": {"tasks": {"advisor": {"enabled": false}}}})).is_ok());
        for typo in [serde_json::json!({"budget": {"dailyCredit": 25}}), serde_json::json!({"budgets": {"dailyCredits": 25}})] {
            let refused = settings.patched(&typo).unwrap_err().to_string();
            assert!(refused.contains("\"budget.dailyCredit\"") || refused.contains("\"budgets\""), "it names what is wrong: {refused}");
        }
    }

    #[test]
    fn settings_files_without_the_export_section_still_load_with_its_defaults() {
        let old = br#"{"version": 1, "library": {"dir": "D:/Pictures"}, "favoriteModels": ["m1"]}"#;
        let settings = Settings::from_json(old).unwrap();
        assert_eq!(settings.export, ExportSettings::default());
        assert_eq!(settings.library.dir, "D:/Pictures", "the rest still loads");
        let written = Settings::from_json(&settings.to_json()).unwrap();
        assert_eq!(written, settings, "the new section survives a round trip");
    }

    #[test]
    fn recent_folders_keep_the_newest_first_without_duplicates() {
        let mut export = ExportSettings::default();
        for n in 0..8 {
            assert!(export.remember_folder(&format!("C:/out/{n}")));
        }
        assert_eq!(export.recent_folders.len(), ExportSettings::MAX_RECENT_FOLDERS);
        assert_eq!(export.recent_folders[0], "C:/out/7");
        assert!(export.remember_folder("C:/out/5/"), "an older one moves to the front");
        assert_eq!(export.recent_folders[0], "C:/out/5");
        assert_eq!(export.recent_folders.iter().filter(|folder| folder.starts_with("C:/out/5")).count(), 1);
        assert!(!export.remember_folder("C:/out/5"), "already first: nothing changes");
        assert!(!export.remember_folder("   "));
        assert_eq!(export.recent_folders.len(), ExportSettings::MAX_RECENT_FOLDERS);
    }

    #[test]
    fn a_hostile_export_section_is_repaired() {
        let long = "x".repeat(5000);
        let json = format!(r#"{{"export": {{"nameTemplate": "  ", "recentFolders": ["", "/a", "/a/", "/b", "/c", "/d", "/e", "/f", "{long}"]}}}}"#);
        let settings = Settings::from_json(json.as_bytes()).unwrap();
        assert_eq!(settings.export.name_template, crate::naming::DEFAULT_TEMPLATE);
        assert_eq!(settings.export.recent_folders, ["/a", "/b", "/c", "/d", "/e"]);
        let patched = settings.patched(&serde_json::json!({"export": {"nameTemplate": long}})).unwrap();
        assert_eq!(patched.export.name_template.chars().count(), crate::naming::MAX_TEMPLATE_CHARS);
        assert!(settings.patched(&serde_json::json!({"export": {"recentFolders": "C:/"}})).is_err());
    }

    #[test]
    fn hostile_settings_files_are_refused_or_repaired() {
        assert!(Settings::from_json(b"not json").is_err());
        assert!(matches!(Settings::from_json(br#"{"version": 99}"#), Err(SettingsError::Newer(99))));
        let repaired = Settings::from_json(br#"{"profiles":[{"id":""},{"id":"p2","name":"Two"}],"activeProfile":"gone"}"#).unwrap();
        assert_eq!(repaired.profiles.len(), 1);
        assert_eq!(repaired.active_profile, "p2");
    }

    #[test]
    fn changes_of_two_programs_both_stay() {
        let base = Settings { profiles: vec![Profile { id: "a".into(), ..Profile::default() }], active_profile: "a".into(), ..Settings::default() };
        // The window sets a limit and switches a notification off; a command adds an account.
        let mut window = base.clone();
        window.budget.daily_credits = Some(50.0);
        window.notifications.enabled = false;
        let mut command = base.clone();
        command.profiles.push(Profile { id: "b".into(), ..Profile::default() });
        command.budget.monthly_credits = Some(900.0);
        let both = command.with_changes(&base, &window);
        assert_eq!((both.budget.daily_credits, both.budget.monthly_credits), (Some(50.0), Some(900.0)));
        assert!(!both.notifications.enabled);
        assert_eq!(both.profiles.len(), 2);
        // Taking a limit away is a change too.
        let mut lifted = window.clone();
        lifted.budget.daily_credits = None;
        assert_eq!(window.with_changes(&window, &lifted).budget.daily_credits, None);
        assert_eq!(command.with_changes(&base, &base), command, "no change of my own changes nothing");
    }
}
