//! The self-updater: looks for a newer GitHub release once per run (when the user allows it and
//! the last look is older than [`CHECK_INTERVAL_SECS`]), downloads this platform's file, checks it
//! against the release's checksum list and installs it. A pre-release build (an alpha) is offered
//! pre-releases too; a stable build only stable releases.
//!
//! Automatic (Settings → Updates, on by default): the download runs in the background, and the
//! update installs when the app closes, or at once with "Restart to update" in the title bar. On
//! request ("Download and install"): the same, restarting at once. A restart never cuts off paid
//! work: it waits until the queue is empty.
//!
//! Network and file work runs on worker threads; [`tick`] (every frame, from `App::step`) picks up
//! what they report. Installing differs per system:
//! - Windows: after the app has exited, a hidden PowerShell runs the MSI with the Windows
//!   Installer's progress bar only (`/passive`; per-user, no administrator rights) and, for a
//!   restart, starts the app again.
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
    /// Downloaded and verified (Windows): installs when the app closes, or now with
    /// [`restart_to_update`].
    Pending {
        release: Release,
        path: PathBuf,
    },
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
    /// The running download was asked for ("Download and install"): restart when it is ready.
    asked: bool,
    /// The installer was started (for a restart or at closing); never twice.
    launched: bool,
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

    /// Puts the updater in `state` (tests and offscreen renders: they never touch the network).
    #[doc(hidden)]
    pub fn set_state(&mut self, state: UpdateState) {
        self.state = state;
    }

    /// The version waiting to be installed (downloaded and verified), if any.
    pub fn pending(&self) -> Option<&str> {
        match &self.state {
            UpdateState::Pending { release, .. } => Some(&release.version),
            _ => None,
        }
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
        Message::Checked(result) => checked(app, ctx, result),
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
        let result =
            updates::latest_release(crate::REPOSITORY, &user_agent(), updates::is_prerelease(CURRENT_VERSION)).map_err(|error| error.to_string());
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

fn checked(app: &mut App, ctx: &egui::Context, result: Result<Option<Release>, String>) {
    let automatic = app.updater.automatic;
    // Only an answer counts as a check: offline at the start, the next start tries again.
    if result.is_ok() {
        app.run(c::SETTINGS_UPDATE, json!({"patch": {"updates": {"lastCheck": now_secs()}}}));
    }
    match result {
        Ok(Some(release)) if updates::is_newer(CURRENT_VERSION, &release.tag) => {
            let settings = app.session.settings().updates.clone();
            let offer = automatic && worth_offering(CURRENT_VERSION, &release.tag, &settings.skipped_version);
            let quietly = offer && settings.auto_install && app.platform.desktop && plan_for(&release) == Install::Msi;
            if offer && !quietly {
                app.toast(
                    NoticeKind::Info,
                    format!("Version {} is available", release.version),
                    "Settings → Updates has what is new and the download.",
                );
            }
            app.updater.state = UpdateState::Available(release);
            if quietly {
                start_download(app, ctx, false);
            }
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

/// "Download and install": fetches this platform's file of the available release and installs it
/// (on Windows by restarting once the queue is empty), or opens the release page where there is
/// no automatic way.
pub fn download(app: &mut App, ctx: &egui::Context) {
    start_download(app, ctx, true);
}

fn start_download(app: &mut App, ctx: &egui::Context, asked: bool) {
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
            app.updater.asked = asked;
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
        Install::Msi => {
            app.updater.state = UpdateState::Pending { release, path };
            if app.updater.asked {
                restart_to_update(app, ctx);
            } else {
                app.toast(
                    NoticeKind::Info,
                    format!("Version {version} is ready"),
                    "It installs when you close SuperImage Studio, or now with Restart to update in the title bar.",
                );
            }
        }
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

/// "Restart to update": installs the waiting update and starts the app again. Waits while the
/// queue has jobs (they may be paid and running).
pub fn restart_to_update(app: &mut App, ctx: &egui::Context) {
    let UpdateState::Pending { release, path } = app.updater.state.clone() else { return };
    let (running, waiting) = app.session.queue_counts();
    if running + waiting > 0 {
        app.toast(
            NoticeKind::Info,
            format!("Version {} waits for the queue", release.version),
            "Jobs are still in the queue. Restart to update once it is empty, or close the app later: the update installs then.",
        );
        return;
    }
    if !app.platform.desktop {
        return;
    }
    match launch_installer(&path, true) {
        Ok(()) => {
            app.updater.launched = true;
            app.updater.state =
                UpdateState::Ready { release, path, note: "Installing: SuperImage Studio closes and starts again with the new version.".into() };
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        Err(error) => app.updater.state = UpdateState::Failed(error),
    }
}

/// The window is closing: a waiting update installs now (without starting the app again).
pub fn on_close(app: &mut App) {
    if app.updater.launched || !app.platform.desktop {
        return;
    }
    if let UpdateState::Pending { path, .. } = &app.updater.state {
        app.updater.launched = true;
        if let Err(error) = launch_installer(path, false) {
            log::warn!("{error}");
        }
    }
}

/// The PowerShell script that waits for process `pid` to exit, runs the MSI at `msi` with the
/// progress bar only, and, when `exe` is given and the installation succeeded, starts it. Paths
/// go in single quotes (a quote in them doubled); `Start-Process` does not quote list elements,
/// so the MSI's path carries its own double quotes (Windows paths cannot contain them).
pub fn installer_script(pid: u32, msi: &Path, exe: Option<&Path>) -> String {
    let quoted = |path: &Path| format!("'{}'", path.display().to_string().replace('\'', "''"));
    let msi_argument = format!("'\"{}\"'", msi.display().to_string().replace('\'', "''"));
    let mut script = format!(
        "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; $setup = Start-Process -FilePath 'msiexec.exe' -ArgumentList @('/i', {msi_argument}, '/passive', '/norestart') -Wait -PassThru;"
    );
    if let Some(exe) = exe {
        // 0: installed; 3010: installed, a Windows restart finishes it.
        script.push_str(&format!(" if ($setup.ExitCode -eq 0 -or $setup.ExitCode -eq 3010) {{ Start-Process -FilePath {} }}", quoted(exe)));
    }
    script
}

#[cfg(windows)]
fn launch_installer(msi: &Path, restart: bool) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    /// Leaves a job object the app may run in, so closing the app does not end the installer.
    const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
    let exe = if restart { Some(std::env::current_exe().map_err(|error| format!("Couldn't find the app to start again: {error}"))?) } else { None };
    let script = installer_script(std::process::id(), msi, exe.as_deref());
    let spawn = |flags: u32| {
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .creation_flags(flags)
            .spawn()
    };
    spawn(CREATE_NO_WINDOW | CREATE_BREAKAWAY_FROM_JOB)
        .or_else(|_| spawn(CREATE_NO_WINDOW))
        .map(drop)
        .map_err(|error| format!("Couldn't start the installer for {}: {error}", msi.display()))
}

#[cfg(not(windows))]
fn launch_installer(msi: &Path, _restart: bool) -> Result<(), String> {
    Err(format!("{} installs with the Windows Installer only.", msi.display()))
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
    fn the_installer_waits_for_the_app_and_quotes_paths_with_spaces_and_apostrophes() {
        let msi = Path::new(r"C:\Users\O'Brien\App Data\superimage-0.2.0-windows-x64.msi");
        let exe = Path::new(r"C:\Program Files\SuperImage Studio\superimage.exe");
        let script = installer_script(4242, msi, Some(exe));
        assert!(script.starts_with("Wait-Process -Id 4242"), "first the app exits: {script}");
        assert!(script.contains(r#"'"C:\Users\O''Brien\App Data\superimage-0.2.0-windows-x64.msi"'"#), "one argument, quote doubled: {script}");
        assert!(script.contains("'/passive'") && script.contains("-Wait"), "{script}");
        assert!(script.ends_with(r"Start-Process -FilePath 'C:\Program Files\SuperImage Studio\superimage.exe' }"), "then the app again: {script}");
        assert!(!installer_script(1, msi, None).contains("superimage.exe'"), "closing installs without starting the app again");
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
