//! Finding the `claude` executable, and reading what it says about itself.
//!
//! A GUI app may not see the shell's PATH, so after the PATH come the usual install places. On
//! Windows the native installer puts `claude.exe` in `~/.local/bin`; npm puts a `claude.cmd` shim
//! in `%APPDATA%\npm`. `Command::new("claude")` would find neither a `.cmd` nor a file outside
//! the PATH, so the full path is resolved here.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// File names to look for in each folder, best first.
fn names() -> &'static [&'static str] {
    if cfg!(windows) { &["claude.exe", "claude.cmd"] } else { &["claude"] }
}

/// The executable to run: the configured one (a file, or a folder holding it), else the first on
/// the PATH, else the usual install places. `None` when there is none.
pub fn find(configured: Option<&Path>) -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
    find_in(configured, std::env::var_os("PATH").as_deref(), home.as_deref(), appdata.as_deref())
}

/// [`find`] with the environment passed in.
pub fn find_in(configured: Option<&Path>, path_var: Option<&OsStr>, home: Option<&Path>, appdata: Option<&Path>) -> Option<PathBuf> {
    if let Some(configured) = configured.filter(|path| !path.as_os_str().is_empty()) {
        if is_executable(configured) {
            return Some(configured.to_path_buf());
        }
        if let Some(found) = in_folder(configured) {
            return Some(found);
        }
        log::warn!("The configured Claude CLI {} does not exist; searching the usual places", configured.display());
    }
    if let Some(found) = path_var.into_iter().flat_map(std::env::split_paths).find_map(|folder| in_folder(&folder)) {
        return Some(found);
    }
    install_places(home, appdata).into_iter().find(|candidate| is_executable(candidate))
}

/// Where installers put the CLI, when it is not on the PATH.
fn install_places(home: Option<&Path>, appdata: Option<&Path>) -> Vec<PathBuf> {
    let mut places = Vec::new();
    if let Some(home) = home {
        for name in names() {
            places.push(home.join(".local").join("bin").join(name));
        }
    }
    if cfg!(windows) {
        if let Some(appdata) = appdata {
            places.push(appdata.join("npm").join("claude.cmd"));
        }
    } else {
        places.push(PathBuf::from("/usr/local/bin/claude"));
        places.push(PathBuf::from("/opt/homebrew/bin/claude"));
        if let Some(home) = home {
            places.push(home.join(".npm-global").join("bin").join("claude"));
        }
    }
    // The old per-user "local" install.
    if let Some(home) = home {
        for name in names() {
            places.push(home.join(".claude").join("local").join(name));
        }
    }
    places
}

fn in_folder(folder: &Path) -> Option<PathBuf> {
    names().iter().map(|name| folder.join(name)).find(|candidate| is_executable(candidate))
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata().is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// The version from `claude --version` ("2.1.332 (Claude Code)"): its first non-empty line.
pub fn parse_version(stdout: &str) -> Option<String> {
    stdout.lines().map(str::trim).find(|line| !line.is_empty()).map(|line| line.chars().take(200).collect())
}

/// What `claude auth status` reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthStatus {
    pub logged_in: bool,
    /// "claude.ai", "api_key", "none" …
    pub method: String,
}

/// Reads `claude auth status` output (JSON, `{"loggedIn": bool, "authMethod": …}`); `None` when it
/// is not that (an older CLI without the command).
pub fn parse_auth_status(stdout: &str) -> Option<AuthStatus> {
    let value: Value = serde_json::from_str(stdout.trim()).ok()?;
    let logged_in = value.get("loggedIn").and_then(Value::as_bool)?;
    let method = value.get("authMethod").and_then(Value::as_str).unwrap_or_default().chars().take(50).collect();
    Some(AuthStatus { logged_in, method })
}
