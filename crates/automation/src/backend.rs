//! What the MCP server drives: its own headless session, or the running app over the control
//! channel (results then appear live in the window).

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde_json::{Value, json};
use superimage_core::{ImageId, JobId};
use superimage_engine::{Session, TaskId};
use superimage_library::Library;

use crate::control::{ControlClient, ControlError};

/// A failure with a short code for scripts and a sentence for people (and models).
#[derive(Debug, Clone, PartialEq)]
pub struct BackendError {
    pub code: String,
    pub message: String,
}

impl BackendError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.to_owned(), message: message.into() }
    }
}

impl std::fmt::Display for BackendError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub trait Backend {
    /// Runs an engine command.
    fn run(&mut self, command: &str, params: Value) -> Result<Value, BackendError>;
    /// Waits until the jobs are finished (or the timeout) and returns them as JSON.
    fn wait_jobs(&mut self, ids: &[u64], timeout: Duration, progress: &mut dyn FnMut(usize, usize)) -> Result<Value, BackendError>;
    /// Waits for a background task and returns its result.
    fn wait_task(&mut self, id: u64, timeout: Duration) -> Result<Value, BackendError>;
    /// A preview of a library image: JPEG bytes no larger than `max_side`, and the file's path.
    fn preview(&mut self, id: i64, max_side: u32) -> Result<(Vec<u8>, String), BackendError>;
    /// Window-only requests (show an image, switch page); headless sessions refuse them.
    fn ui(&mut self, method: &str, params: Value) -> Result<Value, BackendError>;
    /// "the running app" or "a headless session", for tool descriptions.
    fn describe(&self) -> &'static str;
}

/// Pulls the task id out of a command answer like `{"task": 7}`.
pub fn task_of(answer: &Value) -> Option<u64> {
    answer.get("task").and_then(Value::as_u64)
}

/// The engine session inside this process.
pub struct HeadlessBackend {
    pub session: Session,
}

impl HeadlessBackend {
    pub fn new(session: Session) -> Self {
        Self { session }
    }
}

fn engine_error(error: superimage_engine::CommandError) -> BackendError {
    BackendError::new(error.code(), error.to_string())
}

fn preview_from(library: &Library, id: i64, max_side: u32) -> Result<(Vec<u8>, String), BackendError> {
    let image = library
        .get(ImageId(id))
        .map_err(|error| BackendError::new("FAILED", error.to_string()))?
        .ok_or_else(|| BackendError::new("NOT_FOUND", format!("There is no library image #{id}.")))?;
    let path = library.file_path(&image).to_string_lossy().into_owned();
    if image.is_video() {
        let still = library.thumbnail_rgba(&image).map_err(|error| BackendError::new("FAILED", error.to_string()))?;
        let png = superimage_library::encode_png(&still).map_err(|error| BackendError::new("FAILED", error.to_string()))?;
        let jpeg = superimage_library::downscale_jpeg(&png, max_side, 80).map_err(|error| BackendError::new("FAILED", error.to_string()))?;
        return Ok((jpeg, path));
    }
    let bytes = library.read_file(ImageId(id)).map_err(|error| BackendError::new("FAILED", error.to_string()))?;
    let jpeg = superimage_library::downscale_jpeg(&bytes, max_side, 80).map_err(|error| BackendError::new("FAILED", error.to_string()))?;
    Ok((jpeg, path))
}

impl Backend for HeadlessBackend {
    fn run(&mut self, command: &str, params: Value) -> Result<Value, BackendError> {
        self.session.pump();
        self.session.request(command, &params).map_err(engine_error)
    }

    fn wait_jobs(&mut self, ids: &[u64], timeout: Duration, progress: &mut dyn FnMut(usize, usize)) -> Result<Value, BackendError> {
        let ids: Vec<JobId> = ids.iter().map(|id| JobId(*id)).collect();
        let start = Instant::now();
        loop {
            self.session.pump();
            let jobs: Vec<_> = ids.iter().filter_map(|id| self.session.job(*id)).collect();
            let done = jobs.iter().filter(|job| job.state.is_settled()).count();
            progress(done, ids.len());
            if done == jobs.len() || start.elapsed() >= timeout {
                return Ok(serde_json::to_value(jobs).unwrap_or_default());
            }
            std::thread::sleep(Duration::from_millis(400));
        }
    }

    fn wait_task(&mut self, id: u64, timeout: Duration) -> Result<Value, BackendError> {
        match self.session.wait_task(TaskId(id), timeout) {
            Some(Ok(value)) => Ok(value),
            Some(Err(error)) => Err(BackendError::new("FAILED", error)),
            None => Err(BackendError::new("TIMEOUT", "The task did not finish in time; it keeps running.")),
        }
    }

    fn preview(&mut self, id: i64, max_side: u32) -> Result<(Vec<u8>, String), BackendError> {
        preview_from(self.session.library(), id, max_side)
    }

