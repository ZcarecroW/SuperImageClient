//! Running the CLI as a child process. stdin is written on its own thread, stdout and stderr are
//! read on helper threads, and the calling thread polls for the exit, the timeout and the cancel
//! flag. On timeout or cancel the whole process tree is killed: an MCP server the CLI started, or
//! node.exe behind an npm `.cmd` shim, would otherwise keep the pipes open and hang the run.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStderr, ChildStdout, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::ClaudeError;

/// Windows: start without a console window (each call would flash one from a GUI app).
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// How often the exit, the deadline and the cancel flag are checked.
const POLL: Duration = Duration::from_millis(50);
/// After the exit or a kill, how long the output pipes may stay open before the run ends anyway.
const PIPE_GRACE: Duration = Duration::from_secs(5);
/// The longest stdout line kept, in bytes (a tool result with an image can be large). Longer
/// lines are skipped.
pub const LINE_MAX: usize = 32 * 1024 * 1024;
/// The stderr bytes kept, from the start.
const STDERR_MAX: usize = 64 * 1024;

/// How a finished run ended.
#[derive(Debug)]
pub struct Outcome {
    pub code: Option<i32>,
    pub stderr: String,
    pub stdout_was_empty: bool,
}

/// A `Command` for the CLI: no console window, its own process group on Unix (so the group can be
/// killed), and none of the variables of a Claude Code session this process may run inside.
pub fn command(exe: &Path) -> Command {
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    // Started by Claude Code (its Bash tool, or as its MCP server)? Then its CLAUDE_CODE_*,
    // CLAUDE_EFFORT, session gateway URL … would leak into the nested call.
    if std::env::var_os("CLAUDECODE").is_some() {
        for (key, _) in std::env::vars_os() {
            let upper = key.to_string_lossy().to_ascii_uppercase();
            if (upper.starts_with("CLAUDE") && upper != "CLAUDE_CONFIG_DIR") || upper == "ANTHROPIC_BASE_URL" {
                cmd.env_remove(&key);
            }
        }
    }
    cmd
}

/// Runs `cmd` to its end: writes `input` to stdin and closes it, hands each stdout line to
/// `on_line` (on this thread, as it arrives), and stops at `timeout` ([`ClaudeError::Timeout`])
/// or when `cancel` is set ([`ClaudeError::Cancelled`]), killing the process tree.
pub fn run(mut cmd: Command, input: Vec<u8>, timeout: Duration, cancel: &AtomicBool, on_line: &mut dyn FnMut(&str)) -> Result<Outcome, ClaudeError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(ClaudeError::Cancelled);
    }
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(spawn_error)?;
    let pipes = (child.stdin.take(), child.stdout.take(), child.stderr.take());
    let (Some(mut stdin), Some(stdout), Some(stderr)) = pipes else {
        kill_tree(&mut child);
        return Err(ClaudeError::Io("the CLI started without its input and output pipes".into()));
    };
    let threads = (|| -> io::Result<_> {
        // Own thread: a large prompt and a full stdout pipe must not block each other. Dropping
        // stdin at the end sends EOF, which tells the CLI the message is complete.
        let writer = thread::Builder::new().name("claude-stdin".into()).spawn(move || {
            let _ = stdin.write_all(&input);
        })?;
        Ok((writer, line_reader(stdout)?, capped_reader(stderr)?))
    })();
    let (writer, lines, errors) = match threads {
        Ok(threads) => threads,
        Err(error) => {
            kill_tree(&mut child);
            return Err(ClaudeError::Io(format!("could not start a helper thread: {error}")));
        }
    };

    let deadline = Instant::now().checked_add(timeout);
    let mut stdout_open = true;
    let mut stdout_was_empty = true;
    let mut exited: Option<(ExitStatus, Instant)> = None;
    let status = loop {
        if stdout_open {
            match lines.recv_timeout(POLL) {
                Ok(line) => {
                    stdout_was_empty = false;
                    on_line(&String::from_utf8_lossy(&line));
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => stdout_open = false,
            }
        } else {
            thread::sleep(POLL);
        }
        if cancel.load(Ordering::Relaxed) {
            stop(&mut child, &lines, &errors);
            return Err(ClaudeError::Cancelled);
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            stop(&mut child, &lines, &errors);
            return Err(ClaudeError::Timeout(whole_seconds(timeout)));
        }
        if exited.is_none() {
            match child.try_wait() {
                Ok(Some(status)) => exited = Some((status, Instant::now())),
                Ok(None) => {}
                Err(error) => {
                    stop(&mut child, &lines, &errors);
                    return Err(ClaudeError::Io(format!("lost track of the CLI process: {error}")));
                }
            }
        }
        if let Some((status, at)) = exited {
            if !stdout_open && errors.is_finished() {
                break status;
            }
            if at.elapsed() >= PIPE_GRACE {
                log::warn!("A process started by the Claude CLI kept its output open after the CLI exited; continuing without it");
                kill_orphans(&child);
                break status;
            }
        }
    };
    if writer.is_finished() {
        let _ = writer.join();
    }
    let stderr = if errors.is_finished() { errors.join().unwrap_or_default() } else { Vec::new() };
    Ok(Outcome { code: status.code(), stderr: String::from_utf8_lossy(&stderr).into_owned(), stdout_was_empty })
}

