//! The cache of cloud pictures on disk (`<data>/cache`): thumbnails and pictures viewed in the
//! cloud gallery (`web/`), and originals fetched for copy and "open with" (`files/`).
//!
//! It is capped by the space its files take on disk (rounded up to 4 KB blocks, as file systems
//! allocate). When a write takes it over the limit, the files used longest ago go first, until it
//! is at 90 % of the limit. Reading a file counts as using it (its modified time is set, so the
//! order survives a restart).
//!
//! One instance per folder is shared by the whole process ([`DiskCache::at`]): the image decoders
//! of the window, the engine's commands and its tasks all see the same size. The first call that
//! needs the size scans the folder; run it off the UI thread ([`DiskCache::usage_now`] never
//! waits).

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::SystemTime;

/// File systems allocate in blocks of (at least) this many bytes.
const BLOCK: u64 = 4096;
/// After evicting, the cache is at most this share of the limit (per mille).
const LOW_WATER_PER_MILLE: u64 = 900;
/// Folders below the root that are scanned (the cache keeps one level of subfolders).
const MAX_DEPTH: usize = 3;

/// How full the cache is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheUsage {
    /// Space the files take on disk.
    pub bytes: u64,
    pub files: u64,
    pub limit: u64,
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    size: u64,
    used: SystemTime,
}

#[derive(Default)]
struct Index {
    entries: HashMap<PathBuf, Entry>,
    total: u64,
}

impl Index {
    fn insert(&mut self, path: PathBuf, entry: Entry) {
        if let Some(old) = self.entries.insert(path, entry) {
            self.total = self.total.saturating_sub(old.size);
        }
        self.total += entry.size;
    }

    fn remove(&mut self, path: &Path) {
        if let Some(old) = self.entries.remove(path) {
            self.total = self.total.saturating_sub(old.size);
        }
    }
}

/// See the module documentation.
pub struct DiskCache {
    root: PathBuf,
    limit: AtomicU64,
    /// `None` until the folder was scanned.
    index: Mutex<Option<Index>>,
}

impl DiskCache {
    /// The limit until [`DiskCache::set_limit`] says otherwise: 1 GB.
    pub const DEFAULT_LIMIT: u64 = 1024 * 1024 * 1024;