    fn ui(&mut self, _method: &str, _params: Value) -> Result<Value, BackendError> {
        Err(BackendError::new("NO_WINDOW", "SuperImage Studio is not running, so nothing can be shown in its window. Start the app and try again."))
    }

    fn describe(&self) -> &'static str {
        "a headless session (the app is not running)"
    }
}

/// The running app, over its control channel.
pub struct BridgeBackend {
    client: ControlClient,
    library: Arc<Library>,
}

impl BridgeBackend {
    /// Connects to the app, and opens its library for reading previews.
    pub fn connect(data_dir: &std::path::Path, library: Arc<Library>) -> Result<Self, ControlError> {
        Ok(Self { client: ControlClient::connect(data_dir)?, library })
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, BackendError> {
        self.client.call(method, params).map_err(|error| match error {
            ControlError::Failed { code, message } => BackendError::new(&code, message),
            other => BackendError::new("APP", other.to_string()),
        })
    }
}

impl Backend for BridgeBackend {
    fn run(&mut self, command: &str, params: Value) -> Result<Value, BackendError> {
        self.call("command.run", json!({ "id": command, "params": params }))
    }

    fn wait_jobs(&mut self, ids: &[u64], timeout: Duration, progress: &mut dyn FnMut(usize, usize)) -> Result<Value, BackendError> {
        let start = Instant::now();
        loop {
            let jobs = self.call("jobs.get", json!({ "ids": ids }))?;
            let list = jobs.as_array().cloned().unwrap_or_default();
            let finished =
                |job: &Value| matches!(job.pointer("/state/state").and_then(Value::as_str), Some("done" | "failed" | "cancelled" | "held"));
            let done = list.iter().filter(|job| finished(job)).count();
            progress(done, ids.len());
            if done == list.len() || start.elapsed() >= timeout {
                return Ok(Value::Array(list));
            }
            std::thread::sleep(Duration::from_millis(1000));
        }
    }

    fn wait_task(&mut self, id: u64, timeout: Duration) -> Result<Value, BackendError> {
        let start = Instant::now();
        loop {
            let task = self.call("task.get", json!({ "id": id }))?;
            match task.get("outcome") {
                Some(Value::Object(outcome)) if outcome.contains_key("Ok") => return Ok(outcome.get("Ok").cloned().unwrap_or(Value::Null)),
                Some(Value::Object(outcome)) if outcome.contains_key("Err") => {
                    return Err(BackendError::new("FAILED", outcome.get("Err").and_then(Value::as_str).unwrap_or("the task failed")));
                }
                _ => {}
            }
            if start.elapsed() >= timeout {
                return Err(BackendError::new("TIMEOUT", "The task did not finish in time; it keeps running in the app."));
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }

    fn preview(&mut self, id: i64, max_side: u32) -> Result<(Vec<u8>, String), BackendError> {
        preview_from(&self.library, id, max_side)
    }

    fn ui(&mut self, method: &str, params: Value) -> Result<Value, BackendError> {
        self.call(method, params)
    }

    fn describe(&self) -> &'static str {
        "the running SuperImage Studio app (results appear in its window)"
    }
}

/// Base64 of bytes, for image content blocks.
pub fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Resolves a path argument inside the allowed read roots, or refuses.
pub fn confined(path: &str, roots: &[PathBuf]) -> Result<PathBuf, BackendError> {
    if roots.is_empty() {
        return Err(BackendError::new(
            "NO_FILE_ACCESS",
            "Reading files is not allowed for this MCP server (start it with --allow-read <folder>). Use a library id or an https URL.",
        ));
    }
    let candidate = std::fs::canonicalize(path).map_err(|_| BackendError::new("NOT_FOUND", format!("{path} does not exist.")))?;
    for root in roots {
        if let Ok(root) = std::fs::canonicalize(root)
            && candidate.starts_with(&root)
            && candidate.is_file()
        {
            return Ok(candidate);
        }
    }
    Err(BackendError::new("OUTSIDE_ROOTS", format!("{path} is outside the folders this server may read.")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_outside_the_read_roots_are_refused() {
        let root = std::env::temp_dir().join(format!("superimage-roots-{}", std::process::id()));
        std::fs::create_dir_all(root.join("inside")).unwrap();
        let file = root.join("inside").join("a.png");
        std::fs::write(&file, b"x").unwrap();
        let roots = vec![root.join("inside")];
        assert!(confined(&file.to_string_lossy(), &roots).is_ok());
        let escape = root.join("inside").join("..").join("inside").join("..").join("other.png");
        std::fs::write(root.join("other.png"), b"y").unwrap();
        assert_eq!(confined(&escape.to_string_lossy(), &roots).unwrap_err().code, "OUTSIDE_ROOTS");
        assert_eq!(confined(&file.to_string_lossy(), &[]).unwrap_err().code, "NO_FILE_ACCESS");
        let _ = std::fs::remove_dir_all(&root);
    }
}
