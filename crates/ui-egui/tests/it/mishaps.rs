//! Slips of the hand: a key held too long, a double click, Enter one time too many, Delete on the
//! wrong page. None of them may cost credits, pictures or typed text.

use egui::accesskit::Role;
use egui::{Event, Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{By, NodeT as _, Queryable as _};
use serde_json::json;
use superimage_core::ImageId;
use superimage_engine::commands as c;
use superimage_ui_egui::app::{Dialog, Page};
use superimage_ui_egui::{App, UiState};

use super::fixture::{with_api, with_images};
use super::{harness, settle};

const PROMPT: &str = "Describe the picture… (Ctrl+Enter generates)";

/// A form that costs `count` credits, on the Create page.
fn form(harness: &mut Harness<'static, App>, count: u32) {
    let app = harness.state_mut();
    app.run(c::DRAFT_SET_MODEL, json!({"model": "Mock General"}));
    app.run(c::DRAFT_SET, json!({"prompt": "a kite", "width": 512, "height": 512, "count": count}));
    app.go(Page::Create);
    harness.run_steps(2);
}

fn jobs(harness: &Harness<'static, App>) -> usize {
    harness.state().session.jobs().len()
}

fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
    Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
}

/// Presses and holds a key: the system repeats it until it is let go.
fn hold(harness: &mut Harness<'static, App>, what: Key, modifiers: Modifiers, repeats: usize) {
    for _ in 0..repeats {
        harness.event_modifiers(key(what, true, modifiers), modifiers);
        harness.step();
    }
    harness.event_modifiers(key(what, false, modifiers), modifiers);
    harness.step();
}

#[test]
fn enter_in_the_command_search_opens_the_question_and_does_not_answer_it() {
    let mut harness = harness(with_images(0));
    form(&mut harness, 4);
    harness.state_mut().run(c::SETTINGS_UPDATE, json!({"patch": {"budget": {"confirmAboveCredits": 1}}}));
    harness.key_press_modifiers(Modifiers::COMMAND, Key::K);
    harness.run_steps(2);
    harness.get_by_label("Type a command…").type_text("generate");
    harness.run_steps(2);
    // Held a little too long, as fingers do.
    hold(&mut harness, Key::Enter, Modifiers::NONE, 6);
    assert!(matches!(harness.state().dialog, Some(Dialog::ConfirmSpend { .. })), "the price is asked about");
    assert_eq!(jobs(&harness), 0, "and nobody has said yes yet");
    // Read, then a new Enter: that is a yes.
    harness.run_steps(40);
    harness.key_press(Key::Enter);
    harness.run_steps(2);
    assert_eq!(jobs(&harness), 1);
}

#[test]
fn the_command_search_opened_from_the_keyboard_runs_nothing_by_itself() {
    let mut harness = harness(with_images(0));
    form(&mut harness, 1);
    harness.get(By::new().role(Role::Button).label_contains("Command palette")).focus();
    harness.run_steps(2);
    harness.key_press(Key::Enter);
    harness.run_steps(2);
    assert!(harness.state().palette.open, "it opened, and stays open for typing");
    assert_eq!(jobs(&harness), 0);
}

#[test]
fn ctrl_enter_generates_once_however_long_it_is_held_and_only_where_the_form_is_shown() {
    let mut harness = harness(with_images(0));
    form(&mut harness, 1);
    hold(&mut harness, Key::Enter, Modifiers::COMMAND, 12);
    assert_eq!(jobs(&harness), 1, "one press, one job");
    harness.run_steps(40);
    harness.get_by_label(PROMPT).focus();
    harness.run_steps(2);
    hold(&mut harness, Key::Enter, Modifiers::COMMAND, 1);
    assert_eq!(jobs(&harness), 2, "from the prompt field too");
    harness.run_steps(40);
    for page in [Page::Library, Page::Settings, Page::Queue] {
        harness.state_mut().go(page);
        harness.run_steps(2);
        hold(&mut harness, Key::Enter, Modifiers::COMMAND, 1);
    }
    // The chat beside the form: what is typed there is a message, not a picture.
    harness.state_mut().go(Page::Create);
    harness.state_mut().ui.show_chat = true;
    harness.run_steps(2);
    harness.get_by_label_contains("Ask about prompts").focus();
    harness.run_steps(2);
    hold(&mut harness, Key::Enter, Modifiers::COMMAND, 1);
    assert_eq!(jobs(&harness), 2, "nothing was started unseen");
}

