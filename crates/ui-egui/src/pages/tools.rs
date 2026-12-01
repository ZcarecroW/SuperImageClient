//! PLACEHOLDER page: being built.

use egui::Ui;

use crate::app::App;
use crate::icons::Icon;
use crate::widgets;

#[derive(Default)]
pub struct ToolsPage {
    input: Option<String>,
}

impl ToolsPage {
    /// Makes a file (or `#id`) the input of the tools.
    pub fn set_input(&mut self, image: String) {
        self.input = Some(image);
    }
}

pub fn show(_app: &mut App, ui: &mut Ui) {
    widgets::empty_state(ui, Icon::Tools, "Coming next", "The tools page is being built.", None);
}
