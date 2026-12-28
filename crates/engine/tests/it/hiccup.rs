//! Supermachine hiccups: a real HTTP client against a local server that stops answering. The
//! app must stay usable: other jobs go on, closing is quick, and nothing is paid twice.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::json;
use superimage_api::{ApiConfig, HttpApi, MOCK_PNG};
use superimage_claude::MockClaude;
use superimage_core::{Job, JobState};
use superimage_engine::commands::{self as c};
use superimage_engine::{Services, Session, library_database};
use superimage_library::Library;
use superimage_platform::MemoryKeyStore;

/// A small Supermachine: tools answer with batches `b1`, `b2` … whose picture is `/files/bN.png`.
/// Requests whose path and query contain one of the `stuck` texts are read and never answered.
struct Server {
    origin: String,
    stuck: Arc<Mutex<Vec<String>>>,
    /// Requests per path, e.g. `POST /tools/upscale`.
    seen: Arc<Mutex<HashMap<String, usize>>>,
    stop: Arc<AtomicBool>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = Self { origin: origin.clone(), stuck: Arc::default(), seen: Arc::default(), stop: Arc::default() };
        let (stuck, seen, stop) = (server.stuck.clone(), server.seen.clone(), server.stop.clone());
        let batches = Arc::new(AtomicUsize::new(0));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (stuck, seen, stop, batches, origin) = (stuck.clone(), seen.clone(), stop.clone(), batches.clone(), origin.clone());
                std::thread::spawn(move || answer(stream, &stuck, &seen, &stop, &batches, &origin));
            }
        });
        server
    }

    fn stick(&self, what: &str) {
        self.stuck.lock().unwrap().push(what.to_owned());
    }

    fn recover(&self) {
        self.stuck.lock().unwrap().clear();
    }

    fn seen(&self, what: &str) -> usize {
        self.seen.lock().unwrap().iter().filter(|(path, _)| path.contains(what)).map(|(_, count)| count).sum()
    }
}

fn answer(
    mut stream: TcpStream,
    stuck: &Mutex<Vec<String>>,
    seen: &Mutex<HashMap<String, usize>>,
    stop: &AtomicBool,
    batches: &AtomicUsize,
    origin: &str,
) {
    let Some(target) = read_request(&mut stream) else { return };
    *seen.lock().unwrap().entry(target.clone()).or_default() += 1;
    let is_stuck = || stuck.lock().unwrap().iter().any(|what| target.contains(what.as_str()));
    if is_stuck() {
        // Holds the connection open without a word, like a server that hangs.
        while !stop.load(Ordering::Relaxed) && is_stuck() {
            std::thread::sleep(Duration::from_millis(20));
        }
        return;
    }
    if target.contains("/files/") {
        return reply(&mut stream, "image/png", MOCK_PNG);
    }
    let body = if target.starts_with("POST /v1/tools/") {
        json!({"batchId": format!("b{}", batches.fetch_add(1, Ordering::Relaxed) + 1), "creditsCost": 1})
    } else if let Some(batch) = target.split("batchId=").nth(1).and_then(|rest| rest.split('&').next()) {
        json!({"items": [{"id": format!("i-{batch}"), "batchId": batch, "status": "completed", "url": format!("{origin}/files/{batch}.png")}],
               "pagination": {"page": 1, "perPage": 20, "totalItems": 1, "totalPages": 1}})
    } else if target.starts_with("GET /v1/user") {
        json!({"id": "u1", "email": "test@example.com", "credits": 100})
    } else if target.starts_with("POST /v1/folders") {
        json!({"id": "f1", "name": "SuperImage Studio"})
    } else {
        json!({"items": [], "pagination": {"page": 1, "perPage": 100, "totalItems": 0, "totalPages": 1}})
    };
    reply(&mut stream, "application/json", body.to_string().as_bytes());
}

