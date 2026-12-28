//! The self-updater's pure parts: versions, artifact names, checksum lists and verified saving.

use std::io::Cursor;
use std::path::PathBuf;

use sha2::{Digest, Sha256};
use superimage_api::ApiError;
use superimage_api::updates::{asset_name_for, expected_sha256, is_newer, save_verified, version_of_file};

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// A fresh, empty folder for one test.
fn scratch_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("superimage-api-it-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn files_in(dir: &PathBuf) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn only_a_strictly_newer_release_version_counts() {
    assert!(is_newer("0.1.0", "v0.2.0"));
    assert!(is_newer("1.9.9", "1.10.0"), "numeric, not text order");
    assert!(is_newer("1.0.0-rc.2", "V1.0.0"));
    assert!(!is_newer("0.2.0", "v0.2.0"));
    assert!(!is_newer("1.0.0", "v1.0.0-rc.1"), "a pre-release is older than its release");
    assert!(!is_newer("1.0.0", "v1.0.0+build.7"), "build metadata is not a new version");
    assert!(!is_newer("1.2.0", "v1.1.9"));
    assert!(!is_newer("1.0.0", "nightly"));
    assert!(!is_newer("1.0", "v2.0.0"), "an unreadable current version never offers an update");
}

#[test]
fn each_platform_gets_its_own_artifact_and_unknown_ones_none() {
    assert_eq!(asset_name_for("1.4.0", "windows", "x86_64").as_deref(), Some("superimage-1.4.0-windows-x64.msi"));
    assert_eq!(asset_name_for("v1.4.0", "macos", "aarch64").as_deref(), Some("superimage-1.4.0-macos-universal.dmg"));
    assert_eq!(asset_name_for("1.4.0", "macos", "x86_64").as_deref(), Some("superimage-1.4.0-macos-universal.dmg"));
    assert_eq!(asset_name_for("1.4.0", "linux", "x86_64").as_deref(), Some("superimage-1.4.0-linux-x86_64.AppImage"));
    assert_eq!(asset_name_for("1.4.0", "windows", "aarch64"), None);
    assert_eq!(asset_name_for("1.4.0", "linux", "aarch64").as_deref(), Some("superimage-1.4.0-linux-aarch64.AppImage"));
    assert_eq!(asset_name_for("1.4.0", "freebsd", "x86_64"), None);
    assert_eq!(asset_name_for("../1.4.0", "windows", "x86_64"), None, "a version must not smuggle a path");
    // A downloaded file says which version it is, and nothing else in the folder does.
    for (os, arch) in [("windows", "x86_64"), ("macos", "aarch64"), ("linux", "x86_64"), ("linux", "aarch64")] {
        let name = asset_name_for("1.4.0-alpha.2", os, arch).unwrap();
        assert_eq!(version_of_file(&name), Some("1.4.0-alpha.2"));
        assert_eq!(version_of_file(&format!(".{name}.part")), Some("1.4.0-alpha.2"), "an unfinished download");
    }
    assert_eq!(version_of_file("superimage-notes.txt"), None);
    assert_eq!(version_of_file("holiday-windows-x64.msi"), None);
}

#[test]
fn the_checksum_list_yields_exactly_the_named_files_sum() {
    let msi = "a".repeat(64);
    let sig = "b".repeat(64);
    let dmg = "C".repeat(64);
    let sums = format!(
        "{sig}  superimage-1.4.0-windows-x64.msi.sig\r\n\
         {msi}  superimage-1.4.0-windows-x64.msi\r\n\
         {dmg} *superimage-1.4.0-macos-universal.dmg\n\
         xyz  superimage-1.4.0-linux-x86_64.AppImage\n\
         \n"
    );
    assert_eq!(expected_sha256(&sums, "superimage-1.4.0-windows-x64.msi"), Some(msi));
    // sha256sum's binary marker is not part of the name; hex is compared in lower case.
    assert_eq!(expected_sha256(&sums, "superimage-1.4.0-macos-universal.dmg"), Some("c".repeat(64)));
    // A malformed sum is no sum.
    assert_eq!(expected_sha256(&sums, "superimage-1.4.0-linux-x86_64.AppImage"), None);
    assert_eq!(expected_sha256(&sums, "superimage-1.4.0-windows-x64"), None);
    // Two different sums for one file: trust neither.
    let conflicting = format!("{}  app.msi\n{}  app.msi\n", "1".repeat(64), "2".repeat(64));
    assert_eq!(expected_sha256(&conflicting, "app.msi"), None);
}

#[test]
fn a_download_is_kept_only_when_its_checksum_matches() {
    let dir = scratch_dir("verify");
    let installer = b"pretend this is an installer".repeat(1000);
    let name = "superimage-1.4.0-windows-x64.msi";

    let mut tampered = installer.clone();
    tampered[10] ^= 1;
    let error = save_verified(Cursor::new(&tampered), &hex(&installer), &dir, name, 1 << 20).unwrap_err();
    assert!(matches!(error, ApiError::Invalid { .. }), "{error:?}");
    assert!(files_in(&dir).is_empty(), "a mismatch leaves nothing behind: {:?}", files_in(&dir));

    let error = save_verified(Cursor::new(&installer), &hex(&installer), &dir, name, 1000).unwrap_err();
    assert_eq!(error, ApiError::TooLarge(1000));
    assert!(files_in(&dir).is_empty(), "an oversized download leaves nothing behind");

    let path = save_verified(Cursor::new(&installer), &hex(&installer).to_uppercase(), &dir, name, 1 << 20).unwrap();
    assert_eq!(path, dir.join(name));
    assert_eq!(std::fs::read(&path).unwrap(), installer);
    assert_eq!(files_in(&dir), [name], "only the verified file remains");

    assert!(save_verified(Cursor::new(&installer), &hex(&installer), &dir, "../escape.msi", 1 << 20).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
