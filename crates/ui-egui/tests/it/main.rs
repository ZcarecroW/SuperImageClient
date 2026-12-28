//! The shell's one integration binary: the app over a simulated Supermachine, driven through its
//! accessibility tree the way a user (or a screen reader) reaches it.

mod assistant_page;
mod cloud_sync;
mod create_hint;
mod fixture;
mod hiccup;
mod library_page;
mod mishaps;
mod models_page;
mod queue_page;
mod settings_page;
mod stats_page;
mod tools_page;
mod widgets;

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
    // Two accounts: every account card repeats its buttons.
    assert!(harness.state_mut().run(c::PROFILE_ADD, json!({"name": "Second", "key": "sk-second-000000"})).is_some());
    for page in Page::ALL {
        harness.state_mut().go(page);
        harness.run_steps(3);
        assert_eq!(duplicate_control_names(&harness), Vec::<String>::new(), "on {page:?}");
    }
    // The Create form changes with its mode.
    harness.state_mut().go(Page::Create);
    for mode in ["single", "batch", "grid"] {
        harness.state_mut().run(c::DRAFT_SET, json!({"mode": mode}));
        harness.run_steps(3);
        assert_eq!(duplicate_control_names(&harness), Vec::<String>::new(), "in {mode} mode");
    }
    // The advanced settings: two image slots, each with its own picker.
    harness.state_mut().run(c::DRAFT_SET, json!({"mode": "single"}));
    harness.run();
    harness.get_by_label("Advanced").click();
    harness.run_steps(3);
    let steps = egui_kittest::kittest::By::new().role(egui::accesskit::Role::Slider).label("Steps");
    assert!(harness.query(steps).is_some(), "the advanced settings opened");
    assert_eq!(duplicate_control_names(&harness), Vec::<String>::new(), "with the advanced settings open");
    // With both grid axes chosen, each gets its own values field.
    let axes = json!({"grid": {"x": {"kind": "seed", "values": ["1", "2"]}, "y": {"kind": "guidance", "values": ["4", "9"]}}});
    assert!(harness.state_mut().run(c::DRAFT_SET, axes).is_some());
    harness.run_steps(3);
    assert_eq!(duplicate_control_names(&harness), Vec::<String>::new(), "with both grid axes");
    // kittest's accessibility check fails the run when an input has no name.
}

/// Controls that share a name on screen: a screen reader cannot tell them apart (and kittest's
/// get_by_label cannot either).
fn duplicate_control_names(harness: &Harness<'static, App>) -> Vec<String> {
    use egui::accesskit::Role;
    use egui_kittest::kittest::{By, NodeT as _};
    let mut seen = std::collections::BTreeMap::<String, usize>::new();
    for node in harness.query_all(By::new()) {
        let node = node.accesskit_node();
        let control = matches!(
            node.role(),
            Role::Button
                | Role::CheckBox
                | Role::Switch
                | Role::RadioButton
                | Role::TextInput
                | Role::MultilineTextInput
                | Role::PasswordInput
                | Role::SearchInput
                | Role::Slider
                | Role::SpinButton
                | Role::ComboBox
                | Role::Tab
                | Role::Link
        );
        if let Some(name) = node.label().filter(|name| control && !name.is_empty()) {
            *seen.entry(name).or_default() += 1;
        }
    }
    seen.into_iter().filter(|(_, count)| *count > 1).map(|(name, count)| format!("{name} ×{count}")).collect()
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
fn over_the_monthly_limit_the_window_asks_and_this_time_anyway_lets_one_through() {
    let mut harness = harness(with_images(0));
    let app = harness.state_mut();
    app.run(c::DRAFT_SET_MODEL, json!({"model": "Mock General"}));
    app.run(c::DRAFT_SET, json!({"prompt": "x", "width": 512, "height": 512, "count": 1}));
    app.run(c::SETTINGS_UPDATE, json!({"patch": {"budget": {"monthlyCredits": 0.5}}}));
    app.run(c::GENERATE_RUN, json!({}));
    harness.run_steps(2);
    assert!(harness.state().session.jobs().is_empty(), "nothing is spent before the answer");
    harness.get_by_label_contains("this month's limit of 0.5 credits");
    harness.get_by_label("Cancel").click();
    harness.run_steps(2);
    assert!(harness.state().dialog.is_none() && harness.state().session.jobs().is_empty(), "Cancel spends nothing");
    harness.state_mut().run(c::GENERATE_RUN, json!({}));
    harness.run_steps(2);
    harness.get_by_label("This time anyway").click();
    harness.run_steps(2);
    assert_eq!(harness.state().session.jobs().len(), 1, "the one request went through");
    harness.state_mut().run(c::GENERATE_RUN, json!({}));
    harness.run_steps(2);
    assert!(harness.state().dialog.is_some(), "the next one asks again");
    assert_eq!(harness.state().session.jobs().len(), 1);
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
    harness_with(session, UiState { welcomed: true, ..UiState::default() })
}

fn harness_with(session: Session, ui: UiState) -> Harness<'static, App> {
    harness_at(session, ui, 0.25)
}

