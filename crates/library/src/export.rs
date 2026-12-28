//! Exports: a ZIP of files with JSON sidecars, and a PNG contact sheet.

use std::collections::HashSet;
use std::io::{Seek, Write};

use image::{DynamicImage, RgbImage};
use serde_json::json;
use superimage_core::draft::without_folders;
use superimage_core::{ImageId, LibraryImage, now_millis};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::{Library, LibraryError, MAX_IMAGE_SIDE, files, pictures};

/// Background of the contact sheet (#121316).
const SHEET_BACKGROUND: [u8; 3] = [0x12, 0x13, 0x16];
/// Space between the cells of the contact sheet and around them, in pixels.
const SHEET_GAP: u32 = 8;
/// Smallest cell worth drawing; a sheet that would need smaller cells is refused.
const MIN_CELL: u32 = 16;
/// Largest contact sheet in pixels (≈ 400 MB of RGB while it is drawn).
const MAX_SHEET_PIXELS: u64 = 128 * 1024 * 1024;
/// Longest name part (after the id) of an exported file.
const MAX_NAME_CHARS: usize = 48;
/// Extensions of files that are already compressed: stored as they are, not deflated again.
const COMPRESSED: [&str; 7] = ["png", "jpg", "jpeg", "webp", "gif", "mp4", "webm"];

fn zip_error(error: impl std::fmt::Display) -> LibraryError {
    LibraryError::Io { path: "the ZIP file".to_owned(), message: error.to_string() }
}

