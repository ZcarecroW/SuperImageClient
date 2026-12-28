//! The engine's one integration binary: a session over a simulated Supermachine, a scripted
//! Claude and a real library in a temporary folder. The runner is stepped by hand.

mod first_seen;
mod hiccup;
mod money;
mod programs;
mod sync;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use superimage_api::{ApiError, MockApi};
use superimage_claude::MockClaude;
use superimage_core::{JobState, LibraryQuery};
use superimage_engine::commands::{self as c};
use superimage_engine::{CommandError, Role, Services, Session, library_database};
use superimage_library::Library;
use superimage_platform::MemoryKeyStore;

struct Fixture {
    session: Session,
    api: Arc<MockApi>,
    claude: Arc<MockClaude>,
    dir: Dir,
}

/// The test's folder, removed at its end: the last field of [`Fixture`], so the session has closed
/// its files by then (Windows keeps a folder with open files).
struct Dir(PathBuf);

impl std::ops::Deref for Dir {
    type Target = PathBuf;
    fn deref(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        // A thread that is just ending may still have a file open.
        for _ in 0..20 {
            if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn temp_dir() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("superimage-engine-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn services(dir: &std::path::Path, api: Arc<MockApi>, claude: Arc<MockClaude>) -> Services {
    let root = dir.join("library");
    let library = Arc::new(Library::open(&root, &library_database(&root)).unwrap());
    Services {
        api,
        library,
        claude,
        keys: Arc::new(MemoryKeyStore::default()),
        config_dir: dir.join("config"),
        data_dir: dir.join("data"),
        cli_exe: None,
        persist: false,
        background: false,
        role: superimage_engine::Role::App,
    }
}

/// A session with an account and the mock catalog loaded.
fn fixture() -> Fixture {
    let dir = temp_dir();
    let api = Arc::new(MockApi::new());
    let claude = Arc::new(MockClaude::default());
    let mut session = Session::open(services(&dir, api.clone(), claude.clone()));
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    settle(&mut session);
    Fixture { session, api, claude, dir: Dir(dir) }
}

/// Pumps until no background task is running.
fn settle(session: &mut Session) {
    let start = Instant::now();
    while session.tasks().any(|task| task.outcome.is_none()) && start.elapsed() < Duration::from_secs(5) {
        session.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    session.pump();
}

/// Steps the runner until every job is finished.
fn run_queue(session: &mut Session) {
    for _ in 0..200 {
        session.step_runner();
        session.pump();
        if session.jobs().iter().all(|job| job.state.is_finished() || matches!(job.state, JobState::Held { .. })) {
            return;
        }
    }
    panic!("the queue did not finish: {:?}", session.jobs().iter().map(|job| job.state.clone()).collect::<Vec<_>>());
}

fn draft(session: &mut Session, patch: Value) {
    session.execute(c::DRAFT_SET, &patch).unwrap();
}

#[test]
fn a_new_profile_loads_the_account_and_the_catalog_and_picks_a_model() {
    let fixture = fixture();
    let session = &fixture.session;
    assert_eq!(session.account().map(|account| account.email.as_str()), Some("test@example.com"));
    assert!(!session.catalog().is_empty());
    assert!(session.draft().model_id.is_some(), "the form gets a default model");
    assert!(session.settings().profiles[0].key_hint.ends_with("123456"));
}

#[test]
fn generating_queues_a_job_that_ends_in_the_library_with_its_settings_and_cost() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "a red fox in snow", "width": 512, "height": 512, "count": 2}));
    let answer = session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    assert_eq!(answer["images"], 2);
    run_queue(session);
    let job = session.jobs().pop().unwrap();
    let JobState::Done { images, .. } = &job.state else { panic!("job ended as {:?}", job.state) };
    assert_eq!(images.len(), 2);
    let stored = session.library().get(images[0]).unwrap().unwrap();
    assert!(stored.prompt.contains("red fox"));
    assert_eq!(stored.model_title, "Mock General");
    assert!((stored.cost_credits - 1.0).abs() < 1e-9, "each image carries its share of the cost");
    assert!((session.spent().session.credits - 2.0).abs() < 1e-9);
    assert!(session.take_notices().iter().any(|notice| notice.desktop));
    // Remixing it loads the same form back.
    draft(session, json!({"prompt": "something else"}));
    session.execute(c::DRAFT_FROM_IMAGE, &json!({"id": images[0].0})).unwrap();
    assert_eq!(session.draft().prompt, "a red fox in snow");
}

#[test]
fn spending_above_the_threshold_asks_first_and_a_daily_limit_refuses() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "x", "width": 1024, "height": 1024, "count": 4}));
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"budget": {"confirmAboveCredits": 5}}})).unwrap();
    let asked = session.execute(c::GENERATE_RUN, &Value::Null).unwrap_err();
    assert!(matches!(asked, CommandError::NeedsConfirmation { .. }), "{asked:?}");
    assert!(session.jobs().is_empty(), "nothing is queued before the answer");
    session.execute(c::GENERATE_RUN, &json!({"confirm": true})).unwrap();
    run_queue(session);
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"budget": {"dailyCredits": 7}}})).unwrap();
    let blocked = session.execute(c::GENERATE_RUN, &json!({"confirm": true})).unwrap_err();
    assert!(matches!(blocked, CommandError::Blocked(_)), "{blocked:?}");
}

#[test]
fn a_rate_limited_submission_is_retried_and_a_rejected_one_fails_with_the_reason() {
    let mut fixture = fixture();
    fixture.api.fail_next_submission(ApiError::RateLimited { retry_after_secs: 0 });
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "x", "width": 512, "height": 512}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    assert!(matches!(session.jobs()[0].state, JobState::Done { .. }), "{:?}", session.jobs()[0].state);

    fixture.api.fail_next_submission(ApiError::InsufficientCredits("Not enough credits. Required: 4, Available: 2.5".into()));
    let session = &mut fixture.session;
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let JobState::Failed { error } = &session.jobs()[1].state else { panic!("expected a failure") };
    assert!(error.contains("Not enough credits"));
}

#[test]
fn the_monthly_limit_stops_paid_starts_warns_and_lets_one_through_only_when_the_window_allows() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "x", "width": 512, "height": 512, "count": 1}));
    let price = session.execute(c::GENERATE_ESTIMATE, &Value::Null).unwrap()["estimate"]["cost"]["credits"].as_f64().unwrap();
    assert!(price > 0.0);
    // A limit a quarter above one image: the first fits (80 % used), the second would pass it.
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"budget": {"monthlyCredits": price * 1.25}}})).unwrap();
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let notices = session.take_notices();
    assert!(notices.iter().any(|notice| notice.title == "75 % of this month's limit used"), "a warning came: {notices:?}");
    let refused = session.execute(c::GENERATE_RUN, &json!({"confirm": true})).unwrap_err();
    assert_eq!(refused.code(), "OVER_MONTHLY_LIMIT", "confirm alone (what an agent sends) does not pass the limit: {refused}");
    assert_eq!(session.jobs().len(), 1, "nothing was queued");
    // The window's "this time anyway" lets exactly one through.
    session.allow_over_limit_once(true);
    session.execute(c::GENERATE_RUN, &json!({"confirm": true})).unwrap();
    session.allow_over_limit_once(false);
    assert_eq!(session.jobs().len(), 2);
    run_queue(session);
    session.pump();
    let notices = session.take_notices();
    assert!(notices.iter().any(|notice| notice.title == "This month's limit is reached"), "{notices:?}");
    assert_eq!(session.execute(c::GENERATE_RUN, &json!({"confirm": true})).unwrap_err().code(), "OVER_MONTHLY_LIMIT", "the next one asks again");
    session.pump();
    assert!(session.take_notices().iter().all(|notice| !notice.title.contains("limit")), "each warning comes once a month");
}

#[test]
fn a_budget_month_runs_from_its_start_day_and_short_months_start_on_their_last_day() {
    let date = jiff::civil::date;
    let month = superimage_engine::budget_month;
    assert_eq!(month(date(2026, 12, 2), 1), (date(2026, 12, 1), date(2026, 12, 31)));
    assert_eq!(month(date(2026, 12, 2), 15), (date(2026, 11, 15), date(2026, 12, 14)), "before the start day: last month's period");
    assert_eq!(month(date(2027, 2, 28), 31), (date(2027, 2, 28), date(2027, 3, 30)));
    assert_eq!(month(date(2027, 3, 1), 31), (date(2027, 2, 28), date(2027, 3, 30)));
}

