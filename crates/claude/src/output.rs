//! Reading what the CLI prints: the final `{"type":"result",…}` object, and in stream-json mode the
//! events before it. Pure functions over text, so they are tested without the CLI.
//!
//! Rules from the `claude-cli-headless` skill: check `is_error` before `subtype` (sign-in and API
//! failures arrive as `subtype: "success"`), `error_*` subtypes carry an `errors` array instead of
//! `result`, and a non-zero exit with nothing on stdout is a usage error whose text is on stderr.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::{ClaudeError, ClaudeResponse, StreamEvent};

/// The longest tool-result summary in a [`StreamEvent::ToolResult`], in characters.
pub const SUMMARY_CHARS: usize = 300;
/// The longest CLI error text passed on in a [`ClaudeError`], in characters.
pub const ERROR_CHARS: usize = 600;
/// The tool the CLI uses internally to return `--json-schema` output. Its call and result are
/// bookkeeping, not progress, so they are not reported as events.
const STRUCTURED_OUTPUT_TOOL: &str = "StructuredOutput";
/// Tool ids remembered per run to name tool results; a runaway agent cannot grow this further.
const MAX_REMEMBERED_TOOLS: usize = 10_000;

/// Turns a `{"type":"result",…}` object into the answer, or into the error it reports.
pub fn parse_result(result: &Value) -> Result<ClaudeResponse, ClaudeError> {
    let subtype = result.get("subtype").and_then(Value::as_str).unwrap_or_default();
    let is_error = result.get("is_error").and_then(Value::as_bool).unwrap_or(false);
    if is_error || subtype.starts_with("error") {
        return Err(error_for(result, subtype));
    }
    let text = result.get("result").and_then(Value::as_str).unwrap_or_default().to_owned();
    let structured = result.get("structured_output").filter(|value| !value.is_null()).cloned();
    let (input_tokens, output_tokens) = tokens(result);
    Ok(ClaudeResponse {
        text,
        structured,
        cost_usd: result.get("total_cost_usd").and_then(Value::as_f64).filter(|cost| cost.is_finite() && *cost >= 0.0).unwrap_or(0.0),
        input_tokens,
        output_tokens,
        duration_ms: result.get("duration_ms").and_then(Value::as_u64).unwrap_or(0),
        model: main_model(result),
    })
}

/// The error a failed result stands for. Sign-in problems become [`ClaudeError::NotLoggedIn`].
fn error_for(result: &Value, subtype: &str) -> ClaudeError {
    let status = result.get("api_error_status").and_then(Value::as_u64);
    let message = match (result.get("result").and_then(Value::as_str), result.get("errors").and_then(Value::as_array)) {
        (Some(text), _) if !text.trim().is_empty() => text.to_owned(),
        (_, Some(errors)) => errors.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "),
        _ => String::new(),
    };
    if matches!(status, Some(401 | 403)) || is_sign_in_problem(&message) {
        let message = if message.trim().is_empty() { format!("HTTP {}", status.unwrap_or_default()) } else { message };
        return ClaudeError::NotLoggedIn(shorten(&message, ERROR_CHARS));
    }
    let mut message = match message.trim() {
        "" if subtype.is_empty() || subtype == "success" => "the run failed without a message".to_owned(),
        "" => format!("the run ended with \"{subtype}\""),
        text => text.to_owned(),
    };
    if let Some(status) = status.filter(|status| !message.contains(&status.to_string())) {
        message.push_str(&format!(" (HTTP {status})"));
    }
    ClaudeError::Failed(shorten(&message, ERROR_CHARS))
}

/// Wording the CLI uses when it has no usable sign-in ("Not logged in · Please run /login",
/// "Invalid API key · Fix external API key", an expired OAuth token).
fn is_sign_in_problem(message: &str) -> bool {
    let lower = message.to_lowercase();
    ["not logged in", "/login", "invalid api key", "oauth token", "authentication_error", "please log in"].iter().any(|needle| lower.contains(needle))
}

