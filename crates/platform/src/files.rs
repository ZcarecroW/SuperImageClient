//! Atomic file writes and random ids.

use std::ffi::OsString;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::Write as _;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// Writes through a temporary file beside the destination, so a crash never leaves half a file.
///
/// Creates the parent folders, writes `.<name>.<pid>.<n>.tmp` next to `path`, flushes it to disk
/// and renames it over `path` (an atomic replace on Windows, macOS and Linux file systems; on
/// Unix the folder is flushed too so the rename survives a power cut). On failure the temporary
/// file is removed and `path` is untouched. Concurrent writers to the same path each use their
/// own temporary file; the last rename wins.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static NEXT: AtomicU64 = AtomicU64::new(0);

    let name =
        path.file_name().ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{} is not a file path", path.display())))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut staged_name = OsString::from(".");
    staged_name.push(name);
    staged_name.push(format!(".{}.{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let staged = path.with_file_name(staged_name);

    let result = (|| {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(&staged)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        rename(&staged, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&staged);
    }
    #[cfg(unix)]
    if result.is_ok()
        && let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty())
        && let Ok(folder) = std::fs::File::open(parent)
    {
        // Best effort: the data is already in place; this only makes the rename durable.
        let _ = folder.sync_all();
    }
    result
}

/// Renames `from` to `to`, replacing it. Windows refuses that while someone else has one of the files
/// open (a virus scanner, a backup, another of our programs saving the same file), which lasts
/// moments: tried again for about a third of a second.
fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut pause = Duration::from_millis(5);
    loop {
        let result = std::fs::rename(from, to);
        // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION
        let held = cfg!(windows) && matches!(&result, Err(error) if matches!(error.raw_os_error(), Some(5 | 32)));
        if !held || pause > Duration::from_millis(160) {
            return result;
        }
        std::thread::sleep(pause);
        pause *= 2;
    }
}

/// A short random id ("p3k9x2…"), for profiles and watch folders: 12 characters from
/// `a-z` and `2-9` without the look-alikes `l`, `o`, `0` and `1` (60 random bits).
pub fn random_id() -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    const LENGTH: usize = 12;
    static CALLS: AtomicU64 = AtomicU64::new(0);

    // std's RandomState is seeded from the OS's random source; mixing in a counter and the time
    // keeps ids distinct even within one clock tick.
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(CALLS.fetch_add(1, Ordering::Relaxed));
    hasher.write_u32(std::process::id());
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_nanos());
    hasher.write_u128(nanos);
    let mut bits = hasher.finish();
    (0..LENGTH)
        .map(|_| {
            let index = (bits & 31) as usize;
            bits >>= 5;
            char::from(ALPHABET[index])
        })
        .collect()
}
