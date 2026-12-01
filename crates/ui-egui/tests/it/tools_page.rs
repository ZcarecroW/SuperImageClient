//! The Tools page: running a tool on the selected image, wildcard lists.

use egui_kittest::kittest::Queryable as _;
use superimage_core::{ImageRef, JobRequest, JobState, ToolKind};
use superimage_ui_egui::app::Page;

use super::fixture;
use super::queue_page::settle;

/// The tool and factor of the newest job, and its input image.
fn last_upscale(harness: &egui_kittest::Harness<'static, superimage_ui_egui::App>) -> (ToolKind, Option<f64>, ImageRef) {
    let job = harness.state().session.jobs().pop().expect("a job was queued");
    let JobRequest::Tool { request, image, .. } = job.request else { panic!("not a tool job: {:?}", job.request) };
    (request.tool, request.settings.get("factor").and_then(serde_json::Value::as_f64), image)
}

#[test]
fn upscaling_the_focused_image_queues_a_tool_job_with_the_chosen_factor() {
    let mut harness = super::harness(fixture::with_images(1));
    let generated = harness.state().session.jobs().pop().expect("the fixture's generation");
    let JobState::Done { images, .. } = generated.state else { panic!("the fixture's job is done") };
    let image = images[0];
    harness.state_mut().focus_image(image);
    harness.state_mut().go(Page::Tools);
    settle(&mut harness);

    harness.get_by_role_and_label(egui::Role::Button, "Upscale").click();
    settle(&mut harness);
    harness.get_by_label("Use selected image").click();
    settle(&mut harness);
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