    /// The cache in `root`, shared by everyone in this process who asks for the same folder.
    pub fn at(root: &Path) -> Arc<DiskCache> {
        static OPEN: OnceLock<Mutex<HashMap<PathBuf, Weak<DiskCache>>>> = OnceLock::new();
        let mut open = OPEN.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(cache) = open.get(root).and_then(Weak::upgrade) {
            return cache;
        }
        open.retain(|_, cache| cache.strong_count() > 0);
        let cache = Arc::new(DiskCache { root: root.to_owned(), limit: AtomicU64::new(Self::DEFAULT_LIMIT), index: Mutex::new(None) });
        open.insert(root.to_owned(), Arc::downgrade(&cache));
        cache
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn limit(&self) -> u64 {
        self.limit.load(Ordering::Relaxed)
    }

    /// Sets the limit in bytes. Returns whether the cache is known to be over it now (then call
    /// [`DiskCache::trim`] on a worker thread).
    pub fn set_limit(&self, bytes: u64) -> bool {
        self.limit.store(bytes.max(BLOCK), Ordering::Relaxed);
        match self.index.try_lock() {
            Ok(index) => index.as_ref().is_some_and(|index| index.total > bytes),
            Err(_) => false,
        }
    }

    /// Whether a file is in the cache.
    pub fn contains(&self, relative: &str) -> bool {
        self.path(relative).is_file()
    }

    /// The bytes of `relative` (`web/<key>`), if cached; marks the file as used.
    pub fn read(&self, relative: &str) -> Option<Vec<u8>> {
        let path = self.path(relative);
        let bytes = fs::read(&path).ok()?;
        let now = SystemTime::now();
        // Not fatal when it fails (a read-only cache): the order is only less exact.
        let _ = fs::File::options().write(true).open(&path).and_then(|file| file.set_modified(now));
        if let Some(index) = self.lock().as_mut()
            && let Some(entry) = index.entries.get_mut(&path)
        {
            entry.used = now;
        }
        Some(bytes)
    }

    /// Writes `relative` (atomically: a crash never leaves half a file under the name) and
    /// evicts what no longer fits.
    pub fn write(&self, relative: &str, bytes: &[u8]) -> io::Result<PathBuf> {
        let path = self.path(relative);
        let dir = path.parent().unwrap_or(&self.root).to_owned();
        fs::create_dir_all(&dir)?;
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        let temp = dir.join(format!(".{name}.part"));
        let written = fs::write(&temp, bytes).and_then(|()| crate::files::rename(&temp, &path));
        if let Err(error) = written {
            let _ = fs::remove_file(&temp);
            return Err(error);
        }
        self.adopt(&path);
        Ok(path)
    }

    /// Counts a file someone else wrote inside the cache folder (a download for "open with"),
    /// and evicts what no longer fits. Files outside the folder are ignored.
    pub fn adopt(&self, path: &Path) {
        if !path.starts_with(&self.root) {
            return;
        }
        let Ok(metadata) = fs::metadata(path) else { return };
        if !metadata.is_file() {
            return;
        }
        let over = {
            let mut guard = self.lock();
            let index = guard.get_or_insert_with(|| scan(&self.root));
            index.insert(path.to_owned(), Entry { size: on_disk(metadata.len()), used: SystemTime::now() });
            index.total > self.limit()
        };
        if over {
            self.trim_keeping(Some(path));
        }
    }

    /// How full the cache is. Scans the folder the first time: call it off the UI thread.
    pub fn usage(&self) -> CacheUsage {
        let mut guard = self.lock();
        let index = guard.get_or_insert_with(|| scan(&self.root));
        CacheUsage { bytes: index.total, files: index.entries.len() as u64, limit: self.limit() }
    }

    /// How full the cache is, if that is known without waiting (never scans, never blocks).
    pub fn usage_now(&self) -> Option<CacheUsage> {
        let guard = self.index.try_lock().ok()?;
        let index = guard.as_ref()?;
        Some(CacheUsage { bytes: index.total, files: index.entries.len() as u64, limit: self.limit() })
    }

    /// Removes the files used longest ago until the cache is within its limit. Returns the bytes
    /// freed.
    pub fn trim(&self) -> u64 {
        self.trim_keeping(None)
    }

    fn trim_keeping(&self, keep: Option<&Path>) -> u64 {
        let limit = self.limit();
        let victims: Vec<(PathBuf, u64)> = {
            let mut guard = self.lock();
            let index = guard.get_or_insert_with(|| scan(&self.root));
            if index.total <= limit {
                return 0;
            }
            let goal = limit / 1000 * LOW_WATER_PER_MILLE;
            let mut order: Vec<(PathBuf, Entry)> = index.entries.iter().map(|(path, entry)| (path.clone(), *entry)).collect();
            order.sort_by_key(|(_, entry)| entry.used);
            let mut total = index.total;
            let mut victims = Vec::new();
            for (path, entry) in order {
                if total <= goal {
                    break;
                }
                // The file just written is the one wanted now, even when it alone is too big.
                if keep == Some(path.as_path()) {
                    continue;
                }
                total = total.saturating_sub(entry.size);
                index.remove(&path);
                victims.push((path, entry.size));
            }
            victims
        };
        let mut freed = 0;
        for (path, size) in victims {
            match fs::remove_file(&path) {
                Ok(()) => freed += size,
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => log::debug!("couldn't evict {}: {error}", path.display()),
            }
        }
        freed
    }

    /// Deletes every file in the cache. Returns (files, bytes) removed. Files in use elsewhere
    /// (open in another program) stay and are counted again.
    pub fn clear(&self) -> (u64, u64) {
        let mut guard = self.lock();
        let index = guard.take().unwrap_or_else(|| scan(&self.root));
        let mut kept = Index::default();
        let (mut files, mut bytes) = (0, 0);
        for (path, entry) in index.entries {
            match fs::remove_file(&path) {
                Ok(()) => {
                    files += 1;
                    bytes += entry.size;
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(_) => kept.insert(path, entry),
            }
        }
        *guard = Some(kept);
        (files, bytes)
    }

    fn path(&self, relative: &str) -> PathBuf {
        let mut path = self.root.clone();
        // Plain components only: a key can never reach outside the cache.
        for part in relative.split(['/', '\\']).filter(|part| !part.is_empty() && *part != "." && *part != ".." && !part.contains(':')) {
            path.push(part);
        }
        path
    }

    fn lock(&self) -> MutexGuard<'_, Option<Index>> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The space a file of `length` bytes takes on disk.
fn on_disk(length: u64) -> u64 {
    length.div_ceil(BLOCK).max(1) * BLOCK
}

/// Every file below `root` (temporary `.part` files and other hidden files are not counted).
fn scan(root: &Path) -> Index {
    let mut index = Index::default();
    let mut folders = vec![(root.to_owned(), 0usize)];
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = fs::read_dir(&folder) else { continue };
        for entry in entries.filter_map(Result::ok) {
            let Ok(kind) = entry.file_type() else { continue };
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if kind.is_dir() {
                if depth + 1 < MAX_DEPTH {
                    folders.push((entry.path(), depth + 1));
                }
            } else if kind.is_file()
                && let Ok(metadata) = entry.metadata()
            {
                let used = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                index.insert(entry.path(), Entry { size: on_disk(metadata.len()), used });
            }
        }
    }
    index
}
