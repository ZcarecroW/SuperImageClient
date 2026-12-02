//! Cloud sync connections: Supermachine → this computer, one way (the API cannot upload).
//!
//! A connection names what it copies (every cloud folder, or chosen ones), where to (the library,
//! with the settings and the cloud folder of each picture, or a folder on disk with one subfolder
//! per cloud folder) and what happens when a picture disappears from the cloud (keep the local
//! copy, or send it to the recycle bin). The engine lists the cloud and does the file work; this
//! module is the pure part of a run: what is new, what moved, what is gone, and the subfolder each
//! cloud folder gets.
//!
//! Pictures outside folders are never synced: Supermachine lists only the 10 newest of them.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::RemoteId;
use crate::naming;
use crate::remote::{Folder, RemoteImage, RemoteStatus};

/// Minutes between automatic runs of a connection.
pub const AUTO_INTERVAL_MINUTES: u64 = 15;
/// Longest connection name kept.
pub const MAX_NAME_CHARS: usize = 80;
/// Most error lines a run report keeps.
pub const MAX_REPORT_ERRORS: usize = 20;

/// Which cloud folders a connection copies.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncScope {
    /// Every folder, also folders made later.
    #[default]
    All,
    /// Only [`SyncConnection::folders`].
    Folders,
}

/// Where a connection puts the pictures.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncTarget {
    /// Into the library, with the prompt, model, seed and cloud folder of each picture.
    #[default]
    Library,
    /// Plain files in [`SyncConnection::path`], one subfolder per cloud folder.
    Folder,
}

/// What happens to a local copy when its picture leaves the synced cloud folders.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SyncDeletions {
    /// The local copy stays.
    #[default]
    Keep,
    /// The local copy goes to the recycle bin (only copies this connection made).
    Mirror,
}

/// One sync connection, kept in the settings (`library.syncConnections`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncConnection {
    pub id: String,
    pub name: String,
    /// The profile (Supermachine account) whose gallery it copies; it runs only while that
    /// profile is active.
    pub profile_id: String,
    pub scope: SyncScope,
    /// The cloud folders copied when `scope` is [`SyncScope::Folders`].
    pub folders: Vec<RemoteId>,
    pub target: SyncTarget,
    /// The folder on this computer when `target` is [`SyncTarget::Folder`] (absolute).
    pub path: String,
    pub deletions: SyncDeletions,
    /// Runs on its own: at start, every [`AUTO_INTERVAL_MINUTES`] and after generating.
    pub auto: bool,
    /// Unix ms.
    pub created_at: i64,
}

impl Default for SyncConnection {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            profile_id: String::new(),
            scope: SyncScope::All,
            folders: Vec::new(),
            target: SyncTarget::Library,
            path: String::new(),
            deletions: SyncDeletions::Keep,
            auto: true,
            created_at: 0,
        }
    }
}

impl SyncConnection {
    /// Whether the connection copies the cloud folder `folder`.
    pub fn includes(&self, folder: &RemoteId) -> bool {
        match self.scope {
            SyncScope::All => true,
            SyncScope::Folders => self.folders.contains(folder),
        }
    }

    /// Why the connection cannot run as it is, in a sentence for people.
    pub fn problem(&self) -> Option<&'static str> {
        match (self.scope, self.target) {
            (SyncScope::Folders, _) if self.folders.is_empty() => Some("Choose at least one cloud folder."),
            (_, SyncTarget::Folder) if self.path.trim().is_empty() => Some("Choose the folder on this computer."),
            (_, SyncTarget::Folder) if !std::path::Path::new(self.path.trim()).is_absolute() => Some("The folder must be a full path."),
            _ => None,
        }
    }

    /// Trims and caps the texts and drops repeated folders (settings files can be edited by hand).
    pub fn repair(&mut self) {
        self.name = self.name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME_CHARS).collect::<String>().trim().to_owned();
        self.path = self.path.trim().to_owned();
        let mut seen = BTreeSet::new();
        self.folders.retain(|folder| !folder.is_empty() && seen.insert(folder.clone()));
    }
}

