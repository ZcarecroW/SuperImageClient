//! A fake `claude`: a `.cmd` script on Windows (run through cmd.exe, like an npm shim) or a shell
//! script elsewhere. It answers `--version` and `auth status`, and for a request waits, prints
//! canned stdout and stderr, and exits with a given code. While it waits, a grandchild (`ping` or
//! `sleep`) holds the output pipes, so a run only ends early if the whole process tree is killed.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde_json::json;
use superimage_claude::{ClaudeCli, ClaudeError, ClaudeRequest, ClaudeRunner, StreamEvent};

struct FakeCli {
    dir: PathBuf,
    exe: PathBuf,
}

struct Script<'a> {
    stdout: &'a str,
    stderr: &'a str,
    code: i32,
    /// Seconds to wait before answering.
    wait: u32,
    auth: &'a str,
}

impl Default for Script<'_> {
    fn default() -> Self {
        Self { stdout: "", stderr: "", code: 0, wait: 0, auth: r#"{"loggedIn":true,"authMethod":"claude.ai"}"# }
    }
}

impl FakeCli {
    fn new(name: &str, script: Script) -> Self {
        let dir = std::env::temp_dir().join(format!("superimage-claude-fake-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("stdout.txt"), script.stdout).unwrap();
        std::fs::write(dir.join("stderr.txt"), script.stderr).unwrap();
        std::fs::write(dir.join("auth.json"), script.auth).unwrap();
        let auth_code = i32::from(!script.auth.contains("\"loggedIn\":true"));
        let exe = Self::write_script(&dir, &script, auth_code);
        Self { dir, exe }
    }

    #[cfg(windows)]
    fn write_script(dir: &std::path::Path, script: &Script, auth_code: i32) -> PathBuf {
        let exe = dir.join("claude.cmd");
        // `ping -n N` waits N-1 seconds; it inherits stderr, so it holds that pipe open.
        let body = format!(
            "@echo off\r\n\
             if \"%~1\"==\"--version\" goto version\r\n\
             if \"%~1\"==\"auth\" goto auth\r\n\
             if not \"{wait}\"==\"0\" ping -n {pings} 127.0.0.1 >nul\r\n\
             type \"%~dp0stdout.txt\"\r\n\
             type \"%~dp0stderr.txt\" 1>&2\r\n\
             exit /b {code}\r\n\
             :version\r\n\
             echo 9.9.9 (Claude Code)\r\n\
             exit /b 0\r\n\
             :auth\r\n\
             type \"%~dp0auth.json\"\r\n\
             exit /b {auth_code}\r\n",
            wait = script.wait,
            pings = script.wait + 1,
            code = script.code,
        );
        std::fs::write(&exe, body).unwrap();
        exe
    }

    #[cfg(unix)]
    fn write_script(dir: &std::path::Path, script: &Script, auth_code: i32) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let exe = dir.join("claude");
        let body = format!(
            "#!/bin/sh\n\
             dir=$(dirname \"$0\")\n\
             case \"$1\" in\n\
             --version) echo '9.9.9 (Claude Code)'; exit 0 ;;\n\
             auth) cat \"$dir/auth.json\"; exit {auth_code} ;;\n\
             esac\n\
             if [ {wait} -gt 0 ]; then sleep {wait}; fi\n\
             cat \"$dir/stdout.txt\"\n\
             cat \"$dir/stderr.txt\" >&2\n\
             exit {code}\n",
            wait = script.wait,
            code = script.code,
        );
        std::fs::write(&exe, body).unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        exe
    }

    fn cli(&self) -> ClaudeCli {
        ClaudeCli::new(Some(self.exe.clone()))
    }
}

impl Drop for FakeCli {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn request(timeout: Duration) -> ClaudeRequest {
    ClaudeRequest {
        model: "haiku".into(),
        system: "You answer briefly.\nVery briefly.".into(),
        prompt: "Say hi.".into(),
        timeout,
        ..ClaudeRequest::default()
    }
}

/// How long a killed run may take to return: the kill itself plus slack. A surviving grandchild
/// would hold the pipes for the fake's full wait (30 s), or at least the runner's 5 s grace.
const KILL_SLACK: Duration = Duration::from_millis(4500);

#[test]
fn a_canned_answer_is_read_through_the_cli() {
    let result = json!({"type":"result","subtype":"success","is_error":false,"result":"Hi!","total_cost_usd":0.0002,
        "duration_ms":900,"usage":{"input_tokens":3,"output_tokens":2},"modelUsage":{"claude-haiku-5-5":{"costUSD":0.0002}}});
    let fake = FakeCli::new("answer", Script { stdout: &format!("{result}\n"), ..Script::default() });
    let response = fake.cli().run(&request(Duration::from_secs(30)), &AtomicBool::new(false)).unwrap();
    assert_eq!((response.text.as_str(), response.model.as_str(), response.output_tokens), ("Hi!", "claude-haiku-5-5", 2));
}

#[test]
fn a_streamed_run_reports_events_in_order_then_answers() {
    let lines = [
        json!({"type":"system","subtype":"init","tools":["mcp__superimage__generate"]}),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"Generating."},
            {"type":"tool_use","id":"t1","name":"mcp__superimage__generate","input":{"prompt":"a fox"}}]}}),
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"job 7 queued"}]}}),
        json!({"type":"result","subtype":"success","is_error":false,"result":"Made one fox.","total_cost_usd":0.01}),
    ];
    let stdout: String = lines.iter().map(|line| format!("{line}\n")).collect();
    let fake = FakeCli::new("stream", Script { stdout: &stdout, ..Script::default() });
    let mut events = Vec::new();
    let response = fake.cli().run_streaming(&request(Duration::from_secs(30)), &AtomicBool::new(false), &mut |event| events.push(event)).unwrap();
    assert_eq!(response.text, "Made one fox.");
    assert_eq!(
        events,
        vec![
            StreamEvent::Text { text: "Generating.".into() },
            StreamEvent::ToolCall { name: "mcp__superimage__generate".into(), input: json!({"prompt": "a fox"}) },
            StreamEvent::ToolResult { name: "mcp__superimage__generate".into(), summary: "job 7 queued".into(), is_error: false },
        ]
    );
}

