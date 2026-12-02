//! Opening web pages, files and folders: with the default application, with a chosen program or
//! through the system's "Open with" choice; and showing files selected in the file manager.
//!
//! Every function checks its input, then hands the launch to a short-lived thread and returns:
//! with `open`'s `shellexecute-on-windows` feature a launch can take a second on Windows
//! (`SHOpenFolderAndSelectItems` runs synchronously), and the Linux "Open with" chooser waits for
//! the user. Launch failures after that point are logged; a panic inside a launcher crate is
//! caught there.

#[cfg(windows)]
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

/// Most file-manager windows one [`reveal_files`] call opens (Windows and the fallbacks open one
/// window per folder).
pub const MAX_REVEAL_WINDOWS: usize = 3;

/// One entry for an "Open with" menu (see [`candidate_apps`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppChoice {
    /// The app's name, e.g. "Preview".
    pub name: String,
    /// What to pass to [`open_with_program`]: the app's `.app` path.
    pub program: String,
    /// The app that opens this kind of file by default.
    pub is_default: bool,
}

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

/// Shows the system's "Open with" choice for a file:
/// - Windows: the "How do you want to open this file?" dialog
///   (`rundll32.exe shell32.dll,OpenAs_RunDLL <path>`).
/// - Linux: the desktop portal's app chooser (GNOME, KDE and others); without the portal the
///   file opens with its default application.
/// - macOS has no such dialog: the file opens with its default application. Offer
///   [`candidate_apps`] in a menu there, and [`open_with_program`] for the one picked.
///
/// What the user picks is not reported back. A missing file is an error.
pub fn open_with_chooser(path: &Path) -> Result<(), String> {
    let path = existing(path)?;
    in_background("show the Open with choice", move || os::show_chooser(&path))
}

/// Opens a file with `program`: an executable's path, or an App Paths name such as `mspaint.exe`,
/// on Windows; an app name or `.app` path on macOS (`open -a`); a command on Linux. The file
/// reaches the program as one argument, spaces included (`open::with_command`, std's quoting;
/// `open::with_detached` splits such paths on Windows). A program that exits with an error
/// within 300 ms is logged as a failure.
pub fn open_with_program(path: &Path, program: &str) -> Result<(), String> {
    let path = existing(path)?;
    let program = program.trim().to_owned();
    if program.is_empty() || program.contains('\0') {
        return Err("Choose a program to open the file with.".to_owned());
    }
    in_background("open a file with another program", move || launch_program(&path, &program))
}

/// The apps that can open `path`, the default first: macOS 12 and later (LaunchServices), for
/// an "Open with" menu. Empty on other systems, where [`open_with_chooser`] shows the system's
/// own choice. Asks LaunchServices synchronously: call it off the UI thread, or once per file type.
pub fn candidate_apps(path: &Path) -> Vec<AppChoice> {
    let mut apps = os::candidate_apps(path);
    apps.sort_by_key(|app| !app.is_default);
    apps
}

/// Shows one file in the file manager, selected; a folder is opened. A missing path is an error.
/// The same as [`reveal_files`] with one path.
pub fn reveal(path: &Path) -> Result<(), String> {
    reveal_files(&[path.to_path_buf()])
}

/// Shows files selected in the file manager; folders in the list are opened.
/// - Windows: one Explorer window per folder, with that folder's first file selected (at most
///   [`MAX_REVEAL_WINDOWS`]; no safe API selects several files in one window).
/// - macOS: Finder selects every file (one window per folder).
/// - Linux: the file manager selects every file (`org.freedesktop.FileManager1.ShowItems`:
///   Nautilus, Dolphin, Nemo, Caja, Thunar); without it, the folders open.
///
/// Missing paths are left out; when none exists it is an error.
pub fn reveal_files(paths: &[PathBuf]) -> Result<(), String> {
    let found: Vec<PathBuf> = paths.iter().filter_map(|path| existing(path).ok()).collect();
    if found.is_empty() {
        return Err(match paths {
            [one] => format!("{} does not exist", one.display()),
            _ => "None of these files exist any more.".to_owned(),
        });
    }
    let (folders, files): (Vec<PathBuf>, Vec<PathBuf>) = found.into_iter().partition(|path| path.is_dir());
    in_background("show files in the file manager", move || {
        for folder in folders.iter().take(MAX_REVEAL_WINDOWS) {
            open::that_detached(folder)?;
        }
        if files.is_empty() { Ok(()) } else { os::reveal(&files) }
    })
}

