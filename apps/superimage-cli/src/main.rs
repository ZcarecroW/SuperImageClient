#![forbid(unsafe_code)]

//! `superimage-cli`: SuperImage Studio without a window, for scripts and agents.
//!
//! Results are JSON on stdout (pretty, or one line with `--compact`); errors are `error: …` on
//! stderr. Exit codes: 0 success, 1 the command failed, 2 usage error. `mcp` turns the process
//! into an MCP server on stdio (nothing else may print to stdout then).

use std::io::{IsTerminal, Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use clap::{Args, Parser, Subcommand};
use serde_json::{Map, Value, json};
use superimage_automation::{BridgeBackend, ControlClient, HeadlessBackend, Limits, McpServer};
use superimage_engine::commands as c;
use superimage_engine::{RealOptions, Role, Session, TaskId, real_services};

#[derive(Parser)]
#[command(
    name = "superimage-cli",
    version,
    about = "SuperImage Studio from the command line: generate with Supermachine, run tools, search the library, serve MCP"
)]
struct Cli {
    /// Print JSON on one line.
    #[arg(long, global = true)]
    compact: bool,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the account: plan, credits, gems, and what was spent today.
    Account,
    /// List models.
    Models {
        /// classic, premium or video.
        #[arg(long)]
        kind: Option<String>,
        /// Words in the title or description.
        #[arg(long)]
        text: Option<String>,
        /// Fetch the catalog again first.
        #[arg(long)]
        refresh: bool,
    },
    /// Everything about one model (id, slug or title).
    Model { model: String },
    /// Generate images (or a video) and wait for them.
    Generate(GenerateArgs),
    /// Run an image tool: upscale, removeBackground, faceSwap, instruct, fluxImg2Img.
    Tool {
        tool: String,
        /// Library id (#12), https URL or file path.
        image: String,
        /// The face for faceSwap.
        #[arg(long)]
        second: Option<String>,
        /// Tool settings as key=value (factor=2, instruction="make it sunset", denoise=0.6 …).
        #[arg(long = "set", value_name = "KEY=VALUE")]
        settings: Vec<String>,
        #[arg(long)]
        confirm: bool,
        /// Copy the results into this folder.
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Describe an image as a prompt (0.4 credits).
    Describe { image: String },
    /// Search the local library.
    Search {
        text: Option<String>,
        #[arg(long, default_value_t = 0)]
        min_rating: u8,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Export library images (ids, or the search result of --text) as a ZIP with their settings.
    Export {
        out: PathBuf,
        #[arg(long, value_delimiter = ',')]
        ids: Vec<i64>,
    },
    /// The queue: jobs and their state.
    Queue,
    /// Run any app command by id (see `commands`).
    Run {
        id: String,
        /// Parameters as a JSON object.
        #[arg(long, default_value = "null")]
        params: String,
        /// Wait for the jobs the command queues (a task, such as an import, is always waited for).
        #[arg(long)]
        wait: bool,
        #[arg(long)]
        confirm: bool,
    },
    /// List every command with its parameters.
    Commands {
        #[arg(long)]
        filter: Option<String>,
    },
    /// Store an API key in the system keychain (read from stdin, so it stays out of shell history).
    Key {
        /// Name of the profile to create or update.
        #[arg(long, default_value = "Default")]
        profile: String,
    },
    /// Serve the Model Context Protocol on stdio (for Claude Code and other agents).
    Mcp(McpArgs),
    /// Register the MCP server with Claude Code (`claude mcp add`).
    McpInstall {
        /// local, project or user.
        #[arg(long, default_value = "user")]
        scope: String,
        /// Print the command instead of running it.
        #[arg(long)]
        dry_run: bool,
    },
    /// Send a request to the running app's control channel.
    Send {
        method: String,
        /// JSON parameters, or "-" to read them from stdin.
        #[arg(default_value = "null")]
        params: String,
    },
}

#[derive(Args)]
struct GenerateArgs {
    /// Model id, slug or title.
    #[arg(long)]
    model: String,
    #[arg(long)]
    prompt: String,
    #[arg(long)]
    negative: Option<String>,
    /// WIDTHxHEIGHT, one of the model's sizes.
    #[arg(long)]
    size: Option<String>,
    #[arg(long)]
    count: Option<u32>,
    /// Repeat the request with new seeds.
    #[arg(long)]
    repeats: Option<u32>,
    #[arg(long)]
    seed: Option<u64>,
    #[arg(long)]
    steps: Option<u32>,
    #[arg(long)]
    guidance: Option<f64>,
    /// A LoRA slug.
    #[arg(long)]
    style: Option<String>,
    /// Premium/video model inputs as JSON.
    #[arg(long)]
    inputs: Option<String>,
    /// Go ahead above the confirmation threshold.
    #[arg(long)]
    confirm: bool,
    /// Only print the price.
    #[arg(long)]
    quote: bool,
    /// Queue and return without waiting.
    #[arg(long)]
    no_wait: bool,
    /// Copy the results into this folder.
    #[arg(long)]
    out: Option<PathBuf>,
}

#[derive(Args)]
struct McpArgs {
    /// Use a session in this process even if the app is running.
    #[arg(long, conflicts_with = "bridge")]
    headless: bool,
    /// Drive the running app (the default when it is running).
    #[arg(long)]
    bridge: bool,
    /// Most credits this server may spend.
    #[arg(long)]
    max_credits: Option<f64>,
    /// Most gems this server may spend (0 when --max-credits is set and this is not).
    #[arg(long)]
    max_gems: Option<f64>,
    /// Most images this server may make.
    #[arg(long)]
    max_images: Option<u32>,
    /// Never return images to the model.
    #[arg(long)]
    no_images: bool,
    /// Folders image paths may be read from (repeatable).
    #[arg(long = "allow-read", value_name = "DIR")]
    allow_read: Vec<PathBuf>,
}

#[derive(Debug, thiserror::Error)]
enum CliError {
    #[error("{0}")]
    Setup(String),
    #[error("{0}")]
    Usage(String),
    #[error("{0}")]
    Command(String),
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    // Logs go to stderr, so stdout stays clean JSON (and clean MCP).
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).target(env_logger::Target::Stderr).init();
    let compact = cli.compact;
    match execute(cli.command) {
        Ok(Some(value)) => {
            let text = if compact { serde_json::to_string(&value) } else { serde_json::to_string_pretty(&value) };
            let mut out = std::io::stdout();
            let _ = writeln!(out, "{}", text.unwrap_or_else(|_| "null".into()));
            ExitCode::SUCCESS
        }
        Ok(None) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            match error {
                CliError::Usage(_) => ExitCode::from(2),
                _ => ExitCode::FAILURE,
            }
        }
    }
}

