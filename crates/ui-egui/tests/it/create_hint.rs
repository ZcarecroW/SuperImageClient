//! Create's hint under the image count when the model makes fewer images per request than asked.

use egui_kittest::kittest::Queryable as _;
use serde_json::json;
use superimage_core::ComposeMode;
use superimage_engine::commands as c;
use superimage_ui_egui::app::Page;
use superimage_ui_egui::pages::create::split_hint_text;

#[test]
fn the_hint_names_the_model_its_limit_and_the_jobs() {
    let single = split_hint_text("Supermachine Vega", 2, 4, ComposeMode::Single);
    assert_eq!(single.as_deref(), Some("Vega makes at most 2 at once: 4 images run as 2 jobs"));
    let batch = split_hint_text("Supermachine Vega", 2, 3, ComposeMode::Batch).unwrap();
    assert!(batch.contains("each request of 3 images runs as 2 jobs"), "{batch}");
    let one = split_hint_text("Slow", 1, 3, ComposeMode::Single).unwrap();
    assert!(one.contains("one image at a time") && one.contains("3 jobs"), "{one}");
    assert_eq!(split_hint_text("Supermachine Vega", 2, 2, ComposeMode::Single), None, "one job makes them all");
}

#[test]
fn a_learned_per_model_limit_shows_the_split_under_the_image_count() {
    let (mut session, api) = crate::fixture::with_api();
    api.set_max_count("Mock General", 2);
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    session.execute(c::DRAFT_SET, &json!({"prompt": "a lighthouse", "width": 512, "height": 512, "count": 4})).unwrap();
    let mut harness = crate::harness(session);
    harness.state_mut().go(Page::Create);
    harness.run();
    assert!(harness.query_by_label_contains("at once").is_none(), "nothing is known about the limit yet");

    // The API refuses the first request for its size; the app learns the limit and splits it.
    harness.state_mut().run(c::GENERATE_RUN, json!({}));
    for _ in 0..60 {
        harness.state_mut().session.step_runner();
        harness.run();
    }
    harness.get_by_label("Mock General makes at most 2 at once: 4 images run as 2 jobs");

    // Two images fit one request: no hint.
    harness.state_mut().run(c::DRAFT_SET, json!({"count": 2}));
    harness.run();
    assert!(harness.query_by_label_contains("at once").is_none(), "two fit one request");

    // The limit belongs to its model: another model makes four at once.
    harness.state_mut().run(c::DRAFT_SET_MODEL, json!({"model": "Mock XL"}));
    harness.state_mut().run(c::DRAFT_SET, json!({"count": 4}));
    harness.run();
    assert!(harness.query_by_label_contains("at once").is_none(), "Mock XL has no limit");
}

/// The prompt box at its narrowest (the smallest window, a picture's details floating beside
/// it): every helper stays reachable, as a chip or under "More", no chip runs past the box, and
/// the price stays beside Generate.
#[test]
fn the_narrow_prompt_box_keeps_every_helper_and_the_price_beside_generate() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::By;
    let mut harness = smallest_create(crate::fixture::with_images(4));
    harness.state_mut().run("library.select", json!({"ids": [1], "focus": 1}));
    harness.state_mut().ui.show_inspector = true;
    harness.run_steps(4);
    let generate = harness.get(By::new().role(Role::Button).label("Generate")).rect();
    let beside =
        harness.query_all(By::new().label_contains("credit")).filter(|node| (node.rect().center().y - generate.center().y).abs() < 1.0).count();
    assert_eq!(beside, 1, "the price sits on Generate's row");
    let helpers = ["Avoid", "Snippets", "Ideas", "Improve", "Translate"];
    let (shown, hidden): (Vec<&str>, Vec<&str>) = helpers.iter().partition(|name| harness.query(By::new().role(Role::Button).label(name)).is_some());
    for name in &shown {
        let chip = harness.get(By::new().role(Role::Button).label(name)).rect();
        assert!(chip.right() <= generate.right() + 0.5, "{name} runs past the prompt box: {chip:?}");
    }
    // The test is about the narrow box: there all five do not fit.
    assert!(!hidden.is_empty(), "all helpers fit, so the box was not narrow");
    harness.get_by_label("More prompt helpers").click();
    harness.run_steps(2);
    for name in hidden {
        assert!(harness.query(By::new().label(name)).is_some(), "{name} is neither a chip nor under More");
    }
}

/// Create in the smallest window the app allows.
fn smallest_create(session: superimage_engine::Session) -> egui_kittest::Harness<'static, superimage_ui_egui::App> {
    use superimage_ui_egui::{App, UiState};
    let state = UiState { welcomed: true, page: Page::Create, ..UiState::default() };
    let mut harness = egui_kittest::Harness::builder()
        .with_context_setup(superimage_ui_egui::theme::install_fonts)
        .with_size(egui::vec2(960.0, 600.0))
        .with_max_steps(12)
        .build_ui_state(
            |ui, app: &mut App| {
                app.step(&ui.ctx().clone());
                app.draw(ui);
            },
            App::headless(&egui::Context::default(), session, state),
        );
    harness.run_steps(2);
    harness
}

/// The prompt box floats over the feed: scrolled to its end, the feed's last row sits clear
/// above the box, also when the box grows (here by the negative prompt).
#[test]
fn the_last_row_of_the_feed_scrolls_clear_of_the_prompt_box() {
    use egui::accesskit::Role;
    use egui_kittest::kittest::By;
    let mut harness = smallest_create(crate::fixture::with_images(4));
    harness.get(By::new().role(Role::Button).label("Avoid")).click();
    harness.run_steps(3);
    for _ in 0..8 {
        harness.query_all(By::new().role(Role::ListBoxOption)).next().expect("the feed shows the pictures").scroll_down();
        harness.run_steps(2);
    }
    let last = harness.query_all(By::new().role(Role::ListBoxOption)).map(|tile| tile.rect().bottom()).fold(f32::MIN, f32::max);
    let prompt = harness.get_by_label("Describe the picture… (Ctrl+Enter generates)").rect();
    assert!(harness.query_by_label_contains("Negative prompt").is_some(), "the box grew by the negative prompt");
    assert!(last < prompt.top(), "the last row ({last}) stays under the prompt box (its field starts at {})", prompt.top());
}