#[test]
fn a_cli_usage_error_reports_its_stderr() {
    let fake = FakeCli::new("usage", Script { stderr: "Error: --json-schema is not valid JSON: Unexpected token\n", code: 1, ..Script::default() });
    match fake.cli().run(&request(Duration::from_secs(30)), &AtomicBool::new(false)) {
        Err(ClaudeError::Failed(message)) => assert_eq!(message, "Error: --json-schema is not valid JSON: Unexpected token"),
        other => panic!("expected Failed, got {other:?}"),
    }
}

#[test]
fn a_timeout_kills_the_whole_process_tree() {
    let fake = FakeCli::new("timeout", Script { stdout: "{}", wait: 30, ..Script::default() });
    let limit = Duration::from_secs(1);
    let started = Instant::now();
    let outcome = fake.cli().run(&request(limit), &AtomicBool::new(false));
    let took = started.elapsed();
    assert!(matches!(outcome, Err(ClaudeError::Timeout(1))), "{outcome:?}");
    assert!(took >= limit && took < limit + KILL_SLACK, "returned after {took:?}");
}

#[test]
fn cancelling_stops_a_streamed_run_quickly() {
    let fake = FakeCli::new("cancel", Script { stdout: "{}", wait: 30, ..Script::default() });
    let cancel = AtomicBool::new(false);
    let started = Instant::now();
    let outcome = std::thread::scope(|scope| {
        scope.spawn(|| {
            std::thread::sleep(Duration::from_millis(400));
            cancel.store(true, Ordering::Relaxed);
        });
        fake.cli().run_streaming(&request(Duration::from_secs(60)), &cancel, &mut |_| {})
    });
    let took = started.elapsed();
    assert!(matches!(outcome, Err(ClaudeError::Cancelled)), "{outcome:?}");
    assert!(took < Duration::from_millis(400) + KILL_SLACK, "returned after {took:?}");
}

#[test]
fn check_reports_the_version_and_a_missing_sign_in() {
    let signed_in = FakeCli::new("check-in", Script::default());
    let (path, version) = signed_in.cli().check().unwrap();
    assert_eq!((path, version.as_str()), (signed_in.exe.clone(), "9.9.9 (Claude Code)"));

    let signed_out = FakeCli::new("check-out", Script { auth: r#"{"loggedIn":false,"authMethod":"none"}"#, ..Script::default() });
    assert!(matches!(signed_out.cli().check(), Err(ClaudeError::NotLoggedIn(detail)) if detail.contains("none")));
}

#[test]
fn the_configured_path_wins_then_the_path_then_the_install_places() {
    use superimage_claude::locate::find_in;
    let root = std::env::temp_dir().join(format!("superimage-claude-locate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let (first, second, home, appdata) = (root.join("first"), root.join("second"), root.join("home"), root.join("appdata"));
    let installed = home.join(".local").join("bin");
    for dir in [&first, &second, &installed, &appdata] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let name = if cfg!(windows) { "claude.exe" } else { "claude" };
    let found = [first.join(name), second.join(name), installed.join(name)];
    for file in &found {
        std::fs::write(file, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let path_var = std::env::join_paths([&first, &second]).unwrap();
    let find = |configured: Option<&std::path::Path>, path: Option<&std::ffi::OsStr>| find_in(configured, path, Some(&home), Some(&appdata));

    assert_eq!(find(Some(&found[1]), Some(&path_var)), Some(found[1].clone()), "a configured file");
    assert_eq!(find(Some(&second), Some(&path_var)), Some(found[1].clone()), "a configured folder");
    assert_eq!(find(Some(&root.join("gone").join(name)), Some(&path_var)), Some(found[0].clone()), "a stale setting falls back to the PATH");
    assert_eq!(find(None, None), Some(found[2].clone()), "outside the PATH: the installer's folder");
    let _ = std::fs::remove_dir_all(&root);
}
