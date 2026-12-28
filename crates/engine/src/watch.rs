//! Watch folders (docs/ux-overhaul.md, "Tools"): every new picture in a watched folder goes
//! through the folder's tool by itself, and the result is delivered where the folder says.
//!
//! Finding new pictures (the desktop-file-handoff skill, §9):
//! - notify 9 through notify-debouncer-full 0.8: the system's change events, or polling every
//!   few seconds for network drives, whose shares do not deliver events reliably;
//! - an event only says that something happened, so a candidate waits until its size and time
//!   stay the same for a moment, no program has it open for writing (Windows), it ends like a
//!   whole image and its header decodes; then it is reported once;
//! - hidden and temporary names (`.x.png`, `~x.png`, `x.png.part`, `x.crdownload`) never count, a
//!   temporary file renamed counts under its new name, and the output folder, `processed/`, the
//!   library and the folders of the cloud sync are never watched (results would come back as new
//!   pictures, and be paid for again and again);
//! - what was seen stays seen for as long as the app runs, also under a new name: a network drive
//!   that goes away for a moment comes back with the same pictures;
//! - the folders are listed again when the window regains focus (`watch.rescan`), when notify
//!   asks for it, and every minute.
//!
//! Delivering results ([`Delivery`], stored in the job and applied by the queue runner when the
//! job is done): into the library and/or an output folder, named by the folder's `naming`
//! template; then the original is left, moved into `processed/` or sent to the recycle bin.
//!
//! The watcher runs on its own thread, which owns the OS watchers, so adding a folder (a poll
//! watcher lists it first) never blocks anyone. A session stepped by hand (tests) lists the
//! folders on every step instead.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

use notify_debouncer_full::notify::event::{ModifyKind, RenameMode};
use notify_debouncer_full::notify::{self, EventKind, EventKindMask, PollWatcher, RecommendedWatcher, RecursiveMode};
use notify_debouncer_full::{DebounceEventResult, DebouncedEvent, Debouncer, NoCache, RecommendedCache};
use serde::{Deserialize, Serialize};
use superimage_core::naming::{self, NameFields};
use superimage_core::settings::{WatchFolder, WatchOriginal};
use superimage_core::{Job, now_millis};

use crate::events::{Event, Notice};

/// The job parameter that holds a watch folder job's [`Delivery`].
pub(crate) const PARAM: &str = "watch";
/// File types a watch folder picks up.
pub(crate) const EXTENSIONS: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
/// Events are grouped until a path was quiet this long.
const QUIET: Duration = Duration::from_millis(500);
/// A file keeps its size and time this long before it counts as finished.
const SETTLE: Duration = Duration::from_millis(1000);
/// How often pending files are checked.
const TICK: Duration = Duration::from_millis(250);
/// Every folder is listed again this often, in case the system dropped events.
const SAFETY_RESCAN: Duration = Duration::from_secs(60);
/// A file that does not end like a whole image, but has not changed for this long, is decoded to
/// find out: phones append data of their own to pictures (a motion photo's video).
const TRAILING: Duration = Duration::from_secs(10);
/// A file that never becomes a whole image is reported as a problem after this long.
const GIVE_UP: Duration = Duration::from_secs(600);
/// How deep subfolders are watched.
const MAX_DEPTH: usize = 8;
/// Most files one listing of a folder looks at.
const MAX_FILES: usize = 50_000;
/// Pictures remembered as seen before those that are gone are forgotten.
const MAX_SEEN: usize = 2 * MAX_FILES;

/// What happens to a watch folder job's result and its original, decided when the file was found
/// (so later changes to the folder do not change jobs already queued). Stored in the job's
/// parameters under [`PARAM`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Delivery {
    /// The watch folder's id.
    pub folder: String,
    /// The original picture.
    pub source: String,
    /// The watched folder.
    pub root: String,
    /// Where results are saved as files ("" = nowhere).
    pub output: String,
    /// Results go into the library.
    pub library: bool,
    /// The output file-name template.
    pub template: String,
    pub original: WatchOriginal,
    /// The original's length and modified time (Unix ms) when it was found: a newer picture under
    /// the same name is not this job's to move away, or to send in its place.
    pub stamp: Option<(u64, i64)>,
}

impl Default for Delivery {
    fn default() -> Self {
        Self {
            folder: String::new(),
            source: String::new(),
            root: String::new(),
            output: String::new(),
            library: true,
            template: WatchFolder::DEFAULT_TEMPLATE.to_owned(),
            original: WatchOriginal::Leave,
            stamp: None,
        }
    }
}

impl Delivery {
    pub fn new(folder: &WatchFolder, source: &Path, stamp: Option<(u64, i64)>) -> Self {
        let output = folder.output_folder.trim().to_owned();
        Self {
            folder: folder.id.clone(),
            source: source.to_string_lossy().into_owned(),
            root: folder.path.trim().to_owned(),
            // Without an output folder the library is the only place a result can go.
            library: folder.to_library || output.is_empty(),
            output,
            template: folder.template().to_owned(),
            original: folder.original,
            stamp,
        }
    }

    /// Whether the original is still the picture that was found (`true` when that is unknown, or
    /// when it is gone: whoever needs it says so).
    pub fn source_unchanged(&self) -> bool {
        match (self.stamp, stamp_of(Path::new(&self.source))) {
            (Some(found), Some(now)) => found == (now.length, now.modified_ms()),
            _ => true,
        }
    }

    /// Whether the original was written in the last `within`: the watcher may not have said yet that
    /// there is a newer picture.
    pub fn source_is_fresh(&self, within: Duration) -> bool {
        stamp_of(Path::new(&self.source)).is_some_and(|now| {
            let latest = now.modified_ms().max(now.born());
            now_millis() - latest < i64::try_from(within.as_millis()).unwrap_or(i64::MAX)
        })
    }

    /// The original as it is now becomes this job's picture.
    pub fn restamp(&mut self) {
        self.stamp = stamp_of(Path::new(&self.source)).map(|now| (now.length, now.modified_ms()));
    }

    /// The delivery of a watch folder job, if it is one.
    pub fn of(job: &Job) -> Option<Self> {
        job.params.get(PARAM).and_then(|value| serde_json::from_value(value.clone()).ok())
    }

