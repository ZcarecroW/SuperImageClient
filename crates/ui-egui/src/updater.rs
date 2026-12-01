//! The self-updater: looks for a newer GitHub release once per run (when the user allows it and
//! the last look is older than [`CHECK_INTERVAL_SECS`]), and on request downloads this platform's
//! file, checks it against the release's checksum list and starts the installation.
//!
//! Network and file work runs on worker threads; [`tick`] (every frame, from `App::step`) picks up
//! what they report. Installing differs per system:
//! - Windows: the MSI opens in the Windows Installer (per-user, no administrator rights), and the
//!   app closes so its files can be replaced.
//! - macOS: the disk image opens; the user drags the app to Applications.
//! - Linux AppImage: the new file replaces the running one (`$APPIMAGE`); a restart finishes it.
//!   Other Linux installs (and systems without a published build) get the release page.
//!
//! The builds are not code-signed. The checksum list only proves that the download is the file
//! the release published, not who published it; the UI says so.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};

use serde_json::json;
use superimage_api::updates::{self, Asset, Release};
use superimage_engine::NoticeKind;
use superimage_engine::commands as c;

use crate::app::App;

/// The running version.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
/// How long after the last check the next automatic one is due (12 hours).
pub const CHECK_INTERVAL_SECS: i64 = 12 * 60 * 60;
/// The folder under the data folder downloads are kept in.
const DOWNLOAD_DIR: &str = "updates";
/// `CREATE_NO_WINDOW`: starting the installer flashes no console window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Where the updater is.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum UpdateState {
    /// Nothing asked yet in this run.
    #[default]
    Idle,
    Checking,
    /// This version is the newest. `latest` is the newest published version (`None`: there is no
    /// published release yet).
    UpToDate {
        latest: Option<String>,
    },
    Available(Release),
    Downloading(Release),
    /// Downloaded and verified; `note` says what happens next.
    Ready {
        release: Release,
        path: PathBuf,
        note: String,
    },
    Failed(String),
}

/// How this system installs an update.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Install {
    /// The Windows Installer package.
    Msi,
    /// A macOS disk image to open.
    Dmg,
    /// Replace the running AppImage file.
    AppImage,
    /// No automatic way: open the release page.
    ReleasePage,
}

/// The updater's state, kept on the [`App`].
#[derive(Default)]
pub struct Updater {
    state: UpdateState,
    /// The automatic check was considered in this run.
    considered: bool,
    /// The running check started on its own (it toasts what it finds; failures stay quiet).
    automatic: bool,
    inbox: Option<Receiver<Message>>,
}

enum Message {
    Checked(Result<Option<Release>, String>),
    Downloaded(Result<Downloaded, String>),
}

struct Downloaded {
    release: Release,
    path: PathBuf,
    install: Install,
}

impl Updater {
    pub fn state(&self) -> &UpdateState {
        &self.state
    }

    /// A check or a download is running.
    pub fn busy(&self) -> bool {
        matches!(self.state, UpdateState::Checking | UpdateState::Downloading(_))
    }
}

/// Whether the automatic check is due: never checked, the last check is older than the interval,
/// or the clock went back past it.
pub fn check_due(last_check: i64, now: i64) -> bool {
    last_check <= 0 || last_check > now || now - last_check >= CHECK_INTERVAL_SECS
}

/// Whether a release with `tag` is worth telling the user about: newer than `current`, and not
/// the version they chose to skip.
pub fn worth_offering(current: &str, tag: &str, skipped: &str) -> bool {
    updates::is_newer(current, tag) && !same_version(tag, skipped)
}

fn same_version(a: &str, b: &str) -> bool {
    let plain = |text: &str| text.trim().trim_start_matches(['v', 'V']).to_owned();
    !b.trim().is_empty() && plain(a) == plain(b)
}

/// The file of `release` for a system (`os`/`arch` as in `std::env::consts`), if one was published.
pub fn asset_for<'a>(release: &'a Release, os: &str, arch: &str) -> Option<&'a Asset> {
    let name = updates::asset_name_for(&release.version, os, arch)?;
    release.assets.iter().find(|asset| asset.name == name)
}

/// How a system installs an update; `appimage` is whether the app runs as an AppImage.
pub fn install_method(os: &str, appimage: bool) -> Install {
    match os {
        "windows" => Install::Msi,
        "macos" => Install::Dmg,
        "linux" if appimage => Install::AppImage,
        _ => Install::ReleasePage,
    }
}

