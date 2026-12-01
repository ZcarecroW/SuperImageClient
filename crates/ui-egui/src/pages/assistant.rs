//! PLACEHOLDER page: being built.

use egui::Ui;

use crate::app::App;
use crate::icons::Icon;
use crate::widgets;

#[derive(Default)]
pub struct AssistantPage {}

pub fn show(_app: &mut App, ui: &mut Ui) {
    widgets::empty_state(ui, Icon::Claude, "Coming next", "The Claude page is being built.", None);
}
