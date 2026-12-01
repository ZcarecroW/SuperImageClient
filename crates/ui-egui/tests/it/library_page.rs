//! The Library page, driven through the accessibility tree.

use std::time::{Duration, Instant};

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{By, Queryable as _};
use serde_json::json;
use superimage_core::LibraryQuery;
use superimage_engine::commands as c;
use superimage_ui_egui::app::Page;
use superimage_ui_egui::theme::Appearance;
use superimage_ui_egui::{App, UiState};

use super::fixture::with_images;
use super::harness;

/// Runs frames until no background task is left (folders, listings), at most a few seconds.
pub fn settle(harness: &mut Harness<'static, App>) {
    let start = Instant::now();
    loop {
        harness.run();
        if !harness.state().session.tasks().any(|task| task.outcome.is_none()) || start.elapsed() > Duration::from_secs(5) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    harness.run_steps(2);
}

fn tiles(harness: &Harness<'static, App>) -> usize {
    harness.query_all(By::new().role(Role::ListBoxOption)).count()
}

fn library(images: usize) -> Harness<'static, App> {
    let mut harness = harness(with_images(images));
    harness.state_mut().go(Page::Library);
    harness.run_steps(2);
    harness
}

/// Generates a 2 × 2 comparison grid (seed × guidance) into the library.
fn make_grid(app: &mut App) {
    app.run(c::DRAFT_SET_MODE, json!({"mode": "grid"}));
    app.run(
        c::DRAFT_SET,
        json!({"prompt": "a fox in snow", "width": 512, "height": 512, "count": 1,
               "grid": {"x": {"kind": "seed", "values": ["11", "22"]}, "y": {"kind": "guidance", "values": ["5", "9"]}}}),
    );
    app.run(c::GENERATE_RUN, json!({}));
    for _ in 0..80 {
        app.session.step_runner();
        app.session.pump();
    }
}

#[test]
fn searching_narrows_the_grid_to_the_matching_pictures() {
    let mut harness = library(3);
    let first = harness.state().session.library().search(&LibraryQuery::default()).unwrap().images[0].id;
    harness.state_mut().run(c::LIBRARY_SET_TITLE, json!({"id": first.0, "title": "Zebra crossing"}));
    harness.run_steps(2);
    assert_eq!(tiles(&harness), 3, "every picture is shown before searching");
    harness.get_by_label("Search prompts, titles, tags and notes").focus();
    harness.run();
    harness.get_by_label("Search prompts, titles, tags and notes").type_text("zebra");
    harness.run_steps(3);
    assert_eq!(tiles(&harness), 1, "only the picture with the word is left");
    harness.get_by_label("Zebra crossing");
}

#[test]
fn ctrl_click_selects_two_and_compare_opens_the_comparison_which_esc_closes() {
    let mut harness = library(3);
    harness.query_all(By::new().role(Role::ListBoxOption)).next().unwrap().click();
    harness.run_steps(2);
    harness.query_all(By::new().role(Role::ListBoxOption)).nth(1).unwrap().click_modifiers(egui::Modifiers::COMMAND);
    harness.run_steps(2);
    assert_eq!(harness.state().session.selection().images.len(), 2, "Ctrl+click adds to the selection");
    assert!(harness.query_by_label("Close comparison").is_none());
    harness.get(By::new().role(Role::Button).label("Compare")).click();
    harness.run_steps(2);
    harness.get_by_label("Close comparison");
    assert_eq!(tiles(&harness), 0, "the comparison covers the grid");
    harness.key_press(egui::Key::Escape);
    harness.run_steps(2);
    assert!(harness.query_by_label("Close comparison").is_none(), "Esc leaves the comparison");
    assert_eq!(tiles(&harness), 3);
}

#[test]
fn a_grid_picture_offers_the_whole_grid_with_its_axis_values_as_headers() {
    let mut harness = library(0);
    make_grid(harness.state_mut());
    harness.run_steps(2);
    let images = harness.state().session.library().search(&LibraryQuery::default()).unwrap().images;
    assert_eq!(images.len(), 4, "the 2 × 2 grid was made");
    assert!(harness.query_by_label("Show the whole grid").is_none(), "only offered for a focused grid picture");
    harness.state_mut().focus_image(images[0].id);
    harness.run_steps(2);
    harness.get_by_label("Show the whole grid").click();
    harness.run_steps(3);
    assert_eq!(harness.query_all(By::new().role(Role::ColumnHeader)).count(), 2, "one column per seed");
    assert_eq!(harness.query_all(By::new().role(Role::RowHeader)).count(), 2, "one row per guidance");
    harness.get_by_label("Close grid").click();
    harness.run_steps(2);
    assert_eq!(harness.query_all(By::new().role(Role::ColumnHeader)).count(), 0);
}

