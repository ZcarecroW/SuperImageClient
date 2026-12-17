//! The control channel into the running app: JSON lines over TCP on 127.0.0.1, first line
//! authenticates with a token from a file only this user can read.
//!
//! The app runs [`ControlServer`]; requests arrive on its UI thread as [`ControlRequest`]s (the
//! UI answers them in its frame, where it owns the session). [`ControlClient`] is what
//! `superimage-cli send` and the MCP server's bridge mode use.
//!
//! ```text
//! -> {"id":1,"method":"auth","params":{"token":"…"}}            <- {"id":1,"ok":true}
//! -> {"id":2,"method":"command.run","params":{"id":"library.search","params":{"text":"fox"}}}
//! <- {"id":2,"ok":true,"result":{…}}            on failure: {"id":2,"ok":false,"error":"…","code":"…"}
//! ```

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// Largest request line accepted.
const MAX_REQUEST_BYTES: u64 = 8 * 1024 * 1024;
/// Simultaneous connections.
const MAX_CONNECTIONS: usize = 16;
/// Time to send the auth line.
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
/// A connection idle this long is closed.
const IDLE_TIMEOUT: Duration = Duration::from_secs(600);
/// How long a request waits for the UI thread.
const REPLY_TIMEOUT: Duration = Duration::from_secs(120);

/// Where a running app says how to reach it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    pub port: u16,
    pub pid: u32,
    pub version: String,
}

/// The file names inside the data folder.
pub fn endpoint_file(data_dir: &Path) -> PathBuf {
    data_dir.join("control.json")
}

pub fn token_file(data_dir: &Path) -> PathBuf {
    data_dir.join("control.token")
}

/// An answer to a control request: a result, or an error with a short code.
pub type ControlReply = Result<Value, (String, String)>;

/// One request for the UI thread. Answer through `reply`.
pub struct ControlRequest {
    pub method: String,
    pub params: Value,
    pub reply: Sender<ControlReply>,
    asked: Instant,
}

impl ControlRequest {
    /// The caller was told that no answer came, and may have asked again: running it now would
    /// do (and pay for) it twice.
    pub fn expired(&self) -> bool {
        self.asked.elapsed() >= REPLY_TIMEOUT
    }
}

/// Listens for control connections until dropped.
pub struct ControlServer {
    stop: Arc<AtomicBool>,
    files: Vec<PathBuf>,
    pub port: u16,
}

impl ControlServer {
    /// Binds 127.0.0.1 on a free port, writes the endpoint and a fresh token into `data_dir`,
    /// and returns the server with the receiving end of the request channel. `wake` is called
    /// after each request is queued (to repaint the window, which then answers it).
    pub fn start(data_dir: &Path, wake: Box<dyn Fn() + Send + Sync>) -> std::io::Result<(ControlServer, Receiver<ControlRequest>)> {
        let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))?;
        let port = listener.local_addr()?.port();
        std::fs::create_dir_all(data_dir)?;
        let token = new_token();
        write_private(&token_file(data_dir), token.as_bytes())?;
        let endpoint = Endpoint { port, pid: std::process::id(), version: env!("CARGO_PKG_VERSION").to_owned() };
        write_private(&endpoint_file(data_dir), serde_json::to_string(&endpoint).unwrap_or_default().as_bytes())?;
        let (sender, receiver) = channel();
        let stop = Arc::new(AtomicBool::new(false));
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::from(wake);
        let stop_flag = stop.clone();
        let connections = Arc::new(AtomicUsize::new(0));
        std::thread::Builder::new().name("superimage-control".into()).spawn(move || {
            for stream in listener.incoming() {
                if stop_flag.load(Ordering::Relaxed) {
                    break;
                }
                let Ok(stream) = stream else { continue };
                if connections.load(Ordering::Relaxed) >= MAX_CONNECTIONS {
                    continue;
                }
                connections.fetch_add(1, Ordering::Relaxed);
                let (sender, token, wake, connections) = (sender.clone(), token.clone(), wake.clone(), connections.clone());
                let _ = std::thread::Builder::new().name("superimage-control-conn".into()).spawn(move || {
                    if let Err(error) = serve(stream, &token, &sender, wake.as_ref()) {
                        log::debug!("control connection ended: {error}");
                    }
                    connections.fetch_sub(1, Ordering::Relaxed);
                });
            }
        })?;
        Ok((ControlServer { stop, files: vec![endpoint_file(data_dir), token_file(data_dir)], port }, receiver))
    }
}