/// `step`: the seconds between two frames.
fn harness_at(session: Session, ui: UiState, step: f32) -> Harness<'static, App> {
    let mut harness =
        // Tasks the app starts on its own (account, catalog, styles) finish at any moment and
        // each asks for a frame: allow a few more frames than kittest's default to settle.
        Harness::builder()
            .with_context_setup(superimage_ui_egui::theme::install_fonts)
            .with_size(egui::vec2(1440.0, 900.0))
            .with_max_steps(12)
            .with_step_dt(step)
            .build_ui_state(
            |ui, app: &mut App| {
                app.step(&ui.ctx().clone());
                app.draw(ui);
            },
            App::headless(&egui::Context::default(), session, ui),
        );
    harness.run();
    harness
}

#[test]
fn undo_takes_back_and_both_redo_shortcuts_put_it_back() {
    let mut harness = harness(with_images(0));
    harness.state_mut().run(c::DRAFT_SET, json!({"prompt": "first"}));
    harness.state_mut().run(c::DRAFT_SET, json!({"prompt": "second"}));
    harness.run();
    let prompt = |harness: &Harness<'static, App>| harness.state().session.draft().prompt.clone();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    assert_eq!(prompt(&harness), "first");
    // Ctrl+Y is the Windows and Linux habit; macOS has only Cmd+Shift+Z.
    if !cfg!(target_os = "macos") {
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Y);
        harness.run();
        assert_eq!(prompt(&harness), "second", "Ctrl+Y redoes");
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        harness.run();
        assert_eq!(prompt(&harness), "first");
    }
    harness.key_press_modifiers(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::Z);
    harness.run();
    assert_eq!(prompt(&harness), "second", "Ctrl+Shift+Z redoes");
}

