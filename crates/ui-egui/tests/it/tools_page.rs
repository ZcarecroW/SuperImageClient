//! The Tools page: running a tool on a picture chosen in the image picker, watch folders,
//! wildcard lists.

use egui_kittest::kittest::{By, Queryable as _};
use superimage_core::{ImageRef, JobRequest, JobState, ToolKind};
use superimage_ui_egui::app::Page;
use superimage_ui_egui::pages::tools::View;

use super::fixture;
use super::settle;

/// The tool and factor of the newest job, and its input image.
fn last_upscale(harness: &egui_kittest::Harness<'static, superimage_ui_egui::App>) -> (ToolKind, Option<f64>, ImageRef) {
    let job = harness.state().session.jobs().pop().expect("a job was queued");
    let JobRequest::Tool { request, image, .. } = job.request else { panic!("not a tool job: {:?}", job.request) };
    (request.tool, request.settings.get("factor").and_then(serde_json::Value::as_f64), image)
}

#[test]
fn a_picture_chosen_in_the_picker_is_upscaled_with_the_chosen_factor() {
    let mut harness = super::harness(fixture::with_images(1));
    let generated = harness.state().session.jobs().pop().expect("the fixture's generation");
    let JobState::Done { images, .. } = generated.state else { panic!("the fixture's job is done") };
    let image = images[0];
    harness.state_mut().go(Page::Tools);
    settle(&mut harness);

    harness.get_by_role_and_label(egui::Role::Button, "Upscale").click();
    settle(&mut harness);
    harness.get_by_label("Choose image…").click();
    settle(&mut harness);
    assert!(harness.state().picker.is_some(), "the picker opened");
    // The newest pictures come first; a click picks, the button uses it.
    // Picker tiles are named "Choose #id …", apart from the page's own tiles.
    let tile = format!("Choose #{image} ");
    harness.get(By::new().role(egui::Role::ListBoxOption).label_contains(&tile)).click();
    settle(&mut harness);
    harness.get_by_label("Use this image").click();
    settle(&mut harness);
    assert!(harness.state().picker.is_none(), "using a picture closes the picker");
    assert_eq!(harness.state().tools.input(), Some(&ImageRef::Library(image)));

    harness.get_by_label("4×").click();
    settle(&mut harness);
    harness.get_by_label("Run · 2 credits").click();
    settle(&mut harness);
    assert_eq!(last_upscale(&harness), (ToolKind::Upscale, Some(4.0), ImageRef::Library(image)), "the chip chose the factor");

    harness.get_by_label("2×").click();
    settle(&mut harness);
    harness.get_by_label("Run · 2 credits").click();
    settle(&mut harness);
    assert_eq!(harness.state().session.jobs().len(), 3, "the generation and two upscales");
    assert_eq!(last_upscale(&harness), (ToolKind::Upscale, Some(2.0), ImageRef::Library(image)));
}

#[test]
fn the_picker_closes_without_a_pick_and_every_control_in_it_has_its_own_name() {
    let mut harness = super::harness(fixture::with_images(2));
    harness.state_mut().go(Page::Tools);
    settle(&mut harness);
    harness.get_by_label("Choose image…").click();
    settle(&mut harness);
    for tab in ["Recent pictures", "Search the library", "Pictures in the Supermachine cloud", "A picture on this computer"] {
        harness.get_by_label(tab).click();
        settle(&mut harness);
        assert_eq!(super::duplicate_control_names(&harness), Vec::<String>::new(), "on the tab {tab}");
    }
    harness.get_by_label("Cancel choosing an image").click();
    settle(&mut harness);
    assert!(harness.state().picker.is_none());
    assert_eq!(harness.state().tools.input(), None, "cancelling picks nothing");
}

#[test]
fn the_picker_sets_a_create_reference_slot() {
    let mut harness = super::harness(fixture::with_images(1));
    let generated = harness.state().session.jobs().pop().expect("the fixture's generation");
    let JobState::Done { images, .. } = generated.state else { panic!("the fixture's job is done") };
    let target = superimage_ui_egui::gallery::picker::Target::Draft { slot: "img2img".into(), append: false };
    superimage_ui_egui::gallery::picker::open(harness.state_mut(), target, "the reference image");
    settle(&mut harness);
    let tile = format!("Choose #{} ", images[0]);
    harness.get(By::new().role(egui::Role::ListBoxOption).label_contains(&tile)).click();
    settle(&mut harness);
    harness.get_by_label("Use this image").click();
    settle(&mut harness);
    let reference = harness.state().session.draft().img2img.as_ref().map(|input| input.image.clone());
    assert_eq!(reference, Some(ImageRef::Library(images[0])), "the reference is the picked picture");
}

