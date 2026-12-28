//! Adding files, reading them back, thumbnails, refusing bad input.

use image::{DynamicImage, ImageFormat, RgbImage};
use serde_json::json;
use superimage_core::png_text::read_texts;
use superimage_core::{LibraryImage, MediaKind, RemoteId};
use superimage_library::{AddOptions, LibraryError, decode_rgba, downscale_jpeg, encode_png};

use crate::{Fixture, encode, files_under, pixels, png, record};

#[test]
fn an_added_png_round_trips_with_its_real_size_and_readable_parameters() {
    let library = Fixture::fresh();
    let original = pixels(37, 23, 200);
    let bytes = crate::encode(DynamicImage::ImageRgba8(original.clone()), ImageFormat::Png);
    let params = json!({ "steps": 20, "guidance": 7.5, "sampler": "Euler a", "prompt": "a red fox in snow" });
    let incoming = LibraryImage {
        prompt: "a red fox in snow".into(),
        negative_prompt: "blurry".into(),
        model_id: Some(RemoteId::from("m1")),
        model_title: "Dream, v2".into(),
        params: params.clone(),
        // Above i64::MAX: must survive SQLite's signed integers.
        seed: Some(u64::MAX - 1),
        tags: vec!["  Golden   Hour ".into(), "golden hour".into()],
        rating: 9,
        ..LibraryImage::default()
    };

    let stored = library.add(&bytes, incoming, &AddOptions { embed_metadata: true, extension_hint: None }).unwrap();

    assert!(stored.id.0 > 0 && stored.created_at > 0);
    assert_eq!((stored.width, stored.height), (37, 23), "the size comes from the bytes, not the record");
    assert!(stored.file.starts_with("images/") && stored.file.ends_with(".png") && !stored.file.contains('\\'), "{}", stored.file);
    assert!(stored.thumb.starts_with(".superimage/thumbs/") && stored.thumb.ends_with(".jpg"), "{}", stored.thumb);
    assert_eq!(stored.seed, Some(u64::MAX - 1));
    assert_eq!(stored.tags, vec!["golden hour".to_owned()]);
    assert_eq!(stored.rating, 5);
    assert_eq!(library.get(stored.id).unwrap(), Some(stored.clone()));
    assert!(library.thumb_path(&stored).is_file());

    let file = library.read_file(stored.id).unwrap();
    let texts = read_texts(&file).unwrap();
    let parameters = &texts.iter().find(|(keyword, _)| keyword == "parameters").unwrap().1;
    assert!(parameters.starts_with("a red fox in snow\nNegative prompt: blurry\n"), "{parameters}");
    for part in ["Steps: 20", "Sampler: Euler a", "CFG scale: 7.5", "Seed: 18446744073709551614", "Size: 37x23", "Model: \"Dream, v2\""] {
        assert!(parameters.contains(part), "{part} missing in {parameters}");
    }
    let embedded = &texts.iter().find(|(keyword, _)| keyword == "superimage").unwrap().1;
    assert_eq!(serde_json::from_str::<serde_json::Value>(embedded).unwrap(), params);
    // Metadata is spliced in: the pixels are exactly the original ones.
    assert_eq!(decode_rgba(&file, 0).unwrap().pixels, original.into_raw());
}

#[test]
fn a_picture_that_leaves_the_app_does_not_name_the_folders_of_this_computer() {
    let library = Fixture::fresh();
    let from = |path: &str| json!({"from": "file", "value": path});
    let params = json!({
        "draft": {"img2img": {"image": from(r"C:\Users\ada\Pictures\start.png"), "strength": 0.5}, "seed": 7},
        "gemValues": {"frameImages": [from("/home/ada/end.png"), {"from": "library", "value": 3}]},
    });
    let record = LibraryImage { params: params.clone(), ..LibraryImage::default() };
    let stored = library.add(&png(8, 8, 200), record, &AddOptions { embed_metadata: true, extension_hint: None }).unwrap();
    assert_eq!(stored.params, params, "the library itself remembers the place: Remix needs it");

    let file = library.read_file(stored.id).unwrap();
    let embedded = read_texts(&file).unwrap().into_iter().find(|(keyword, _)| keyword == "superimage").unwrap().1;
    let mut zip = std::io::Cursor::new(Vec::new());
    library.export_zip(&[stored.id], &mut zip).unwrap();
    let mut archive = zip::ZipArchive::new(zip).unwrap();
    let mut exported = String::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index).unwrap();
        if entry.name().unwrap().ends_with(".json") {
            std::io::Read::read_to_string(&mut entry, &mut exported).unwrap();
        }
    }
    for text in [&embedded, &exported] {
        assert!(text.contains("start.png") && text.contains("end.png"), "the file's name stays: {text}");
        assert!(!text.contains("ada"), "its folders do not: {text}");
    }
}

