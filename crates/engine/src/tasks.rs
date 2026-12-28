//! One-off background work (refreshing the catalog, listing the cloud gallery, asking Claude …).
//! Each task runs on its own thread and reports back through the session's event channel; the
//! command that started it answers at once with the task's id.

use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::Sender;

use serde::Serialize;
use serde_json::Value;
use superimage_claude::tasks::{Advice, Critique, PromptIdea, Rewrite, Storyboard, Tagging};
use superimage_core::remote::{Account, Category, Character, Folder, Lora, Model, Page, RemoteImage, RemoteVideo};
use superimage_core::{ClaudeTask, ImageId, RemoteId};

use crate::events::Event;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(transparent)]
pub struct TaskId(pub u64);

/// What a finished task hands back.
pub(crate) enum TaskOutput {
    Account {
        profile_id: String,
        account: Account,
    },
    /// Supermachine accepted `key`: store it as a new profile (`profile` = `None`) or as the
    /// new key of `profile`.
    KeyChecked {
        profile: Option<String>,
        name: String,
        key: String,
        account: Account,
    },
    /// `videos` and `categories` are `None` when only they could not be listed.
    Catalog {
        images: Vec<Model>,
        videos: Option<Vec<Model>>,
        categories: Option<Vec<Category>>,
    },
    /// A model's LoRA styles, each with its categories (and the categories, when asked for).
    Loras {
        model: RemoteId,
        loras: Vec<Lora>,
        categories: Vec<Category>,
    },
    Characters {
        model: RemoteId,
        characters: Vec<Character>,
        categories: Vec<Category>,
    },
    /// A premium image model asked for again (its current inputs and price).
    ModelReloaded(Box<Model>),
    Folders(Vec<Folder>),
    /// Pictures moved between folders, and those folders asked for again (their counts).
    /// `library`: the library notes the new folder of its copies.
    Moved {
        moved: usize,
        library: bool,
        folders: Vec<Folder>,
    },
    CloudImages {
        folder: Option<RemoteId>,
        page: Page<RemoteImage>,
    },
    CloudVideos(Page<RemoteVideo>),
    /// Pictures or videos deleted from the gallery.
    CloudDeleted {
        ids: Vec<RemoteId>,
        videos: bool,
        errors: Vec<String>,
    },
    /// Image to prompt: what it says about which image, who paid what, and what is left.
    Described {
        about: String,
        profile: String,
        text: String,
        credits: f64,
        credits_left: Option<f64>,
    },
    Ideas(Vec<PromptIdea>),
    Rewrite(Rewrite),
    Translation(String),
    Critique {
        image: ImageId,
        critique: Critique,
    },
    Tagged {
        done: Vec<(ImageId, Tagging)>,
        failed: usize,
    },
    Advice(Advice),
    Storyboard(Storyboard),
    ChatReply(String),
    DirectorDone {
        report: String,
    },
    ClaudeChecked {
        path: String,
        version: String,
    },
    /// Files written into a folder the user chose; the folder joins the recent folders when at
    /// least one file was written (`answer.paths`).
    SavedTo {
        folder: std::path::PathBuf,
        answer: Value,
    },
    /// Anything else: a JSON answer for scripts (folder created, images imported …).
    Done(Value),
}

/// What kind of work a task is, for "busy" indicators.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "detail", rename_all = "camelCase")]
pub enum TaskKind {
    Account,
    /// A new API key is being checked before it is stored.
    KeyCheck,
    Catalog,
    Loras(RemoteId),
    Characters(RemoteId),
    /// One model asked for again.
    Model(RemoteId),
    Cloud,
    ImageToPrompt,
    Claude(ClaudeTask),
    ClaudeCheck,
    Other(String),
}

/// A task's progress as the session records it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    pub id: TaskId,
    pub kind: TaskKind,
    pub label: String,
    /// `None` while running.
    pub outcome: Option<Result<Value, String>>,
    #[serde(skip)]
    pub cancel: Arc<AtomicBool>,
}

/// Runs `work` on a new thread and reports its result as an event.
pub(crate) fn spawn(events: Sender<Event>, id: TaskId, name: &str, work: impl FnOnce() -> Result<TaskOutput, String> + Send + 'static) {
    let reply = events.clone();
    let spawned = std::thread::Builder::new().name(format!("superimage-task-{name}")).spawn(move || {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|_| Err("the task stopped unexpectedly".to_owned()));
        let _ = reply.send(Event::Task { id, result });
    });
    if let Err(error) = spawned {
        let _ = events.send(Event::Task { id, result: Err(format!("couldn't start a worker: {error}")) });
    }
}