#[test]
fn a_double_click_on_generate_pays_once() {
    // Frames as fast as a screen's: the two clicks are a fraction of a second apart.
    let mut harness = super::harness_at(with_images(0), UiState { welcomed: true, ..UiState::default() }, 1.0 / 60.0);
    form(&mut harness, 1);
    for _ in 0..2 {
        harness.get_by_label("Generate").click();
        harness.step();
    }
    harness.run_steps(2);
    assert_eq!(jobs(&harness), 1);
    assert!(harness.query_by_label("Started once").is_some(), "and says so");
    harness.run_steps(40);
    harness.get_by_label("Generate").click();
    harness.run_steps(2);
    assert_eq!(jobs(&harness), 2, "a click later is another one");
}

#[test]
fn what_was_typed_stays_when_the_page_changes_and_escape_is_pressed_there() {
    let mut harness = harness(with_images(0));
    form(&mut harness, 1);
    harness.get_by_label(PROMPT).focus();
    harness.run_steps(2);
    harness.get_by_label(PROMPT).type_text(" over the sea");
    harness.run_steps(2);
    let typed = harness.state().session.draft().prompt.clone();
    assert!(typed.contains("over the sea"), "{typed}");
    harness.get_by_label("Library (Ctrl+2)").click();
    harness.run_steps(2);
    harness.key_press(Key::Escape);
    harness.run_steps(2);
    assert_eq!(harness.state().session.draft().prompt, typed);
    // It is one step to take back, as before.
    harness.key_press_modifiers(Modifiers::COMMAND, Key::Z);
    harness.run_steps(2);
    assert_eq!(harness.state().session.draft().prompt, "a kite");
}

#[test]
fn delete_and_favourite_mean_the_pictures_on_screen_only() {
    let mut harness = harness(with_images(3));
    harness.state_mut().go(Page::Library);
    harness.run_steps(2);
    harness.query_all(By::new().role(Role::ListBoxOption)).next().unwrap().click();
    harness.run_steps(2);
    let picked = harness.state().session.selection().images[0];
    let favourite = |harness: &Harness<'static, App>| harness.state().session.library().get(picked).unwrap().unwrap().favorite;
    harness.state_mut().go(Page::Settings);
    harness.run_steps(2);
    harness.key_press(Key::Delete);
    harness.key_press(Key::F);
    harness.run_steps(2);
    assert!(harness.state().dialog.is_none(), "no question about a picture nobody sees");
    assert!(!favourite(&harness), "and nothing changed unseen");
    harness.state_mut().go(Page::Library);
    harness.run_steps(2);
    harness.key_press(Key::F);
    harness.run_steps(2);
    assert!(favourite(&harness));
    harness.key_press(Key::Delete);
    harness.run_steps(2);
    assert!(matches!(&harness.state().dialog, Some(Dialog::ConfirmDelete { ids, .. }) if *ids == [picked]));
}

#[test]
fn delete_on_the_clouds_videos_asks_about_the_videos_not_about_a_picture_picked_before() {
    let (mut session, api) = with_api();
    api.add_video_model();
    let video = api.seed_video("waves");
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    session.execute(c::DRAFT_SET, &json!({"prompt": "a kite", "width": 512, "height": 512})).unwrap();
    session.execute(c::GENERATE_RUN, &json!({})).unwrap();
    for _ in 0..20 {
        session.step_runner();
        session.pump();
    }
    let mut harness = harness(session);
    harness.state_mut().go(Page::Library);
    harness.run_steps(2);
    harness.query_all(By::new().role(Role::ListBoxOption)).next().unwrap().click();
    harness.run_steps(2);
    assert_eq!(harness.state().session.selection().images.len(), 1);
    harness.state_mut().library.show_cloud();
    harness.run_steps(2);
    settle(&mut harness);
    harness.get_by_label_contains("Videos").click();
    harness.run_steps(2);
    settle(&mut harness);
    harness.key_press(Key::Delete);
    harness.run_steps(2);
    assert!(harness.state().dialog.is_none(), "no video is picked yet, and the picture is not on screen");
    harness.get_by_label_contains("Video: waves").click();
    harness.run_steps(2);
    harness.key_press(Key::Delete);
    harness.run_steps(2);
    assert!(matches!(&harness.state().dialog, Some(Dialog::ConfirmCloudDelete { ids, videos: true }) if *ids == [video]));
}