    /// The original's file name without its extension: the `{name}` of the output names.
    pub fn source_stem(&self) -> String {
        Path::new(&self.source).file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn output_dir(&self) -> Option<PathBuf> {
        (!self.output.trim().is_empty()).then(|| PathBuf::from(self.output.trim()))
    }
}

/// The name of output file number `n` for a result with `fields` (`{name}` is the original's).
pub(crate) fn output_name(delivery: &Delivery, mut fields: NameFields, n: usize, extension: &str) -> String {
    fields.name = delivery.source_stem();
    naming::file_name(&delivery.template, &fields, n, n, extension)
}

/// What became of the original, in words for the job's result line.
/// The recycle bin goes through the library, which tests point at a folder of their own.
pub(crate) fn finish_original(delivery: &Delivery, library: &superimage_library::Library) -> Result<Option<String>, String> {
    let source = Path::new(&delivery.source);
    if delivery.original == WatchOriginal::Leave || !source.is_file() {
        return Ok(None);
    }
    if !delivery.source_unchanged() {
        return Ok(Some("The original was replaced by a newer picture meanwhile, so it stays.".to_owned()));
    }
    match delivery.original {
        WatchOriginal::Leave => Ok(None),
        WatchOriginal::Processed => move_to_processed(Path::new(&delivery.root), source)
            .map(|target| Some(format!("The original moved to {}.", target.display())))
            .map_err(|error| format!("The original could not be moved to {}: {error}", WatchFolder::PROCESSED)),
        WatchOriginal::RecycleBin => match library.recycle(&[source.to_path_buf()]).pop() {
            Some(Err(error)) => Err(format!("The original could not go to the recycle bin: {error}")),
            Some(Ok(())) | None => Ok(Some("The original went to the recycle bin.".to_owned())),
        },
    }
}

/// Moves `source` into `<root>/processed/`, keeping the subfolder it was in, under a free name:
/// a placeholder is created with `create_new` and renamed over, so no other file is replaced.
pub(crate) fn move_to_processed(root: &Path, source: &Path) -> io::Result<PathBuf> {
    let relative = source.parent().and_then(|parent| parent.strip_prefix(root).ok()).map(Path::to_path_buf).unwrap_or_default();
    let target_dir = root.join(WatchFolder::PROCESSED).join(relative);
    std::fs::create_dir_all(&target_dir)?;
    let name = source.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let (target, placeholder) = superimage_library::create_unique(&target_dir, &name)?;
    drop(placeholder);
    match std::fs::rename(source, &target) {
        Ok(()) => Ok(target),
        Err(error) if error.kind() == io::ErrorKind::CrossesDevices => {
            std::fs::copy(source, &target)?;
            std::fs::remove_file(source)?;
            Ok(target)
        }
        Err(error) => {
            let _ = std::fs::remove_file(&target);
            Err(error)
        }
    }
}

// --- Finding new pictures ------------------------------------------------------------------------

/// What the watcher found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Found {
    Image {
        folder: String,
        path: PathBuf,
        stamp: (u64, i64),
    },
    /// A picture that was reported before has another name now: its job may still wait.
    Renamed {
        from: PathBuf,
        to: PathBuf,
    },
    Problem {
        folder: String,
        message: String,
    },
}

/// Whether a picture was dealt with before.
enum Known {
    No,
    Yes,
    /// Under this name, which it does not have any more.
    As(PathBuf),
}

/// What tells one state of a file from another. The created time makes a picture new again that was
/// deleted and copied back (a copy keeps the modified time).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
    created: Option<SystemTime>,
}

impl Stamp {
    fn of(metadata: &std::fs::Metadata) -> Self {
        Self { length: metadata.len(), modified: metadata.modified().ok(), created: metadata.created().ok() }
    }

    fn modified_ms(&self) -> i64 {
        self.modified.map_or(0, unix_ms)
    }

    /// When the file came to be, as far as the file system knows (Unix ms).
    fn born(&self) -> i64 {
        self.created.or(self.modified).map_or(0, unix_ms)
    }
}

struct Pending {
    stamp: Stamp,
    stable_since: Instant,
    /// Since when the stamp is the same (`stable_since` starts over with every check that failed).
    unchanged_since: Instant,
    first_seen: Instant,
    /// Whether it was decoded as a whole with this stamp already (that is slow: once is enough).
    decoded: bool,
    /// Checks that saw this stamp: a file counts only after it was seen unchanged once.
    checks: u32,
}

impl Pending {
    fn new(stamp: Stamp, now: Instant) -> Self {
        Self { stamp, stable_since: now, unchanged_since: now, first_seen: now, decoded: false, checks: 0 }
    }
}

/// Where the app itself puts pictures. A watch folder never takes pictures from there, or every
/// result would be processed, and paid for, again.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OwnFolders {
    /// The library's files and thumbnails.
    pub library: Vec<PathBuf>,
    /// The folders of the cloud sync.
    pub synced: Vec<PathBuf>,
}

impl OwnFolders {
    /// The one that `path` is, or lies in.
    pub fn holding(&self, path: &Path) -> Option<&PathBuf> {
        self.library.iter().chain(&self.synced).find(|dir| inside(path, dir))
    }
}

/// The part of a watch folder that decides how it is watched.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Spec {
    pub id: String,
    pub root: PathBuf,
    pub subfolders: bool,
    pub poll: Option<Duration>,
    /// Never watched, or results would loop: `processed/`, the output folder, the app's own folders.
    pub excluded: Vec<PathBuf>,
    pub added_at: i64,
}

impl Spec {
    fn of(folder: &WatchFolder, own: &OwnFolders) -> Self {
        let root = PathBuf::from(folder.path.trim());
        let output = Some(folder.output_folder.trim()).filter(|output| !output.is_empty()).map(PathBuf::from);
        // What goes into a folder above the watched one lands beside it: results into the output
        // folder itself, the sync's copies into subfolders named after the cloud's folders.
        let beside = |dir: &&PathBuf| inside(&root, dir) && !inside(dir, &root);
        let mut excluded = vec![root.join(WatchFolder::PROCESSED)];
        excluded.extend(output.iter().chain(&own.synced).filter(|dir| !beside(dir)).chain(&own.library).cloned());
        Self {
            id: folder.id.clone(),
            root,
            subfolders: folder.subfolders,
            poll: folder.poll.then(|| Duration::from_secs(u64::from(folder.poll_interval()))),
            excluded,
            added_at: folder.added_at,
        }
    }

