//! PLACEHOLDER page: being built.

use egui::Ui;

use crate::app::App;
use crate::icons::Icon;
use crate::widgets;

#[derive(Default)]
pub struct SettingsPage {}

pub fn show(_app: &mut App, ui: &mut Ui) {
    widgets::empty_state(ui, Icon::Settings, "Coming next", "The settings page is being built.", None);
}