#[test]
fn the_cloud_tab_lists_a_folder_after_it_was_created() {
    let mut harness = library(0);
    harness.get_by_label("Supermachine cloud").click();
    settle(&mut harness);
    assert!(harness.query_by_label("Trips").is_none());
    harness.get_by_label("New folder…").click();
    harness.run_steps(2);
    harness.get_by_label("Folder name").type_text("Trips");
    harness.run();
    harness.get(By::new().role(Role::Button).label("OK")).click();
    settle(&mut harness);
    harness.get(By::new().role(Role::ListBoxOption).label("Trips"));
    assert!(harness.state().session.cloud().folders.iter().any(|folder| folder.name == "Trips"));
}

// --- Pictures for eyes ------------------------------------------------------------------------------

/// The window rendered offscreen, as `tests/snapshot.rs` does.
pub fn render_harness(session: superimage_engine::Session, page: Page, appearance: Appearance, size: [f32; 2]) -> Harness<'static, App> {
    let ui = UiState { page, appearance, welcomed: true, ..UiState::default() };
    let mut harness = Harness::builder()
        .with_context_setup(superimage_ui_egui::theme::install_fonts)
        .with_size(egui::vec2(size[0], size[1]))
        .wgpu()
        .build_eframe(move |cc| App::headless(&cc.egui_ctx, session, ui));
    // Let the "Ready" toast of the fixture's generation expire.
    harness.run_steps(400);
    harness
}

/// Saves the window as `<SUPERIMAGE_SNAPSHOT_DIR>/<name>` once thumbnails had time to decode.
pub fn shot(harness: &mut Harness<'static, App>, name: &str) {
    let Some(dir) = std::env::var_os("SUPERIMAGE_SNAPSHOT_DIR").map(std::path::PathBuf::from) else { return };
    std::fs::create_dir_all(&dir).unwrap();
    for _ in 0..10 {
        harness.run();
        std::thread::sleep(Duration::from_millis(40));
    }
    harness.render().unwrap().save(dir.join(name)).unwrap();
}

fn select_two(harness: &mut Harness<'static, App>) {
    let images = harness.state().session.library().search(&LibraryQuery::default()).unwrap().images;
    let app = harness.state_mut();
    app.run(c::LIBRARY_SELECT, json!({"ids": [images[0].id.0, images[1].id.0], "focus": images[1].id.0}));
    app.ui.show_inspector = true;
}

#[test]
#[ignore = "renders PNGs to look at; needs an offscreen GPU and SUPERIMAGE_SNAPSHOT_DIR"]
fn library_states_for_eyes() {
    if std::env::var_os("SUPERIMAGE_SNAPSHOT_DIR").is_none() {
        return;
    }
    let mut harness = render_harness(with_images(4), Page::Library, Appearance::Dark, [1440.0, 900.0]);
    select_two(&mut harness);
    shot(&mut harness, "library-selection.png");
    harness.get(By::new().role(Role::Button).label("Compare")).click();
    shot(&mut harness, "library-compare.png");
    harness.get(By::new().role(Role::Button).label("Slider")).click();
    shot(&mut harness, "library-slider.png");

    let mut harness = render_harness(with_images(4), Page::Library, Appearance::Dark, [960.0, 600.0]);
    select_two(&mut harness);
    shot(&mut harness, "library-minimum.png");

    let mut harness = render_harness(with_images(4), Page::Library, Appearance::Light, [1440.0, 900.0]);
    select_two(&mut harness);
    shot(&mut harness, "library-light.png");

    let mut harness = render_harness(with_images(0), Page::Library, Appearance::Dark, [1440.0, 900.0]);
    shot(&mut harness, "library-empty.png");
    make_grid(harness.state_mut());
    let first = harness.state().session.library().search(&LibraryQuery::default()).unwrap().images[0].id;
    harness.state_mut().focus_image(first);
    shot(&mut harness, "library-grid-hint.png");
    harness.get_by_label("Show the whole grid").click();
    shot(&mut harness, "library-sheet.png");

    let mut harness = render_harness(with_images(4), Page::Library, Appearance::Dark, [1440.0, 900.0]);
    harness.get_by_label("Supermachine cloud").click();
    harness.run();
    settle(&mut harness);
    harness.state_mut().run(c::CLOUD_CREATE_FOLDER, json!({"name": "Portraits"}));
    settle(&mut harness);
    harness.query_all(By::new().role(Role::ListBoxOption).label_contains("lighthouse")).next().unwrap().click();
    shot(&mut harness, "library-cloud.png");
}