#[test]
fn the_welcome_dialog_stores_a_key_only_after_supermachine_accepts_it() {
    let mut harness = harness_with(fixture::without_key(), UiState::default());
    harness.get_by_label("API key").focus();
    harness.get_by_label("API key").type_text("sk-bad-1234567890");
    harness.run();
    harness.get_by_label("Start").click();
    settle(&mut harness);
    assert!(harness.state().dialog.is_some(), "a refused key keeps the dialog open");
    assert!(harness.query_by_label_contains("does not accept this key").is_some(), "and says why");
    assert!(harness.state().session.settings().profiles.is_empty(), "nothing was stored");

    harness.get_by_label("API key").focus();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.get_by_label("API key").type_text("sk-good-1234567890");
    harness.run();
    assert!(harness.query_by_label_contains("does not accept this key").is_none(), "typing another key clears the error");
    harness.get_by_label("Start").click();
    settle(&mut harness);
    assert!(harness.state().dialog.is_none(), "an accepted key closes the dialog");
    assert_eq!(harness.state().session.settings().profiles.len(), 1);
    assert!(harness.state().session.has_key());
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

#[test]
fn fields_show_what_the_form_holds_after_a_change_from_elsewhere() {
    use egui_kittest::kittest::NodeT as _;
    let mut harness = harness(with_images(0));
    harness.state_mut().run(c::DRAFT_SET_MODEL, json!({"model": "Mock General"}));
    harness.state_mut().run(c::DRAFT_SET, json!({"seed": 111}));
    harness.run_steps(2);
    let seed = egui_kittest::kittest::By::new().role(egui::accesskit::Role::TextInput).label("Seed");
    assert_eq!(harness.get(seed.clone()).accesskit_node().value().as_deref(), Some("111"));
    // A remix, an undo or a script changes the seed while the field is not being typed in.
    harness.state_mut().run(c::DRAFT_SET, json!({"seed": 222}));
    harness.run_steps(2);
    assert_eq!(harness.get(seed).accesskit_node().value().as_deref(), Some("222"));
}

#[test]
fn the_title_bar_offers_system_light_and_dark_as_three_buttons_with_the_one_in_effect_marked() {
    use egui_kittest::kittest::NodeT as _;
    use superimage_ui_egui::theme::Appearance;
    let mut harness = harness(with_images(0));
    let names =
        [("Appearance: like the system", Appearance::System), ("Appearance: light", Appearance::Light), ("Appearance: dark", Appearance::Dark)];
    for (name, appearance) in [names[1], names[2], names[0]] {
        harness.get_by_label(name).click();
        harness.run_steps(2);
        assert_eq!(harness.state().ui.appearance, appearance, "{name}");
        for (other, _) in names {
            // egui reports a selected button as toggled on (a pressed toggle button).
            let marked = harness.get_by_label(other).accesskit_node().toggled() == Some(egui::accesskit::Toggled::True);
            assert_eq!(marked, other == name, "only {name} is marked, {other} is {marked}");
        }
    }
}

#[test]
fn a_downloaded_update_offers_a_restart_in_the_title_bar_that_waits_for_the_queue() {
    use superimage_api::updates::Release;
    use superimage_ui_egui::updater::UpdateState;
    let mut harness = harness(with_images(0));
    assert!(harness.query_by_label_contains("Restart to update").is_none(), "nothing waits: no button");
    let release = Release { tag: "v9.0.0".into(), version: "9.0.0".into(), ..Release::default() };
    harness.state_mut().updater.set_state(UpdateState::Pending { release, path: std::env::temp_dir().join("superimage-9.0.0-windows-x64.msi") });
    // A job waits in the queue (the runner is not stepped).
    harness.state_mut().run(c::DRAFT_SET_MODEL, json!({"model": "Mock General"}));
    harness.state_mut().run(c::DRAFT_SET, json!({"prompt": "a fox", "width": 512, "height": 512, "count": 1}));
    harness.state_mut().run(c::GENERATE_RUN, json!({}));
    harness.run_steps(2);
    harness.get_by_label("Restart to update to version 9.0.0").click();
    harness.run_steps(2);
    assert_eq!(harness.state().updater.pending(), Some("9.0.0"), "the restart waits while jobs are queued");
    assert!(harness.query_by_label_contains("waits for the queue").is_some(), "and says why");
}

#[test]
fn installing_updates_automatically_is_a_setting_that_needs_the_check() {
    let mut harness = harness(with_images(0));
    harness.state_mut().settings.open(superimage_ui_egui::pages::settings::Section::Updates);
    harness.state_mut().go(Page::Settings);
    harness.run_steps(3);
    assert!(harness.state().session.settings().updates.auto_install, "on by default");
    harness.get_by_label("Install updates automatically").click();
    harness.run_steps(2);
    assert!(!harness.state().session.settings().updates.auto_install);
}
