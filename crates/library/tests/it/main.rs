//! Integration tests of the library: real files in a temporary folder and a real SQLite database.
//! Every test makes its own folder, and removes it when it ends (also when it fails).

mod disk_cache;
mod edits;
mod export;
mod saving;
mod search;
mod seen;
mod spending;
mod store;

use std::io::Cursor;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use image::{DynamicImage, ImageFormat, RgbaImage};
use superimage_core::LibraryImage;
use superimage_library::{AddOptions, Library};

/// A temporary folder, removed with everything in it when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn fresh() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let name = format!("superimage-library-it-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn database(&self) -> PathBuf {
        self.0.join(".superimage").join("library.sqlite")
    }

    pub fn open(&self) -> Library {
        Library::open(self.path(), &self.database()).unwrap()
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A library in a temporary folder. Fields drop in order: the database closes before the folder
/// is removed (Windows cannot remove open files).
pub struct Fixture {
    pub library: Library,
    pub dir: TempDir,
}

impl Fixture {
    pub fn fresh() -> Self {
        let dir = TempDir::fresh();
        Self { library: dir.open(), dir }
    }
}

impl Deref for Fixture {
    type Target = Library;
    fn deref(&self) -> &Library {
        &self.library
    }
}

pub fn encode(picture: DynamicImage, format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    picture.write_to(&mut out, format).unwrap();
    out.into_inner()
}

/// The pixels of a test picture: a gradient whose red channel is `shade`.
pub fn pixels(width: u32, height: u32, shade: u8) -> RgbaImage {
    RgbaImage::from_fn(width, height, |x, y| image::Rgba([shade, (x * 255 / width) as u8, (y * 255 / height) as u8, 255]))
}

pub fn png(width: u32, height: u32, shade: u8) -> Vec<u8> {
    encode(DynamicImage::ImageRgba8(pixels(width, height, shade)), ImageFormat::Png)
}

pub fn record(prompt: &str) -> LibraryImage {
    LibraryImage { prompt: prompt.to_owned(), ..LibraryImage::default() }
}

/// Adds a small PNG with this record.
pub fn add(library: &Library, record: LibraryImage) -> LibraryImage {
    library.add(&png(8, 6, 40), record, &AddOptions::default()).unwrap()
}

/// Every file below `dir` (none if it does not exist).
pub fn files_under(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() { pending.push(path) } else { found.push(path) }
        }
    }
    found
}
