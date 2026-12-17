//! Which process looks after the saved queue and the watch folders.
//!
//! The window, the CLI and the MCP server can all be open on one library. If each of them
//! restored the saved queue and watched the folders, every result would be fetched twice, every
//! new picture paid for twice, and each would overwrite the list the other one saved. So one
//! process owns the queue, for as long as it holds a lock on a file beside the library's index:
//!
//! - the window ([`Role::App`]) always wants it, and takes it over when a command that had it ends;
//! - a command ([`Role::Command`]) takes it while nobody else has it;
//! - an agent's server ([`Role::Agent`]) runs for hours and never takes it.
//!
//! A session that does not own the queue keeps its own jobs to itself. What is unfinished when it
//! closes is handed over through the library, and the owner goes on with it.

use std::fs::{File, TryLockError};
use std::path::{Path, PathBuf};

use superimage_core::Job;
use superimage_library::Library;

/// The saved queue, in the library's key-value store.
pub(crate) const SAVED: &str = "jobs";
/// Jobs of a session that closed without owning the queue: this and a random id.
const HANDED_OVER: &str = "jobs.from.";

/// What kind of process a session runs in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    /// The window: owns the queue, and alone looks after the watch folders.
    #[default]
    App,
    /// One command on the command line.
    Command,
    /// An MCP server without the window.
    Agent,
}

pub(crate) struct Ownership {
    pub role: Role,
    path: PathBuf,
    /// Closing the file releases the lock, also when the process dies.
    lock: Option<File>,
    owns: bool,
}

impl Ownership {
    pub fn new(role: Role, library: &Path) -> Self {
        Self { role, path: library.join(".superimage").join("queue.lock"), lock: None, owns: false }
    }

    pub fn owns(&self) -> bool {
        self.owns
    }

    /// Takes the queue if it is free. Returns whether this session got it just now.
    pub fn take(&mut self) -> bool {
        if self.owns || self.role == Role::Agent {
            return false;
        }
        let file = File::options().create(true).truncate(false).write(true).open(&self.path);
        let locked = file.map_err(TryLockError::Error).and_then(|file| file.try_lock().map(|()| file));
        match locked {
            Ok(file) => self.lock = Some(file),
            Err(TryLockError::WouldBlock) => return false,
            // A drive without file locks: better a queue that works than none.
            Err(TryLockError::Error(error)) => log::warn!("the queue cannot be locked, so a second program could use it too: {error}"),
        }
        self.owns = true;
        true
    }
}

/// Leaves the unfinished jobs of a closing session to the queue's owner.
pub(crate) fn hand_over(library: &Library, jobs: &[Job]) {
    if jobs.is_empty() {
        return;
    }
    let key = format!("{HANDED_OVER}{}", superimage_platform::random_id());
    let saved = serde_json::to_string(jobs).map_err(|error| error.to_string());
    if let Err(error) = saved.and_then(|json| library.cache_put(&key, &json).map_err(|error| error.to_string())) {
        log::error!("couldn't hand over {} unfinished job(s): {error}", jobs.len());
    }
}

/// The jobs other sessions handed over, with the keys to [`forget`] once they are safe.
pub(crate) fn handed_over(library: &Library) -> (Vec<Job>, Vec<String>) {
    let found = library.cache_list(HANDED_OVER).unwrap_or_default();
    let jobs = found.iter().filter_map(|(_, json)| serde_json::from_str::<Vec<Job>>(json).ok()).flatten().collect();
    (jobs, found.into_iter().map(|(key, _)| key).collect())
}

pub(crate) fn forget(library: &Library, keys: &[String]) {
    for key in keys {
        if let Err(error) = library.cache_remove(key) {
            log::warn!("couldn't remove {key}: {error}");
        }
    }
}
