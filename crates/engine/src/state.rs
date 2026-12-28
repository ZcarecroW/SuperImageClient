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
    /// The same, per feature: what each cost this session and how many answers it got, in
    /// [`ClaudeTask::ALL`] order. Answers from outside a feature's task count in `cost_usd` only.
    pub by_feature: Vec<FeatureSpend>,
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

    /// Books one answer's price, to its feature when known.
    pub(crate) fn book(&mut self, cost_usd: f64, task: Option<ClaudeTask>) {
        self.cost_usd += cost_usd;
        let Some(task) = task else { return };
        match self.by_feature.iter_mut().find(|spend| spend.task == task) {
            Some(spend) => {
                spend.cost_usd += cost_usd;
                spend.answers += 1;
            }
            None => {
                self.by_feature.push(FeatureSpend { task, cost_usd, answers: 1 });
                let order = |task: ClaudeTask| ClaudeTask::ALL.iter().position(|known| *known == task);
                self.by_feature.sort_by_key(|spend| order(spend.task));
            }
        }
    }
}

/// What one Claude feature cost this session.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureSpend {
    pub task: ClaudeTask,
    /// US dollars, as the Claude Code CLI reports them.
    pub cost_usd: f64,
    /// Answers received (an agent run is one answer).
    pub answers: u32,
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
    /// The listing asked for last: an earlier one that answers late is not shown any more.
    #[serde(skip)]
    pub(crate) listing: Option<crate::TaskId>,
    pub page: u32,
    pub has_next: bool,
    pub total: u64,
    pub error: Option<String>,
    /// The gallery's videos (`GET /videos`, newest first), listed apart from the images.
    pub videos: Vec<RemoteVideo>,
    /// The last video page listed; 0 = not listed yet.
    pub videos_page: u32,
    pub videos_has_next: bool,
    /// Videos a page holds, as Supermachine says.
    #[serde(skip)]
    pub(crate) videos_per_page: u32,
    pub videos_total: u64,
}
