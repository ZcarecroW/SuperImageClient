//! Adding files to the library and reading them back (bytes, thumbnails, pixels).

use std::borrow::Cow;
use std::path::Path;

use superimage_core::draft::without_folders;
use superimage_core::png_text;
use superimage_core::{ImageId, LibraryImage, MediaKind, now_millis};

use crate::{AddOptions, Library, LibraryError, MAX_FILE_BYTES, Rgba, db, files, pictures, sniff_extension};

/// The PNG text keywords written by [`Library::add`].
const PARAMETERS_KEYWORD: &str = "parameters";
const SUPERIMAGE_KEYWORD: &str = "superimage";

/// The PNG with `parameters` and `superimage` text chunks. Only chunks are spliced in, the pixel
/// data is copied as is. Metadata is a bonus: if it cannot be written the image is still stored.
fn with_metadata<'a>(png: &'a [u8], record: &LibraryImage) -> Cow<'a, [u8]> {
    let parameters = pictures::parameters_text(record);
    let mut out = match png_text::add_text(png, PARAMETERS_KEYWORD, &parameters) {
        Ok(out) => out,
        Err(error) => {
            log::warn!("couldn't write the parameters into the PNG: {error}");
            return Cow::Borrowed(png);
        }
    };
    if !record.params.is_null() {
        let json = serde_json::to_string(&without_folders(record.params.clone())).unwrap_or_default().replace('\0', "");
        match png_text::add_text(&out, SUPERIMAGE_KEYWORD, &json) {
            Ok(both) => out = both,
            Err(error) => log::warn!("couldn't write the settings JSON into the PNG: {error}"),
        }
    }
    Cow::Owned(out)
}

impl Library {
    /// Stores `bytes` as a new entry: validates/decodes, writes `images/YYYY/MM/<name>.<ext>`,
    /// makes a JPEG thumbnail, embeds metadata if asked, and inserts `record` (its `id`, `file`,
    /// `thumb`, `width`, `height` and `created_at` (if 0) are filled in). Returns the stored record.
    pub fn add(&self, bytes: &[u8], record: LibraryImage, options: &AddOptions) -> Result<LibraryImage, LibraryError> {
        // Decoding validates the bytes and gives the real size (the API may report 0×0).
        let picture = pictures::decode(bytes)?;
        let extension = sniff_extension(bytes)
            .map(str::to_owned)
            .or_else(|| options.extension_hint.as_deref().and_then(files::clean_extension))
            .unwrap_or_else(|| "png".to_owned());
        let mut record = record;
        record.width = picture.width();
        record.height = picture.height();
        if record.created_at == 0 {
            record.created_at = now_millis();
        }
        let thumbnail = pictures::thumbnail_jpeg(&picture, self.thumbnail_size())?;
        drop(picture);
        let bytes = if options.embed_metadata && extension == "png" { with_metadata(bytes, &record) } else { Cow::Borrowed(bytes) };
        self.store(&bytes, &extension, &thumbnail, record)
    }

