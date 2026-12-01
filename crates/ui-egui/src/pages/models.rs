//! PLACEHOLDER page: being built.

use egui::Ui;

use crate::app::App;
use crate::icons::Icon;
use crate::widgets;

#[derive(Default)]
pub struct ModelsPage {}

pub fn show(_app: &mut App, ui: &mut Ui) {
    widgets::empty_state(ui, Icon::Models, "Coming next", "The model browser is being built.", None);
}
