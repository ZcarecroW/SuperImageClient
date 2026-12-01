//! PLACEHOLDER page: being built.

use egui::Ui;

use crate::app::App;
use crate::icons::Icon;
use crate::widgets;

#[derive(Default)]
pub struct StatsPage {}

pub fn show(_app: &mut App, ui: &mut Ui) {
    widgets::empty_state(ui, Icon::Stats, "Coming next", "The usage page is being built.", None);
}
