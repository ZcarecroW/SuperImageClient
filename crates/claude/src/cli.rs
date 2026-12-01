//! [`ClaudeCli`]: the real Claude Code CLI as a [`ClaudeRunner`].

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::invocation::{self, Format};
use crate::output::{self, StreamItem, StreamParser};
use crate::{ClaudeError, ClaudeRequest, ClaudeResponse, ClaudeRunner, StreamEvent, locate, process};

/// The limit for a request without one (`Duration::ZERO`).
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(10 * 60);
/// The limit for `claude --version` and `claude auth status`.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// The most stdout kept for a `--output-format json` answer, in bytes.
const JSON_OUTPUT_MAX: usize = 64 * 1024 * 1024;
/// Scratch folders older than this are left over from a crash and removed.
const STALE_SCRATCH: Duration = Duration::from_secs(24 * 60 * 60);
/// The folder (under the system temp folder) for working directory and scratch files.
const TEMP_FOLDER: &str = "superimage-claude";

/// The real CLI.
pub struct ClaudeCli {
    configured_path: Mutex<Option<PathBuf>>,
}

impl ClaudeCli {
    /// `path`: the configured executable, or `None` to search the PATH and the usual install folders.
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { configured_path: Mutex::new(path) }
    }

    pub fn set_path(&self, path: Option<PathBuf>) {
        if let Ok(mut slot) = self.configured_path.lock() {
            *slot = path;
        }
    }

    /// The executable that will run.
    fn executable(&self) -> Result<PathBuf, ClaudeError> {
        let configured = self.configured_path.lock().ok().and_then(|slot| slot.clone());
        locate::find(configured.as_deref()).ok_or(ClaudeError::NotFound)
    }

    /// One request. `streaming`: stream-json output with events for `on_event` (always the case
    /// with images, which need stream-json input).
    fn execute(
        &self,
        request: &ClaudeRequest,
        cancel: &AtomicBool,
        streaming: bool,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<ClaudeResponse, ClaudeError> {
        if cancel.load(Ordering::Relaxed) {
            return Err(ClaudeError::Cancelled);
        }
        let exe = self.executable()?;
        let scratch = Scratch::create()?;
        let invocation = invocation::build(request, streaming, invocation::is_batch(&exe), scratch.path())?;
        for (path, bytes) in &invocation.files {
            fs::write(path, bytes).map_err(|error| ClaudeError::Io(format!("could not write {}: {error}", path.display())))?;
        }
        log::debug!("Running {} {}", exe.display(), invocation.loggable_args());

        let mut cmd = process::command(&exe);
        cmd.args(&invocation.args).current_dir(neutral_dir()?);
        let timeout = if request.timeout.is_zero() { DEFAULT_TIMEOUT } else { request.timeout };
        let mut parser = StreamParser::new();
        let mut result = None;
        let mut json_stdout = String::new();
        let mut too_much = false;
        let format = invocation.format;
        let outcome = process::run(cmd, invocation.stdin, timeout, cancel, &mut |line| match format {
            Format::Json => {
                if json_stdout.len() + line.len() < JSON_OUTPUT_MAX {
                    json_stdout.push_str(line);
                    json_stdout.push('\n');
                } else {
                    too_much = true;
                }
            }
            Format::StreamJson => match parser.line(line) {
                StreamItem::Events(events) => events.into_iter().for_each(&mut *on_event),
                StreamItem::Result(value) => result = Some(value),
                StreamItem::Other => {}
            },
        })?;
        if format == Format::Json {
            if too_much {
                return Err(ClaudeError::BadOutput(format!("the answer is larger than {} MB", JSON_OUTPUT_MAX / (1024 * 1024))));
            }
            result = output::find_result(&json_stdout);
        }
        let Some(result) = result else {
            return Err(output::failure_without_result(outcome.code, &outcome.stderr, outcome.stdout_was_empty));
        };
        let response = output::parse_result(&result)?;
        log::info!(
            "Claude answered: model {}, {} input + {} output tokens, ${:.5}, {} ms",
            response.model,
            response.input_tokens,
            response.output_tokens,
            response.cost_usd,
            response.duration_ms
        );
        Ok(response)
    }

    /// `claude <args>` with a short limit; stdout, stderr and the exit code.
    fn ask(exe: &Path, args: &[&str]) -> Result<(String, String, Option<i32>), ClaudeError> {
        let mut cmd = process::command(exe);
        cmd.args(args).current_dir(neutral_dir()?);
        let mut stdout = String::new();
        let outcome = process::run(cmd, Vec::new(), CHECK_TIMEOUT, &AtomicBool::new(false), &mut |line| {
            if stdout.len() < 64 * 1024 {
                stdout.push_str(line);
                stdout.push('\n');
            }
        })?;
        Ok((stdout, outcome.stderr, outcome.code))
    }
}

