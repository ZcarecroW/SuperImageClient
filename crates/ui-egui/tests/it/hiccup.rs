//! What the window shows and does while Supermachine or its file server hangs.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use egui_kittest::kittest::Queryable as _;
use serde_json::json;
use superimage_api::{ApiError, Health, MockApi, Outage};
use superimage_engine::commands as c;
use superimage_ui_egui::app::Page;
use superimage_ui_egui::images::ImageCache;
use superimage_ui_egui::theme::Appearance;

use super::fixture;
use super::library_page::{render_harness, shot};

#[test]
fn the_window_says_when_supermachine_does_not_answer_and_when_it_is_slow() {
    let (session, api) = fixture::with_api();
    let mut harness = super::harness(session);
    harness.state_mut().go(Page::Queue);
    harness.run_steps(2);
    assert!(harness.query_by_label_contains("not answering").is_none());
    let error = "Supermachine did not answer: the answer took too long".to_owned();
    api.set_health(Health { outage: Some(Outage { since: 1, error: error.clone() }), waiting: None });
    harness.run_steps(2);
    assert!(harness.query_by_label("Supermachine not answering: open the queue").is_some());
    assert!(harness.query_all_by_label_contains(&error).next().is_some(), "the queue says why it waits");
    api.set_health(Health { outage: None, waiting: Some(Duration::from_secs(3)) });
    harness.run_steps(2);
    assert!(harness.query_by_label_contains("open the queue").is_none(), "three seconds are nothing to talk about");
    api.set_health(Health { outage: None, waiting: Some(Duration::from_secs(14)) });
    harness.run_steps(2);
    assert!(harness.query_by_label("Supermachine is slow · 14 s: open the queue").is_some());
}

#[test]
fn styles_that_cannot_be_loaded_are_asked_for_once_and_again_on_a_click() {
    let (session, api) = fixture::with_api();
    api.fail_reads(Some(ApiError::NoAnswer("the answer took too long".into())));
    let mut harness = super::harness(session);
    harness.state_mut().run(c::DRAFT_SET_MODEL, json!({"model": "Mock General"}));
    harness.state_mut().go(Page::Create);
    let asked = |harness: &egui_kittest::Harness<'_, superimage_ui_egui::App>| {
        harness.state().session.tasks().filter(|task| task.label == "Loading LoRA styles").count()
    };
    for _ in 0..20 {
        super::settle(&mut harness);
    }
    assert_eq!(asked(&harness), 1, "a failed request is not repeated every frame");
    api.fail_reads(None);
    harness.get_by_label("Load the styles again").click();
    for _ in 0..5 {
        super::settle(&mut harness);
    }
    assert_eq!(asked(&harness), 2);
    assert!(harness.query_by_label("Load the styles again").is_none(), "they are here now");
}

#[test]
fn web_pictures_that_hang_do_not_keep_the_librarys_own_from_showing() {
    let (mut session, api) = fixture::with_api();
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    session.execute(c::DRAFT_SET, &json!({"prompt": "x", "width": 512, "height": 512})).unwrap();
    session.execute(c::GENERATE_RUN, &json!({})).unwrap();
    for _ in 0..20 {
        session.step_runner();
        session.pump();
    }
    let id = session.library().latest_id().unwrap().expect("a picture in the library");
    let release = Arc::new(AtomicBool::new(false));
    let held = release.clone();
    api.set_pictures(Box::new(move |_| {
        while !held.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(5));
        }
        superimage_api::MOCK_PNG.to_vec()
    }));
    let ctx = egui::Context::default();
    let shared: Arc<MockApi> = api;
    let mut images = ImageCache::new(session.library().clone(), shared, fixture::temp_dir(), ctx.clone());
    for index in 0..40 {
        images.web(&format!("https://files.example/{index}.png"));
    }
    std::thread::sleep(Duration::from_millis(100));
    let shown = wait(&mut images, &ctx, |images| images.thumb(id).is_some());
    release.store(true, Ordering::Relaxed);
    assert!(shown, "the picture on this computer shows while 40 web pictures hang");
    assert!(wait(&mut images, &ctx, |images| images.web("https://files.example/3.png").is_some()), "and they show once the server answers");
}

fn wait(images: &mut ImageCache, ctx: &egui::Context, done: impl Fn(&mut ImageCache) -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(5) {
        images.pump(ctx);
        if done(images) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
#[ignore = "renders PNGs to look at; needs an offscreen GPU and SUPERIMAGE_SNAPSHOT_DIR"]
fn hiccup_states_for_eyes() {
    if std::env::var_os("SUPERIMAGE_SNAPSHOT_DIR").is_none() {
        return;
    }
    let outage =
        || Health { outage: Some(Outage { since: 1, error: "Supermachine did not answer: the answer took too long".into() }), waiting: None };
    for (name, appearance, size) in
        [("wide", Appearance::Dark, [1440.0, 900.0]), ("small", Appearance::Dark, [960.0, 600.0]), ("light", Appearance::Light, [1440.0, 900.0])]
    {
        let (mut session, api) = fixture::with_api();
        session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
        session.execute(c::DRAFT_SET, &json!({"prompt": "a lighthouse", "width": 512, "height": 512})).unwrap();
        session.execute(c::GENERATE_RUN, &json!({})).unwrap();
        api.set_health(outage());
        let mut harness = render_harness(session, Page::Queue, appearance, size);
        shot(&mut harness, &format!("hiccup-{name}.png"));
    }
}

#[test]
fn copying_a_picture_reads_it_beside_the_window_and_says_when_it_cannot() {
    let mut harness = super::harness(fixture::with_images(1));
    let image = harness.state().session.library().search(&superimage_core::LibraryQuery::default()).unwrap().images[0].clone();
    harness.state_mut().go(Page::Library);
    harness.state_mut().focus_image(image.id);
    harness.run_steps(3);
    let copy = |harness: &mut egui_kittest::Harness<'static, superimage_ui_egui::App>, says: &str| {
        harness.get(egui_kittest::kittest::By::new().role(egui::accesskit::Role::Button).label("Copy (this picture)")).click();
        let start = Instant::now();
        while harness.query_all_by_label_contains(says).next().is_none() {
            assert!(start.elapsed() < Duration::from_secs(5), "never said \"{says}\"");
            std::thread::sleep(Duration::from_millis(10));
            harness.run_steps(1);
        }
    };
    copy(&mut harness, "The picture is on the clipboard");
    std::fs::remove_file(harness.state().session.library().file_path(&image)).unwrap();
    copy(&mut harness, "Couldn't copy the picture");
}
