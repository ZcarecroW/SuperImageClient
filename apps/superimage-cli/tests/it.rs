//! The command line tool as a script runs it: a process of its own, in folders of its own.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::{Value, json};

struct Folders(PathBuf);

impl Folders {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("superimage-cli-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for folder in ["config", "data", "library"] {
            std::fs::create_dir_all(root.join(folder)).unwrap();
        }
        let settings = json!({"library": {"dir": root.join("library")}});
        std::fs::write(root.join("config").join("settings.json"), settings.to_string()).unwrap();
        Self(root)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_superimage-cli"))
            .args(args)
            .env("SUPERIMAGE_CONFIG_DIR", self.0.join("config"))
            .env("SUPERIMAGE_DATA_DIR", self.0.join("data"))
            .env_remove("SUPERIMAGE_API_KEY")
            .output()
            .unwrap()
    }

    fn json(&self, args: &[&str]) -> Value {
        let output = self.run(args);
        assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
        serde_json::from_slice(&output.stdout).unwrap()
    }
}

impl Drop for Folders {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The smallest PNG there is.
fn picture(path: &Path) {
    std::fs::write(path, superimage_api_png()).unwrap();
}

fn superimage_api_png() -> Vec<u8> {
    const HEX: &str = "89504E470D0A1A0A0000000D49484452000000010000000108060000001F15C4890000000D49444154789C63F8CFC0F01F0005000\
                       1FF89993D1D0000000049454E44AE426082";
    let hex: String = HEX.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    (0..hex.len() / 2).map(|at| u8::from_str_radix(&hex[at * 2..at * 2 + 2], 16).unwrap()).collect()
}

#[test]
fn a_command_that_works_in_the_background_is_finished_when_the_tool_ends() {
    let folders = Folders::new("import");
    let file = folders.0.join("in.png");
    picture(&file);
    let params = json!({"paths": [file]}).to_string();
    folders.json(&["run", "library.import", "--params", &params]);
    let found = folders.json(&["run", "library.search", "--params", r#"{"limit": 5}"#]);
    assert_eq!(found["total"], 1, "{found}");
    // Saving it twice replaces nothing.
    let out = folders.0.join("out");
    let id = found["images"][0]["id"].clone();
    let params = json!({"ids": [id], "folder": out}).to_string();
    for _ in 0..2 {
        folders.json(&["run", "library.saveTo", "--params", &params]);
    }
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 2);
}

#[test]
fn without_a_key_a_paid_command_says_what_is_missing_and_fails() {
    let folders = Folders::new("no-key");
    for args in [&["generate", "--model", "x", "--prompt", "y"][..], &["account"], &["run", "generate.run", "--confirm"]] {
        let output = folders.run(args);
        assert!(!output.status.success(), "{args:?}");
        let said = String::from_utf8_lossy(&output.stderr).into_owned();
        assert!(said.to_lowercase().contains("key") || said.contains("models"), "{args:?}: {said}");
    }
}
