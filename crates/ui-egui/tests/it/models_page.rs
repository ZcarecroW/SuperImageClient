//! The Models page, driven through the accessibility tree.

use std::collections::BTreeSet;
use std::sync::Arc;

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{By, Queryable as _};
use serde_json::json;
use superimage_api::MockApi;
use superimage_claude::MockClaude;
use superimage_core::RemoteId;
use superimage_engine::commands as c;
use superimage_engine::{Services, Session, library_database};
use superimage_library::Library;
use superimage_platform::MemoryKeyStore;
use superimage_ui_egui::App;
use superimage_ui_egui::app::Page;
use superimage_ui_egui::theme::Appearance;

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

#[test]
fn styles_and_characters_can_be_narrowed_to_a_category() {
    let mut harness = models(with_images(0));
    harness.get(By::new().role(Role::ListBoxOption).label("Mock General")).click();
    settle(&mut harness);
    harness.run_steps(2);
    assert!(harness.query_by_label("Use style Line art").is_some(), "the style is listed");
    assert!(harness.query_by_label("Use character Anna").is_some(), "the character is listed");
    // The mock files Anna under Female; Male has nobody, so it is not offered as a filter.
    harness.get(By::new().role(Role::Button).label("Female (1)")).click();
    harness.run_steps(2);
    assert!(harness.query_by_label("Use character Anna").is_some(), "Anna is a Female character");
    assert!(harness.query_by_label("Male (0)").is_none() && harness.query_by_label_contains("Male (").is_none(), "empty categories are not offered");
    harness.get(By::new().role(Role::Button).label("Styles (1)")).click();
    harness.run_steps(2);
    assert!(harness.query_by_label("Use style Line art").is_some());
    harness.get(By::new().role(Role::Button).label("All styles (1)")).click();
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