impl Drop for ControlServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // Unblock `accept` so the thread sees the flag.
        let _ = TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::LOCALHOST, self.port)), Duration::from_millis(200));
        for file in &self.files {
            let _ = std::fs::remove_file(file);
        }
    }
}

fn serve(stream: TcpStream, token: &str, sender: &Sender<ControlRequest>, wake: &(dyn Fn() + Send + Sync)) -> std::io::Result<()> {
    stream.set_read_timeout(Some(AUTH_TIMEOUT))?;
    let mut writer = stream.try_clone()?;
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    // The first line must authenticate; one attempt per connection.
    (&mut reader).take(MAX_REQUEST_BYTES).read_line(&mut line)?;
    let first: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
    let id = first.get("id").cloned().unwrap_or(Value::Null);
    let offered = first.get("params").and_then(|params| params.get("token")).and_then(Value::as_str).unwrap_or_default();
    if first.get("method").and_then(Value::as_str) != Some("auth") || !constant_time_eq(offered.as_bytes(), token.as_bytes()) {
        send(&mut writer, &json!({"id": id, "ok": false, "error": "authentication failed", "code": "AUTH"}))?;
        return Ok(());
    }
    send(&mut writer, &json!({"id": id, "ok": true}))?;
    reader.get_ref().set_read_timeout(Some(IDLE_TIMEOUT))?;
    loop {
        line.clear();
        let read = (&mut reader).take(MAX_REQUEST_BYTES).read_line(&mut line)?;
        if read == 0 {
            return Ok(());
        }
        if !line.ends_with('\n') && read as u64 >= MAX_REQUEST_BYTES {
            send(&mut writer, &json!({"id": null, "ok": false, "error": "request too large", "code": "TOO_LARGE"}))?;
            return Ok(());
        }
        let request: Value = match serde_json::from_str(line.trim()) {
            Ok(request) => request,
            Err(error) => {
                send(&mut writer, &json!({"id": null, "ok": false, "error": format!("not JSON: {error}"), "code": "PARSE"}))?;
                continue;
            }
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or_default().to_owned();
        if method == "ping" {
            send(&mut writer, &json!({"id": id, "ok": true, "result": "pong"}))?;
            continue;
        }
        let params = request.get("params").cloned().unwrap_or(Value::Null);
        let (reply, answer) = channel();
        if sender.send(ControlRequest { method, params, reply, asked: Instant::now() }).is_err() {
            send(&mut writer, &json!({"id": id, "ok": false, "error": "the app is closing", "code": "CLOSING"}))?;
            return Ok(());
        }
        wake();
        let response = match answer.recv_timeout(REPLY_TIMEOUT) {
            Ok(Ok(result)) => json!({"id": id, "ok": true, "result": result}),
            Ok(Err((code, error))) => json!({"id": id, "ok": false, "error": error, "code": code}),
            Err(_) => json!({"id": id, "ok": false, "error": "the app did not answer in time", "code": "TIMEOUT"}),
        };
        send(&mut writer, &response)?;
    }
}

fn send(writer: &mut TcpStream, message: &Value) -> std::io::Result<()> {
    let mut line = serde_json::to_string(message).unwrap_or_else(|_| "{}".to_owned());
    line.push('\n');
    writer.write_all(line.as_bytes())?;
    writer.flush()
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// 64 hex digits from the OS's randomness (via std's hasher seeds) mixed with time and pid.
fn new_token() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    (0..4)
        .map(|round| {
            let mut hasher = RandomState::new().build_hasher();
            hasher.write_u64(round);
            hasher.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_nanos()));
            hasher.write_u32(std::process::id());
            format!("{:016x}", hasher.finish())
        })
        .collect()
}

