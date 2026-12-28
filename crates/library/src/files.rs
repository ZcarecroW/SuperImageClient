//! Paths inside the library folder and safe file writes.

use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

use crate::LibraryError;

/// Where image files go, relative to the library root.
const IMAGES_DIR: &str = "images";
/// The folders inside a library folder that the app writes to itself.
pub const OWN_FOLDERS: [&str; 2] = [IMAGES_DIR, ".superimage"];
/// Where thumbnails go, relative to the library root.
const THUMBS_DIR: &str = ".superimage/thumbs";

pub(crate) fn io_error(path: &Path, error: &std::io::Error) -> LibraryError {
    LibraryError::Io { path: path.display().to_string(), message: error.to_string() }
}

pub(crate) fn create_dir(path: &Path) -> Result<(), LibraryError> {
    fs::create_dir_all(path).map_err(|error| io_error(path, &error))
}

/// The absolute path of a relative library path (stored with `/`). Only plain components are
/// used: `..`, roots and drive prefixes are dropped, so a damaged or edited database can never
/// point file operations outside the library folder. Joining component by component also keeps
/// `/` out of Windows verbatim (`\\?\`) paths, where it would not be a separator.
pub(crate) fn resolve(root: &Path, relative: &str) -> PathBuf {
    let mut path = root.to_path_buf();
    for part in relative.split(['/', '\\']) {
        if part.is_empty() || part == "." || part == ".." || part.contains(':') {
            continue;
        }
        path.push(part);
    }
    path
}

/// A file name stem no other entry uses: the local time it was made (readable when browsing the
/// folder) and 40 random bits (two processes may add in the same second).
fn new_stem(created_at: i64) -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    // RandomState is seeded randomly per process and differs per instance: enough randomness for
    // a name without a random-number crate.
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.write_u32(std::process::id());
    hasher.write_i64(superimage_core::now_millis());
    let random = hasher.finish() >> 24;
    let when = local_time(created_at).map_or_else(|| "00000000-000000".to_owned(), |time| time.strftime("%Y%m%d-%H%M%S").to_string());
    format!("{when}-{random:010x}")
}

/// Unix milliseconds in this computer's time zone (`None` for a time outside the years a calendar holds).
pub(crate) fn local_time(millis: i64) -> Option<ZonedDateTime> {
    Some(Timestamp::from_millisecond(millis).ok()?.to_zoned_datetime(TimeZone::system()))
}

/// `images/YYYY/MM/` for a creation time (local time, the way people browse their folders).
fn month_dir(created_at: i64) -> String {
    let month = local_time(created_at).map_or_else(|| "0000/00".to_owned(), |time| time.strftime("%Y/%m").to_string());
    format!("{IMAGES_DIR}/{month}")
}

/// Relative paths (file, thumbnail) for a new entry that exist on disk for no other entry.
pub(crate) fn new_names(root: &Path, created_at: i64, extension: &str) -> (String, String) {
    let dir = month_dir(created_at);
    let mut names = (String::new(), String::new());
    // A clash needs the same second and the same 40 random bits; checking costs nothing.
    for _ in 0..16 {
        let stem = new_stem(created_at);
        names = (format!("{dir}/{stem}.{extension}"), format!("{THUMBS_DIR}/{stem}.jpg"));
        if !resolve(root, &names.0).exists() && !resolve(root, &names.1).exists() {
            break;
        }
    }
    names
}

/// The thumbnail path for an entry that has none recorded.
pub(crate) fn thumb_name_for(id: i64) -> String {
    format!("{THUMBS_DIR}/id-{id}.jpg")
}

/// Writes through a temporary file in the same folder and a rename, so a crash or a full disk
/// never leaves a half-written file under the real name. `durable` also flushes the data to disk
/// before the rename (for the image files themselves; thumbnails can be made again).
pub(crate) fn write_atomic(path: &Path, bytes: &[u8], durable: bool) -> Result<(), LibraryError> {
    let dir = path.parent().unwrap_or(Path::new("."));
    create_dir(dir)?;
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let temp = dir.join(format!(".{name}.part"));
    let written = (|| {
        let mut file = fs::File::create(&temp)?;
        file.write_all(bytes)?;
        if durable {
            file.sync_all()?;
        }
        drop(file);
        rename(&temp, path)
    })();
    written.map_err(|error| {
        let _ = fs::remove_file(&temp);
        io_error(path, &error)
    })
}

/// Renames `from` to `to`, replacing it. Windows refuses that while someone else has one of the files
/// open (a virus scanner, a backup), which lasts moments: a picture that was paid for must not be
/// lost for that, so it is tried again for about a third of a second.
pub(crate) fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut pause = Duration::from_millis(5);
    loop {
        let result = fs::rename(from, to);
        // ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION
        let held = cfg!(windows) && matches!(&result, Err(error) if matches!(error.raw_os_error(), Some(5 | 32)));
        if !held || pause > Duration::from_millis(160) {
            return result;
        }
        std::thread::sleep(pause);
        pause *= 2;
    }
}

/// Removes a file; one that is already gone is fine (deleting twice, a missing thumbnail).
pub(crate) fn remove(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("couldn't delete {}: {error}", path.display());
    }
}

/// Reads a whole file, refusing files above `limit` bytes (checked before and while reading, in
/// case the file grows).
pub(crate) fn read_capped(path: &Path, limit: u64) -> Result<Vec<u8>, LibraryError> {
    let too_big = || LibraryError::BadImage(format!("{} is larger than the {} MB limit", path.display(), limit / (1024 * 1024)));
    let file = fs::File::open(path).map_err(|error| io_error(path, &error))?;
    let length = file.metadata().map_err(|error| io_error(path, &error))?.len();
    if length > limit {
        return Err(too_big());
    }
    let mut bytes = Vec::with_capacity(usize::try_from(length).unwrap_or(0));
    file.take(limit + 1).read_to_end(&mut bytes).map_err(|error| io_error(path, &error))?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(too_big());
    }
    Ok(bytes)
}

/// The extension of a stored relative path ("png"), lower case.
pub(crate) fn extension_of(relative: &str) -> Option<String> {
    let name = relative.rsplit('/').next()?;
    let (_, extension) = name.rsplit_once('.')?;
    clean_extension(extension)
}

/// An extension someone handed us, made safe for a file name: 1-8 ASCII letters or digits.
pub(crate) fn clean_extension(extension: &str) -> Option<String> {
    let extension = extension.trim().trim_start_matches('.').to_ascii_lowercase();
    (!extension.is_empty() && extension.len() <= 8 && extension.chars().all(|c| c.is_ascii_alphanumeric())).then_some(extension)
}
