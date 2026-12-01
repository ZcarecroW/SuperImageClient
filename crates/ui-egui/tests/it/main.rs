//! The shell's one integration binary: the app over a simulated Supermachine, driven through its
//! accessibility tree the way a user (or a screen reader) reaches it.

mod assistant_page;
mod fixture;
mod library_page;
mod models_page;
mod queue_page;
mod settings_page;
mod stats_page;
mod tools_page;

use egui_kittest::kittest::Queryable as _;
use serde_json::json;
use superimage_core::JobState;
use superimage_engine::commands as c;
use superimage_ui_egui::app::Page;

use egui_kittest::Harness;
use fixture::with_images;
use superimage_engine::Session;
use superimage_ui_egui::{App, UiState};

#[test]
fn every_page_draws_and_every_control_has_a_name() {
    let mut harness = harness(with_images(2));
    for page in Page::ALL {
        harness.state_mut().go(page);
        harness.run_steps(3);
    }
    // kittest's accessibility check fails the run when an input has no name.
}

#[test]
fn typing_a_prompt_and_pressing_generate_queues_a_job_that_lands_in_the_library() {
    let mut harness = harness(with_images(0));
    harness.state_mut().run(c::DRAFT_SET_MODEL, json!({"model": "Mock General"}));
    harness.state_mut().run(c::DRAFT_SET, json!({"width": 512, "height": 512}));
    harness.run();
    harness.get_by_label("Describe the picture… (Ctrl+Enter generates)").focus();
    harness.run();
    harness.get_by_label("Describe the picture… (Ctrl+Enter generates)").type_text("a red fox in snow");
    harness.run_steps(2);
    assert_eq!(harness.state().session.draft().prompt, "a red fox in snow");
    harness.get_by_label("Generate").click();
    harness.run_steps(2);
    assert_eq!(harness.state().session.jobs().len(), 1, "one job queued");
    for _ in 0..20 {
        harness.state_mut().session.step_runner();
        harness.run();
    }
    let job = harness.state().session.jobs().pop().unwrap();
    assert!(matches!(job.state, JobState::Done { .. }), "{:?}", job.state);
}

#[test]
fn the_rail_switches_pages_and_the_palette_opens_with_its_shortcut() {
    let mut harness = harness(with_images(0));
    harness.get_by_label("Library (Ctrl+2)").click();
    harness.run();
    assert_eq!(harness.state().ui.page, Page::Library);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    harness.run_steps(2);
    assert!(harness.state().palette.open);
}

#[test]
fn caption_buttons_are_named_for_assistive_technology() {
    if !superimage_ui_egui::window::draws_caption_buttons() {
        return;
    }
    let harness = harness(with_images(0));
    for label in ["Minimize", "Maximize", "Close"] {
        harness.get_by_label(label);
    }
}

#[test]
fn like_the_system_follows_a_change_of_the_system_mode_and_a_chosen_look_wins() {
    use superimage_ui_egui::theme::{Appearance, Mode, Tokens};
    let mut harness = harness(with_images(0));
    let mode = |harness: &egui_kittest::Harness<'_, superimage_ui_egui::App>| Tokens::get(&harness.ctx).mode;
    harness.input_mut().system_theme = Some(egui::Theme::Light);
    harness.run();
    assert_eq!(mode(&harness), Mode::Light);
    harness.input_mut().system_theme = Some(egui::Theme::Dark);
    harness.run();
    assert_eq!(mode(&harness), Mode::Dark);
    harness.state_mut().ui.appearance = Appearance::Light;
    harness.run();
    assert_eq!(mode(&harness), Mode::Light, "a chosen look wins over the system's mode");
}

#[test]
fn spending_above_the_threshold_asks_in_a_dialog_and_generates_on_yes() {
    let mut harness = harness(with_images(0));
    let app = harness.state_mut();
    app.run(c::DRAFT_SET_MODEL, json!({"model": "Mock General"}));
    app.run(c::DRAFT_SET, json!({"prompt": "x", "width": 1024, "height": 1024, "count": 4}));
    app.run(c::SETTINGS_UPDATE, json!({"patch": {"budget": {"confirmAboveCredits": 2}}}));
    app.run(c::GENERATE_RUN, json!({}));
    harness.run_steps(2);
    assert!(harness.state().session.jobs().is_empty(), "nothing is spent before the answer");
    harness.get_by_label("Spend and generate").click();
    harness.run_steps(2);
    assert!(harness.state().dialog.is_none(), "the dialog closed");
    assert_eq!(harness.state().session.jobs().len(), 1, "the confirmed request was queued");
}

fn harness(session: Session) -> Harness<'static, App> {
    let mut harness =
        Harness::builder().with_context_setup(superimage_ui_egui::theme::install_fonts).with_size(egui::vec2(1440.0, 900.0)).build_ui_state(
            |ui, app: &mut App| {
                app.step(&ui.ctx().clone());
                app.draw(ui);
            },
            App::headless(&egui::Context::default(), session, UiState { welcomed: true, ..UiState::default() }),
        );
    harness.run();
    harness
}

/// Runs frames until no background task is left, at most a few seconds. Tasks the app starts
/// on its own (the account, the Claude check) finish at any moment and each asks for a frame, so
/// a frame that does not come to rest is retried instead of failing the test.
fn settle(harness: &mut Harness<'static, App>) {
    let start = std::time::Instant::now();
    loop {
        let _ = harness.try_run();
        let busy = harness.state().session.tasks().any(|task| task.outcome.is_none());
        if !busy || start.elapsed() > std::time::Duration::from_secs(5) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    harness.run_steps(2);
}