/// Writes a file only the current user can read (mode 0600 on Unix; the per-user data folder
/// on Windows is private to the user already).
fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(bytes)?;
    file.sync_all()
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ControlError {
    #[error("SuperImage Studio is not running (or its control channel is off).")]
    NotRunning,
    #[error("couldn't talk to the app: {0}")]
    Io(String),
    #[error("{message}")]
    Failed { code: String, message: String },
}

/// A connection to a running app.
pub struct ControlClient {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    next_id: u64,
}

impl ControlClient {
    /// Connects to the app whose endpoint is in `data_dir`, if it is running.
    pub fn connect(data_dir: &Path) -> Result<ControlClient, ControlError> {
        let endpoint: Endpoint =
            std::fs::read(endpoint_file(data_dir)).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).ok_or(ControlError::NotRunning)?;
        let token = std::fs::read_to_string(token_file(data_dir)).map_err(|_| ControlError::NotRunning)?;
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, endpoint.port));
        let stream = TcpStream::connect_timeout(&address, Duration::from_secs(2)).map_err(|_| ControlError::NotRunning)?;
        // The file may be left over from a crash and the port another program's by now, which
        // may never answer: the app itself answers this at once, whatever its window does.
        stream.set_read_timeout(Some(Duration::from_secs(2))).map_err(|error| ControlError::Io(error.to_string()))?;
        let writer = stream.try_clone().map_err(|error| ControlError::Io(error.to_string()))?;
        let mut client = ControlClient { reader: BufReader::new(stream), writer, next_id: 1 };
        client.call("auth", json!({ "token": token.trim() })).map_err(|error| match error {
            ControlError::Failed { .. } => ControlError::Io("the app refused the control token".into()),
            _ => ControlError::NotRunning,
        })?;
        client.set_timeout(REPLY_TIMEOUT + Duration::from_secs(5))?;
        Ok(client)
    }

    /// Waits at most `timeout` for each answer from now on (a quick probe of a busy app).
    pub fn set_timeout(&mut self, timeout: Duration) -> Result<(), ControlError> {
        self.reader.get_ref().set_read_timeout(Some(timeout)).map_err(|error| ControlError::Io(error.to_string()))
    }

    /// Sends one request and waits for its answer.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, ControlError> {
        let id = self.next_id;
        self.next_id += 1;
        send(&mut self.writer, &json!({"id": id, "method": method, "params": params})).map_err(|error| ControlError::Io(error.to_string()))?;
        let mut line = String::new();
        let read = self.reader.read_line(&mut line).map_err(|error| ControlError::Io(error.to_string()))?;
        if read == 0 {
            return Err(ControlError::Io("the app closed the connection".into()));
        }
        let answer: Value = serde_json::from_str(line.trim()).map_err(|error| ControlError::Io(error.to_string()))?;
        if answer.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(answer.get("result").cloned().unwrap_or(Value::Null))
        } else {
            Err(ControlError::Failed {
                code: answer.get("code").and_then(Value::as_str).unwrap_or("FAILED").to_owned(),
                message: answer.get("error").and_then(Value::as_str).unwrap_or("the app reported an error").to_owned(),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_with_the_token_reaches_the_ui_thread_and_a_wrong_token_is_turned_away() {
        let dir = std::env::temp_dir().join(format!("superimage-control-test-{}", std::process::id()));
        let (server, requests) = ControlServer::start(&dir, Box::new(|| {})).unwrap();
        // The "UI thread": answers one request.
        let ui = std::thread::spawn(move || {
            let request = requests.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(request.method, "command.run");
            let _ = request.reply.send(Ok(json!({"echo": request.params})));
        });
        let mut client = ControlClient::connect(&dir).unwrap();
        let answer = client.call("command.run", json!({"id": "x"})).unwrap();
        assert_eq!(answer["echo"]["id"], "x");
        ui.join().unwrap();

        std::fs::write(token_file(&dir), "wrong").unwrap();
        assert!(ControlClient::connect(&dir).is_err());
        drop(server);
        assert!(!endpoint_file(&dir).exists(), "the endpoint file is removed when the server stops");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tokens_compare_in_constant_time_and_differ_per_call() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"ab"));
        let (a, b) = (new_token(), new_token());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
    }
}
