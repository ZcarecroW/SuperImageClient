//! SuperImage Studio's egui shell (the only crate that may depend on egui).
//!
//! - `theme`: every colour and size, as tokens. `widgets`: the house controls. `icons`: Nucleo
//!   line icons rasterised per display scaling. `images`: thumbnail and preview textures.
//! - `app`: the state and the frame (title bar, navigation rail, status bar, dialogs, toasts,
//!   the command palette, the control channel). `pages/*`: one module per page.
//! - `menus`: the menu catalog and shortcuts over the engine's command ids.
#![forbid(unsafe_code)]

pub mod app;
pub mod fx;
pub mod gallery;
pub mod i18n;
pub mod icons;
pub mod images;
pub mod menus;
pub mod pages;
pub mod palette;
pub mod theme;
pub mod updater;
pub mod widgets;
pub mod window;

pub use app::{App, Page, Platform, UiState};

/// Reverse-DNS id: the Wayland app id, the desktop file and bundle id.
pub const APP_ID: &str = "io.github.zcarecrow.superimage";
/// The name users see.
pub const APP_NAME: &str = "SuperImage Studio";
/// Where the project lives.
pub const REPOSITORY: &str = "ZcarecroW/SuperImageClient";
