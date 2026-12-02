//! The operating-system side of the gallery's actions: files on the clipboard, "Open with…",
//! showing files in the file manager. The work is done by `superimage-platform`; this module is
//! the one place the gallery calls it.

use std::path::{Path, PathBuf};

/// Puts files on the clipboard so they paste into a folder.
pub fn copy_files(paths: &[PathBuf]) -> Result<(), String> {
    superimage_platform::copy_files(paths).map(|_| ())
}

/// Lets the user choose the program to open `path` with (falls back to the default program).
pub fn open_with_chooser(path: &Path) -> Result<(), String> {
    superimage_platform::open_with_chooser(path)
}

/// Shows files in the file manager, selected.
pub fn reveal(paths: &[PathBuf]) -> Result<(), String> {
    superimage_platform::reveal_files(paths)
}
