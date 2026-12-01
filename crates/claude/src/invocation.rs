//! The command line and stdin for one request. Pure (no I/O): [`build`] returns the arguments, the
//! bytes for stdin and the files to write first, so it is tested without the CLI.
//!
//! The flag set is the lean one from the `claude-cli-headless` skill: with it a call creates about
//! 1.5k cache tokens instead of ~68k, because the user's settings, hooks, MCP servers, connectors,
//! skills and Claude Code's own system prompt stay out.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::{ClaudeError, ClaudeRequest};

/// A system prompt longer than this (in bytes) goes through `--system-prompt-file`: Windows limits
/// a whole command line to 32,767 characters.
pub const SYSTEM_PROMPT_ARG_MAX: usize = 16_000;
/// The same limit for an npm `.cmd` shim: cmd.exe allows 8,191 characters per command line and
/// rejects arguments with line breaks.
pub const BATCH_SYSTEM_PROMPT_ARG_MAX: usize = 2_000;
/// File names inside the run's scratch folder.
pub const SYSTEM_PROMPT_FILE: &str = "system-prompt.txt";
pub const MCP_CONFIG_FILE: &str = "mcp-config.json";
/// Used when a request has no system prompt: an empty `--system-prompt` would bring back Claude
/// Code's own (large) one.
const FALLBACK_SYSTEM_PROMPT: &str = "You are a helpful assistant inside SuperImage Studio. Answer briefly.";
/// Image types the API accepts.
const IMAGE_TYPES: &[&str] = &["image/jpeg", "image/png", "image/gif", "image/webp"];

/// How the CLI talks to us.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Prompt as plain text on stdin; one JSON result object on stdout.
    Json,
    /// One stream-json user message on stdin (images, then text); one JSON event per stdout line.
    StreamJson,
}

/// Everything needed to start the CLI for one request.
#[derive(Clone, Debug, PartialEq)]
pub struct Invocation {
    pub args: Vec<String>,
    pub stdin: Vec<u8>,
    /// Files to write before starting (system prompt, MCP config); the args refer to them.
    pub files: Vec<(PathBuf, Vec<u8>)>,
    pub format: Format,
}

impl Invocation {
    /// The arguments for a log line: the system prompt is replaced by its length.
    pub fn loggable_args(&self) -> String {
        let mut shown = Vec::with_capacity(self.args.len());
        let mut hide_next = false;
        for arg in &self.args {
            if hide_next {
                shown.push(format!("<{} chars>", arg.chars().count()));
                hide_next = false;
                continue;
            }
            hide_next = arg == "--system-prompt";
            shown.push(if arg.is_empty() || arg.contains(' ') { format!("\"{arg}\"") } else { arg.clone() });
        }
        shown.join(" ")
    }
}

/// True for an npm-style `.cmd`/`.bat` shim, which Rust runs through cmd.exe.
pub fn is_batch(exe: &Path) -> bool {
    exe.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat"))
}