/// Kills the tree and waits (bounded) until the process is gone and its pipes are closed. When
/// they close, nothing the CLI started still holds them.
fn stop(child: &mut Child, lines: &Receiver<Vec<u8>>, errors: &JoinHandle<Vec<u8>>) {
    if matches!(child.try_wait(), Ok(None)) {
        kill_tree(child);
    }
    let until = Instant::now() + PIPE_GRACE;
    while Instant::now() < until && matches!(child.try_wait(), Ok(None)) {
        thread::sleep(POLL);
    }
    while Instant::now() < until {
        if let Err(RecvTimeoutError::Disconnected) = lines.recv_timeout(POLL) {
            break;
        }
    }
    while Instant::now() < until && !errors.is_finished() {
        thread::sleep(POLL);
    }
}

/// Kills the child and everything it started (MCP servers, node.exe behind a `.cmd` shim). Call
/// only while the child has not been reaped, so its id cannot belong to another process.
fn kill_tree(child: &mut Child) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let taskkill = std::env::var_os("SystemRoot")
            .map(|root| std::path::PathBuf::from(root).join("System32").join("taskkill.exe"))
            .unwrap_or_else(|| "taskkill.exe".into());
        let killed = Command::new(taskkill)
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .status();
        if !killed.is_ok_and(|status| status.success()) {
            log::warn!("taskkill could not end the Claude CLI's process tree; ending the CLI alone");
        }
    }
    #[cfg(unix)]
    kill_group(child.id());
    // The direct child, on every platform (and the fallback if the tree kill failed).
    let _ = child.kill();
}

/// After a normal exit: processes left in the CLI's group (Unix) still hold the pipes.
fn kill_orphans(child: &Child) {
    #[cfg(unix)]
    kill_group(child.id());
    #[cfg(not(unix))]
    let _ = child;
}

/// Sends SIGKILL to the process group led by `id` (the child was started with `process_group(0)`).
#[cfg(unix)]
fn kill_group(id: u32) {
    let _ = Command::new("kill").args(["-KILL", "--", &format!("-{id}")]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
}

/// Reads stdout line by line on a helper thread; the lines arrive on the returned channel, which
/// closes at EOF.
fn line_reader(stdout: ChildStdout) -> io::Result<Receiver<Vec<u8>>> {
    let (sender, receiver) = mpsc::channel();
    thread::Builder::new().name("claude-stdout".into()).spawn(move || {
        let mut reader = BufReader::with_capacity(64 * 1024, stdout);
        let mut line = Vec::new();
        loop {
            match read_line_capped(&mut reader, &mut line, LINE_MAX) {
                Ok(Some(false)) => {
                    if sender.send(std::mem::take(&mut line)).is_err() {
                        break;
                    }
                }
                Ok(Some(true)) => log::warn!("Skipped a line of Claude CLI output longer than {LINE_MAX} bytes"),
                Ok(None) | Err(_) => break,
            }
        }
    })?;
    Ok(receiver)
}

/// Reads one line (without its line break) into `line`, keeping at most `max` bytes. `None` at
/// EOF; `Some(true)` when the line was longer than `max` (its start is in `line`).
fn read_line_capped(reader: &mut impl BufRead, line: &mut Vec<u8>, max: usize) -> io::Result<Option<bool>> {
    line.clear();
    let mut too_long = false;
    let mut read_any = false;
    loop {
        let available = match reader.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok(read_any.then_some(too_long));
        }
        read_any = true;
        let newline = available.iter().position(|byte| *byte == b'\n');
        let (part, used) = match newline {
            Some(at) => (available.get(..at).unwrap_or_default(), at + 1),
            None => (available, available.len()),
        };
        let room = max.saturating_sub(line.len());
        too_long |= part.len() > room;
        line.extend_from_slice(part.get(..part.len().min(room)).unwrap_or_default());
        reader.consume(used);
        if newline.is_some() {
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            return Ok(Some(too_long));
        }
    }
}

/// Reads stderr to its end on a helper thread, keeping the first [`STDERR_MAX`] bytes.
fn capped_reader(mut stderr: ChildStderr) -> io::Result<JoinHandle<Vec<u8>>> {
    thread::Builder::new().name("claude-stderr".into()).spawn(move || {
        let mut kept = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            match stderr.read(&mut chunk) {
                Ok(0) => break,
                Ok(read) => {
                    let room = STDERR_MAX.saturating_sub(kept.len());
                    kept.extend_from_slice(chunk.get(..read.min(room)).unwrap_or_default());
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        kept
    })
}

/// A user-readable error for a failed start.
fn spawn_error(error: io::Error) -> ClaudeError {
    match error.kind() {
        io::ErrorKind::NotFound => ClaudeError::NotFound,
        io::ErrorKind::PermissionDenied => ClaudeError::Io("the Claude CLI may not be started (permission denied)".into()),
        // Rust refuses arguments cmd.exe cannot pass on safely (an npm .cmd shim).
        io::ErrorKind::InvalidInput => ClaudeError::Io(format!("an argument cannot be passed to the Claude CLI: {error}")),
        _ => ClaudeError::Io(error.to_string()),
    }
}

/// A duration in whole seconds, rounded up (a 1.5 s limit is reported as 2 s, never 0 s).
pub fn whole_seconds(duration: Duration) -> u64 {
    duration.as_secs() + u64::from(duration.subsec_nanos() > 0)
}
