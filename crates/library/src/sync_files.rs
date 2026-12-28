//! Library support for cloud sync: sending files to the recycle bin (never deleting them for
//! good) and recording which cloud folder an entry is in.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use rusqlite::params;
use superimage_core::{ImageId, RemoteId};

use crate::{Library, LibraryError, files};

/// What entries removed with [`Library::remove_for_recycling`] leave behind on disk.
#[derive(Clone, Debug, Default)]
pub struct Leftovers {
    /// The pictures and videos, for the recycle bin.
    pub files: Vec<PathBuf>,
    /// Their thumbnails, deleted.
    pub thumbs: Vec<PathBuf>,
}

impl Library {
    /// Sends "recycled" files to `dir` instead of the system's recycle bin. For tests, which
    /// must not fill the recycle bin of the person running them; `None` restores the default.
    pub fn set_recycle_dir(&self, dir: Option<PathBuf>) {
        *self.recycle_dir.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = dir;
    }

    /// Removes entries at once and returns their files, for [`Library::recycle_leftovers`] on a
    /// background thread: the grid updates immediately, and the system's recycle bin (slow on
    /// Windows) does not hold up the window.
    pub fn remove_for_recycling(&self, ids: &[ImageId]) -> Result<(usize, Leftovers), LibraryError> {
        let images = self.get_many(ids)?;
        let mut leftovers = Leftovers::default();
        for image in &images {
            leftovers.files.push(self.file_path(image));
            let thumb = if image.thumb.is_empty() { files::thumb_name_for(image.id.0) } else { image.thumb.clone() };
            leftovers.thumbs.push(files::resolve(&self.root, &thumb));
        }
        let removed = self.delete(ids, false)?;
        Ok((removed, leftovers))
    }

    /// Sends the pictures of [`Library::remove_for_recycling`] to the recycle bin and deletes
    /// their thumbnails (made again from a file). One line per picture that could not go there:
    /// it stays where it is, so nothing is lost.
    pub fn recycle_leftovers(&self, leftovers: &Leftovers) -> Vec<String> {
        let errors = self.recycle(&leftovers.files).into_iter().filter_map(Result::err).collect();
        for thumb in &leftovers.thumbs {
            files::remove(thumb);
        }
        errors
    }

    /// Moves files to the recycle bin (Windows), the Trash (macOS) or the desktop's trash folder
    /// (Linux). One result per path; a file that is already gone counts as done.
    pub fn recycle(&self, paths: &[PathBuf]) -> Vec<Result<(), String>> {
        let override_dir = self.recycle_dir.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        paths
            .iter()
            .map(|path| {
                if !path.exists() {
                    return Ok(());
                }
                match &override_dir {
                    Some(dir) => move_into(path, dir).map_err(|error| format!("{}: {error}", path.display())),
                    None => trash::delete(path).map_err(|error| format!("{}: {error}", path.display())),
                }
            })
            .collect()
    }

    /// Removes entries and sends their files to the recycle bin (thumbnails are deleted: they
    /// are made again from the file). An entry whose file could not be recycled stays in the
    /// library. Returns the ids removed and one line per failure.
    pub fn recycle_images(&self, ids: &[ImageId]) -> Result<(Vec<ImageId>, Vec<String>), LibraryError> {
        let images = self.get_many(ids)?;
        let mut removed = Vec::new();
        let mut errors = Vec::new();
        for image in images {
            match self.recycle(&[self.file_path(&image)]).pop().unwrap_or(Ok(())) {
                Ok(()) => {
                    // The file is in the recycle bin: only the row and the thumbnail are left.
                    self.delete(&[image.id], false)?;
                    let thumb = if image.thumb.is_empty() { files::thumb_name_for(image.id.0) } else { image.thumb.clone() };
                    files::remove(&files::resolve(&self.root, &thumb));
                    removed.push(image.id);
                }
                Err(error) => errors.push(format!("#{}: {error}", image.id)),
            }
        }
        Ok((removed, errors))
    }

    /// Records the cloud folder an entry is in (`None`: outside folders), after the picture
    /// moved on Supermachine.
    pub fn set_folder(&self, id: ImageId, folder: Option<&RemoteId>) -> Result<(), LibraryError> {
        let folder = folder.filter(|folder| !folder.is_empty()).map(|folder| folder.0.clone());
        let changed = self.lock().execute("UPDATE images SET folder_id = ?1 WHERE id = ?2", params![folder, id.0])?;
        if changed == 0 { Err(LibraryError::NotFound(id.0)) } else { Ok(()) }
    }
}

/// Moves `path` into `dir` under its own name, or `name (2)` … when that is taken.
fn move_into(path: &Path, dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "file".to_owned());
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem.to_owned(), Some(extension.to_owned())),
        _ => (name.clone(), None),
    };
    for n in 1..=9_999u32 {
        let candidate = match (n, &extension) {
            (1, _) => dir.join(&name),
            (_, Some(extension)) => dir.join(format!("{stem} ({n}).{extension}")),
            (_, None) => dir.join(format!("{stem} ({n})")),
        };
        if candidate.exists() {
            continue;
        }
        return match crate::files::rename(path, &candidate) {
            Ok(()) => Ok(()),
            // Another drive: copy, then remove the original.
            Err(_) => fs::copy(path, &candidate).and_then(|_| fs::remove_file(path)),
        };
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "too many files with this name"))
}
