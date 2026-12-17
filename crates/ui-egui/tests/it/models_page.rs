//! The Models page, driven through the accessibility tree.

use std::collections::BTreeSet;
use std::sync::Arc;

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{By, Queryable as _};
use serde_json::json;
use superimage_api::MockApi;
use superimage_claude::MockClaude;
use superimage_core::first_seen::{Listed, START_ORDER_AT};
use superimage_core::{ModelKind, RemoteId};
use superimage_engine::commands as c;
use superimage_engine::{Services, Session, library_database};
use superimage_library::Library;
use superimage_platform::MemoryKeyStore;
use superimage_ui_egui::app::Page;
use superimage_ui_egui::theme::Appearance;
use superimage_ui_egui::{App, UiState};

use super::fixture::{temp_dir, with_images};
use super::harness;
use super::library_page::{render_harness, shot};
use super::settle;

fn models(session: Session) -> Harness<'static, App> {
    let mut harness = harness(session);
    harness.state_mut().go(Page::Models);
    harness.run_steps(2);
    harness
}

/// Like the fixture, with a Claude whose answers the test writes.
fn with_claude(claude: Arc<MockClaude>) -> Session {
    let dir = temp_dir();
    let root = dir.join("library");
    let services = Services {
        api: Arc::new(MockApi::new()),
        library: Arc::new(Library::open(&root, &library_database(&root)).unwrap()),
        claude,
        keys: Arc::new(MemoryKeyStore::default()),
        config_dir: dir.join("config"),
        data_dir: dir.join("data"),
        cli_exe: None,
        persist: false,
        background: false,
        role: superimage_engine::Role::App,
    };
    let mut session = Session::open(services);
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    super::fixture::settle(&mut session);
    session
}

fn advice() -> serde_json::Value {
    json!({"summary": "Mock XL draws finer detail.", "recommendations": [
        {"modelId": "classic-2", "title": "Mock XL", "why": "Sharper product edges at 1024.", "tips": "Plain backgrounds work best."}]})
}

#[test]
fn selecting_a_model_shows_its_detail_and_use_in_create_switches_the_form() {
    let mut harness = models(with_images(0));
    assert_eq!(harness.state().session.draft().model_id, Some(RemoteId::from("classic-1")), "the form starts with another model");
    assert!(harness.query_by_label("Use in Create").is_none(), "no detail before a model is chosen");
    harness.get(By::new().role(Role::ListBoxOption).label("Mock XL")).click();
    harness.run_steps(2);
    assert_eq!(harness.state().session.selection().model, Some(RemoteId::from("classic-2")));
    harness.get_by_label("Example picture of Mock XL");
    harness.run_steps(2);
    harness.get_by_label("Use in Create").click_accesskit();
    harness.run_steps(2);
    assert_eq!(harness.state().session.draft().model_id, Some(RemoteId::from("classic-2")));
    assert_eq!(harness.state().ui.page, Page::Create);
}

/// Opens a section of the model details by its header.
fn open_section(harness: &mut Harness<'static, App>, title: &str) {
    harness.get(By::new().role(Role::Button).label(title)).click_accesskit();
    settle(harness);
    harness.run_steps(2);
}

#[test]
fn styles_and_characters_can_be_narrowed_to_a_category() {
    let mut harness = models(with_images(0));
    harness.get(By::new().role(Role::ListBoxOption).label("Mock General")).click();
    settle(&mut harness);
    harness.run_steps(2);
    open_section(&mut harness, "Styles (LoRA)");
    open_section(&mut harness, "Characters");
    assert!(harness.query_by_label("Use style Line art").is_some(), "the style is listed");
    assert!(harness.query_by_label("Use character Anna").is_some(), "the character is listed");
    // The mock files Anna under Female; Male has nobody, so it is not offered as a filter.
    harness.get(By::new().role(Role::Button).label("Female (1)")).click_accesskit();
    harness.run_steps(2);
    assert!(harness.query_by_label("Use character Anna").is_some(), "Anna is a Female character");
    assert!(harness.query_by_label("Male (0)").is_none() && harness.query_by_label_contains("Male (").is_none(), "empty categories are not offered");
    harness.get(By::new().role(Role::Button).label("Styles (1)")).click_accesskit();
    harness.run_steps(2);
    assert!(harness.query_by_label("Use style Line art").is_some());
    harness.get(By::new().role(Role::Button).label("All styles (1)")).click_accesskit();
    harness.run_steps(2);
    assert!(harness.query_by_label("Use style Line art").is_some());
}