#[test]
fn thumbnails_fit_the_configured_size_never_enlarge_and_come_back_when_deleted() {
    let library = Fixture::fresh();
    library.set_thumbnail_size(64);
    let wide = library.add(&png(300, 150, 10), record("wide"), &AddOptions::default()).unwrap();
    let small = library.add(&png(20, 10, 10), record("small"), &AddOptions::default()).unwrap();

    let thumbnail = library.thumbnail_rgba(&wide).unwrap();
    assert_eq!((thumbnail.width, thumbnail.height), (64, 32));
    let thumbnail = library.thumbnail_rgba(&small).unwrap();
    assert_eq!((thumbnail.width, thumbnail.height), (20, 10));

    std::fs::remove_file(library.thumb_path(&wide)).unwrap();
    let again = library.thumbnail_rgba(&wide).unwrap();
    assert_eq!((again.width, again.height), (64, 32));
    assert!(library.thumb_path(&wide).is_file(), "a regenerated thumbnail is saved again");

    let preview = library.image_rgba(&wide, 100).unwrap();
    assert_eq!((preview.width, preview.height), (100, 50));
    assert_eq!(preview.pixels.len(), 100 * 50 * 4);
}

#[test]
fn damaged_or_foreign_bytes_are_refused_and_leave_no_file_behind() {
    let library = Fixture::fresh();
    let good = png(64, 64, 90);
    let truncated = &good[..good.len() * 2 / 3];
    let mut broken_header = good.clone();
    broken_header[16..24].copy_from_slice(&[0xFF; 8]); // absurd width and height
    let gif = b"GIF89a\x01\x00\x01\x00\x00\x00\x00;".to_vec();

    for bytes in [truncated.to_vec(), broken_header, gif, b"hello, not an image".to_vec(), Vec::new()] {
        let result = library.add(&bytes, record("broken"), &AddOptions { embed_metadata: true, extension_hint: Some("png".into()) });
        assert!(matches!(result, Err(LibraryError::BadImage(_))), "{result:?}");
    }

    let stray: Vec<_> = files_under(library.dir.path()).into_iter().filter(|path| !path.to_string_lossy().contains("library.sqlite")).collect();
    assert!(stray.is_empty(), "files left behind: {stray:?}");
    assert_eq!(library.latest_id().unwrap(), None);
}

#[test]
fn videos_are_stored_as_is_with_a_still_or_a_placeholder_thumbnail() {
    let library = Fixture::fresh();
    let video = [&[0, 0, 0, 0x18][..], b"ftypmp42", &[7; 64]].concat();

    let with_still = library.add_video(&video, "bin", Some(&png(160, 90, 30)), record("a clip")).unwrap();
    assert_eq!(with_still.kind, MediaKind::Video);
    assert!(with_still.file.ends_with(".mp4"), "the bytes say mp4: {}", with_still.file);
    assert_eq!((with_still.width, with_still.height), (160, 90));
    assert_eq!(library.read_file(with_still.id).unwrap(), video);

    let unknown = [7u8; 40];
    let without = library.add_video(&unknown, ".WebM", Some(b"not a picture"), LibraryImage { width: 1, ..record("another") }).unwrap();
    assert!(without.file.ends_with(".webm"), "{}", without.file);
    let placeholder = library.thumbnail_rgba(&without).unwrap();
    assert_eq!(placeholder.width * 9, placeholder.height * 16, "16:9 placeholder");
}

#[test]
fn imported_files_are_copied_and_marked_imported() {
    let library = Fixture::fresh();
    let source = library.dir.path().join("outside.jpeg");
    std::fs::write(&source, encode(DynamicImage::ImageRgb8(RgbImage::from_pixel(30, 40, image::Rgb([10, 200, 30]))), ImageFormat::Jpeg)).unwrap();

    let imported = library.import_file(&source, record("")).unwrap();

    assert_eq!(imported.kind, MediaKind::Imported);
    assert!(imported.file.ends_with(".jpg"));
    assert_eq!((imported.width, imported.height), (30, 40));
    assert!(source.is_file(), "the original stays where it was");
    let missing = library.import_file(&library.dir.path().join("nope.png"), record(""));
    assert!(matches!(missing, Err(LibraryError::Io { .. })), "{missing:?}");
}

#[test]
fn free_functions_scale_flatten_and_check_their_input() {
    // Fully transparent: a JPEG for Claude must show it as white, not black.
    let clear = encode(DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(400, 200, image::Rgba([0, 0, 0, 0]))), ImageFormat::Png);
    let jpeg = downscale_jpeg(&clear, 100, 85).unwrap();
    let decoded = decode_rgba(&jpeg, 0).unwrap();
    assert_eq!((decoded.width, decoded.height), (100, 50));
    assert!(decoded.pixels.chunks(4).all(|pixel| pixel[0] > 240 && pixel[1] > 240 && pixel[2] > 240));

    let picture = decode_rgba(&png(50, 20, 1), 0).unwrap();
    let again = decode_rgba(&encode_png(&picture).unwrap(), 0).unwrap();
    assert_eq!(again, picture);
    let short = superimage_library::Rgba { width: 4, height: 4, pixels: vec![0; 10] };
    assert!(matches!(encode_png(&short), Err(LibraryError::BadImage(_))));
}
