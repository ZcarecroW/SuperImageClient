//! The house widgets on their own: what a field or a slider hands back.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use superimage_ui_egui::{theme, widgets};

fn harness<'a, S: 'a>(state: S, mut draw: impl FnMut(&mut egui::Ui, &mut S) + 'a) -> Harness<'a, S> {
    let mut harness = Harness::builder()
        .with_context_setup(theme::install_fonts)
        .with_size(egui::vec2(400.0, 120.0))
        .build_ui_state(move |ui, state| draw(ui, state), state);
    harness.run();
    harness
}

#[test]
fn a_number_can_be_typed_with_its_decimals_and_emptied_again() {
    let mut harness = harness(Some(4.0), |ui, value: &mut Option<f64>| {
        if let Some(typed) = widgets::number_field(ui, "cfg", *value, "automatic", "CFG scale", 120.0) {
            *value = typed;
        }
        ui.button("Elsewhere").clicked();
    });
    harness.get_by_label("CFG scale").focus();
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    for letter in ["7", ".", "5"] {
        harness.event(egui::Event::Text(letter.into()));
        harness.run();
    }
    assert_eq!(*harness.state(), Some(7.5), "the point on the way does not get lost");
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.event(egui::Event::Text("-".into()));
    harness.run();
    assert_eq!(*harness.state(), Some(7.5), "half a number changes nothing yet");
    harness.event(egui::Event::Text("0,25".into()));
    harness.run();
    assert_eq!(*harness.state(), Some(-0.25), "a decimal comma counts too");
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.key_press(egui::Key::Delete);
    harness.run();
    assert_eq!(*harness.state(), None, "empty is no number");
}

#[test]
fn a_slider_changes_its_value_only_when_it_is_moved_and_then_in_steps_from_its_low_end() {
    // (value, times it reported a change)
    let mut harness = harness((0.47_f32, 0), |ui, (value, changes): &mut (f32, i32)| {
        *changes += i32::from(widgets::slider(ui, value, 0.02..=1.0, 0.1, 200.0, "Strength").changed());
    });
    harness.run_steps(3);
    assert_eq!(*harness.state(), (0.47, 0), "being shown changes nothing");
    harness.get_by_label("Strength").focus();
    harness.run();
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    let (value, changes) = *harness.state();
    assert_eq!((widgets::exact(value), changes), (0.62, 1), "a step up, on the steps 0.02, 0.12, 0.22 …");
}