/// Input tokens (including cache reads and writes: what the prompt really cost) and output tokens.
fn tokens(result: &Value) -> (u64, u64) {
    let count = |value: Option<&Value>, key: &str| value.and_then(|value| value.get(key)).and_then(Value::as_u64).unwrap_or(0);
    if let Some(usage) = result.get("usage").filter(|usage| usage.is_object()) {
        let input = ["input_tokens", "cache_creation_input_tokens", "cache_read_input_tokens"]
            .iter()
            .fold(0u64, |sum, key| sum.saturating_add(count(Some(usage), key)));
        return (input, count(Some(usage), "output_tokens"));
    }
    // Older CLIs: add up the per-model numbers.
    let models = result.get("modelUsage").and_then(Value::as_object);
    models.map_or((0, 0), |models| {
        models.values().fold((0u64, 0u64), |(input, output), model| {
            let model_input = ["inputTokens", "cacheCreationInputTokens", "cacheReadInputTokens"]
                .iter()
                .fold(0u64, |sum, key| sum.saturating_add(count(Some(model), key)));
            (input.saturating_add(model_input), output.saturating_add(count(Some(model), "outputTokens")))
        })
    })
}

/// The model that did the work: the `modelUsage` key with the highest cost (a run may also use a
/// small model for bookkeeping, or a fallback model).
fn main_model(result: &Value) -> String {
    let Some(models) = result.get("modelUsage").and_then(Value::as_object) else { return String::new() };
    let cost = |usage: &Value| usage.get("costUSD").and_then(Value::as_f64).filter(|cost| cost.is_finite()).unwrap_or(0.0);
    let mut best: Option<(&String, f64)> = None;
    for (name, usage) in models {
        let this = cost(usage);
        if best.is_none_or(|(_, top)| this > top) {
            best = Some((name, this));
        }
    }
    best.map(|(name, _)| name.clone()).unwrap_or_default()
}

/// The `result` object in the CLI's stdout: the last line that is one (stream-json prints one
/// event per line; `--output-format json` prints just the object, possibly after warnings).
pub fn find_result(stdout: &str) -> Option<Value> {
    let is_result = |value: &Value| value.get("type").and_then(Value::as_str) == Some("result");
    stdout
        .lines()
        .rev()
        .map(str::trim)
        .filter(|line| line.starts_with('{'))
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find(is_result)
        .or_else(|| serde_json::from_str::<Value>(stdout.trim()).ok().filter(is_result))
}

/// The error for a run that produced no `result` object.
pub fn failure_without_result(exit_code: Option<i32>, stderr: &str, stdout_was_empty: bool) -> ClaudeError {
    let stderr = shorten(stderr, ERROR_CHARS);
    match exit_code {
        Some(0) if stdout_was_empty => ClaudeError::BadOutput("the CLI exited without printing anything".into()),
        Some(0) => ClaudeError::BadOutput("the CLI finished without a result message".into()),
        _ if !stderr.is_empty() => ClaudeError::Failed(stderr),
        Some(code) => ClaudeError::Failed(format!("the CLI exited with code {code} and printed no explanation")),
        None => ClaudeError::Failed("the CLI was stopped by the system before it answered".into()),
    }
}

/// What one stdout line of a stream-json run held.
#[derive(Clone, Debug, PartialEq)]
pub enum StreamItem {
    /// Progress to report, in order.
    Events(Vec<StreamEvent>),
    /// The final `{"type":"result",…}` object; read it with [`parse_result`].
    Result(Value),
    /// Bookkeeping (`system`, `rate_limit_event`, thinking …), empty messages, or a line that is
    /// not JSON.
    Other,
}

/// Reads stream-json output line by line. Remembers tool names so tool results (which only carry
/// the call's id) can be named.
#[derive(Debug, Default)]
pub struct StreamParser {
    tool_names: HashMap<String, String>,
    hidden_tools: HashSet<String>,
}

impl StreamParser {
    pub fn new() -> Self {
        Self::default()
    }

