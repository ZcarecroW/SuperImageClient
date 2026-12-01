//! Session state that is not the workspace: the selection, Claude's latest answers, the cloud
//! gallery as last listed.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use serde::Serialize;
use superimage_claude::StreamEvent;
use superimage_claude::tasks::{Advice, ChatMessage, Critique, PromptIdea, Rewrite, Storyboard};
use superimage_core::remote::{Folder, RemoteImage, RemoteVideo};
use superimage_core::{ClaudeTask, ImageId, RemoteId};

/// What commands act on when they are given no ids. Not undone, not saved.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    /// Selected library images, in the order they were picked.
    pub images: Vec<ImageId>,
    /// The image shown in the inspector.
    pub focus: Option<ImageId>,
    /// The model shown in the model browser.
    pub model: Option<RemoteId>,
}

/// Where the creative director agent is.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectorState {
    pub running: bool,
    pub goal: String,
    pub budget: f64,
    pub log: Vec<StreamEvent>,
    pub report: Option<String>,
    pub error: Option<String>,
    #[serde(skip)]
    pub cancel: Arc<AtomicBool>,
}

impl Default for DirectorState {
    fn default() -> Self {
        Self {
            running: false,
            goal: String::new(),
            budget: 0.0,
            log: Vec::new(),
            report: None,
            error: None,
            cancel: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// Claude's latest answers, per feature.
#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeState {
    /// The CLI's path and version, or why it is unusable; `None` until checked.
    pub status: Option<Result<(String, String), String>>,
    pub ideas: Vec<PromptIdea>,
    /// The idea that produced `ideas`.
    pub ideas_for: String,
    pub rewrite: Option<Rewrite>,
    pub translation: Option<String>,
    pub critique: Option<(ImageId, Critique)>,
    pub advice: Option<Advice>,
    pub advice_goal: String,
    pub storyboard: Option<Storyboard>,
    pub chat: Vec<ChatMessage>,
    pub director: DirectorState,
    /// The last failure, per task, for the panel that asked.
    pub errors: Vec<(ClaudeTask, String)>,
    /// What Claude cost this session, in US dollars (as the CLI reports it).
    pub cost_usd: f64,
    /// Images tagged in the last tagging run.
    pub tagged: usize,
    /// "Image to prompt" answers by image.
    pub descriptions: Vec<(String, String)>,
}

impl ClaudeState {
    pub fn error(&self, task: ClaudeTask) -> Option<&str> {
        self.errors.iter().rev().find(|(kind, _)| *kind == task).map(|(_, error)| error.as_str())
    }

    pub(crate) fn set_error(&mut self, task: ClaudeTask, error: String) {
        self.errors.retain(|(kind, _)| *kind != task);
        self.errors.push((task, error));
    }

    pub(crate) fn clear_error(&mut self, task: ClaudeTask) {
        self.errors.retain(|(kind, _)| *kind != task);
    }
}

/// The Supermachine gallery as last listed.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloudState {
    pub folders: Vec<Folder>,
    pub folders_loaded: bool,
    /// The folder being browsed; `None`: all images.
    pub folder: Option<RemoteId>,
    pub images: Vec<RemoteImage>,
    pub page: u32,
    pub has_next: bool,
    pub total: u64,
    pub error: Option<String>,
    /// The gallery's videos (`GET /videos`, newest first), listed apart from the images.
    pub videos: Vec<RemoteVideo>,
    /// The last video page listed; 0 = not listed yet.
    pub videos_page: u32,
    pub videos_has_next: bool,
    pub videos_total: u64,
}
