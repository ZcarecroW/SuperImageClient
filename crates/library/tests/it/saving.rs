//! Saving copies into a folder: names from the template, nothing ever overwritten.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

use superimage_core::naming::DEFAULT_TEMPLATE;
use superimage_core::{ImageId, LibraryImage};
use superimage_library::{SaveSource, create_unique, save_file};

use crate::{Fixture, TempDir, add, files_under, png, record};

fn not_cancelled() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn two_saves_into_the_same_folder_overwrite_nothing() {
    let library = Fixture::fresh();
    let out = TempDir::fresh();
    let ids: Vec<ImageId> = (0..3).map(|_| add(&library, record("a red fox in snow")).id).collect();

    let first = library.save_to(&ids, out.path(), DEFAULT_TEMPLATE, &not_cancelled()).unwrap();
    assert_eq!(first.written.len(), ids.len(), "{:?}", first.errors);
    let first_bytes: Vec<Vec<u8>> = first.written.iter().map(|path| std::fs::read(path).unwrap()).collect();
    // Something else writes into the folder between the two saves: it must survive too.
    let foreign = first.written[0].with_file_name("a red fox in snow_keep.png");
    std::fs::write(&foreign, b"not ours").unwrap();

    let second = library.save_to(&ids, out.path(), DEFAULT_TEMPLATE, &not_cancelled()).unwrap();
    assert_eq!(second.written.len(), ids.len(), "{:?}", second.errors);
    let first_set: HashSet<&PathBuf> = first.written.iter().collect();
    assert!(second.written.iter().all(|path| !first_set.contains(path)), "the second save picked new names");

    assert_eq!(files_under(out.path()).len(), 2 * ids.len() + 1, "every file is there");
    for (path, bytes) in first.written.iter().zip(&first_bytes) {
        assert_eq!(&std::fs::read(path).unwrap(), bytes, "{} was overwritten", path.display());
    }
    assert_eq!(std::fs::read(&foreign).unwrap(), b"not ours");
    for (path, id) in second.written.iter().zip(&ids) {
        assert_eq!(std::fs::read(path).unwrap(), library.read_file(*id).unwrap(), "a copy of the library file");
    }
}

#[test]
fn names_follow_the_template_and_count_within_one_save() {
    let library = Fixture::fresh();
    let out = TempDir::fresh();
    let fox = add(&library, LibraryImage { seed: Some(7), model_title: "Mock: Model".into(), ..record("fox") });
    let owl = add(&library, LibraryImage { seed: None, model_title: "Mock: Model".into(), ..record("owl") });

    let report = library.save_to(&[owl.id, fox.id], out.path(), "{prompt}-{model}-{seed}-{w}x{h}-{n}", &not_cancelled()).unwrap();
    let names: Vec<String> = report.written.iter().map(|path| path.file_name().unwrap().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["owl-Mock Model-8x6-001.png", "fox-Mock Model-7-8x6-002.png"], "in the order asked for; no seed, no dangling dash");
}

#[test]
fn missing_entries_and_files_are_reported_and_leave_nothing_behind() {
    let library = Fixture::fresh();
    let out = TempDir::fresh();
    let kept = add(&library, record("kept"));
    let lost = add(&library, record("lost"));
    std::fs::remove_file(library.file_path(&lost)).unwrap();

    let report = library.save_to(&[ImageId(999_999), lost.id, kept.id], out.path(), "{prompt}", &not_cancelled()).unwrap();
    assert_eq!(report.written.len(), 1);
    assert_eq!(report.errors.len(), 2, "{:?}", report.errors);
    assert_eq!(files_under(out.path()), report.written, "no empty file for the missing one");
}

#[test]
fn a_cancelled_save_writes_nothing_more() {
    let library = Fixture::fresh();
    let out = TempDir::fresh();
    let id = add(&library, record("fox")).id;
    let report = library.save_to(&[id], out.path(), DEFAULT_TEMPLATE, &AtomicBool::new(true)).unwrap();
    assert!(report.cancelled);
    assert!(files_under(out.path()).is_empty());
}

#[test]
fn a_folder_that_cannot_exist_is_an_error() {
    let library = Fixture::fresh();
    let out = TempDir::fresh();
    let blocker = out.path().join("a file");
    std::fs::write(&blocker, b"x").unwrap();
    let id = add(&library, record("fox")).id;
    assert!(library.save_to(&[id], &blocker.join("inside"), DEFAULT_TEMPLATE, &not_cancelled()).is_err());
}

#[test]
fn names_that_are_taken_get_a_number_and_odd_names_are_cleaned() {
    let out = TempDir::fresh();
    let first = save_file(out.path(), "same.png", SaveSource::Bytes(b"1")).unwrap();
    let second = save_file(out.path(), "SAME.png", SaveSource::Bytes(b"2")).unwrap();
    let third = save_file(out.path(), "same.png", SaveSource::Bytes(b"3")).unwrap();
    assert_ne!(first, second);
    assert_ne!(second, third);
    assert!(third.file_name().unwrap().to_string_lossy().ends_with(").png"), "{}", third.display());
    assert_eq!(std::fs::read(&first).unwrap(), b"1");

    let odd = save_file(out.path(), "con:<x>.PNG", SaveSource::Bytes(&png(2, 2, 9))).unwrap();
    assert_eq!(odd.parent(), Some(out.path()), "stays in the folder");
    assert!(odd.file_name().unwrap().to_string_lossy().ends_with(".png"));
    let escape = save_file(out.path(), "../escape.png", SaveSource::Bytes(b"x")).unwrap();
    assert_eq!(escape.parent(), Some(out.path()), "a path in the name never leaves the folder");

    let missing = save_file(out.path(), "gone.png", SaveSource::File(&out.path().join("nothing-here.png"))).unwrap_err();
    assert!(!missing.fatal, "one unreadable source does not stop a batch");
    assert!(!out.path().join("gone.png").exists());
}

#[test]
fn threads_saving_the_same_name_at_once_all_get_their_own_file() {
    let out = TempDir::fresh();
    let dir = out.path().to_path_buf();
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let dir = dir.clone();
            std::thread::spawn(move || (0..25).map(|_| create_unique(&dir, "same.png").unwrap().0).collect::<Vec<_>>())
        })
        .collect();
    let paths: HashSet<PathBuf> = handles.into_iter().flat_map(|handle| handle.join().unwrap()).collect();
    assert_eq!(paths.len(), 200);
    assert_eq!(files_under(out.path()).len(), 200);
}
