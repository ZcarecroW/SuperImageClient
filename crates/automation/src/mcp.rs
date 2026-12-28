//! `superimage-cli mcp`: an MCP server on stdio for Claude Code and other agents.
//!
//! Synchronous, serde_json only, dual-era (MCP 2026-07-28 `server/discover` with per-request
//! `_meta`, and the 2025-11-25 `initialize` handshake), as the `mcp-stdio-server` skill
//! describes. stdout carries only JSON-RPC lines; logs go to stderr.
//!
//! Spending is guarded three ways: the app's own budget settings (in the engine), the agent
//! limits given on the command line (`--max-credits`, `--max-gems`, `--max-images`), and a
//! per-call `max_cost` above the user's confirmation threshold.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::backend::{Backend, BackendError, base64, confined, task_of};

const SERVER_NAME: &str = "superimage";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
const MODERN_VERSIONS: &[&str] = &["2026-07-28"];
const LEGACY_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const META_PROTOCOL_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;
/// Longest wait for a generation before the tool returns the job ids instead.
const DEFAULT_WAIT: Duration = Duration::from_secs(300);
/// Longest wait for a background command started through `run_command` (a sync, a download).
const COMMAND_WAIT: Duration = Duration::from_secs(120);
/// Largest preview side sent back to the model.
const PREVIEW_SIDE: u32 = 768;
/// Most previews returned by one call.
const MAX_PREVIEWS: usize = 4;

/// Commands the generic `run_command` tool refuses (reading is always allowed). Spending goes
/// through the typed tools, which apply the limits. API keys and accounts, Claude's features
/// (they use the user's Claude plan) and watch folders (they spend on their own) stay with the
/// user. Everything else the window can do, agents can do too: local deletions go to the
/// recycle bin, and deletions from the Supermachine gallery are confirmed in the window.
// `queue.pause` too: an agent could not take it back (resuming sends paid jobs).
const BLOCKED_PREFIXES: &[&str] = &["profile.", "claude.", "watch.add", "watch.update", "queue.pause"];

/// Settings an agent may not change through `settings.update`: the spending limits and the
/// confirmation threshold are the user's alone, and so are the accounts, Claude, the watch
/// folders (see [`BLOCKED_PREFIXES`]), the updates and the place of the library.
const USER_ONLY_SETTINGS: &[&str] = &["budget", "profiles", "activeProfile", "claude", "watchFolders", "updates", "library/dir"];

/// Whether a settings patch changes the setting at `path` ("budget", "library/dir"), also by
/// replacing or resetting something it is in.
fn changes(patch: &Value, path: &str) -> bool {
    let mut at = patch;
    for key in path.split('/') {
        match at {
            Value::Object(map) => match map.get(key) {
                Some(next) => at = next,
                None => return false,
            },
            _ => return true,
        }
    }
    true
}

/// Whether `command` with `params` deletes from the Supermachine gallery, which cannot be undone.
fn deletes_in_cloud(command: &str, params: &Value) -> bool {
    matches!(command, "cloud.delete" | "cloud.deleteFolder")
        || (command == "library.delete" && params.get("cloud").and_then(Value::as_bool) == Some(true))
}

/// Whether `run_command` lets an agent run `spec` at all.
fn offered(spec: &superimage_engine::CommandSpec) -> bool {
    spec.query || (!spec.spends && !BLOCKED_PREFIXES.iter().any(|prefix| spec.id.starts_with(prefix)))
}

/// Limits for one agent run, from the command line.
#[derive(Clone, Debug, Default)]
pub struct Limits {
    pub max_credits: Option<f64>,
    pub max_gems: Option<f64>,
    pub max_images: Option<u32>,
    /// Whether images may be returned to the model (`--no-images` turns it off).
    pub images: bool,
    /// Folders files may be read from (`--allow-read`).
    pub read_roots: Vec<PathBuf>,
}

#[derive(Default)]
struct Spent {
    credits: f64,
    gems: f64,
    images: u32,
}

struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), data: None }
    }
}

pub struct McpServer<B: Backend> {
    backend: B,
    limits: Limits,
    spent: Spent,
    legacy_version: Option<String>,
}

impl<B: Backend> McpServer<B> {
    pub fn new(backend: B, limits: Limits) -> Self {
        Self { backend, limits, spent: Spent::default(), legacy_version: None }
    }

    /// Serves until stdin closes.
    pub fn serve(&mut self, input: impl BufRead, mut output: impl Write) {
        let mut input = input;
        let mut line = Vec::new();
        loop {
            line.clear();
            match input.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
            let message = line.trim_ascii();
            if message.is_empty() {
                continue;
            }
            if let Some(response) = self.handle_line(message, &mut output)
                && write_line(&mut output, &response).is_err()
            {
                break;
            }
        }
    }