    fn excluded(&self, path: &Path) -> bool {
        self.excluded.iter().any(|dir| inside(path, dir))
    }

    /// Whether `path` is a picture this folder watches.
    fn wants(&self, path: &Path) -> bool {
        if !is_candidate(path) || self.excluded(path) || !inside(path, &self.root) || self.in_hidden_folder(path) {
            return false;
        }
        self.subfolders || path.parent().is_some_and(|parent| same_path(parent, &self.root))
    }

    /// Whether a folder between the root and the file is hidden (listing the root skips those).
    fn in_hidden_folder(&self, path: &Path) -> bool {
        path.ancestors().skip(1).take_while(|dir| !same_path(dir, &self.root)).any(hidden)
    }
}

struct Folder {
    spec: Spec,
    /// Every picture dealt with, for as long as the app runs: one that is not there now may only
    /// be out of reach.
    seen: HashMap<PathBuf, Stamp>,
    pending: HashMap<PathBuf, Pending>,
    /// The first listing takes what is there as the baseline.
    listed: bool,
    /// The file system the root was on when it was listed: an empty mount point is another one.
    device: Option<u64>,
    /// Unix ms: on the first listing, files created before it are the baseline.
    cutoff: i64,
    /// The problem last reported, so an unreachable share is reported once, not every listing.
    problem: Option<String>,
    last_listed: Option<Instant>,
    /// Folders the last listing could not read (a network drive's hiccup): what was seen there
    /// stays seen, or every picture in them would count as new, and be paid for again.
    unread: Vec<PathBuf>,
    /// Pictures found under another name since the last report: old and new name.
    renamed: Vec<(PathBuf, PathBuf)>,
}

impl Folder {
    /// Whether the picture with this stamp is one that was dealt with: under this name, or under
    /// another one it does not have any more.
    fn knows(&self, path: &Path, stamp: &Stamp) -> Known {
        if self.seen.get(path) == Some(stamp) {
            return Known::Yes;
        }
        if stamp.created.is_none() {
            return Known::No;
        }
        let before = self.seen.iter().find(|(known, seen)| *seen == stamp && !same_path(known, path) && !known.exists());
        before.map_or(Known::No, |(known, _)| Known::As(known.clone()))
    }

    /// Takes a picture that was dealt with as seen; returns whether it is one. A new name is noted:
    /// the picture's job may still wait under the old one.
    fn recognises(&mut self, path: &Path, stamp: Stamp) -> bool {
        match self.knows(path, &stamp) {
            Known::No => return false,
            Known::Yes => {}
            Known::As(before) => {
                self.seen.remove(&before);
                self.renamed.push((before, path.to_path_buf()));
            }
        }
        self.seen.insert(path.to_path_buf(), stamp);
        true
    }

    /// Forgets pictures that are gone once there are very many.
    fn trim(&mut self, present: &HashSet<PathBuf>) {
        if self.seen.len() > MAX_SEEN {
            self.seen.retain(|path, _| present.contains(path) || self.unread.iter().any(|dir| inside(path, dir)));
        }
    }
}

/// The watch state: which files were seen, which are settling. No threads, no OS watchers.
pub(crate) struct Core {
    folders: HashMap<String, Folder>,
    /// Folders watched before in this run: added again (switched on, changed), they start fresh.
    known: HashSet<String>,
    started_at: i64,
    settle: Duration,
}

impl Core {
    /// `started_at` (Unix ms): files created later count as new on a folder's first listing.
    pub fn new(settle: Duration, started_at: i64) -> Self {
        Self { folders: HashMap::new(), known: HashSet::new(), started_at, settle }
    }

    /// Brings the folders in line with the settings: returns the folders to (re)start and the ids
    /// to stop. A changed folder keeps what it has seen; files already there count as old.
    pub fn sync(&mut self, folders: &[WatchFolder], own: &OwnFolders) -> (Vec<Spec>, Vec<String>) {
        let wanted: Vec<Spec> =
            folders.iter().filter(|folder| folder.enabled && !folder.path.trim().is_empty()).map(|folder| Spec::of(folder, own)).collect();
        let stopped: Vec<String> = self.folders.keys().filter(|id| !wanted.iter().any(|spec| &spec.id == *id)).cloned().collect();
        for id in &stopped {
            self.folders.remove(id);
        }
        let mut started = Vec::new();
        for spec in wanted {
            match self.folders.get_mut(&spec.id) {
                Some(folder) if folder.spec == spec => {}
                Some(folder) => {
                    folder.spec = spec.clone();
                    folder.listed = false;
                    folder.cutoff = now_millis();
                    started.push(spec);
                }
                None => {
                    // The first time this run: files created after the folder was added (or the
                    // app started) are new, even when they came before the first listing.
                    let cutoff = if self.known.insert(spec.id.clone()) { self.started_at.max(spec.added_at) } else { now_millis() };
                    let folder = Folder {
                        spec: spec.clone(),
                        seen: HashMap::new(),
                        pending: HashMap::new(),
                        listed: false,
                        device: None,
                        cutoff,
                        problem: None,
                        last_listed: None,
                        unread: Vec::new(),
                        renamed: Vec::new(),
                    };
                    self.folders.insert(spec.id.clone(), folder);
                    started.push(spec);
                }
            }
        }
        (started, stopped)
    }

    pub fn ids(&self) -> Vec<String> {
        self.folders.keys().cloned().collect()
    }

    /// Lists folder `id`: unknown or changed pictures start settling. Returns a problem when the
    /// folder cannot be read (once, until it can be read again).
    pub fn list(&mut self, id: &str, now: Instant) -> Option<Found> {
        let folder = self.folders.get_mut(id)?;
        folder.last_listed = Some(now);
        let root = folder.spec.root.display();
        let listing = if folder.spec.excluded(&folder.spec.root) {
            Err(format!("The app puts pictures into {root} itself, so nothing there is processed. Watch another folder."))
        } else {
            list_images(&folder.spec).map_err(|error| format!("{root} cannot be read: {error}"))
        };
        let Listing { files, unread } = match listing {
            Ok(listing) => listing,
            Err(message) => {
                if folder.problem.as_ref() == Some(&message) {
                    return None;
                }
                folder.problem = Some(message.clone());
                return Some(Found::Problem { folder: id.to_owned(), message });
            }
        };
        folder.problem = None;
        // Another file system than last time: what is on it now was not there to be seen before.
        let device = device_of(&folder.spec.root);
        let first = !folder.listed || device != folder.device;
        folder.listed = true;
        folder.device = device;
        let mut present = HashSet::new();
        for (path, stamp) in files {
            present.insert(path.clone());
            if folder.pending.contains_key(&path) {
                continue;
            }
            let old = stamp.born() < folder.cutoff && (first || folder.unread.iter().any(|dir| inside(&path, dir)));
            if folder.recognises(&path, stamp) {
                continue;
            }
            if old {
                folder.seen.insert(path, stamp);
                continue;
            }
            folder.pending.insert(path, Pending::new(stamp, now));
        }
        folder.unread = unread;
        folder.trim(&present);
        None
    }