/// `METHOD path?query`, with the body read too.
fn read_request(stream: &mut TcpStream) -> Option<String> {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let read = stream.read(&mut chunk).ok().filter(|read| *read > 0)?;
        data.extend_from_slice(&chunk[..read]);
        let Some(head) = data.windows(4).position(|window| window == b"\r\n\r\n") else { continue };
        let text = String::from_utf8_lossy(&data[..head]).to_lowercase();
        let length = text.split("content-length:").nth(1).and_then(|rest| rest.lines().next()?.trim().parse::<usize>().ok()).unwrap_or(0);
        if data.len() >= head + 4 + length {
            let line = String::from_utf8_lossy(&data[..head]).lines().next()?.to_owned();
            return Some(line.trim_end_matches(" HTTP/1.1").to_owned());
        }
    }
}

fn reply(stream: &mut TcpStream, kind: &str, body: &[u8]) {
    let head = format!("HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n", body.len());
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
}

struct Live {
    session: Session,
    server: Server,
    dir: std::path::PathBuf,
}

impl Drop for Live {
    fn drop(&mut self) {
        self.server.recover();
        self.session.shutdown();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A session with the real client and the real background runner.
fn live() -> Live {
    let dir = super::temp_dir();
    let server = Server::start();
    let mut session = open(&dir, &server);
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    super::settle(&mut session);
    Live { session, server, dir }
}

fn open(dir: &std::path::Path, server: &Server) -> Session {
    let root = dir.join("library");
    Session::open(Services {
        api: Arc::new(HttpApi::new(ApiConfig {
            base_url: format!("{}/v1", server.origin),
            allow_insecure_downloads: true,
            timeout: Duration::from_secs(1),
            ..ApiConfig::default()
        })),
        library: Arc::new(Library::open(&root, &library_database(&root)).unwrap()),
        claude: Arc::new(MockClaude::default()),
        keys: Arc::new(MemoryKeyStore::default()),
        config_dir: dir.join("config"),
        data_dir: dir.join("data"),
        cli_exe: None,
        persist: false,
        background: true,
        role: superimage_engine::Role::App,
    })
}

fn upscale(live: &mut Live) {
    let picture = live.dir.join("in.png");
    std::fs::write(&picture, MOCK_PNG).unwrap();
    live.session.execute(c::TOOL_RUN, &json!({"tool": "upscale", "image": picture.to_string_lossy()})).unwrap();
}

/// Pumps until `done`, at most `limit`; returns whether it happened.
fn within(live: &mut Live, limit: Duration, done: impl Fn(&[Job], &Server) -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < limit {
        live.session.pump();
        if done(&live.session.jobs(), &live.server) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

#[test]
fn a_stuck_download_holds_up_neither_the_other_jobs_nor_closing() {
    let mut live = live();
    live.server.stick("/files/b1.png");
    upscale(&mut live);
    assert!(within(&mut live, Duration::from_secs(15), |_, server| server.seen("/files/b1.png") > 0), "the first download starts and hangs");
    upscale(&mut live);
    assert!(
        within(&mut live, Duration::from_secs(15), |jobs, _| matches!(jobs[1].state, JobState::Done { .. })),
        "the second job finishes meanwhile: {:?}",
        live.session.jobs().iter().map(|job| job.state.label()).collect::<Vec<_>>()
    );
    let closing = Instant::now();
    live.session.shutdown();
    assert!(closing.elapsed() < Duration::from_secs(4), "closing took {:?}", closing.elapsed());
}

#[test]
fn a_stuck_status_check_does_not_hold_up_the_window_or_closing() {
    let mut live = live();
    live.server.stick("batchId=b1");
    upscale(&mut live);
    assert!(within(&mut live, Duration::from_secs(15), |_, server| server.seen("batchId=b1") > 0));
    let closing = Instant::now();
    live.session.shutdown();
    assert!(closing.elapsed() < Duration::from_secs(4), "closing took {:?}", closing.elapsed());
}

#[test]
fn a_send_without_an_answer_fails_alone_and_the_rest_waits_until_supermachine_is_back() {
    let mut live = live();
    live.server.stick("/v1/tools/");
    live.server.stick("/v1/user");
    upscale(&mut live);
    upscale(&mut live);
    assert!(within(&mut live, Duration::from_secs(10), |_, server| server.seen("POST /v1/tools/upscale") == 1), "the first one goes out");
    let saved = live.session.library().cache_get("jobs").unwrap().unwrap().0;
    assert!(saved.contains("\"submitting\""), "on disk while it is sent, so a crash now cannot pay twice: {saved}");
    assert!(within(&mut live, Duration::from_secs(15), |jobs, _| jobs[0].state.is_finished()));
    let JobState::Failed { error } = &live.session.jobs()[0].state else { panic!("{:?}", live.session.jobs()[0].state) };
    assert!(error.contains("may still have been charged"), "{error}");
    assert!(live.session.health().outage.is_some());
    // The second job is not thrown after the first one.
    assert!(!within(&mut live, Duration::from_secs(2), |jobs, _| jobs[1].state != JobState::Queued));
    assert_eq!(live.server.seen("POST /v1/tools/upscale"), 1);
    live.server.recover();
    assert!(
        within(&mut live, Duration::from_secs(30), |jobs, _| matches!(jobs[1].state, JobState::Done { .. })),
        "{:?}",
        live.session.jobs()[1].state
    );
    assert!(live.session.health().outage.is_none());
    assert_eq!(live.server.seen("POST /v1/tools/upscale"), 2, "each job was sent once");
}

#[test]
fn a_folder_that_answers_late_does_not_replace_the_one_opened_after_it() {
    let mut live = live();
    live.server.stick("folderId=slow");
    let late = live.session.execute(c::CLOUD_IMAGES, &json!({"folderId": "slow"})).unwrap()["task"].as_u64().unwrap();
    assert!(within(&mut live, Duration::from_secs(5), |_, server| server.seen("folderId=slow") > 0));
    live.session.execute(c::CLOUD_IMAGES, &json!({"folderId": "quick"})).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    live.session.pump();
    assert_eq!(live.session.cloud().folder.as_ref().map(|folder| folder.as_str()), Some("quick"));
    live.server.recover();
    let answer = live.session.wait_task(superimage_engine::TaskId(late), Duration::from_secs(15)).expect("the late listing ends");
    assert!(answer.is_ok(), "a script that waits for it still gets it: {answer:?}");
    assert_eq!(live.session.cloud().folder.as_ref().map(|folder| folder.as_str()), Some("quick"), "the open folder stays");
}

#[test]
fn a_job_cancelled_while_it_is_prepared_is_not_sent() {
    let mut live = live();
    // Before a job goes out the app looks up its cloud folder: that takes a while here.
    live.server.stick("/v1/folders");
    upscale(&mut live);
    assert!(within(&mut live, Duration::from_secs(5), |_, server| server.seen("GET /v1/folders") > 0), "it is being prepared");
    let id = live.session.jobs()[0].id;
    live.session.execute(c::QUEUE_CANCEL, &json!({"ids": [id]})).unwrap();
    live.server.recover();
    assert!(!within(&mut live, Duration::from_secs(3), |_, server| server.seen("POST /v1/tools/upscale") > 0), "nothing is paid");
    assert_eq!(live.session.jobs()[0].state, JobState::Cancelled);
}

#[test]
fn a_job_prepared_for_one_account_is_not_sent_with_the_key_of_the_next() {
    let mut live = live();
    let first = live.session.active_profile_id();
    live.session.execute(c::PROFILE_ADD, &json!({"name": "Second", "key": "sk-second-000000"})).unwrap();
    super::settle(&mut live.session);
    let second = live.session.active_profile_id();
    live.session.execute(c::PROFILE_SWITCH, &json!({"id": first})).unwrap();
    super::settle(&mut live.session);
    live.server.stick("/v1/folders");
    upscale(&mut live);
    assert!(within(&mut live, Duration::from_secs(5), |_, server| server.seen("GET /v1/folders") > 0), "it is being prepared");
    live.session.execute(c::PROFILE_SWITCH, &json!({"id": second})).unwrap();
    live.server.recover();
    assert!(!within(&mut live, Duration::from_secs(3), |_, server| server.seen("POST /v1/tools/upscale") > 0), "the second account does not pay");
    assert_eq!(live.session.jobs()[0].state, JobState::Queued);
    live.session.execute(c::PROFILE_SWITCH, &json!({"id": first})).unwrap();
    assert!(
        within(&mut live, Duration::from_secs(20), |jobs, _| matches!(jobs[0].state, JobState::Done { .. })),
        "{:?}",
        live.session.jobs()[0].state
    );
}