    /// Handles one line; returns the response, if the line needs one.
    pub fn handle_line(&mut self, line: &[u8], output: &mut dyn Write) -> Option<Value> {
        let message: Value = match serde_json::from_slice(line) {
            Ok(message) => message,
            Err(error) => return Some(error_response(Value::Null, RpcError::new(PARSE_ERROR, format!("Parse error: {error}")))),
        };
        let Value::Object(object) = message else {
            return Some(error_response(Value::Null, RpcError::new(INVALID_REQUEST, "Invalid Request: expected one JSON-RPC object per line")));
        };
        let id = object.get("id").cloned();
        let id_ok = matches!(id, Some(Value::String(_) | Value::Number(_)));
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return id.map(|id| error_response(if id_ok { id } else { Value::Null }, RpcError::new(INVALID_REQUEST, "jsonrpc must be \"2.0\"")));
        }
        let method = object.get("method").and_then(Value::as_str);
        let params = object.get("params").cloned().unwrap_or_else(|| Value::Object(Map::new()));
        match (method, id) {
            (Some(_), None) => None,
            (Some(method), Some(id)) if id_ok => {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.handle_request(method, &params, output)))
                    .unwrap_or_else(|_| Err(RpcError::new(INTERNAL_ERROR, "Internal error")));
                Some(match outcome {
                    Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                    Err(error) => error_response(id, error),
                })
            }
            (None, Some(_)) if object.contains_key("result") || object.contains_key("error") => None,
            (_, id) => {
                Some(error_response(if id_ok { id.unwrap_or(Value::Null) } else { Value::Null }, RpcError::new(INVALID_REQUEST, "Invalid Request")))
            }
        }
    }

    fn handle_request(&mut self, method: &str, params: &Value, output: &mut dyn Write) -> Result<Value, RpcError> {
        if !params.is_object() {
            return Err(RpcError::new(INVALID_PARAMS, "params must be an object"));
        }
        if method == "initialize" {
            let requested = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .ok_or_else(|| RpcError::new(INVALID_PARAMS, "protocolVersion must be a string"))?;
            let chosen = if LEGACY_VERSIONS.contains(&requested) { requested } else { LEGACY_VERSIONS[0] };
            self.legacy_version = Some(chosen.to_owned());
            return Ok(json!({
                "protocolVersion": chosen,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": SERVER_NAME, "title": "SuperImage Studio", "version": SERVER_VERSION},
                "instructions": self.instructions(),
            }));
        }
        let modern = self.is_modern(method, params)?;
        let mut result = match method {
            "ping" => json!({}),
            "server/discover" => json!({
                "supportedVersions": MODERN_VERSIONS.iter().chain(LEGACY_VERSIONS).collect::<Vec<_>>(),
                "capabilities": {"tools": {"listChanged": false}},
                "instructions": self.instructions(),
                "ttlMs": 3_600_000,
                "cacheScope": "public",
            }),
            "tools/list" => {
                if params.get("cursor").is_some_and(|cursor| !cursor.is_null()) {
                    return Err(RpcError::new(INVALID_PARAMS, "Invalid cursor"));
                }
                json!({"tools": self.tool_definitions(), "ttlMs": 300_000, "cacheScope": "public"})
            }
            "tools/call" => self.call_tool(params, output)?,
            _ => return Err(RpcError::new(METHOD_NOT_FOUND, format!("Method not found: {method}"))),
        };
        if modern && let Some(object) = result.as_object_mut() {
            object.entry("resultType").or_insert_with(|| json!("complete"));
            let meta = object.entry("_meta").or_insert_with(|| json!({}));
            meta[META_SERVER_INFO] = json!({"name": SERVER_NAME, "version": SERVER_VERSION});
        }
        Ok(result)
    }

    fn is_modern(&self, method: &str, params: &Value) -> Result<bool, RpcError> {
        let requested = params.get("_meta").and_then(|meta| meta.get(META_PROTOCOL_VERSION)).and_then(Value::as_str);
        match requested {
            Some(version) if MODERN_VERSIONS.contains(&version) => Ok(true),
            Some(_) if self.legacy_version.is_some() => Ok(false),
            Some(version) => Err(RpcError {
                code: UNSUPPORTED_PROTOCOL_VERSION,
                message: "Unsupported protocol version".into(),
                data: Some(json!({"supported": MODERN_VERSIONS.iter().chain(LEGACY_VERSIONS).collect::<Vec<_>>(), "requested": version})),
            }),
            None if self.legacy_version.is_some() || method == "ping" => Ok(false),
            None => Err(RpcError::new(
                INVALID_PARAMS,
                format!("Missing _meta[\"{META_PROTOCOL_VERSION}\"]: send it on every request or call initialize first"),
            )),
        }
    }

    fn instructions(&self) -> String {
        let mut text = format!(
            "SuperImage Studio: generate images and videos with the user's Supermachine account, run image tools, and manage the local library. \
This server drives {}. Workflow: list_models → estimate_cost → generate_image (waits and returns library ids and previews) → view_image / rate_images / tag_images. \
Credit models are cheap (1-3 credits); premium and video models cost gems. Prompts should be English.",
            self.backend.describe()
        );
        if let Some(credits) = self.limits.max_credits {
            text.push_str(&format!(" This run may spend at most {credits} credits."));
        }
        if let Some(images) = self.limits.max_images {
            text.push_str(&format!(" It may make at most {images} images."));
        }
        text
    }

    fn tool_definitions(&self) -> Value {
        let image_arg =
            json!({"description": "A library image id (number, or \"#12\"), or an https URL of an image.", "type": ["integer", "string"]});
        let generation = json!({
            "model": {"type": "string", "description": "Model id, slug or title (see list_models)."},
            "prompt": {"type": "string", "description": "What to make, in English."},
            "negative_prompt": {"type": "string", "description": "What to avoid (classic models)."},
            "width": {"type": "integer"}, "height": {"type": "integer"},
            "count": {"type": "integer", "minimum": 1, "maximum": 4, "description": "Images in this request (classic models)."},
            "seed": {"type": "integer"}, "steps": {"type": "integer"}, "guidance": {"type": "number"},
            "style": {"type": "string", "description": "A LoRA slug from get_model (classic models with LoRA support)."},
            "character": {"type": "string", "description": "A character embed code from get_model."},
            "inputs": {"type": "object", "description": "Premium and video models: values for the model's input fields (see get_model)."},
            "title": {"type": "string", "description": "A title stored with the results."},
        });
        let mut generate = generation.clone();
        if let Some(object) = generate.as_object_mut() {
            object.insert("max_cost".into(), json!({"type": "number", "description": "Refuse if the price (credits or gems) is above this. Needed when the price is above the user's confirmation threshold."}));
            object.insert("wait".into(), json!({"type": "boolean", "default": true, "description": "Wait for the images (up to 5 minutes)."}));
        }
        let mut tools = vec![
            tool(
                "get_account",
                "Account",
                "The account's plan, credit and gem balance, what was spent today, and the limits of this run.",
                json!({}),
                true,
            ),
            tool(
                "list_models",
                "List models",
                "Models with id, title, kind (Classic = credits, Premium/Video = gems), categories, price range and capabilities.",
                json!({"kind": {"type": "string", "enum": ["classic", "premium", "video"]}, "text": {"type": "string"}, "category": {"type": "string"},
                       "capability": {"type": "string", "enum": ["img2img", "lora", "character", "controlnet"]}}),
                true,
            ),
            tool(
                "get_model",
                "Model details",
                "One model: sizes with credit cost, step and guidance ranges, its LoRA styles and characters, or the input fields of premium/video models.",
                json!({"model": {"type": "string"}}),
                true,
            ),
            tool("estimate_cost", "Estimate cost", "The exact price of a generation without spending anything.", generation, true),
            tool_spending(
                "generate_image",
                "Generate images",
                "Generates images (or a video with a video model) and, by default, waits and returns the library ids, file paths and small previews.",
                generate,
            ),
            tool(
                "wait_for_jobs",
                "Wait for jobs",
                "Waits for queued jobs and returns their results.",
                json!({"job_ids": {"type": "array", "items": {"type": "integer"}}, "timeout_secs": {"type": "integer", "maximum": 900}}),
                true,
            ),
            tool_spending(
                "run_tool",
                "Image tool",
                "Runs a tool on an image: upscale (settings: factor 1.5-4, upscaler, faceEnhance), removeBackground, faceSwap (second_image = the face), instruct (settings: instruction), fluxImg2Img (settings: prompt, autoPrompt, denoise). 2 credits each.",
                json!({"tool": {"type": "string", "enum": ["upscale", "removeBackground", "faceSwap", "instruct", "fluxImg2Img"]}, "image": image_arg, "second_image": image_arg,
                       "settings": {"type": "object"}, "max_cost": {"type": "number"}, "wait": {"type": "boolean", "default": true}}),
            ),
            tool_spending("describe_image", "Image to prompt", "Describes an image as a prompt (0.4 credits).", json!({"image": image_arg})),
            tool(
                "search_library",
                "Search library",
                "Finds images in the local library by text (prompt, title, tags, notes) and filters; newest first.",
                json!({"text": {"type": "string"}, "model_id": {"type": "string"}, "min_rating": {"type": "integer", "minimum": 0, "maximum": 5}, "favorites_only": {"type": "boolean"},
                       "tag": {"type": "string"}, "limit": {"type": "integer", "maximum": 50}}),
                true,
            ),
            tool("queue_status", "Queue", "Jobs that are queued or running, with their state and cost.", json!({}), true),
            tool(
                "cancel_jobs",
                "Cancel jobs",
                "Cancels queued jobs. A job Supermachine already accepted still costs its credits.",
                json!({"job_ids": {"type": "array", "items": {"type": "integer"}}}),
                false,
            ),
            tool(
                "rate_images",
                "Rate images",
                "Sets a 0-5 star rating on library images.",
                json!({"ids": {"type": "array", "items": {"type": "integer"}}, "rating": {"type": "integer", "minimum": 0, "maximum": 5}}),
                false,
            ),
            tool(
                "tag_images",
                "Tag images",
                "Adds tags to library images.",
                json!({"ids": {"type": "array", "items": {"type": "integer"}}, "tags": {"type": "array", "items": {"type": "string"}}}),
                false,
            ),
            tool(
                "set_image_title",
                "Title an image",
                "Gives a library image a title.",
                json!({"id": {"type": "integer"}, "title": {"type": "string"}}),
                false,
            ),
            tool("list_presets", "Presets and snippets", "The user's saved presets, prompt snippets and wildcard lists.", json!({}), true),
            tool(
                "show_in_app",
                "Show in the app",
                "Shows a library image (or a page: create, library, models, queue) in the running app's window.",
                json!({"image_id": {"type": "integer"}, "page": {"type": "string"}}),
                false,
            ),
            tool("list_commands", "List app commands", "Every app command with its parameters (for run_command).", json!({}), true),
            tool(
                "run_command",
                "Run an app command",
                "Runs an app command by id. Commands that spend, and the user's accounts, limits, Claude features and watch folders, are refused here; use the typed tools. Local files are read only in the folders this server was given (--allow-read), and an export never replaces a file.",
                json!({"id": {"type": "string"}, "params": {"type": "object"}}),
                false,
            ),
        ];
        if self.limits.images {
            tools.push(tool(
                "view_image",
                "View image",
                "Returns a library image (scaled down) so you can look at it.",
                json!({"id": {"type": "integer"}, "max_side": {"type": "integer", "minimum": 128, "maximum": 1536}}),
                true,
            ));
        }
        Value::Array(tools)
    }

    /// An argument the tool does not have, in words. The schemas say so, but not every client keeps
    /// to them, and a `maxCost` that is passed over is no limit.
    fn unknown_argument(&self, tool: &str, args: &Map<String, Value>) -> Option<String> {
        let tools = self.tool_definitions();
        let definition = tools.as_array()?.iter().find(|definition| definition["name"] == tool)?;
        let known = definition.pointer("/inputSchema/properties").and_then(Value::as_object)?;
        let unknown = args.keys().find(|name| !known.contains_key(*name))?;
        let names: Vec<&str> = known.keys().map(String::as_str).collect();
        let takes = if names.is_empty() { "it takes none".to_owned() } else { format!("it takes {}", names.join(", ")) };
        Some(format!("`{tool}` has no argument `{unknown}`: {takes}."))
    }

    fn call_tool(&mut self, params: &Value, output: &mut dyn Write) -> Result<Value, RpcError> {
        let name = params.get("name").and_then(Value::as_str).ok_or_else(|| RpcError::new(INVALID_PARAMS, "'name' must be a string"))?;
        let args = match params.get("arguments") {
            None | Some(Value::Null) => Map::new(),
            Some(Value::Object(map)) => map.clone(),
            Some(_) => return Err(RpcError::new(INVALID_PARAMS, "'arguments' must be an object")),
        };
        let progress = params.get("_meta").and_then(|meta| meta.get("progressToken")).cloned();
        if let Some(problem) = self.unknown_argument(name, &args) {
            return Ok(json!({"content": [{"type": "text", "text": format!("{problem} (BAD_PARAM)")}], "isError": true}));
        }
        let outcome = match name {
            "get_account" => self.get_account(),
            "list_models" => self.list_models(&args),
            "get_model" => self.get_model(&args),
            "estimate_cost" => self.request(&args).and_then(|params| self.backend.run("generate.quote", params)).map(text_result),
            "generate_image" => self.generate(&args, progress.as_ref(), output),
            "wait_for_jobs" => self.wait_for_jobs(&args, progress.as_ref(), output),
            "run_tool" => self.run_tool(&args, progress.as_ref(), output),
            "describe_image" => self.describe_image(&args),
            "search_library" => self.search_library(&args),
            "queue_status" => self.backend.run("queue.list", json!({"unfinished": true})).map(text_result),
            "cancel_jobs" => self.backend.run("queue.cancel", json!({"ids": args.get("job_ids").cloned().unwrap_or(Value::Null)})).map(text_result),
            "rate_images" => self.backend.run("library.setRating", json!({"ids": args.get("ids"), "rating": args.get("rating")})).map(text_result),
            "tag_images" => self.backend.run("library.addTags", json!({"ids": args.get("ids"), "tags": args.get("tags")})).map(text_result),
            "set_image_title" => self.backend.run("library.setTitle", json!({"id": args.get("id"), "title": args.get("title")})).map(text_result),
            "list_presets" => self.list_presets(),
            "show_in_app" => self.backend.ui("ui.show", json!({"imageId": args.get("image_id"), "page": args.get("page")})).map(text_result),
            "list_commands" => self.backend.run("session.inspect", Value::Null).and_then(|_| self.backend.ui_or_list()).map(text_result),
            "run_command" => self.run_command(&args),
            "view_image" if self.limits.images => self.view_image(&args),
            _ => return Err(RpcError::new(INVALID_PARAMS, format!("Unknown tool: {name}"))),
        };
        Ok(outcome
            .unwrap_or_else(|error| json!({"content": [{"type": "text", "text": format!("{} ({})", error.message, error.code)}], "isError": true})))
    }

    fn get_account(&mut self) -> Result<Value, BackendError> {
        if let Some(task) = task_of(&self.backend.run("account.refresh", Value::Null)?) {
            let _ = self.backend.wait_task(task, Duration::from_secs(20));
        }
        let inspect = self.backend.run("session.inspect", Value::Null)?;
        Ok(text_result(json!({
            "account": inspect.get("account"),
            "spent": inspect.get("spent"),
            "queue": inspect.get("queue"),
            "thisRun": {"maxCredits": self.limits.max_credits, "maxGems": self.limits.max_gems, "maxImages": self.limits.max_images,
                        "spentCredits": self.spent.credits, "spentGems": self.spent.gems, "images": self.spent.images},
        })))
    }

    fn list_models(&mut self, args: &Map<String, Value>) -> Result<Value, BackendError> {
        self.ensure_catalog()?;
        self.backend.run("models.list", Value::Object(args.clone())).map(text_result)
    }

    fn ensure_catalog(&mut self) -> Result<(), BackendError> {
        let models = self.backend.run("models.list", json!({}))?;
        if models.as_array().is_some_and(Vec::is_empty)
            && let Some(task) = task_of(&self.backend.run("models.refresh", Value::Null)?)
        {
            self.backend.wait_task(task, Duration::from_secs(60))?;
        }
        Ok(())
    }

    fn get_model(&mut self, args: &Map<String, Value>) -> Result<Value, BackendError> {
        self.ensure_catalog()?;
        let model = args.get("model").cloned().unwrap_or(Value::Null);
        let details = self.backend.run("models.get", json!({"model": model}))?;
        let capabilities = details.pointer("/model/capabilities").cloned().unwrap_or(Value::Null);
        for (capability, command) in [("lora", "models.loras"), ("character", "models.characters")] {
            if capabilities.get(capability).and_then(Value::as_bool) == Some(true)
                && let Ok(answer) = self.backend.run(command, json!({"model": model}))
                && let Some(task) = task_of(&answer)
            {
                let _ = self.backend.wait_task(task, Duration::from_secs(30));
            }
        }
        let mut details = self.backend.run("models.get", json!({"model": model}))?;
        // The long description and images are noise for a model; keep what helps choose settings.
        if let Some(model) = details.get_mut("model").and_then(Value::as_object_mut) {
            model.remove("featuredImage");
            if let Some(Value::String(description)) = model.get_mut("description") {
                *description = description.chars().take(600).collect();
            }
        }
        Ok(text_result(details))
    }

    /// Checks a planned spend against this run's limits and the per-call `max_cost`.
    fn check_spend(&mut self, quote: &Value, max_cost: Option<f64>) -> Result<(f64, f64, u32), BackendError> {
        let credits = quote.pointer("/estimate/cost/credits").and_then(Value::as_f64).unwrap_or(0.0);
        let least = quote.pointer("/estimate/cost/gems").and_then(Value::as_f64).unwrap_or(0.0);
        // A model without a published price can cost up to its dearest options: that is what the
        // limits, `max_cost` and the user's threshold are held against.
        let gems = quote.pointer("/estimate/gemsUpTo").and_then(Value::as_f64).unwrap_or(least).max(least);
        let images = quote.get("images").and_then(Value::as_u64).unwrap_or(1) as u32;
        let price = match (gems > 0.0, gems > least) {
            (false, _) => format!("{credits} credits"),
            (true, false) => format!("{credits} credits + {gems} gems"),
            (true, true) => format!("{credits} credits + {least} to {gems} gems (Supermachine publishes no exact price)"),
        };
        if let Some(limit) = self.limits.max_credits
            && self.spent.credits + credits > limit + 1e-9
        {
            return Err(BackendError::new(
                "LIMIT",
                format!("This costs {price}; this run has {} of {limit} credits left.", limit - self.spent.credits),
            ));
        }
        let gem_limit = self.limits.max_gems.or(if self.limits.max_credits.is_some() { Some(0.0) } else { None });
        if let Some(limit) = gem_limit
            && gems > 0.0
            && self.spent.gems + gems > limit + 1e-9
        {
            return Err(BackendError::new(
                "LIMIT",
                format!("This costs {gems} gems; this run may spend {limit} gems. Use a classic (credit) model."),
            ));
        }
        if let Some(limit) = self.limits.max_images
            && self.spent.images + images > limit
        {
            return Err(BackendError::new(
                "LIMIT",
                format!("This makes {images} image(s); this run may make {} more.", limit.saturating_sub(self.spent.images)),
            ));
        }
        if let Some(max) = max_cost
            && credits.max(gems) > max + 1e-9
        {
            return Err(BackendError::new("OVER_MAX_COST", format!("This costs {price}, more than max_cost {max}.")));
        }
        // Above the user's confirmation threshold, the caller must have named a max_cost (or run under limits).
        if self.limits.max_credits.is_none() && max_cost.is_none() {
            let settings = self.backend.run("settings.get", Value::Null)?;
            let ask_credits = settings.pointer("/budget/confirmAboveCredits").and_then(Value::as_f64).unwrap_or(0.0);
            let ask_gems = settings.pointer("/budget/confirmAboveGems").and_then(Value::as_f64).unwrap_or(0.0);
            if (ask_credits > 0.0 && credits > ask_credits) || (ask_gems > 0.0 && gems > ask_gems) {
                return Err(BackendError::new(
                    "NEEDS_CONFIRMATION",
                    format!(
                        "This costs {price}, above the user's confirmation threshold. Tell the user the price and, if they agree, call again with max_cost set."
                    ),
                ));
            }
        }
        Ok((credits, gems, images))
    }

    fn generate(&mut self, args: &Map<String, Value>, progress: Option<&Value>, output: &mut dyn Write) -> Result<Value, BackendError> {
        self.ensure_catalog()?;
        let params = self.request(args)?;
        let quote = self.backend.run("generate.quote", params.clone())?;
        let (credits, gems, images) = self.check_spend(&quote, args.get("max_cost").and_then(Value::as_f64))?;
        let mut confirmed = params;
        confirmed["confirm"] = json!(true);
        let queued = self.backend.run("generate.request", confirmed)?;
        self.spent.credits += credits;
        self.spent.gems += gems;
        self.spent.images += images;
        let ids: Vec<u64> =
            queued.get("jobs").and_then(Value::as_array).map(|ids| ids.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
        if args.get("wait").and_then(Value::as_bool) == Some(false) {
            return Ok(text_result(json!({"queued": ids, "cost": quote.get("estimate"), "next": "Call wait_for_jobs with these job ids."})));
        }
        self.finish_jobs(&ids, DEFAULT_WAIT, progress, output)
    }

    fn wait_for_jobs(&mut self, args: &Map<String, Value>, progress: Option<&Value>, output: &mut dyn Write) -> Result<Value, BackendError> {
        let ids: Vec<u64> =
            args.get("job_ids").and_then(Value::as_array).map(|ids| ids.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
        if ids.is_empty() {
            return Err(BackendError::new("BAD_PARAM", "Give job_ids."));
        }
        let timeout = Duration::from_secs(args.get("timeout_secs").and_then(Value::as_u64).unwrap_or(300).clamp(5, 900));
        self.finish_jobs(&ids, timeout, progress, output)
    }

    /// Waits for jobs and reports them: library ids, paths, errors, and previews.
    fn finish_jobs(&mut self, ids: &[u64], timeout: Duration, progress: Option<&Value>, output: &mut dyn Write) -> Result<Value, BackendError> {
        let mut report = |done: usize, total: usize| {
            if let Some(token) = progress {
                let note = json!({"jsonrpc": "2.0", "method": "notifications/progress",
                                  "params": {"progressToken": token, "progress": done, "total": total, "message": format!("{done} of {total} job(s) finished")}});
                let _ = write_line(output, &note);
            }
        };
        let jobs = self.backend.wait_jobs(ids, timeout, &mut report)?;
        let mut content = Vec::new();
        let mut summary = Vec::new();
        let mut image_ids = Vec::new();
        for job in jobs.as_array().into_iter().flatten() {
            let state = job.pointer("/state/state").and_then(Value::as_str).unwrap_or("unknown");
            let images: Vec<i64> =
                job.pointer("/state/images").and_then(Value::as_array).map(|ids| ids.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
            image_ids.extend(images.iter().copied());
            summary.push(
                json!({"job": job.get("id"), "label": job.get("label"), "state": state, "images": images, "error": job.pointer("/state/error"),
                       "reason": job.pointer("/state/reason")}),
            );
        }
        let mut paths = Vec::new();
        for (index, id) in image_ids.iter().enumerate() {
            match self.backend.preview(*id, PREVIEW_SIDE) {
                Ok((jpeg, path)) => {
                    paths.push(json!({"id": id, "path": path}));
                    if self.limits.images && index < MAX_PREVIEWS {
                        content.push(json!({"type": "image", "data": base64(&jpeg), "mimeType": "image/jpeg"}));
                    }
                }
                Err(error) => paths.push(json!({"id": id, "error": error.message})),
            }
        }
        let held = summary.iter().filter(|job| job["state"] == "held").count();
        let unfinished = summary.iter().filter(|job| !matches!(job["state"].as_str(), Some("done" | "failed" | "cancelled" | "held"))).count();
        let mut text = json!({"jobs": summary, "files": paths});
        let mut notes = Vec::new();
        if held > 0 {
            notes.push(format!("{held} job(s) on hold (see their reason): only the user can let them go on, in the app."));
        }
        if unfinished > 0 {
            notes.push(format!("{unfinished} job(s) still running; call wait_for_jobs again later."));
        }
        if !notes.is_empty() {
            text["note"] = json!(notes.join(" "));
        }
        content.insert(0, json!({"type": "text", "text": text.to_string()}));
        Ok(json!({"content": content}))
    }

    /// The engine's parameters for a generation tool call.
    fn request(&self, args: &Map<String, Value>) -> Result<Value, BackendError> {
        let mut params = request_params(args);
        self.confine_files(&mut params)?;
        Ok(params)
    }

    /// Every image reference to a local file, however deep in `value` (a premium model's form, a
    /// draft), must lie in a folder this server may read.
    fn confine_files(&self, value: &mut Value) -> Result<(), BackendError> {
        match value {
            Value::Object(map) => {
                if map.get("from").and_then(Value::as_str) == Some("file") {
                    let path = confined(map.get("value").and_then(Value::as_str).unwrap_or_default(), &self.limits.read_roots)?;
                    map.insert("value".into(), Value::from(path.to_string_lossy().into_owned()));
                }
                map.values_mut().try_for_each(|value| self.confine_files(value))
            }
            Value::Array(list) => list.iter_mut().try_for_each(|value| self.confine_files(value)),
            _ => Ok(()),
        }
    }

    /// The files a generic command names: read only in the folders this server may read, and an
    /// export makes a new file, it never replaces one.
    fn confine_command(&self, id: &str, params: &mut Value) -> Result<(), BackendError> {
        self.confine_files(params)?;
        match id {
            "library.import" => {
                // The engine takes one text with commas as well: checked as the list it means.
                let asked: Vec<String> = match params.get("paths") {
                    Some(Value::String(text)) => text.split(',').map(str::trim).filter(|path| !path.is_empty()).map(str::to_owned).collect(),
                    Some(Value::Array(list)) => list.iter().map(|path| path.as_str().unwrap_or_default().to_owned()).collect(),
                    _ => return Err(BackendError::new("BAD_PARAM", "Give paths: a list of image files.")),
                };
                let mut allowed = Vec::new();
                for path in asked {
                    allowed.push(Value::from(confined(&path, &self.limits.read_roots)?.to_string_lossy().into_owned()));
                }
                params["paths"] = Value::Array(allowed);
            }
            "draft.setImage" => {
                if let Some(image) = params.get_mut("image").filter(|image| image.is_string())
                    && let Some(allowed) = self.image_argument(Some(image))?
                {
                    *image = allowed;
                }
            }
            "library.exportZip" | "library.contactSheet" => {
                let path = Path::new(params.get("path").and_then(Value::as_str).unwrap_or_default());
                if !path.is_absolute() {
                    return Err(BackendError::new("BAD_PARAM", "Give an absolute path."));
                }
                if path.exists() {
                    return Err(BackendError::new("FILE_EXISTS", format!("{} exists already; name a new file.", path.display())));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn image_argument(&self, value: Option<&Value>) -> Result<Option<Value>, BackendError> {
        match value {
            None | Some(Value::Null) => Ok(None),
            Some(Value::Number(number)) => Ok(Some(Value::Number(number.clone()))),
            // "#" and a number only: with anything else after it the engine reads a file name.
            Some(Value::String(text)) if text.starts_with("https://") || is_library_number(text) => Ok(Some(Value::from(text.clone()))),
            Some(Value::String(text)) => {
                let path = confined(text, &self.limits.read_roots)?;
                Ok(Some(Value::from(path.to_string_lossy().into_owned())))
            }
            Some(_) => Err(BackendError::new("BAD_PARAM", "An image is a library id, \"#id\" or an https URL.")),
        }
    }

    fn run_tool(&mut self, args: &Map<String, Value>, progress: Option<&Value>, output: &mut dyn Write) -> Result<Value, BackendError> {
        let image = self.image_argument(args.get("image"))?.ok_or_else(|| BackendError::new("BAD_PARAM", "Give the image."))?;
        let second = self.image_argument(args.get("second_image"))?;
        let quote = json!({"estimate": {"cost": {"credits": 2.0, "gems": 0.0}}, "images": 1});
        self.check_spend(&quote, args.get("max_cost").and_then(Value::as_f64))?;
        let queued = self.backend.run(
            "tool.run",
            json!({"tool": args.get("tool"), "image": image, "secondImage": second, "settings": args.get("settings").cloned().unwrap_or(json!({})), "confirm": true}),
        )?;
        self.spent.credits += 2.0;
        self.spent.images += 1;
        let ids: Vec<u64> =
            queued.get("jobs").and_then(Value::as_array).map(|ids| ids.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
        if args.get("wait").and_then(Value::as_bool) == Some(false) {
            return Ok(text_result(json!({"queued": ids})));
        }
        self.finish_jobs(&ids, DEFAULT_WAIT, progress, output)
    }

    fn describe_image(&mut self, args: &Map<String, Value>) -> Result<Value, BackendError> {
        let image = self.image_argument(args.get("image"))?.ok_or_else(|| BackendError::new("BAD_PARAM", "Give the image."))?;
        let quote = json!({"estimate": {"cost": {"credits": 0.4, "gems": 0.0}}, "images": 0});
        self.check_spend(&quote, None)?;
        let started = self.backend.run("tool.describe", json!({"image": image}))?;
        self.spent.credits += 0.4;
        let task = task_of(&started).ok_or_else(|| BackendError::new("FAILED", "The description did not start."))?;
        self.backend.wait_task(task, Duration::from_secs(60)).map(text_result)
    }

    fn search_library(&mut self, args: &Map<String, Value>) -> Result<Value, BackendError> {
        let query = json!({
            "text": args.get("text").and_then(Value::as_str).unwrap_or_default(),
            "modelId": args.get("model_id"),
            "minRating": args.get("min_rating").and_then(Value::as_u64).unwrap_or(0),
            "favoritesOnly": args.get("favorites_only").and_then(Value::as_bool).unwrap_or(false),
            "tag": args.get("tag"),
            "limit": args.get("limit").and_then(Value::as_u64).unwrap_or(20).clamp(1, 50),
            "sort": if args.get("text").is_some() { "relevance" } else { "newest" },
        });
        let found = self.backend.run("library.search", query)?;
        // Only what helps an agent pick images; params and paths are in get/view.
        let images: Vec<Value> = found
            .get("images")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|image| {
                json!({"id": image.get("id"), "title": image.get("title"), "prompt": image.get("prompt"), "model": image.get("modelTitle"), "rating": image.get("rating"),
                       "favorite": image.get("favorite"), "tags": image.get("tags"), "kind": image.get("kind"), "size": format!("{}x{}", image["width"], image["height"])})
            })
            .collect();
        Ok(text_result(json!({"total": found.get("total"), "images": images})))
    }

    fn list_presets(&mut self) -> Result<Value, BackendError> {
        let presets = self.backend.run("preset.list", Value::Null)?;
        let snippets = self.backend.run("snippet.list", Value::Null)?;
        let wildcards = self.backend.run("wildcard.list", Value::Null)?;
        let presets: Vec<Value> =
            presets.as_array().into_iter().flatten().map(|preset| json!({"id": preset["id"], "name": preset["name"], "prompt": preset.pointer("/draft/prompt"), "description": preset["description"]})).collect();
        Ok(text_result(json!({"presets": presets, "snippets": snippets, "wildcards": wildcards})))
    }

    fn run_command(&mut self, args: &Map<String, Value>) -> Result<Value, BackendError> {
        let id = args.get("id").and_then(Value::as_str).ok_or_else(|| BackendError::new("BAD_PARAM", "Give the command id."))?;
        let spec =
            superimage_engine::find(id).ok_or_else(|| BackendError::new("UNKNOWN_COMMAND", format!("Unknown command {id}; see list_commands.")))?;
        if !offered(spec) {
            let why = if spec.spends {
                "it spends credits or gems: use the typed tools (generate_image, run_tool, describe_image), which apply the limits"
            } else {
                "API keys and accounts, Claude's features and watch folders stay with the user"
            };
            return Err(BackendError::new("NOT_ALLOWED", format!("{id} is not available through run_command: {why}.")));
        }
        let mut params = args.get("params").cloned().unwrap_or(Value::Null);
        self.confine_command(id, &mut params)?;
        // The command takes the patch bare too.
        if id == "settings.update"
            && let Some(key) = USER_ONLY_SETTINGS.iter().find(|key| changes(params.get("patch").unwrap_or(&params), key))
        {
            return Err(BackendError::new("NOT_ALLOWED", format!("The user changes `{key}` themselves, in the app's Settings.")));
        }
        if deletes_in_cloud(id, &params) {
            // Nothing is deleted here: the window asks the user, who may say no.
            return self
                .backend
                .ui("ui.confirmDelete", json!({"command": id, "params": params}))
                .map(|_| {
                    text_result(json!({
                        "asked": true,
                        "note": "Deleting from the Supermachine gallery cannot be undone, so the user was asked in the SuperImage Studio window. Nothing is deleted unless they confirm there; check later with cloud.images or library.search."
                    }))
                })
                .map_err(|error| match error.code.as_str() {
                    "NO_WINDOW" => BackendError::new(
                        "CONFIRM_IN_APP",
                        "Deleting from the Supermachine gallery cannot be undone, so the user confirms it in the SuperImage Studio window. The app is not running: ask the user to start it, then call again.",
                    ),
                    _ => error,
                });
        }
        let answer = self.backend.run(id, params)?;
        // A command that works in the background answers with its task: wait for the result,
        // so the agent gets what the window would show (and not just a task number).
        match task_of(&answer) {
            Some(task) => match self.backend.wait_task(task, COMMAND_WAIT) {
                Ok(result) => Ok(text_result(json!({ "task": task, "result": result }))),
                Err(error) if error.code == "TIMEOUT" => {
                    Ok(text_result(json!({ "task": task, "running": true, "note": "Still running in the app; its results arrive there." })))
                }
                Err(error) => Err(error),
            },
            None => Ok(text_result(answer)),
        }
    }

    fn view_image(&mut self, args: &Map<String, Value>) -> Result<Value, BackendError> {
        let id = args.get("id").and_then(Value::as_i64).ok_or_else(|| BackendError::new("BAD_PARAM", "Give the library image id."))?;
        let side = args.get("max_side").and_then(Value::as_u64).unwrap_or(u64::from(PREVIEW_SIDE)).clamp(128, 1536) as u32;
        let (jpeg, path) = self.backend.preview(id, side)?;
        let details = self.backend.run("library.get", json!({"id": id})).unwrap_or(Value::Null);
        Ok(json!({"content": [
            {"type": "image", "data": base64(&jpeg), "mimeType": "image/jpeg"},
            {"type": "text", "text": json!({"id": id, "path": path, "prompt": details.get("prompt"), "model": details.get("modelTitle"), "rating": details.get("rating"), "tags": details.get("tags")}).to_string()}
        ]}))
    }
}

/// The command list, through whichever backend is in use.
trait ListCommands {
    fn ui_or_list(&mut self) -> Result<Value, BackendError>;
}

impl<B: Backend> ListCommands for B {
    fn ui_or_list(&mut self) -> Result<Value, BackendError> {
        let all: Vec<Value> = superimage_engine::command_catalog()
            .iter()
            .filter(|spec| offered(spec))
            .map(|spec| json!({"id": spec.id, "label": spec.label, "help": spec.help, "params": spec.params, "query": spec.query}))
            .collect();
        Ok(Value::Array(all))
    }
}

/// Tool arguments (snake_case) as engine request parameters (camelCase).
fn request_params(args: &Map<String, Value>) -> Value {
    let mut params = Map::new();
    for (from, to) in [
        ("model", "model"),
        ("prompt", "prompt"),
        ("negative_prompt", "negativePrompt"),
        ("width", "width"),
        ("height", "height"),
        ("count", "count"),
        ("seed", "seed"),
        ("steps", "steps"),
        ("guidance", "guidance"),
        ("style", "style"),
        ("character", "character"),
        ("inputs", "inputs"),
        ("title", "title"),
    ] {
        if let Some(value) = args.get(from).filter(|value| !value.is_null()) {
            params.insert(to.to_owned(), value.clone());
        }
    }
    Value::Object(params)
}

fn tool(name: &str, title: &str, description: &str, properties: Value, read_only: bool) -> Value {
    json!({
        "name": name, "title": title, "description": description,
        "inputSchema": {"type": "object", "properties": properties, "additionalProperties": false},
        "annotations": {"readOnlyHint": read_only, "destructiveHint": false, "idempotentHint": read_only, "openWorldHint": !read_only},
    })
}

fn tool_spending(name: &str, title: &str, description: &str, properties: Value) -> Value {
    let mut definition = tool(name, title, &format!("{description} Spends credits or gems."), properties, false);
    definition["annotations"]["openWorldHint"] = json!(true);
    definition
}

/// `"#12"`: a picture's number in the library.
fn is_library_number(text: &str) -> bool {
    text.strip_prefix('#').is_some_and(|number| !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit()))
}

/// A tool result with the JSON as text (the model only reads content blocks).
fn text_result(value: Value) -> Value {
    json!({"content": [{"type": "text", "text": value.to_string()}], "structuredContent": value})
}

fn error_response(id: Value, error: RpcError) -> Value {
    let mut body = json!({"code": error.code, "message": error.message});
    if let Some(data) = error.data {
        body["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": body})
}

fn write_line(output: &mut dyn Write, message: &Value) -> std::io::Result<()> {
    let line = serde_json::to_string(message).unwrap_or_else(|_| "{}".to_owned());
    output.write_all(line.as_bytes())?;
    output.write_all(b"\n")?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A backend that records commands and answers from a script.
    #[derive(Default)]
    struct Fake {
        calls: Vec<(String, Value)>,
        /// Window requests (`Backend::ui`), such as asking the user to confirm a deletion.
        ui_calls: Vec<(String, Value)>,
        /// What a request costs (3 credits for two pictures unless set).
        quote: Option<Value>,
    }

    impl Backend for Fake {
        fn run(&mut self, command: &str, params: Value) -> Result<Value, BackendError> {
            // As the engine does with what an agent sends: a name it does not know is refused.
            let unknown = superimage_engine::find(command).and_then(|spec| spec.unknown_param(&params));
            assert!(unknown.is_none(), "{command} is asked with a parameter it does not have: {unknown:?}");
            self.calls.push((command.to_owned(), params));
            Ok(match command {
                "generate.quote" => self.quote.clone().unwrap_or_else(|| json!({"estimate": {"cost": {"credits": 3.0, "gems": 0.0}}, "images": 2})),
                "generate.request" => json!({"jobs": [1]}),
                "models.list" => json!([{"id": "m"}]),
                "cache.status" => json!({"task": 7}),
                "settings.get" => json!({"budget": {"confirmAboveCredits": 20.0, "confirmAboveGems": 1.0}}),
                _ => json!({}),
            })
        }
        fn wait_jobs(&mut self, _ids: &[u64], _timeout: Duration, progress: &mut dyn FnMut(usize, usize)) -> Result<Value, BackendError> {
            progress(1, 1);
            Ok(json!([{"id": 1, "label": "x", "state": {"state": "done", "images": [5, 6]}}]))
        }
        fn wait_task(&mut self, id: u64, _timeout: Duration) -> Result<Value, BackendError> {
            Ok(json!({"finished": id}))
        }
        fn preview(&mut self, id: i64, _max_side: u32) -> Result<(Vec<u8>, String), BackendError> {
            Ok((vec![0xFF, 0xD8, 0xFF], format!("/lib/{id}.png")))
        }
        fn ui(&mut self, method: &str, params: Value) -> Result<Value, BackendError> {
            self.ui_calls.push((method.to_owned(), params));
            Ok(json!({}))
        }
        fn describe(&self) -> &'static str {
            "a fake"
        }
    }

    const META: &str =
        r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{},"progressToken":"p"}"#;

    fn call(server: &mut McpServer<Fake>, name: &str, arguments: Value) -> (Value, Vec<Value>) {
        let line = format!(r#"{{"jsonrpc":"2.0","id":9,"method":"tools/call","params":{{"name":"{name}","arguments":{arguments},{META}}}}}"#);
        let mut out = Vec::new();
        let response = server.handle_line(line.as_bytes(), &mut out).unwrap();
        let notes = String::from_utf8(out).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        (response, notes)
    }

    #[test]
    fn both_protocol_eras_are_answered() {
        let mut server = McpServer::new(Fake::default(), Limits { images: true, ..Limits::default() });
        let mut out = Vec::new();
        let discover = server
            .handle_line(format!(r#"{{"jsonrpc":"2.0","id":"d","method":"server/discover","params":{{{META}}}}}"#).as_bytes(), &mut out)
            .unwrap();
        assert_eq!(discover["result"]["resultType"], "complete");
        let mut legacy = McpServer::new(Fake::default(), Limits::default());
        let init =
            legacy.handle_line(br#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#, &mut out).unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2025-11-25");
        let list = legacy.handle_line(br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#, &mut out).unwrap();
        let names: Vec<&str> = list["result"]["tools"].as_array().unwrap().iter().filter_map(|tool| tool["name"].as_str()).collect();
        assert!(names.contains(&"generate_image"));
        assert!(!names.contains(&"view_image"), "no image tool when images are off");
        assert_eq!(legacy.handle_line(b"{oops", &mut out).unwrap()["error"]["code"], PARSE_ERROR);
    }

    #[test]
    fn generating_waits_returns_previews_and_counts_against_the_run_limits() {
        let mut server = McpServer::new(Fake::default(), Limits { max_credits: Some(5.0), max_images: Some(10), images: true, ..Limits::default() });
        let (response, notes) = call(&mut server, "generate_image", json!({"model": "m", "prompt": "a fox"}));
        let content = response["result"]["content"].as_array().unwrap();
        assert_eq!(content.iter().filter(|block| block["type"] == "image").count(), 2);
        assert!(!notes.is_empty(), "progress was reported");
        // 3 of 5 credits used: the next 3-credit request is refused before anything is sent.
        let (refused, _) = call(&mut server, "generate_image", json!({"model": "m", "prompt": "again"}));
        assert_eq!(refused["result"]["isError"], true);
        let requests = server.backend.calls.iter().filter(|(command, _)| command == "generate.request").count();
        assert_eq!(requests, 1);
    }

    #[test]
    fn without_limits_a_price_above_the_threshold_needs_max_cost_and_spending_commands_are_not_generic() {
        let mut server = McpServer::new(Fake::default(), Limits::default());
        // 3 credits is below the 20-credit threshold: allowed without max_cost.
        let (ok, _) = call(&mut server, "generate_image", json!({"model": "m", "prompt": "x", "wait": false}));
        assert!(ok["result"].get("isError").is_none(), "{ok}");
        let (blocked, _) = call(&mut server, "run_command", json!({"id": "generate.run"}));
        assert_eq!(blocked["result"]["isError"], true);
        let (blocked, _) =
            call(&mut server, "run_command", json!({"id": "settings.update", "params": {"patch": {"budget": {"dailyCredits": 1000}}}}));
        assert_eq!(blocked["result"]["isError"], true, "the spending limits are the user's");
    }

    #[test]
    fn files_outside_the_allowed_folders_stay_out_however_they_are_written() {
        let allowed = std::env::temp_dir().join(format!("superimage-mcp-test-{}-files", std::process::id()));
        std::fs::create_dir_all(&allowed).unwrap();
        let (inside, outside) = (allowed.join("ok.png"), std::env::temp_dir().join(format!("superimage-mcp-test-{}-secret.png", std::process::id())));
        for file in [&inside, &outside] {
            std::fs::write(file, b"x").unwrap();
        }
        let mut server = McpServer::new(Fake::default(), Limits { read_roots: vec![allowed.clone()], ..Limits::default() });
        let import = |server: &mut McpServer<Fake>, paths: Value| {
            call(server, "run_command", json!({"id": "library.import", "params": {"paths": paths}})).0["result"]["isError"] != true
        };
        // One text (with commas) is as good as a list to the engine.
        assert!(!import(&mut server, json!(outside)));
        assert!(!import(&mut server, json!(format!("{},{}", inside.display(), outside.display()))));
        assert!(!import(&mut server, json!([inside, outside])));
        assert!(!import(&mut server, json!({"0": outside})));
        assert!(import(&mut server, json!(inside)));
        // "#" and something else than a number is a file name.
        let tricky = format!("#{}", outside.display());
        let (answer, _) = call(&mut server, "run_tool", json!({"tool": "upscale", "image": tricky, "wait": false}));
        assert_eq!(answer["result"]["isError"], true, "{answer}");
        let ran: Vec<&str> = server.backend.calls.iter().map(|(command, _)| command.as_str()).collect();
        assert_eq!(ran, ["library.import"], "only the allowed one ran");
        let _ = std::fs::remove_dir_all(&allowed);
        let _ = std::fs::remove_file(&outside);
    }

    #[test]
    fn an_argument_the_tool_does_not_have_is_refused_and_not_passed_over() {
        let mut server = McpServer::new(Fake::default(), Limits::default());
        let (refused, _) = call(&mut server, "generate_image", json!({"model": "m", "prompt": "p", "maxCost": 2, "wait": false}));
        assert_eq!(refused["result"]["isError"], true, "a limit with another name is no limit: {refused}");
        assert!(refused["result"]["content"][0]["text"].as_str().unwrap().contains("max_cost"), "it says what there is: {refused}");
        assert!(server.backend.calls.is_empty(), "nothing ran: {:?}", server.backend.calls);
        let (fine, _) = call(&mut server, "generate_image", json!({"model": "m", "prompt": "p", "max_cost": 5, "wait": false}));
        assert!(fine["result"].get("isError").is_none(), "{fine}");
    }

    #[test]
    fn a_price_only_known_from_below_counts_as_its_highest() {
        let quote = json!({"estimate": {"cost": {"credits": 0.0, "gems": 16.0}, "exact": false, "gemsUpTo": 400.0}, "images": 1});
        let server = |limits| McpServer::new(Fake { quote: Some(quote.clone()), ..Fake::default() }, limits);
        let ask = |server: &mut McpServer<Fake>, most: Option<f64>| {
            let mut arguments = json!({"model": "m", "prompt": "x", "wait": false});
            if let Some(most) = most {
                arguments["max_cost"] = json!(most);
            }
            let (answer, _) = call(server, "generate_image", arguments);
            answer["result"]["isError"] != true
        };
        assert!(!ask(&mut server(Limits { max_gems: Some(100.0), ..Limits::default() }), None), "it may pass this run's limit");
        assert!(!ask(&mut server(Limits::default()), Some(100.0)), "it may cost more than the caller allows");
        assert!(ask(&mut server(Limits::default()), Some(400.0)));
    }

    #[test]
    fn agents_reach_what_the_window_does_except_keys_claude_watch_folders_and_limits() {
        let mut server = McpServer::new(Fake::default(), Limits::default());
        let listed = server.backend.ui_or_list().unwrap();
        let ids: Vec<&str> = listed.as_array().unwrap().iter().filter_map(|command| command["id"].as_str()).collect();
        for id in ["library.saveTo", "cloud.download", "library.delete", "cloud.delete", "sync.run", "cache.clear", "settings.get", "settings.update"]
        {
            assert!(ids.contains(&id), "{id} is offered: {ids:?}");
        }
        for id in ["profile.add", "profile.setKey", "claude.enhance", "watch.add", "generate.run", "queue.retry", "queue.pause"] {
            assert!(superimage_engine::find(id).is_some(), "{id} exists");
            assert!(!ids.contains(&id), "{id} is not offered");
            let (blocked, _) = call(&mut server, "run_command", json!({"id": id, "params": {}}));
            assert_eq!(blocked["result"]["isError"], true, "{id}");
        }
        // Settings other than the user's own (limits, accounts, Claude, watch folders) can change.
        let (ok, _) = call(&mut server, "run_command", json!({"id": "settings.update", "params": {"patch": {"notifications": {"enabled": false}}}}));
        assert!(ok["result"].get("isError").is_none(), "{ok}");
        for key in USER_ONLY_SETTINGS {
            let change = key.split('/').rev().fold(json!({}), |inner, key| json!({key: inner}));
            // The engine takes the patch bare as well: that way around must be closed too.
            for params in [json!({"patch": change}), change.clone()] {
                let (blocked, _) = call(&mut server, "run_command", json!({"id": "settings.update", "params": params}));
                assert_eq!(blocked["result"]["isError"], true, "{key}: {params}");
            }
        }
        let (blocked, _) = call(&mut server, "run_command", json!({"id": "settings.update", "params": {"patch": {"library": null}}}));
        assert_eq!(blocked["result"]["isError"], true, "resetting the library's settings resets its place");
        let ran: Vec<&str> = server.backend.calls.iter().map(|(command, _)| command.as_str()).collect();
        assert_eq!(ran, ["settings.update"], "only the allowed patch ran");
    }

    #[test]
    fn files_are_read_only_where_the_user_allows_it_whichever_parameter_names_them() {
        let folder = std::env::temp_dir().join(format!("superimage-mcp-test-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("open")).unwrap();
        let (open, private) = (folder.join("open").join("a.png"), folder.join("private.png"));
        std::fs::write(&open, b"x").unwrap();
        std::fs::write(&private, b"x").unwrap();
        let limits = Limits { read_roots: vec![folder.join("open")], ..Limits::default() };
        let mut server = McpServer::new(Fake::default(), limits);
        let mut refused = |tool: &str, arguments: Value| call(&mut server, tool, arguments).0["result"].get("isError").is_some();
        let form = |path: &Path| json!({"model": "m", "prompt": "x", "inputs": {"frames": [{"from": "file", "value": path}]}});
        let command = |id: &str, params: Value| json!({"id": id, "params": params});
        for (path, wrong) in [(&private, true), (&open, false)] {
            assert_eq!(refused("generate_image", form(path)), wrong, "a premium form, {path:?}");
            assert_eq!(refused("estimate_cost", form(path)), wrong);
            assert_eq!(refused("run_command", command("library.import", json!({"paths": [path]}))), wrong, "an import, {path:?}");
            assert_eq!(refused("run_command", command("draft.setImage", json!({"slot": "img2img", "image": path}))), wrong);
            assert_eq!(refused("run_command", command("draft.set", json!({"img2img": {"image": {"from": "file", "value": path}}}))), wrong);
        }
        assert!(!refused("run_command", command("draft.setImage", json!({"slot": "img2img", "image": 12}))), "a library image needs no folder");
        assert!(refused("run_command", command("library.exportZip", json!({"path": private}))), "an export replaces nothing");
        assert!(!refused("run_command", command("library.exportZip", json!({"path": folder.join("new.zip")}))));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn a_background_command_answers_with_its_result_not_just_a_task_number() {
        let mut server = McpServer::new(Fake::default(), Limits::default());
        let (answer, _) = call(&mut server, "run_command", json!({"id": "cache.status"}));
        assert!(answer["result"].get("isError").is_none(), "{answer}");
        let text = answer["result"]["content"][0]["text"].as_str().unwrap_or_default();
        assert!(text.contains("\"finished\":7"), "the task's result came back: {text}");
    }

    #[test]
    fn deleting_from_the_cloud_is_put_to_the_user_in_the_window_and_never_run_by_the_agent() {
        let mut server = McpServer::new(Fake::default(), Limits::default());
        let asks = [
            ("cloud.delete", json!({"ids": ["r1"]})),
            ("cloud.deleteFolder", json!({"id": "f1", "deleteImages": true})),
            ("library.delete", json!({"ids": [1], "cloud": true})),
        ];
        for (id, params) in &asks {
            let (answer, _) = call(&mut server, "run_command", json!({"id": id, "params": params}));
            assert!(answer["result"].get("isError").is_none(), "{answer}");
            assert!(answer.to_string().contains("asked"), "the agent learns that the user decides: {answer}");
        }
        assert!(server.backend.calls.is_empty(), "nothing was deleted by the agent: {:?}", server.backend.calls);
        let asked: Vec<&str> = server.backend.ui_calls.iter().filter_map(|(_, params)| params["command"].as_str()).collect();
        assert_eq!(asked, ["cloud.delete", "cloud.deleteFolder", "library.delete"]);
        // A local deletion (its files go to the recycle bin) runs at once.
        call(&mut server, "run_command", json!({"id": "library.delete", "params": {"ids": [1]}}));
        assert_eq!(server.backend.calls.len(), 1);
        assert_eq!(server.backend.ui_calls.len(), 3);
    }
}