    /// When folder `id` was listed last.
    pub fn last_listed(&self, id: &str) -> Option<Instant> {
        self.folders.get(id).and_then(|folder| folder.last_listed)
    }

    /// The folder's poll interval, if it is polled.
    pub fn poll_interval(&self, id: &str) -> Option<Duration> {
        self.folders.get(id).and_then(|folder| folder.spec.poll)
    }

    /// Change events of folder `id`. Returns whether the folder must be listed again.
    pub fn on_events(&mut self, id: &str, events: &[DebouncedEvent], now: Instant) -> bool {
        let Some(folder) = self.folders.get_mut(id) else { return false };
        if !folder.listed {
            // What is old is not known before the first listing.
            return true;
        }
        let mut rescan = false;
        for event in events {
            rescan |= event.event.need_rescan();
            let (appeared, gone) = classify(&event.event.kind, &event.event.paths);
            for path in gone {
                // Not forgotten: a polled network drive reports every picture as gone when it does
                // not answer once, and as new when it does again.
                folder.pending.remove(path);
            }
            let appeared: Vec<&PathBuf> = appeared.into_iter().filter(|path| folder.spec.wants(path)).collect();
            for path in appeared {
                let Some(stamp) = stamp_of(path) else { continue };
                if folder.recognises(path, stamp) {
                    continue;
                }
                folder.pending.entry(path.clone()).or_insert(Pending::new(stamp, now));
            }
        }
        rescan
    }

    /// Reports the pictures that finished settling, once each.
    pub fn check(&mut self, now: Instant) -> Vec<Found> {
        let mut found = Vec::new();
        for (id, folder) in &mut self.folders {
            found.extend(folder.renamed.drain(..).map(|(from, to)| Found::Renamed { from, to }));
            let mut done: Vec<(PathBuf, Option<Stamp>, Option<String>)> = Vec::new();
            for (path, pending) in &mut folder.pending {
                let Some(stamp) = stamp_of(path) else {
                    // Gone: a temporary file renamed away, or moved out again.
                    done.push((path.clone(), None, None));
                    continue;
                };
                if folder.seen.get(path) == Some(&stamp) {
                    done.push((path.clone(), None, None));
                    continue;
                }
                if stamp != pending.stamp {
                    pending.stamp = stamp;
                    pending.stable_since = now;
                    pending.unchanged_since = now;
                    pending.decoded = false;
                    pending.checks = 0;
                    continue;
                }
                pending.checks += 1;
                if pending.checks < 2 || now.duration_since(pending.stable_since) < self.settle {
                    continue;
                }
                let mut whole = stamp.length > 0 && no_writer_open(path);
                if whole && completeness(path) == Completeness::Incomplete {
                    whole = !pending.decoded && now.duration_since(pending.unchanged_since) >= TRAILING && {
                        pending.decoded = true;
                        decodes_whole(path)
                    };
                }
                if whole {
                    match check_decodes(path) {
                        Ok(()) => done.push((path.clone(), Some(stamp), None)),
                        Err(error) => done.push((path.clone(), Some(stamp), Some(format!("is not a picture the app can read ({error})")))),
                    }
                } else if now.duration_since(pending.first_seen) > GIVE_UP {
                    done.push((path.clone(), Some(stamp), Some("never finished being written".to_owned())));
                } else {
                    // Still open or incomplete: wait another settle period.
                    pending.stable_since = now;
                }
            }
            for (path, stamp, problem) in done {
                folder.pending.remove(&path);
                let Some(stamp) = stamp else { continue };
                folder.seen.insert(path.clone(), stamp);
                found.push(match problem {
                    None => Found::Image { folder: id.clone(), path, stamp: (stamp.length, stamp.modified_ms()) },
                    Some(problem) => Found::Problem { folder: id.clone(), message: format!("{}: {problem}", path.display()) },
                });
            }
        }
        found
    }
}

struct Listing {
    files: Vec<(PathBuf, Stamp)>,
    /// Folders that could not be read, or not to the end.
    unread: Vec<PathBuf>,
}

/// The pictures in a folder (and its subfolders when watched), with their stamps.
fn list_images(spec: &Spec) -> io::Result<Listing> {
    let mut out = Vec::new();
    let mut unread = Vec::new();
    let mut dirs = vec![(spec.root.clone(), 0usize)];
    while let Some((dir, depth)) = dirs.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(error) if depth == 0 => return Err(error),
            Err(_) => {
                unread.push(dir);
                continue;
            }
        };
        for entry in entries {
            let Ok(entry) = entry else {
                unread.push(dir.clone());
                break;
            };
            let path = entry.path();
            // Not followed: a link to a folder could lead back into this one.
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                if spec.subfolders && depth < MAX_DEPTH && !hidden(&path) && !spec.excluded(&path) {
                    dirs.push((path, depth + 1));
                }
                continue;
            }
            if !kind.is_file() || !is_candidate(&path) || spec.excluded(&path) {
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                unread.push(path);
                continue;
            };
            out.push((path, Stamp::of(&metadata)));
            if out.len() >= MAX_FILES {
                unread.push(spec.root.clone());
                return Ok(Listing { files: out, unread });
            }
        }
    }
    Ok(Listing { files: out, unread })
}