#[test]
fn an_open_menu_stays_with_its_picture_when_a_new_one_moves_in() {
    let mut harness = harness(with_images(1));
    harness.state_mut().go(Page::Library);
    harness.run_steps(2);
    harness.query_all(By::new().role(Role::ListBoxOption)).next().unwrap().click_secondary();
    harness.run_steps(2);
    let picked = harness.state().session.selection().images[0];
    // A job finishes: its picture takes the first place.
    harness.state_mut().run(c::GENERATE_RUN, json!({}));
    for _ in 0..20 {
        harness.state_mut().session.step_runner();
        harness.step();
    }
    let newest = harness.query_all(By::new().role(Role::ListBoxOption)).next().unwrap().accesskit_node().label().unwrap_or_default();
    assert!(!newest.starts_with(&format!("#{picked} ")), "the new one is first now: {newest}");
    harness.get_by_label("Delete…").click();
    harness.run_steps(2);
    assert!(matches!(&harness.state().dialog, Some(Dialog::ConfirmDelete { ids, .. }) if *ids == [picked]), "{:?}", picked);
}

#[test]
fn a_picture_deleted_in_the_large_view_makes_room_for_the_next() {
    let mut harness = harness(with_images(3));
    let bin = super::fixture::temp_dir();
    harness.state_mut().session.library().set_recycle_dir(Some(bin.clone()));
    harness.state_mut().go(Page::Library);
    harness.run_steps(2);
    harness.query_all(By::new().role(Role::ListBoxOption)).next().unwrap().click();
    harness.run_steps(2);
    harness.key_press(Key::Space);
    harness.run_steps(2);
    let shown = |harness: &Harness<'static, App>| harness.state().session.selection().images.clone();
    let first = shown(&harness)[0];
    harness.key_press(Key::Delete);
    harness.run_steps(2);
    harness.get_by_label("Delete").click();
    harness.run_steps(3);
    assert!(harness.state().gallery.lightbox.is_some(), "two are left to look at");
    let next = shown(&harness);
    assert!(next.len() == 1 && next[0] != first, "{next:?}");
    // The last one closes it.
    for _ in 0..2 {
        harness.key_press(Key::Delete);
        harness.run_steps(2);
        harness.get_by_label("Delete").click();
        harness.run_steps(3);
    }
    assert!(harness.state().gallery.lightbox.is_none());
    let _ = std::fs::remove_dir_all(bin);
}

#[test]
fn a_reference_goes_only_to_a_model_that_takes_one() {
    let mut harness = harness(with_images(1));
    harness.state_mut().run(c::DRAFT_SET_MODEL, json!({"model": "Mock Premium"}));
    superimage_ui_egui::gallery::actions::use_as_reference(harness.state_mut(), json!(1));
    harness.run_steps(2);
    assert!(harness.query_by_label("This model takes no picture").is_some(), "it says so instead of leaving it out of a paid request");
    assert!(harness.state().session.draft().img2img.is_none());
    harness.state_mut().run(c::DRAFT_SET_MODEL, json!({"model": "Mock General"}));
    superimage_ui_egui::gallery::actions::use_as_reference(harness.state_mut(), json!(1));
    assert!(harness.state().session.draft().img2img.is_some());
}

#[test]
fn every_message_of_a_moment_shows() {
    let mut harness = harness(with_images(0));
    let app = harness.state_mut();
    app.toast(superimage_engine::NoticeKind::Error, "This went wrong", "why");
    app.toast(superimage_engine::NoticeKind::Info, "And this is fine", "really");
    harness.run_steps(2);
    assert!(harness.query_by_label("This went wrong").is_some() && harness.query_by_label("And this is fine").is_some());
}

#[test]
fn shift_click_keeps_its_start_and_arrow_keys_bring_the_picture_into_view() {
    let mut harness = harness(with_images(0));
    let app = harness.state_mut();
    app.run(c::DRAFT_SET_MODEL, json!({"model": "Mock General"}));
    app.run(c::DRAFT_SET, json!({"prompt": "a kite", "width": 512, "height": 512, "count": 4, "batch": {"repeats": 12}}));
    app.run(c::DRAFT_SET_MODE, json!({"mode": "batch"}));
    app.run(c::GENERATE_RUN, json!({"confirm": true}));
    for _ in 0..80 {
        app.session.step_runner();
        app.session.pump();
    }
    app.go(Page::Library);
    harness.run_steps(3);
    let at =
        |harness: &Harness<'static, App>, index: usize| harness.query_all(By::new().role(Role::ListBoxOption)).nth(index).unwrap().rect().center();
    let click = |harness: &mut Harness<'static, App>, index: usize, modifiers: Modifiers| {
        let pos = at(harness, index);
        harness.event_modifiers(Event::PointerMoved(pos), modifiers);
        for pressed in [true, false] {
            harness.event_modifiers(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers }, modifiers);
        }
        harness.run_steps(2);
    };
    let picked = |harness: &Harness<'static, App>| harness.state().session.selection().images.len();
    click(&mut harness, 2, Modifiers::NONE);
    click(&mut harness, 5, Modifiers::SHIFT);
    assert_eq!(picked(&harness), 4);
    click(&mut harness, 0, Modifiers::SHIFT);
    assert_eq!(picked(&harness), 3, "from the first click, not from the last");
    // Down through the whole grid: the picture picked is always on screen.
    let mut last = ImageId(0);
    for _ in 0..12 {
        harness.key_press(Key::ArrowDown);
        harness.run_steps(12);
        last = harness.state().session.selection().images[0];
    }
    let name = format!("#{last} ");
    let tile = harness.get(By::new().role(Role::ListBoxOption).label_contains(&name));
    let (tile, window) = (tile.rect(), harness.ctx.content_rect());
    assert!(window.contains(tile.center()), "{tile:?} in {window:?}");
}

