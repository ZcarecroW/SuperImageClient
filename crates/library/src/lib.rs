//! The local library (layer 1: no UI): image files on disk, thumbnails, and an SQLite index with
//! full-text search, model notes, spending records and small caches. See the
//! `rust-storage-images` skill for rusqlite 0.43 / image 0.25 / zip 9.
//!
//! One [`Library`] is shared (`Arc`) by the UI thread and worker threads; the app and the CLI
//! may open the same library at the same time (SQLite WAL, `BEGIN IMMEDIATE` for writes).
//!
//! On disk:
//!
//! ```text
//! <root>/images/YYYY/MM/<YYYYMMDD-HHMMSS-random>.<ext>   the files, never re-encoded
//! <root>/.superimage/thumbs/<same name>.jpg               JPEG thumbnails (regenerated if missing)
//! <root>/.superimage/library.sqlite                       the index (path chosen by the caller)
//! ```
//!
//! The implementation is split by concern: `db` (schema, rows), `store` (adding and reading
//! files), `query` (lookups and search), `edit` (ratings, tags, deletion), `notes` (model notes,
//! spending, cache), `seen` (when each model was first listed), `export` (ZIP and contact sheet), `saving` (copies in a folder the user picked,
//! never overwriting), `pictures` (decoding and encoding) and `files` (paths and atomic writes).
//! `disk_cache` is the capped cache of cloud pictures; `sync_files` the recycle bin and cloud
//! folders for cloud sync.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod db;
mod disk_cache;
mod edit;
mod export;
mod files;
mod notes;
mod pictures;
mod query;
mod saving;
mod seen;
mod store;
mod sync_files;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

pub use disk_cache::{CacheUsage, DiskCache};
pub use files::OWN_FOLDERS;
use rusqlite::Connection;
pub use saving::{SaveError, SaveReport, SaveSource, create_unique, local_date_time, name_fields, save_file};
use superimage_core::LibraryImage;
pub use sync_files::Leftovers;

/// Largest image accepted for decoding (pixels per side).
pub const MAX_IMAGE_SIDE: u32 = 16_384;
/// Largest file accepted into the library.
pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;
/// Longest side of thumbnails until [`Library::set_thumbnail_size`] says otherwise.
pub const DEFAULT_THUMBNAIL_SIZE: u32 = 384;

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum LibraryError {
    #[error("the library database failed: {0}")]
    Database(String),
    #[error("couldn't read or write {path}: {message}")]
    Io { path: String, message: String },
    #[error("the file is not an image this app can read: {0}")]
    BadImage(String),
    #[error("there is no library image #{0}")]
    NotFound(i64),
    #[error("the library is not available yet")]
    NotReady,
}

impl From<rusqlite::Error> for LibraryError {
    fn from(error: rusqlite::Error) -> Self {
        LibraryError::Database(error.to_string())
    }
}

/// How [`Library::add`] stores a file.
#[derive(Clone, Debug, Default)]
pub struct AddOptions {
    /// Write `parameters` and `superimage` text chunks into a PNG (never re-encodes pixels).
    pub embed_metadata: bool,
    /// The extension to use when the bytes do not tell ("png", "jpg", "webp", "mp4" …).
    pub extension_hint: Option<String>,
}

/// One page of a search.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchResult {
    pub images: Vec<LibraryImage>,
    /// Matches in total (for "showing 200 of 1,234").
    pub total: u64,
}

/// An RGBA picture for a texture.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rgba {
    pub width: u32,
    pub height: u32,
    /// `width * height * 4` bytes, straight (not premultiplied) alpha.
    pub pixels: Vec<u8>,
}

/// A library inside the system's temporary folder (a test, a throwaway run in an isolated
/// folder) recycles into a `.recycle` folder of its own: such runs must never fill the recycle
/// bin of the person at the computer. Every other library uses the system's recycle bin.
fn own_recycle_dir(root: &Path) -> Option<PathBuf> {
    let temp = std::env::temp_dir();
    let inside = |path: &Path| std::fs::canonicalize(path).ok();
    match (inside(root), inside(&temp)) {
        (Some(root_real), Some(temp_real)) if root_real.starts_with(&temp_real) => Some(root.join(".recycle")),
        _ if root.starts_with(&temp) => Some(root.join(".recycle")),
        _ => None,
    }
}

