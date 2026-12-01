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
    let session = fixture::with_images(images);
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
    for page in Page::ALL {
        render(page, Appearance::Dark, window, 1.0, 4, &dir.join(format!("{}-dark.png", page.label().to_lowercase())));
    }
    render(Page::Create, Appearance::Light, window, 1.0, 4, &dir.join("create-light.png"));
    render(Page::Create, Appearance::Dark, window, 1.0, 0, &dir.join("create-empty.png"));
    render(Page::Create, Appearance::Dark, [960.0, 600.0], 1.0, 4, &dir.join("create-minimum.png"));
    render(Page::Create, Appearance::Dark, window, 1.5, 4, &dir.join("create-150.png"));
}
