//! The app's own cloud folder. Supermachine's gallery API lists only the 10 newest pictures that
//! are in no folder, so the app files its new pictures into a folder ("SuperImage Studio" unless
//! the settings name another; created when missing) where they stay listable and can be synced.
//! A job may name another folder, or none ([`NO_FOLDER`]).
//!
//! The queue runner fills the folder in just before a job is sent. The folder's id is looked up
//! (one read) and kept for [`TRUST_MS`]; a missing folder is created (one write).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use superimage_api::Api;
use superimage_core::remote::FolderSort;
use superimage_core::{Job, JobRequest, RemoteId, now_millis};

/// The folder id a job (or `draft.set`) uses to say "no folder".
pub const NO_FOLDER: &str = "0";
/// How long a looked-up folder id is used before it is looked up again (the folder may have been
/// deleted or renamed on supermachine.art).
const TRUST_MS: i64 = 10 * 60_000;

/// The folder found or made last, per account and name.
#[derive(Default)]
pub(crate) struct FolderCache {
    found: Mutex<Option<Found>>,
    /// Counts folders this cache created, so the session can list the folders again.
    created: AtomicU64,
}

struct Found {
    profile: String,
    name: String,
    id: RemoteId,
    at: i64,
}

impl FolderCache {
    /// Folders created so far (the session refreshes its folder list when this moves).
    pub(crate) fn created(&self) -> u64 {
        self.created.load(Ordering::Relaxed)
    }

    /// Forgets the folder (it was deleted, or the job that used it failed).
    pub(crate) fn forget(&self) {
        if let Ok(mut found) = self.found.lock() {
            *found = None;
        }
    }

    /// The id of the folder called `name` in `profile`'s gallery: kept, listed or created.
    /// `None` when there is no name or Supermachine could not be asked (the job then goes out
    /// without a folder rather than not at all).
    fn resolve(&self, api: &dyn Api, name: &str, profile: &str) -> Option<RemoteId> {
        let name = name.trim();
        if name.is_empty() {
            return None;
        }
        if let Ok(found) = self.found.lock()
            && let Some(found) = found.as_ref()
            && found.profile == profile
            && found.name.eq_ignore_ascii_case(name)
            && now_millis() - found.at < TRUST_MS
        {
            return Some(found.id.clone());
        }
        let id = match api.folders(FolderSort::Oldest) {
            Ok(folders) => match folders.iter().find(|folder| folder.name.trim().eq_ignore_ascii_case(name)) {
                Some(folder) => folder.id.clone(),
                None => match api.create_folder(name) {
                    Ok(folder) => {
                        self.created.fetch_add(1, Ordering::Relaxed);
                        folder.id
                    }
                    Err(error) => {
                        log::warn!("couldn't create the cloud folder {name}: {error}");
                        return None;
                    }
                },
            },
            Err(error) => {
                log::warn!("couldn't list the cloud folders: {error}");
                return None;
            }
        };
        if let Ok(mut found) = self.found.lock() {
            *found = Some(Found { profile: profile.to_owned(), name: name.to_owned(), id: id.clone(), at: now_millis() });
        }
        Some(id)
    }
}

/// The job as it is sent: its pictures go into the folder it names, into the app's folder
/// `default` when it names none, or into no folder for [`NO_FOLDER`]. Videos have no folders.
pub(crate) fn with_cloud_folder(mut job: Job, api: &dyn Api, cache: &FolderCache, default: &str, profile: &str) -> Job {
    let slot = match &mut job.request {
        JobRequest::Classic { request, .. } => &mut request.folder_id,
        JobRequest::Gem { request, video: false } => &mut request.folder_id,
        JobRequest::Tool { request, .. } if !request.tool.is_sync() => &mut request.folder_id,
        JobRequest::Gem { .. } | JobRequest::Tool { .. } => return job,
    };
    match slot.as_ref() {
        Some(folder) if folder.is_empty() || folder.as_str() == NO_FOLDER => *slot = None,
        Some(_) => {}
        None => *slot = cache.resolve(api, default, profile),
    }
    job
}