/// What "Download and install" would do here, for the release `release`.
pub fn plan_for(release: &Release) -> Install {
    let install = install_method(std::env::consts::OS, appimage_path().is_some());
    if install == Install::ReleasePage || asset_for(release, std::env::consts::OS, std::env::consts::ARCH).is_none() {
        Install::ReleasePage
    } else {
        install
    }
}

/// The AppImage file the app runs from, when it runs as one.
fn appimage_path() -> Option<PathBuf> {
    std::env::var_os("APPIMAGE").map(PathBuf::from).filter(|path| path.is_file())
}

fn user_agent() -> String {
    format!("SuperImageStudio/{CURRENT_VERSION} (updater)")
}

fn now_secs() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX))
}

/// Called every frame: starts the automatic check once per run, and takes in what the workers
/// found.
pub fn tick(app: &mut App, ctx: &egui::Context) {
    if !app.updater.considered {
        app.updater.considered = true;
        let updates = &app.session.settings().updates;
        // Only the real window checks on its own: tests and offscreen renders stay offline.
        if app.platform.desktop && updates.check_on_start && check_due(updates.last_check, now_secs()) {
            start_check(app, ctx, true);
        }
    }
    let Some(inbox) = &app.updater.inbox else { return };
    let message = match inbox.try_recv() {
        Ok(message) => message,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => {
            app.updater.inbox = None;
            if app.updater.busy() {
                app.updater.state = UpdateState::Failed("The update stopped unexpectedly. Try again.".into());
            }
            return;
        }
    };
    app.updater.inbox = None;
    match message {
        Message::Checked(result) => checked(app, result),
        Message::Downloaded(Ok(downloaded)) => install(app, ctx, downloaded),
        Message::Downloaded(Err(error)) => app.updater.state = UpdateState::Failed(error),
    }
}

/// "Check now".
pub fn check_now(app: &mut App, ctx: &egui::Context) {
    start_check(app, ctx, false);
}

fn start_check(app: &mut App, ctx: &egui::Context, automatic: bool) {
    if app.updater.busy() {
        return;
    }
    let (sender, receiver) = std::sync::mpsc::channel();
    let repaint = ctx.clone();
    let spawned = std::thread::Builder::new().name("superimage-update-check".into()).spawn(move || {
        let result = updates::latest_release(crate::REPOSITORY, &user_agent()).map_err(|error| error.to_string());
        let _ = sender.send(Message::Checked(result));
        repaint.request_repaint();
    });
    match spawned {
        Ok(_) => {
            app.updater.state = UpdateState::Checking;
            app.updater.inbox = Some(receiver);
            app.updater.automatic = automatic;
        }
        Err(error) => app.updater.state = UpdateState::Failed(format!("Couldn't start the update check: {error}")),
    }
}

fn checked(app: &mut App, result: Result<Option<Release>, String>) {
    let automatic = app.updater.automatic;
    // Only an answer counts as a check: offline at the start, the next start tries again.
    if result.is_ok() {
        app.run(c::SETTINGS_UPDATE, json!({"patch": {"updates": {"lastCheck": now_secs()}}}));
    }
    match result {
        Ok(Some(release)) if updates::is_newer(CURRENT_VERSION, &release.tag) => {
            let skipped = app.session.settings().updates.skipped_version.clone();
            if automatic && worth_offering(CURRENT_VERSION, &release.tag, &skipped) {
                app.toast(
                    NoticeKind::Info,
                    format!("Version {} is available", release.version),
                    "Settings → Updates has what is new and the download.",
                );
            }
            app.updater.state = UpdateState::Available(release);
        }
        Ok(release) => app.updater.state = UpdateState::UpToDate { latest: release.map(|release| release.version) },
        Err(error) => app.updater.state = UpdateState::Failed(format!("Couldn't check for updates: {error}")),
    }
}

/// "Skip this version": no more reminders for the available release.
pub fn skip(app: &mut App) {
    let version = match &app.updater.state {
        UpdateState::Available(release) => release.version.clone(),
        _ => return,
    };
    if app.run(c::SETTINGS_UPDATE, json!({"patch": {"updates": {"skippedVersion": version}}})).is_some() {
        app.toast(NoticeKind::Info, format!("Version {version} skipped"), "You won't be reminded of it. A newer version is announced again.");
    }
}

/// Opens the page of `release` in the browser.
pub fn open_release_page(app: &mut App, release: &Release) {
    if !app.platform.desktop {
        app.toast(NoticeKind::Info, "Release page", release.html_url.clone());
        return;
    }
    if let Err(error) = superimage_platform::open_url(&release.html_url) {
        app.toast(NoticeKind::Error, "Couldn't open the release page", error);
    }
}

