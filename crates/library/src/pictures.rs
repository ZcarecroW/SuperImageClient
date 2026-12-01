//! Decoding untrusted image bytes, thumbnails, JPEG/PNG encoding, the video placeholder, contact
//! sheet composition, and the `parameters` text other image tools read.

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::imageops::FilterType;
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageError, ImageFormat, ImageReader, Limits, RgbImage};
use serde_json::Value;
use superimage_core::LibraryImage;

use crate::{LibraryError, MAX_FILE_BYTES, MAX_IMAGE_SIDE, Rgba};

/// Most memory one decode may take: a 16384² RGBA8 image, the largest the side limit allows.
const MAX_DECODE_BYTES: u64 = 1024 * 1024 * 1024;
/// JPEG quality of thumbnails: small files, no visible blocks at thumbnail size.
pub(crate) const THUMBNAIL_QUALITY: u8 = 82;
/// The two greys of the checkerboard that shows transparency in thumbnails (JPEG has no alpha).
const CHECKER_DARK: [u8; 3] = [0x2A, 0x2C, 0x31];
const CHECKER_LIGHT: [u8; 3] = [0x3A, 0x3D, 0x43];
/// Size of one checkerboard square, in thumbnail pixels.
const CHECKER_SQUARE: u32 = 8;
/// The colour of the video placeholder thumbnail.
const PLACEHOLDER: [u8; 3] = [0x24, 0x26, 0x2B];

fn bad(message: impl Into<String>) -> LibraryError {
    LibraryError::BadImage(message.into())
}

fn describe(error: &ImageError) -> String {
    match error {
        ImageError::Limits(_) => format!("the image is larger than {MAX_IMAGE_SIDE} pixels per side or needs too much memory"),
        ImageError::Unsupported(_) => "only PNG, JPEG and WebP images are supported".to_owned(),
        other => format!("the image data is damaged or incomplete ({other})"),
    }
}

/// Decodes PNG, JPEG or WebP bytes from anywhere (downloads, files people drop) with hard limits
/// on file size, pixel size and memory, and turns the picture upright when a photo's EXIF says
/// it was taken rotated. The format comes from the bytes, never from a file name.
pub(crate) fn decode(bytes: &[u8]) -> Result<DynamicImage, LibraryError> {
    if bytes.is_empty() {
        return Err(bad("the file is empty"));
    }
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES {
        return Err(bad(format!("the file is larger than the {} MB limit", MAX_FILE_BYTES / (1024 * 1024))));
    }
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|error| bad(error.to_string()))?;
    match reader.format() {
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP) => {}
        Some(ImageFormat::Gif) => return Err(bad("GIF images are not supported (only PNG, JPEG and WebP)")),
        _ => return Err(bad("the data is not a PNG, JPEG or WebP image")),
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits.clone());
    // `into_decoder` checks the dimensions; the pixel buffer is checked against the memory limit
    // here, before it is allocated (what `ImageReader::decode` does, which we cannot use because
    // it gives no access to the orientation).
    let mut decoder = reader.into_decoder().map_err(|error| bad(describe(&error)))?;
    limits.reserve(decoder.total_bytes()).map_err(|error| bad(describe(&error)))?;
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut picture = DynamicImage::from_decoder(decoder).map_err(|error| bad(describe(&error)))?;
    picture.apply_orientation(orientation);
    Ok(picture)
}

/// Scales down (never up) so the longest side is at most `max_side`; 0 keeps the size. Triangle
/// filtering: smoother than the box filter for previews people look at closely.
pub(crate) fn fit_within(picture: DynamicImage, max_side: u32) -> DynamicImage {
    if max_side == 0 || (picture.width() <= max_side && picture.height() <= max_side) {
        return picture;
    }
    picture.resize(max_side, max_side, FilterType::Triangle)
}

pub(crate) fn to_rgba(picture: DynamicImage) -> Rgba {
    let rgba = picture.into_rgba8();
    Rgba { width: rgba.width(), height: rgba.height(), pixels: rgba.into_raw() }
}

/// Composites the picture over a background (JPEG and the contact sheet have no alpha).
pub(crate) fn flatten(picture: &DynamicImage, background: impl Fn(u32, u32) -> [u8; 3]) -> RgbImage {
    if !picture.color().has_alpha() {
        return picture.to_rgb8();
    }
    let rgba = picture.to_rgba8();
    RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let [r, g, b, a] = rgba.get_pixel(x, y).0;
        let under = background(x, y);
        let alpha = u16::from(a);
        let mix = |top: u8, bottom: u8| ((u16::from(top) * alpha + u16::from(bottom) * (255 - alpha) + 127) / 255) as u8;
        image::Rgb([mix(r, under[0]), mix(g, under[1]), mix(b, under[2])])
    })
}