    /// Stores a video file and, if given, a still for its thumbnail.
    pub fn add_video(&self, video: &[u8], extension: &str, still: Option<&[u8]>, record: LibraryImage) -> Result<LibraryImage, LibraryError> {
        if video.is_empty() {
            return Err(LibraryError::BadImage("the video file is empty".to_owned()));
        }
        if u64::try_from(video.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES {
            return Err(LibraryError::BadImage(format!("the video is larger than the {} MB limit", MAX_FILE_BYTES / (1024 * 1024))));
        }
        let extension = sniff_extension(video).map(str::to_owned).or_else(|| files::clean_extension(extension)).unwrap_or_else(|| "mp4".to_owned());
        let mut record = LibraryImage { kind: MediaKind::Video, ..record };
        if record.created_at == 0 {
            record.created_at = now_millis();
        }
        // The still only makes the thumbnail; a broken one is not a reason to lose the video.
        let still = still.map(pictures::decode).transpose().unwrap_or_else(|error| {
            log::warn!("the video's still image is unusable, using a placeholder: {error}");
            None
        });
        let thumbnail = match &still {
            Some(picture) => {
                record.width = picture.width();
                record.height = picture.height();
                pictures::thumbnail_jpeg(picture, self.thumbnail_size())?
            }
            None => pictures::placeholder_jpeg(self.thumbnail_size())?,
        };
        drop(still);
        self.store(video, &extension, &thumbnail, record)
    }

    /// Copies an image file from disk into the library.
    pub fn import_file(&self, path: &Path, record: LibraryImage) -> Result<LibraryImage, LibraryError> {
        let bytes = files::read_capped(path, MAX_FILE_BYTES)?;
        let hint = path.extension().and_then(|extension| files::clean_extension(&extension.to_string_lossy()));
        self.add(&bytes, LibraryImage { kind: MediaKind::Imported, ..record }, &AddOptions { embed_metadata: false, extension_hint: hint })
    }

    /// Writes the file and its thumbnail, then inserts the record. The files are written first
    /// and the database touched last (briefly), so other connections never see an entry whose
    /// file is still being written, and the write lock is not held during disk I/O. If the insert
    /// fails, the files are removed again.
    fn store(&self, bytes: &[u8], extension: &str, thumbnail: &[u8], mut record: LibraryImage) -> Result<LibraryImage, LibraryError> {
        let (file, thumb) = files::new_names(&self.root, record.created_at, extension);
        let file_path = files::resolve(&self.root, &file);
        let thumb_path = files::resolve(&self.root, &thumb);
        files::write_atomic(&file_path, bytes, true)?;
        if let Err(error) = files::write_atomic(&thumb_path, thumbnail, false) {
            files::remove(&file_path);
            return Err(error);
        }
        record.file = file;
        record.thumb = thumb;
        let stored = {
            let conn = self.lock();
            db::insert_image(&conn, &record).and_then(|id| db::get_image(&conn, ImageId(id)))
        }
        .and_then(|image| image.ok_or_else(|| LibraryError::Database("the new entry could not be read back".to_owned())));
        if stored.is_err() {
            files::remove(&file_path);
            files::remove(&thumb_path);
        }
        stored
    }

    /// The picture of an entry, decoded (a video's is its thumbnail).
    pub(crate) fn picture(&self, image: &LibraryImage) -> Result<image::DynamicImage, LibraryError> {
        if image.is_video() {
            let thumbnail = self.thumbnail_rgba(image)?;
            let buffer = image::RgbaImage::from_raw(thumbnail.width, thumbnail.height, thumbnail.pixels)
                .ok_or_else(|| LibraryError::BadImage("the thumbnail is damaged".to_owned()))?;
            return Ok(image::DynamicImage::ImageRgba8(buffer));
        }
        pictures::decode(&files::read_capped(&self.file_path(image), MAX_FILE_BYTES)?)
    }

    pub fn read_file(&self, id: ImageId) -> Result<Vec<u8>, LibraryError> {
        let image = self.get(id)?.ok_or(LibraryError::NotFound(id.0))?;
        files::read_capped(&self.file_path(&image), MAX_FILE_BYTES)
    }

    /// The thumbnail as RGBA (regenerated from the file if it is missing).
    pub fn thumbnail_rgba(&self, image: &LibraryImage) -> Result<Rgba, LibraryError> {
        let path = if image.thumb.is_empty() { files::resolve(&self.root, &files::thumb_name_for(image.id.0)) } else { self.thumb_path(image) };
        if let Ok(bytes) = files::read_capped(&path, MAX_FILE_BYTES)
            && let Ok(thumbnail) = crate::decode_rgba(&bytes, 0)
        {
            return Ok(thumbnail);
        }
        let jpeg = if image.is_video() {
            pictures::placeholder_jpeg(self.thumbnail_size())?
        } else {
            let bytes = files::read_capped(&self.file_path(image), MAX_FILE_BYTES)?;
            pictures::thumbnail_jpeg(&pictures::decode(&bytes)?, self.thumbnail_size())?
        };
        // Saving it again is only a speed-up for next time; showing it is what matters now.
        if let Err(error) = files::write_atomic(&path, &jpeg, false) {
            log::warn!("couldn't save the regenerated thumbnail: {error}");
        }
        crate::decode_rgba(&jpeg, 0)
    }

    /// The image file as RGBA, scaled down so its longest side is at most `max_side`. A video's
    /// picture is its thumbnail.
    pub fn image_rgba(&self, image: &LibraryImage, max_side: u32) -> Result<Rgba, LibraryError> {
        Ok(pictures::to_rgba(pictures::fit_within(self.picture(image)?, max_side)))
    }
}
