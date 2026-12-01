//! Renders the window offscreen to PNG files, to look at a change without opening the app.
//!
//! `SUPERIMAGE_SNAPSHOT_DIR=<dir> cargo test -p superimage-ui-egui --test snapshot -- --ignored`
//!
//! No test compares pictures: a screenshot is for eyes, the accessibility tree is for asserts.

#[path = "it/fixture.rs"]
mod fixture;

use egui_kittest::Harness;
use superimage_ui_egui::app::Page;
use superimage_ui_egui::theme::Appearance;
use superimage_ui_egui::{App, UiState};

fn render(page: Page, appearance: Appearance, size: [f32; 2], ppp: f32, images: usize, path: &std::path::Path) {
    let mut session = fixture::with_images(images);
    // The fixture's "Ready" toast would cover the top right of every page.
    session.take_notices();
    let ui = UiState { appearance, page, welcomed: true, ..UiState::default() };
    let mut harness = Harness::builder()
        .with_context_setup(superimage_ui_egui::theme::install_fonts)
        .with_size(egui::vec2(size[0], size[1]))
        .with_pixels_per_point(ppp)
        .wgpu()
        .build_eframe(move |cc| App::headless(&cc.egui_ctx, session, ui));
    // Thumbnails decode on worker threads: give them a moment.
    for _ in 0..12 {
        harness.run();
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    harness.render().unwrap().save(path).unwrap();
}

#[test]
#[ignore = "requires an offscreen GPU; run explicitly with --ignored"]
fn window_states() {
    let Some(dir) = std::env::var_os("SUPERIMAGE_SNAPSHOT_DIR").map(std::path::PathBuf::from) else {
        eprintln!("SUPERIMAGE_SNAPSHOT_DIR is not set; nothing rendered");
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let window = [1440.0, 900.0];
    // `SUPERIMAGE_SNAPSHOT_PAGES=library,models` renders only those pages.
    let only = std::env::var("SUPERIMAGE_SNAPSHOT_PAGES").unwrap_or_default().to_lowercase();
    for page in Page::ALL {
        let name = page.label().to_lowercase();
        if !only.is_empty() && !only.split(',').any(|wanted| wanted.trim() == name) {
            continue;
        }
        render(page, Appearance::Dark, window, 1.0, 4, &dir.join(format!("{name}-dark.png")));
        render(page, Appearance::Light, window, 1.0, 4, &dir.join(format!("{name}-light.png")));
        // The smallest window the app allows, and a 1280 × 800 laptop at 150 %.
        render(page, Appearance::Dark, [960.0, 600.0], 1.0, 4, &dir.join(format!("{name}-minimum.png")));
        render(page, Appearance::Dark, [1280.0, 800.0], 1.5, 4, &dir.join(format!("{name}-150.png")));
    }
    if only.is_empty() {
        // The very first start: no key, the welcome dialog.
        let ui = UiState { appearance: Appearance::Dark, page: Page::Create, ..UiState::default() };
        let mut harness = Harness::builder()
            .with_context_setup(superimage_ui_egui::theme::install_fonts)
            .with_size(egui::vec2(window[0], window[1]))
            .wgpu()
            .build_eframe(move |cc| App::headless(&cc.egui_ctx, fixture::without_key(), ui));
        harness.run_steps(6);
        harness.render().unwrap().save(dir.join("welcome.png")).unwrap();
        render(Page::Create, Appearance::Dark, window, 1.0, 0, &dir.join("create-empty.png"));
        render(Page::Library, Appearance::Dark, window, 1.0, 0, &dir.join("library-empty.png"));
    }
}
