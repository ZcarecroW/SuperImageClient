//! The capped cache of cloud pictures, and the recycle bin of cloud sync.

use superimage_core::RemoteId;
use superimage_library::DiskCache;

use crate::{Fixture, TempDir, add, files_under, record};

const BLOCK: u64 = 4096;

#[test]
fn the_cache_stays_within_its_limit_by_evicting_what_was_used_longest_ago() {
    let dir = TempDir::fresh();
    let cache = DiskCache::at(&dir.path().join("cache"));
    assert!(std::sync::Arc::ptr_eq(&cache, &DiskCache::at(&dir.path().join("cache"))), "one cache per folder in a process");
    cache.set_limit(4 * BLOCK);
    for name in ["a", "b", "c", "d"] {
        cache.write(&format!("web/{name}"), &[1u8; 4000]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(cache.usage().bytes, 4 * BLOCK, "4000 bytes take one 4 KB block each");
    // "a" is looked at again: now "b" is the one used longest ago.
    assert!(cache.read("web/a").is_some());
    std::thread::sleep(std::time::Duration::from_millis(5));
    cache.write("web/e", &[2u8; 4000]).unwrap();
    let usage = cache.usage();
    assert!(usage.bytes <= usage.limit, "{usage:?}");
    assert!(cache.read("web/b").is_none(), "the oldest went first");
    assert!(cache.read("web/a").is_some(), "what was used lately stays");
    assert!(cache.read("web/e").is_some(), "what was just written stays");
}

#[test]
fn a_lower_limit_trims_and_clear_empties_the_cache_but_keys_stay_inside_it() {
    let dir = TempDir::fresh();
    let root = dir.path().join("cache");
    let cache = DiskCache::at(&root);
    for n in 0..6 {
        cache.write(&format!("web/{n}"), &[0u8; 100]).unwrap();
    }
    // A download for "open with" lands in the folder and is counted.
    std::fs::create_dir_all(root.join("files")).unwrap();
    std::fs::write(root.join("files").join("picture.png"), [0u8; 10]).unwrap();
    cache.adopt(&root.join("files").join("picture.png"));
    assert_eq!(cache.usage().files, 7);
    assert!(cache.set_limit(2 * BLOCK), "over the new limit");
    assert!(cache.trim() > 0);
    assert!(cache.usage().bytes <= 2 * BLOCK);
    // A key cannot leave the cache folder.
    let outside = dir.path().join("outside.txt");
    cache.write("../outside.txt", b"x").unwrap();
    assert!(!outside.exists());
    let (files, _) = cache.clear();
    assert!(files > 0);
    assert_eq!(cache.usage().files, 0);
    assert!(files_under(&root).is_empty(), "{:?}", files_under(&root));
}

#[test]
fn recycling_moves_files_and_entries_and_never_deletes_for_good() {
    let library = Fixture::fresh();
    let bin = library.dir.path().join("bin");
    library.set_recycle_dir(Some(bin.clone()));
    let image = add(&library, record("a fox"));
    let file = library.file_path(&image);
    let (removed, errors) = library.recycle_images(&[image.id]).unwrap();
    assert_eq!(removed, [image.id]);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(library.get(image.id).unwrap().is_none(), "the entry is gone");
    assert!(!file.exists());
    assert_eq!(files_under(&bin).len(), 1, "the file is in the recycle bin");
    // Two files of the same name both survive in the bin.
    let loose = library.dir.path().join("loose");
    std::fs::create_dir_all(&loose).unwrap();
    for sub in ["x", "y"] {
        std::fs::create_dir_all(loose.join(sub)).unwrap();
        std::fs::write(loose.join(sub).join("same.png"), sub).unwrap();
    }
    let results = library.recycle(&[loose.join("x").join("same.png"), loose.join("y").join("same.png"), loose.join("missing.png")]);
    assert!(results.iter().all(Result::is_ok), "{results:?}");
    assert_eq!(files_under(&bin).len(), 3);
}

#[test]
fn a_deletion_removes_the_entry_at_once_and_its_file_reaches_the_bin_of_a_temp_library() {
    // A library in the temporary folder recycles into its own `.recycle`: a test run never
    // fills the recycle bin of the person at the computer (nothing here sets a bin).
    let library = Fixture::fresh();
    let image = add(&library, record("an owl"));
    let file = library.file_path(&image);
    assert!(file.exists());
    let (removed, leftovers) = library.remove_for_recycling(&[image.id]).unwrap();
    assert_eq!(removed, 1);
    assert!(library.get(image.id).unwrap().is_none(), "the entry is gone before the files move");
    assert!(file.exists(), "the file waits for the background step");
    let errors = library.recycle_leftovers(&leftovers);
    assert!(errors.is_empty(), "{errors:?}");
    assert!(!file.exists());
    let bin = library.dir.path().join(".recycle");
    assert_eq!(files_under(&bin).len(), 1, "the picture is in the library's own bin, not deleted: {:?}", files_under(library.dir.path()));
    assert!(leftovers.thumbs.iter().all(|thumb| !thumb.exists()), "thumbnails are made again, so they are deleted");
}

#[test]
fn an_entry_remembers_the_cloud_folder_it_moved_to() {
    let library = Fixture::fresh();
    let image = add(&library, record("a heron"));
    let folder = RemoteId::from("f-7");
    library.set_folder(image.id, Some(&folder)).unwrap();
    assert_eq!(library.get(image.id).unwrap().unwrap().folder_id, Some(folder));
    library.set_folder(image.id, None).unwrap();
    assert_eq!(library.get(image.id).unwrap().unwrap().folder_id, None);
    assert!(library.set_folder(superimage_core::ImageId(999_999), None).is_err());
}