/// The first path of each parent folder, in order, at most [`MAX_REVEAL_WINDOWS`]. (Finder
/// selects them all, so macOS does without.)
#[cfg(any(not(target_os = "macos"), test))]
fn first_per_folder(paths: &[PathBuf]) -> Vec<&Path> {
    let mut folders: Vec<&Path> = Vec::new();
    let mut firsts = Vec::new();
    for path in paths {
        let parent = path.parent().unwrap_or(path);
        if !folders.contains(&parent) && firsts.len() < MAX_REVEAL_WINDOWS {
            folders.push(parent);
            firsts.push(path.as_path());
        }
    }
    firsts
}

/// Starts `program` with the file. macOS: `open -a` returns once the app has the file. Elsewhere
/// an exit within 300 ms counts as the result; a program still running then has opened it, and
/// this (background) thread waits for it so nothing is left as a zombie.
fn launch_program(path: &Path, program: &str) -> io::Result<()> {
    let mut command = open::with_command(path, program);
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let failed = |status: std::process::ExitStatus| io::Error::other(format!("{program} exited with {status}"));
    if cfg!(target_os = "macos") {
        let status = command.status()?;
        return if status.success() { Ok(()) } else { Err(failed(status)) };
    }
    let mut child = command.spawn()?;
    let deadline = Instant::now() + Duration::from_millis(300);
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait()? {
            return if status.success() { Ok(()) } else { Err(failed(status)) };
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = child.wait();
    Ok(())
}

#[cfg(windows)]
mod os {
    use super::{AppChoice, OsString, Path, PathBuf, io};

    pub fn show_chooser(path: &Path) -> io::Result<()> {
        use std::os::windows::process::CommandExt;
        // rundll32 hands the raw rest of its command line to OpenAs_RunDLL: no quotes.
        let system = std::env::var_os("SystemRoot").map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from);
        let mut line = OsString::from("shell32.dll,OpenAs_RunDLL ");
        line.push(super::without_verbatim_prefix(path));
        std::process::Command::new(system.join("System32").join("rundll32.exe")).raw_arg(line).spawn().map(drop)
    }

    /// opener runs SHOpenFolderAndSelectItems on its own COM thread, one file per call.
    pub fn reveal(files: &[PathBuf]) -> io::Result<()> {
        for path in super::first_per_folder(files) {
            opener::reveal(path).map_err(|error| io::Error::other(error.to_string()))?;
        }
        Ok(())
    }

    pub fn candidate_apps(_path: &Path) -> Vec<AppChoice> {
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
mod os {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSArray, NSURL};

    use super::{AppChoice, Path, PathBuf, io};

    /// macOS has no "Open with" dialog: the default app.
    pub fn show_chooser(path: &Path) -> io::Result<()> {
        open::that_detached(path)
    }

    /// Finder selects every item (one window per folder).
    pub fn reveal(files: &[PathBuf]) -> io::Result<()> {
        let urls: Vec<_> = files.iter().filter_map(NSURL::from_file_path).collect();
        if urls.is_empty() {
            return Err(io::Error::other("no usable paths"));
        }
        NSWorkspace::sharedWorkspace().activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&urls));
        Ok(())
    }

    pub fn candidate_apps(path: &Path) -> Vec<AppChoice> {
        // URLsForApplicationsToOpenURL: is missing on macOS 11.
        if !objc2::available!(macos = 12.0) {
            return Vec::new();
        }
        let Some(url) = NSURL::from_file_path(path) else { return Vec::new() };
        let workspace = NSWorkspace::sharedWorkspace();
        let default = workspace.URLForApplicationToOpenURL(&url).and_then(|app| app.to_file_path());
        workspace
            .URLsForApplicationsToOpenURL(&url)
            .iter()
            .filter_map(|app| app.to_file_path())
            .map(|app| AppChoice {
                name: app.file_stem().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
                is_default: default.as_ref() == Some(&app),
                program: app.to_string_lossy().into_owned(),
            })
            .collect()
    }
}

#[cfg(target_os = "linux")]
mod os {
    use super::{AppChoice, Path, PathBuf, io};