/// What one run did, for the status line and scripts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncReport {
    /// Cloud folders and pictures listed.
    pub folders: u64,
    pub listed: u64,
    /// New copies made.
    pub downloaded: u64,
    /// Copies moved because their picture moved to another cloud folder.
    pub moved: u64,
    /// Copies sent to the recycle bin (mirroring connections).
    pub recycled: u64,
    /// Pictures that left the cloud folders whose copies stay.
    pub kept: u64,
    /// Pictures still being made (copied by a later run).
    pub pending: u64,
    /// Deletions not mirrored because the listing looked wrong (nothing listed at all).
    pub held: u64,
    pub errors: Vec<String>,
    pub cancelled: bool,
}

impl SyncReport {
    /// Adds an error line; past [`MAX_REPORT_ERRORS`] only a count is kept.
    pub fn error(&mut self, line: impl Into<String>) {
        if self.errors.len() < MAX_REPORT_ERRORS {
            self.errors.push(line.into());
        } else if self.errors.len() == MAX_REPORT_ERRORS {
            self.errors.push("More errors were not recorded.".to_owned());
        }
    }

    /// "3 new, 1 moved" and so on; "Up to date" when nothing changed.
    pub fn summary(&self) -> String {
        let mut parts = Vec::new();
        for (count, word) in
            [(self.downloaded, "new"), (self.moved, "moved"), (self.recycled, "to the recycle bin"), (self.pending, "still being made")]
        {
            if count > 0 {
                parts.push(format!("{count} {word}"));
            }
        }
        if !self.errors.is_empty() {
            parts.push(format!("{} problem{}", self.errors.len(), if self.errors.len() == 1 { "" } else { "s" }));
        }
        if self.cancelled {
            parts.push("stopped".to_owned());
        }
        if parts.is_empty() { "Up to date".to_owned() } else { parts.join(", ") }
    }
}

/// A picture a connection has copied.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncedItem {
    /// The cloud folder it was in at the last run.
    pub folder: RemoteId,
    /// The copy, relative to the target folder with `/` (folder target); empty for the library.
    pub path: String,
    /// The library entry (library target).
    pub image: Option<i64>,
    /// The connection made the copy. Only these copies are ever sent to the recycle bin: a
    /// picture that was in the library already (made in the app) is never removed by a sync.
    pub owned: bool,
    /// The picture left the synced cloud folders; the copy was kept.
    pub gone: bool,
}

/// What a connection has delivered so far, kept between runs (the library's cache table).
/// Copies the user deleted are not downloaded again: what is listed here was delivered.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SyncManifest {
    /// By Supermachine id.
    pub items: BTreeMap<String, SyncedItem>,
    /// The subfolder of each cloud folder, by folder id (folder target).
    pub dirs: BTreeMap<String, String>,
}

/// What a run has to do, from the manifest and the listing of the synced folders.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SyncPlan {
    /// Finished pictures not delivered yet, with the folder they are in.
    pub new: Vec<(RemoteId, RemoteImage)>,
    /// Delivered pictures now in another synced folder: (Supermachine id, new folder).
    pub moved: Vec<(String, RemoteId)>,
    /// Delivered pictures that no synced folder lists any more (only when the listing was
    /// complete; empty otherwise). Pictures already marked gone are not repeated.
    pub gone: Vec<String>,
    /// Delivered pictures marked gone that are listed again.
    pub back: Vec<String>,
    /// Pictures still being made.
    pub pending: u64,
}

/// Compares the listing (`(folder, its pictures)` for every synced folder) with what was
/// delivered. `complete` says every synced folder was listed to its end: only then can a picture
/// that is not listed be called gone.
pub fn plan(manifest: &SyncManifest, listing: &[(RemoteId, Vec<RemoteImage>)], complete: bool) -> SyncPlan {
    let mut plan = SyncPlan::default();
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for (folder, images) in listing {
        for image in images {
            if !seen.insert(image.id.as_str()) {
                continue;
            }
            match manifest.items.get(image.id.as_str()) {
                Some(item) => {
                    if &item.folder != folder {
                        plan.moved.push((image.id.0.clone(), folder.clone()));
                    }
                    if item.gone {
                        plan.back.push(image.id.0.clone());
                    }
                }
                None => match image.status {
                    RemoteStatus::Completed if image.url.as_deref().is_some_and(|url| !url.is_empty()) => {
                        plan.new.push((folder.clone(), image.clone()));
                    }
                    RemoteStatus::Generating | RemoteStatus::Unknown => plan.pending += 1,
                    // Failed pictures have no file; a finished one without a URL neither.
                    RemoteStatus::Completed | RemoteStatus::Failed => {}
                },
            }
        }
    }
    if complete {
        plan.gone = manifest.items.iter().filter(|(id, item)| !item.gone && !seen.contains(id.as_str())).map(|(id, _)| id.clone()).collect();
    }
    plan
}

