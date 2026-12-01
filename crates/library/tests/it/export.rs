//! ZIP export, contact sheet, and two handles writing at once.

use std::io::{Cursor, Read};
use std::sync::Arc;

use image::{DynamicImage, ImageFormat, RgbaImage};
use superimage_core::library::SpendEvent;
use superimage_core::{ImageId, LibraryImage, LibraryQuery, RemoteId};
use superimage_library::{AddOptions, Library, LibraryError, decode_rgba};

use crate::{Fixture, TempDir, add, encode, png, record};

#[test]
fn a_zip_export_holds_the_files_their_sidecars_and_an_index() {
    let library = Fixture::fresh();
    let titled = add(&library, LibraryImage { title: "My: best/shot?".into(), ..record("ignored") });
    let prompted = add(&library, record("a lighthouse in fog"));

    let mut zip = Cursor::new(Vec::new());
    assert_eq!(library.export_zip(&[prompted.id, titled.id, prompted.id], &mut zip).unwrap(), 2);

    let mut archive = zip::ZipArchive::new(Cursor::new(zip.into_inner())).unwrap();
    let mut names: Vec<String> = archive.file_names().map(|name| name.unwrap().into_owned()).collect();
    names.sort();
    let first = format!("{}-My-best-shot", titled.id);
    let second = format!("{}-a-lighthouse-in-fog", prompted.id);
    let mut expected =
        vec![format!("{first}.png"), format!("{first}.json"), format!("{second}.png"), format!("{second}.json"), "index.json".to_owned()];
    expected.sort();
    assert_eq!(names, expected);

    let read = |archive: &mut zip::ZipArchive<Cursor<Vec<u8>>>, name: &str| {
        let mut bytes = Vec::new();
        archive.by_name(name).unwrap().read_to_end(&mut bytes).unwrap();
        bytes
    };
    assert_eq!(read(&mut archive, &format!("{first}.png")), library.read_file(titled.id).unwrap());
    let sidecar: LibraryImage = serde_json::from_slice(&read(&mut archive, &format!("{second}.json"))).unwrap();
    assert_eq!(sidecar, prompted);
    let index: serde_json::Value = serde_json::from_slice(&read(&mut archive, "index.json")).unwrap();
    assert_eq!(index["count"], 2);
    assert_eq!(index["images"][0]["file"], format!("{second}.png"), "the index keeps the order asked for");

    let missing = library.export_zip(&[titled.id, ImageId(999)], Cursor::new(Vec::new()));
    assert_eq!(missing, Err(LibraryError::NotFound(999)), "an export never leaves an image out silently");
}

#[test]
fn a_contact_sheet_fits_each_image_into_its_cell_on_a_dark_background() {
    let library = Fixture::fresh();
    let red = encode(DynamicImage::ImageRgba8(RgbaImage::from_pixel(100, 50, image::Rgba([250, 0, 0, 255]))), ImageFormat::Png);
    let tall = library.add(&red, record("wide red"), &AddOptions::default()).unwrap();
    let small = add(&library, record("small"));
    let third = add(&library, record("third"));

    let sheet = decode_rgba(&library.contact_sheet(&[tall.id, small.id, third.id], 2, 40).unwrap(), 0).unwrap();

    assert_eq!((sheet.width, sheet.height), (2 * 40 + 3 * 8, 2 * 40 + 3 * 8));
    let at = |x: u32, y: u32| {
        let start = ((y * sheet.width + x) * 4) as usize;
        [sheet.pixels[start], sheet.pixels[start + 1], sheet.pixels[start + 2]]
    };
    let background = [0x12, 0x13, 0x16];
    assert_eq!(at(2, 2), background, "the gap");
    assert_eq!(at(8 + 20, 8 + 20)[0], 250, "the middle of the first cell is the red image");
    assert_eq!(at(8 + 20, 8 + 2), background, "a 2:1 image is letterboxed in its square cell");
    assert_eq!(at(8 + 40 + 8 + 20, 8 + 40 + 8 + 20), background, "the fourth cell is empty");
    assert!(library.contact_sheet(&[], 2, 40).is_err());
}

#[test]
fn an_empty_cell_of_a_comparison_grid_keeps_the_pictures_after_it_in_their_columns() {
    let library = Fixture::fresh();
    let red = encode(DynamicImage::ImageRgba8(RgbaImage::from_pixel(40, 40, image::Rgba([250, 0, 0, 255]))), ImageFormat::Png);
    let first = library.add(&red, record("first"), &AddOptions::default()).unwrap();
    let last = library.add(&red, record("last"), &AddOptions::default()).unwrap();

    // Two columns, the second cell empty: "last" belongs in the second row, first column.
    let sheet = decode_rgba(&library.contact_sheet_cells(&[Some(first.id), None, Some(last.id)], 2, 40).unwrap(), 0).unwrap();
    assert_eq!((sheet.width, sheet.height), (2 * 40 + 3 * 8, 2 * 40 + 3 * 8));
    let at = |x: u32, y: u32| sheet.pixels[((y * sheet.width + x) * 4) as usize];
    assert_eq!(at(8 + 20, 8 + 20), 250, "the first cell");
    assert_eq!(at(8 + 40 + 8 + 20, 8 + 20), 0x12, "the empty cell stays empty");
    assert_eq!(at(8 + 20, 8 + 40 + 8 + 20), 250, "the last picture under the first, not beside it");
    assert!(library.contact_sheet_cells(&[None, None], 2, 40).is_err(), "nothing to show is an error");
}

#[test]
fn two_handles_on_one_database_write_at_the_same_time_without_busy_errors() {
    fn assert_shareable<T: Send + Sync>() {}
    assert_shareable::<Library>();

    let dir = TempDir::fresh();
    let first = Arc::new(dir.open());
    let second = Arc::new(dir.open());
    let picture = Arc::new(png(16, 16, 7));
    let workers: Vec<_> = [first.clone(), second.clone()]
        .into_iter()
        .enumerate()
        .map(|(worker, library)| {
            let picture = picture.clone();
            std::thread::spawn(move || -> Result<ImageId, LibraryError> {
                let mut last = ImageId(0);
                for round in 0..60 {
                    let event = SpendEvent {
                        at: 1_000 + round,
                        profile_id: format!("p{worker}"),
                        kind: "generate".into(),
                        credits: 1.0,
                        images: 1,
                        ..SpendEvent::default()
                    };
                    library.record_spend(&event)?;
                    library.touch_model(&RemoteId::from("shared"))?;
                    if round % 20 == 0 {
                        last = library.add(&picture, record(&format!("worker {worker} round {round}")), &AddOptions::default())?.id;
                        library.add_tags(&[last], &[format!("worker {worker}")])?;
                    }
                }
                Ok(last)
            })
        })
        .collect();
    for worker in workers {
        worker.join().unwrap().unwrap();
    }

    assert_eq!(first.spent_since(0, None).unwrap().credits, 120.0);
    assert_eq!(second.spent_since(0, Some("p0")).unwrap().credits, 60.0);
    assert_eq!(first.model_note(&RemoteId::from("shared")).unwrap().uses, 120, "no increment was lost");
    let all = second.search(&LibraryQuery { text: "worker".into(), ..LibraryQuery::default() }).unwrap();
    assert_eq!(all.total, 6, "each handle sees the other's entries");
    assert_eq!(first.all_tags().unwrap().len(), 2);
    drop((first, second));
}