#[test]
fn a_submission_that_fails_with_a_server_error_or_no_answer_is_never_sent_again() {
    // The mock answers the next submission normally, so a resend would end in Done.
    let failures = [ApiError::Server { status: 502, message: "Bad gateway".into() }, ApiError::NoAnswer("the answer took too long".into())];
    for failure in failures {
        let mut fixture = fixture();
        fixture.api.fail_next_submission(failure.clone());
        let session = &mut fixture.session;
        session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
        draft(session, json!({"prompt": "x", "width": 512, "height": 512}));
        session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
        run_queue(session);
        let JobState::Failed { error } = &session.jobs()[0].state else {
            panic!("{failure:?}: expected a failure, got {:?}", session.jobs()[0].state)
        };
        assert!(error.contains("charged"), "the reason warns that it may have cost credits: {error}");
    }
    // A failure while connecting reached nobody: that one waits for another try (seconds later).
    let mut fixture = fixture();
    fixture.api.fail_next_submission(ApiError::Network("the connection was refused".into()));
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "x", "width": 512, "height": 512}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    for _ in 0..20 {
        session.step_runner();
        session.pump();
    }
    assert_eq!(session.jobs()[0].state, JobState::Queued, "queued for another try, not failed");
}

#[test]
fn a_batch_that_fails_on_the_server_reports_why_and_a_cancelled_job_is_never_sent() {
    let mut fixture = fixture();
    fixture.api.fail_batches(Some("NSFW filter"));
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "x", "width": 512, "height": 512}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    assert!(matches!(&session.jobs()[0].state, JobState::Failed { error } if error.contains("NSFW")));

    fixture.api.fail_batches(None);
    let session = &mut fixture.session;
    session.execute(c::QUEUE_PAUSE, &Value::Null).unwrap();
    let queued = session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    session.execute(c::QUEUE_CANCEL, &json!({"ids": queued["jobs"]})).unwrap();
    session.execute(c::QUEUE_RESUME, &Value::Null).unwrap();
    run_queue(session);
    let generated = fixture.api.calls().iter().filter(|(kind, _)| kind == "generate").count();
    assert_eq!(generated, 1, "the cancelled job was not sent");
}

#[test]
fn a_tool_run_on_a_library_image_links_the_result_to_its_parent() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "an owl", "width": 512, "height": 512}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let JobState::Done { images, .. } = session.jobs()[0].state.clone() else { panic!("not done") };
    session.execute(c::TOOL_RUN, &json!({"tool": "upscale", "image": images[0].0, "settings": {"factor": 2}})).unwrap();
    run_queue(session);
    let JobState::Done { images: upscaled, .. } = session.jobs()[1].state.clone() else { panic!("not done") };
    let child = session.library().get(upscaled[0]).unwrap().unwrap();
    assert_eq!(child.parent_id, Some(images[0]));
    assert_eq!(child.prompt, "an owl", "the parent's prompt travels with the upscale");
    let bad = session.execute(c::TOOL_RUN, &json!({"tool": "upscale", "image": images[0].0, "settings": {"factor": 7}}));
    assert!(matches!(bad, Err(CommandError::BadParam { .. })));
}

#[test]
fn a_model_that_renders_fewer_images_per_request_gets_the_rest_sent_apart_and_the_limit_is_learned() {
    let mut fixture = fixture();
    fixture.api.set_max_count("Mock General", 2);
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "a lighthouse", "width": 512, "height": 512, "count": 4, "seed": 100}));
    let first = session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    assert_eq!(first["jobs"].as_array().map(Vec::len), Some(1), "nothing is known about the limit yet");
    run_queue(session);
    let jobs = session.jobs();
    let made: usize = jobs.iter().map(|job| if let JobState::Done { images, .. } = &job.state { images.len() } else { 0 }).sum();
    assert_eq!(made, 4, "all four pictures arrive: {:?}", jobs.iter().map(|job| &job.state).collect::<Vec<_>>());
    assert!(jobs.iter().all(|job| job.expected <= 2), "no request asks for more than the model renders");
    let seeds: Vec<Option<u64>> = jobs
        .iter()
        .map(|job| match &job.request {
            superimage_core::JobRequest::Classic { request, .. } => request.seed,
            _ => None,
        })
        .collect();
    assert_eq!(seeds, [Some(100), Some(102)], "the second part goes on from the first one's seeds");
    let charged: f64 = jobs.iter().map(|job| job.estimate.cost.credits).sum();
    assert!((charged - 4.0).abs() < 1e-9, "the parts cost what the whole did");
    // The next request is split before it is sent.
    let second = session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    assert_eq!(second["jobs"].as_array().map(Vec::len), Some(2), "{second}");
    assert!(second["warnings"].to_string().contains("at most 2"), "{second}");
    let refused = fixture.api.calls().iter().filter(|(kind, _)| kind == "refused").count();
    assert_eq!(refused, 1, "the API refused only the first, too large request");
}

#[test]
fn a_listed_model_the_api_does_not_know_fails_clearly_and_is_offered_again_after_a_refresh() {
    let mut fixture = fixture();
    fixture.api.set_unavailable("Mock XL");
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock XL"})).unwrap();
    draft(session, json!({"prompt": "a lighthouse"}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let JobState::Failed { error } = &session.jobs()[0].state else { panic!("expected a failure: {:?}", session.jobs()[0].state) };
    assert!(error.contains("Mock XL") && error.contains("model not found"), "{error}");
    let refused = session.execute(c::GENERATE_RUN, &Value::Null).unwrap_err();
    assert!(refused.to_string().contains("does not offer Mock XL"), "{refused}");
    assert_eq!(session.jobs().len(), 1, "nothing more was queued");
    session.execute(c::MODELS_REFRESH, &Value::Null).unwrap();
    settle(session);
    assert!(session.execute(c::GENERATE_ESTIMATE, &Value::Null).is_ok(), "a fresh model list tries the model again");
}

#[test]
fn a_remix_continues_the_batch_it_came_from_on_supermachine_and_joins_its_family() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "an owl", "width": 512, "height": 512}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let JobState::Done { images, .. } = session.jobs()[0].state.clone() else { panic!("not done") };
    let source = session.library().get(images[0]).unwrap().unwrap();
    let batch = source.batch_id.clone().expect("the result knows its batch");
    session.execute(c::DRAFT_FROM_IMAGE, &json!({"id": images[0].0})).unwrap();
    assert_eq!(session.draft().remix_of, Some(images[0]));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    assert!(fixture.api.calls().contains(&("chain".to_owned(), batch.to_string())), "{:?}", fixture.api.calls());
    let session = &mut fixture.session;
    let JobState::Done { images: remixed, .. } = session.jobs()[1].state.clone() else { panic!("not done") };
    // Supermachine adds the new picture to the old batch, which then lists both: only the new
    // one is this job's result, and nothing is stored twice.
    assert_eq!(remixed.len(), 1, "{remixed:?}");
    assert_ne!(remixed[0], images[0]);
    assert_eq!(session.library().search(&LibraryQuery { limit: 50, ..LibraryQuery::default() }).unwrap().total, 2);
    assert_eq!(session.library().get(remixed[0]).unwrap().unwrap().parent_id, Some(images[0]));
    session.execute(c::DRAFT_SET, &json!({"remixOf": null})).unwrap();
    assert_eq!(session.draft().remix_of, None, "the link can be dropped");
}

#[test]
fn controlnet_is_refused_with_the_reason_instead_of_being_sent() {
    let mut fixture = fixture();
    let image = fixture.dir.join("guide.png");
    std::fs::write(&image, superimage_api::MOCK_PNG).unwrap();
    let session = &mut fixture.session;
    let refused = session
        .execute(c::GENERATE_REQUEST, &json!({"model": "Mock General", "prompt": "x", "width": 512, "height": 512, "controlnet": {"image": image}}))
        .unwrap_err();
    assert!(refused.to_string().contains("ControlNet"), "{refused}");
    let slot = session.execute(c::DRAFT_SET_IMAGE, &json!({"slot": "controlnet", "image": image})).unwrap_err();
    assert!(slot.to_string().contains("ControlNet"), "{slot}");
    assert!(fixture.api.calls().iter().all(|(kind, _)| kind != "generate"), "nothing was sent");
}

#[test]
fn cloud_videos_are_listed_imported_and_deleted() {
    let mut fixture = fixture();
    let video = fixture.api.seed_video("a waterfall at dawn");
    let session = &mut fixture.session;
    session.execute(c::CLOUD_VIDEOS, &json!({"page": 1})).unwrap();
    settle(session);
    assert_eq!(session.cloud().videos.iter().map(|listed| listed.id.clone()).collect::<Vec<_>>(), std::slice::from_ref(&video));
    session.execute(c::CLOUD_IMPORT, &json!({"ids": [video.0]})).unwrap();
    settle(session);
    let stored = session.library().by_remote_id(&video).unwrap().expect("the video is in the library");
    assert_eq!(stored.kind, superimage_core::MediaKind::Video);
    assert_eq!(stored.prompt, "a waterfall at dawn");
    session.execute(c::CLOUD_DELETE, &json!({"ids": [video.0], "videos": true})).unwrap();
    settle(session);
    assert!(session.cloud().videos.is_empty(), "the deleted video leaves the listing");
    assert!(fixture.api.calls().contains(&("deleteVideo".to_owned(), video.to_string())));
    assert!(fixture.session.library().by_remote_id(&video).unwrap().is_some(), "the library keeps its copy");
}

