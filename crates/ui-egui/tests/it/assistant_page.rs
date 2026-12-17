//! The Claude page over a scripted Claude: what each tab sends, and what it shows of the answer.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use serde_json::json;
use superimage_api::MockApi;
use superimage_claude::{ClaudeError, ClaudeRequest, ClaudeResponse, ClaudeRunner, MockClaude, StreamEvent};
use superimage_core::ClaudeTask;
use superimage_engine::commands as c;
use superimage_engine::{Services, Session, TaskKind, library_database};
use superimage_library::Library;
use superimage_platform::MemoryKeyStore;
use superimage_ui_egui::App;
use superimage_ui_egui::app::Page;
use superimage_ui_egui::pages::assistant::Tab;

use crate::fixture::{settle, temp_dir};

/// A session like `fixture::with_images(0)`, with `claude` answering and a `superimage-cli`
/// that exists (the director refuses to start without one).
fn session_with(claude: Arc<dyn ClaudeRunner>) -> Session {
    let dir = temp_dir();
    let root = dir.join("library");
    let services = Services {
        api: Arc::new(MockApi::new()),
        library: Arc::new(Library::open(&root, &library_database(&root)).unwrap()),
        claude,
        keys: Arc::new(MemoryKeyStore::default()),
        config_dir: dir.join("config"),
        data_dir: dir.join("data"),
        cli_exe: Some(std::env::current_exe().unwrap()),
        persist: false,
        background: false,
        role: superimage_engine::Role::App,
    };
    let mut session = Session::open(services);
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    settle(&mut session);
    session
}

fn on_tab(session: Session, tab: Tab) -> Harness<'static, App> {
    let mut harness = crate::harness(session);
    harness.state_mut().assistant.open(tab);
    harness.state_mut().go(Page::Assistant);
    harness.run();
    harness
}

fn retype(harness: &mut Harness<'static, App>, label: &str, text: &str) {
    harness.get_by_label(label).focus();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.get_by_label(label).type_text(text);
    harness.run();
}