fn cli_exe() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

fn open_session(background: bool) -> Result<Session, CliError> {
    let session = open_any_session(background)?;
    if !session.has_key() {
        return Err(CliError::Setup("No API key. Run `superimage-cli key` (or set SUPERIMAGE_API_KEY), or add one in the app.".into()));
    }
    Ok(session)
}

/// A session with or without a key: each command says itself when it needs one (local ones,
/// such as importing into the library, work without).
fn open_any_session(background: bool) -> Result<Session, CliError> {
    let services = real_services(RealOptions { cli_exe: cli_exe(), background, role: Role::Command }).map_err(CliError::Setup)?;
    let mut session = Session::open(services);
    if session.has_key() && session.catalog_is_stale() {
        let answer = run(&mut session, c::MODELS_REFRESH, Value::Null)?;
        wait_answer(&mut session, &answer, Duration::from_secs(90))?;
    }
    Ok(session)
}

fn run(session: &mut Session, id: &str, params: Value) -> Result<Value, CliError> {
    session.execute(id, &params).map_err(|error| CliError::Command(format!("{error} ({})", error.code())))
}

/// Waits for a task or jobs the answer names; returns the final result.
fn wait_answer(session: &mut Session, answer: &Value, timeout: Duration) -> Result<Value, CliError> {
    if let Some(task) = answer.get("task").and_then(Value::as_u64) {
        return match session.wait_task(TaskId(task), timeout) {
            Some(Ok(value)) => Ok(value),
            Some(Err(error)) => Err(CliError::Command(error)),
            None => Err(CliError::Command("timed out waiting for the task".into())),
        };
    }
    if let Some(ids) = answer.get("jobs").and_then(Value::as_array) {
        let ids: Vec<superimage_core::JobId> = ids.iter().filter_map(Value::as_u64).map(superimage_core::JobId).collect();
        let jobs = session.wait_jobs(&ids, timeout);
        return Ok(serde_json::to_value(jobs).unwrap_or_default());
    }
    Ok(answer.clone())
}