#[test]
fn cloud_folders_keep_the_chosen_order_and_a_move_updates_only_the_counts() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    for name in ["beta", "Alpha", "gamma"] {
        session.execute(c::CLOUD_CREATE_FOLDER, &json!({"name": name})).unwrap();
        settle(session);
    }
    session.execute(c::CLOUD_FOLDERS, &json!({"sort": "nameAscending"})).unwrap();
    settle(session);
    let names: Vec<String> = session.cloud().folders.iter().map(|folder| folder.name.clone()).collect();
    assert_eq!(names, ["Alpha", "beta", "gamma"], "A to Z whatever the case (the API sorts capitals first)");
    assert_eq!(session.settings().library.cloud_folder_sort, superimage_core::remote::FolderSort::NameAscending, "kept for next time");
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "an owl", "width": 512, "height": 512}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let target = session.cloud().folders.iter().find(|folder| folder.name == "gamma").unwrap().id.clone();
    let JobState::Done { images, .. } = session.jobs()[0].state.clone() else { panic!("not done") };
    let listings = |api: &MockApi| api.calls().iter().filter(|(kind, _)| kind == "folders").count();
    let before = listings(&fixture.api);
    let session = &mut fixture.session;
    session.execute(c::CLOUD_MOVE, &json!({"ids": [images[0].0], "folderId": target.0})).unwrap();
    settle(session);
    assert_eq!(session.cloud().folders.iter().find(|folder| folder.id == target).unwrap().image_count, 1);
    assert_eq!(listings(&fixture.api), before, "the moved-to folder was asked for alone, not the whole list");
}

#[test]
fn styles_and_characters_carry_their_categories_and_a_premium_model_reloads_alone() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::MODELS_LORAS, &json!({"model": "Mock General"})).unwrap();
    session.execute(c::MODELS_CHARACTERS, &json!({"model": "Mock General"})).unwrap();
    settle(session);
    let general = session.catalog().find("Mock General").unwrap().id.clone();
    assert_eq!(session.catalog().loras[&general][0].categories, ["Styles"]);
    assert_eq!(session.catalog().characters[&general][0].categories, ["Female"]);
    assert_eq!(session.catalog().lora_categories.len(), 2);
    session.execute(c::MODELS_RELOAD, &json!({"model": "Mock Premium"})).unwrap();
    settle(session);
    assert!(fixture.api.calls().iter().any(|(kind, id)| kind == "gemModel" && id == "gem-1"));
    let premium = fixture.session.catalog().find("Mock Premium").unwrap();
    assert!(premium.schema().is_some_and(|schema| schema.field("dimensions").is_some()), "the inputs survive the reload");
}

#[test]
fn typing_is_one_undo_step_and_undo_restores_the_form() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    draft(session, json!({"prompt": "first"}));
    session.begin_gesture("Edit prompt");
    for text in ["s", "se", "sec", "second"] {
        draft(session, json!({"prompt": text}));
    }
    session.commit_gesture();
    assert_eq!(session.draft().prompt, "second");
    session.execute(c::UNDO, &Value::Null).unwrap();
    assert_eq!(session.draft().prompt, "first", "the whole typing run is one step");
    session.execute(c::REDO, &Value::Null).unwrap();
    assert_eq!(session.draft().prompt, "second");
    // Escape during a gesture takes it back without a step.
    session.begin_gesture("Edit prompt");
    draft(session, json!({"prompt": "oops"}));
    session.cancel_gesture();
    assert_eq!(session.draft().prompt, "second");
}

#[test]
fn claude_ideas_land_in_the_state_and_one_can_be_used_in_the_form() {
    let mut fixture = fixture();
    fixture.claude.push_structured(json!({"prompts": [{"title": "Fox", "prompt": "a fox at dawn, watercolor", "negativePrompt": "blurry"}]}));
    let session = &mut fixture.session;
    session.execute(c::CLAUDE_IDEAS, &json!({"idea": "Fuchs im Schnee"})).unwrap();
    settle(session);
    assert_eq!(session.claude().ideas.len(), 1);
    session.execute(c::CLAUDE_APPLY, &json!({"what": "idea", "index": 0})).unwrap();
    assert_eq!(session.draft().prompt, "a fox at dawn, watercolor");
    assert_eq!(session.draft().negative_prompt, "blurry");
    let request = &fixture.claude.requests()[0];
    assert!(request.system.contains("Mock General") || request.system.contains("model"), "Claude is told about the model");
    // Image-sending features stay off until switched on.
    let off = fixture.session.execute(c::CLAUDE_CRITIQUE, &Value::Null).unwrap_err();
    assert!(matches!(off, CommandError::Disabled { .. }));
}

#[test]
fn a_checked_key_is_stored_only_when_supermachine_accepts_it() {
    let dir = temp_dir();
    let mut session = Session::open(services(&dir, Arc::new(MockApi::new()), Arc::new(MockClaude::default())));
    let task = |answer: Value| superimage_engine::TaskId(answer["task"].as_u64().unwrap());

    let refused = task(session.execute(c::PROFILE_ADD, &json!({"name": "Bad", "key": "sk-bad-000000", "verify": true})).unwrap());
    settle(&mut session);
    assert!(matches!(&session.task(refused).unwrap().outcome, Some(Err(error)) if error.contains("does not accept")));
    assert!(session.settings().profiles.is_empty(), "a refused key leaves no profile behind");
    assert!(!session.has_key());

    let accepted = task(session.execute(c::PROFILE_ADD, &json!({"name": "Good", "key": "sk-good-000000", "verify": true})).unwrap());
    settle(&mut session);
    assert!(matches!(&session.task(accepted).unwrap().outcome, Some(Ok(_))));
    assert_eq!(session.settings().profiles.len(), 1);
    assert!(session.has_key() && session.account().is_some(), "the accepted key is active and its account known");

    // A dialog cancelled while the check runs: the key must not be stored.
    let cancelled = task(session.execute(c::PROFILE_ADD, &json!({"name": "Late", "key": "sk-late-000000", "verify": true})).unwrap());
    session.cancel_task(cancelled);
    settle(&mut session);
    assert_eq!(session.settings().profiles.len(), 1, "the cancelled key was not added");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn removing_the_active_account_moves_to_the_next_and_drops_the_old_error() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    let first = session.active_profile_id();
    session.execute(c::PROFILE_ADD, &json!({"name": "Broken", "key": "sk-bad-000000"})).unwrap();
    settle(session);
    let broken = session.active_profile_id();
    assert_ne!(broken, first);
    assert!(session.account_error().is_some(), "the refused key shows an error");
    session.execute(c::PROFILE_REMOVE, &json!({"id": broken})).unwrap();
    settle(session);
    assert_eq!(session.active_profile_id(), first);
    assert!(session.account_error().is_none(), "the removed account's error is gone");
    assert!(session.account().is_some(), "the remaining account's balance is loaded");
}

#[test]
fn another_account_starts_with_an_empty_cloud_gallery_and_late_listings_are_dropped() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::CLOUD_FOLDERS, &Value::Null).unwrap();
    settle(session);
    assert!(session.cloud().folders_loaded);
    let epoch = session.cloud_epoch();
    // A listing still on its way when the account changes belongs to the old account. (Added
    // without the check, the switch happens before the listing's answer is applied.)
    session.execute(c::CLOUD_FOLDERS, &Value::Null).unwrap();
    session.execute(c::PROFILE_ADD, &json!({"name": "Second", "key": "sk-second-000000"})).unwrap();
    assert!(!session.cloud().folders_loaded, "the switch empties the gallery");
    settle(session);
    assert_eq!(session.settings().profiles.len(), 2);
    assert!(!session.cloud().folders_loaded, "the old account's folders are gone");
    assert!(session.cloud_epoch() > epoch, "pages see the change");
}