/// Frames until `done` holds (worker threads answer) or five seconds passed. Tasks the app
/// starts on its own finish at any moment and ask for frames, so a frame that does not come to
/// rest is not a failure here.
fn until(harness: &mut Harness<'static, App>, done: impl Fn(&App) -> bool) {
    let start = Instant::now();
    while !done(harness.state()) && start.elapsed() < Duration::from_secs(5) {
        let _ = harness.try_run();
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = harness.try_run();
}

#[test]
fn ideas_are_asked_for_with_the_typed_idea_and_shown_to_use_and_to_generate() {
    let claude = Arc::new(MockClaude::default());
    claude.push_structured(json!({"prompts": [
        {"title": "Snow fox", "prompt": "a red fox in fresh snow, loose watercolor", "negativePrompt": "", "notes": "Square suits it."},
        {"title": "Night fox", "prompt": "a fox under the northern lights, watercolor", "negativePrompt": "", "notes": ""}
    ]}));
    let mut harness = on_tab(session_with(claude.clone()), Tab::Ideas);
    retype(&mut harness, "Your idea, in any language (e.g. a fox in the snow, watercolour)", "Fuchs im Schnee");
    harness.get_by_label("Write prompts").click();
    harness.run();
    until(&mut harness, |app| !app.session.busy(&TaskKind::Claude(ClaudeTask::Ideas)));

    let requests = claude.requests();
    assert_eq!(requests.len(), 1, "one request");
    assert!(requests[0].prompt.contains("Fuchs im Schnee"), "{}", requests[0].prompt);
    harness.get_by_label("a red fox in fresh snow, loose watercolor");
    harness.get_by_label("a fox under the northern lights, watercolor");

    // Generate all: the price first, nothing queued until the yes.
    harness.get_by_label("Generate all 2…").click();
    harness.run();
    assert!(harness.state().session.jobs().is_empty(), "nothing is queued before the yes");
    harness.get_by_label_contains("2 requests with");
    harness.get_by_label("Queue them").scroll_to_me();
    harness.run();
    harness.get_by_label("Queue them").click();
    harness.run();
    let prompts: Vec<String> = harness.state().session.jobs().iter().map(|job| serde_json::to_string(&job.request).unwrap()).collect();
    assert_eq!(prompts.len(), 2, "one job per idea");
    assert!(prompts.iter().any(|prompt| prompt.contains("northern lights")), "{prompts:?}");

    // Use: the prompt goes into the form and the Create page opens.
    harness.get_by_label_contains("Use prompt 1:").click();
    harness.run();
    assert_eq!(harness.state().session.draft().prompt, "a red fox in fresh snow, loose watercolor");
    assert_eq!(harness.state().ui.page, Page::Create);
}

#[test]
fn every_idea_in_the_prompt_box_has_its_own_use_button() {
    let claude = Arc::new(MockClaude::default());
    claude.push_structured(
        json!({"prompts": [{"title": "Rain", "prompt": "a cafe in the rain"}, {"title": "Neon", "prompt": "a neon cafe at night"}]}),
    );
    let mut session = session_with(claude);
    session.execute(c::CLAUDE_IDEAS, &json!({"idea": "Café im Regen"})).unwrap();
    super::fixture::settle(&mut session);
    let mut harness = crate::harness(session);
    harness.state_mut().go(Page::Create);
    harness.run();
    harness.get_by_label("Ideas").click();
    harness.run_steps(2);
    // The idea list scrolls inside the prompt box: an accessibility click works wherever it is.
    harness.get_by_label("Use idea 2: Neon").click_accesskit();
    harness.run();
    assert_eq!(harness.state().session.draft().prompt, "a neon cafe at night");
    assert_eq!(crate::duplicate_control_names(&harness), Vec::<String>::new());
}

#[test]
fn the_director_starts_with_the_typed_goal_and_budget_and_reports_back() {
    let claude = Arc::new(MockClaude::default());
    claude.push(Ok(ClaudeResponse { text: "Made three posters; the second is the best.".into(), ..ClaudeResponse::default() }));
    let mut session = session_with(claude.clone());
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"claude": {"tasks": {"director": {"enabled": true}}}}})).unwrap();
    let mut harness = on_tab(session, Tab::Director);
    retype(&mut harness, "What the director should achieve, e.g. a poster for a jazz night, three strong options", "a jazz night poster");
    retype(&mut harness, "Credit budget", "35");
    harness.get_by_label("Start the director").click();
    harness.run();
    // 35 credits is above the default ask-before amount: nothing starts before the yes.
    assert!(!harness.state().session.claude().director.running, "the budget is confirmed first");
    harness.get_by_label("Spend and generate").click();
    harness.run();
    assert_eq!(harness.state().session.claude().director.goal, "a jazz night poster");
    until(&mut harness, |app| !app.session.claude().director.running);

    let director = &harness.state().session.claude().director;
    assert_eq!(director.report.as_deref(), Some("Made three posters; the second is the best."));
    assert!(director.error.is_none(), "{:?}", director.error);
    assert!(!director.log.is_empty(), "the stream reached the log");
    let request = claude.requests().pop().unwrap();
    assert!(request.prompt.contains("a jazz night poster") || request.system.contains("a jazz night poster"));
    let config = request.mcp_config.unwrap().to_string();
    assert!(config.contains("\"--max-credits\",\"35\""), "the typed budget bounds the MCP server: {config}");
    harness.get_by_label("Show the pictures it made");
}

/// Answers only when cancelled: a director that is still at work.
struct WaitingClaude;

