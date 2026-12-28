---
name: claude-cli-headless
description: Use the Claude Code CLI (`claude -p`) as a subprocess from another program, e.g. a Rust desktop app that shells out to Claude for prompt writing or image critique, or runs a Claude agent against its own MCP server. Use when building or debugging such an integration. Contains the verified flag set for cheap isolated one-shot calls, the JSON and stream-json output formats, --json-schema structured output, image input over stream-json, multi-turn options (one process, --session-id/--resume), how to detect not-logged-in, auth, unknown-model, budget, max-turns and CLI usage errors (fields and exit codes), --effort, --fallback-model, --max-budget-usd, --max-turns, MCP agent runs (--mcp-config, --allowedTools, --permission-mode dontAsk), Windows spawning (.exe vs npm .cmd shim, no console window, process-tree kill), UTF-8, and a compiled Rust module (std + serde_json) with timeout and error classification.
---

# Claude Code CLI as a headless subprocess

Verified on 2026-12-01: Windows 11, Claude Code **2.1.332** (native install, `C:\Users\<user>\.local\bin\claude.exe`),
signed in with a claude.ai subscription (`authMethod: "claude.ai"`), Rust 1.100.1 (edition 2024), serde_json 1.0.154.
All test calls used `--model haiku` (resolves to `claude-haiku-5-5`).

## 1. The one-shot recipe

```bash
echo "<user prompt>" | claude -p \
  --output-format json --model haiku --no-session-persistence \
  --tools "" --setting-sources "" --strict-mcp-config --disable-slash-commands \
  --system-prompt "You write prompts for an image generator. Answer only through the JSON schema." \
  --json-schema '{"type":"object","properties":{"prompt":{"type":"string"}},"required":["prompt"],"additionalProperties":false}'
```
The prompt goes on **stdin**: no quoting problems, no command-line length limit. stdout is exactly one JSON object.