/// A file-name-safe version of the entry's title (or the start of its prompt): letters and
/// digits of any script, everything else folded into single dashes.
fn export_name(image: &LibraryImage) -> String {
    let mut name = String::new();
    for c in image.display_name().chars() {
        if c.is_alphanumeric() {
            name.push(c);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
        if name.chars().count() >= MAX_NAME_CHARS {
            break;
        }
    }
    let name = name.trim_end_matches('-');
    if name.is_empty() { image.id.to_string() } else { format!("{}-{name}", image.id) }
}

/// The ids once each, in their first order (a ZIP cannot hold one name twice).
fn unique(ids: &[ImageId]) -> Vec<ImageId> {
    let mut seen = HashSet::new();
    ids.iter().copied().filter(|id| seen.insert(*id)).collect()
}

impl Library {
    /// The records of `ids`, in order; an id that does not exist is an error, so an export never
    /// silently leaves something out.
    fn existing(&self, ids: &[ImageId]) -> Result<Vec<LibraryImage>, LibraryError> {
        let images = self.get_many(ids)?;
        let found: HashSet<ImageId> = images.iter().map(|image| image.id).collect();
        if let Some(missing) = ids.iter().find(|id| !found.contains(id)) {
            return Err(LibraryError::NotFound(missing.0));
        }
        Ok(images)
    }

    /// Writes a ZIP with the files of `ids` (`<id>-<name>.<ext>`), a JSON sidecar per file
    /// (`<id>-<name>.json`, the full record) and an `index.json` listing them. Returns how many
    /// files it holds.
    pub fn export_zip<W: Write + Seek>(&self, ids: &[ImageId], out: W) -> Result<usize, LibraryError> {
        let images = self.existing(&unique(ids))?;
        let mut zip = ZipWriter::new(out).set_auto_large_file();
        let deflated = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).compression_level(Some(6));
        // Stored entries only accept "no level"; keeping Some(6) makes start_file fail.
        let stored = deflated.compression_method(CompressionMethod::Stored).compression_level(None);
        let mut index = Vec::with_capacity(images.len());
        for image in &images {
            let base = export_name(image);
            let extension = files::extension_of(&image.file).unwrap_or_else(|| "bin".to_owned());
            let file_name = format!("{base}.{extension}");
            let sidecar_name = format!("{base}.json");

            let path = self.file_path(image);
            let mut source = std::fs::File::open(&path).map_err(|error| files::io_error(&path, &error))?;
            zip.start_file(file_name.as_str(), if COMPRESSED.contains(&extension.as_str()) { stored } else { deflated }).map_err(zip_error)?;
            // Streamed: a large video is never held in memory as a whole.
            std::io::copy(&mut source, &mut zip).map_err(|error| files::io_error(&path, &error))?;

            let image = LibraryImage { params: without_folders(image.params.clone()), ..image.clone() };
            let sidecar = serde_json::to_vec_pretty(&image).map_err(zip_error)?;
            zip.start_file(sidecar_name.as_str(), deflated).map_err(zip_error)?;
            zip.write_all(&sidecar).map_err(zip_error)?;
            index.push(json!({ "id": image.id, "file": file_name, "sidecar": sidecar_name, "image": image }));
        }
        let index = json!({ "exportedAt": now_millis(), "count": images.len(), "images": index });
        zip.start_file("index.json", deflated).map_err(zip_error)?;
        zip.write_all(&serde_json::to_vec_pretty(&index).map_err(zip_error)?).map_err(zip_error)?;
        // finish() writes the directory; flushing hands buffered bytes to the file and reports
        // a full disk here instead of losing the error in a drop.
        zip.finish().map_err(zip_error)?.flush().map_err(zip_error)?;
        Ok(images.len())
    }

    /// A PNG contact sheet: the images in a grid of `columns`, each fitted into a `cell`×`cell`
    /// square on a dark background with 8 px gaps; no text. A sheet that would be too large has
    /// its cells made smaller.
    pub fn contact_sheet(&self, ids: &[ImageId], columns: u32, cell: u32) -> Result<Vec<u8>, LibraryError> {
        let images: Vec<Option<LibraryImage>> = self.existing(ids)?.into_iter().map(Some).collect();
        self.sheet(&images, columns, cell)
    }

    /// A contact sheet laid out cell by cell, row by row: `None` leaves its cell empty, so a
    /// comparison grid with a failed or deleted picture keeps its columns.
    pub fn contact_sheet_cells(&self, cells: &[Option<ImageId>], columns: u32, cell: u32) -> Result<Vec<u8>, LibraryError> {
        let present: Vec<ImageId> = cells.iter().flatten().copied().collect();
        let found: std::collections::HashMap<ImageId, LibraryImage> = self.existing(&present)?.into_iter().map(|image| (image.id, image)).collect();
        let cells: Vec<Option<LibraryImage>> = cells.iter().map(|id| id.and_then(|id| found.get(&id).cloned())).collect();
        self.sheet(&cells, columns, cell)
    }

    fn sheet(&self, images: &[Option<LibraryImage>], columns: u32, cell: u32) -> Result<Vec<u8>, LibraryError> {
        let count = u32::try_from(images.len()).unwrap_or(u32::MAX);
        if images.iter().all(Option::is_none) {
            return Err(LibraryError::BadImage("no images were chosen for the contact sheet".to_owned()));
        }
        let columns = columns.clamp(1, count);
        let rows = count.div_ceil(columns);
        let cell = fit_cell_size(columns, rows, cell)
            .ok_or_else(|| LibraryError::BadImage(format!("{count} images do not fit on one contact sheet; choose fewer or more columns")))?;
        let width = columns * cell + (columns + 1) * SHEET_GAP;
        let height = rows * cell + (rows + 1) * SHEET_GAP;

        let mut sheet = RgbImage::from_pixel(width, height, image::Rgb(SHEET_BACKGROUND));
        for (index, image) in (0u32..).zip(images) {
            let Some(image) = image else { continue };
            let fitted = pictures::fit_cell(&self.picture(image)?, cell);
            let tile = pictures::flatten(&fitted, |_, _| SHEET_BACKGROUND);
            let (column, row) = (index % columns, index / columns);
            // Centred in its cell.
            let x = SHEET_GAP + column * (cell + SHEET_GAP) + (cell - tile.width().min(cell)) / 2;
            let y = SHEET_GAP + row * (cell + SHEET_GAP) + (cell - tile.height().min(cell)) / 2;
            image::imageops::replace(&mut sheet, &tile, i64::from(x), i64::from(y));
        }
        pictures::png(&DynamicImage::ImageRgb8(sheet))
    }
}

/// The cell size to use: the one asked for, made smaller if the sheet would exceed the largest
/// image side or the pixel budget; `None` when even the smallest cell does not fit.
fn fit_cell_size(columns: u32, rows: u32, wanted: u32) -> Option<u32> {
    let side = |cells: u32, cell: u32| u64::from(cells) * u64::from(cell) + u64::from(cells + 1) * u64::from(SHEET_GAP);
    let mut cell = wanted.max(MIN_CELL);
    let largest = |cells: u32| (u64::from(MAX_IMAGE_SIDE).saturating_sub(u64::from(cells + 1) * u64::from(SHEET_GAP))) / u64::from(cells);
    cell = cell.min(u32::try_from(largest(columns).min(largest(rows))).unwrap_or(0));
    while cell >= MIN_CELL && side(columns, cell) * side(rows, cell) > MAX_SHEET_PIXELS {
        cell -= cell.div_ceil(16).max(1);
    }
    (cell >= MIN_CELL).then_some(cell)
}