fn wait_for_cancel(cancel: &AtomicBool) -> Result<ClaudeResponse, ClaudeError> {
    let start = Instant::now();
    while !cancel.load(Ordering::Relaxed) {
        if start.elapsed() > Duration::from_secs(10) {
            return Err(ClaudeError::Failed("never stopped".into()));
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    Err(ClaudeError::Cancelled)
}

impl ClaudeRunner for WaitingClaude {
    fn check(&self) -> Result<(PathBuf, String), ClaudeError> {
        Ok((PathBuf::from("claude"), "test".into()))
    }
    fn run(&self, _: &ClaudeRequest, cancel: &AtomicBool) -> Result<ClaudeResponse, ClaudeError> {
        wait_for_cancel(cancel)
    }
    fn run_streaming(&self, _: &ClaudeRequest, cancel: &AtomicBool, on_event: &mut dyn FnMut(StreamEvent)) -> Result<ClaudeResponse, ClaudeError> {
        on_event(StreamEvent::ToolCall { name: "mcp__superimage__generate_image".into(), input: json!({"prompt": "jazz"}) });
        wait_for_cancel(cancel)
    }
}

#[test]
fn stopping_the_director_ends_its_run() {
    let mut session = session_with(Arc::new(WaitingClaude));
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": {"claude": {"tasks": {"director": {"enabled": true}}}}})).unwrap();
    let mut harness = on_tab(session, Tab::Director);
    retype(&mut harness, "What the director should achieve, e.g. a poster for a jazz night, three strong options", "a jazz night poster");
    harness.get_by_label("Start the director").click();
    harness.run();
    until(&mut harness, |app| !app.session.claude().director.log.is_empty());
    assert!(harness.state().session.claude().director.running, "it works until stopped");
    harness.get_by_label("generate_image");
    harness.get_by_label("Stop the director").click();
    harness.run();
    until(&mut harness, |app| !app.session.claude().director.running);
    let director = &harness.state().session.claude().director;
    assert!(!director.running);
    assert!(director.error.is_some(), "a stopped run says so");
    assert!(director.report.is_none());
}

#[test]
fn the_page_starts_with_a_card_per_feature_that_says_what_it_costs() {
    let mut harness = crate::harness(session_with(Arc::new(MockClaude::default())));
    harness.state_mut().go(Page::Assistant);
    harness.run();
    assert!(harness.state().assistant.on_overview(), "the start page comes first");
    for tab in Tab::ALL {
        harness.get_by_label(&format!("Try {}", tab.label()));
        harness.get_by_label(&format!("Open {}", tab.label()));
    }
    // An example result per card, described for screen readers, and the price of each.
    harness.get_by_label_contains("six connected scenes of one story");
    harness.get_by_label("No credits: nothing is generated");
    harness.get_by_label("Spends credits: at most the budget you set");
    assert_eq!(crate::duplicate_control_names(&harness), Vec::<String>::new());

    // A card opens its feature as it is; "Overview" leads back.
    harness.get_by_label("Open Model advisor").click();
    harness.run();
    assert!(!harness.state().assistant.on_overview());
    assert_eq!(harness.state().assistant.tab(), Tab::Advisor);
    let goal = egui_kittest::kittest::By::new()
        .role(egui::accesskit::Role::MultilineTextInput)
        .label("Your goal, e.g. product photos of shoes on white, cheap and sharp");
    assert!(harness.get(goal).accesskit_node().value().unwrap_or_default().is_empty(), "opening fills nothing in");
    harness.get_by_label("Overview").click();
    harness.run();
    assert!(harness.state().assistant.on_overview());
}

#[test]
fn try_it_fills_in_the_example_runs_nothing_and_what_is_this_leads_back_to_the_card() {
    let claude = Arc::new(MockClaude::default());
    claude.push_structured(json!({"prompts": [{"title": "Snow fox", "prompt": "a red fox in fresh snow, loose watercolor"}]}));
    let mut harness = crate::harness(session_with(claude.clone()));
    harness.state_mut().go(Page::Assistant);
    harness.run();
    harness.get_by_label("Try Storyboard").click();
    harness.run();
    assert_eq!(harness.state().assistant.tab(), Tab::Storyboard);
    let story = egui_kittest::kittest::By::new()
        .role(egui::accesskit::Role::MultilineTextInput)
        .label("The story or brief, e.g. a lighthouse keeper's day from dawn to night");
    let filled = harness.get(story).accesskit_node().value().unwrap_or_default();
    assert!(filled.contains("lighthouse keeper"), "the card's example is filled in: {filled:?}");
    assert!(claude.requests().is_empty(), "Try it asks Claude nothing");
    assert!(harness.state().session.jobs().is_empty(), "and spends nothing");

    // "What is this?" goes back to the overview, to the card it belongs to.
    harness.get_by_label("What is this?").click();
    harness.run();
    assert!(harness.state().assistant.on_overview());

    // The example is real input: Ideas with it asks Claude for exactly that.
    harness.get_by_label("Try Ideas").click();
    harness.run();
    harness.get_by_label("Write prompts").click();
    harness.run();
    until(&mut harness, |app| !app.session.busy(&TaskKind::Claude(ClaudeTask::Ideas)));
    let requests = claude.requests();
    assert_eq!(requests.len(), 1);
    assert!(requests[0].prompt.contains("a fox in the snow, watercolour"), "{}", requests[0].prompt);
}

#[test]
fn a_switched_off_feature_says_why_and_leads_to_its_settings() {
    let mut harness = on_tab(session_with(Arc::new(MockClaude::default())), Tab::Tagging);
    harness.get_by_label_contains("sends images and is off by default");
    harness.get_by_label("Open Settings → Claude").click();
    harness.run();
    assert_eq!(harness.state().ui.page, Page::Settings);
    assert_eq!(harness.state().settings.section(), superimage_ui_egui::pages::settings::Section::Claude);
}
