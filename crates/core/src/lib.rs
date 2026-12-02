//! SuperImage Studio's shared model (layer 0: no UI, no threads, no network, no file system).
//!
//! - `remote`: what the Supermachine API returns. `request`: what is sent to it.
//! - `draft`: the Create form. `wildcards`, `grid`: turning one form into many jobs.
//! - `workspace`: the undoable document (form, presets, snippets, wildcard lists) and its file format.
//! - `cost`, `budget`: prices and spending rules. `jobs`: the queue's records.
//! - `library`: the local library's records. `settings`: preferences. `png_text`: metadata in PNGs.
//! - `first_seen`: when each model first appeared (the API has no date), and the start order.
//! - `naming`: file names from a template (`{prompt}_{date}_{n}`) for images that leave the library.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

pub mod budget;
pub mod cost;
pub mod draft;
pub mod first_seen;
pub mod grid;
pub mod ids;
pub mod jobs;
pub mod library;
pub mod naming;
pub mod png_text;
pub mod remote;
pub mod request;
pub mod settings;
/// Cloud sync connections and the pure part of a sync run.
pub mod sync;
pub mod wildcards;
pub mod workspace;

pub use cost::{Cost, Estimate};
pub use draft::{ComposeMode, Draft, ImageRef};
pub use ids::{ImageId, JobId, RemoteId};
pub use jobs::{Job, JobRequest, JobState};
pub use library::{LibraryImage, LibraryQuery, MediaKind};
pub use remote::{Account, Model, ModelKind};
pub use request::ToolKind;
pub use settings::{ClaudeTask, Settings};
pub use workspace::Workspace;

/// The current time in Unix milliseconds (0 if the clock is before 1970).
pub fn now_millis() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX))
}
