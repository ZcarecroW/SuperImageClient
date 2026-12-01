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
}

impl Default for LibrarySettings {
    fn default() -> Self {
        Self { dir: String::new(), embed_metadata: true, thumbnail_size: 384, cloud_folder_sort: crate::remote::FolderSort::default() }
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
}

impl Default for WatchFolder {
    fn default() -> Self {
        Self { id: String::new(), path: String::new(), enabled: true, tool: ToolKind::Upscale, settings: Map::new(), added_at: 0 }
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

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UpdateSettings {
    pub check_on_start: bool,
    /// Unix seconds of the last check.
    pub last_check: i64,
    /// A version the user chose to skip.
    pub skipped_version: String,
}

impl Default for UpdateSettings {
    fn default() -> Self {
        Self { check_on_start: true, last_check: 0, skipped_version: String::new() }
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
    pub fn patched(&self, patch: &Value) -> Result<Settings, SettingsError> {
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
        self.claude.image_max_side = self.claude.image_max_side.clamp(256, 2048);
        self.claude.timeout_secs = self.claude.timeout_secs.clamp(20, 1800);
        self.claude.idea_count = self.claude.idea_count.clamp(1, 12);
        let budget = &mut self.budget;
        for value in [&mut budget.confirm_above_credits, &mut budget.confirm_above_gems] {
            if !value.is_finite() || *value < 0.0 {
                *value = 0.0;
            }
        }
        for limit in [&mut budget.daily_credits, &mut budget.daily_gems, &mut budget.session_credits, &mut budget.session_gems] {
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
    }

    #[test]
    fn hostile_settings_files_are_refused_or_repaired() {
        assert!(Settings::from_json(b"not json").is_err());
        assert!(matches!(Settings::from_json(br#"{"version": 99}"#), Err(SettingsError::Newer(99))));
        let repaired = Settings::from_json(br#"{"profiles":[{"id":""},{"id":"p2","name":"Two"}],"activeProfile":"gone"}"#).unwrap();
        assert_eq!(repaired.profiles.len(), 1);
        assert_eq!(repaired.active_profile, "p2");
    }
}
