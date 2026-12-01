//! A session over the mock API and a real library in a temporary folder.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;
use superimage_api::MockApi;
use superimage_claude::MockClaude;
use superimage_engine::commands as c;
use superimage_engine::{Services, Session, library_database};
use superimage_library::Library;
use superimage_platform::MemoryKeyStore;

pub fn temp_dir() -> PathBuf {
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("superimage-ui-test-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A session as on the very first start: no account, no key.
pub fn without_key() -> Session {
    Session::open(services(Arc::new(MockApi::new())))
}

/// A session with an account and the mock catalog, and the mock itself to script the gallery.
// The snapshot binary shares this file and does not script the mock.
#[allow(dead_code)]
pub fn with_api() -> (Session, Arc<MockApi>) {
    let api = Arc::new(MockApi::new());
    let mut session = Session::open(services(api.clone()));
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    settle(&mut session);
    (session, api)
}

/// A session with an account, the mock catalog, and `images` finished generations.
pub fn with_images(images: usize) -> Session {
    let mut session = Session::open(services(Arc::new(MockApi::new())));
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    settle(&mut session);
    if images > 0 {
        session.execute(c::DRAFT_SET_MODEL, &json!({"model": "Mock General"})).unwrap();
        session
            .execute(c::DRAFT_SET, &json!({"prompt": "a lighthouse at dusk, cinematic", "width": 512, "height": 512, "count": images.min(4)}))
            .unwrap();
        session.execute(c::GENERATE_RUN, &json!({})).unwrap();
        for _ in 0..50 {
            session.step_runner();
            session.pump();
        }
    }
    session
}

fn services(api: Arc<MockApi>) -> Services {
    let dir = temp_dir();
    let root = dir.join("library");
    Services {
        api,
        library: Arc::new(Library::open(&root, &library_database(&root)).unwrap()),
        claude: Arc::new(MockClaude::default()),
        keys: Arc::new(MemoryKeyStore::default()),
        config_dir: dir.join("config"),
        data_dir: dir.join("data"),
        cli_exe: None,
        persist: false,
        background: false,
    }
}

pub fn settle(session: &mut Session) {
    let start = Instant::now();
    while session.tasks().any(|task| task.outcome.is_none()) && start.elapsed() < Duration::from_secs(5) {
        session.pump();
        std::thread::sleep(Duration::from_millis(5));
    }
    session.pump();
}
