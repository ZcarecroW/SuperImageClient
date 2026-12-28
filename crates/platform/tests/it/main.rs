//! Integration tests for superimage-platform's public API.

use std::collections::HashSet;
use std::path::PathBuf;

use superimage_platform::{KeyStore, MemoryKeyStore, OsKeyStore, random_id, write_atomic};

/// A folder under the system temp folder, removed again when the test ends.
struct TempFolder(PathBuf);

impl TempFolder {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("superimage-platform-{label}-{}", random_id()));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(&self.0).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        names
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// get / set / overwrite / delete, the contract every store keeps.
fn exercise(store: &dyn KeyStore, profile: &str, other_profile: &str) {
    assert_eq!(store.get(profile).unwrap(), None);
    store.delete(profile).unwrap(); // deleting nothing is fine

    store.set(profile, "sk-first").unwrap();
    store.set(other_profile, "sk-other").unwrap();
    assert_eq!(store.get(profile).unwrap().as_deref(), Some("sk-first"));

    store.set(profile, "sk-second-ünïcode").unwrap();
    assert_eq!(store.get(profile).unwrap().as_deref(), Some("sk-second-ünïcode"));

    store.delete(profile).unwrap();
    assert_eq!(store.get(profile).unwrap(), None);
    store.delete(profile).unwrap();
    assert_eq!(store.get(other_profile).unwrap().as_deref(), Some("sk-other"), "deleting one profile kept the other");
    store.delete(other_profile).unwrap();
}

#[test]
fn memory_store_keeps_profiles_apart_and_says_it_does_not_save() {
    let store = MemoryKeyStore::default();
    exercise(&store, "profile-a", "profile-b");
    assert!(!store.is_persistent());
    assert!(store.name().contains("not saved"), "{}", store.name());
}

/// Deletes the test entries even when an assertion fails half way.
struct DeleteAfterwards<'a>(&'a OsKeyStore, [String; 2]);

impl Drop for DeleteAfterwards<'_> {
    fn drop(&mut self) {
        for profile in &self.1 {
            let _ = self.0.delete(profile);
        }
    }
}

#[test]
#[cfg_attr(not(windows), ignore = "the macOS Keychain and the Secret Service may ask the user to allow or unlock")]
fn os_keychain_round_trip_under_a_throwaway_profile() {
    let store = OsKeyStore::new().unwrap();
    let profiles = [format!("superimage-test-{}", random_id()), format!("superimage-test-{}", random_id())];
    let _cleanup = DeleteAfterwards(&store, profiles.clone());
    exercise(&store, &profiles[0], &profiles[1]);
    assert_eq!(store.get(&profiles[0]).unwrap(), None);
    assert_eq!(store.get(&profiles[1]).unwrap(), None);
    assert_eq!(Some(store.name().as_str()), OsKeyStore::backend().map(|backend| backend.name()));
}

#[test]
fn write_atomic_replaces_the_file_and_leaves_no_temporary_file() {
    let folder = TempFolder::new("atomic");
    let path = folder.0.join("nested").join("settings.json");
    write_atomic(&path, b"{\"first\":true}").unwrap();
    write_atomic(&path, b"{}").unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"{}");
    assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "only settings.json is left");
    assert_eq!(folder.names(), ["nested"]);
}

#[test]
fn concurrent_atomic_writes_end_with_one_whole_version() {
    let folder = TempFolder::new("atomic-race");
    let path = folder.0.join("workspace.json");
    let versions: Vec<Vec<u8>> = (0..8u8).map(|n| vec![b'a' + n; 64 * 1024]).collect();
    std::thread::scope(|scope| {
        for version in &versions {
            let path = &path;
            scope.spawn(move || {
                for _ in 0..10 {
                    write_atomic(path, version).unwrap();
                }
            });
        }
    });
    let written = std::fs::read(&path).unwrap();
    assert!(versions.contains(&written), "the file is a mix of writes");
    assert_eq!(folder.names(), ["workspace.json"]);
}

#[cfg(windows)]
#[test]
fn write_atomic_waits_for_a_program_that_has_the_file_open_for_a_moment() {
    use std::os::windows::fs::OpenOptionsExt as _;
    let folder = TempFolder::new("atomic-held");
    let path = folder.0.join("settings.json");
    write_atomic(&path, b"old").unwrap();
    // Reading is shared, replacing is not: what some virus scanners and backups do.
    let held = std::fs::OpenOptions::new().read(true).share_mode(1).open(&path).unwrap();
    let scanner = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(60));
        drop(held);
    });
    write_atomic(&path, b"new").unwrap();
    scanner.join().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
}

#[test]
fn write_atomic_refuses_a_path_without_a_file_name() {
    let folder = TempFolder::new("atomic-dir");
    assert!(write_atomic(&folder.0.join(".."), b"x").is_err());
}

#[test]
fn random_ids_are_short_readable_and_unique() {
    let ids: Vec<String> = std::thread::scope(|scope| {
        let workers: Vec<_> = (0..4).map(|_| scope.spawn(|| (0..2_500).map(|_| random_id()).collect::<Vec<_>>())).collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap()).collect()
    });
    assert_eq!(ids.len(), 10_000);
    for id in &ids {
        assert_eq!(id.len(), 12, "{id}");
        assert!(id.chars().all(|c| matches!(c, 'a'..='k' | 'm' | 'n' | 'p'..='z' | '2'..='9')), "{id}");
    }
    let unique: HashSet<&String> = ids.iter().collect();
    assert_eq!(unique.len(), ids.len(), "duplicate ids");
    // Every allowed character turns up: the ids use the whole alphabet, not a corner of it.
    let used: HashSet<char> = ids.iter().flat_map(|id| id.chars()).collect();
    assert_eq!(used.len(), 32);
}