#[test]
fn a_showcase_queues_one_job_per_ticked_model() {
    let mut harness = models(with_images(0));
    assert!(harness.query_by_label("Include Mock General in the showcase").is_none(), "check boxes only in showcase mode");
    harness.get(By::new().role(Role::Button).label("Showcase")).click();
    harness.run_steps(2);
    harness.get_by_label("Include Mock General in the showcase").click();
    harness.run();
    harness.get_by_label("Include Mock XL in the showcase").click();
    harness.run();
    harness.get_by_label("Showcase prompt").focus();
    harness.run();
    harness.get_by_label("Showcase prompt").type_text("a red bicycle");
    harness.run_steps(2);
    harness.get_by_label("Generate showcase").click();
    harness.run_steps(2);
    let jobs = harness.state().session.jobs();
    let titles: BTreeSet<String> = jobs.iter().map(|job| job.model_title.clone()).collect();
    assert_eq!(jobs.len(), 2, "one job per ticked model");
    assert_eq!(titles, BTreeSet::from(["Mock General".to_owned(), "Mock XL".to_owned()]));
    // The bar showed the price of exactly these jobs.
    let queued: superimage_core::Cost = jobs.iter().map(|job| job.estimate.cost).sum();
    harness.get_by_label_contains(&format!("2 models · {}", queued.describe()));
}

#[test]
fn claudes_recommendation_can_be_used_in_create() {
    let claude = Arc::new(MockClaude::default());
    claude.push_structured(advice());
    let mut harness = models(with_claude(claude.clone()));
    harness.get(By::new().role(Role::Button).label("Ask Claude")).click();
    harness.run_steps(2);
    harness.get_by_label("What do you want to make?").focus();
    harness.run();
    harness.get_by_label("What do you want to make?").type_text("product photos on white");
    harness.run_steps(2);
    harness.get_by_label("Ask Claude for a model").click();
    settle(&mut harness);
    assert!(claude.requests().iter().any(|request| request.prompt.contains("product photos on white")), "the goal reached Claude");
    harness.get_by_label("Use Mock XL").click();
    harness.run_steps(2);
    assert_eq!(harness.state().session.draft().model_id, Some(RemoteId::from("classic-2")));
    assert_eq!(harness.state().ui.page, Page::Create);
}

/// A session whose library saw an earlier catalog with Mock General only: Mock XL came later.
fn with_history() -> Session {
    let dir = temp_dir();
    let root = dir.join("library");
    let library = Arc::new(Library::open(&root, &library_database(&root)).unwrap());
    let general = RemoteId::from("classic-1");
    library.record_models_seen(&[Listed { id: &general, title: "Mock General", kind: ModelKind::Classic }], START_ORDER_AT).unwrap();
    let services = Services {
        api: Arc::new(MockApi::new()),
        library,
        claude: Arc::new(MockClaude::default()),
        keys: Arc::new(MemoryKeyStore::default()),
        config_dir: dir.join("config"),
        data_dir: dir.join("data"),
        cli_exe: None,
        persist: false,
        background: false,
        role: superimage_engine::Role::App,
    };
    let mut session = Session::open(services);
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    super::fixture::settle(&mut session);
    session
}

/// The Models page in a window of `size`.
fn models_at(session: Session, size: egui::Vec2) -> Harness<'static, App> {
    let ui = UiState { welcomed: true, page: Page::Models, ..UiState::default() };
    let mut harness =
        Harness::builder().with_context_setup(superimage_ui_egui::theme::install_fonts).with_size(size).with_max_steps(12).build_ui_state(
            |ui, app: &mut App| {
                app.step(&ui.ctx().clone());
                app.draw(ui);
            },
            App::headless(&egui::Context::default(), session, ui),
        );
    harness.run_steps(3);
    harness
}

