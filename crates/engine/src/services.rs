//! What the session talks to: the API, the library, Claude, the keychain, and where files live.
//! The desktop app and the CLI fill this with real services; tests with mocks.

use std::path::PathBuf;
use std::sync::Arc;

use superimage_api::Api;
use superimage_claude::ClaudeRunner;
use superimage_library::Library;
use superimage_platform::KeyStore;

use crate::ownership::Role;

#[derive(Clone)]
pub struct Services {
    pub api: Arc<dyn Api>,
    pub library: Arc<Library>,
    pub claude: Arc<dyn ClaudeRunner>,
    pub keys: Arc<dyn KeyStore>,
    /// `settings.json` lives here.
    pub config_dir: PathBuf,
    /// `workspace.json` lives here.
    pub data_dir: PathBuf,
    /// The `superimage-cli` executable, for agent runs that need the MCP server.
    pub cli_exe: Option<PathBuf>,
    /// Write settings and the workspace to disk (off in tests).
    pub persist: bool,
    /// Start the queue runner and watch-folder threads (off in tests that step manually).
    pub background: bool,
    /// Who this session belongs to: decides whether it looks after the saved queue.
    pub role: Role,
}

/// Wraps the Claude runner so every answer's price reaches the session (Usage page, Claude page).
pub(crate) struct Metered {
    pub(crate) inner: Arc<dyn ClaudeRunner>,
    pub(crate) events: std::sync::mpsc::Sender<crate::events::Event>,
}

impl Metered {
    fn report(&self, response: &superimage_claude::ClaudeResponse) {
        let feature = FEATURE.with(std::cell::Cell::get);
        let _ = self.events.send(crate::events::Event::ClaudeSpent(response.cost_usd.max(0.0), feature));
    }
}

thread_local! {
    /// The Claude feature the current worker thread runs, so [`Metered`] can book an answer's
    /// price to it. Set by `Session::start_task` on every task thread (a fresh thread per task).
    static FEATURE: std::cell::Cell<Option<superimage_core::ClaudeTask>> = const { std::cell::Cell::new(None) };
}

/// Marks the current worker thread as running `feature` (or none).
pub(crate) fn meter_as(feature: Option<superimage_core::ClaudeTask>) {
    FEATURE.with(|current| current.set(feature));
}

impl ClaudeRunner for Metered {
    fn check(&self) -> Result<(PathBuf, String), superimage_claude::ClaudeError> {
        self.inner.check()
    }

    fn run(
        &self,
        request: &superimage_claude::ClaudeRequest,
        cancel: &std::sync::atomic::AtomicBool,
    ) -> Result<superimage_claude::ClaudeResponse, superimage_claude::ClaudeError> {
        let response = self.inner.run(request, cancel)?;
        self.report(&response);
        Ok(response)
    }

    fn run_streaming(
        &self,
        request: &superimage_claude::ClaudeRequest,
        cancel: &std::sync::atomic::AtomicBool,
        on_event: &mut dyn FnMut(superimage_claude::StreamEvent),
    ) -> Result<superimage_claude::ClaudeResponse, superimage_claude::ClaudeError> {
        let response = self.inner.run_streaming(request, cancel, on_event)?;
        self.report(&response);
        Ok(response)
    }
}

/// Where the library's index lives inside a library folder.
pub fn library_database(root: &std::path::Path) -> PathBuf {
    root.join(".superimage").join("library.sqlite")
}

/// How the real services are put together (desktop app and CLI).
pub struct RealOptions {
    /// The `superimage-cli` executable, for agent runs.
    pub cli_exe: Option<PathBuf>,
    /// Start the queue runner thread.
    pub background: bool,
    pub role: Role,
}

/// Notes `folder` as the library in the settings, for a start that cannot open the one there (a
/// drive that is not connected any more).
pub fn use_library_folder(folder: &std::path::Path) -> Result<(), String> {
    let file = superimage_platform::app_dirs().config.join("settings.json");
    let mut settings = match std::fs::read(&file) {
        Ok(bytes) => superimage_core::Settings::from_json(&bytes).map_err(|error| format!("The settings could not be read: {error}"))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => superimage_core::Settings::default(),
        Err(error) => return Err(format!("The settings could not be read: {error}")),
    };
    settings.library.dir = folder.to_string_lossy().into_owned();
    superimage_platform::write_atomic(&file, &settings.to_json()).map_err(|error| format!("The settings could not be saved: {error}"))
}

/// The services of a real run: the folders from the OS (and `SUPERIMAGE_*` overrides), the
/// library where the settings say, the HTTP client, the Claude CLI and the keychain.
pub fn real(options: RealOptions) -> Result<Services, String> {
    let dirs = superimage_platform::app_dirs();
    let settings =
        std::fs::read(dirs.config.join("settings.json")).ok().and_then(|bytes| superimage_core::Settings::from_json(&bytes).ok()).unwrap_or_default();
    let root = if settings.library.dir.trim().is_empty() { dirs.default_library.clone() } else { PathBuf::from(settings.library.dir.trim()) };
    std::fs::create_dir_all(&root).map_err(|error| format!("Couldn't create the library folder {}: {error}", root.display()))?;
    std::fs::create_dir_all(&dirs.data).map_err(|error| format!("Couldn't create {}: {error}", dirs.data.display()))?;
    let library =
        Library::open(&root, &library_database(&root)).map_err(|error| format!("Couldn't open the library in {}: {error}", root.display()))?;
    let claude_path = Some(settings.claude.cli_path.trim()).filter(|path| !path.is_empty()).map(PathBuf::from);
    Ok(Services {
        api: Arc::new(superimage_api::HttpApi::new(superimage_api::ApiConfig::default())),
        library: Arc::new(library),
        claude: Arc::new(superimage_claude::ClaudeCli::new(claude_path)),
        keys: superimage_platform::keystore(),
        config_dir: dirs.config,
        data_dir: dirs.data,
        cli_exe: options.cli_exe,
        persist: true,
        background: options.background,
        role: options.role,
    })
}
