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
    render_state(page, appearance, size, ppp, images, path, |_| {});
}

/// Renders after `setup` changed the app (a selection, the large view).
fn render_state(page: Page, appearance: Appearance, size: [f32; 2], ppp: f32, images: usize, path: &std::path::Path, setup: impl FnOnce(&mut App)) {
    let mut session = fixture::with_pictures(images);
    // The fixture's "Ready" toast would cover the top right of every page.
    session.take_notices();
    let ui = UiState { appearance, page, welcomed: true, ..UiState::default() };
    let mut harness = Harness::builder()
        .with_context_setup(superimage_ui_egui::theme::install_fonts)
        .with_size(egui::vec2(size[0], size[1]))
        .with_pixels_per_point(ppp)
        .wgpu()
        .build_eframe(move |cc| App::headless(&cc.egui_ctx, session, ui));
    harness.run();
    setup(harness.state_mut());
    // Thumbnails decode on worker threads: give them a moment (skeletons repaint meanwhile).
    for _ in 0..12 {
        let _ = harness.try_run();
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    harness.render().unwrap().save(path).unwrap();
}

/// The three sizes every new state is looked at: 1920 × 1080, the minimum window, 150 %.
const THREE_SIZES: [([f32; 2], f32, &str); 3] = [([1920.0, 1080.0], 1.0, "1080p"), ([960.0, 600.0], 1.0, "minimum"), ([1280.0, 800.0], 1.5, "150")];

/// Renders `page` over a session the caller prepared (a scripted mock).
fn render_session(session: superimage_engine::Session, page: Page, size: [f32; 2], ppp: f32, path: &std::path::Path) {
    let ui = UiState { appearance: Appearance::Dark, page, welcomed: true, ..UiState::default() };
    let mut harness = Harness::builder()
        .with_context_setup(superimage_ui_egui::theme::install_fonts)
        .with_size(egui::vec2(size[0], size[1]))
        .with_pixels_per_point(ppp)
        .wgpu()
        .build_eframe(move |cc| App::headless(&cc.egui_ctx, session, ui));
    for _ in 0..12 {
        harness.run();
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
    harness.render().unwrap().save(path).unwrap();
}

/// Create with a model that makes at most 2 images per request and 4 asked for: the split hint.
fn split_hint_session() -> superimage_engine::Session {
    use superimage_engine::commands as c;
    let (mut session, api) = fixture::with_api();
    // Painted landscapes instead of 1 × 1 pixels, so the feed can be judged.
    api.set_pictures(Box::new(fixture::paint_picture));
    api.set_max_count("Mock General", 2);
    session.execute(c::DRAFT_SET_MODEL, &serde_json::json!({"model": "Mock General"})).unwrap();
    session.execute(c::DRAFT_SET, &serde_json::json!({"prompt": "a lighthouse at dusk", "width": 512, "height": 512, "count": 4})).unwrap();
    // The first request is refused for its size: the limit is learned and the rest sent apart.
    session.execute(c::GENERATE_RUN, &serde_json::json!({})).unwrap();
    for _ in 0..60 {
        session.step_runner();
        session.pump();
    }
    session.take_notices();
    session
}

/// The Queue with a failed tool run (its picture is missing) selected and a generation running.
fn queue_failed(app: &mut App) {
    use superimage_engine::commands as c;
    let missing = fixture::temp_dir().join("holiday-photo.png");
    app.run(c::TOOL_RUN, serde_json::json!({"tool": "upscale", "image": missing.to_string_lossy(), "settings": {"factor": 2.0}}));
    app.session.step_runner();
    app.session.pump();
    let failed = app.session.jobs().last().map(|job| job.id);
    app.run(c::DRAFT_SET, serde_json::json!({"prompt": "a paper boat on a rainy street, macro", "count": 2}));
    app.run(c::GENERATE_RUN, serde_json::json!({}));
    // One step sends it; the mock reports it as still being made.
    app.session.step_runner();
    app.session.pump();
    app.session.take_notices();
    app.queue.select(failed);
}

/// The Usage page over [`fixture::with_usage_history`], after `setup` (a range, the numbers).
fn render_usage(appearance: Appearance, size: [f32; 2], ppp: f32, path: &std::path::Path, setup: impl FnOnce(&mut App)) {
    let session = fixture::with_usage_history(4);
    let ui = UiState { appearance, page: Page::Stats, welcomed: true, ..UiState::default() };
    let mut harness = Harness::builder()
        .with_context_setup(superimage_ui_egui::theme::install_fonts)
        .with_size(egui::vec2(size[0], size[1]))
        .with_pixels_per_point(ppp)
        .wgpu()
        .build_eframe(move |cc| App::headless(&cc.egui_ctx, session, ui));
    harness.run();
    setup(harness.state_mut());
    for _ in 0..6 {
        harness.run();
    }
    harness.render().unwrap().save(path).unwrap();
}

/// Frames with pauses, for pictures decoding and tasks finishing on other threads.
fn models_frames(harness: &mut Harness<'_, App>) {
    for _ in 0..12 {
        let _ = harness.try_run();
        std::thread::sleep(std::time::Duration::from_millis(60));
    }
}

/// The Models page with Mock General's details (its styles and characters opened by their
/// headers) to `accordions`, then with both lists in floating info panels to `panels`.
fn render_models(size: [f32; 2], ppp: f32, accordions: &std::path::Path, panels: &std::path::Path) {
    use egui::accesskit::Role;
    use egui_kittest::kittest::{By, Queryable as _};
    let mut session = fixture::with_pictures(0);
    session.take_notices();
    let ui = UiState { appearance: Appearance::Dark, page: Page::Models, welcomed: true, ..UiState::default() };
    let mut harness = Harness::builder()
        .with_context_setup(superimage_ui_egui::theme::install_fonts)
        .with_size(egui::vec2(size[0], size[1]))
        .with_pixels_per_point(ppp)
        .wgpu()
        .build_eframe(move |cc| App::headless(&cc.egui_ctx, session, ui));
    let _ = harness.try_run();
    harness.state_mut().run("models.select", serde_json::json!({"model": "classic-1"}));
    models_frames(&mut harness);
    for section in ["Styles (LoRA)", "Characters"] {
        harness.get(By::new().role(Role::Button).label(section)).click_accesskit();
        models_frames(&mut harness);
    }
    // Scroll the details down to the opened sections.
    harness.get_by_label("Use character Anna").scroll_to_me();
    models_frames(&mut harness);
    harness.render().unwrap().save(accordions).unwrap();
    for list in ["Open the styles of Mock General as a list", "Open the characters of Mock General as a list"] {
        harness.get_by_label(list).click_accesskit();
        let _ = harness.try_run();
    }
    models_frames(&mut harness);
    harness.render().unwrap().save(panels).unwrap();
}

/// The image picker for the upscaler's input, on its Library tab with a picture picked.
fn tools_picker(app: &mut App) {
    use superimage_ui_egui::gallery::picker::{self, Tab, Target};
    picker::open(app, Target::Tools { face: false }, "the image to upscale");
    let id = superimage_core::ImageId(3);
    let name = app.session.library().get(id).ok().flatten().map(|image| image.display_name()).unwrap_or_default();
    if let Some(open) = app.picker.as_mut() {
        open.set_tab(Tab::Library);
        open.choose(superimage_core::ImageRef::Library(id), &name);
    }
}

/// The add-a-watch-folder form, the output set to a folder with a prefix.
fn tools_watch_form(app: &mut App) {
    app.tools.open_watch_form("D:\\Photos\\Incoming", Some("D:\\Photos\\Web ready"));
}

/// The wildcard lists with the Create prompt using two of them: the live preview.
fn tools_wildcards(app: &mut App) {
    app.run("draft.set", serde_json::json!({"prompt": "a cozy cabin in the woods, __lighting__, __medium__"}));
    app.tools.show_view(superimage_ui_egui::pages::tools::View::Wildcards);
}

fn select(app: &mut App, ids: &[i64]) {
    app.run("library.select", serde_json::json!({"ids": ids, "focus": ids[0]}));
    app.ui.show_inspector = true;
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
        // The size the app is optimised for.
        render(page, Appearance::Dark, [1920.0, 1080.0], 1.0, 4, &dir.join(format!("{name}-1080p.png")));
    }
    if only.is_empty() || only.contains("gallery") {
        use superimage_core::ImageId;
        use superimage_ui_egui::gallery::{Key, lightbox};
        let hd = [1920.0, 1080.0];
        render_state(Page::Create, Appearance::Dark, hd, 1.0, 6, &dir.join("gallery-details.png"), |app| select(app, &[1]));
        render_state(Page::Library, Appearance::Light, hd, 1.0, 6, &dir.join("gallery-details-light.png"), |app| select(app, &[2]));
        render_state(Page::Library, Appearance::Dark, hd, 1.0, 6, &dir.join("gallery-selection.png"), |app| select(app, &[1, 2, 3]));
        render_state(Page::Library, Appearance::Dark, hd, 1.0, 6, &dir.join("gallery-large-view.png"), |app| {
            let order = (1..=4).map(|id| Key::Local(ImageId(id))).collect();
            lightbox::open(app, order, Key::Local(ImageId(2)));
        });
        render_state(Page::Library, Appearance::Dark, hd, 1.0, 6, &dir.join("gallery-compare.png"), |app| {
            lightbox::compare(app, Key::Local(ImageId(1)), Key::Local(ImageId(2)));
        });
        render_state(Page::Create, Appearance::Dark, [960.0, 600.0], 1.0, 6, &dir.join("gallery-details-minimum.png"), |app| select(app, &[1]));
    }
    // The Claude start page (a card per feature) and a feature opened by "Try it".
    if only.is_empty() || only.contains("claude") {
        use superimage_ui_egui::pages::assistant::Tab;
        for (size, ppp, name) in THREE_SIZES {
            render(Page::Assistant, Appearance::Dark, size, ppp, 0, &dir.join(format!("claude-start-{name}.png")));
        }
        render(Page::Assistant, Appearance::Light, [1920.0, 1080.0], 1.0, 0, &dir.join("claude-start-light.png"));
        render_state(Page::Assistant, Appearance::Dark, [1440.0, 900.0], 1.0, 0, &dir.join("claude-try-storyboard.png"), |app| {
            app.assistant.try_example(Tab::Storyboard);
        });
    }
    // Create with a split hint under the image count.
    if only.is_empty() || only.contains("create") || only.contains("split") {
        for (size, ppp, name) in THREE_SIZES {
            render_session(split_hint_session(), Page::Create, size, ppp, &dir.join(format!("create-split-hint-{name}.png")));
        }
        // The narrowest prompt box (a picture's details float beside it) in the light theme:
        // the helpers that do not fit under "More", the price beside Generate.
        render_state(Page::Create, Appearance::Light, [960.0, 600.0], 1.0, 6, &dir.join("create-narrow-light.png"), |app| select(app, &[1]));
    }
    // The Queue: a finished job's details, and a failed job's details beside a running job.
    if only.is_empty() || only.contains("queue") {
        for (size, ppp, name) in THREE_SIZES {
            render_state(Page::Queue, Appearance::Dark, size, ppp, 10, &dir.join(format!("queue-details-{name}.png")), |app| {
                let first = app.session.jobs().first().map(|job| job.id);
                app.queue.select(first);
            });
            render_state(Page::Queue, Appearance::Dark, size, ppp, 10, &dir.join(format!("queue-failed-{name}.png")), queue_failed);
        }
        render_state(Page::Queue, Appearance::Light, [1920.0, 1080.0], 1.0, 10, &dir.join("queue-failed-light.png"), queue_failed);
    }
    // Usage over nine weeks of history: a daily limit mostly used, Claude answers, several models.
    if only.is_empty() || only.contains("usage") {
        for (size, ppp, name) in THREE_SIZES {
            render_usage(Appearance::Dark, size, ppp, &dir.join(format!("usage-history-{name}.png")), |_| {});
        }
        render_usage(Appearance::Light, [1920.0, 1080.0], 1.0, &dir.join("usage-history-light.png"), |_| {});
        render_usage(Appearance::Dark, [1920.0, 1080.0], 1.0, &dir.join("usage-history-year.png"), |app| app.stats.set_range(365));
        for (size, ppp, name) in [([1920.0, 1080.0], 1.0, "1080p"), ([1280.0, 800.0], 1.5, "150")] {
            render_usage(Appearance::Dark, size, ppp, &dir.join(format!("usage-numbers-{name}.png")), |app| app.stats.show_all_numbers(true));
        }
        // The whole page at once (the lower cards scroll in a real window): wide, minimum width, 150 %.
        for (size, ppp, name) in [([1920.0, 1700.0], 1.0, "wide"), ([960.0, 2300.0], 1.0, "minimum"), ([1280.0, 3300.0], 1.5, "150")] {
            render_usage(Appearance::Dark, size, ppp, &dir.join(format!("usage-whole-{name}.png")), |_| {});
        }
    }
    // Tools: the image picker on its Library tab, the watch folder form, wildcards with a preview.
    if only.is_empty() || only.contains("tools") || only.contains("picker") {
        for (size, ppp, name) in THREE_SIZES {
            render_state(Page::Tools, Appearance::Dark, size, ppp, 8, &dir.join(format!("tools-picker-library-{name}.png")), tools_picker);
            render_state(Page::Tools, Appearance::Dark, size, ppp, 0, &dir.join(format!("tools-watch-form-{name}.png")), tools_watch_form);
            render_state(Page::Tools, Appearance::Dark, size, ppp, 0, &dir.join(format!("tools-wildcards-{name}.png")), tools_wildcards);
        }
        render_state(Page::Tools, Appearance::Light, [1920.0, 1080.0], 1.0, 8, &dir.join("tools-picker-library-light.png"), tools_picker);
        render_state(Page::Tools, Appearance::Light, [1920.0, 1080.0], 1.0, 0, &dir.join("tools-wildcards-light.png"), tools_wildcards);
    }
    // Models: a model's details in accordions, then two info panels open side by side.
    if only.is_empty() || only.contains("models") {
        for (size, ppp, name) in THREE_SIZES {
            render_models(size, ppp, &dir.join(format!("models-accordions-{name}.png")), &dir.join(format!("models-info-panels-{name}.png")));
        }
        // A model with XL sizes (the sizes table gains its "Base" column), in the light theme.
        render_state(Page::Models, Appearance::Light, [1920.0, 1080.0], 1.0, 0, &dir.join("models-xl-light.png"), |app| {
            app.run("models.select", serde_json::json!({"model": "classic-2"}));
        });
    }
    // Cloud: the sync panel with two connections after a run, a new connection's form, and
    // Settings → Costs with a monthly limit, and Settings → Claude with the note on pictures.
    if only.is_empty() || only.contains("settings") {
        for (size, ppp, name) in THREE_SIZES {
            render_state(Page::Settings, Appearance::Dark, size, ppp, 0, &dir.join(format!("settings-costs-{name}.png")), |app| {
                app.run("settings.update", serde_json::json!({"patch": {"budget": {"monthlyCredits": 500, "monthStartDay": 15}}}));
                app.settings.open(superimage_ui_egui::pages::settings::Section::Costs);
            });
            render_state(Page::Settings, Appearance::Dark, size, ppp, 0, &dir.join(format!("settings-claude-{name}.png")), |app| {
                app.settings.open(superimage_ui_egui::pages::settings::Section::Claude);
            });
            // A downloaded update: "Restart to update" in the title bar and in Settings → Updates.
            render_state(Page::Settings, Appearance::Dark, size, ppp, 0, &dir.join(format!("settings-update-{name}.png")), |app| {
                let release =
                    superimage_api::updates::Release { tag: "v0.1.0-alpha.2".into(), version: "0.1.0-alpha.2".into(), ..Default::default() };
                let path = std::env::temp_dir().join("superimage-0.1.0-alpha.2-windows-x64.msi");
                app.updater.set_state(superimage_ui_egui::updater::UpdateState::Pending { release, path });
                app.settings.open(superimage_ui_egui::pages::settings::Section::Updates);
            });
        }
    }
    // Settings → Library with the cache.
    if only.is_empty() || only.contains("sync") || only.contains("cloud") {
        for (size, ppp, name) in THREE_SIZES {
            render_state(Page::Library, Appearance::Dark, size, ppp, 4, &dir.join(format!("sync-panel-{name}.png")), sync_panel);
            render_sync_editor(size, ppp, false, &dir.join(format!("sync-editor-{name}.png")));
            render_sync_editor(size, ppp, true, &dir.join(format!("sync-editor-full-{name}.png")));
            render_state(Page::Library, Appearance::Dark, size, ppp, 4, &dir.join(format!("cloud-tab-{name}.png")), |app| {
                app.library.show_cloud();
            });
            render_state(Page::Settings, Appearance::Dark, size, ppp, 0, &dir.join(format!("settings-cache-{name}.png")), settings_cache);
        }
        render_state(Page::Library, Appearance::Light, [1920.0, 1080.0], 1.0, 4, &dir.join("sync-panel-light.png"), sync_panel);
        render_state(Page::Library, Appearance::Light, [1920.0, 1080.0], 1.0, 4, &dir.join("cloud-tab-light.png"), |app| {
            app.library.show_cloud();
        });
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

/// The sync dialog opened on the cloud tab, then its "Add connection…" clicked: the form of a
/// new connection, after the dialog re-centred around the taller form. `full` also opens the
/// folder checklist and the folder field (the longest form).
fn render_sync_editor(size: [f32; 2], ppp: f32, full: bool, path: &std::path::Path) {
    use egui_kittest::kittest::Queryable as _;
    let mut session = fixture::with_pictures(4);
    session.take_notices();
    let ui = UiState { appearance: Appearance::Dark, page: Page::Library, welcomed: true, ..UiState::default() };
    let mut harness = Harness::builder()
        .with_context_setup(superimage_ui_egui::theme::install_fonts)
        .with_size(egui::vec2(size[0], size[1]))
        .with_pixels_per_point(ppp)
        .wgpu()
        .build_eframe(move |cc| App::headless(&cc.egui_ctx, session, ui));
    let _ = harness.try_run();
    harness.state_mut().library.show_cloud_sync();
    models_frames(&mut harness);
    harness.get_by_label("Add connection…").click_accesskit();
    models_frames(&mut harness);
    if full {
        for choice in ["Chosen folders", "A folder"] {
            harness.get_by_label(choice).click_accesskit();
            models_frames(&mut harness);
        }
    }
    harness.render().unwrap().save(path).unwrap();
}

/// Runs the session until no task is left (the setup of a snapshot that syncs).
fn settle_app(app: &mut App) {
    let start = std::time::Instant::now();
    while app.session.tasks().any(|task| task.outcome.is_none()) && start.elapsed() < std::time::Duration::from_secs(10) {
        app.session.pump();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    app.session.pump();
}

/// Two sync connections after a run (the library, automatic; a folder that mirrors deletions,
/// by hand), and the sync panel open.
fn sync_panel(app: &mut App) {
    let target = std::env::temp_dir().join(format!("superimage-snapshot-sync-{}", std::process::id())).join("Cloud backup");
    app.run("sync.add", serde_json::json!({"target": "library"}));
    settle_app(app);
    app.run("sync.run", serde_json::json!({}));
    settle_app(app);
    app.run("sync.add", serde_json::json!({"name": "Backup on the NAS", "target": "folder", "path": target, "deletions": "mirror", "auto": false}));
    let id = app.session.sync_connections().iter().find(|connection| !connection.auto).map(|connection| connection.id.clone());
    app.run("sync.run", serde_json::json!({"id": id}));
    settle_app(app);
    app.library.show_cloud_sync();
}

/// Settings → Library with a measured cache.
fn settings_cache(app: &mut App) {
    let cache = superimage_library::DiskCache::at(&app.session.services().data_dir.join("cache"));
    for n in 0..3 {
        let _ = cache.write(&format!("web/{n}"), &vec![0u8; 3_000_000]);
    }
    app.run("cache.status", serde_json::json!({}));
    settle_app(app);
    app.settings.open(superimage_ui_egui::pages::settings::Section::Library);
}