#[test]
fn newest_comes_first_and_only_a_model_listed_later_is_marked_new() {
    use egui_kittest::kittest::NodeT as _;
    let mut harness = models(with_history());
    let cards: Vec<String> = harness.query_all(By::new().role(Role::ListBoxOption)).filter_map(|node| node.accesskit_node().label()).collect();
    assert_eq!(cards, ["Mock XL", "Mock General", "Mock Premium"], "newest first; the first catalog keeps its start order");
    assert_eq!(harness.query_all(By::new().role(Role::Label).label("New")).count(), 1, "one NEW badge, on Mock XL's card");
    harness.get(By::new().role(Role::ListBoxOption).label("Mock XL")).click();
    harness.run_steps(2);
    assert!(harness.query_by_label("First seen just now, new for 14 more days").is_some(), "the details say when");
    harness.get(By::new().role(Role::ListBoxOption).label("Mock General")).click();
    harness.run_steps(2);
    assert!(harness.query_by_label("Listed before the app started keeping track").is_some());
    assert!(harness.query_by_label_contains("About: The id names this model exactly").is_some(), "Copy id says what the id is for");
}

#[test]
fn details_sections_stay_open_from_model_to_model_and_close_again() {
    let mut harness = models(with_images(0));
    harness.get(By::new().role(Role::ListBoxOption).label("Mock General")).click();
    settle(&mut harness);
    assert!(harness.query_by_label("Use character Anna").is_none(), "characters start closed");
    open_section(&mut harness, "Characters");
    assert!(harness.query_by_label("Use character Anna").is_some());
    // A model without characters, then back: the section is still open.
    harness.get(By::new().role(Role::ListBoxOption).label("Mock XL")).click();
    settle(&mut harness);
    assert!(harness.query(By::new().role(Role::Button).label("Characters")).is_none(), "Mock XL has no characters");
    harness.get(By::new().role(Role::ListBoxOption).label("Mock General")).click();
    settle(&mut harness);
    harness.run_steps(2);
    assert!(harness.query_by_label("Use character Anna").is_some(), "the open section was remembered");
    open_section(&mut harness, "Characters");
    assert!(harness.query_by_label("Use character Anna").is_none(), "and it closes again");
}

#[test]
fn lists_open_in_floating_panels_side_by_side_that_copy_and_close() {
    let mut harness = models(with_images(0));
    harness.get(By::new().role(Role::ListBoxOption).label("Mock General")).click();
    settle(&mut harness);
    open_section(&mut harness, "Styles (LoRA)");
    open_section(&mut harness, "Characters");
    for list in [
        "Open the characters of Mock General as a list",
        "Open the styles of Mock General as a list",
        "Open the characters of Mock General as a list",
    ] {
        harness.get_by_label(list).click_accesskit();
        harness.run_steps(2);
    }
    assert_eq!(harness.state().models.info_titles(), ["Characters of Mock General", "Styles of Mock General"], "asking again opens no copy");
    let characters = harness.get(By::new().role(Role::Window).label("Characters of Mock General")).rect();
    let styles = harness.get(By::new().role(Role::Window).label("Styles of Mock General")).rect();
    assert!(!characters.intersects(styles), "side by side, to compare: {characters:?} {styles:?}");
    let window = harness.ctx.content_rect();
    assert!(window.contains_rect(characters) && window.contains_rect(styles), "inside the app window");
    assert!(harness.query_by_label_contains("Embed code: anna_v1").is_some(), "the panel holds the whole entry");
    harness.get_by_label("Copy Characters of Mock General").click_accesskit();
    harness.step();
    let copied = harness
        .output()
        .platform_output
        .commands
        .iter()
        .any(|command| matches!(command, egui::OutputCommand::CopyText(text) if text.contains("anna_v1")));
    assert!(copied, "Copy puts the panel's text on the clipboard");
    harness.run_steps(2);
    harness.get_by_label("Close Characters of Mock General").click_accesskit();
    harness.run_steps(2);
    assert_eq!(harness.state().models.info_titles(), ["Styles of Mock General"]);
    assert!(harness.query(By::new().role(Role::Window).label("Characters of Mock General")).is_none());
}