pub(crate) fn jpeg(rgb: &RgbImage, quality: u8) -> Result<Vec<u8>, LibraryError> {
    let mut out = Vec::new();
    rgb.write_with_encoder(JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100)))
        .map_err(|error| bad(format!("couldn't encode a JPEG: {error}")))?;
    Ok(out)
}

pub(crate) fn png(picture: &DynamicImage) -> Result<Vec<u8>, LibraryError> {
    let mut out = Vec::new();
    picture.write_with_encoder(PngEncoder::new(&mut out)).map_err(|error| bad(format!("couldn't encode a PNG: {error}")))?;
    Ok(out)
}

/// A JPEG thumbnail whose longest side is `size`, never enlarged. `thumbnail` (box averaging) is
/// the fastest good-looking downscale; transparency shows as a checkerboard.
pub(crate) fn thumbnail_jpeg(picture: &DynamicImage, size: u32) -> Result<Vec<u8>, LibraryError> {
    let small;
    let picture = if picture.width() > size || picture.height() > size {
        small = picture.thumbnail(size, size);
        &small
    } else {
        picture
    };
    let checker = |x: u32, y: u32| if (x / CHECKER_SQUARE + y / CHECKER_SQUARE).is_multiple_of(2) { CHECKER_DARK } else { CHECKER_LIGHT };
    jpeg(&flatten(picture, checker), THUMBNAIL_QUALITY)
}

/// The thumbnail of a video without a still: a plain dark 16:9 frame.
pub(crate) fn placeholder_jpeg(size: u32) -> Result<Vec<u8>, LibraryError> {
    let height = (size * 9 / 16).max(1);
    jpeg(&RgbImage::from_pixel(size.max(1), height, image::Rgb(PLACEHOLDER)), THUMBNAIL_QUALITY)
}

/// Fits a picture into a `cell`×`cell` square (enlarging small ones, so the grid looks even).
pub(crate) fn fit_cell(picture: &DynamicImage, cell: u32) -> DynamicImage {
    if picture.width() > cell || picture.height() > cell { picture.thumbnail(cell, cell) } else { picture.resize(cell, cell, FilterType::Triangle) }
}

/// A number or text from the parameters, as written in the `parameters` line.
fn param_text(params: &Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| match params.get(key)? {
        Value::Number(number) => Some(number.to_string()),
        Value::String(text) if !text.trim().is_empty() => Some(text.trim().to_owned()),
        _ => None,
    })
}

/// A value in the `parameters` line; quoted the way other tools do when it contains the line's
/// separators, so readers that split on ", " and ": " still parse it.
fn field_value(value: &str) -> String {
    if value.contains([',', ':', '"', '\n']) { serde_json::to_string(value).unwrap_or_default() } else { value.to_owned() }
}

/// The `parameters` text other image tools write and read:
///
/// ```text
/// prompt
/// Negative prompt: …
/// Steps: 20, Sampler: Euler a, CFG scale: 7, Seed: 42, Size: 512x768, Model: …
/// ```
pub(crate) fn parameters_text(record: &LibraryImage) -> String {
    let mut text = record.prompt.trim().to_owned();
    if !record.negative_prompt.trim().is_empty() {
        text.push_str("\nNegative prompt: ");
        text.push_str(record.negative_prompt.trim());
    }
    let params = &record.params;
    let mut fields: Vec<(&str, String)> = Vec::new();
    if let Some(steps) = param_text(params, &["steps"]) {
        fields.push(("Steps", steps));
    }
    if let Some(sampler) = param_text(params, &["sampler"]) {
        fields.push(("Sampler", sampler));
    }
    if let Some(guidance) = param_text(params, &["guidance", "cfgScale", "cfg_scale"]) {
        fields.push(("CFG scale", guidance));
    }
    if let Some(seed) = record.seed.map(|seed| seed.to_string()).or_else(|| param_text(params, &["seed"])) {
        fields.push(("Seed", seed));
    }
    fields.push(("Size", format!("{}x{}", record.width, record.height)));
    let model = if record.model_title.trim().is_empty() {
        record.model_id.as_ref().map(|id| id.to_string())
    } else {
        Some(record.model_title.trim().to_owned())
    };
    if let Some(model) = model.filter(|model| !model.is_empty()) {
        fields.push(("Model", model));
    }
    if let Some(style) = param_text(params, &["style"]) {
        fields.push(("Style", style));
    }
    let line: Vec<String> = fields.iter().map(|(key, value)| format!("{key}: {}", field_value(value))).collect();
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&line.join(", "));
    // A NUL would end a PNG text chunk early.
    text.replace('\0', "")
}