#[test]
fn a_damaged_settings_file_is_kept_aside_and_the_user_is_told() {
    let dir = temp_dir();
    let config = dir.join("config");
    std::fs::create_dir_all(&config).unwrap();
    std::fs::write(config.join("settings.json"), b"{\"library\": {\"dir\": ").unwrap();
    let services = Services { persist: true, ..services(&dir, Arc::new(MockApi::new()), Arc::new(MockClaude::default())) };
    let mut session = Session::open(services);
    let notices = session.take_notices();
    assert!(notices.iter().any(|notice| notice.title.contains("settings could not be read")), "{notices:?}");
    let kept: Vec<String> =
        std::fs::read_dir(&config).unwrap().filter_map(|entry| entry.ok()).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    assert!(kept.iter().any(|name| name.starts_with("settings.broken-")), "the damaged file is kept: {kept:?}");
    assert!(session.settings().profiles.is_empty(), "the defaults are used");
    drop(session);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_watch_folder_takes_a_file_dropped_right_after_it_was_added_but_not_older_ones() {
    let mut fixture = fixture();
    let folder = fixture.dir.join("watched");
    std::fs::create_dir_all(&folder).unwrap();
    // Only whole pictures count (the header must decode).
    let picture = png();
    std::fs::write(folder.join("old.png"), &picture).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let session = &mut fixture.session;
    session.execute(c::WATCH_ADD, &json!({"path": folder.to_string_lossy(), "tool": "upscale", "settings": {"factor": 2.0}})).unwrap();
    // Dropped before the runner first looks at the folder: still new.
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(folder.join("new.png"), &picture).unwrap();
    for _ in 0..4 {
        session.step_runner();
        session.pump();
    }
    let jobs = session.jobs();
    let inputs: Vec<String> = jobs.iter().map(|job| serde_json::to_string(&job.request).unwrap()).collect();
    assert_eq!(jobs.len(), 1, "one job, for the new file only: {inputs:?}");
    assert!(inputs[0].contains("new.png"), "{inputs:?}");
}

/// A small real PNG: watch folders report only files that decode as pictures.
fn png() -> Vec<u8> {
    superimage_library::encode_png(&superimage_library::Rgba { width: 2, height: 2, pixels: vec![200; 16] }).unwrap()
}

/// Steps the runner and pumps until `done` holds.
fn step_until(session: &mut Session, what: &str, done: impl Fn(&Session) -> bool) {
    for _ in 0..300 {
        session.step_runner();
        session.pump();
        if done(session) {
            return;
        }
    }
    panic!("{what} did not happen: {:?}", session.jobs().iter().map(|job| job.state.clone()).collect::<Vec<_>>());
}

fn library_total(session: &Session) -> u64 {
    session.library().search(&LibraryQuery::default()).unwrap().total
}

#[test]
fn a_watch_folder_can_deliver_only_to_its_output_folder_and_move_the_original_away() {
    let mut fixture = fixture();
    let watched = fixture.dir.join("watched");
    // Inside the watched tree: it must never be watched itself.
    let output = watched.join("results");
    std::fs::create_dir_all(watched.join("sub")).unwrap();
    let session = &mut fixture.session;
    let params = json!({
        "path": watched.to_string_lossy(), "tool": "upscale", "settings": {"factor": 2.0},
        "output": output.to_string_lossy(), "library": false, "template": "{name}_{tool}", "original": "processed", "subfolders": true,
    });
    session.execute(c::WATCH_ADD, &params).unwrap();
    let before = library_total(session);
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(watched.join("sub").join("photo.png"), png()).unwrap();
    step_until(session, "the watch folder job", |session| session.jobs().len() == 1 && session.jobs()[0].state.is_finished());
    let job = session.jobs().remove(0);
    assert!(matches!(&job.state, JobState::Done { images, text: Some(_) } if images.is_empty()), "{:?}", job.state);
    assert!(output.join("photo_upscaled.png").is_file(), "the result is named by the template");
    assert!(!watched.join("sub").join("photo.png").exists(), "the original moved away");
    assert!(watched.join("processed").join("sub").join("photo.png").is_file(), "into processed/, keeping its subfolder");
    assert_eq!(library_total(session), before, "nothing went into the library");
    // Neither the result nor the moved original comes back as a new picture.
    for _ in 0..6 {
        session.step_runner();
        session.pump();
    }
    assert_eq!(session.jobs().len(), 1);
}

#[test]
fn a_watch_folder_can_deliver_to_the_library_and_a_folder_and_leave_the_original() {
    let mut fixture = fixture();
    let watched = fixture.dir.join("in");
    let output = fixture.dir.join("out");
    std::fs::create_dir_all(watched.join("sub")).unwrap();
    let session = &mut fixture.session;
    let params = json!({"path": watched.to_string_lossy(), "tool": "removeBackground", "output": output.to_string_lossy(), "template": "web-{name}"});
    session.execute(c::WATCH_ADD, &params).unwrap();
    let before = library_total(session);
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(watched.join("shoe.jpg.part"), png()).unwrap();
    std::fs::write(watched.join("sub").join("ignored.png"), png()).unwrap();
    std::fs::write(watched.join("shoe.png"), png()).unwrap();
    step_until(session, "the watch folder job", |session| session.jobs().iter().any(|job| job.state.is_finished()));
    for _ in 0..6 {
        session.step_runner();
        session.pump();
    }
    let jobs = session.jobs();
    assert_eq!(jobs.len(), 1, "a temporary name and a subfolder (subfolders off) do not count");
    assert!(output.join("web-shoe.png").is_file(), "the prefix template names the copy");
    assert_eq!(library_total(session), before + 1, "and the library has it too");
    assert!(watched.join("shoe.png").is_file(), "the original stays");
}

#[test]
fn a_watch_folder_can_send_the_original_to_the_recycle_bin_once_the_result_is_in() {
    let mut fixture = fixture();
    let watched = fixture.dir.join("watched");
    // A recycle bin of the test's own: the real one belongs to the person running the tests.
    let bin = fixture.dir.join("recycled");
    std::fs::create_dir_all(&watched).unwrap();
    let session = &mut fixture.session;
    session.library().set_recycle_dir(Some(bin.clone()));
    session.execute(c::WATCH_ADD, &json!({"path": watched.to_string_lossy(), "tool": "upscale", "original": "recycleBin"})).unwrap();
    let before = library_total(session);
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(watched.join("scan.png"), png()).unwrap();
    step_until(session, "the watch folder job", |session| session.jobs().iter().any(|job| job.state.is_finished()));
    assert_eq!(library_total(session), before + 1, "the result is in the library");
    assert!(!watched.join("scan.png").exists(), "the original left the folder");
    let recycled: Vec<_> = std::fs::read_dir(&bin).unwrap().filter_map(Result::ok).map(|entry| entry.file_name()).collect();
    assert_eq!(recycled.len(), 1, "it is in the recycle bin, not deleted: {recycled:?}");
}

/// The real watcher: its own thread, the system's change events and the settle step.
#[test]
fn the_background_watcher_reports_a_finished_picture_once_and_skips_a_partial_one() {
    let dir = temp_dir();
    let watched = dir.join("watched");
    std::fs::create_dir_all(&watched).unwrap();
    let api = Arc::new(MockApi::new());
    let services = Services { background: true, ..services(&dir, api, Arc::new(MockClaude::default())) };
    let mut session = Session::open(services);
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    session.execute(c::WATCH_ADD, &json!({"path": watched.to_string_lossy(), "tool": "removeBackground"})).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    // Half a picture under its final name never counts; a download's temporary name neither.
    let whole = png();
    std::fs::write(watched.join("half.png"), &whole[..whole.len() / 2]).unwrap();
    std::fs::write(watched.join("photo.png.part"), &whole).unwrap();
    std::fs::rename(watched.join("photo.png.part"), watched.join("photo.png")).unwrap();
    let start = Instant::now();
    while session.jobs().is_empty() && start.elapsed() < Duration::from_secs(15) {
        session.pump();
        std::thread::sleep(Duration::from_millis(50));
    }
    // Some time more: nothing is reported twice.
    let settle_until = Instant::now() + Duration::from_secs(3);
    while Instant::now() < settle_until {
        session.pump();
        std::thread::sleep(Duration::from_millis(50));
    }
    let inputs: Vec<String> = session.jobs().iter().map(|job| serde_json::to_string(&job.request).unwrap()).collect();
    assert_eq!(inputs.len(), 1, "one job: {inputs:?}");
    assert!(inputs[0].contains("photo.png") && !inputs[0].contains(".part"), "the renamed file, by its new name: {inputs:?}");
    session.shutdown();
    drop(session);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn watch_folders_refuse_settings_that_would_lose_or_loop_results() {
    let mut fixture = fixture();
    let watched = fixture.dir.join("watched");
    let other = fixture.dir.join("other");
    std::fs::create_dir_all(&watched).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let session = &mut fixture.session;
    let path = watched.to_string_lossy().into_owned();
    let into_itself = session.execute(c::WATCH_ADD, &json!({"path": path, "tool": "upscale", "output": path})).unwrap_err();
    assert_eq!(into_itself.code(), "FAILED", "results in the watched folder would be processed again");
    let nowhere = session.execute(c::WATCH_ADD, &json!({"path": path, "tool": "upscale", "library": false})).unwrap_err();
    assert_eq!(nowhere.code(), "FAILED", "a result needs somewhere to go");
    let relative = session.execute(c::WATCH_ADD, &json!({"path": "relative/folder", "tool": "upscale"})).unwrap_err();
    assert_eq!(relative.code(), "BAD_PARAM");
    let added = session.execute(c::WATCH_ADD, &json!({"path": path, "tool": "upscale"})).unwrap();
    let id = added["id"].as_str().unwrap().to_owned();
    let twice = session.execute(c::WATCH_ADD, &json!({"path": path, "tool": "upscale"})).unwrap_err();
    assert_eq!(twice.code(), "FAILED", "one folder, one watch");
    let second = session.execute(c::WATCH_ADD, &json!({"path": other.to_string_lossy(), "tool": "upscale"})).unwrap();
    let loops = session.execute(c::WATCH_UPDATE, &json!({"id": second["id"], "output": path})).unwrap_err();
    assert_eq!(loops.code(), "FAILED", "another watch folder would pick the results up");
    session.execute(c::WATCH_UPDATE, &json!({"id": id, "enabled": false, "poll": true, "pollSecs": 1000})).unwrap();
    let folder = session.settings().watch_folders.iter().find(|folder| folder.id == id).cloned().unwrap();
    assert!(!folder.enabled && folder.poll);
    assert_eq!(folder.poll_secs, *superimage_core::settings::WatchFolder::POLL_RANGE.end(), "the interval is kept in range");
    let listed = session.execute(c::WATCH_LIST, &Value::Null).unwrap();
    assert_eq!(listed.as_array().map(Vec::len), Some(2));
    session.execute(c::WATCH_RESCAN, &Value::Null).unwrap();
}

#[test]
fn image_to_prompt_counts_in_todays_spending() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    session.execute(c::DRAFT_SET, &json!({"prompt": "a fox", "width": 512, "height": 512, "count": 1})).unwrap();
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let image = session.library().search(&LibraryQuery::default()).unwrap().images[0].id;
    let before = session.spent().today.credits;
    session.execute(c::TOOL_DESCRIBE, &json!({"image": image.0})).unwrap();
    settle(session);
    let after = session.spent().today.credits;
    assert!((after - before - superimage_core::ToolKind::ImageToPrompt.cost()).abs() < 1e-9, "{before} → {after}");
}

#[test]
fn what_claude_costs_adds_up_over_the_session() {
    let mut fixture = fixture();
    let answer = |cost: f64| superimage_claude::ClaudeResponse {
        structured: Some(json!({"prompts": [{"title": "Fox", "prompt": "a fox", "negativePrompt": ""}]})),
        cost_usd: cost,
        ..superimage_claude::ClaudeResponse::default()
    };
    fixture.claude.push(Ok(answer(0.012)));
    fixture.claude.push(Ok(answer(0.003)));
    let session = &mut fixture.session;
    assert!(session.claude().cost_usd.abs() < f64::EPSILON);
    session.execute(c::CLAUDE_IDEAS, &json!({"idea": "fox"})).unwrap();
    settle(session);
    let first = session.claude().cost_usd;
    assert!((first - 0.012).abs() < 1e-9, "the first answer is counted: {first}");
    session.execute(c::CLAUDE_IDEAS, &json!({"idea": "fox again"})).unwrap();
    settle(session);
    assert!((session.claude().cost_usd - 0.015).abs() < 1e-9, "the second adds to the first");
}

#[test]
fn what_claude_costs_is_booked_to_the_feature_that_asked() {
    let mut fixture = fixture();
    let answer = |structured: Value, cost: f64| superimage_claude::ClaudeResponse {
        structured: Some(structured),
        cost_usd: cost,
        ..superimage_claude::ClaudeResponse::default()
    };
    let ideas = json!({"prompts": [{"title": "Fox", "prompt": "a fox", "negativePrompt": ""}]});
    fixture.claude.push(Ok(answer(ideas.clone(), 0.012)));
    fixture.claude.push(Ok(answer(ideas, 0.003)));
    fixture.claude.push(Ok(answer(json!({"text": "a fox in the snow"}), 0.002)));
    let session = &mut fixture.session;
    assert!(session.claude().by_feature.is_empty(), "nothing is booked before Claude answers");
    session.execute(c::CLAUDE_IDEAS, &json!({"idea": "fox"})).unwrap();
    settle(session);
    session.execute(c::CLAUDE_IDEAS, &json!({"idea": "fox again"})).unwrap();
    settle(session);
    session.execute(c::DRAFT_SET, &json!({"prompt": "ein Fuchs im Schnee"})).unwrap();
    session.execute(c::CLAUDE_TRANSLATE, &json!({})).unwrap();
    settle(session);

    let booked: Vec<(superimage_core::ClaudeTask, u32)> = session.claude().by_feature.iter().map(|spend| (spend.task, spend.answers)).collect();
    assert_eq!(
        booked,
        vec![(superimage_core::ClaudeTask::Ideas, 2), (superimage_core::ClaudeTask::Translate, 1)],
        "each answer lands on its feature, in the features' order"
    );
    let features: f64 = session.claude().by_feature.iter().map(|spend| spend.cost_usd).sum();
    assert!((features - session.claude().cost_usd).abs() < 1e-9, "the features add up to the session total");
    assert!((session.claude().by_feature[0].cost_usd - 0.015).abs() < 1e-9);
}

#[test]
fn jobs_saved_by_one_session_come_back_held_in_the_next() {
    let dir = temp_dir();
    let api = Arc::new(MockApi::new());
    let claude = Arc::new(MockClaude::default());
    {
        let mut session = Session::open(services(&dir, api.clone(), claude.clone()));
        session.execute(c::PROFILE_ADD, &json!({"name": "T", "key": "sk-test-123456"})).unwrap();
        settle(&mut session);
        session.execute(c::QUEUE_PAUSE, &Value::Null).unwrap();
        session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
        draft(&mut session, json!({"prompt": "x", "width": 512, "height": 512}));
        session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
        session.step_runner(); // persists the queue
    }
    let session = Session::open(services(&dir, api, claude));
    let jobs = session.jobs();
    assert_eq!(jobs.len(), 1);
    assert!(matches!(jobs[0].state, JobState::Held { .. }), "a restored job waits for the user: {:?}", jobs[0].state);
    assert!(session.queue_paused());
    drop(session);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn library_commands_rate_tag_and_find_images() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "a lighthouse at dusk", "width": 512, "height": 512}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let JobState::Done { images, .. } = session.jobs()[0].state.clone() else { panic!("not done") };
    session.execute(c::LIBRARY_SELECT, &json!({"ids": [images[0].0]})).unwrap();
    session.execute(c::LIBRARY_RATE, &json!({"rating": 5})).unwrap();
    session.execute(c::LIBRARY_ADD_TAGS, &json!({"tags": ["Coast", "  Evening "]})).unwrap();
    let found = session.execute(c::LIBRARY_SEARCH, &json!({"text": "lighthouse", "minRating": 4, "tag": "evening"})).unwrap();
    assert_eq!(found["total"], 1);
    let none = session.library().search(&LibraryQuery { text: "submarine".into(), ..LibraryQuery::default() }).unwrap();
    assert_eq!(none.total, 0);
}

