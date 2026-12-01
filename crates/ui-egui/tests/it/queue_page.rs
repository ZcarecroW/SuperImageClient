//! The Queue page: pause and resume, retry.

use egui_kittest::kittest::Queryable as _;
use serde_json::json;
use superimage_core::JobState;
use superimage_engine::commands as c;
use superimage_ui_egui::app::Page;

use super::fixture;

type Harness = egui_kittest::Harness<'static, superimage_ui_egui::App>;

/// Runs until the window is still. Background tasks the app starts (the account, the Claude
/// check) may finish at any moment and ask for a frame each, so a busy machine gets a few tries.
pub(super) fn settle(harness: &mut Harness) {
    for _ in 0..5 {
        if harness.try_run().is_ok() {
            return;
        }
    }
    harness.run();
}

fn step(harness: &mut Harness, times: usize) {
    for _ in 0..times {
        harness.state_mut().session.step_runner();
        settle(harness);
    }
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
    harness.get_by_label_contains("Show results of job");
}

#[test]
fn a_failed_job_offers_retry_and_retrying_queues_it_again() {
    let mut harness = super::harness(fixture::with_images(0));
    let missing = fixture::temp_dir().join("not-there.png");
    harness.state_mut().run(c::TOOL_RUN, json!({"tool": "upscale", "image": missing.to_string_lossy(), "settings": {"factor": 2.0}}));
    step(&mut harness, 5);
    let failed = harness.state().session.jobs().pop().expect("the tool job was queued");
    assert!(matches!(failed.state, JobState::Failed { .. }), "a missing file fails the job: {:?}", failed.state);

    harness.state_mut().go(Page::Queue);
    settle(&mut harness);
    harness.get_by_label_contains("Retry job").click();
    settle(&mut harness);
    let jobs = harness.state().session.jobs();
    assert_eq!(jobs.len(), 2, "the failed job stays and a new one is queued");
    let again = jobs.last().expect("two jobs");
    assert_ne!(again.id, failed.id);
    assert_eq!(again.request, failed.request, "the same request is sent again");
    assert!(matches!(again.state, JobState::Queued), "{:?}", again.state);
}