/// The subfolder for each cloud folder of a folder target: the folder's name made safe for every
/// file system, unique without regard to case (`Trips`, `Trips (2)`). A folder keeps the subfolder
/// it had (`known`) while its name still leads to it; a renamed cloud folder gets a new one (the
/// engine renames the subfolder on disk).
pub fn folder_dirs(folders: &[Folder], known: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let wanted = |folder: &Folder| naming::sanitize_file_name(folder.name.trim());
    let mut dirs = BTreeMap::new();
    let mut used: BTreeSet<String> = BTreeSet::new();
    // First the folders whose subfolder still fits their name ("Trips" or "Trips (2)").
    for folder in folders {
        let Some(dir) = known.get(folder.id.as_str()) else { continue };
        let base = wanted(folder);
        let fits = *dir == base || dir.strip_prefix(&base).is_some_and(is_copy_suffix);
        if fits && used.insert(dir.to_lowercase()) {
            dirs.insert(folder.id.0.clone(), dir.clone());
        }
    }
    for folder in folders {
        if dirs.contains_key(folder.id.as_str()) {
            continue;
        }
        let base = wanted(folder);
        let mut n = 1u32;
        let dir = loop {
            let candidate = if n == 1 { base.clone() } else { format!("{base} ({n})") };
            if !used.contains(&candidate.to_lowercase()) {
                break candidate;
            }
            n += 1;
        };
        used.insert(dir.to_lowercase());
        dirs.insert(folder.id.0.clone(), dir);
    }
    dirs
}