/// The library: a folder of files plus its SQLite index. `Send + Sync`; share it with `Arc`.
pub struct Library {
    root: PathBuf,
    /// One connection per handle. A second handle (or process) on the same database has its own
    /// connection; SQLite's locking with `busy_timeout` serialises the writers.
    conn: Mutex<Connection>,
    thumbnail_size: AtomicU32,
    /// Where [`Library::recycle`] puts files instead of the system's recycle bin (tests, and
    /// libraries inside the system's temporary folder: see [`own_recycle_dir`]).
    recycle_dir: Mutex<Option<PathBuf>>,
}

impl Library {
    /// Opens (creating and migrating as needed) the library whose files live in `root` and whose
    /// index is `database`.
    pub fn open(root: &Path, database: &Path) -> Result<Library, LibraryError> {
        files::create_dir(root)?;
        if let Some(parent) = database.parent().filter(|parent| !parent.as_os_str().is_empty()) {
            files::create_dir(parent)?;
        }
        let conn = db::open(database)?;
        Ok(Library {
            root: root.to_owned(),
            conn: Mutex::new(conn),
            thumbnail_size: AtomicU32::new(DEFAULT_THUMBNAIL_SIZE),
            recycle_dir: Mutex::new(own_recycle_dir(root)),
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Longest side of new thumbnails, in pixels.
    pub fn set_thumbnail_size(&self, pixels: u32) {
        self.thumbnail_size.store(pixels.clamp(32, 4096), Ordering::Relaxed);
    }

    fn thumbnail_size(&self) -> u32 {
        self.thumbnail_size.load(Ordering::Relaxed)
    }

    /// Absolute path of an entry's file.
    pub fn file_path(&self, image: &LibraryImage) -> PathBuf {
        files::resolve(&self.root, &image.file)
    }

    /// Absolute path of an entry's thumbnail.
    pub fn thumb_path(&self, image: &LibraryImage) -> PathBuf {
        files::resolve(&self.root, &image.thumb)
    }

    /// The connection. A panic on another thread while it held the lock leaves the connection
    /// usable (an open transaction rolls back when dropped), so a poisoned lock is recovered
    /// instead of making the library unusable for the rest of the session.
    fn lock(&self) -> MutexGuard<'_, Connection> {
        self.conn.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Decodes untrusted image bytes (PNG, JPEG, WebP) into RGBA, scaled so the longest side is at
/// most `max_side` (0: original size).
pub fn decode_rgba(bytes: &[u8], max_side: u32) -> Result<Rgba, LibraryError> {
    let picture = pictures::decode(bytes)?;
    Ok(pictures::to_rgba(pictures::fit_within(picture, max_side)))
}

/// Re-encodes an image as JPEG with the longest side at most `max_side` (for sending to Claude).
/// Transparent parts become white, the way they look on a page.
pub fn downscale_jpeg(bytes: &[u8], max_side: u32, quality: u8) -> Result<Vec<u8>, LibraryError> {
    let picture = pictures::fit_within(pictures::decode(bytes)?, max_side);
    pictures::jpeg(&pictures::flatten(&picture, |_, _| [255, 255, 255]), quality)
}

/// Encodes RGBA pixels as PNG (clipboard paste, screenshots).
pub fn encode_png(image: &Rgba) -> Result<Vec<u8>, LibraryError> {
    let expected = u64::from(image.width) * u64::from(image.height) * 4;
    if image.width == 0 || image.height == 0 || u64::try_from(image.pixels.len()).ok() != Some(expected) {
        return Err(LibraryError::BadImage(format!(
            "the picture is {}×{} but has {} bytes of pixels instead of {expected}",
            image.width,
            image.height,
            image.pixels.len()
        )));
    }
    let buffer = image::RgbaImage::from_raw(image.width, image.height, image.pixels.clone())
        .ok_or_else(|| LibraryError::BadImage("the picture's size does not match its pixels".to_owned()))?;
    pictures::png(&image::DynamicImage::ImageRgba8(buffer))
}

/// The image format of the bytes, as a file extension ("png", "jpg", "webp", "gif"), if known.
pub fn sniff_extension(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G']) {
        Some("png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("jpg")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("webp")
    } else if bytes.starts_with(b"GIF8") {
        Some("gif")
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" {
        Some("mp4")
    } else if bytes.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        Some("webm")
    } else {
        None
    }
}