| Flag | Why |
|---|---|
| `-p` | non-interactive (print) mode; skips the workspace trust dialog, so only run in directories you trust |
| `--output-format json` | one result object (`stream-json` = one event per line) |
| `--model haiku\|sonnet\|opus\|fable` | alias for the latest model of that family, or a full model id |
| `--no-session-persistence` | no transcript on disk (the call can't be resumed) |
| `--tools ""` | no built-in tools (Bash, Read, Edit…): smaller prompt, nothing can touch the disk |
| `--setting-sources ""` | ignore user/project/local settings (hooks, permissions, env) |
| `--strict-mcp-config` | ignore all configured MCP servers and the claude.ai connectors (only `--mcp-config` ones load) |
| `--disable-slash-commands` | no skills/commands in the prompt |
| `--system-prompt` / `--system-prompt-file <path>` | replaces Claude Code's default system prompt (the default one adds cwd, git and environment info). `--system-prompt-file` is not listed in `--help` but works (verified) |
| `--json-schema '<schema>'` | structured output, returned in `structured_output` |

Cost: with the full isolation set a structured haiku call created **1,334 cache tokens** and cost **$0.00032**
in 1.1 s (`duration_ms`). Earlier measurement on this machine: without `--strict-mcp-config --disable-slash-commands`
a call created ~68k cache tokens, with them ~1.6k. The user's MCP servers, connectors and skills otherwise all
load into every call.

Do **not** use `--bare` with a subscription login: in bare mode "Anthropic auth is strictly ANTHROPIC_API_KEY or
apiKeyHelper (OAuth and keychain are never read)".

## 2. The result object (`--output-format json`)

Success (structured call, trimmed):
```json
{"type":"result","subtype":"success","is_error":false,"api_error_status":null,
 "terminal_reason":"completed","stop_reason":"tool_use","num_turns":2,
 "result":"{\"title\":\"Red Fox Standing Alone in a Snowy Winter Landscape\",\"tags\":[\"red fox\",\"snow\",\"winter wildlife\"]}",
 "structured_output":{"title":"Red Fox Standing Alone in a Snowy Winter Landscape","tags":["red fox","snow","winter wildlife"]},
 "total_cost_usd":0.0003235,"duration_ms":1116,"duration_api_ms":962,"ttft_ms":1073,
 "session_id":"…uuid…","uuid":"…","permission_denials":[],
 "usage":{"input_tokens":2,"cache_creation_input_tokens":1334,"cache_read_input_tokens":0,"output_tokens":113,…},
 "modelUsage":{"claude-haiku-5-5":{"inputTokens":2,"outputTokens":113,"costUSD":0.0003235,"contextWindow":1000000,
                                   "maxOutputTokens":128000,"costBasis":"list",…}},
 "credential_expires_at":"2026-12-26T00:23:11.560Z"}
```
- Structured output runs through an internal tool: `num_turns` 2, `stop_reason` `"tool_use"`. `result` is the JSON as text.
- `total_cost_usd` is computed at list price even on a subscription (`costBasis: "list"`).
- `modelUsage` keys show which model actually ran (useful with `--fallback-model`).

## 3. Detecting errors (exit code + fields)

| Case (all verified unless marked) | exit | stdout | `is_error` | `subtype` | `terminal_reason` | `api_error_status` | message |
|---|---|---|---|---|---|---|---|
| success | 0 | JSON | false | `success` | `completed` | null | `result` |
| **not logged in** (no credentials) | 1 | JSON | true | **`success`** | `api_error` | **null** | `result`: `"Not logged in · Please run /login"` |
| invalid API key (`ANTHROPIC_API_KEY` wrong) | 1 | JSON | true | `success` | `api_error` | **401** | `result`: `"Invalid API key · Fix external API key"` |
| unknown/unavailable model | 1 | JSON | true | `success` | `api_error` | **404** | `result`: `"There's an issue with the selected model (…)…"`; stderr: `[claude-code:unrecognized_model] {…}` |
| `--max-budget-usd` exceeded | 1 | JSON | true | `error_max_budget_usd` | `budget_exhausted` | – | `errors: ["Reached maximum budget ($0.00001)"]` (no `result` key) |
| `--max-turns` reached | 1 | JSON | true | `error_max_turns` | `max_turns` | – | `errors: ["Reached maximum number of turns (2)"]` |
| invalid `--json-schema` JSON | 1 | **empty** | – | – | – | – | stderr `Error: --json-schema is not valid JSON: …` |
| `--session-id` already used | 1 | empty | – | – | – | – | stderr `Error: Session ID <uuid> is already in use.` |
| `--resume` unknown / non-persisted id | 1 | empty | – | – | – | – | stderr `No conversation found with session ID: <uuid>` |
| empty stdin and no prompt arg | 1 | empty | – | – | – | – | stderr `Error: Input must be provided either through stdin or as a prompt argument when using --print` |
| rate limit / overload (**not verified**: can't trigger safely) | 1 (expected) | JSON | true | `success` (expected) | `api_error` (expected) | 429 / 529 (expected) | `result` text |

Rules that follow:
1. **Check `is_error` first, not `subtype`.** API and auth failures come back as `subtype: "success"`.
2. If the exit code is non-zero **and** stdout doesn't parse as a `type: "result"` object, it's a CLI usage error: show stderr.
3. Map `api_error_status` 401/403 to auth, 429 to rate limit, null plus `result` starting with `"Not logged in"` to login needed.
4. `error_*` subtypes have no `result`; join the `errors` array.

**Login preflight** (cheap, no model call): `claude auth status` (JSON by default, `--json`/`--text`):
```json
{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","subscriptionType":"max",
 "loginExpiresAt":"2026-12-26T00:23:11.560Z","configDirectory":"C:\\Users\\<user>\\.claude", "...":"…"}
```
Logged out: `{"loggedIn":false,"authMethod":"none",…}` and **exit code 1**. Login: `claude auth login` (interactive,
let the user run it) or `claude setup-token` (long-lived token, subscription). `CLAUDE_CONFIG_DIR` selects another
config/credential directory (an empty one = logged out, which is how the not-logged-in rows were produced).

**Usage limits:** with `--output-format stream-json --verbose` the CLI emits rate-limit events, observed:
```json
{"type":"rate_limit_event","rate_limit_info":{"status":"allowed","resetsAt":1796092800,"rateLimitType":"five_hour",
 "overageStatus":"rejected","overageDisabledReason":"org_level_disabled","isUsingOverage":false,
 "unifiedWindows":{"five_hour":{"utilization":0.28,"resetsAt":1796092800,"status":"allowed"},
                   "seven_day":{"utilization":0.36,"resetsAt":1796544000,"status":"allowed"}}}}
```
Only `status: "allowed"` was observed. Treat any other status as "limit near/hit" and show `resetsAt` (Unix seconds).

## 4. Knobs (verified accepted on 2.1.332)

- `--effort low|medium|high|xhigh|max`: accepted with haiku. Use `low` for prompt writing.
- `--fallback-model sonnet` (comma-separated list, in order): used "when the main model is busy or unavailable".
  Accepted. Fallback was not triggered in tests.
- `--max-budget-usd <usd>`: **works with a claude.ai subscription login** (`subtype: error_max_budget_usd`). It is
  checked after a model response, so it can overshoot: with a budget of $0.00001 the call still spent $0.0017 and
  took 14 s to finish the turn. It's a guard against runaway agent loops, not a precise cap.
- `--max-turns <n>`: **not listed in `--help` but works** (`error_max_turns`). Bound agent runs with it.
- `--append-system-prompt`, `--exclude-dynamic-system-prompt-sections`, `--settings <file-or-json>`, `--add-dir`,
  `--permission-prompts host|none`, `--include-partial-messages` (token streaming with stream-json) exist per
  `--help`. Not exercised here.
- Model aliases: `fable`, `opus`, `sonnet`, `haiku`, or a full id (`claude-haiku-5-5`…).

## 5. Images (stream-json input)

```bash
claude -p --input-format stream-json --output-format stream-json --verbose \
  --model haiku --no-session-persistence --tools "" --setting-sources "" --strict-mcp-config \
  --disable-slash-commands --system-prompt "You critique images." --json-schema '<schema>'  < message.jsonl
```
`message.jsonl` is one line (then close stdin):
```json
{"type":"user","message":{"role":"user","content":[{"type":"image","source":{"type":"base64","media_type":"image/png","data":"iVBORw0KGgo…"}},{"type":"text","text":"Which colours does this image contain?"}]}}
```
- stdout is one JSON event per line: `{"type":"system","subtype":"init",…}`, `system/thinking_tokens`,
  `assistant`, `user` (tool results), `rate_limit_event`, and finally **`{"type":"result",…}`**, the same object
  as in section 2. Take the last line whose `type == "result"`.
- `--json-schema` works together with image input (verified: `{"dominant_colors":["green","yellow/gold"],"layout":"Two solid vertical bands…","score":6}` for a green/yellow test PNG; 4.8 s, $0.00044).
- `--verbose` is required: without it the CLI exits 1 with `Error: When using --print, --output-format=stream-json requires --verbose` (verified).
- Send previews, not originals: base64 inflates by 4/3. (API image limits and downscaling were not re-checked here.)

## 6. Multi-turn

1. **One long-lived process (no disk persistence, verified):** `--input-format stream-json --output-format stream-json --verbose --no-session-persistence`.
   Write one `{"type":"user",…}` line per turn and read stdout until that turn's `result` line, then write the next.
   Two lines ("Remember PELICAN, reply OK" / "What was the code word?") produced two `result` events,
   `"OK"` then `"PELICAN"`, with the same `session_id`. The process exits after stdin is closed. Each turn
   re-emits a `system/init` event.
2. **Separate processes:** omit `--no-session-persistence`. First call: `--session-id <your-uuid-v4>`. Later
   calls: `--resume <uuid>` (`-r`). Verified: the resumed call remembered the code word, even from a **different
   cwd**. Add `--fork-session` to branch into a new id.
   - The transcript is written to `~/.claude/projects/<cwd of the first call, mangled>/<uuid>.jsonl` and shows up in
     the user's own `claude --resume` list.
   - Reusing a `--session-id` fails (`already in use`), and `--resume` of a call made with `--no-session-persistence`
     fails (`No conversation found`), both with exit 1 and an empty stdout.
   - Remove app-created transcripts with `claude purge <dir> -y` (`--dry-run` first). That also drops the dir's entry in `~/.claude.json`.
3. Or keep the conversation in the app and send the relevant history in each one-shot prompt (simplest, stateless).

## 7. Agent run against your own MCP server

```bash
claude -p --output-format json --model sonnet --no-session-persistence --setting-sources "" --disable-slash-commands \
  --tools "" --mcp-config C:/path/superimage-mcp.json --strict-mcp-config \
  --allowedTools "mcp__superimage__*" --permission-mode dontAsk --max-turns 20 --max-budget-usd 1
```
with `superimage-mcp.json` = `{"mcpServers":{"superimage":{"type":"stdio","command":"C:/…/superimage-cli.exe","args":["mcp"]}}}`
(inline JSON also works; see the mcp-stdio-server skill).
- Tools appear as `mcp__<server>__<tool>`. `--allowedTools "mcp__demo__*"` allowed every tool of the server (verified).
  Explicit lists (`"mcp__demo__echo,mcp__demo__make_image"`) also work.
- `--permission-mode dontAsk`: anything not pre-allowed is **denied without a prompt**. The run continues, exit 0, and the
  denial is listed in `permission_denials: [{"tool_name":"Bash","tool_input":{"command":"mkdir …"}}]` (verified).
  **But** with built-in tools enabled, a read-only `Bash(echo hello)` **was allowed** under `dontAsk`
  (Claude Code auto-approves read-only commands). Use **`--tools ""`** to remove built-ins entirely. Then
  only the MCP tools exist (`init.tools == ["mcp__demo__echo","mcp__demo__make_image"]`, verified).
- Without `--tools ""`, MCP tools are deferred behind `ToolSearch` (one extra turn per run).
- `--max-turns` stopped a 3-call task at 2 turns with `error_max_turns` (verified).
- The MCP server is a child of `claude`. Kill the **tree** on timeout (section 8).

## 8. Spawning from Rust on Windows

- `where claude` here → `C:\Users\<user>\.local\bin\claude.exe` (native installer, a ~400 MB single exe).
  npm installs instead put a **`claude.cmd` shim** in `%APPDATA%\npm` that runs `node … %*`.
- `Command::new("claude")` searches PATH for **`claude.exe` only**. A bare name never finds a `.cmd` (verified with
  a fake shim: `NotFound`). Resolve the path yourself (exe first, then cmd) and pass the full path.
- Rust (1.77.2+) runs a `.cmd`/`.bat` path through `cmd.exe` with safe quoting. Verified: `"`, `&`, `%`, `<`, `>`, `|`,
  `^` and an empty arg (`--tools ""`) arrive intact through `%*`. **An argument containing a newline is rejected**:
  `io::ErrorKind::InvalidInput`, "batch file arguments are invalid". So with a shim, pass multi-line text via stdin or
  **`--system-prompt-file`**, and keep `--json-schema` single-line (`serde_json::to_string`, never pretty).
  `claude.exe` has no such restriction.
- GUI app: set `CREATE_NO_WINDOW` (0x08000000) via `CommandExt::creation_flags`, or each call flashes a console.
- Timeouts: read stdout/stderr on threads, poll `try_wait()` until a deadline, then kill the **process tree**:
  `taskkill /PID <pid> /T /F` (use `%SystemRoot%\System32\taskkill.exe`). Verified with the `.cmd` shim: `child.kill()`
  alone killed only `cmd.exe`, and the grandchild kept the stdout pipe open, so the reader blocked **19.2 s**. With
  `taskkill /T` EOF came after **0.17 s**. With real `claude.exe` + an MCP server child: timed out after 4 s,
  returned after 4.46 s, no orphaned server process. For kill-on-crash guarantees use a Job Object with
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (needs `windows-sys`; not shown).
- Write stdin from its own thread and drop it to send EOF. A large prompt plus a full stdout pipe can otherwise deadlock.
- **Environment when nested:** if your process runs inside a Claude Code session (env `CLAUDECODE=1`: e.g. started by its
  Bash tool, or as its MCP server), it inherits that session's `CLAUDE_CODE_*`, `CLAUDE_EFFORT`, `CLAUDE_AGENT_SDK_*`,
  `ANTHROPIC_BASE_URL` (a session gateway) and so on. `CLAUDECODE=1` alone did not block a nested `claude -p`
  (verified). All verification ran with every `CLAUDE*`/`ANTHROPIC*` variable removed (keep `CLAUDE_CONFIG_DIR`);
  the module does that only when `CLAUDECODE` is set.
- Working directory: set `current_dir` explicitly (for example the app's data dir). The default system prompt mentions it,
  and persisted sessions are filed under it.
- **Encoding:** stdin and stdout are UTF-8 regardless of the console code page. Verified round trip: `Grüße aus Köln – 東京 «ok» ✓`.
  Read raw bytes and decode with `String::from_utf8(_lossy)`.

## 9. Compiled Rust module (std + serde_json)

`Cargo.toml`:
```toml
[package]
name = "claude-headless"
version = "0.1.0"
edition = "2024"
rust-version = "1.85"
publish = false

[dependencies]
serde_json = "1"
```

`src/claude_cli.rs` (compiled, `cargo clippy --all-targets` clean, unit test passing, exercised against the real CLI):
```rust
//! Call the Claude Code CLI (`claude -p`) as a subprocess. std + serde_json only.
//! Windows-first: no console window, process-tree kill on timeout, `.exe` or npm `.cmd` shim.

use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Locates the CLI: explicit override, then PATH (`claude.exe` before the npm `claude.cmd` shim),
/// then the native installer's default `~/.local/bin`. GUI apps may not see the shell's PATH.
pub fn find_claude() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("CLAUDE_CLI_PATH") {
        return Some(PathBuf::from(p));
    }
    let names: &[&str] = if cfg!(windows) { &["claude.exe", "claude.cmd"] } else { &["claude"] };
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    let mut fallbacks = vec![PathBuf::from(&home).join(".local").join("bin").join(names[0])];
    if let Some(appdata) = std::env::var_os("APPDATA").filter(|_| cfg!(windows)) {
        fallbacks.push(PathBuf::from(appdata).join("npm").join("claude.cmd"));
    }
    fallbacks.into_iter().find(|p| p.is_file())
}

/// A `Command` for the CLI with no console window and a clean environment.
pub fn claude_command(exe: &Path) -> Command {
    // Rust runs `.cmd`/`.bat` through cmd.exe itself (and rejects args it cannot quote safely).
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    // Started from inside a Claude Code session (its Bash tool, or as its MCP server)? Then don't
    // leak that session's variables (CLAUDECODE, CLAUDE_CODE_*, CLAUDE_EFFORT, its gateway URL...).
    if std::env::var_os("CLAUDECODE").is_some() {
        for (key, _) in std::env::vars_os() {
            let k = key.to_string_lossy().to_ascii_uppercase();
            if (k.starts_with("CLAUDE") && k != "CLAUDE_CONFIG_DIR") || k == "ANTHROPIC_BASE_URL" {
                cmd.env_remove(&key);
            }
        }
    }
    cmd
}

pub struct ProcOutput {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
}

/// Spawns `cmd`, writes `input` to stdin (then closes it), collects stdout/stderr on threads,
/// and kills the whole process tree if `timeout` elapses.
pub fn run_with_timeout(mut cmd: Command, input: Vec<u8>, timeout: Duration) -> io::Result<ProcOutput> {
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn()?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    // Own thread: a big prompt + a full stdout pipe must not deadlock. Dropping stdin sends EOF.
    let writer = thread::spawn(move || {
        let _ = stdin.write_all(&input);
    });
    let out = read_to_end(child.stdout.take().expect("stdout is piped"));
    let err = read_to_end(child.stderr.take().expect("stderr is piped"));
    let deadline = Instant::now() + timeout;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            kill_tree(&mut child);
            break child.wait()?;
        }
        thread::sleep(Duration::from_millis(50));
    };
    let _ = writer.join();
    Ok(ProcOutput {
        code: status.code(),
        stdout: out.join().unwrap_or_default(),
        stderr: err.join().unwrap_or_default(),
        timed_out,
    })
}

fn read_to_end<R: Read + Send + 'static>(mut r: R) -> JoinHandle<Vec<u8>> {
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = r.read_to_end(&mut buf);
        buf
    })
}

/// Kills the child and its descendants (MCP servers it started, node.exe behind a .cmd shim).
/// Without the tree kill a surviving grandchild keeps our stdout pipe open forever.
pub fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        let taskkill = std::env::var_os("SystemRoot")
            .map(|root| PathBuf::from(root).join("System32").join("taskkill.exe"))
            .unwrap_or_else(|| PathBuf::from("taskkill.exe"));
        let _ = Command::new(taskkill)
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
    }
    let _ = child.kill(); // non-Windows (direct child only) and fallback
}

#[derive(Debug)]
pub enum ClaudeError {
    Io(io::Error),
    Timeout,
    /// `claude` could not even start a turn: bad flag, invalid --json-schema JSON,
    /// "Session ID ... is already in use", "No conversation found ...". Message is on stderr.
    Cli { code: Option<i32>, stderr: String },
    NotLoggedIn(String),
    Auth { status: Option<u64>, message: String },
    RateLimited(String),
    BudgetExceeded(String),
    MaxTurns(String),
    Api { status: Option<u64>, subtype: String, message: String },
    NoStructuredOutput(String),
}

impl From<io::Error> for ClaudeError {
    fn from(e: io::Error) -> Self {
        ClaudeError::Io(e)
    }
}

impl std::fmt::Display for ClaudeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClaudeError::Io(e) => write!(f, "could not run claude: {e}"),
            ClaudeError::Timeout => write!(f, "claude timed out (process tree killed)"),
            ClaudeError::Cli { code, stderr } => write!(f, "claude exited with {code:?}: {stderr}"),
            ClaudeError::NotLoggedIn(m) => write!(f, "not logged in, run `claude` and /login: {m}"),
            ClaudeError::Auth { status, message } => write!(f, "authentication failed ({status:?}): {message}"),
            ClaudeError::RateLimited(m) => write!(f, "rate limited: {m}"),
            ClaudeError::BudgetExceeded(m) => write!(f, "budget exceeded: {m}"),
            ClaudeError::MaxTurns(m) => write!(f, "turn limit reached: {m}"),
            ClaudeError::Api { status, subtype, message } => write!(f, "API error {status:?} ({subtype}): {message}"),
            ClaudeError::NoStructuredOutput(m) => write!(f, "no structured_output in result: {m}"),
        }
    }
}

impl std::error::Error for ClaudeError {}

#[derive(Debug)]
pub struct ClaudeReply {
    pub text: String,
    pub structured: Option<Value>,
    pub cost_usd: f64,
    pub session_id: String,
}

#[derive(Clone, Debug)]
pub struct ClaudeCall {
    /// Alias (`haiku`, `sonnet`, `opus`, `fable`) or a full model id.
    pub model: String,
    pub system_prompt: String,
    pub json_schema: Option<Value>,
    /// low | medium | high | xhigh | max
    pub effort: Option<String>,
    pub max_budget_usd: Option<f64>,
    pub timeout: Duration,
    /// e.g. ["--mcp-config", path, "--allowedTools", "mcp__superimage__*", "--permission-mode", "dontAsk"]
    pub extra_args: Vec<String>,
}

impl ClaudeCall {
    pub fn new(model: &str, system_prompt: &str) -> Self {
        Self {
            model: model.into(),
            system_prompt: system_prompt.into(),
            json_schema: None,
            effort: None,
            max_budget_usd: None,
            timeout: Duration::from_secs(180),
            extra_args: Vec::new(),
        }
    }

    fn command(&self, exe: &Path, stream_json: bool) -> Command {
        let mut cmd = claude_command(exe);
        cmd.arg("-p");
        if stream_json {
            cmd.args(["--input-format", "stream-json", "--output-format", "stream-json", "--verbose"]);
        } else {
            cmd.args(["--output-format", "json"]);
        }
        cmd.args(["--model", &self.model, "--no-session-persistence"])
            // No built-in tools, no user/project settings, no MCP servers or skills from config:
            // ~1.3k cache-creation tokens per call instead of tens of thousands.
            .args(["--tools", "", "--setting-sources", "", "--strict-mcp-config", "--disable-slash-commands"])
            .args(["--system-prompt", &self.system_prompt]);
        if let Some(schema) = &self.json_schema {
            cmd.args(["--json-schema", &schema.to_string()]);
        }
        if let Some(effort) = &self.effort {
            cmd.args(["--effort", effort]);
        }
        if let Some(usd) = self.max_budget_usd {
            cmd.args(["--max-budget-usd", &usd.to_string()]);
        }
        cmd.args(&self.extra_args);
        cmd
    }

    /// Plain prompt on stdin, one JSON result object on stdout.
    pub fn ask(&self, exe: &Path, prompt: &str) -> Result<ClaudeReply, ClaudeError> {
        let out = run_with_timeout(self.command(exe, false), prompt.as_bytes().to_vec(), self.timeout)?;
        classify(result_object(&out, false)?, self.json_schema.is_some())
    }

    /// Image + text via stream-json input (one user message line); the last stdout line is the result.
    pub fn ask_with_image(&self, exe: &Path, prompt: &str, media_type: &str, image: &[u8]) -> Result<ClaudeReply, ClaudeError> {
        let message = json!({"type": "user", "message": {"role": "user", "content": [
            {"type": "image", "source": {"type": "base64", "media_type": media_type, "data": base64(image)}},
            {"type": "text", "text": prompt}
        ]}});
        let mut input = serde_json::to_vec(&message).expect("serializable");
        input.push(b'\n');
        let out = run_with_timeout(self.command(exe, true), input, self.timeout)?;
        classify(result_object(&out, true)?, self.json_schema.is_some())
    }
}

/// `claude auth status` prints JSON ({"loggedIn": bool, "authMethod": ...}); exit code 1 when logged out.
pub fn auth_status(exe: &Path) -> Result<Value, ClaudeError> {
    let mut cmd = claude_command(exe);
    cmd.args(["auth", "status", "--json"]);
    let out = run_with_timeout(cmd, Vec::new(), Duration::from_secs(30))?;
    if out.timed_out {
        return Err(ClaudeError::Timeout);
    }
    serde_json::from_slice(&out.stdout).map_err(|_| ClaudeError::Cli {
        code: out.code,
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    })
}

fn result_object(out: &ProcOutput, stream_json: bool) -> Result<Value, ClaudeError> {
    if out.timed_out {
        return Err(ClaudeError::Timeout);
    }
    let text = String::from_utf8_lossy(&out.stdout); // the CLI writes UTF-8 regardless of console code page
    let result = if stream_json {
        text.lines().rev().filter_map(|l| serde_json::from_str::<Value>(l).ok()).find(|v| v["type"] == "result")
    } else {
        serde_json::from_str::<Value>(text.trim()).ok().filter(|v| v["type"] == "result")
    };
    result.ok_or_else(|| ClaudeError::Cli {
        code: out.code,
        stderr: String::from_utf8_lossy(&out.stderr).trim().to_string(),
    })
}

fn classify(r: Value, want_structured: bool) -> Result<ClaudeReply, ClaudeError> {
    let subtype = r["subtype"].as_str().unwrap_or_default().to_string();
    let status = r["api_error_status"].as_u64();
    let message = match (r["result"].as_str(), r["errors"].as_array()) {
        (Some(text), _) => text.to_string(),
        (None, Some(errors)) => errors.iter().filter_map(Value::as_str).collect::<Vec<_>>().join("; "),
        _ => String::new(),
    };
    match subtype.as_str() {
        "error_max_budget_usd" => return Err(ClaudeError::BudgetExceeded(message)),
        "error_max_turns" => return Err(ClaudeError::MaxTurns(message)),
        _ => {}
    }
    // Note: auth/API failures arrive as subtype "success" with is_error=true.
    if r["is_error"].as_bool() != Some(false) || subtype != "success" {
        return Err(match status {
            Some(401 | 403) => ClaudeError::Auth { status, message },
            Some(429) => ClaudeError::RateLimited(message),
            None if message.starts_with("Not logged in") => ClaudeError::NotLoggedIn(message),
            _ => ClaudeError::Api { status, subtype, message },
        });
    }
    let structured = r.get("structured_output").filter(|v| !v.is_null()).cloned();
    if want_structured && structured.is_none() {
        return Err(ClaudeError::NoStructuredOutput(message));
    }
    Ok(ClaudeReply {
        text: message,
        structured,
        cost_usd: r["total_cost_usd"].as_f64().unwrap_or(0.0),
        session_id: r["session_id"].as_str().unwrap_or_default().to_string(),
    })
}

pub fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
        s.push(T[(n >> 18) as usize & 63] as char);
        s.push(T[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        s.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_recorded_results() {
        let not_logged_in = json!({"type":"result","subtype":"success","is_error":true,"api_error_status":null,
            "terminal_reason":"api_error","result":"Not logged in · Please run /login"});
        assert!(matches!(classify(not_logged_in, false), Err(ClaudeError::NotLoggedIn(_))));
        let bad_key = json!({"type":"result","subtype":"success","is_error":true,"api_error_status":401,
            "result":"Invalid API key · Fix external API key"});
        assert!(matches!(classify(bad_key, false), Err(ClaudeError::Auth { status: Some(401), .. })));
        let budget = json!({"type":"result","subtype":"error_max_budget_usd","is_error":true,
            "errors":["Reached maximum budget ($0.00001)"]});
        assert!(matches!(classify(budget, false), Err(ClaudeError::BudgetExceeded(_))));
        let ok = json!({"type":"result","subtype":"success","is_error":false,"result":"{}",
            "structured_output":{"title":"x"},"total_cost_usd":0.0003,"session_id":"s"});
        let reply = classify(ok, true).unwrap();
        assert_eq!(reply.structured.unwrap()["title"], "x");
    }
}
```

`src/main.rs` (the demo/verification driver: `demo [image.png]`, `timeout [mcp.json]`, `cmdtest <dir>`):
```rust
mod claude_cli;

use claude_cli::{ClaudeCall, auth_status, find_claude, kill_tree, run_with_timeout};
use serde_json::json;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("demo") => demo(args.next()),
        Some("timeout") => timeout_demo(args.next()),
        Some("cmdtest") => cmd_shim_test(PathBuf::from(args.next().expect("work dir"))),
        _ => eprintln!("usage: claude-headless demo [image.png] | timeout [mcp.json] | cmdtest <dir>"),
    }
}

fn demo(image_path: Option<String>) {
    let Some(exe) = find_claude() else {
        eprintln!("claude CLI not found");
        std::process::exit(2);
    };
    println!("claude = {}", exe.display());
    match auth_status(&exe) {
        Ok(s) => println!("auth: loggedIn={} authMethod={}", s["loggedIn"], s["authMethod"]),
        Err(e) => println!("auth status failed: {e:?}"),
    }

    let mut writer = ClaudeCall::new("haiku", "You write prompts for an image generator. Answer only through the JSON schema.");
    writer.json_schema = Some(json!({
        "type": "object",
        "properties": {
            "prompt": {"type": "string"},
            "negative_prompt": {"type": "string"},
            "style_tags": {"type": "array", "items": {"type": "string"}, "maxItems": 5}
        },
        "required": ["prompt", "negative_prompt", "style_tags"],
        "additionalProperties": false
    }));
    writer.effort = Some("low".into());
    writer.max_budget_usd = Some(0.05);
    writer.timeout = Duration::from_secs(120);
    let t = Instant::now();
    match writer.ask(&exe, "A cozy reading nook inside a lighthouse at dusk. Keep this word: Grüße.") {
        Ok(r) => println!(
            "prompt-writer ({:?}, ${:.5}, session {}): {}\n  raw result text: {}",
            t.elapsed(),
            r.cost_usd,
            r.session_id,
            r.structured.unwrap(),
            r.text
        ),
        Err(e) => println!("prompt-writer error: {e}"),
    }

    if let Some(path) = image_path {
        let png = std::fs::read(&path).expect("read image");
        let mut critic = ClaudeCall::new("haiku", "You critique images. Answer only through the JSON schema.");
        critic.json_schema = Some(json!({
            "type": "object",
            "properties": {
                "dominant_colors": {"type": "array", "items": {"type": "string"}},
                "layout": {"type": "string"},
                "score": {"type": "integer", "minimum": 1, "maximum": 10}
            },
            "required": ["dominant_colors", "layout", "score"],
            "additionalProperties": false
        }));
        let t = Instant::now();
        match critic.ask_with_image(&exe, "Which colours does this image contain and how are they arranged?", "image/png", &png) {
            Ok(r) => println!("critic ({:?}, ${:.5}): {}", t.elapsed(), r.cost_usd, r.structured.unwrap()),
            Err(e) => println!("critic error: {e}"),
        }
    }
}

/// Forces a timeout; with an MCP config the CLI also has a child MCP server to clean up.
fn timeout_demo(mcp_config: Option<String>) {
    let exe = find_claude().expect("claude CLI not found");
    let mut call = ClaudeCall::new("haiku", "You write long, detailed essays.");
    call.timeout = Duration::from_secs(4);
    if let Some(cfg) = mcp_config {
        call.extra_args = vec!["--mcp-config".into(), cfg];
    }
    let t = Instant::now();
    let r = call.ask(&exe, "Write a 3000-word essay about lighthouses.");
    println!("timeout demo after {:?}: {}", t.elapsed(), r.err().map(|e| e.to_string()).unwrap_or_default());
    assert!(t.elapsed() < Duration::from_secs(10));
}

/// npm installs give `claude.cmd`; check how Rust spawns, quotes and kills a .cmd shim.
fn cmd_shim_test(dir: PathBuf) {
    std::fs::create_dir_all(&dir).unwrap();
    let shim = dir.join("fakeclaude.cmd");
    // Like an npm shim: forwards %* to another program (python stands in for node.exe).
    std::fs::write(
        &shim,
        "@echo off\r\npython -c \"import sys,json,time,os; print(json.dumps(sys.argv[1:])); sys.stdout.flush(); time.sleep(float(os.environ.get('FAKE_SLEEP','0')))\" %*\r\n",
    )
    .unwrap();

    // 1. Bare name lookup: Rust appends only .exe, so a .cmd on PATH is not found by "fakeclaude".
    let path = format!("{};{}", dir.display(), std::env::var("PATH").unwrap_or_default());
    let bare = Command::new("fakeclaude").env("PATH", &path).output();
    println!("bare name 'fakeclaude': {:?}", bare.map(|o| o.status).map_err(|e| e.kind()));

    // 2. Argument quoting through cmd.exe + %*.
    let tricky = [
        "-p",
        "--tools",
        "",
        "--json-schema",
        r#"{"type":"object","properties":{"a":{"type":"string"}}}"#,
        "--system-prompt",
        r#"Say "hi" & 50% <b> | ^x"#,
    ];
    match Command::new(&shim).args(tricky).output() {
        Ok(o) => {
            let got = String::from_utf8_lossy(&o.stdout).trim().to_string();
            let parsed: Vec<String> = serde_json::from_str(&got).unwrap_or_default();
            println!(".cmd args round-trip identical: {}\n  got: {got}", parsed == tricky);
        }
        Err(e) => println!(".cmd args error: {e:?}"),
    }
    let newline = Command::new(&shim).args(["--system-prompt", "line1\nline2"]).output();
    println!(".cmd arg with newline: {:?}", newline.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).map_err(|e| (e.kind(), e.to_string())));

    // 3. Killing: child.kill() kills only cmd.exe; the grandchild keeps our stdout pipe open.
    for tree in [false, true] {
        let mut child = Command::new(&shim)
            .env("FAKE_SLEEP", "20")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        std::thread::sleep(Duration::from_secs(1));
        let t = Instant::now();
        if tree { kill_tree(&mut child) } else { let _ = child.kill(); }
        let _ = child.wait();
        let mut sink = Vec::new();
        let _ = child.stdout.take().unwrap().read_to_end(&mut sink);
        println!("kill (tree={tree}): stdout EOF after {:?}", t.elapsed());
    }

    // 4. The library path also works with a .cmd: run_with_timeout + tree kill.
    let mut cmd = Command::new(&shim);
    cmd.env("FAKE_SLEEP", "20");
    let t = Instant::now();
    let out = run_with_timeout(cmd, Vec::new(), Duration::from_secs(2)).unwrap();
    println!("run_with_timeout(.cmd, 2s): timed_out={} after {:?}", out.timed_out, t.elapsed());
}
```

Observed output of `claude-headless demo green_yellow.png` and `claude-headless timeout mcp.json`
(run from inside a Claude Code session, so the env scrub path was active):
```text
claude = C:\Users\<user>\.local\bin\claude.exe
auth: loggedIn=true authMethod="claude.ai"
prompt-writer (3.7463016s, $0.00044, session 3abbc825-…): {"negative_prompt":"harsh lighting, daytime, people, text other than \"Grüße\", …","prompt":"A cozy reading nook inside a lighthouse at dusk. …","style_tags":["cozy","warm lighting","interior illustration","dusk","soft focus"]}
critic (4.8211663s, $0.00044): {"dominant_colors":["green","yellow/gold"],"layout":"Two solid vertical bands of equal width. A green rectangle fills the left half and a yellow (gold) rectangle fills the right half, …","score":6}
timeout demo after 4.4575237s: claude timed out (process tree killed)
```
`cmdtest` output (fake npm-style shim):
```text
bare name 'fakeclaude': Err(NotFound)
.cmd args round-trip identical: true
.cmd arg with newline: Err((InvalidInput, "batch file arguments are invalid"))
kill (tree=false): stdout EOF after 19.2366557s
kill (tree=true): stdout EOF after 171.1457ms
run_with_timeout(.cmd, 2s): timed_out=true after 2.2025896s
```

Typical use in the app:
```rust
let exe = claude_cli::find_claude().ok_or("Claude Code CLI not found")?;
let mut call = claude_cli::ClaudeCall::new("sonnet", "You write prompts for an image generator. Answer only through the JSON schema.");
call.json_schema = Some(schema);            // serde_json::Value
call.effort = Some("low".into());
call.timeout = std::time::Duration::from_secs(120);
match call.ask(&exe, &user_text) {
    Ok(reply) => use_prompt(reply.structured.unwrap()),
    Err(claude_cli::ClaudeError::NotLoggedIn(_)) => show_login_hint(),   // "run `claude` and /login"
    Err(e) => show_error(e.to_string()),
}
// critique: call.ask_with_image(&exe, "Critique this render", "image/png", &png_bytes)
```
Run calls on a worker thread (each call blocks for seconds), never on the UI thread.

## 10. Pitfalls

1. Checking `subtype == "success"` alone: auth/login/model errors are `subtype: "success"` with `is_error: true`.
2. Parsing stdout when the exit code is 1: usage errors print nothing on stdout. Show stderr instead.
3. Forgetting the isolation flags: user MCP servers, claude.ai connectors, skills, hooks and settings leak into every
   call (tokens, latency, side effects).
4. Using `--bare` with a subscription login: OAuth is not read, so the call fails.
5. Expecting `--max-budget-usd` to be exact: it's checked after each response.
6. `--resume` with `--no-session-persistence` sessions: impossible. Choose persistence on the first call.
7. Assuming `dontAsk` blocks everything: read-only built-in commands still run. Use `--tools ""`.
8. Spawning a `.cmd` by bare name (NotFound) or with multi-line args (InvalidInput).
9. `child.kill()` without the tree: orphans (node behind a shim, MCP servers) keep pipes open and the app hangs.
10. Reading stdout and stderr sequentially on one thread, or writing a big stdin before reading: pipe deadlock.
11. `--output-format stream-json` without `--verbose` in print mode is rejected (exit 1). For stream-json **input**, write each
    message as one complete line (`serde_json::to_vec` plus a trailing `b'\n'`), shaped like `{"type":"user","message":{"role":"user","content":[…]}}`.
12. Inherited `CLAUDE*` variables when your app itself was started by Claude Code.

## 11. Not verified here

- Exact shape of a 429 rate-limit or 529 overload result, and `rate_limit_info.status` values other than `"allowed"`.
- `--fallback-model` actually switching models (accepted, never triggered).
- `error_during_execution` / structured-output-retry failure subtypes (not triggered).
- Behaviour of an npm-installed `claude.cmd` itself (none installed; a fake shim stood in for it).
- Job Object based cleanup; non-Windows process-group kill (the module's non-Windows path kills only the direct child).

Verified on 2026-12-01 with Claude Code 2.1.332 on Windows 11 (claude.ai subscription login), Rust 1.100.1, serde_json 1.0.154.
Checked again on 2026-12-28 with Claude Code 2.1.358: every option used here is still in `--help`, except `--system-prompt-file` (accepted, not listed).
