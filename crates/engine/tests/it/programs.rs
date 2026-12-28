//! Two programs on one computer: the window, a command and an agent's server share the settings
//! and the saved forms, and none of them may undo what another one wrote.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use superimage_api::MockApi;
use superimage_claude::MockClaude;
use superimage_engine::commands as c;
use superimage_engine::{CommandError, Role, Services, Session};

use crate::{draft, services, settle, temp_dir};

/// The pause after which a session looks at the files again.
const LOOK: Duration = Duration::from_millis(3100);

struct Programs {
    shared: Services,
    api: Arc<MockApi>,
    dir: std::path::PathBuf,
}

impl Drop for Programs {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

impl Programs {
    fn new() -> Self {
        let dir = temp_dir();
        let api = Arc::new(MockApi::new());
        let shared = Services { persist: true, ..services(&dir, api.clone(), Arc::new(MockClaude::default())) };
        Self { shared, api, dir }
    }

    fn open(&self, role: Role) -> Session {
        self.start(role, false)
    }

    /// `background`: with the real queue thread, as a command that generates has.
    fn start(&self, role: Role, background: bool) -> Session {
        let mut session = Session::open(Services { role, background, ..self.shared.clone() });
        if !session.has_key() {
            session.execute(c::PROFILE_ADD, &json!({"name": "T", "key": "sk-test-123456"})).unwrap();
        }
        session.execute(c::MODELS_REFRESH, &Value::Null).unwrap();
        settle(&mut session);
        session
    }
}

fn patch(session: &mut Session, patch: Value) {
    session.execute(c::SETTINGS_UPDATE, &json!({"patch": patch})).unwrap();
}

#[test]
fn a_limit_set_in_the_window_holds_for_an_agent_that_was_started_before() {
    let programs = Programs::new();
    let mut window = programs.open(Role::App);
    let mut agent = programs.open(Role::Agent);
    agent.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(&mut agent, json!({"prompt": "x", "width": 512, "height": 512, "count": 2}));
    patch(&mut window, json!({"budget": {"dailyCredits": 1}}));
    let refused = agent.execute(c::GENERATE_RUN, &json!({"confirm": true})).unwrap_err();
    assert!(matches!(refused, CommandError::Blocked(_)), "{refused:?}");
    // And writing something of its own does not bring the old limit back, even right after it
    // changed again.
    patch(&mut window, json!({"budget": {"dailyCredits": 3}}));
    patch(&mut agent, json!({"generation": {"parallelJobs": 2}}));
    std::thread::sleep(LOOK);
    window.pump();
    assert_eq!((window.settings().budget.daily_credits, window.settings().generation.parallel_jobs), (Some(3.0), 2));
    let next = programs.open(Role::Command);
    assert_eq!((next.settings().budget.daily_credits, next.settings().generation.parallel_jobs), (Some(3.0), 2), "both are in the file");
}

#[test]
fn presets_of_two_programs_both_stay_and_the_window_keeps_its_form() {
    let programs = Programs::new();
    let mut window = programs.open(Role::App);
    draft(&mut window, json!({"prompt": "typed in the window"}));
    window.save_workspace(true);
    let mut command = programs.open(Role::Command);
    draft(&mut command, json!({"prompt": "set by a script"}));
    command.execute(c::PRESET_SAVE, &json!({"name": "From the script"})).unwrap();
    window.execute(c::PRESET_SAVE, &json!({"name": "From the window"})).unwrap();
    drop(command);
    std::thread::sleep(LOOK);
    window.pump();
    let names = |session: &Session| session.workspace().presets.iter().map(|preset| preset.name.clone()).collect::<Vec<_>>();
    let found = names(&window);
    assert!(found.contains(&"From the script".to_owned()) && found.contains(&"From the window".to_owned()), "{found:?}");
    assert_eq!(window.draft().prompt, "typed in the window");
    // Undoing in the window takes back its own step, not the script's preset.
    window.execute(c::UNDO, &Value::Null).unwrap();
    assert_eq!(names(&window), ["From the script"]);
    window.save_workspace(true);
    let next = programs.open(Role::Command);
    assert_eq!(names(&next), ["From the script"], "and so says the file");
}

#[test]
fn a_running_command_keeps_its_account_until_its_jobs_are_done() {
    let programs = Programs::new();
    let mut window = programs.open(Role::App);
    let first = window.active_profile_id();
    // The window is closed for the command to have the queue; its settings are changed later.
    drop(window);
    // Its picture takes a few checks, so the account changes while it is made.
    programs.api.set_polls_needed(2);
    let mut command = programs.start(Role::Command, true);
    command.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
    draft(&mut command, json!({"prompt": "x", "width": 512, "height": 512}));
    command.execute(c::GENERATE_RUN, &Value::Null).unwrap();
    window = programs.open(Role::App);
    window.execute(c::PROFILE_ADD, &json!({"name": "Second", "key": "sk-second-000000"})).unwrap();
    settle(&mut window);
    let second = window.active_profile_id();
    assert_ne!(first, second);
    std::thread::sleep(LOOK);
    command.pump();
    assert_eq!(command.active_profile_id(), first, "its job was made for the first account");
    // Writing something of its own does not switch the window back.
    patch(&mut command, json!({"generation": {"parallelJobs": 3}}));
    let jobs = command.jobs();
    let done = command.wait_jobs(&[jobs[0].id], Duration::from_secs(30));
    assert!(matches!(done[0].state, superimage_core::JobState::Done { .. }), "{:?}", done[0].state);
    std::thread::sleep(LOOK);
    command.pump();
    assert_eq!(command.active_profile_id(), second, "then it follows");
    window.pump();
    assert_eq!((window.active_profile_id(), window.settings().generation.parallel_jobs), (second, 3));
}