impl ClaudeRunner for ClaudeCli {
    fn check(&self) -> Result<(PathBuf, String), ClaudeError> {
        let exe = self.executable()?;
        let (stdout, stderr, code) = Self::ask(&exe, &["--version"])?;
        let version = match (code, locate::parse_version(&stdout)) {
            (Some(0), Some(version)) => version,
            _ => {
                let why = output::shorten(if stderr.trim().is_empty() { &stdout } else { &stderr }, output::ERROR_CHARS);
                let why = if why.is_empty() { format!("exit code {code:?}") } else { why };
                return Err(ClaudeError::Failed(format!("{} --version did not work: {why}", exe.display())));
            }
        };
        // Exit code 1 when signed out, with the JSON still on stdout.
        let (stdout, _, _) = Self::ask(&exe, &["auth", "status"])?;
        match locate::parse_auth_status(&stdout) {
            Some(status) if !status.logged_in => {
                let method = if status.method.is_empty() { "none".to_owned() } else { status.method };
                return Err(ClaudeError::NotLoggedIn(format!("`claude auth status` reports no sign-in, method \"{method}\"")));
            }
            Some(_) => {}
            None => log::warn!("`claude auth status` gave no readable answer; assuming Claude Code {version} is signed in"),
        }
        Ok((exe, version))
    }

    fn run(&self, request: &ClaudeRequest, cancel: &AtomicBool) -> Result<ClaudeResponse, ClaudeError> {
        self.execute(request, cancel, false, &mut |_| {})
    }

    fn run_streaming(
        &self,
        request: &ClaudeRequest,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<ClaudeResponse, ClaudeError> {
        self.execute(request, cancel, true, on_event)
    }
}

/// The working directory of every call: an empty folder of our own, so no project's CLAUDE.md or
/// settings are picked up, and always the same one, so Claude Code does not record a new
/// "project" per call.
fn neutral_dir() -> Result<PathBuf, ClaudeError> {
    let dir = std::env::temp_dir().join(TEMP_FOLDER).join("cwd");
    fs::create_dir_all(&dir).map_err(|error| ClaudeError::Io(format!("could not create the working folder {}: {error}", dir.display())))?;
    Ok(dir)
}

/// A folder for one run's files (system prompt, MCP config), removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn create() -> Result<Self, ClaudeError> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let base = std::env::temp_dir().join(TEMP_FOLDER).join("runs");
        fs::create_dir_all(&base).map_err(|error| ClaudeError::Io(format!("could not create {}: {error}", base.display())))?;
        remove_stale(&base);
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|since| since.as_millis()).unwrap_or_default();
        let dir = base.join(format!("{}-{stamp}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        fs::create_dir(&dir).map_err(|error| ClaudeError::Io(format!("could not create {}: {error}", dir.display())))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Removes run folders a crash left behind.
fn remove_stale(base: &Path) {
    let Ok(entries) = fs::read_dir(base) else { return };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .ok()
            .and_then(|modified| modified.elapsed().ok())
            .is_some_and(|age| age > STALE_SCRATCH);
        if old {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}
