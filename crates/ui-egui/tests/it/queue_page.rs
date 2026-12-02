//! The Queue page: pause and resume, retry, and a job's details in place (run again, load into
//! Create, its pictures' details) without a trip to the Library.

use egui_kittest::kittest::{NodeT as _, Queryable as _};
use serde_json::json;
use superimage_core::{JobId, JobState};
use superimage_engine::commands as c;
use superimage_ui_egui::app::Page;

use super::fixture;

type Harness = egui_kittest::Harness<'static, superimage_ui_egui::App>;

use super::settle;

fn step(harness: &mut Harness, times: usize) {
    for _ in 0..times {
        harness.state_mut().session.step_runner();
        settle(harness);
    }
}

/// A queue with one finished generation of `count` pictures, on the Queue page.
fn finished_job(count: u32) -> (Harness, JobId) {
    let mut harness = super::harness(fixture::with_images(0));
    let app = harness.state_mut();
    app.run(c::DRAFT_SET_MODEL, json!({"model": "Mock General"}));
    app.run(c::DRAFT_SET, json!({"prompt": "a quiet harbour at dawn", "width": 512, "height": 512, "count": count}));
    app.run(c::GENERATE_RUN, json!({}));
    step(&mut harness, 10);
    let job = harness.state().session.jobs().pop().expect("a job was queued");
    assert!(matches!(job.state, JobState::Done { .. }), "{:?}", job.state);
    harness.state_mut().go(Page::Queue);
    settle(&mut harness);
    (harness, job.id)
}

/// A queue with one failed tool run (its input file is missing), on the Queue page.
fn failed_job() -> (Harness, JobId) {
    let mut harness = super::harness(fixture::with_images(0));
    let missing = fixture::temp_dir().join("not-there.png");
    harness.state_mut().run(c::TOOL_RUN, json!({"tool": "upscale", "image": missing.to_string_lossy(), "settings": {"factor": 2.0}}));
    step(&mut harness, 5);
    let failed = harness.state().session.jobs().pop().expect("the tool job was queued");
    assert!(matches!(failed.state, JobState::Failed { .. }), "a missing file fails the job: {:?}", failed.state);
    harness.state_mut().go(Page::Queue);
    settle(&mut harness);
    (harness, failed.id)
}

#[test]
fn pausing_from_the_page_holds_a_new_job_and_resuming_sends_it() {
    let mut harness = super::harness(fixture::with_images(0));
    harness.state_mut().go(Page::Queue);
    settle(&mut harness);
    harness.get_by_label("Pause queue").click();
    settle(&mut harness);
    assert!(harness.state().session.queue_paused(), "the button paused the queue");

    let app = harness.state_mut();
    app.run(c::DRAFT_SET_MODEL, json!({"model": "Mock General"}));
    app.run(c::DRAFT_SET, json!({"prompt": "a quiet harbour at dawn", "width": 512, "height": 512}));
    app.run(c::GENERATE_RUN, json!({}));
    step(&mut harness, 10);
    let job = harness.state().session.jobs().pop().expect("a job was queued");
    assert!(matches!(job.state, JobState::Queued | JobState::Held { .. }), "a paused queue sends nothing: {:?}", job.state);

    harness.get_by_label("Resume queue").click();
    settle(&mut harness);
    assert!(!harness.state().session.queue_paused());
    step(&mut harness, 20);
    let job = harness.state().session.job(job.id).expect("the job is still listed");
    assert!(matches!(job.state, JobState::Done { .. }), "resuming sent it: {:?}", job.state);
    harness.get_by_label_contains(&format!("Job {} · Done", job.id));
}

#[test]
fn a_failed_job_offers_retry_and_retrying_queues_it_again() {
    let (mut harness, failed) = failed_job();
    let original = harness.state().session.job(failed).expect("listed");
    harness.get_by_label_contains("Retry job").click();
    settle(&mut harness);
    let jobs = harness.state().session.jobs();
    assert_eq!(jobs.len(), 1, "the new job replaces the failed one");
    let again = jobs.last().expect("one job");
    assert_ne!(again.id, failed);
    assert_eq!(again.request, original.request, "the same request is sent again");
    assert!(matches!(again.state, JobState::Queued), "{:?}", again.state);
    assert_eq!(again.timing, Default::default(), "the retry starts without the failed job's times");
    // A second click (a double click) finds nothing left to retry: it cannot pay twice.
    assert!(harness.query_by_label_contains("Retry job").is_none(), "the Retry button is gone");
    assert!(harness.state_mut().run(c::QUEUE_RETRY, json!({"id": failed.0})).is_none());
    assert_eq!(harness.state().session.jobs().len(), 1);
}