/// "Download and install": fetches this platform's file of the available release, or opens the
/// release page where there is no automatic way.
pub fn download(app: &mut App, ctx: &egui::Context) {
    let UpdateState::Available(release) = &app.updater.state else { return };
    let release = release.clone();
    let install = plan_for(&release);
    let asset = asset_for(&release, std::env::consts::OS, std::env::consts::ARCH).map(|asset| asset.name.clone());
    let Some(asset) = asset.filter(|_| install != Install::ReleasePage) else {
        open_release_page(app, &release);
        return;
    };
    let folder = app.session.services().data_dir.join(DOWNLOAD_DIR);
    let target = appimage_path();
    let (sender, receiver) = std::sync::mpsc::channel();
    let repaint = ctx.clone();
    let job = release.clone();
    let spawned = std::thread::Builder::new().name("superimage-update-download".into()).spawn(move || {
        let result = fetch(&job, &asset, &folder, install, target.as_deref()).map(|path| Downloaded { release: job, path, install });
        let _ = sender.send(Message::Downloaded(result));
        repaint.request_repaint();
    });
    match spawned {
        Ok(_) => {
            app.updater.state = UpdateState::Downloading(release);
            app.updater.inbox = Some(receiver);
        }
        Err(error) => app.updater.state = UpdateState::Failed(format!("Couldn't start the download: {error}")),
    }
}

/// Downloads and verifies; for an AppImage also puts the new file in place of the running one.
fn fetch(release: &Release, asset: &str, folder: &Path, install: Install, appimage: Option<&Path>) -> Result<PathBuf, String> {
    std::fs::create_dir_all(folder).map_err(|error| format!("Couldn't create {}: {error}", folder.display()))?;
    let path = updates::download_verified(release, asset, folder, &user_agent()).map_err(|error| error.to_string())?;
    if install == Install::AppImage {
        let target = appimage.ok_or_else(|| "The AppImage the app runs from was not found.".to_owned())?;
        replace_file(&path, target)?;
        return Ok(target.to_path_buf());
    }
    Ok(path)
}

/// Copies `new` beside `target` and renames it over `target` (a running AppImage can be replaced
/// this way: the running copy keeps its file until it exits). Executable on Unix.
fn replace_file(new: &Path, target: &Path) -> Result<(), String> {
    let folder = target.parent().ok_or_else(|| format!("{} has no folder", target.display()))?;
    let name = target.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "SuperImage.AppImage".into());
    let temp = folder.join(format!(".{name}.update"));
    let result = copy_into_place(new, &temp, target);
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result
}

