//! Claude through the local Claude Code CLI (`claude -p`), layer 1 (no UI). See the
//! `claude-cli-headless` skill.
//!
//! - [`ClaudeRunner`]: runs one request (text, optional images, optional JSON schema) and returns
//!   the answer. [`ClaudeCli`] spawns the real CLI; [`MockClaude`] answers from a script (tests).
//! - [`tasks`]: the prompts and output schemas for each app feature, and their parsers. Pure
//!   functions, tested without the CLI.
//! - [`invocation`], [`output`], [`locate`]: how [`ClaudeCli`] builds the command line, reads
//!   the answer and finds the executable. Tested without the real CLI.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod cli;
pub mod invocation;
pub mod locate;
pub mod output;
mod process;
pub mod tasks;

pub use cli::ClaudeCli;

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// An image sent with a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// "image/jpeg", "image/png", "image/webp".
    pub media_type: String,
    /// Base64, no data-URI prefix.
    pub base64: String,
}

/// One call.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClaudeRequest {
    /// A Claude Code model alias (fable, opus, sonnet, haiku) or a full model name.
    pub model: String,
    /// low, medium, high, xhigh, max; empty for the CLI's default.
    pub effort: String,
    /// Replaces Claude Code's system prompt.
    pub system: String,
    /// The user message.
    pub prompt: String,
    pub images: Vec<Attachment>,
    /// When set, the answer must match this JSON schema and arrives in `structured`.
    pub json_schema: Option<Value>,
    pub timeout: Duration,
    /// Agent runs only: MCP servers to give Claude (`{"mcpServers": {...}}`) and the tools it may
    /// use without asking (`mcp__superimage__generate` …). Empty: no tools at all.
    pub mcp_config: Option<Value>,
    pub allowed_tools: Vec<String>,
}

/// The answer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ClaudeResponse {
    pub text: String,
    pub structured: Option<Value>,
    pub cost_usd: f64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub duration_ms: u64,
    pub model: String,
}

/// Something that happened during a streamed (agent) run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum StreamEvent {
    /// Claude wrote text.
    Text { text: String },
    /// Claude called a tool.
    ToolCall { name: String, input: Value },
    /// A tool answered (`summary`: its text, shortened).
    ToolResult { name: String, summary: String, is_error: bool },
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum ClaudeError {
    #[error("The Claude Code CLI was not found. Install it (https://claude.com/claude-code) or set its path in Settings → Claude.")]
    NotFound,
    #[error("Claude Code is not signed in. Run `claude` in a terminal once and sign in. ({0})")]
    NotLoggedIn(String),
    #[error("Claude did not answer within {0} s.")]
    Timeout(u64),
    #[error("Cancelled.")]
    Cancelled,
    #[error("Claude reported an error: {0}")]
    Failed(String),
    #[error("Claude's answer could not be read: {0}")]
    BadOutput(String),
    #[error("Couldn't run the Claude CLI: {0}")]
    Io(String),
}

/// Runs Claude requests. Blocking: call from worker threads.
pub trait ClaudeRunner: Send + Sync {
    /// The CLI's path and version ("2.1.332 (Claude Code)"), or why it is not usable.
    fn check(&self) -> Result<(PathBuf, String), ClaudeError>;
    /// One request; `cancel` is checked while waiting and kills the process when set.
    fn run(&self, request: &ClaudeRequest, cancel: &AtomicBool) -> Result<ClaudeResponse, ClaudeError>;
    /// Like `run`, reporting progress as it happens (agent runs with tools).
    fn run_streaming(
        &self,
        request: &ClaudeRequest,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<ClaudeResponse, ClaudeError>;
}

/// Answers from a script, for tests: each call pops the next queued answer (or fails).
#[derive(Default)]
pub struct MockClaude {
    answers: Mutex<Vec<Result<ClaudeResponse, ClaudeError>>>,
    requests: Mutex<Vec<ClaudeRequest>>,
}

impl MockClaude {
    pub fn push(&self, answer: Result<ClaudeResponse, ClaudeError>) {
        if let Ok(mut answers) = self.answers.lock() {
            answers.push(answer);
        }
    }

    /// Queues a structured answer.
    pub fn push_structured(&self, value: Value) {
        self.push(Ok(ClaudeResponse { text: value.to_string(), structured: Some(value), ..ClaudeResponse::default() }));
    }

    /// The requests received so far.
    pub fn requests(&self) -> Vec<ClaudeRequest> {
        self.requests.lock().map(|requests| requests.clone()).unwrap_or_default()
    }
}

impl ClaudeRunner for MockClaude {
    fn check(&self) -> Result<(PathBuf, String), ClaudeError> {
        Ok((PathBuf::from("claude"), "mock".into()))
    }
    fn run(&self, request: &ClaudeRequest, _cancel: &AtomicBool) -> Result<ClaudeResponse, ClaudeError> {
        if let Ok(mut requests) = self.requests.lock() {
            requests.push(request.clone());
        }
        match self.answers.lock() {
            Ok(mut answers) if !answers.is_empty() => answers.remove(0),
            _ => Err(ClaudeError::Failed("no scripted answer".into())),
        }
    }
    fn run_streaming(
        &self,
        request: &ClaudeRequest,
        cancel: &AtomicBool,
        on_event: &mut dyn FnMut(StreamEvent),
    ) -> Result<ClaudeResponse, ClaudeError> {
        let response = self.run(request, cancel)?;
        on_event(StreamEvent::Text { text: response.text.clone() });
        Ok(response)
    }
}
