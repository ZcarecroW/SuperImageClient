//! Operating-system services without a UI framework (layer 1): the keychain for API keys,
//! per-user folders, desktop notifications, the clipboard (images and files), opening URLs and
//! files (default app, a chosen program, the system's "Open with"), showing files in the file
//! manager, dragging files out of the window, finding executables, and atomic file writes. See the
//! `rust-desktop-integrations` and `desktop-file-handoff` skills.
//!
//! Functions that talk to the desktop (`notify`, `open_url`, `open_path`, `open_with_chooser`,
//! `open_with_program`, `reveal`, `reveal_files`) return at once and do the slow part on a
//! short-lived thread, so they are safe to call from the UI thread. Keychain and clipboard calls
//! are synchronous: they are quick on Windows and macOS, but on Linux the Secret Service may show
//! an unlock prompt, so call the keychain off the UI thread. `start_drag` must run on the UI
//! thread (and blocks there on Windows until the drop).
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod clipboard;
mod dirs;
mod drag;
mod exe;
mod files;
mod keys;
mod launch;
mod notification;

pub use clipboard::{copy_files, copy_image, paste_image};
pub use dirs::{AppDirs, app_dirs};
pub use drag::{DRAG_PREVIEW_EDGE, DRAG_SUPPORTED, DragError, DragOutcome, start_drag};
pub use exe::{current_exe_sibling, find_on_path};
pub use files::{random_id, write_atomic};
pub use keys::{KeyBackend, KeyError, KeyStore, MemoryKeyStore, OsKeyStore, keystore};
pub use launch::{AppChoice, MAX_REVEAL_WINDOWS, candidate_apps, open_path, open_url, open_with_chooser, open_with_program, reveal, reveal_files};
pub use notification::notify;

/// The keychain service name entries are stored under.
pub const KEYCHAIN_SERVICE: &str = "io.github.zcarecrow.superimage";
/// Overrides the folder for settings (`SUPERIMAGE_CONFIG_DIR`); empty means "use a temporary,
/// isolated folder" is NOT supported: an empty value is ignored.
pub const ENV_CONFIG_DIR: &str = "SUPERIMAGE_CONFIG_DIR";
/// Overrides the folder for the database and caches.
pub const ENV_DATA_DIR: &str = "SUPERIMAGE_DATA_DIR";
/// An API key from the environment wins over the keychain (scripts, CI).
pub const ENV_API_KEY: &str = "SUPERIMAGE_API_KEY";
/// The app's identity towards the OS: the Windows AppUserModelID notifications are credited to,
/// the macOS bundle identifier, and the Linux desktop-entry name.
pub const APP_ID: &str = "io.github.zcarecrow.superimage";
/// The app's display name (Linux notifications, the default library folder).
pub const APP_NAME: &str = "SuperImage Studio";