/// Generates `count` images with `prompt` through the mock and returns their library ids.
fn generate(session: &mut Session, prompt: &str, count: u32) -> Vec<superimage_core::ImageId> {
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": prompt, "width": 512, "height": 512, "count": count}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let JobState::Done { images, .. } = session.jobs().pop().unwrap().state else { panic!("the job did not finish") };
    images
}

/// The finished outcome of the task a command answered with.
fn task_result(session: &mut Session, answer: &Value) -> Result<Value, String> {
    let id = superimage_engine::TaskId(answer["task"].as_u64().expect("the command starts a task"));
    session.wait_task(id, Duration::from_secs(10)).expect("the task finishes")
}

fn paths_of(result: &Value) -> Vec<PathBuf> {
    result["paths"].as_array().unwrap().iter().map(|path| PathBuf::from(path.as_str().unwrap())).collect()
}

fn files_in(dir: &std::path::Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()).collect();
    files.sort();
    files
}

#[test]
fn saving_to_a_folder_twice_overwrites_nothing_and_remembers_the_folder() {
    let mut fixture = fixture();
    let out = fixture.dir.join("saved");
    let session = &mut fixture.session;
    let ids = generate(session, "a lighthouse at dusk", 2);
    let ids_json: Vec<i64> = ids.iter().map(|id| id.0).collect();

    let answer = session.execute(c::LIBRARY_SAVE_TO, &json!({"ids": ids_json, "folder": out})).unwrap();
    let first = paths_of(&task_result(session, &answer).unwrap());
    assert_eq!(first.len(), ids.len());
    let first_bytes: Vec<Vec<u8>> = first.iter().map(|path| std::fs::read(path).unwrap()).collect();
    let default_name = first[0].file_name().unwrap().to_string_lossy().into_owned();
    assert!(default_name.starts_with("a lighthouse at dusk_") && default_name.ends_with("_001.png"), "the default template: {default_name}");
    assert_eq!(session.settings().export.recent_folders.first().map(PathBuf::from), Some(out.clone()), "remembered");

    // The selection is used when no ids are given; a template given here wins over the settings.
    session.execute(c::LIBRARY_SELECT, &json!({"ids": ids_json})).unwrap();
    let answer = session.execute(c::LIBRARY_SAVE_TO, &json!({"folder": out, "template": "{prompt}_{date}_{n}"})).unwrap();
    let second = paths_of(&task_result(session, &answer).unwrap());
    assert_eq!(second.len(), ids.len());
    assert!(second.iter().all(|path| !first.contains(path)), "new names: {second:?}");
    assert_eq!(files_in(&out).len(), first.len() + second.len());
    for (path, bytes) in first.iter().zip(&first_bytes) {
        assert_eq!(&std::fs::read(path).unwrap(), bytes, "{} changed", path.display());
    }
    assert_eq!(session.settings().export.recent_folders.len(), 1, "the same folder is listed once");

    let custom = session.execute(c::LIBRARY_SAVE_TO, &json!({"ids": [ids_json[0]], "folder": out, "template": "{model}-{w}x{h}-{n}"})).unwrap();
    let custom = paths_of(&task_result(session, &custom).unwrap());
    let image = session.library().get(ids[0]).unwrap().unwrap();
    assert_eq!(custom[0].file_name().unwrap().to_string_lossy(), format!("Mock General-{}x{}-001.png", image.width, image.height));
}