#[test]
fn the_cloud_folder_is_changed_when_its_name_is_finished() {
    let mut harness = harness(with_images(0));
    harness.state_mut().settings.open(superimage_ui_egui::pages::settings::Section::Library);
    harness.state_mut().run(c::SETTINGS_UPDATE, json!({"patch": {"library": {"cloudFolder": ""}}}));
    harness.state_mut().go(Page::Settings);
    harness.run_steps(2);
    let folder = |harness: &Harness<'static, App>| harness.state().session.settings().library.cloud_folder.clone();
    let field = "Cloud folder for new pictures (empty: none)";
    harness.get_by_label(field).focus();
    harness.run_steps(2);
    harness.get_by_label(field).type_text("My pic");
    harness.run_steps(2);
    assert_eq!(folder(&harness), "", "half a name makes no folder");
    harness.get_by_label(field).type_text("tures");
    harness.run_steps(2);
    // Left by the rail: the field is not drawn again.
    harness.get_by_label("Library (Ctrl+2)").click();
    harness.run_steps(3);
    assert_eq!(folder(&harness), "My pictures");
}

#[test]
fn a_long_prompt_scrolls_in_its_box_instead_of_growing_out_of_the_window() {
    let mut harness = harness(with_images(1));
    form(&mut harness, 1);
    harness.set_size(egui::vec2(1000.0, 620.0));
    let long = "a very detailed kite over the sea, ".repeat(150);
    harness.state_mut().run(c::DRAFT_SET, json!({"prompt": long}));
    harness.run_steps(4);
    let window = harness.ctx.content_rect();
    let generate = harness.get_by_label("Generate").rect();
    assert!(window.contains_rect(generate), "{generate:?} in {window:?}");
    // The box reaches from the top of the prompt to Generate: its visible part leaves room above.
    let pos = window.center_top() + egui::vec2(0.0, 80.0);
    assert!(!harness.state().create.takes_drop_at(pos), "the box ends below the title bar");
    assert!(harness.state().create.takes_drop_at(generate.center()));
}

#[test]
fn a_picture_dragged_onto_the_prompt_becomes_the_reference() {
    if !superimage_platform::DRAG_SUPPORTED {
        return;
    }
    let mut harness = harness(with_images(1));
    form(&mut harness, 1);
    let tile = harness.get(By::new().role(Role::ListBoxOption)).rect().center();
    let prompt = harness.get_by_label(PROMPT).rect().center();
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE };
    harness.event(Event::PointerMoved(tile));
    harness.event(button(tile, true));
    harness.run_steps(1);
    for step in 1..=4 {
        harness.event(Event::PointerMoved(tile.lerp(prompt, step as f32 / 4.0)));
        harness.run_steps(1);
    }
    harness.event(button(prompt, false));
    harness.run_steps(2);
    assert!(harness.state().session.draft().img2img.is_some());
}

#[test]
fn the_wheel_scrolls_the_details_that_float_over_a_narrow_window() {
    let mut harness = harness(with_images(1));
    harness.state_mut().go(Page::Library);
    harness.set_size(egui::vec2(1000.0, 600.0));
    harness.run_steps(2);
    harness.get(By::new().role(Role::ListBoxOption)).click();
    harness.run_steps(4);
    let title = |harness: &Harness<'static, App>| harness.get_by_label("Title").rect();
    let before = title(&harness);
    harness.event(Event::PointerMoved(before.center()));
    harness.run_steps(1);
    harness.event(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -120.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: Modifiers::NONE,
    });
    harness.run_steps(20);
    assert!(title(&harness).top() < before.top() - 50.0, "{before:?} → {:?}", title(&harness));
}

