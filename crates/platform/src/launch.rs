//! Opening web pages, files and folders with the user's default applications.
//!
//! Every function checks its input, then hands the launch to a short-lived thread and returns:
//! with `open`'s `shellexecute-on-windows` feature a launch can take a second on Windows
//! (`SHOpenFolderAndSelectItems` runs synchronously). Launch failures after that point are logged.

use std::path::{Path, PathBuf};

/// Opens a web page in the default browser. Only `http://` and `https://` URLs with a host are
/// accepted (no `file:`, `javascript:` or custom schemes, no spaces or control characters).
/// Windows: `ShellExecuteExW`; macOS: `/usr/bin/open`; Linux: `xdg-open`, then `gio open`,
/// `gnome-open`, `kde-open`.
pub fn open_url(url: &str) -> Result<(), String> {
    let url = check_web_url(url)?.to_owned();
    in_background("open a web page", move || open::that_detached(&url))
}

/// Opens a file with its default application (a video player for videos), or a folder in the
/// file manager. A missing path is an error (on Windows it would otherwise show a modal error
/// box). Same launchers as [`open_url`].
pub fn open_path(path: &Path) -> Result<(), String> {
    let path = existing(path)?;
    in_background("open a file", move || open::that_detached(&path))
}

/// Shows a file in the file manager (selected where the OS allows), or opens a folder.
/// - Windows: `explorer.exe /select,"<path>"` opens the folder with the file selected.
/// - macOS: `open -R <path>` reveals the file in Finder.
/// - Linux: opens the file's folder in the default file manager (the file is not selected).
///
/// A folder is opened itself. A missing path is an error.
pub fn reveal(path: &Path) -> Result<(), String> {
    let path = existing(path)?;
    if path.is_dir() {
        return in_background("open a folder", move || open::that_detached(&path));
    }
    in_background("show a file in the file manager", move || reveal_file(&path))
}

#[cfg(target_os = "windows")]
fn reveal_file(path: &Path) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    // explorer.exe parses its own command line: the path is quoted, and Windows paths cannot
    // contain quotes. It exits with code 1 even on success, so only spawning is checked.
    let mut argument = std::ffi::OsString::from("/select,\"");
    argument.push(without_verbatim_prefix(path));
    argument.push("\"");
    std::process::Command::new("explorer.exe").raw_arg(argument).spawn().map(drop)
}

#[cfg(target_os = "macos")]
fn reveal_file(path: &Path) -> std::io::Result<()> {
    let status = std::process::Command::new("/usr/bin/open").arg("-R").arg(path).status()?;
    if status.success() { Ok(()) } else { Err(std::io::Error::other(format!("open -R exited with {status}"))) }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn reveal_file(path: &Path) -> std::io::Result<()> {
    open::that_detached(path.parent().unwrap_or(path))
}

/// Explorer does not understand `\\?\C:\…` paths (what `std::fs::canonicalize` returns).
#[cfg(target_os = "windows")]
fn without_verbatim_prefix(path: &Path) -> std::ffi::OsString {
    match path.to_str() {
        Some(text) => match (text.strip_prefix(r"\\?\UNC\"), text.strip_prefix(r"\\?\")) {
            (Some(share), _) => format!(r"\\{share}").into(),
            (None, Some(local)) => local.into(),
            (None, None) => text.into(),
        },
        None => path.as_os_str().to_owned(),
    }
}

/// The path made absolute (file managers resolve relative paths against their own folder),
/// or an error when nothing is there.
fn existing(path: &Path) -> Result<PathBuf, String> {
    if !path.exists() {
        return Err(format!("{} does not exist", path.display()));
    }
    std::path::absolute(path).map_err(|error| format!("{}: {error}", path.display()))
}

/// The URL without surrounding white space, if it is an `http`/`https` URL with a host.
fn check_web_url(url: &str) -> Result<&str, String> {
    let url = url.trim();
    let refuse = |why: &str| Err(format!("not a web address ({why})"));
    let Some((scheme, rest)) = url.split_once("://") else {
        return refuse("it must start with http:// or https://");
    };
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return refuse("it must start with http:// or https://");
    }
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return refuse("it contains spaces or control characters");
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host = authority.rsplit('@').next().unwrap_or_default();
    if host.is_empty() || host.starts_with(':') {
        return refuse("it has no host");
    }
    Ok(url)
}

/// Runs `launch` on a new thread and logs its failure. Fails only when no thread can be started.
fn in_background(what: &'static str, launch: impl FnOnce() -> std::io::Result<()> + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new()
        .name("superimage-open".into())
        .spawn(move || {
            if let Err(error) = launch() {
                log::warn!("Couldn't {what}: {error}");
            }
        })
        .map(drop)
        .map_err(|error| format!("Couldn't {what}: {error}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_urls_with_a_host_are_opened() {
        assert_eq!(check_web_url(" https://supermachine.art/models?id=1#top "), Ok("https://supermachine.art/models?id=1#top"));
        assert!(check_web_url("HTTP://example.com").is_ok());
        assert!(check_web_url("http://user@example.com:8080/").is_ok());
        for bad in [
            "",
            "example.com",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "ftp://example.com",
            "https://",
            "https:///path",
            "https://:443/",
            "https://exa mple.com",
            "https://example.com/a\nb",
            "https://example.com/\u{0}a",
            "C:\\Windows\\system32\\calc.exe",
        ] {
            assert!(check_web_url(bad).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn missing_paths_are_refused_before_anything_launches() {
        let missing = std::env::temp_dir().join(format!("superimage-missing-{}", crate::random_id()));
        assert!(open_path(&missing).is_err());
        assert!(reveal(&missing).is_err());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn explorer_gets_paths_without_the_verbatim_prefix() {
        assert_eq!(without_verbatim_prefix(Path::new(r"\\?\C:\Pictures\a.png")), r"C:\Pictures\a.png");
        assert_eq!(without_verbatim_prefix(Path::new(r"\\?\UNC\server\share\a.png")), r"\\server\share\a.png");
        assert_eq!(without_verbatim_prefix(Path::new(r"D:\a.png")), r"D:\a.png");
    }
}