#[test]
fn the_filter_bar_keeps_straight_rows_in_the_smallest_window() {
    let mut harness = models_at(with_images(0), egui::vec2(960.0, 600.0));
    let controls = [
        (Role::TextInput, "Search models"),
        (Role::Button, "All"),
        (Role::Button, "Classic"),
        (Role::Button, "Premium"),
        (Role::Button, "Video"),
        (Role::ComboBox, "Category"),
        (Role::Button, "img2img"),
        (Role::Button, "LoRA"),
        (Role::Button, "Character"),
        (Role::Button, "Starred"),
        (Role::ComboBox, "Sort models"),
        (Role::Button, "Showcase"),
        (Role::Button, "Ask Claude"),
        (Role::Button, "Refresh models"),
    ];
    let pad = superimage_ui_egui::theme::Tokens::get(&harness.ctx).space.pad_panel;
    for selected in [false, true] {
        if selected {
            harness.get(By::new().role(Role::ListBoxOption).label("Mock General")).click();
            settle(&mut harness);
            harness.run_steps(3);
        }
        // The work area ends at the details panel (its content starts one padding in), else at
        // the window's edge.
        let end = if selected { harness.get_by_label("Use in Create").rect().left() - pad } else { harness.ctx.content_rect().right() };
        let rects: Vec<(&str, egui::Rect)> =
            controls.iter().map(|(role, name)| (*name, harness.get(By::new().role(*role).label(name)).rect())).collect();
        let mut rows: Vec<f32> = Vec::new();
        for (name, rect) in &rects {
            // Nothing scrolls sideways or hides under the details panel.
            assert!(rect.right() <= end - pad + 1.0, "{name} is cut off at {end} (details shown: {selected}): {rect:?}");
            if !rows.iter().any(|row| (row - rect.center().y).abs() < 1.0) {
                rows.push(rect.center().y);
            }
            // Controls side by side share one centre line: no steps.
            for (other, beside) in &rects {
                if rect.y_range().intersects(beside.y_range()) {
                    assert!((rect.center().y - beside.center().y).abs() < 1.0, "{name} and {other} form a step (details shown: {selected})");
                }
            }
        }
        assert!(rows.len() <= 4, "the filters wrapped into {} rows (details shown: {selected}): {rows:?}", rows.len());
    }
}

#[test]
#[ignore = "renders PNGs to look at; needs an offscreen GPU and SUPERIMAGE_SNAPSHOT_DIR"]
fn models_states_for_eyes() {
    if std::env::var_os("SUPERIMAGE_SNAPSHOT_DIR").is_none() {
        return;
    }
    let claude = Arc::new(MockClaude::default());
    claude.push_structured(advice());
    let mut harness = render_harness(with_claude(claude), Page::Models, Appearance::Dark, [1440.0, 900.0]);
    harness.state_mut().run(c::MODELS_SET_NOTE, json!({"model": "classic-1", "rating": 4, "notes": "Good all-rounder."}));
    harness.get(By::new().role(Role::ListBoxOption).label("Mock General")).click();
    harness.run();
    settle(&mut harness);
    shot(&mut harness, "models-detail.png");
    harness.get(By::new().role(Role::Button).label("Showcase")).click();
    harness.run();
    harness.get_by_label("Include Mock General in the showcase").click();
    harness.run();
    harness.get_by_label("Include Mock Premium in the showcase").click();
    harness.get(By::new().role(Role::Button).label("Ask Claude")).click();
    harness.run();
    harness.state_mut().run(c::CLAUDE_ADVISE, json!({"goal": "product photos on white"}));
    settle(&mut harness);
    shot(&mut harness, "models-showcase-advisor.png");
    harness.get(By::new().role(Role::ListBoxOption).label("Mock Premium")).click();
    shot(&mut harness, "models-premium.png");

    let mut harness = render_harness(with_images(0), Page::Models, Appearance::Dark, [960.0, 600.0]);
    harness.get(By::new().role(Role::ListBoxOption).label("Mock General")).click();
    harness.run();
    settle(&mut harness);
    shot(&mut harness, "models-minimum.png");

    let mut harness = render_harness(with_images(0), Page::Models, Appearance::Light, [1440.0, 900.0]);
    harness.get(By::new().role(Role::ListBoxOption).label("Mock XL")).click();
    shot(&mut harness, "models-light.png");
}