#[test]
fn a_title_given_by_something_else_shows_and_the_next_letter_does_not_bring_the_old_one_back() {
    let mut harness = harness(with_images(1));
    harness.state_mut().go(Page::Library);
    harness.run_steps(2);
    harness.get(By::new().role(Role::ListBoxOption)).click();
    harness.run_steps(3);
    let id = harness.state().session.selection().images[0];
    let title = |harness: &Harness<'static, App>| harness.state().session.library().get(id).unwrap().unwrap().title;
    harness.get_by_label("Title").focus();
    harness.run_steps(2);
    harness.get_by_label("Title").type_text("Kite");
    harness.run_steps(2);
    assert_eq!(title(&harness), "Kite");
    // What Claude's tagging does while the details are open.
    harness.state_mut().session.library().set_title(id, "Red kite").unwrap();
    harness.run_steps(2);
    harness.get_by_label("Title").type_text("s");
    harness.run_steps(2);
    let now = title(&harness);
    assert!(now.starts_with("Red") && now.len() == "Red kites".len(), "the letter went into the new title: {now}");
}

#[test]
fn escape_closes_what_is_on_top_and_nothing_else() {
    let mut harness = harness(with_images(2));
    harness.state_mut().go(Page::Library);
    harness.run_steps(2);
    let picked = |harness: &Harness<'static, App>| harness.state().session.selection().images.len();
    harness.query_all(By::new().role(Role::ListBoxOption)).next().unwrap().click_secondary();
    harness.run_steps(2);
    harness.get_by_label("Delete…");
    harness.key_press(Key::Escape);
    harness.run_steps(2);
    assert!(harness.query_by_label("Delete…").is_none(), "the menu is closed");
    assert_eq!(picked(&harness), 1, "and the picture is still picked");
    harness.key_press_modifiers(Modifiers::COMMAND, Key::K);
    harness.run_steps(2);
    harness.key_press(Key::Escape);
    harness.run_steps(2);
    assert_eq!((harness.state().palette.open, picked(&harness)), (false, 1));
    harness.key_press(Key::Escape);
    harness.run_steps(2);
    assert_eq!(picked(&harness), 0, "with nothing on top it clears the selection");
}

#[test]
#[ignore = "renders PNGs to look at; needs an offscreen GPU and SUPERIMAGE_SNAPSHOT_DIR"]
fn changed_states_for_eyes() {
    use super::library_page::{render_harness, shot};
    use superimage_ui_egui::theme::Appearance;
    if std::env::var_os("SUPERIMAGE_SNAPSHOT_DIR").is_none() {
        return;
    }
    let first = |harness: &Harness<'static, App>| harness.query_all(By::new().role(Role::ListBoxOption)).next().unwrap().rect().center();
    let mut create = render_harness(super::fixture::with_pictures(6), Page::Create, Appearance::Dark, [1440.0, 900.0]);
    create.state_mut().run(c::DRAFT_SET, json!({"prompt": "a very detailed kite over the sea at dusk, long exposure, ".repeat(60)}));
    create.query_all(By::new().role(Role::ListBoxOption)).next().unwrap().click();
    create.run_steps(4);
    shot(&mut create, "fix-create-long-prompt.png");

    let mut library = render_harness(super::fixture::with_pictures(6), Page::Library, Appearance::Light, [1000.0, 640.0]);
    library.query_all(By::new().role(Role::ListBoxOption)).next().unwrap().click();
    library.run_steps(4);
    shot(&mut library, "fix-library-narrow.png");
    let pos = first(&library);
    for pressed in [true, false] {
        library.event(Event::PointerMoved(pos));
        library.event(Event::PointerButton { pos, button: egui::PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
    }
    library.run_steps(4);
    shot(&mut library, "fix-library-menu.png");
    library.key_press(Key::Escape);
    library.run_steps(4);
    library.key_press(Key::Delete);
    library.run_steps(4);
    shot(&mut library, "fix-delete-question.png");
    library.key_press(Key::Escape);
    library.run_steps(2);
    let ids: Vec<ImageId> = library.state().session.library().search(&Default::default()).unwrap().images.iter().map(|image| image.id).collect();
    use superimage_ui_egui::gallery::{Key as Picture, lightbox};
    lightbox::compare(library.state_mut(), Picture::Local(ids[0]), Picture::Local(ids[1]));
    library.run_steps(4);
    shot(&mut library, "fix-compare.png");
}
