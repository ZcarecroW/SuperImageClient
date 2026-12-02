//! Copies of files in a folder the user picked ("Save to…", cloud downloads), never overwriting
//! anything: each file is created with `create_new`, and a taken name becomes `name (2).png`,
//! `name (3).png` … the way Explorer and Finder name copies. Run it on a worker thread.

use std::fs::{File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use superimage_core::naming::{self, NameFields};
use superimage_core::{ImageId, LibraryImage};

use crate::{Library, LibraryError, files};

/// Highest " (n)" tried for one name.
const MAX_SUFFIX: u32 = 9_999;

/// What to write into the new file.
#[derive(Clone, Copy, Debug)]
pub enum SaveSource<'a> {
    /// Copied into the new file (`std::fs::copy` would overwrite a file that appeared meanwhile).
    File(&'a Path),
    Bytes(&'a [u8]),
}

/// A source ready to be written.
enum Opened<'a> {
    File(File),
    Bytes(&'a [u8]),
}

/// Why one file was not saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SaveError {
    pub message: String,
    /// The folder itself failed (missing, read-only, full): the next files would fail too.
    pub fatal: bool,
}

/// The outcome of saving several files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SaveReport {
    /// The files written, in the order asked for.
    pub written: Vec<PathBuf>,
    /// One line per file that was not saved (`#12: …`).
    pub errors: Vec<String>,
    /// Stopped early because it was cancelled.
    pub cancelled: bool,
}

/// Creates `dir/name` (cleaned with [`naming::sanitize_file_name`]), or the first free
/// `stem (n).ext`. Atomic per name: two threads or processes saving the same name at once get
/// different files, and an existing file is never opened.
pub fn create_unique(dir: &Path, name: &str) -> io::Result<(PathBuf, File)> {
    let name = naming::sanitize_file_name(name);
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && extension.chars().all(|c| c.is_ascii_alphanumeric()) => (stem, Some(extension)),
        _ => (name.as_str(), None),
    };
    for n in 1..=MAX_SUFFIX {
        let candidate = match (n, extension) {
            (1, _) => dir.join(&name),
            (_, Some(extension)) => dir.join(format!("{stem} ({n}).{extension}")),
            (_, None) => dir.join(format!("{stem} ({n})")),
        };
        match OpenOptions::new().write(true).create_new(true).open(&candidate) {
            Ok(file) => return Ok((candidate, file)),
            // Windows answers "access denied" when a folder has the name.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists || candidate.exists() => continue,
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{MAX_SUFFIX} files named like {name} exist already")))
}

/// Writes one new file named like `name` into `dir` (see [`create_unique`]) and returns its
/// path. A source that cannot be read leaves nothing behind; a half-written file is removed.
pub fn save_file(dir: &Path, name: &str, source: SaveSource<'_>) -> Result<PathBuf, SaveError> {
    // Open the source first: a missing one must not leave an empty file (or use up a number).
    let mut opened = match source {
        SaveSource::File(path) => {
            Opened::File(File::open(path).map_err(|error| SaveError { message: format!("{}: {error}", path.display()), fatal: false })?)
        }
        SaveSource::Bytes(bytes) => Opened::Bytes(bytes),
    };
    let (path, mut file) = create_unique(dir, name).map_err(|error| SaveError {
        message: format!("couldn't create a file in {}: {error}", dir.display()),
        fatal: error.kind() != io::ErrorKind::AlreadyExists,
    })?;
    let written = match &mut opened {
        Opened::File(reader) => io::copy(reader, &mut file).map(drop),
        Opened::Bytes(bytes) => file.write_all(bytes),
    }
    // Flushed to disk, so a USB stick pulled right after "Saved" holds whole files.
    .and_then(|()| file.sync_all());
    drop(file);
    match written {
        Ok(()) => Ok(path),
        Err(error) => {
            files::remove(&path);
            let fatal = matches!(error.kind(), io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded | io::ErrorKind::ReadOnlyFilesystem);
            Err(SaveError { message: format!("{}: {error}", path.display()), fatal })
        }
    }
}

/// The template values of a library entry: its prompt (its title when it has none), model,
/// seed, size, local creation date and time, id, file stem and tool.
pub fn name_fields(image: &LibraryImage) -> NameFields {
    let (date, time) = local_date_time(image.created_at);
    let file = image.file.rsplit(['/', '\\']).next().unwrap_or_default();
    let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
    NameFields {
        prompt: if image.prompt.trim().is_empty() { image.title.clone() } else { image.prompt.clone() },
        model: image.model_title.clone(),
        seed: image.seed,
        width: image.width,
        height: image.height,
        date,
        time,
        id: image.id.to_string(),
        name: stem.to_owned(),
        tool: naming::tool_name(image.kind).to_owned(),
    }
}

/// `("2026-12-02", "153012")` for Unix milliseconds, in local time; empty for an impossible time.
pub fn local_date_time(millis: i64) -> (String, String) {
    match chrono::DateTime::from_timestamp_millis(millis) {
        Some(time) => {
            let local = time.with_timezone(&chrono::Local);
            (local.format("%Y-%m-%d").to_string(), local.format("%H%M%S").to_string())
        }
        None => (String::new(), String::new()),
    }
}

impl Library {
    /// Copies the files of `ids` into `folder` (created if needed), named by `template` (see
    /// `superimage_core::naming`), `{n}` counting in the order given. Never overwrites a file.
    /// Ids that are not in the library and files that cannot be read are reported and skipped;
    /// a folder that fails (read-only, full) stops the rest. Checks `cancel` before each file.
    pub fn save_to(&self, ids: &[ImageId], folder: &Path, template: &str, cancel: &AtomicBool) -> Result<SaveReport, LibraryError> {
        files::create_dir(folder)?;
        let images = self.get_many(ids)?;
        let mut report = SaveReport::default();
        for id in ids.iter().filter(|id| !images.iter().any(|image| image.id == **id)) {
            report.errors.push(format!("#{id}: not in the library"));
        }
        let total = images.len();
        for (index, image) in images.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            let extension = files::extension_of(&image.file).unwrap_or_default();
            let name = naming::file_name(template, &name_fields(image), index + 1, total, &extension);
            match save_file(folder, &name, SaveSource::File(&self.file_path(image))) {
                Ok(path) => report.written.push(path),
                Err(error) => {
                    report.errors.push(format!("#{}: {}", image.id, error.message));
                    if error.fatal {
                        let left = total - index - 1;
                        if left > 0 {
                            report.errors.push(format!("{left} more not saved"));
                        }
                        break;
                    }
                }
            }
        }
        Ok(report)
    }
}