fn execute(command: Command) -> Result<Option<Value>, CliError> {
    match command {
        Command::Account => {
            let mut session = open_session(false)?;
            let answer = run(&mut session, c::ACCOUNT_REFRESH, Value::Null)?;
            wait_answer(&mut session, &answer, Duration::from_secs(30))?;
            Ok(Some(json!({"account": session.account(), "spent": session.spent(), "profile": session.settings().active()})))
        }
        Command::Models { kind, text, refresh } => {
            let mut session = open_session(false)?;
            if refresh {
                let answer = run(&mut session, c::MODELS_REFRESH, Value::Null)?;
                wait_answer(&mut session, &answer, Duration::from_secs(90))?;
            }
            Ok(Some(run(&mut session, c::MODELS_LIST, json!({"kind": kind, "text": text}))?))
        }
        Command::Model { model } => {
            let mut session = open_session(false)?;
            for command in [c::MODELS_LORAS, c::MODELS_CHARACTERS] {
                if let Ok(answer) = session.execute(command, &json!({"model": model})) {
                    let _ = wait_answer(&mut session, &answer, Duration::from_secs(30));
                }
            }
            Ok(Some(run(&mut session, c::MODELS_GET, json!({"model": model}))?))
        }
        Command::Generate(args) => generate(args),
        Command::Tool { tool, image, second, settings, confirm, out } => {
            let mut session = open_session(true)?;
            let mut map = Map::new();
            for pair in settings {
                let (key, value) = pair.split_once('=').ok_or_else(|| CliError::Usage(format!("--set {pair}: expected KEY=VALUE")))?;
                let value = serde_json::from_str(value).unwrap_or_else(|_| Value::from(value));
                map.insert(key.to_owned(), value);
            }
            let answer =
                run(&mut session, c::TOOL_RUN, json!({"tool": tool, "image": image, "secondImage": second, "settings": map, "confirm": confirm}))?;
            let jobs = wait_answer(&mut session, &answer, Duration::from_secs(600))?;
            Ok(Some(report_jobs(&session, &jobs, out.as_deref())?))
        }
        Command::Describe { image } => {
            let mut session = open_session(false)?;
            let answer = run(&mut session, c::TOOL_DESCRIBE, json!({"image": image}))?;
            Ok(Some(wait_answer(&mut session, &answer, Duration::from_secs(90))?))
        }
        Command::Search { text, min_rating, tag, limit } => {
            let mut session = open_library_session()?;
            let sort = if text.is_some() { "relevance" } else { "newest" };
            Ok(Some(run(
                &mut session,
                c::LIBRARY_SEARCH,
                json!({"text": text.unwrap_or_default(), "minRating": min_rating, "tag": tag, "limit": limit, "sort": sort}),
            )?))
        }
        Command::Export { out, ids } => {
            let mut session = open_library_session()?;
            if ids.is_empty() {
                return Err(CliError::Usage("give --ids (see `search` for ids)".into()));
            }
            let answer = run(&mut session, c::LIBRARY_EXPORT_ZIP, json!({"ids": ids, "path": out}))?;
            Ok(Some(wait_answer(&mut session, &answer, Duration::from_secs(600))?))
        }
        Command::Queue => {
            let mut session = open_library_session()?;
            Ok(Some(run(&mut session, c::QUEUE_LIST, Value::Null)?))
        }
        Command::Run { id, params, wait, confirm } => {
            let mut params: Value = serde_json::from_str(&params).map_err(|error| CliError::Usage(format!("--params is not JSON: {error}")))?;
            if params.is_null() {
                params = json!({});
            }
            if confirm && let Some(object) = params.as_object_mut() {
                object.insert("confirm".into(), Value::Bool(true));
            }
            let mut session = open_any_session(wait)?;
            if !session.owns_queue() && changes_queue(&id) {
                return Err(CliError::Command(format!(
                    "SuperImage Studio (or another command) has the queue. Reach the running app with: superimage-cli send command.run \"{{\\\"id\\\":\\\"{id}\\\",\\\"params\\\":{{…}}}}\""
                )));
            }
            let answer = run(&mut session, &id, params)?;
            // A task ends with this process: without waiting nothing would have happened. Jobs stay
            // in the queue.
            if wait || answer.get("task").is_some() {
                Ok(Some(wait_answer(&mut session, &answer, Duration::from_secs(900))?))
            } else {
                Ok(Some(answer))
            }
        }
        Command::Commands { filter } => {
            let services = real_services(RealOptions { cli_exe: None, background: false, role: Role::Command }).map_err(CliError::Setup)?;
            let session = Session::open(services);
            let list = superimage_engine::list(&session);
            let filtered: Vec<Value> = list
                .as_array()
                .into_iter()
                .flatten()
                .filter(|spec| filter.as_ref().is_none_or(|text| spec.to_string().to_lowercase().contains(&text.to_lowercase())))
                .cloned()
                .collect();
            Ok(Some(Value::Array(filtered)))
        }
        Command::Key { profile } => store_key(&profile),
        Command::Mcp(args) => {
            serve_mcp(args)?;
            Ok(None)
        }
        Command::McpInstall { scope, dry_run } => mcp_install(&scope, dry_run),
        Command::Send { method, params } => {
            // "-": the JSON comes from stdin (long parameters, or a key that must stay out of the
            // process list).
            let params = if params == "-" {
                let mut text = String::new();
                std::io::stdin().read_to_string(&mut text).map_err(|error| CliError::Command(error.to_string()))?;
                text
            } else {
                params
            };
            let params: Value = serde_json::from_str(&params).map_err(|error| CliError::Usage(format!("params is not JSON: {error}")))?;
            let dirs = superimage_platform::app_dirs();
            let mut client = ControlClient::connect(&dirs.data).map_err(|error| CliError::Command(error.to_string()))?;
            Ok(Some(client.call(&method, params).map_err(|error| CliError::Command(error.to_string()))?))
        }
    }
}