fn copy_into_place(new: &Path, temp: &Path, target: &Path) -> Result<(), String> {
    std::fs::copy(new, temp).map_err(|error| format!("Couldn't write {}: {error}", temp.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(temp, std::fs::Permissions::from_mode(0o755))
            .map_err(|error| format!("Couldn't make the update executable: {error}"))?;
    }
    std::fs::rename(temp, target).map_err(|error| format!("Couldn't replace {}: {error}", target.display()))
}

fn install(app: &mut App, ctx: &egui::Context, downloaded: Downloaded) {
    let Downloaded { release, path, install } = downloaded;
    let version = release.version.clone();
    match install {
        Install::Msi => match start_msi(&path) {
            Ok(()) => {
                app.updater.state = UpdateState::Ready {
                    release,
                    path,
                    note: "The installer is open. SuperImage Studio closes so its files can be replaced.".into(),
                };
                app.toast(NoticeKind::Info, format!("Installing version {version}"), "Follow the installer, then start SuperImage Studio again.");
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(error) => app.updater.state = UpdateState::Failed(error),
        },
        Install::Dmg => {
            if app.platform.desktop
                && let Err(error) = superimage_platform::open_path(&path)
            {
                app.updater.state = UpdateState::Failed(format!("Downloaded to {}, but couldn't open it: {error}", path.display()));
                return;
            }
            let note = "In the window that opened, drag SuperImage Studio to Applications (replace the old one), then start it again.";
            app.updater.state = UpdateState::Ready { release, path, note: note.into() };
            app.toast(NoticeKind::Info, format!("Version {version} is downloaded"), note);
        }
        Install::AppImage => {
            app.updater.state = UpdateState::Ready { release, path, note: "The AppImage was replaced. Restart SuperImage Studio to finish.".into() };
            app.toast(NoticeKind::Success, format!("Version {version} is installed"), "Restart SuperImage Studio to finish.");
        }
        Install::ReleasePage => {
            app.updater.state = UpdateState::Ready { release, path, note: "Downloaded and verified. Install it from its folder.".into() };
        }
    }
}

/// Starts the Windows Installer on the package (interactive; the package installs per user).
fn start_msi(path: &Path) -> Result<(), String> {
    let mut command = std::process::Command::new("msiexec");
    command.arg("/i").arg(path);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command.spawn().map(drop).map_err(|error| format!("Couldn't start the installer for {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, files: &[&str]) -> Release {
        let version = tag.trim_start_matches('v').to_owned();
        let assets = files
            .iter()
            .map(|name| Asset { name: (*name).to_owned(), url: format!("https://github.com/o/r/releases/download/{tag}/{name}"), size: 1 })
            .collect();
        Release { tag: tag.into(), version, html_url: format!("https://github.com/o/r/releases/tag/{tag}"), assets, ..Release::default() }
    }

    #[test]
    fn only_a_newer_version_that_was_not_skipped_is_offered() {
        assert!(worth_offering("0.1.0", "v0.2.0", ""));
        assert!(worth_offering("0.1.0", "0.1.1", "0.1.0"), "skipping an older version does not hide a newer one");
        assert!(!worth_offering("0.2.0", "v0.2.0", ""), "the same version");
        assert!(!worth_offering("0.3.0", "v0.2.0", ""), "an older version");
        assert!(!worth_offering("0.1.0", "v0.2.0", "0.2.0"), "the skipped version");
        assert!(!worth_offering("0.1.0", "v0.2.0", "v0.2.0"), "the skipped version, written with a v");
        assert!(!worth_offering("0.1.0", "nightly", ""), "not a version");
    }

    #[test]
    fn each_system_gets_its_own_file_and_none_when_it_is_missing() {
        let files =
            ["superimage-0.2.0-windows-x64.msi", "superimage-0.2.0-macos-universal.dmg", "superimage-0.2.0-linux-x86_64.AppImage", "SHA256SUMS.txt"];
        let full = release("v0.2.0", &files);
        let name = |os: &str, arch: &str| asset_for(&full, os, arch).map(|asset| asset.name.clone());
        assert_eq!(name("windows", "x86_64").as_deref(), Some(files[0]));
        assert_eq!(name("macos", "aarch64").as_deref(), Some(files[1]));
        assert_eq!(name("macos", "x86_64").as_deref(), Some(files[1]));
        assert_eq!(name("linux", "x86_64").as_deref(), Some(files[2]));
        assert_eq!(name("windows", "aarch64"), None, "no ARM build for Windows");
        assert_eq!(name("freebsd", "x86_64"), None);
        let windows_only = release("v0.2.0", &files[..1]);
        assert!(asset_for(&windows_only, "linux", "x86_64").is_none(), "a release without the Linux file offers none");
        let other_version = release("v0.3.0", &files);
        assert!(asset_for(&other_version, "windows", "x86_64").is_none(), "files of another version are not taken");
    }

    #[test]
    fn linux_installs_in_place_only_as_an_appimage() {
        assert_eq!(install_method("windows", false), Install::Msi);
        assert_eq!(install_method("macos", false), Install::Dmg);
        assert_eq!(install_method("linux", true), Install::AppImage);
        assert_eq!(install_method("linux", false), Install::ReleasePage);
        assert_eq!(install_method("freebsd", true), Install::ReleasePage);
    }

    #[test]
    fn the_automatic_check_waits_twelve_hours() {
        let now = 1_800_000_000;
        assert!(check_due(0, now), "never checked");
        assert!(!check_due(now - CHECK_INTERVAL_SECS + 60, now), "checked recently");
        assert!(check_due(now - CHECK_INTERVAL_SECS, now), "twelve hours ago");
        assert!(check_due(now + 3600, now), "the clock went back");
    }

    #[test]
    fn replacing_a_file_swaps_its_content_and_leaves_nothing_behind() {
        let folder = std::env::temp_dir().join(format!("superimage-updater-test-{}", superimage_platform::random_id()));
        std::fs::create_dir_all(&folder).unwrap();
        let (new, target) = (folder.join("download.AppImage"), folder.join("SuperImage.AppImage"));
        std::fs::write(&new, b"new").unwrap();
        std::fs::write(&target, b"old").unwrap();
        replace_file(&new, &target).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        let left: Vec<_> = std::fs::read_dir(&folder).unwrap().filter_map(Result::ok).map(|entry| entry.file_name()).collect();
        assert_eq!(left.len(), 2, "no temporary file stays: {left:?}");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