/// (paths that may hold new content, paths that are gone). A rename's target counts as new:
/// Windows reports a rename as one `Modify(Name(Both))` with [from, to].
fn classify<'a>(kind: &EventKind, paths: &'a [PathBuf]) -> (Vec<&'a PathBuf>, Vec<&'a PathBuf>) {
    match kind {
        EventKind::Create(_) | EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Any | ModifyKind::Metadata(_)) => {
            (paths.iter().collect(), Vec::new())
        }
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => (paths.last().into_iter().collect(), paths.first().into_iter().collect()),
        EventKind::Modify(ModifyKind::Name(RenameMode::To | RenameMode::Any)) => (paths.iter().collect(), Vec::new()),
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) | EventKind::Remove(_) => (Vec::new(), paths.iter().collect()),
        _ => (Vec::new(), Vec::new()),
    }
}

/// A picture name that is not hidden or temporary: `~$x.png` and `.x.png` fail by their start,
/// `x.png.part` and `x.crdownload` by their extension.
pub(crate) fn is_candidate(path: &Path) -> bool {
    if hidden(path) {
        return false;
    }
    path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| EXTENSIONS.contains(&extension.to_lowercase().as_str()))
}

fn hidden(path: &Path) -> bool {
    path.file_name().map(|name| name.to_string_lossy()).is_none_or(|name| name.starts_with('.') || name.starts_with('~'))
}

/// A path for comparing: forward slashes, no trailing one, case folded where the file system
/// ignores case.
fn comparable(path: &Path) -> String {
    let text = path.to_string_lossy().replace('\\', "/");
    let text = text.trim_end_matches('/');
    if cfg!(any(windows, target_os = "macos")) { text.to_lowercase() } else { text.to_owned() }
}

fn same_path(a: &Path, b: &Path) -> bool {
    comparable(a) == comparable(b)
}

/// Whether `path` is `dir` or inside it.
pub(crate) fn inside(path: &Path, dir: &Path) -> bool {
    let (path, dir) = (comparable(path), comparable(dir));
    !dir.is_empty() && (path == dir || path.starts_with(&format!("{dir}/")))
}

fn stamp_of(path: &Path) -> Option<Stamp> {
    let metadata = std::fs::metadata(path).ok()?;
    metadata.is_file().then(|| Stamp::of(&metadata))
}

/// The number of the file system a folder is on. Windows has none to compare: a drive that is not
/// there cannot be listed, while on Unix its mount point is an empty folder.
fn device_of(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        std::fs::metadata(path).ok().map(|metadata| metadata.dev())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

fn unix_ms(time: SystemTime) -> i64 {
    time.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| i64::try_from(since.as_millis()).unwrap_or(i64::MAX))
}

/// Windows: a writer that still has the file open makes an open that denies writing fail
/// (a sharing violation). Elsewhere the other checks have to do.
#[cfg(windows)]
fn no_writer_open(path: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt as _;
    const FILE_SHARE_READ: u32 = 0x1;
    std::fs::OpenOptions::new().read(true).share_mode(FILE_SHARE_READ).open(path).is_ok()
}

#[cfg(not(windows))]
fn no_writer_open(path: &Path) -> bool {
    std::fs::File::open(path).is_ok()
}

#[derive(Debug, PartialEq, Eq)]
enum Completeness {
    Complete,
    Incomplete,
    Unknown,
}

/// A cheap look at the file's end: PNG ends with IEND, JPEG with FFD9, and a WebP's RIFF header
/// states the file's length.
fn completeness(path: &Path) -> Completeness {
    use std::io::{Read as _, Seek as _, SeekFrom};
    const PNG_IEND: [u8; 12] = [0, 0, 0, 0, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82];
    let Ok(mut file) = std::fs::File::open(path) else { return Completeness::Unknown };
    let mut head = [0u8; 12];
    let mut tail = [0u8; 12];
    let length = file.metadata().map(|metadata| metadata.len()).unwrap_or(0);
    if length < 24 || file.read_exact(&mut head).is_err() || file.seek(SeekFrom::End(-12)).is_err() || file.read_exact(&mut tail).is_err() {
        return Completeness::Incomplete;
    }
    let done = if head.starts_with(&[0x89, b'P', b'N', b'G']) {
        tail == PNG_IEND
    } else if head.starts_with(&[0xFF, 0xD8]) {
        // The end-of-image marker, perhaps followed by a few padding bytes.
        tail.windows(2).any(|pair| pair == [0xFF, 0xD9])
    } else if head.starts_with(b"RIFF") && &head[8..12] == b"WEBP" {
        u64::from(u32::from_le_bytes([head[4], head[5], head[6], head[7]])) + 8 <= length
    } else {
        return Completeness::Unknown;
    };
    if done { Completeness::Complete } else { Completeness::Incomplete }
}

/// The image header decodes (the size is readable); the whole picture is decoded by the job.
fn check_decodes(path: &Path) -> Result<(), String> {
    image::ImageReader::open(path)
        .and_then(|reader| reader.with_guessed_format())
        .map_err(|error| error.to_string())?
        .into_dimensions()
        .map(drop)
        .map_err(|error| error.to_string())
}

/// The whole picture decodes: what follows it in the file is not missing, but extra.
fn decodes_whole(path: &Path) -> bool {
    image::ImageReader::open(path).and_then(|reader| reader.with_guessed_format()).is_ok_and(|reader| reader.decode().is_ok())
}

// --- The watcher ---------------------------------------------------------------------------------

/// Wakes the window when the watcher reports while it is idle.
pub(crate) type Waker = Arc<std::sync::Mutex<Option<Box<dyn Fn() + Send>>>>;

enum Msg {
    /// The watch folders, and where the app itself puts pictures.
    Sync(Vec<WatchFolder>, OwnFolders),
    Rescan,
    Events(String, DebounceEventResult),
    Shutdown,
}

/// Watches the folders the settings name. Owned by the queue runner.
pub(crate) struct Watcher {
    mode: Mode,
    /// What was synced last, to skip syncing when nothing changed.
    synced: (Vec<WatchFolder>, OwnFolders),
}

enum Mode {
    /// A thread with the OS watchers.
    Thread(Sender<Msg>),
    /// Stepped by hand: every step lists the folders (tests).
    Manual { core: Core, events: Sender<Event> },
}