/// Whether a command changes jobs that are in the queue: only its owner can do that.
fn changes_queue(id: &str) -> bool {
    id.starts_with("queue.") && superimage_engine::find(id).is_some_and(|spec| !spec.query)
}

/// A session for library-only commands: no key needed.
fn open_library_session() -> Result<Session, CliError> {
    let services = real_services(RealOptions { cli_exe: None, background: false, role: Role::Command }).map_err(CliError::Setup)?;
    Ok(Session::open(services))
}

fn generate(args: GenerateArgs) -> Result<Option<Value>, CliError> {
    let mut session = open_session(!args.quote)?;
    let (width, height) = match &args.size {
        Some(size) => {
            let (width, height) =
                superimage_core::grid::parse_size(size).ok_or_else(|| CliError::Usage(format!("--size {size}: expected WIDTHxHEIGHT")))?;
            (Some(width), Some(height))
        }
        None => (None, None),
    };
    let inputs: Option<Value> = match &args.inputs {
        Some(text) => Some(serde_json::from_str(text).map_err(|error| CliError::Usage(format!("--inputs is not JSON: {error}")))?),
        None => None,
    };
    let params = json!({
        "model": args.model, "prompt": args.prompt, "negativePrompt": args.negative, "width": width, "height": height, "count": args.count,
        "repeats": args.repeats, "seed": args.seed, "steps": args.steps, "guidance": args.guidance, "style": args.style, "inputs": inputs, "confirm": args.confirm,
    });
    if args.quote {
        return Ok(Some(run(&mut session, c::GENERATE_QUOTE, params)?));
    }
    let answer = run(&mut session, c::GENERATE_REQUEST, params)?;
    if args.no_wait {
        return Ok(Some(answer));
    }
    let jobs = wait_answer(&mut session, &answer, Duration::from_secs(1800))?;
    Ok(Some(report_jobs(&session, &jobs, args.out.as_deref())?))
}

