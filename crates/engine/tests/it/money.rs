//! What a job costs and whose money it is: the limits hold for everything that waits, what is
//! booked is what was charged, and no account pays for another one.

use serde_json::{Value, json};
use superimage_api::Api;
use superimage_core::{Job, JobState, LibraryQuery};
use superimage_engine::Session;
use superimage_engine::commands as c;

use crate::{draft, fixture, png, run_queue, settle};

fn small_picture(session: &mut Session, count: u32) {
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "a kite", "width": 512, "height": 512, "count": count}));
}

fn budget(session: &mut Session, patch: Value) {
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"budget": patch}})).unwrap();
}

fn states(session: &Session) -> Vec<JobState> {
    session.jobs().into_iter().map(|job| job.state).collect()
}

fn held(job: &Job) -> Option<&str> {
    match &job.state {
        JobState::Held { reason } => Some(reason),
        _ => None,
    }
}

#[test]
fn jobs_that_would_pass_a_lowered_limit_wait_on_hold_until_it_allows_them() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    small_picture(session, 1);
    session.execute(c::QUEUE_PAUSE, &Value::Null).unwrap();
    for _ in 0..3 {
        session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    }
    budget(session, json!({"dailyCredits": 2}));
    let jobs = session.jobs();
    assert!(held(&jobs[0]).is_none() && held(&jobs[1]).is_none(), "two fit: {:?}", states(session));
    assert!(held(&jobs[2]).is_some_and(|reason| reason.contains("daily") || reason.contains("today")), "{:?}", jobs[2].state);
    assert!(session.take_notices().iter().any(|notice| notice.title == "Jobs on hold"));

    // Resuming is no way around the limit.
    session.execute(c::QUEUE_RESUME, &Value::Null).unwrap();
    run_queue(session);
    assert!(held(&session.jobs()[2]).is_some(), "{:?}", states(session));
    assert!((session.spent().today.credits - 2.0).abs() < 1e-9);

    budget(session, json!({"dailyCredits": 3}));
    session.execute(c::QUEUE_RESUME, &Value::Null).unwrap();
    run_queue(session);
    assert!(states(session).iter().all(|state| matches!(state, JobState::Done { .. })), "{:?}", states(session));
}

#[test]
fn a_job_let_through_this_time_anyway_is_not_held_and_its_repetition_asks_again() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    small_picture(session, 1);
    budget(session, json!({"monthlyCredits": 0.5}));
    session.allow_over_limit_once(true);
    session.execute(c::GENERATE_RUN, &json!({"confirm": true})).unwrap();
    session.allow_over_limit_once(false);
    // Any change of the settings looks at the queue again.
    budget(session, json!({"monthlyCredits": 0.4}));
    run_queue(session);
    let done = session.jobs()[0].clone();
    assert!(matches!(done.state, JobState::Done { .. }), "{:?}", done.state);
    let again = session.execute(c::QUEUE_RUN_AGAIN, &json!({"id": done.id, "confirm": true})).unwrap_err();
    assert_eq!(again.code(), "OVER_MONTHLY_LIMIT", "the permission was for one job: {again}");
}

#[test]
fn a_price_nobody_publishes_is_booked_as_what_left_the_balance() {
    let mut fixture = fixture();
    fixture.api.add_video_model();
    let session = &mut fixture.session;
    session.execute(c::MODELS_REFRESH, &Value::Null).unwrap();
    settle(session);
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock Video"})).unwrap();
    draft(session, json!({"prompt": "waves"}));
    let listed = session.execute(c::GENERATE_ESTIMATE, &Value::Null).unwrap()["estimate"].clone();
    assert_eq!((listed["exact"].as_bool(), listed["cost"]["gems"].as_f64()), (Some(false), Some(200.0)), "only a price from: {listed}");
    fixture.api.set_video_price(345.0);
    // Meanwhile 50 gems went on supermachine.art: not this job's.
    fixture.api.set_balance(100.0, 450.0);
    session.execute(c::GENERATE_RUN, &json!({"confirm": true})).unwrap();
    run_queue(session);
    assert!(matches!(session.jobs()[0].state, JobState::Done { .. }), "{:?}", session.jobs()[0].state);
    assert_eq!(session.jobs()[0].timing.charged.map(|cost| cost.gems), Some(345.0));
    assert!((session.spent().session.gems - 345.0).abs() < 1e-9 && (session.spent().today.gems - 345.0).abs() < 1e-9, "{:?}", session.spent());
    assert!((session.account().unwrap().gems - 105.0).abs() < 1e-9);
}