impl Watcher {
    /// A watcher on its own thread (`background`), or one stepped by hand. `waker` is called
    /// after something was reported, so an idle window looks. Pictures created after
    /// `started_at` (Unix ms) count as new.
    pub fn new(events: Sender<Event>, background: bool, waker: Waker, started_at: i64) -> Self {
        if background {
            let (tx, rx) = mpsc::channel();
            let (own, thread_events) = (tx.clone(), events.clone());
            let spawned = std::thread::Builder::new().name("superimage-watch".into()).spawn(move || {
                Thread { core: Core::new(SETTLE, started_at), backends: HashMap::new(), tx: own, events: thread_events, waker }.run(rx)
            });
            match spawned {
                Ok(_) => return Self { mode: Mode::Thread(tx), synced: Default::default() },
                Err(error) => log::warn!("couldn't start the watch-folder thread, so folders are listed by the queue runner: {error}"),
            }
        }
        Self { mode: Mode::Manual { core: Core::new(Duration::ZERO, started_at), events }, synced: Default::default() }
    }

    /// Follows the settings' watch folders (cheap when nothing changed). `own`: where the app
    /// itself puts pictures, which is never watched.
    pub fn sync(&mut self, folders: &[WatchFolder], own: &OwnFolders) {
        if self.synced.0 == folders && self.synced.1 == *own {
            return;
        }
        self.synced = (folders.to_vec(), own.clone());
        match &mut self.mode {
            Mode::Thread(tx) => {
                let _ = tx.send(Msg::Sync(folders.to_vec(), own.clone()));
            }
            Mode::Manual { core, .. } => {
                core.sync(folders, own);
            }
        }
    }

    /// Lists every folder again (the window regained focus).
    pub fn rescan(&mut self) {
        match &mut self.mode {
            Mode::Thread(tx) => {
                let _ = tx.send(Msg::Rescan);
            }
            Mode::Manual { core, .. } => {
                let now = Instant::now();
                for id in core.ids() {
                    core.list(&id, now);
                }
            }
        }
    }

    /// One step by hand: lists every folder and reports what settled. Returns whether anything
    /// was reported. Does nothing on a watcher with its own thread.
    pub fn step(&mut self) -> bool {
        let Mode::Manual { core, events } = &mut self.mode else { return false };
        let now = Instant::now();
        let mut found: Vec<Found> = core.ids().iter().filter_map(|id| core.list(id, now)).collect();
        found.extend(core.check(now));
        let any = !found.is_empty();
        for found in found {
            emit(events, found);
        }
        any
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        if let Mode::Thread(tx) = &self.mode {
            let _ = tx.send(Msg::Shutdown);
        }
    }
}

fn emit(events: &Sender<Event>, found: Found) {
    let event = match found {
        Found::Image { folder, path, stamp } => Event::WatchFound { folder, path, stamp },
        Found::Renamed { from, to } => Event::WatchRenamed { from, to },
        Found::Problem { message, .. } => Event::Notice(Notice::error("Watch folder", message)),
    };
    let _ = events.send(event);
}

