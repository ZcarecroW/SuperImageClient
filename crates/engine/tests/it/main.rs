//! The engine's one integration binary: a session over a simulated Supermachine, a scripted
//! Claude and a real library in a temporary folder. The runner is stepped by hand.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use superimage_api::{ApiError, MockApi};
use superimage_claude::MockClaude;
use superimage_core::{JobState, LibraryQuery};
use superimage_engine::commands::{self as c};
use superimage_engine::{CommandError, Services, Session, library_database};
use superimage_library::Library;
use superimage_platform::MemoryKeyStore;

struct Fixture {
    session: Session,
    api: Arc<MockApi>,
    claude: Arc<MockClaude>,
    dir: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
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
    Fixture { session, api, claude, dir }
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
    // The scan goes by name and size; the job reads the file only when it runs.
    let picture = b"a picture".to_vec();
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