/// Jobs with their library images (paths), optionally copied into `out`.
fn report_jobs(session: &Session, jobs: &Value, out: Option<&std::path::Path>) -> Result<Value, CliError> {
    let mut files = Vec::new();
    let mut failed = Vec::new();
    for job in jobs.as_array().into_iter().flatten() {
        // On hold (over a limit, a full disk): it did not run, and says why.
        if let Some(error) = job.pointer("/state/error").or_else(|| job.pointer("/state/reason")).and_then(Value::as_str) {
            failed.push(json!({"job": job.get("id"), "error": error}));
        }
        for id in job.pointer("/state/images").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_i64) {
            let Ok(Some(image)) = session.library().get(superimage_core::ImageId(id)) else { continue };
            let path = session.library().file_path(&image);
            let mut entry = json!({"id": id, "path": path, "seed": image.seed, "cost": {"credits": image.cost_credits, "gems": image.cost_gems}});
            if let Some(dir) = out {
                std::fs::create_dir_all(dir).map_err(|error| CliError::Command(format!("couldn't create {}: {error}", dir.display())))?;
                let target = free_name(dir, &path);
                std::fs::copy(&path, &target).map_err(|error| CliError::Command(format!("couldn't copy to {}: {error}", target.display())))?;
                entry["copiedTo"] = json!(target);
            }
            files.push(entry);
        }
    }
    let result = json!({"images": files, "failed": failed});
    if files.is_empty() && !failed.is_empty() {
        return Err(CliError::Command(result.to_string()));
    }
    Ok(result)
}

/// Where `file` goes in `dir`: under its own name, or with a number when that is taken. A file that
/// is there already is not replaced.
fn free_name(dir: &std::path::Path, file: &std::path::Path) -> PathBuf {
    let name = file.file_name().map(PathBuf::from).unwrap_or_default();
    let (stem, extension) = (name.file_stem().unwrap_or_default().to_string_lossy(), name.extension().map(|text| text.to_string_lossy()));
    let numbered = |n: u32| match &extension {
        Some(extension) => dir.join(format!("{stem} ({n}).{extension}")),
        None => dir.join(format!("{stem} ({n})")),
    };
    std::iter::once(dir.join(&name)).chain((2..=9999).map(numbered)).find(|path| !path.exists()).unwrap_or_else(|| dir.join(&name))
}