/// Only held: dropping a debouncer stops its OS watch.
enum Backend {
    Native(#[allow(dead_code, reason = "held for its OS watch")] Debouncer<RecommendedWatcher, RecommendedCache>),
    Poll(#[allow(dead_code, reason = "held for its OS watch")] Debouncer<PollWatcher, NoCache>),
}

struct Thread {
    core: Core,
    backends: HashMap<String, Backend>,
    tx: Sender<Msg>,
    events: Sender<Event>,
    waker: Waker,
}

impl Thread {
    fn run(mut self, rx: Receiver<Msg>) {
        loop {
            let now = Instant::now();
            let mut found = Vec::new();
            match rx.recv_timeout(TICK) {
                Ok(Msg::Shutdown) | Err(RecvTimeoutError::Disconnected) => return,
                Ok(Msg::Sync(folders, own)) => {
                    let (started, stopped) = self.core.sync(&folders, &own);
                    for id in stopped {
                        self.backends.remove(&id);
                    }
                    for spec in started {
                        self.backends.remove(&spec.id);
                        match start_backend(&spec, self.tx.clone()) {
                            Ok(backend) => {
                                self.backends.insert(spec.id.clone(), backend);
                            }
                            Err(error) => {
                                // Listed on the safety timer instead (and every few seconds when polled).
                                log::warn!("couldn't watch {}: {error}", spec.root.display());
                            }
                        }
                        found.extend(self.core.list(&spec.id, now));
                    }
                }
                Ok(Msg::Rescan) => {
                    for id in self.core.ids() {
                        found.extend(self.core.list(&id, now));
                    }
                }
                Ok(Msg::Events(id, Ok(events))) => {
                    if self.core.on_events(&id, &events, now) {
                        found.extend(self.core.list(&id, now));
                    }
                }
                Ok(Msg::Events(id, Err(errors))) => {
                    let message = errors.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ");
                    log::warn!("watch folder {id}: {message}");
                    // Whatever happened, look at the folder again.
                    found.extend(self.core.list(&id, now));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            // The safety listing, and folders without a working OS watch.
            for id in self.core.ids() {
                let due = match (self.backends.contains_key(&id), self.core.poll_interval(&id)) {
                    (false, Some(interval)) => interval,
                    (false, None) => SAFETY_RESCAN.min(Duration::from_secs(u64::from(WatchFolder::POLL_SECS))),
                    (true, _) => SAFETY_RESCAN,
                };
                if self.core.last_listed(&id).is_none_or(|last| now.duration_since(last) >= due) {
                    found.extend(self.core.list(&id, now));
                }
            }
            found.extend(self.core.check(now));
            if !found.is_empty() {
                for found in found {
                    emit(&self.events, found);
                }
                if let Ok(waker) = self.waker.lock()
                    && let Some(wake) = waker.as_ref()
                {
                    wake();
                }
            }
        }
    }
}

fn start_backend(spec: &Spec, tx: Sender<Msg>) -> notify::Result<Backend> {
    let id = spec.id.clone();
    let handler = move |result: DebounceEventResult| {
        let _ = tx.send(Msg::Events(id.clone(), result));
    };
    let mode = if spec.subfolders { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
    Ok(match spec.poll {
        None => {
            let mut debouncer = notify_debouncer_full::new_debouncer(QUIET, None, handler)?;
            debouncer.watch(&spec.root, mode)?;
            Backend::Native(debouncer)
        }
        Some(interval) => {
            // Replacing the notify config also replaces the debouncer's event mask: set it again.
            let config = notify_debouncer_full::Config::default()
                .with_timeout(QUIET)
                .with_notify_config(notify::Config::default().with_poll_interval(interval).with_event_kinds(EventKindMask::CORE));
            let mut debouncer = notify_debouncer_full::new_debouncer_opt::<_, PollWatcher, NoCache>(config, handler, NoCache::new())?;
            debouncer.watch(&spec.root, mode)?;
            Backend::Poll(debouncer)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_and_hidden_names_never_count() {
        for name in ["a.png", "B.JPG", "c.jpeg", "d.webp"] {
            assert!(is_candidate(Path::new(name)), "{name}");
        }
        for name in ["a.png.part", "b.crdownload", "~$c.png", ".d.png", "e.tmp", "f.gif", "png"] {
            assert!(!is_candidate(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn the_output_folder_and_processed_are_never_watched() {
        let folder = WatchFolder { id: "w".into(), path: "/in".into(), output_folder: "/in/out".into(), subfolders: true, ..WatchFolder::default() };
        let own = OwnFolders { library: vec!["/in/library/images".into()], synced: vec!["/in/cloud".into()] };
        let spec = Spec::of(&folder, &own);
        assert!(spec.wants(Path::new("/in/a.png")));
        assert!(spec.wants(Path::new("/in/sub/a.png")));
        assert!(!spec.wants(Path::new("/in/out/a.png")), "results would come back");
        assert!(!spec.wants(Path::new("/in/processed/a.png")), "originals would come back");
        assert!(!spec.wants(Path::new("/in/library/images/a.png")), "every result would be a new picture, paid for again");
        assert!(!spec.wants(Path::new("/in/cloud/Trips/a.png")), "so would every copy of the sync");
        assert!(spec.wants(Path::new("/in/library/inbox/a.png")), "only what the app writes to is left out");
        assert!(!spec.wants(Path::new("/in/sub/.thumbs/a.png")), "a hidden folder is not watched");
        assert!(!spec.wants(Path::new("/elsewhere/a.png")));
        let flat = Spec::of(&WatchFolder { subfolders: false, ..folder }, &own);
        assert!(!flat.wants(Path::new("/in/sub/a.png")), "subfolders are off");
    }

    #[test]
    fn a_folder_below_the_output_or_a_synced_folder_is_watched() {
        let folder = WatchFolder { id: "w".into(), path: "/pictures/inbox".into(), subfolders: true, ..WatchFolder::default() };
        let picture = Path::new("/pictures/inbox/a.png");
        let wants = |folder: &WatchFolder, own: &OwnFolders| Spec::of(folder, own).wants(picture);
        let pictures: Vec<PathBuf> = vec!["/pictures".into()];
        let output = WatchFolder { output_folder: "/pictures".into(), ..folder.clone() };
        assert!(wants(&output, &OwnFolders::default()), "results land beside the folder, not in it");
        assert!(wants(&folder, &OwnFolders { synced: pictures.clone(), ..OwnFolders::default() }));
        assert!(!wants(&folder, &OwnFolders { synced: vec!["/pictures/inbox".into()], ..OwnFolders::default() }), "the copies come in here");
        // The library sorts its files into subfolders by month: any of them may be the watched one.
        assert!(!wants(&folder, &OwnFolders { library: pictures, ..OwnFolders::default() }));
    }

    #[test]
    fn a_watched_folder_the_app_writes_to_says_that_nothing_happens_there() {
        let folder = WatchFolder { id: "w".into(), path: "/library/images/2026-12".into(), enabled: true, ..WatchFolder::default() };
        let mut core = Core::new(Duration::ZERO, now_millis());
        core.sync(&[folder], &OwnFolders { library: vec!["/library/images".into()], ..OwnFolders::default() });
        let told = core.list("w", Instant::now());
        assert!(matches!(&told, Some(Found::Problem { message, .. }) if message.contains("Watch another folder")), "{told:?}");
        assert_eq!(core.list("w", Instant::now()), None, "once is enough");
    }

    #[test]
    fn inside_compares_whole_folder_names() {
        assert!(inside(Path::new("/a/b/c.png"), Path::new("/a/b")));
        assert!(inside(Path::new("/a/b"), Path::new("/a/b/")));
        assert!(!inside(Path::new("/a/bc/c.png"), Path::new("/a/b")), "a prefix of a name is not a parent");
    }

    #[test]
    fn output_names_use_the_original_name_and_the_template() {
        let delivery = Delivery { source: "/in/holiday photo.jpg".into(), template: "{name}_{tool}".into(), ..Delivery::default() };
        let fields = NameFields { tool: "upscaled".into(), name: "ignored".into(), ..NameFields::default() };
        assert_eq!(output_name(&delivery, fields.clone(), 1, "png"), "holiday photo_upscaled.png");
        let prefixed = Delivery { template: "web-{name}".into(), ..delivery };
        assert_eq!(output_name(&prefixed, fields, 1, "png"), "web-holiday photo.png");
    }

    #[test]
    fn a_folder_without_output_always_delivers_to_the_library() {
        let folder = WatchFolder { id: "w".into(), path: "/in".into(), to_library: false, ..WatchFolder::default() };
        assert!(Delivery::new(&folder, Path::new("/in/a.png"), None).library, "a result must go somewhere");
        let folder = WatchFolder { output_folder: "/out".into(), ..folder };
        assert!(!Delivery::new(&folder, Path::new("/in/a.png"), None).library);
    }

    #[test]
    fn what_was_seen_stays_seen_while_a_subfolder_cannot_be_read() {
        let dir = std::env::temp_dir().join(format!("superimage-watch-unit-{}", superimage_platform::random_id()));
        let sub = dir.join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        let old = sub.join("old.png");
        std::fs::write(&old, b"x").unwrap();
        let folder =
            WatchFolder { id: "w".into(), path: dir.to_string_lossy().into_owned(), subfolders: true, enabled: true, ..WatchFolder::default() };
        let mut core = Core::new(Duration::ZERO, now_millis() + 60_000);
        core.sync(&[folder], &OwnFolders::default());
        let now = Instant::now();
        core.list("w", now);
        assert!(core.folders["w"].seen.contains_key(&old), "there before the app started");
        // The share answers for the folder, but not for its subfolder.
        let state = core.folders.get_mut("w").unwrap();
        state.unread = vec![sub.clone()];
        state.seen.clear();
        core.list("w", now);
        assert!(core.folders["w"].pending.is_empty(), "back again is not new: it would be paid for again");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A folder of its own with pictures that are older than the app's start, already listed.
    fn listed(names: &[&str]) -> (PathBuf, Core) {
        let dir = std::env::temp_dir().join(format!("superimage-watch-unit-{}", superimage_platform::random_id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in names {
            image::RgbImage::new(4, 4).save(dir.join(name)).unwrap();
        }
        let folder = WatchFolder { id: "w".into(), path: dir.to_string_lossy().into_owned(), enabled: true, ..WatchFolder::default() };
        let mut core = Core::new(Duration::ZERO, now_millis() + 60_000);
        core.sync(&[folder], &OwnFolders::default());
        core.list("w", Instant::now());
        (dir, core)
    }

    fn event(kind: EventKind, path: &Path) -> DebouncedEvent {
        DebouncedEvent::new(notify::Event::new(kind).add_path(path.to_path_buf()), Instant::now())
    }

    /// The pictures reported when nothing changes any more.
    fn settled(core: &mut Core) -> Vec<String> {
        let mut found = Vec::new();
        for _ in 0..3 {
            for one in core.check(Instant::now()) {
                if let Found::Image { path, .. } = one {
                    found.push(path.file_name().unwrap().to_string_lossy().into_owned());
                }
            }
        }
        found.sort();
        found
    }

    #[test]
    fn a_network_drive_that_drops_out_for_a_moment_is_not_paid_for_again() {
        use notify::event::{CreateKind, RemoveKind};
        let (dir, mut core) = listed(&["a.png", "b.png"]);
        let now = Instant::now();
        // A poll that got no answer reports every picture as gone, the next one as new.
        for name in ["a.png", "b.png"] {
            core.on_events("w", &[event(EventKind::Remove(RemoveKind::Any), &dir.join(name))], now);
        }
        for name in ["a.png", "b.png"] {
            core.on_events("w", &[event(EventKind::Create(CreateKind::Any), &dir.join(name))], now);
        }
        core.list("w", now);
        assert_eq!(settled(&mut core), Vec::<String>::new());
        // An empty answer for the whole folder, then the pictures are back.
        let aside = dir.with_extension("aside");
        std::fs::rename(&dir, &aside).unwrap();
        std::fs::create_dir(&dir).unwrap();
        core.list("w", now);
        std::fs::remove_dir(&dir).unwrap();
        std::fs::rename(&aside, &dir).unwrap();
        core.list("w", now);
        assert_eq!(settled(&mut core), Vec::<String>::new());
        // A really new one still counts, once.
        image::RgbImage::new(5, 5).save(dir.join("c.png")).unwrap();
        core.list("w", now);
        assert_eq!(settled(&mut core), ["c.png"]);
        core.list("w", now);
        assert_eq!(settled(&mut core), Vec::<String>::new());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Writes another picture under the same name; a virus scanner may still hold the first one.
    fn replace(path: &Path, picture: &image::RgbImage) {
        for _ in 0..200 {
            if picture.save(path).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        picture.save(path).unwrap();
    }

    #[test]
    fn a_seen_picture_with_a_new_name_is_not_new_but_a_replaced_one_is() {
        let (dir, mut core) = listed(&["a.png", "b.png"]);
        let now = Instant::now();
        std::fs::rename(dir.join("a.png"), dir.join("holiday.png")).unwrap();
        core.list("w", now);
        assert_eq!(settled(&mut core), Vec::<String>::new(), "sorting pictures costs nothing");
        replace(&dir.join("b.png"), &image::RgbImage::new(9, 9));
        core.list("w", now);
        assert_eq!(settled(&mut core), ["b.png"], "another picture under the same name");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn events_before_the_first_listing_wait_for_it() {
        let (dir, _) = listed(&["old.png"]);
        let folder = WatchFolder { id: "w".into(), path: dir.to_string_lossy().into_owned(), enabled: true, ..WatchFolder::default() };
        let mut core = Core::new(Duration::ZERO, now_millis() + 60_000);
        core.sync(&[folder], &OwnFolders::default());
        let created = event(EventKind::Create(notify::event::CreateKind::Any), &dir.join("old.png"));
        assert!(core.on_events("w", &[created], Instant::now()), "list it first");
        core.list("w", Instant::now());
        assert_eq!(settled(&mut core), Vec::<String>::new());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_newer_picture_under_the_same_name_is_not_moved_away() {
        let (dir, _) = listed(&["scan.png"]);
        let source = dir.join("scan.png");
        let stamp = stamp_of(&source).unwrap();
        let folder =
            WatchFolder { id: "w".into(), path: dir.to_string_lossy().into_owned(), original: WatchOriginal::Processed, ..WatchFolder::default() };
        let delivery = Delivery::new(&folder, &source, Some((stamp.length, stamp.modified_ms())));
        assert!(delivery.source_unchanged());
        replace(&source, &image::RgbImage::new(77, 7));
        assert!(!delivery.source_unchanged(), "the scanner wrote the next page");
        let library = superimage_library::Library::open(&dir.join("lib"), &dir.join("lib").join("index.sqlite")).unwrap();
        finish_original(&delivery, &library).unwrap();
        assert!(source.is_file(), "the next page still waits for its turn");
        drop(library);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_picture_with_extra_data_at_its_end_counts_and_a_cut_off_one_does_not() {
        let dir = std::env::temp_dir().join(format!("superimage-watch-unit-{}", superimage_platform::random_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pixels = image::RgbImage::from_fn(64, 64, |x, y| image::Rgb([(x * 4) as u8, (y * 4) as u8, (x ^ y) as u8]));
        let (motion, cut) = (dir.join("motion.jpg"), dir.join("cut.png"));
        pixels.save(&motion).unwrap();
        pixels.save(&cut).unwrap();
        let mut bytes = std::fs::read(&motion).unwrap();
        bytes.extend([0u8; 500]);
        std::fs::write(&motion, bytes).unwrap();
        let whole = std::fs::read(&cut).unwrap();
        std::fs::write(&cut, &whole[..whole.len() / 2]).unwrap();
        for path in [&motion, &cut] {
            assert_eq!(completeness(path), Completeness::Incomplete);
        }
        assert!(decodes_whole(&motion) && !decodes_whole(&cut));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