    /// One line of stdout.
    pub fn line(&mut self, line: &str) -> StreamItem {
        let line = line.trim();
        if !line.starts_with('{') {
            return StreamItem::Other;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else { return StreamItem::Other };
        let events = match value.get("type").and_then(Value::as_str) {
            Some("result") => return StreamItem::Result(value),
            Some("assistant") => self.assistant(&value),
            Some("user") => self.tool_results(&value),
            Some("rate_limit_event") => {
                note_rate_limit(&value);
                Vec::new()
            }
            _ => Vec::new(),
        };
        if events.is_empty() { StreamItem::Other } else { StreamItem::Events(events) }
    }

    /// Text and tool calls of an assistant message.
    fn assistant(&mut self, value: &Value) -> Vec<StreamEvent> {
        let mut events = Vec::new();
        for block in content_blocks(value) {
            match block.get("type").and_then(Value::as_str) {
                Some("text") => {
                    let text = block.get("text").and_then(Value::as_str).unwrap_or_default();
                    if !text.trim().is_empty() {
                        events.push(StreamEvent::Text { text: text.to_owned() });
                    }
                }
                Some("tool_use") => {
                    let name = block.get("name").and_then(Value::as_str).unwrap_or("tool").to_owned();
                    let id = block.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
                    if name == STRUCTURED_OUTPUT_TOOL {
                        if self.has_room() {
                            self.hidden_tools.insert(id);
                        }
                        continue;
                    }
                    if !id.is_empty() && self.has_room() {
                        self.tool_names.insert(id, name.clone());
                    }
                    let input = block.get("input").cloned().unwrap_or(Value::Null);
                    events.push(StreamEvent::ToolCall { name, input });
                }
                _ => {}
            }
        }
        events
    }

    /// Tool results in a user message (the CLI reports them as the user's turn).
    fn tool_results(&mut self, value: &Value) -> Vec<StreamEvent> {
        let mut events = Vec::new();
        for block in content_blocks(value) {
            if block.get("type").and_then(Value::as_str) != Some("tool_result") {
                continue;
            }
            let id = block.get("tool_use_id").and_then(Value::as_str).unwrap_or_default();
            if self.hidden_tools.remove(id) {
                continue;
            }
            let name = self.tool_names.remove(id).unwrap_or_else(|| "tool".to_owned());
            let is_error = block.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            let summary = shorten(&result_text(block.get("content")), SUMMARY_CHARS);
            events.push(StreamEvent::ToolResult { name, summary, is_error });
        }
        events
    }

    /// False when the id memory is full (later tool results are then named "tool").
    fn has_room(&self) -> bool {
        self.tool_names.len() + self.hidden_tools.len() < MAX_REMEMBERED_TOOLS
    }
}

/// `message.content` as blocks (a plain string content has none worth reporting here).
fn content_blocks(value: &Value) -> impl Iterator<Item = &Value> {
    value.get("message").and_then(|message| message.get("content")).and_then(Value::as_array).into_iter().flatten()
}

/// A tool result's content as text: a string, or text blocks joined, images as "[image]".
fn result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| match block.get("type").and_then(Value::as_str) {
                Some("text") => block.get("text").and_then(Value::as_str).map(str::to_owned),
                Some("image") => Some("[image]".to_owned()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" "),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

/// Logs a usage-limit warning; only `"allowed"` has been seen from a healthy account.
fn note_rate_limit(value: &Value) {
    let info = value.get("rate_limit_info");
    let status = info.and_then(|info| info.get("status")).and_then(Value::as_str).unwrap_or("allowed");
    if status != "allowed" {
        let resets = info.and_then(|info| info.get("resetsAt")).and_then(Value::as_u64).unwrap_or(0);
        log::warn!("Claude usage limit status \"{status}\" (resets at Unix time {resets})");
    }
}

/// One line of at most `max` characters: whitespace runs collapsed, an ellipsis when cut.
pub fn shorten(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    let collapsed = text.split_whitespace().enumerate().flat_map(|(index, word)| (index > 0).then_some(' ').into_iter().chain(word.chars()));
    let head: Vec<char> = collapsed.take(max.saturating_add(1)).collect();
    if head.len() <= max {
        return head.into_iter().collect();
    }
    let mut out: String = head.into_iter().take(max - 1).collect();
    out.truncate(out.trim_end().len());
    out.push('…');
    out
}