/// " (2)", " (3)" …
fn is_copy_suffix(rest: &str) -> bool {
    rest.strip_prefix(" (")
        .and_then(|rest| rest.strip_suffix(')'))
        .is_some_and(|digits| !digits.is_empty() && digits.chars().all(|c| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(id: &str, status: RemoteStatus) -> RemoteImage {
        RemoteImage { id: id.into(), status, url: Some(format!("https://example.invalid/{id}.png")), ..RemoteImage::default() }
    }

    fn delivered(folder: &str) -> SyncedItem {
        SyncedItem { folder: folder.into(), owned: true, ..SyncedItem::default() }
    }

    fn folder(id: &str, name: &str) -> Folder {
        Folder { id: id.into(), name: name.into(), ..Folder::default() }
    }

    #[test]
    fn only_finished_undelivered_pictures_are_new_and_moves_are_noticed() {
        let mut manifest = SyncManifest::default();
        manifest.items.insert("a".into(), delivered("f1"));
        manifest.items.insert("b".into(), delivered("f1"));
        let listing = vec![
            ("f1".into(), vec![picture("a", RemoteStatus::Completed), picture("c", RemoteStatus::Completed)]),
            ("f2".into(), vec![picture("b", RemoteStatus::Completed), picture("d", RemoteStatus::Generating), picture("e", RemoteStatus::Failed)]),
        ];
        let plan = plan(&manifest, &listing, true);
        assert_eq!(plan.new.iter().map(|(folder, image)| (folder.as_str(), image.id.as_str())).collect::<Vec<_>>(), [("f1", "c")]);
        assert_eq!(plan.moved, [("b".to_owned(), RemoteId::from("f2"))]);
        assert_eq!(plan.pending, 1);
        assert!(plan.gone.is_empty());
    }

    #[test]
    fn a_picture_is_gone_only_after_a_complete_listing_and_only_once() {
        let mut manifest = SyncManifest::default();
        manifest.items.insert("a".into(), delivered("f1"));
        manifest.items.insert("old".into(), SyncedItem { gone: true, ..delivered("f1") });
        let listing = vec![("f1".into(), Vec::new())];
        assert!(plan(&manifest, &listing, false).gone.is_empty(), "a listing that broke off proves nothing");
        assert_eq!(plan(&manifest, &listing, true).gone, ["a"], "the one already gone is not repeated");
        let back = plan(&manifest, &[("f1".into(), vec![picture("old", RemoteStatus::Completed)])], true);
        assert_eq!(back.back, ["old"]);
        assert!(back.new.is_empty(), "a picture that comes back is not copied twice");
    }

    #[test]
    fn subfolders_are_safe_unique_and_stable() {
        let folders = [folder("1", "Trips"), folder("2", "trips"), folder("3", "a/b:c"), folder("4", "  ")];
        let dirs = folder_dirs(&folders, &BTreeMap::new());
        assert_eq!(dirs["1"], "Trips");
        assert_eq!(dirs["2"], "trips (2)", "unique without regard to case");
        assert_eq!(dirs["3"], "a_b_c");
        assert_eq!(dirs["4"], naming::FALLBACK_STEM);
        // The second folder keeps its subfolder even when listed first next time.
        let again = folder_dirs(&[folders[1].clone(), folders[0].clone()], &dirs);
        assert_eq!(again["2"], "trips (2)");
        assert_eq!(again["1"], "Trips");
        // A renamed cloud folder gets a subfolder with its new name.
        let renamed = folder_dirs(&[folder("1", "Holidays"), folders[1].clone()], &dirs);
        assert_eq!(renamed["1"], "Holidays");
    }

    #[test]
    fn a_connection_says_what_is_missing_and_repairs_hand_edits() {
        let mut connection = SyncConnection { scope: SyncScope::Folders, ..SyncConnection::default() };
        assert!(connection.problem().is_some());
        connection.folders = vec!["f1".into(), "f1".into(), RemoteId::default()];
        connection.target = SyncTarget::Folder;
        connection.path = "relative/dir".into();
        assert!(connection.problem().is_some(), "a relative folder is refused");
        connection.name = format!("  {}\u{7}", "n".repeat(200));
        connection.repair();
        assert_eq!(connection.folders, [RemoteId::from("f1")]);
        assert_eq!(connection.name.chars().count(), MAX_NAME_CHARS);
        assert!(connection.includes(&"f1".into()) && !connection.includes(&"f2".into()));
    }

    #[test]
    fn settings_without_the_cloud_fields_get_their_defaults_and_hand_edits_are_repaired() {
        let old = crate::Settings::from_json(br#"{"library": {"dir": "D:/Pictures"}}"#).unwrap();
        assert_eq!(old.library.cache_limit_mb, crate::settings::LibrarySettings::DEFAULT_CACHE_MB);
        assert_eq!(old.library.cloud_folder, "SuperImage Studio");
        assert!(old.library.sync_connections.is_empty());
        let edited = br#"{"library": {"cacheLimitMb": 1, "cloudFolder": "  Mine\u0007  ",
            "syncConnections": [{"id": "a", "name": " One "}, {"id": "a"}, {"id": ""}]}}"#;
        let edited = crate::Settings::from_json(edited).unwrap();
        assert_eq!(edited.library.cache_limit_mb, 100, "raised to the smallest cache");
        assert_eq!(edited.library.cloud_folder, "Mine");
        assert_eq!(edited.library.sync_connections.len(), 1, "no repeated or empty ids");
        assert_eq!(edited.library.sync_connections[0].name, "One");
        assert!(edited.library.sync_connections[0].auto, "automatic unless switched off");
        let none = crate::Settings::from_json(br#"{"library": {"cloudFolder": ""}}"#).unwrap();
        assert_eq!(none.library.cloud_folder, "", "an empty folder (no folder) stays empty");
    }

    #[test]
    fn a_report_caps_its_errors_and_sums_up() {
        let mut report = SyncReport::default();
        assert_eq!(report.summary(), "Up to date");
        for n in 0..50 {
            report.error(format!("error {n}"));
        }
        assert_eq!(report.errors.len(), MAX_REPORT_ERRORS + 1);
        report.downloaded = 3;
        assert!(report.summary().starts_with("3 new"));
    }
}