#[test]
fn saving_refuses_folders_it_cannot_place_and_reports_what_it_could_not_save() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    let id = generate(session, "a fox", 1)[0];
    for folder in [json!(null), json!(""), json!("relative/out"), json!(7)] {
        let refused = session.execute(c::LIBRARY_SAVE_TO, &json!({"ids": [id.0], "folder": folder})).unwrap_err();
        assert_eq!(refused.code(), "BAD_PARAM", "{folder}");
    }
    let blocker = fixture.dir.join("a file");
    std::fs::write(&blocker, b"x").unwrap();
    let answer = session.execute(c::LIBRARY_SAVE_TO, &json!({"ids": [id.0], "folder": blocker.join("inside")})).unwrap();
    assert!(task_result(session, &answer).is_err(), "a folder that cannot be made fails the task");
    let answer = session.execute(c::LIBRARY_SAVE_TO, &json!({"ids": [999_999], "folder": fixture.dir.join("empty")})).unwrap();
    assert!(task_result(session, &answer).is_err(), "nothing saved is a failure");
    assert!(session.settings().export.recent_folders.is_empty(), "failed saves are not remembered");
}

#[test]
fn cloud_downloads_go_to_a_folder_by_template_or_into_the_library() {
    let mut fixture = fixture();
    let out = fixture.dir.join("downloads");
    let session = &mut fixture.session;
    let ids = generate(session, "a red fox in snow", 2);
    let remote: Vec<String> = session.library().get_many(&ids).unwrap().iter().map(|image| image.remote_id.clone().unwrap().0).collect();
    // One is no longer in the library: it has to come from the gallery.
    session.execute(c::LIBRARY_DELETE, &json!({"ids": [ids[1].0]})).unwrap();

    let answer = session.execute(c::CLOUD_DOWNLOAD, &json!({"ids": remote, "folder": out, "template": "{prompt}-{id}-{n}"})).unwrap();
    let result = task_result(session, &answer).unwrap();
    let paths = paths_of(&result);
    assert_eq!(paths.len(), 2, "{result}");
    assert_eq!(files_in(&out).len(), 2);
    for (n, (path, remote)) in paths.iter().zip(&remote).enumerate() {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(name, format!("a red fox in snow-{remote}-{:03}.png", n + 1));
    }
    assert!(session.library().by_remote_id(&remote[1].as_str().into()).unwrap().is_none(), "a folder download leaves the library alone");
    assert_eq!(session.settings().export.recent_folders.first().map(PathBuf::from), Some(out.clone()));

    // Into the folder again and into the library: nothing overwritten, the missing one imported.
    let answer = session.execute(c::CLOUD_DOWNLOAD, &json!({"ids": remote, "folder": out, "toLibrary": true})).unwrap();
    let result = task_result(session, &answer).unwrap();
    assert_eq!(paths_of(&result).len(), 2);
    assert_eq!(files_in(&out).len(), 4);
    assert_eq!(result["imported"].as_array().unwrap().len(), 1, "{result}");
    assert_eq!(result["skipped"], 1, "the one still in the library");
    assert!(session.library().by_remote_id(&remote[1].as_str().into()).unwrap().is_some());

    // Without a folder it imports, like cloud.import.
    let video = fixture.api.seed_video("a waterfall");
    let session = &mut fixture.session;
    let answer = session.execute(c::CLOUD_DOWNLOAD, &json!({"ids": video.0})).unwrap();
    task_result(session, &answer).unwrap();
    assert!(session.library().by_remote_id(&video).unwrap().is_some());

    let refused = session.execute(c::CLOUD_DOWNLOAD, &json!({"ids": remote, "toLibrary": false})).unwrap_err();
    assert_eq!(refused.code(), "BAD_PARAM", "neither a folder nor the library");
}

/// Every command against hostile parameters: errors are fine, panics are not.
#[test]
fn no_command_panics_on_hostile_parameters() {
    let mut fixture = fixture();
    let hostile = [
        json!(null),
        json!({}),
        json!([]),
        json!("text"),
        json!({"id": u64::MAX, "ids": [i64::MIN], "image": "../../etc/passwd", "model": "\u{0}", "rating": 99, "count": -5}),
        json!({"prompt": 5, "width": f64::MAX, "patch": {"generation": {"pollSecs": "x"}}, "tool": "nope", "slot": "img2img", "image": "ftp://x"}),
        json!({"story": "", "goal": "", "idea": "", "message": "", "name": "", "path": "", "values": 7, "mode": "sideways"}),
        // Relative and empty folders are refused, so nothing is written where the tests run.
        json!({"ids": [1, "x", null], "folder": "relative/out", "template": "{{{", "toLibrary": "yes"}),
        json!({"ids": "a,,b", "folder": "", "template": 5, "toLibrary": false}),
        json!({"ids": {"nested": true}, "folder": "..\\..\\up", "template": "\u{0}{n}"}),
    ];
    let ids: Vec<&str> = superimage_engine::command_catalog().iter().map(|spec| spec.id).collect();
    for id in ids {
        // Commands that would start an agent process or hit the disk outside the temp folder are skipped.
        if matches!(id, "claude.director" | "library.exportZip" | "library.contactSheet" | "library.import" | "watch.add") {
            continue;
        }
        for params in &hostile {
            let _ = fixture.session.execute(id, params);
        }
    }
    settle(&mut fixture.session);
}

/// How long the Library page's reads take on a real library (the folder in
/// `SUPERIMAGE_PERF_LIBRARY`): `cargo test -p superimage-engine --test it --release -- --ignored --nocapture library_reads`.
#[test]
#[ignore = "needs a large library in SUPERIMAGE_PERF_LIBRARY"]
fn library_reads_on_a_large_library() {
    let Some(root) = std::env::var_os("SUPERIMAGE_PERF_LIBRARY").map(PathBuf::from) else { return };
    let library = Library::open(&root, &library_database(&root)).unwrap();
    for limit in [120, 300, 3000] {
        let started = Instant::now();
        let found = library.search(&LibraryQuery { limit, ..LibraryQuery::default() }).unwrap();
        eprintln!("search {limit}: {} of {} in {:?}", found.images.len(), found.total, started.elapsed());
    }
    let started = Instant::now();
    let _ = library.models_used().unwrap();
    let _ = library.all_tags().unwrap();
    eprintln!("facets in {:?}", started.elapsed());
    let started = Instant::now();
    let found = library.search(&LibraryQuery { text: "img".into(), limit: 300, ..LibraryQuery::default() }).unwrap();
    eprintln!("text search: {} in {:?}", found.total, started.elapsed());
}

#[test]
fn a_result_that_cannot_be_downloaded_at_once_is_fetched_later_and_never_twice() {
    let mut fixture = fixture();
    let lost = || ApiError::NoAnswer("the answer took too long".into());
    fixture.api.fail_next_download(lost());
    fixture.api.fail_next_download(lost());
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "x", "width": 512, "height": 512, "count": 3}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let JobState::Done { images, text } = session.jobs()[0].state.clone() else { panic!("{:?}", session.jobs()[0].state) };
    assert_eq!((images.len(), text), (3, None), "all three arrive, and there is nothing to excuse");
    assert_eq!(library_total(session), 3);

    // One that is gone for good does not cost the others, and the job says what is missing.
    fixture.api.fail_next_download(ApiError::NotFound("the file is no longer available for download".into()));
    let session = &mut fixture.session;
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let JobState::Done { images, text } = session.jobs()[1].state.clone() else { panic!("{:?}", session.jobs()[1].state) };
    assert_eq!(images.len(), 2);
    assert!(text.as_deref().is_some_and(|text| text.contains("1 of 3") && text.contains("no longer available")), "{text:?}");
}