/// The invocation for `request`. `streaming` asks for stream-json even without images (agent
/// progress); `batch` is [`is_batch`] of the executable; `scratch` is the run's own folder for files.
pub fn build(request: &ClaudeRequest, streaming: bool, batch: bool, scratch: &Path) -> Result<Invocation, ClaudeError> {
    let format = if streaming || !request.images.is_empty() { Format::StreamJson } else { Format::Json };
    let mut args: Vec<String> = vec!["-p".into()];
    let mut files = Vec::new();

    let model = request.model.trim();
    if !model.is_empty() {
        check_token("model", model)?;
        args.extend(["--model".into(), model.into()]);
    }
    match format {
        Format::Json => args.extend(["--output-format".into(), "json".into()]),
        // `--verbose` is required with stream-json output in print mode.
        Format::StreamJson => args.extend(["--input-format", "stream-json", "--output-format", "stream-json", "--verbose"].map(String::from)),
    }
    // Isolation: no transcript on disk, no user/project settings or hooks, only MCP servers given
    // here, no skills or slash commands, no built-in tools (Bash, Read, Edit …). With `--tools ""`
    // MCP tools from `--mcp-config` stay available and are loaded directly (not behind ToolSearch).
    args.extend(
        ["--no-session-persistence", "--setting-sources", "", "--strict-mcp-config", "--disable-slash-commands", "--tools", ""].map(String::from),
    );

    let system = if request.system.trim().is_empty() { FALLBACK_SYSTEM_PROMPT } else { request.system.as_str() };
    let arg_max = if batch { BATCH_SYSTEM_PROMPT_ARG_MAX } else { SYSTEM_PROMPT_ARG_MAX };
    if system.len() > arg_max || (batch && system.contains(['\n', '\r'])) {
        let path = scratch.join(SYSTEM_PROMPT_FILE);
        args.extend(["--system-prompt-file".into(), path.to_string_lossy().into_owned()]);
        files.push((path, system.as_bytes().to_vec()));
    } else {
        args.extend(["--system-prompt".into(), system.into()]);
    }

    let effort = request.effort.trim();
    if !effort.is_empty() {
        check_token("effort", effort)?;
        args.extend(["--effort".into(), effort.into()]);
    }
    if let Some(schema) = &request.json_schema {
        if !schema.is_object() {
            return Err(ClaudeError::Failed("the answer schema is not a JSON object".into()));
        }
        // Compact: one line, so it also passes through a .cmd shim.
        args.extend(["--json-schema".into(), schema.to_string()]);
    }

    let agent = request.mcp_config.is_some() || !request.allowed_tools.is_empty();
    if let Some(config) = &request.mcp_config {
        if config.get("mcpServers").and_then(Value::as_object).is_none() {
            return Err(ClaudeError::Failed("the MCP configuration has no \"mcpServers\" object".into()));
        }
        let path = scratch.join(MCP_CONFIG_FILE);
        args.extend(["--mcp-config".into(), path.to_string_lossy().into_owned()]);
        files.push((path, config.to_string().into_bytes()));
    }
    let tools: Vec<&str> = request.allowed_tools.iter().map(|tool| tool.trim()).filter(|tool| !tool.is_empty()).collect();
    if let Some(bad) = tools.iter().find(|tool| tool.starts_with('-') || tool.contains(',') || tool.chars().any(char::is_control)) {
        return Err(ClaudeError::Failed(format!("\"{bad}\" is not a valid tool name")));
    }
    if !tools.is_empty() {
        args.extend(["--allowedTools".into(), tools.join(",")]);
    }
    if agent {
        // Anything not allowed above is refused without asking (nobody could answer a prompt).
        args.extend(["--permission-mode".into(), "dontAsk".into()]);
    }

    let stdin = match format {
        Format::Json => {
            if request.prompt.trim().is_empty() {
                return Err(ClaudeError::Failed("there is nothing to send: the prompt is empty".into()));
            }
            request.prompt.as_bytes().to_vec()
        }
        Format::StreamJson => user_message(request)?,
    };
    Ok(Invocation { args, stdin, files, format })
}

/// The stream-json input: one `user` message line with the images first, then the text.
fn user_message(request: &ClaudeRequest) -> Result<Vec<u8>, ClaudeError> {
    let mut content = Vec::with_capacity(request.images.len() + 1);
    for image in &request.images {
        let media_type = image.media_type.trim().to_ascii_lowercase();
        if !IMAGE_TYPES.contains(&media_type.as_str()) {
            return Err(ClaudeError::Failed(format!("Claude cannot read images of type \"{}\" (use JPEG, PNG, GIF or WebP)", image.media_type)));
        }
        if image.base64.trim().is_empty() {
            return Err(ClaudeError::Failed("an attached image is empty".into()));
        }
        content.push(json!({"type": "image", "source": {"type": "base64", "media_type": media_type, "data": image.base64.trim()}}));
    }
    if !request.prompt.trim().is_empty() {
        content.push(json!({"type": "text", "text": request.prompt}));
    }
    if content.is_empty() {
        return Err(ClaudeError::Failed("there is nothing to send: the prompt is empty".into()));
    }
    let message = json!({"type": "user", "message": {"role": "user", "content": content}});
    let mut line = message.to_string().into_bytes();
    line.push(b'\n');
    Ok(line)
}

/// Model names and effort levels go on the command line: letters, digits and `.-_:[]/@` only, not
/// starting with `-` (it would read as a flag).
fn check_token(what: &str, value: &str) -> Result<(), ClaudeError> {
    let fine = !value.starts_with('-') && value.len() <= 200 && value.chars().all(|c| c.is_ascii_alphanumeric() || ".-_:[]/@".contains(c));
    if fine { Ok(()) } else { Err(ClaudeError::Failed(format!("\"{value}\" is not a valid {what} name"))) }
}