#[test]
fn clicking_a_job_shows_its_details_in_place_and_records_when_it_ran() {
    let (mut harness, id) = finished_job(2);
    assert!(harness.query_by_label(&format!("Details of job {id}")).is_none(), "nothing is open before a click");
    harness.get_by_label_contains(&format!("Job {id} · Done")).click();
    settle(&mut harness);
    assert_eq!(harness.state().ui.page, Page::Queue, "a click never leaves the page");
    harness.get_by_label(&format!("Details of job {id}"));
    harness.get_by_label(&format!("Run again (details of job {id})"));
    harness.get_by_label(&format!("Load job {id} into Create"));
    harness.get_by_label(&format!("Copy the prompt of job {id}"));

    // The same facts reach scripts: when it was accepted and ended, and what it was charged.
    let details = harness.state_mut().run(c::QUEUE_GET, json!({"id": id.0})).expect("queue.get answers");
    let (queued, started, finished) = (details["queuedAt"].as_i64(), details["startedAt"].as_i64(), details["finishedAt"].as_i64());
    let (queued, started, finished) = (queued.expect("queued"), started.expect("started"), finished.expect("finished"));
    assert!(queued <= started && started <= finished, "{queued} <= {started} <= {finished}");
    assert_eq!(details["charged"]["credits"].as_f64(), details["estimate"]["cost"]["credits"].as_f64(), "a generation is charged its price");
    assert_eq!(details["images"].as_array().map(Vec::len), Some(2));
    assert_eq!(details["parameters"]["Size"], "512 × 512");

    // Esc closes the details.
    harness.key_press(egui::Key::Escape);
    settle(&mut harness);
    assert!(harness.query_by_label(&format!("Details of job {id}")).is_none(), "Esc closed the details");
}

#[test]
fn a_picture_of_a_job_shows_the_picture_details_and_back_returns_to_the_job() {
    let (mut harness, id) = finished_job(2);
    let first = match harness.state().session.job(id).map(|job| job.state) {
        Some(JobState::Done { images, .. }) => images[0],
        other => panic!("{other:?}"),
    };
    harness.get_by_label(&format!("Picture #{} of job {id}", first.0)).click();
    settle(&mut harness);
    assert_eq!(harness.state().ui.page, Page::Queue, "the Library opens only when asked for");
    assert_eq!(harness.state().session.selection().focus, Some(first), "the picture is the one the details show");
    harness.get_by_label(&format!("Back to the details of job {id}")).click();
    settle(&mut harness);
    harness.get_by_label(&format!("Details of job {id}"));

    // The Library opens when asked for, with the job's pictures selected.
    // The button sits below the fold of the details panel at 1440 × 900: scroll to it first.
    let show = format!("Show the pictures of job {id} in the library");
    harness.get_by_label(&show).scroll_to_me();
    harness.run();
    harness.get_by_label(&show).click();
    settle(&mut harness);
    assert_eq!(harness.state().ui.page, Page::Library);
    assert_eq!(harness.state().session.selection().images.len(), 2);
}

#[test]
fn run_again_queues_a_copy_and_keeps_the_original() {
    let (mut harness, id) = finished_job(1);
    let original = harness.state().session.job(id).expect("listed");
    harness.state_mut().queue.select(Some(id));
    settle(&mut harness);
    harness.get_by_label(&format!("Run again (details of job {id})")).click();
    settle(&mut harness);
    let jobs = harness.state().session.jobs();
    assert_eq!(jobs.len(), 2, "the original stays and a copy is queued");
    let copy = jobs.iter().find(|job| job.id != id).expect("a copy");
    assert_eq!(copy.request, original.request, "the same request");
    assert!(matches!(copy.state, JobState::Queued), "{:?}", copy.state);
    assert!(matches!(harness.state().session.job(id).map(|job| job.state), Some(JobState::Done { .. })), "the original is untouched");
    assert_eq!(harness.state().queue.selected(), Some(copy.id), "the details follow the copy");
    step(&mut harness, 10);
    assert!(matches!(harness.state().session.job(copy.id).map(|job| job.state), Some(JobState::Done { .. })), "the copy ran");
}

#[test]
fn load_into_create_puts_the_job_settings_into_the_form_and_opens_create() {
    let (mut harness, id) = finished_job(1);
    harness.state_mut().run(c::DRAFT_SET, json!({"prompt": "something else entirely", "width": 1024, "height": 1024}));
    harness.state_mut().queue.select(Some(id));
    settle(&mut harness);
    harness.get_by_label(&format!("Load job {id} into Create")).click();
    settle(&mut harness);
    assert_eq!(harness.state().ui.page, Page::Create);
    let draft = harness.state().session.draft();
    assert_eq!(draft.prompt, "a quiet harbour at dawn");
    assert_eq!((draft.width, draft.height), (512, 512));
}

#[test]
fn a_failed_job_explains_itself_and_has_no_create_settings_to_load() {
    let (mut harness, id) = failed_job();
    harness.get_by_label_contains(&format!("Job {id} · Failed")).click();
    settle(&mut harness);
    harness.get_by_label_contains("An input picture could not be read");
    let load_label = format!("Load job {id} into Create");
    let load = harness.get_by_label(&load_label);
    assert!(load.accesskit_node().is_disabled(), "a tool run has no Create settings");
    // Retry from the details: they follow the job to its retry.
    harness.get_by_label(&format!("Retry (details of job {id})")).click();
    settle(&mut harness);
    let again = harness.state().session.jobs().pop().expect("the retry");
    assert_ne!(again.id, id);
    assert_eq!(harness.state().queue.selected(), Some(again.id));
}