#[test]
fn a_job_goes_out_only_with_its_own_accounts_key() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    let first = session.active_profile_id();
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "x", "width": 512, "height": 512}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    session.execute(c::PROFILE_ADD, &json!({"name": "Second", "key": "sk-second-000000"})).unwrap();
    settle(session);
    for _ in 0..5 {
        session.step_runner();
    }
    assert_eq!(session.jobs()[0].state, JobState::Queued, "the second account does not pay for the first one's job");
    assert_eq!(session.job_waits_for_account(&session.jobs()[0]), Some("Test"));
    let second = session.active_profile_id();
    session.execute(c::PROFILE_SWITCH, &json!({"id": first})).unwrap();
    settle(session);
    run_queue(session);
    assert!(matches!(session.jobs()[0].state, JobState::Done { .. }));

    // The account is removed: its waiting job ends with the reason instead of waiting forever.
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    session.execute(c::PROFILE_SWITCH, &json!({"id": second})).unwrap();
    session.execute(c::PROFILE_REMOVE, &json!({"id": first})).unwrap();
    session.step_runner();
    assert!(matches!(&session.jobs()[1].state, JobState::Failed { error } if error.contains("account")), "{:?}", session.jobs()[1].state);
}

#[test]
fn the_limits_count_what_waits_in_the_queue_and_the_balance_counts_nothing_twice() {
    let mut fixture = fixture();
    fixture.api.set_polls_needed(1000);
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "x", "width": 512, "height": 512, "count": 4}));
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"budget": {"dailyCredits": 7, "confirmAboveCredits": 0}}})).unwrap();
    session.execute(c::QUEUE_PAUSE, &Value::Null).unwrap();
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    let blocked = session.execute(c::GENERATE_RUN, &Value::Null).unwrap_err();
    assert!(matches!(blocked, CommandError::Blocked(_)), "4 wait and 4 more pass the limit of 7: {blocked:?}");

    // Running jobs are paid: the balance has them already.
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"budget": {"dailyCredits": null}}})).unwrap();
    session.execute(c::QUEUE_RESUME, &Value::Null).unwrap();
    let balance = session.account().unwrap().credits;
    session.step_runner();
    session.pump();
    let left = session.account().unwrap().credits;
    assert!((balance - left - 4.0).abs() < 1e-9, "the running job took its 4 credits");
    let jobs = ((left / 4.0).floor()) as usize;
    for index in 0..jobs {
        let answer = session.execute(c::GENERATE_RUN, &Value::Null);
        assert!(answer.is_ok(), "job {index} of {jobs} fits the {left} credits left: {answer:?}");
    }
    assert!(matches!(session.execute(c::GENERATE_RUN, &Value::Null), Err(CommandError::Blocked(_))), "and not one more");
}

#[test]
fn a_hiccup_while_refreshing_keeps_the_video_models() {
    let mut fixture = fixture();
    fixture.api.add_video_model();
    let session = &mut fixture.session;
    let videos = |session: &Session| session.catalog().models.iter().filter(|model| model.title == "Mock Video").count();
    session.execute(c::MODELS_REFRESH, &Value::Null).unwrap();
    settle(session);
    assert_eq!(videos(session), 1);
    let fetched = session.catalog().fetched_at;
    std::thread::sleep(Duration::from_millis(5));
    fixture.api.fail_reads(Some(ApiError::NoAnswer("the answer took too long".into())));
    session.execute(c::MODELS_REFRESH, &Value::Null).unwrap();
    settle(session);
    assert_eq!(videos(session), 1, "they could not be listed, not: there are none");
    assert_eq!(session.catalog().fetched_at, fetched, "and the list is not called fresh");
}

#[test]
fn only_one_session_has_the_queue_and_the_watch_folders_and_the_others_hand_their_jobs_over() {
    let dir = temp_dir();
    let watched = dir.join("watched");
    std::fs::create_dir_all(&watched).unwrap();
    let api = Arc::new(MockApi::new());
    api.set_polls_needed(1000);
    // One set of settings, keys and library, as on a real computer.
    let shared = Services { persist: true, ..services(&dir, api, Arc::new(MockClaude::default())) };
    let open = |role| {
        let mut session = Session::open(Services { role, ..shared.clone() });
        if !session.has_key() {
            session.execute(c::PROFILE_ADD, &json!({"name": "T", "key": "sk-test-123456"})).unwrap();
        }
        session.execute(c::MODELS_REFRESH, &Value::Null).unwrap();
        settle(&mut session);
        session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
        draft(&mut session, json!({"prompt": "x", "width": 512, "height": 512}));
        session
    };
    let mut app = open(Role::App);
    assert!(app.owns_queue());
    app.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    app.step_runner();
    assert!(matches!(app.jobs()[0].state, JobState::Running { .. }), "{:?}", app.jobs()[0].state);

    // An agent's server opened beside it neither fetches the window's job nor saves over it.
    let mut agent = open(Role::Agent);
    assert!(!agent.owns_queue());
    agent.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    let saved = |session: &Session| session.library().cache_get("jobs").unwrap().unwrap().0;
    let before = saved(&app);
    drop(agent);
    assert_eq!(saved(&app), before, "the window's list is the window's");

    // A second window waits for the first one to go, and then takes over, with everything.
    let mut second = open(Role::App);
    second.execute(c::WATCH_ADD, &json!({"path": watched.to_string_lossy(), "tool": "removeBackground"})).unwrap();
    second.step_runner();
    std::fs::write(watched.join("new.png"), png()).unwrap();
    for _ in 0..4 {
        second.step_runner();
        second.pump();
    }
    assert!(second.jobs().is_empty(), "the folder is the other one's to watch: {:?}", second.jobs());
    drop(app);
    std::thread::sleep(Duration::from_millis(3100));
    second.pump();
    assert!(second.owns_queue());
    let states: Vec<JobState> = second.jobs().into_iter().map(|job| job.state).collect();
    assert_eq!(states.len(), 2, "{states:?}");
    assert!(matches!(states[0], JobState::Running { .. }), "the window's job goes on: {states:?}");
    assert!(matches!(states[1], JobState::Held { .. }), "the agent's unsent job waits for the user: {states:?}");
    std::thread::sleep(Duration::from_millis(3100));
    second.pump();
    assert_eq!(second.jobs().len(), 2, "handed over once");
    drop(second);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn retrying_a_job_of_another_account_makes_it_with_the_one_in_use() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    let first = session.active_profile_id();
    session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(session, json!({"prompt": "x", "width": 512, "height": 512}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    session.execute(c::PROFILE_ADD, &json!({"name": "Second", "key": "sk-second-000000"})).unwrap();
    settle(session);
    session.execute(c::PROFILE_REMOVE, &json!({"id": first})).unwrap();
    session.step_runner();
    let failed = session.jobs()[0].clone();
    assert!(matches!(failed.state, JobState::Failed { .. }), "{:?}", failed.state);
    session.execute(c::QUEUE_RETRY, &json!({"id": failed.id})).unwrap();
    run_queue(session);
    assert!(matches!(session.jobs()[0].state, JobState::Done { .. }), "{:?}", session.jobs()[0].state);
}

#[test]
fn a_watch_folder_that_is_gone_can_still_be_switched_off() {
    let mut fixture = fixture();
    let watched = fixture.dir.join("stick");
    std::fs::create_dir_all(&watched).unwrap();
    let session = &mut fixture.session;
    let added = session.execute(c::WATCH_ADD, &json!({"path": watched.to_string_lossy(), "tool": "removeBackground"})).unwrap();
    std::fs::remove_dir_all(&watched).unwrap();
    session.execute(c::WATCH_UPDATE, &json!({"id": added["id"], "enabled": false})).unwrap();
    assert!(!session.settings().watch_folders[0].enabled);
    assert!(session.execute(c::WATCH_UPDATE, &json!({"id": added["id"], "enabled": true})).is_err(), "but not on again");
}

#[test]
fn an_export_that_fails_leaves_the_older_file_as_it_was() {
    let mut fixture = fixture();
    let target = fixture.dir.join("pictures.zip");
    std::fs::write(&target, b"an older export").unwrap();
    let session = &mut fixture.session;
    let answer = session.execute(c::LIBRARY_EXPORT_ZIP, &json!({"ids": [4711], "path": target.to_string_lossy()})).unwrap();
    let outcome = session.wait_task(superimage_engine::TaskId(answer["task"].as_u64().unwrap()), Duration::from_secs(5)).unwrap();
    assert!(outcome.is_err(), "there is no such picture: {outcome:?}");
    assert_eq!(std::fs::read(&target).unwrap(), b"an older export");
    let names: Vec<_> = std::fs::read_dir(&*fixture.dir).unwrap().flatten().map(|entry| entry.file_name()).collect();
    assert!(!names.iter().any(|name| name.to_string_lossy().ends_with(".part")), "{names:?}");
}

#[test]
fn a_form_change_with_an_unknown_model_changes_nothing() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    session.execute(c::DRAFT_SET, &json!({"prompt": "before"})).unwrap();
    assert!(session.execute(c::DRAFT_SET, &json!({"prompt": "after", "model": "no such model"})).is_err());
    assert_eq!(session.draft().prompt, "before");
}

#[test]
fn the_form_is_offered_claudes_newest_answer_once() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    draft(session, json!({"prompt": "Fuchs"}));
    fixture.claude.push_structured(json!({"prompt": "a detailed fox", "negativePrompt": "", "changes": "more detail"}));
    session.execute(c::CLAUDE_ENHANCE, &json!({"instruction": "More detail"})).unwrap();
    settle(session);
    assert!(session.claude().rewrite.is_some());
    // A translation afterwards is the answer now, not the rewrite of the earlier prompt.
    fixture.claude.push_structured(json!({"english": "fox", "prompt": "fox", "translation": "fox", "text": "fox"}));
    session.execute(c::CLAUDE_TRANSLATE, &json!({})).unwrap();
    settle(session);
    assert_eq!((session.claude().rewrite.is_none(), session.claude().translation.as_deref()), (true, Some("fox")));
    session.execute(c::CLAUDE_APPLY, &json!({"what": "translation"})).unwrap();
    assert_eq!(session.draft().prompt, "fox");
    assert!(session.claude().translation.is_none(), "taken: not offered again when the prompt changes");
}