#[test]
fn a_watch_folder_added_on_the_page_keeps_its_output_folder_and_naming() {
    let mut harness = super::harness(fixture::with_images(0));
    let dir = fixture::temp_dir();
    let (watched, output) = (dir.join("in"), dir.join("out"));
    std::fs::create_dir_all(&watched).unwrap();
    harness.state_mut().go(Page::Tools);
    harness.state_mut().tools.open_watch_form(&watched.to_string_lossy(), None);
    settle(&mut harness);
    harness.get_by_label("Results: only a folder").click();
    settle(&mut harness);
    harness.get_by_label("Output folder").focus();
    settle(&mut harness);
    harness.get_by_label("Output folder").type_text(&output.to_string_lossy());
    settle(&mut harness);
    harness.get_by_label("File names: add a prefix").click();
    settle(&mut harness);
    harness.get_by_label("Original: move to processed").click();
    settle(&mut harness);
    harness.get_by_label("Start watching").click();
    settle(&mut harness);

    let folders = harness.state().session.settings().watch_folders.clone();
    assert_eq!(folders.len(), 1, "the folder was added");
    let folder = &folders[0];
    assert_eq!(folder.output_folder, output.to_string_lossy());
    assert!(!folder.to_library, "only a folder");
    assert!(folder.template().ends_with("{name}"), "a prefix keeps the name at the end: {}", folder.template());
    assert_eq!(folder.original, superimage_core::settings::WatchOriginal::Processed);
    assert_eq!(super::duplicate_control_names(&harness), Vec::<String>::new());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn inserting_a_starter_list_changes_the_create_prompt_and_its_preview() {
    let mut harness = super::harness(fixture::with_images(0));
    harness.state_mut().go(Page::Tools);
    harness.state_mut().tools.show_view(View::Wildcards);
    harness.state_mut().run(superimage_engine::commands::DRAFT_SET, serde_json::json!({"prompt": "a vintage car"}));
    settle(&mut harness);
    // The starter lists are below the fold of the test window: accessibility clicks reach them.
    harness.get_by_label("Add starter list colours").click_accesskit();
    settle(&mut harness);
    harness.get_by_label("Insert __colours__ into the prompt").click_accesskit();
    settle(&mut harness);
    assert_eq!(harness.state().session.draft().prompt, "a vintage car, __colours__");
    // The preview reads "your next 4 prompts" and shows what the expansion makes of the prompt.
    assert!(harness.query_by_label_contains("Your next 4 prompts could look like this").is_some());
    let lists = harness.state().session.workspace().wildcards.clone();
    let expected = superimage_core::wildcards::expand_random("a vintage car, __colours__", &lists, 4, 1).expect("the list was added");
    for prompt in &expected {
        assert!(harness.query_all_by_label(prompt).count() >= 1, "{prompt} is in the preview");
    }
    assert_eq!(super::duplicate_control_names(&harness), Vec::<String>::new());
}

#[test]
fn a_wildcard_list_added_on_the_page_expands_in_prompts() {
    let mut harness = super::harness(fixture::with_images(0));
    harness.state_mut().go(Page::Tools);
    settle(&mut harness);
    harness.get_by_label("Wildcard lists").click();
    settle(&mut harness);
    harness.get_by_label("New list…").click();
    settle(&mut harness);
    harness.get_by_label("List name").focus();
    settle(&mut harness);
    harness.get_by_label("List name").type_text("animals");
    settle(&mut harness);
    harness.get_by_label("List values, one per line").focus();
    settle(&mut harness);
    harness.get_by_label("List values, one per line").type_text("cat\nfox");
    settle(&mut harness);
    harness.get_by_label("Save list").click();
    settle(&mut harness);

    let lists = &harness.state().session.workspace().wildcards;
    let prompts = superimage_core::wildcards::expand_all("a __animals__ in snow", lists).expect("the list exists");
    assert_eq!(prompts, ["a cat in snow", "a fox in snow"]);
}