#[test]
fn what_failed_on_the_server_is_booked_back() {
    let mut fixture = fixture();
    fixture.api.fail_first_pictures(3, "Generation failed");
    let session = &mut fixture.session;
    small_picture(session, 4);
    let before = session.account().unwrap().credits;
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let job = &session.jobs()[0];
    let JobState::Done { images, .. } = &job.state else { panic!("{:?}", job.state) };
    assert_eq!(images.len(), 1);
    assert_eq!(job.timing.charged.map(|cost| cost.credits), Some(1.0), "three of four were refunded");
    let picture = session.library().get(images[0]).unwrap().unwrap();
    assert!((picture.cost_credits - 1.0).abs() < 1e-9, "the one that came carries its own price: {}", picture.cost_credits);
    let spent = session.spent();
    assert!((spent.today.credits - 1.0).abs() < 1e-9 && (spent.session.credits - 1.0).abs() < 1e-9, "{spent:?}");
    assert!((before - session.account().unwrap().credits - 1.0).abs() < 1e-9);
}

#[test]
fn jobs_from_one_picture_do_not_share_a_batch_while_one_is_running() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    small_picture(session, 1);
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let JobState::Done { images, .. } = session.jobs()[0].state.clone() else { panic!("not done") };
    session.execute(c::DRAFT_FROM_IMAGE, &json!({"id": images[0].0})).unwrap();
    // Both are sent before either is asked for.
    fixture.api.set_polls_needed(2);
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let chained = fixture.api.calls().iter().filter(|(kind, _)| kind == "chain").count();
    assert_eq!(chained, 1, "the second one starts a batch of its own");
    let results: Vec<Vec<_>> = session.jobs()[1..]
        .iter()
        .map(|job| match &job.state {
            JobState::Done { images, .. } => images.clone(),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!((results[0].len(), results[1].len()), (1, 1), "{results:?}");
    assert_ne!(results[0], results[1], "each has its own picture");
}

#[test]
fn describing_a_picture_is_paid_by_the_account_that_asked() {
    let mut fixture = fixture();
    let first = fixture.session.active_profile_id();
    let path = fixture.dir.join("in.png");
    std::fs::write(&path, png()).unwrap();
    let session = &mut fixture.session;
    session.execute(c::PROFILE_ADD, &json!({"name": "Second", "key": "sk-second-000000"})).unwrap();
    settle(session);
    let second = session.active_profile_id();
    session.execute(c::PROFILE_SWITCH, &json!({"id": first})).unwrap();
    settle(session);
    let asked = session.execute(c::TOOL_DESCRIBE, &json!({"image": path.to_string_lossy()})).unwrap();
    // The answer comes in after the user switched.
    let started = std::time::Instant::now();
    while !fixture.api.calls().iter().any(|(_, detail)| detail == "image-to-prompt") && started.elapsed().as_secs() < 5 {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    session.execute(c::PROFILE_SWITCH, &json!({"id": second})).unwrap();
    settle(session);
    let spent = |profile: &str| session.library().spent_since(0, Some(profile)).unwrap().credits;
    assert!((spent(&first) - 0.4).abs() < 1e-9 && spent(&second).abs() < 1e-9, "{asked}: {} and {}", spent(&first), spent(&second));
}

#[test]
fn deleting_in_the_cloud_too_leaves_the_pictures_of_another_account_alone() {
    let mut fixture = fixture();
    let first = fixture.session.active_profile_id();
    let session = &mut fixture.session;
    small_picture(session, 1);
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    session.execute(c::PROFILE_ADD, &json!({"name": "Second", "key": "sk-second-000000"})).unwrap();
    settle(session);
    assert_ne!(session.active_profile_id(), first);
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let bin = fixture.dir.join("recycle-bin");
    session.library().set_recycle_dir(Some(bin));
    let ids: Vec<i64> =
        session.library().search(&LibraryQuery { limit: 10, ..LibraryQuery::default() }).unwrap().images.iter().map(|image| image.id.0).collect();
    assert_eq!(ids.len(), 2);
    let answer = session.execute(c::LIBRARY_DELETE, &json!({"ids": ids, "cloud": true, "confirm": true})).unwrap();
    settle(session);
    assert_eq!((answer["deleted"].as_u64(), answer["notDeletedInCloud"].as_u64()), (Some(2), Some(1)), "{answer}");
    let deleted = fixture.api.calls().iter().filter(|(kind, _)| kind == "deleteImage").count();
    assert_eq!(deleted, 1, "only the account in use can delete its pictures");
    assert!(session.take_notices().iter().any(|notice| notice.body.contains("another account")));
    assert_eq!(fixture.api.image(&"img-does-not-exist".into()).unwrap_err().code(), "NOT_FOUND");
}

#[test]
fn an_empty_selection_clears_and_never_means_everything_or_the_last_picture() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    small_picture(session, 2);
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let JobState::Done { images, .. } = session.jobs()[0].state.clone() else { panic!("not done") };
    session.execute(c::LIBRARY_SELECT, &json!({"ids": [images[0].0, images[1].0], "focus": images[0].0})).unwrap();
    // A script that found nothing to delete must not delete what is selected.
    let _ = session.execute(c::LIBRARY_DELETE, &json!({"ids": [], "confirm": true}));
    assert_eq!(session.library().search(&LibraryQuery { limit: 10, ..LibraryQuery::default() }).unwrap().total, 2);
    session.execute(c::LIBRARY_SELECT, &json!({"ids": []})).unwrap();
    assert!(session.selection().images.is_empty(), "{:?}", session.selection().images);
}

#[test]
fn inputs_a_premium_model_does_not_take_are_refused_and_not_replaced_by_its_defaults() {
    let mut fixture = fixture();
    fixture.api.add_model(json!({"id": "gem-2", "slug": "mock-studio", "title": "Mock Studio", "type": "image", "usesGems": true, "gemPrice": 10,
        "inputSchema": {"inputs": [
            {"name": "positivePrompt", "type": "textarea", "required": true},
            {"name": "duration", "type": "slider", "default": 5, "min": 1, "max": 8},
            {"name": "startImage", "type": "dropzone"},
            {"name": "referenceImages", "type": "dropzone", "maxFiles": 3},
            {"name": "seed", "type": "number", "max": 1000}]}}));
    let session = &mut fixture.session;
    session.execute(c::MODELS_REFRESH, &Value::Null).unwrap();
    settle(session);
    let mut ask = |inputs: Value, seed: Value| {
        session.execute(c::GENERATE_REQUEST, &json!({"model": "Mock Studio", "prompt": "x", "inputs": inputs, "seed": seed, "confirm": true}))
    };
    let refused = ask(json!({"duration": 10}), Value::Null).unwrap_err().to_string();
    assert!(refused.contains("duration") && refused.contains("1 to 8"), "{refused}");
    let refused = ask(json!({"length": 5}), Value::Null).unwrap_err().to_string();
    assert!(refused.contains("length") && refused.contains("duration"), "it names what there is: {refused}");
    let refused = ask(json!({"startImage": "C:\\private.png"}), Value::Null).unwrap_err().to_string();
    assert!(refused.contains("startImage"), "a bare file name is no picture here: {refused}");
    let refused = ask(json!({"referenceImages": ["https://example.com/a.png", "C:\\private.png"]}), Value::Null).unwrap_err().to_string();
    assert!(refused.contains("referenceImages"), "nor in a list: {refused}");
    ask(json!({"duration": 7, "startImage": "https://example.com/a.png", "referenceImages": "https://example.com/b.png"}), json!(42)).unwrap();
    let job = session.jobs().pop().unwrap();
    let superimage_core::JobRequest::Gem { request, .. } = &job.request else { panic!("{:?}", job.request) };
    let sent = &request.form_values;
    assert_eq!((sent["duration"].as_f64(), sent["seed"].as_u64()), (Some(7.0), Some(42)), "{sent:?}");
    assert_eq!(sent["startImage"]["value"], "https://example.com/a.png");
    assert_eq!(sent["referenceImages"][0]["value"], "https://example.com/b.png", "one picture is a list of one: {sent:?}");
    // One that takes no seed says so instead of leaving it out silently.
    let answer = session.execute(c::GENERATE_QUOTE, &json!({"model": "Mock Premium", "prompt": "x", "seed": 7})).unwrap();
    assert!(answer["warnings"].to_string().contains("no seed"), "{answer}");
}

#[test]
fn a_job_on_hold_ends_the_waiting_and_stands_in_nobodys_way() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    small_picture(session, 4);
    session.execute(c::QUEUE_PAUSE, &Value::Null).unwrap();
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    budget(session, json!({"dailyCredits": 3}));
    let job = session.jobs()[0].clone();
    assert!(held(&job).is_some(), "{:?}", job.state);
    let started = std::time::Instant::now();
    let waited = session.wait_jobs(&[job.id], std::time::Duration::from_secs(20));
    assert!(started.elapsed().as_secs() < 5 && held(&waited[0]).is_some(), "there is nothing to wait for");
    // It did not run, so its price is not in the way of one that fits.
    small_picture(session, 1);
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
}