fn store_key(profile: &str) -> Result<Option<Value>, CliError> {
    let mut key = String::new();
    if std::io::stdin().is_terminal() {
        eprint!("Paste the Supermachine API key and press Enter: ");
    }
    // One line: at a prompt nothing ends the input, so reading to its end would wait for ever.
    std::io::stdin().read_line(&mut key).map_err(|error| CliError::Command(error.to_string()))?;
    let key = key.lines().next().unwrap_or_default().trim().to_owned();
    if key.is_empty() {
        return Err(CliError::Usage("no key on stdin".into()));
    }
    let services = real_services(RealOptions { cli_exe: None, background: false, role: Role::Command }).map_err(CliError::Setup)?;
    let mut session = Session::open(services);
    let existing = session.settings().profiles.iter().find(|candidate| candidate.name == profile).map(|candidate| candidate.id.clone());
    // Supermachine is asked first: a refused key is not stored.
    let check = match existing {
        Some(id) => run(&mut session, c::PROFILE_SET_KEY, json!({"id": id, "key": key, "verify": true}))?,
        None => run(&mut session, c::PROFILE_ADD, json!({"name": profile, "key": key, "verify": true}))?,
    };
    let stored = wait_answer(&mut session, &check, Duration::from_secs(30))?;
    let account = session.account().cloned();
    Ok(Some(json!({"profile": profile, "stored": stored, "keychain": session.services().keys.name(), "account": account})))
}

fn serve_mcp(args: McpArgs) -> Result<(), CliError> {
    let limits = Limits {
        max_credits: args.max_credits,
        max_gems: args.max_gems,
        max_images: args.max_images,
        images: !args.no_images,
        read_roots: args.allow_read,
    };
    let (stdin, stdout) = (std::io::stdin().lock(), std::io::stdout().lock());
    if !args.headless {
        let dirs = superimage_platform::app_dirs();
        let services = real_services(RealOptions { cli_exe: None, background: false, role: Role::Command }).map_err(CliError::Setup)?;
        match BridgeBackend::connect(&dirs.data, Arc::clone(&services.library)) {
            Ok(backend) => {
                log::info!("MCP: driving the running app");
                McpServer::new(backend, limits).serve(stdin, stdout);
                return Ok(());
            }
            Err(error) => log::info!("MCP: {error}; using a headless session"),
        }
    }
    let services = real_services(RealOptions { cli_exe: cli_exe(), background: true, role: Role::Agent }).map_err(CliError::Setup)?;
    let mut session = Session::open(services);
    if session.has_key() && session.catalog_is_stale() {
        let _ = session.execute(c::MODELS_REFRESH, &Value::Null);
    }
    McpServer::new(HeadlessBackend::new(session), limits).serve(stdin, stdout);
    Ok(())
}

fn mcp_install(scope: &str, dry_run: bool) -> Result<Option<Value>, CliError> {
    if !matches!(scope, "local" | "project" | "user") {
        return Err(CliError::Usage("--scope must be local, project or user".into()));
    }
    let exe = cli_exe().ok_or_else(|| CliError::Setup("couldn't find this program's path".into()))?;
    let args = [
        "mcp".to_owned(),
        "add".to_owned(),
        "--scope".to_owned(),
        scope.to_owned(),
        "superimage".to_owned(),
        "--".to_owned(),
        exe.to_string_lossy().into_owned(),
        "mcp".to_owned(),
    ];
    let shown =
        format!("claude {}", args.iter().map(|arg| if arg.contains(' ') { format!("\"{arg}\"") } else { arg.clone() }).collect::<Vec<_>>().join(" "));
    if dry_run {
        return Ok(Some(json!({"command": shown})));
    }
    let claude = superimage_platform::find_on_path("claude", &[])
        .ok_or_else(|| CliError::Setup(format!("Claude Code was not found. Install it, then run: {shown}")))?;
    let output = std::process::Command::new(claude).args(&args).output().map_err(|error| CliError::Command(error.to_string()))?;
    if output.status.success() {
        Ok(Some(json!({"registered": true, "command": shown, "output": String::from_utf8_lossy(&output.stdout).trim()})))
    } else {
        Err(CliError::Command(format!("`{shown}` failed: {}", String::from_utf8_lossy(&output.stderr).trim())))
    }
}