    /// The XDG OpenURI portal with `ask`: GNOME and KDE show their app chooser (this waits until
    /// the user picks or cancels). Without a portal: the default app.
    pub fn show_chooser(path: &Path) -> io::Result<()> {
        use ashpd::desktop::ResponseError;
        use ashpd::desktop::open_uri::OpenFileRequest;
        let file = std::fs::File::open(path)?;
        match pollster::block_on(OpenFileRequest::default().ask(true).send_file(&file)) {
            Ok(reply) => match reply.response() {
                Ok(()) | Err(ashpd::Error::Response(ResponseError::Cancelled)) => Ok(()),
                Err(error) => Err(io::Error::other(error.to_string())),
            },
            Err(_no_portal) => open::that_detached(path),
        }
    }

    /// org.freedesktop.FileManager1.ShowItems selects every item; without it the folders open.
    pub fn reveal(files: &[PathBuf]) -> io::Result<()> {
        let uris: Vec<String> = files.iter().filter_map(|path| url::Url::from_file_path(path).ok()).map(String::from).collect();
        let shown = pollster::block_on(async {
            let connection = zbus::Connection::session().await?;
            connection
                .call_method(
                    Some("org.freedesktop.FileManager1"),
                    "/org/freedesktop/FileManager1",
                    Some("org.freedesktop.FileManager1"),
                    "ShowItems",
                    &(uris, ""),
                )
                .await
        });
        if shown.is_ok() {
            return Ok(());
        }
        for path in super::first_per_folder(files) {
            open::that_detached(path.parent().unwrap_or(path))?;
        }
        Ok(())
    }

    pub fn candidate_apps(_path: &Path) -> Vec<AppChoice> {
        Vec::new()
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod os {
    use super::{AppChoice, Path, PathBuf, io};

    pub fn show_chooser(path: &Path) -> io::Result<()> {
        open::that_detached(path)
    }

    pub fn reveal(files: &[PathBuf]) -> io::Result<()> {
        for path in super::first_per_folder(files) {
            open::that_detached(path.parent().unwrap_or(path))?;
        }
        Ok(())
    }

    pub fn candidate_apps(_path: &Path) -> Vec<AppChoice> {
        Vec::new()
    }
}

/// Windows programs that parse their own command line do not understand `\\?\C:\…` paths
/// (what `std::fs::canonicalize` returns).
#[cfg(windows)]
fn without_verbatim_prefix(path: &Path) -> OsString {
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

/// Runs `launch` on a new thread and logs its failure (also a panic inside a launcher crate:
/// opener and the drag crate contain `expect`). Fails only when no thread can be started.
fn in_background(what: &'static str, launch: impl FnOnce() -> io::Result<()> + Send + 'static) -> Result<(), String> {
    std::thread::Builder::new()
        .name("superimage-open".into())
        .spawn(move || match std::panic::catch_unwind(std::panic::AssertUnwindSafe(launch)) {
            Ok(Ok(())) => {}
            Ok(Err(error)) => log::warn!("Couldn't {what}: {error}"),
            Err(_) => log::warn!("Couldn't {what}: the launcher stopped unexpectedly"),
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
        assert!(reveal_files(&[missing.clone(), missing.join("deeper")]).is_err());
        assert!(reveal_files(&[]).is_err());
        assert!(open_with_chooser(&missing).is_err());
        assert!(open_with_program(&missing, "notepad.exe").is_err());
    }

    #[test]
    fn a_program_must_be_named() {
        // An existing file, so only the program can be what is refused.
        let file = std::env::temp_dir();
        assert!(open_with_program(&file, "   ").is_err());
        assert!(open_with_program(&file, "a\0b").is_err());
    }

    #[test]
    fn reveal_opens_one_window_per_folder_at_most_three() {
        let paths: Vec<PathBuf> = ["a/1.png", "a/2.png", "b/1.png", "a/3.png", "c/1.png", "d/1.png"].iter().map(PathBuf::from).collect();
        let firsts = first_per_folder(&paths);
        assert_eq!(firsts, [Path::new("a/1.png"), Path::new("b/1.png"), Path::new("c/1.png")]);
        assert_eq!(firsts.len(), MAX_REVEAL_WINDOWS);
        let parents: std::collections::HashSet<_> = firsts.iter().map(|path| path.parent()).collect();
        assert_eq!(parents.len(), firsts.len(), "never two windows for one folder");
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_programs_get_paths_without_the_verbatim_prefix() {
        assert_eq!(without_verbatim_prefix(Path::new(r"\\?\C:\Pictures\a.png")), r"C:\Pictures\a.png");
        assert_eq!(without_verbatim_prefix(Path::new(r"\\?\UNC\server\share\a.png")), r"\\server\share\a.png");
        assert_eq!(without_verbatim_prefix(Path::new(r"D:\a.png")), r"D:\a.png");
    }
}