#[test]
fn several_requests_are_priced_and_queued_together_or_not_at_all() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    let request = |prompt: &str| json!({"model": "Mock General", "prompt": prompt, "width": 512, "height": 512, "count": 2});
    let list = json!([request("a fox"), request("a hen"), request("a cat")]);
    let priced = session.execute(c::GENERATE_REQUESTS, &json!({"requests": list, "estimate": true})).unwrap();
    assert_eq!(
        (priced["jobCount"].as_u64(), priced["images"].as_u64(), priced["estimate"]["cost"]["credits"].as_f64()),
        (Some(3), Some(6), Some(6.0))
    );
    assert!(session.jobs().is_empty());
    // Two would fit the limit, three do not: none goes.
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"budget": {"dailyCredits": 5}}})).unwrap();
    assert!(session.execute(c::GENERATE_REQUESTS, &json!({"requests": list, "confirm": true})).is_err());
    assert!(session.jobs().is_empty());
    let broken = json!([request("a fox"), {"model": "no such model", "prompt": "x"}]);
    assert!(session.execute(c::GENERATE_REQUESTS, &json!({"requests": broken, "confirm": true})).is_err());
    assert!(session.jobs().is_empty(), "nor the first of a list with a mistake");
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"budget": {"dailyCredits": 6}}})).unwrap();
    session.execute(c::GENERATE_REQUESTS, &json!({"requests": list, "confirm": true})).unwrap();
    assert_eq!(session.jobs().len(), 3);
}

/// A watch folder with one picture whose job waits (the queue is paused).
fn waiting_watch_job(fixture: &mut Fixture) -> (PathBuf, PathBuf) {
    let watched = fixture.dir.join("watched");
    std::fs::create_dir_all(watched.join("sorted")).unwrap();
    let session = &mut fixture.session;
    session.execute(c::WATCH_ADD, &json!({"path": watched.to_string_lossy(), "tool": "removeBackground", "subfolders": true})).unwrap();
    session.execute(c::QUEUE_PAUSE, &Value::Null).unwrap();
    std::thread::sleep(Duration::from_millis(20));
    let picture = watched.join("scan.png");
    std::fs::write(&picture, png()).unwrap();
    step_until(session, "the picture is found", |session| !session.jobs().is_empty());
    (watched, picture)
}

#[test]
fn a_picture_sorted_away_while_its_job_waits_is_still_processed_once() {
    let mut fixture = fixture();
    let (watched, picture) = waiting_watch_job(&mut fixture);
    let sorted = watched.join("sorted").join("holiday.png");
    std::fs::rename(&picture, &sorted).unwrap();
    let session = &mut fixture.session;
    for _ in 0..6 {
        session.step_runner();
        session.pump();
    }
    assert_eq!(session.jobs().len(), 1, "it is the same picture");
    session.execute(c::QUEUE_RESUME, &Value::Null).unwrap();
    run_queue(session);
    assert!(matches!(session.jobs()[0].state, JobState::Done { .. }), "{:?}", session.jobs()[0].state);
}

#[cfg(windows)]
#[test]
fn a_picture_replaced_while_the_app_was_closed_is_processed_as_it_is_now() {
    use std::os::windows::fs::FileTimesExt as _;
    for just_now in [false, true] {
        let mut fixture = fixture();
        let (_, picture) = waiting_watch_job(&mut fixture);
        // Switched off while it is replaced, as when the app is closed: nobody sees the change.
        let id = fixture.session.settings().watch_folders[0].id.clone();
        let session = &mut fixture.session;
        session.execute(c::WATCH_UPDATE, &json!({"id": id, "enabled": false})).unwrap();
        session.step_runner();
        let mut newer = png();
        newer.extend([0u8; 40]);
        std::fs::write(&picture, newer).unwrap();
        if !just_now {
            let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
            let times = std::fs::FileTimes::new().set_modified(hour_ago).set_created(hour_ago);
            std::fs::File::options().write(true).open(&picture).unwrap().set_times(times).unwrap();
        }
        session.execute(c::QUEUE_RESUME, &Value::Null).unwrap();
        for _ in 0..8 {
            session.step_runner();
            session.pump();
        }
        let state = session.jobs()[0].state.clone();
        // Just written, it waits: the watcher may still report it as a new picture.
        let expected = if just_now { state == JobState::Queued } else { matches!(state, JobState::Done { .. }) };
        assert!(expected, "written just now: {just_now}, {state:?}");
    }
}

#[test]
fn a_misspelt_parameter_from_outside_is_refused_and_does_not_fall_back_to_the_selection() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    draft(session, json!({"prompt": "x", "count": 2}));
    session.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    run_queue(session);
    let pictures = session.execute(c::LIBRARY_SEARCH, &json!({})).unwrap();
    let ids: Vec<i64> = pictures["images"].as_array().unwrap().iter().filter_map(|image| image["id"].as_i64()).collect();
    session.execute(c::LIBRARY_SELECT, &json!({"ids": [ids[0]]})).unwrap();
    // "id" is not "ids": the selected picture would be deleted in place of the one that is named.
    let refused = session.request(c::LIBRARY_DELETE, &json!({"id": [ids[1]]})).unwrap_err();
    assert!(refused.code() == "BAD_PARAM" && refused.to_string().contains("ids"), "{refused}");
    assert_eq!(session.execute(c::LIBRARY_SEARCH, &json!({})).unwrap()["images"].as_array().unwrap().len(), ids.len());
    session.library().set_recycle_dir(Some(fixture.dir.join("recycle-bin")));
    session.request(c::LIBRARY_DELETE, &json!({"ids": [ids[1]]})).unwrap();
    // Also inside a list of requests, where a typo is paid for.
    let requests = json!({"requests": [{"model": "Mock General", "prompt": "x", "cuont": 1}], "estimate": true});
    let refused = session.request(c::GENERATE_REQUESTS, &requests).unwrap_err().to_string();
    assert!(refused.contains("cuont") && refused.contains("count"), "{refused}");
}

#[test]
fn what_a_command_takes_is_written_down() {
    let session = &mut fixture().session;
    for spec in superimage_engine::commands::catalog() {
        // An odd name in the description would refuse the right one, or let a wrong one through.
        let Some((_, names)) = spec.unknown_param(&json!({"?": 1})) else { continue };
        let odd: Vec<&&str> = names.iter().filter(|name| !name.chars().all(|letter| letter.is_ascii_alphanumeric())).collect();
        assert!(odd.is_empty(), "{}: {odd:?} in {}", spec.id, spec.params);
    }
    let form = serde_json::to_value(session.draft()).unwrap();
    let set = superimage_engine::find(c::DRAFT_SET).unwrap();
    assert_eq!(set.unknown_param(&form), None, "every field of the form can be set");
    for (command, params) in [
        (c::MODELS_GET, json!({"id": "Mock General"})),
        (c::DRAFT_SET_MODEL, json!({"id": "Mock General"})),
        (c::SETTINGS_UPDATE, json!({"notifications": {"enabled": false}})),
        (c::SETTINGS_UPDATE, json!({"patch": {"notifications": {"enabled": true}}})),
    ] {
        session.request(command, &params).unwrap();
    }
}
