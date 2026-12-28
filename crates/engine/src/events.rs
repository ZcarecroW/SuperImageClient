//! Messages from worker threads to the session, and notices from the session to the user.

use std::path::PathBuf;

use serde::Serialize;
use superimage_claude::StreamEvent;
use superimage_core::{Cost, RemoteId};

use crate::tasks::{TaskId, TaskOutput};

/// Sent by worker threads; drained by [`crate::Session::pump`].
pub(crate) enum Event {
    /// A job's state changed (wakes the window).
    JobChanged,
    JobFinished {
        ok: bool,
        label: String,
        images: usize,
        error: Option<String>,
    },
    Spent {
        cost: Cost,
        credits_left: Option<f64>,
        gems_left: Option<f64>,
    },
    LibraryChanged,
    Task {
        id: TaskId,
        result: Result<TaskOutput, String>,
    },
    Stream(StreamEvent),
    /// A Claude request finished and cost this much (US dollars, as the CLI reports it), for
    /// this feature when it ran in a feature's task.
    ClaudeSpent(f64, Option<superimage_core::ClaudeTask>),
    /// A picture of a watch folder has another name now.
    WatchRenamed {
        from: std::path::PathBuf,
        to: std::path::PathBuf,
    },
    /// Supermachine gave back what failed results had cost.
    Refunded {
        cost: Cost,
        profile: String,
    },
    WatchFound {
        folder: String,
        path: PathBuf,
        /// Its length and modified time (Unix ms).
        stamp: (u64, i64),
    },
    /// Something for the user from a worker thread (a watch folder's problem).
    Notice(Notice),
    /// The API refused more than `max_images` per request for this model.
    ModelLimit {
        model: RemoteId,
        max_images: u32,
    },
    /// The API answered "model not found" for a listed model.
    ModelUnavailable {
        model: RemoteId,
    },
}

/// How loud a notice is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum NoticeKind {
    Info,
    Success,
    Error,
}

/// Something the user should hear about: a toast in the window, a desktop notification when
/// the window is in the background.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub kind: NoticeKind,
    pub title: String,
    pub body: String,
    /// Worth a desktop notification (a finished job), not just a toast.
    pub desktop: bool,
}

impl Notice {
    pub fn info(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self { kind: NoticeKind::Info, title: title.into(), body: body.into(), desktop: false }
    }

    pub fn error(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self { kind: NoticeKind::Error, title: title.into(), body: body.into(), desktop: false }
    }
}
