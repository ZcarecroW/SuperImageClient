---
name: mcp-stdio-server
description: Write a synchronous MCP (Model Context Protocol) server over stdio in Rust without an SDK (serde_json only, no tokio, no rmcp), such as `superimage-cli mcp`, and register and test it with Claude Code. Use when implementing, extending or debugging such a server (JSON-RPC message loop, server/discover, the legacy initialize handshake, tools/list, tools/call with text, image or structured results, isError, progress, cancellation), or when running `claude mcp add`, writing `.mcp.json`, or testing with `claude -p --mcp-config`. Contains the current protocol facts (revision 2026-07-28 is stateless; Claude Code 2.1.332 probes it first and falls back to 2025-11-25), exact JSON shapes, observed Claude Code wire traces, a compiled and end-to-end-tested dual-era server skeleton, registration commands, and pitfalls.
---

# Synchronous MCP stdio server in Rust (no SDK)

Verified on 2026-12-01: Windows 11, Rust 1.100.1 (edition 2024), serde_json 1.0.154,
Claude Code 2.1.332 (`claude -p`, model `haiku` = claude-haiku-5-5), MCP spec revision 2026-07-28.

## 1. What changed (your training data is probably older)

| Revision | Status (Dec 2026) | What matters for a stdio tool server |
|---|---|---|
| **2026-07-28** | **current** (released 2026-07-28; next one is only a `draft`) | **Stateless: no `initialize` / `notifications/initialized` handshake.** Every request carries `params._meta["io.modelcontextprotocol/protocolVersion"]` and `["io.modelcontextprotocol/clientCapabilities"]` (both required) plus optional `clientInfo` / `logLevel`. New mandatory `server/discover`. Every result needs `resultType` (`"complete"` or `"input_required"`). `ttlMs` + `cacheScope` required on `server/discover` and `tools/list` results. `ping`, `logging/setLevel`, `notifications/roots/list_changed` removed. `notifications/tools/list_changed` only flows on a `subscriptions/listen` stream. New error codes -32020/-32021/-32022. Server-to-client requests (sampling, elicitation, roots) replaced by `InputRequiredResult` (multi round-trip). Tasks moved to an extension. Logging, Roots, Sampling deprecated (log to stderr instead). `inputSchema`/`outputSchema` may use any JSON Schema 2020-12 keyword; `structuredContent` may be any JSON value. Servers SHOULD return tools in a deterministic order. |
| 2025-11-25 | final ("legacy" = handshake era) | `icons` on tools/server, tool-name rules (SEP-986), input-validation failures should be tool execution errors (`isError`), JSON Schema 2020-12 default dialect, experimental tasks, URL-mode elicitation. |
| 2025-06-18 | final | JSON-RPC batching removed, `structuredContent` + `outputSchema`, `resource_link` content, `title` fields, elicitation. |

**Claude Code 2.1.332 is a dual-era client** (observed, section 3): it first sends
`server/discover` with version `2026-07-28`; if the server returns a `DiscoverResult`
it stays modern, on any other error it falls back to `initialize` with `2025-11-25`.
So a new server should be **dual-era**: answer `server/discover` and per-request `_meta`,
and still answer `initialize`. The skeleton in section 5 does both.

Claude Code docs note: with `MCP_PROTOCOL_NEGOTIATION` unset, Claude Code "can skip asking
a stdio server for 7 days, for example after the server exits when asked". A server that
crashes on the unknown `server/discover` method gets pinned to legacy for a week. Never
exit or panic on an unknown method: answer `-32601`. Set `MCP_PROTOCOL_NEGOTIATION=auto` to
force a fresh probe while developing. The modern revision needs Claude Code's "v2" MCP runtime
(`MCP_SDK_GENERATION=v1|v2` to force; v2 is the default on current versions).

## 2. stdio transport rules (unchanged across revisions)

- The client starts the server as a subprocess. The server reads JSON-RPC from **stdin**
  and writes JSON-RPC to **stdout**, **one message per line**, UTF-8.
- Messages **MUST NOT contain embedded newlines**. `serde_json::to_string` (compact) is
  safe because newlines inside strings are escaped. Never use `to_string_pretty` on stdout.
- The server **MUST NOT write anything to stdout that is not a valid MCP message**: no
  `println!`, no banners, no progress bars, no logger that defaults to stdout. Use
  `eprintln!` / stderr for all logs; the client may capture or ignore stderr.
- The client never writes responses, and in the modern era the server never writes requests.
  The server writes responses, request-scoped notifications (`notifications/progress`,
  `notifications/message`), and `subscriptions/listen` notifications.
- One JSON object per line. Arrays (batches) are invalid since 2025-06-18: answer `-32600`.
- Shutdown: the client closes the server's stdin. **Exit promptly on EOF.** Claude Code on
  Windows closes stdin and kills the server's process tree 300 ms later.
- Strip a trailing `\r` (CRLF senders). The skeleton uses `trim_ascii()`.
- Requests have `id` (string or integer, never null) and `method`. Notifications have no `id`
  and are never answered; unknown notifications are ignored.

## 3. What Claude Code 2.1.332 actually sends (observed wire traces)

Modern path (server answers `server/discover`). Long values shortened with `…`:

```text
<- {"jsonrpc":"2.0","id":"server-discover-probe-1","method":"server/discover","params":{"_meta":{
     "io.modelcontextprotocol/protocolVersion":"2026-07-28",
     "io.modelcontextprotocol/clientInfo":{"name":"claude-code","title":"Claude Code","version":"2.1.332",…},
     "io.modelcontextprotocol/clientCapabilities":{"roots":{"listChanged":true},"elicitation":{"form":{},"url":{}},
                                                   "extensions":{"io.modelcontextprotocol/tasks":{}}}}}}
-> {"jsonrpc":"2.0","id":"server-discover-probe-1","result":{"resultType":"complete",
     "supportedVersions":["2026-07-28","2025-11-25","2025-06-18","2025-03-26","2024-11-05"],
     "capabilities":{"tools":{"listChanged":false}},"instructions":"…","ttlMs":3600000,"cacheScope":"public",
     "_meta":{"io.modelcontextprotocol/serverInfo":{"name":"mcp-demo","version":"0.1.0"}}}}
<- {"jsonrpc":"2.0","id":0,"method":"tools/list","params":{"_meta":{…same three keys…}}}
-> {"jsonrpc":"2.0","id":0,"result":{"resultType":"complete","tools":[…],"ttlMs":300000,"cacheScope":"public","_meta":{…serverInfo…}}}
<- {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"make_image","arguments":{},
     "_meta":{…same three keys…,"claudecode/toolUseId":"toolu_018K…","progressToken":2}}}
-> {"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":2,"progress":1.0,"total":3.0,"message":"rendering"}}
-> {"jsonrpc":"2.0","id":2,"result":{"resultType":"complete","content":[
     {"type":"image","data":"iVBORw0KGgo…","mimeType":"image/png"},
     {"type":"text","text":"Rendered a 64x64 PNG (… bytes)."}],"_meta":{…serverInfo…}}}
```

Legacy fallback (server answered `server/discover` with `-32601`):

```text
-> {"jsonrpc":"2.0","id":"server-discover-probe-1","error":{"code":-32601,"message":"Method not found: server/discover"}}
<- {"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25",
     "capabilities":{"roots":{"listChanged":true},"elicitation":{"form":{},"url":{}}},
     "clientInfo":{"name":"claude-code","title":"Claude Code","version":"2.1.332",…}}}
-> {"jsonrpc":"2.0","id":0,"result":{"protocolVersion":"2025-11-25","capabilities":{"tools":{"listChanged":false}},
     "serverInfo":{"name":"mcp-demo","title":"MCP demo server","version":"0.1.0"},"instructions":"…"}}
<- {"jsonrpc":"2.0","method":"notifications/initialized"}
<- {"jsonrpc":"2.0","id":1,"method":"tools/list"}                       // note: no params at all
<- {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"echo","arguments":{"text":"hi"},
     "_meta":{"claudecode/toolUseId":"toolu_015j…","progressToken":2}}}
```

Observed behaviour worth knowing:
- Every `tools/call` carries a `progressToken`. Progress notifications before the response are accepted.
- Claude Code passed `{"color":"blue"}` although the schema had `"pattern":"^#[0-9a-fA-F]{6}$"`.
  **The client does not enforce your inputSchema. Validate in the server** and return `isError`.
- Tool names reach the model as **`mcp__<server>__<tool>`** (`<server>` = config key), e.g. `mcp__demo__make_image`.
- What the model sees (from a `--output-format stream-json --verbose` transcript):
  - `content` text blocks become the `tool_result` text. **`structuredContent` is not shown to the model**
    (it only appears in the transcript's `tool_use_result` metadata), so put what the model needs into a text block.
  - `{"type":"image","data":…,"mimeType":"image/png"}` becomes an Anthropic `image` block
    (`source.type = "base64"`). The model correctly described a red/blue test pattern
    that no text mentioned, so **images reach the model**.
  - `isError: true` becomes `tool_result.is_error = true` with your text, and the model reads it and explains or retries.
- MCP tools are **deferred by default** (tool search): the model first calls `ToolSearch`
  with `select:mcp__demo__echo,…`, which costs an extra turn. With `--tools ""` (no built-in tools) the
  MCP tools were loaded up front and called directly. Other switches: `ENABLE_TOOL_SEARCH=false`,
  or `"alwaysLoad": true` in that server's config entry.

## 4. Protocol reference (JSON shapes)

### 4.1 Request `_meta` (modern) and versions

```json
"params": { "...method params...": "…",
  "_meta": {
    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
    "io.modelcontextprotocol/clientCapabilities": {},
    "io.modelcontextprotocol/clientInfo": {"name": "ExampleClient", "version": "1.0.0"},
    "io.modelcontextprotocol/logLevel": "info",
    "progressToken": "abc123"
  } }
```
- Required: `protocolVersion`, `clientCapabilities`. Missing → `-32602`. Unsupported version →
  `-32022` with `data: {"supported": [...], "requested": "..."}`.
- Server SHOULD put `"_meta": {"io.modelcontextprotocol/serverInfo": {"name","version"}}` in every result.
- Do not infer state from earlier requests on the same process (modern era). Cross-call state = explicit handle
  passed as a tool argument (e.g. return `"job_id"` and accept it in the next call).
- Legacy era (after `initialize`): requests have no version `_meta`; the negotiated version applies to the process.

### 4.2 `server/discover` (modern, MUST implement)
Request params: only `_meta`. Result:
```json
{"resultType":"complete","supportedVersions":["2026-07-28","2025-11-25"],
 "capabilities":{"tools":{"listChanged":false}},
 "instructions":"Optional guidance for the model",
 "ttlMs":3600000,"cacheScope":"public",
 "_meta":{"io.modelcontextprotocol/serverInfo":{"name":"superimage","version":"0.1.0"}}}
```

### 4.3 `initialize` (legacy, 2025-11-25 and earlier)
Request params: `{"protocolVersion":"2025-11-25","capabilities":{…},"clientInfo":{"name","version",…}}`.
Result: `{"protocolVersion":…, "capabilities":{"tools":{"listChanged":false}}, "serverInfo":{"name","version","title"?}, "instructions"?}`.
Negotiation: if you support the requested version, echo it; otherwise reply with the newest version you
support (the client disconnects if it can't use it). Then the client sends `notifications/initialized`.
`ping` (legacy only) → `{"result":{}}`. A modern-only server SHOULD name its supported versions in
the error it returns to `initialize`.

### 4.4 `tools/list`
Params: optional `cursor` (opaque string; an invalid cursor → `-32602`). Result: `tools`, optional `nextCursor`
(absent = last page), plus modern `resultType`, `ttlMs`, `cacheScope`. Tool object:
```json
{"name":"generate_image",
 "title":"Generate image",
 "description":"What it does, when to use it, what it returns (the model reads this).",
 "inputSchema":{"type":"object","properties":{"prompt":{"type":"string"}},"required":["prompt"],"additionalProperties":false},
 "outputSchema":{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]},
 "annotations":{"readOnlyHint":false,"destructiveHint":false,"idempotentHint":false,"openWorldHint":true},
 "icons":[{"src":"data:image/png;base64,…","mimeType":"image/png","sizes":["48x48"]}],
 "_meta":{"anthropic/maxResultSizeChars":200000}}
```
- Name rules (SHOULD): 1-128 chars, case-sensitive, only `A-Z a-z 0-9 _ - .`, unique per server. Prefer
  `snake_case` (Claude Code builds `mcp__<server>__<tool>` from it).
- `inputSchema` MUST be an object schema with `"type":"object"` at the root (no parameters:
  `{"type":"object","additionalProperties":false}`). Default dialect JSON Schema 2020-12.
- Annotations are untrusted hints. Defaults: `readOnlyHint` false, `destructiveHint` true (meaningful only if not
  read-only), `idempotentHint` false, `openWorldHint` true. Display title precedence: `title`, `annotations.title`, `name`.
- `_meta["anthropic/maxResultSizeChars"]` is Claude Code specific: it raises the 50,000-character
  persist-to-file threshold for text results (ceiling 500,000).

### 4.5 `tools/call`
Params: `{"name": "...", "arguments": {...}, "_meta": {...}}` (`arguments` may be absent: treat as `{}`).
Result (`CallToolResult`):
```json
{"resultType":"complete",
 "content":[
   {"type":"text","text":"Saved 1024x1024 PNG to C:/…/img_0001.png"},
   {"type":"image","data":"<base64, no data: prefix>","mimeType":"image/png"},
   {"type":"audio","data":"<base64>","mimeType":"audio/wav"},
   {"type":"resource_link","uri":"file:///C:/…/img_0001.png","name":"img_0001.png","mimeType":"image/png","description":"…"},
   {"type":"resource","resource":{"uri":"file:///…/meta.json","mimeType":"application/json","text":"{…}"}}],
 "structuredContent":{"path":"C:/…/img_0001.png","width":1024,"height":1024},
 "isError":false}
```
- Content blocks may carry `annotations: {"audience":["user","assistant"],"priority":0.9,"lastModified":"…"}`.
- If `outputSchema` is declared, `structuredContent` MUST conform. Also put the JSON (or a readable summary) into a
  text block: older clients, and the Claude Code model, only see `content`.
- Embedded `resource` blocks: servers SHOULD then also implement the `resources` capability.

### 4.6 Errors: protocol vs tool

| Situation | Answer |
|---|---|
| Invalid JSON line | `-32700` Parse error, `"id": null` |
| Not a JSON-RPC request object / batch array / bad `id` | `-32600` Invalid Request |
| Unknown method (including `server/discover` if you are legacy-only) | `-32601` Method not found |
| Unknown tool, malformed `tools/call` params, missing required `_meta`, invalid cursor | `-32602` Invalid params |
| Unexpected server failure (e.g. caught panic) | `-32603` Internal error |
| Unsupported `_meta` protocol version | `-32022` with `data.supported` / `data.requested` |
| Needs a client capability not declared | `-32021` with `data.requiredCapabilities` |
| **Bad argument values, business errors, failed generation, timeouts inside the tool** | **result** with `"isError": true` and a text block explaining how to fix it |

`-32000..-32019` are legacy implementation-defined codes (do not use in new code); `-32020..-32099` are reserved for the
spec; use codes outside `-32768..-32000` for your own errors. `-32002` (old "resource not found") must not be emitted
in 2026-07-28 (use `-32602`).

### 4.7 Notifications

- **Progress** (only if the request had `_meta.progressToken`; `progress` must increase; stop after the response):
  `{"jsonrpc":"2.0","method":"notifications/progress","params":{"progressToken":2,"progress":1,"total":3,"message":"encoding"}}`
- **Cancellation** (client → server): `{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"123","reason":"…"}}`.
  The server SHOULD stop work and MUST NOT answer a cancelled request afterwards. Unknown or finished ids: ignore. A
  single-threaded loop only sees it after the tool returns (then it is moot). To make long tools cancellable,
  read stdin on a separate thread that forwards messages through an `mpsc` channel and sets a per-request
  `Arc<AtomicBool>` when `notifications/cancelled` arrives; the tool polls the flag.
- **Tools list changed**: legacy era: send `{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}` any time
  (only if you declared `"tools":{"listChanged":true}`). Modern era: only on a `subscriptions/listen` stream. The client sends
  `{"method":"subscriptions/listen","params":{"_meta":{…},"notifications":{"toolsListChanged":true}}}`. The server first sends
  `notifications/subscriptions/acknowledged` with `_meta["io.modelcontextprotocol/subscriptionId"] = <that request id>`
  and `"notifications":{…accepted subset…}`, later each `notifications/tools/list_changed` with the same `_meta` key,
  and answers the listen request itself only when ending the subscription. Simplest: declare `listChanged: false` and keep
  a fixed tool list. That is what the skeleton does, and Claude Code then never opened a listen stream.
- **Logging** (deprecated): `notifications/message` only if the request set `io.modelcontextprotocol/logLevel` (modern)
  or after `logging/setLevel` (legacy). Prefer `eprintln!` to stderr.

## 5. Compiled server skeleton (dual-era, serde_json only)

`Cargo.toml`:
```toml
[package]
name = "mcp-demo"
version = "0.1.0"
edition = "2024"
rust-version = "1.85"
publish = false

[dependencies]
serde_json = "1"

[profile.release]
debug = false
```

`src/main.rs` (compiled, `cargo clippy` clean, 3 unit tests passing, driven end to end by Claude Code 2.1.332 in both eras):
```rust
//! mcp-demo: a minimal, synchronous MCP server over stdio (serde_json only, no tokio/rmcp).
//!
//! Dual-era: answers modern clients (MCP 2026-07-28: version + capabilities in every
//! request's `_meta`, `server/discover`) and legacy clients (`initialize` handshake,
//! 2025-11-25 and earlier) from the same loop.
//!
//! stdout carries ONLY newline-delimited JSON-RPC messages. Everything else goes to stderr.

use serde_json::{Map, Value, json};
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, Write};
use std::panic::{AssertUnwindSafe, catch_unwind};

const SERVER_NAME: &str = "mcp-demo";
const SERVER_VERSION: &str = env!("CARGO_PKG_VERSION");
/// Modern (stateless, per-request `_meta`) protocol versions, newest first.
const MODERN_VERSIONS: &[&str] = &["2026-07-28"];
/// Legacy (`initialize` handshake) protocol versions, newest first.
const LEGACY_VERSIONS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const INSTRUCTIONS: &str =
    "Demo server. `echo` returns its text; `make_image` renders a small PNG test image.";

const META_PROTOCOL_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_SERVER_INFO: &str = "io.modelcontextprotocol/serverInfo";

// JSON-RPC 2.0 error codes used by MCP.
const PARSE_ERROR: i64 = -32700;
const INVALID_REQUEST: i64 = -32600;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
/// MCP 2026-07-28 `UnsupportedProtocolVersionError`.
const UNSUPPORTED_PROTOCOL_VERSION: i64 = -32022;

#[derive(Debug)]
struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self { code, message: message.into(), data: None }
    }
    fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Era {
    Legacy,
    Modern,
}

/// The only writer of stdout. One JSON-RPC message per line, flushed immediately.
struct Out<W: Write> {
    w: W,
    trace: Option<File>,
}

impl<W: Write> Out<W> {
    fn send(&mut self, msg: &Value) -> io::Result<()> {
        // Compact serde_json output never contains a raw newline (they are escaped as \n).
        let line = serde_json::to_string(msg).expect("a Value always serializes");
        self.trace("->", line.as_bytes());
        self.w.write_all(line.as_bytes())?;
        self.w.write_all(b"\n")?;
        self.w.flush()
    }

    /// Optional wire trace (set MCP_TRACE_FILE) for debugging what a client really sends.
    fn trace(&mut self, dir: &str, msg: &[u8]) {
        if let Some(f) = self.trace.as_mut() {
            let text = String::from_utf8_lossy(msg);
            let shown: String = text.chars().take(1500).collect();
            let _ = writeln!(f, "{dir} {shown}");
        }
    }
}

#[derive(Default)]
struct Server {
    /// Set by a legacy `initialize`; legacy semantics then apply to this process.
    legacy_version: Option<String>,
}

impl Server {
    /// Handles one incoming line; returns the response to write, if any.
    fn handle_line<W: Write>(&mut self, line: &[u8], out: &mut Out<W>) -> Option<Value> {
        let msg: Value = match serde_json::from_slice(line) {
            Ok(v) => v,
            Err(e) => {
                return Some(error_response(Value::Null, RpcError::new(PARSE_ERROR, format!("Parse error: {e}"))));
            }
        };
        let Value::Object(obj) = msg else {
            // JSON-RPC batches (arrays) are not part of MCP since 2025-06-18.
            let e = RpcError::new(INVALID_REQUEST, "Invalid Request: expected one JSON-RPC object per line");
            return Some(error_response(Value::Null, e));
        };
        let id = obj.get("id").cloned();
        let id_ok = matches!(id, Some(Value::String(_) | Value::Number(_)));
        if obj.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            let e = RpcError::new(INVALID_REQUEST, "Invalid Request: jsonrpc must be \"2.0\"");
            return id.map(|id| error_response(if id_ok { id } else { Value::Null }, e));
        }
        let method = obj.get("method").and_then(Value::as_str);
        let params = obj.get("params").cloned().unwrap_or_else(|| Value::Object(Map::new()));
        match (method, id) {
            // Notification: never answered, unknown ones are ignored.
            (Some(m), None) => {
                self.handle_notification(m, &params);
                None
            }
            (Some(m), Some(id)) if id_ok => {
                // A panicking tool must not kill the server: turn it into -32603.
                let outcome = catch_unwind(AssertUnwindSafe(|| self.handle_request(m, &params, out)))
                    .unwrap_or_else(|_| Err(RpcError::new(INTERNAL_ERROR, "Internal error")));
                Some(match outcome {
                    Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                    Err(e) => error_response(id, e),
                })
            }
            // Response to a server->client request (this server never sends any): ignore.
            (None, Some(_)) if obj.contains_key("result") || obj.contains_key("error") => None,
            (_, id) => {
                let id = if id_ok { id.unwrap_or(Value::Null) } else { Value::Null };
                Some(error_response(id, RpcError::new(INVALID_REQUEST, "Invalid Request")))
            }
        }
    }

    fn handle_notification(&mut self, method: &str, params: &Value) {
        match method {
            "notifications/initialized" => eprintln!("[{SERVER_NAME}] legacy client initialized"),
            // One message at a time: the cancelled request has already been answered.
            "notifications/cancelled" => {
                eprintln!("[{SERVER_NAME}] cancel for {}", params.get("requestId").unwrap_or(&Value::Null))
            }
            _ => {}
        }
    }

    fn handle_request<W: Write>(&mut self, method: &str, params: &Value, out: &mut Out<W>) -> Result<Value, RpcError> {
        if !params.is_object() {
            return Err(RpcError::new(INVALID_PARAMS, "params must be an object"));
        }
        if method == "initialize" {
            return self.initialize(params);
        }
        let era = self.era_for(method, params)?;
        let mut result = match method {
            "ping" => json!({}),
            "server/discover" => discover_result(),
            "tools/list" => tools_list(params)?,
            "tools/call" => tools_call(params, out)?,
            _ => return Err(RpcError::new(METHOD_NOT_FOUND, format!("Method not found: {method}"))),
        };
        if era == Era::Modern {
            let obj = result.as_object_mut().expect("results are objects");
            obj.entry("resultType").or_insert_with(|| json!("complete"));
            let meta = obj.entry("_meta").or_insert_with(|| json!({}));
            meta[META_SERVER_INFO] = json!({"name": SERVER_NAME, "version": SERVER_VERSION});
        }
        Ok(result)
    }

    /// Legacy handshake: echo the client's version if supported, else offer our newest legacy one.
    fn initialize(&mut self, params: &Value) -> Result<Value, RpcError> {
        let requested = params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(INVALID_PARAMS, "initialize: 'protocolVersion' must be a string"))?;
        let chosen = if LEGACY_VERSIONS.contains(&requested) { requested } else { LEGACY_VERSIONS[0] };
        self.legacy_version = Some(chosen.to_string());
        eprintln!("[{SERVER_NAME}] initialize: client asked {requested}, using {chosen}");
        Ok(json!({
            "protocolVersion": chosen,
            "capabilities": {"tools": {"listChanged": false}},
            "serverInfo": {"name": SERVER_NAME, "title": "MCP demo server", "version": SERVER_VERSION},
            "instructions": INSTRUCTIONS
        }))
    }

    /// Modern requests carry their version in `_meta`; legacy ones rely on `initialize`.
    fn era_for(&self, method: &str, params: &Value) -> Result<Era, RpcError> {
        let requested = params.get("_meta").and_then(|m| m.get(META_PROTOCOL_VERSION)).and_then(Value::as_str);
        match requested {
            Some(v) if MODERN_VERSIONS.contains(&v) => Ok(Era::Modern),
            Some(_) if self.legacy_version.is_some() => Ok(Era::Legacy),
            Some(v) => {
                let supported: Vec<&str> = MODERN_VERSIONS.iter().chain(LEGACY_VERSIONS).copied().collect();
                Err(RpcError::new(UNSUPPORTED_PROTOCOL_VERSION, "Unsupported protocol version")
                    .with_data(json!({"supported": supported, "requested": v})))
            }
            None if self.legacy_version.is_some() || method == "ping" => Ok(Era::Legacy),
            None => Err(RpcError::new(
                INVALID_PARAMS,
                format!("Missing _meta[\"{META_PROTOCOL_VERSION}\"]: send it on every request or call initialize first"),
            )),
        }
    }
}

fn error_response(id: Value, e: RpcError) -> Value {
    let mut error = json!({"code": e.code, "message": e.message});
    if let Some(data) = e.data {
        error["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": error})
}

fn discover_result() -> Value {
    let supported: Vec<&str> = MODERN_VERSIONS.iter().chain(LEGACY_VERSIONS).copied().collect();
    json!({
        "supportedVersions": supported,
        "capabilities": {"tools": {"listChanged": false}},
        "instructions": INSTRUCTIONS,
        "ttlMs": 3_600_000,
        "cacheScope": "public"
    })
}

fn tools_list(params: &Value) -> Result<Value, RpcError> {
    // Single page: we never hand out a cursor, so any cursor is invalid.
    if params.get("cursor").is_some_and(|c| !c.is_null()) {
        return Err(RpcError::new(INVALID_PARAMS, "Invalid cursor"));
    }
    Ok(json!({"tools": tool_definitions(), "ttlMs": 300_000, "cacheScope": "public"}))
}

fn tool_definitions() -> Value {
    json!([
        {
            "name": "echo",
            "title": "Echo",
            "description": "Returns the given text unchanged. Use it to test the connection.",
            "inputSchema": {
                "type": "object",
                "properties": {"text": {"type": "string", "description": "Text to echo back"}},
                "required": ["text"],
                "additionalProperties": false
            },
            "outputSchema": {
                "type": "object",
                "properties": {"text": {"type": "string"}, "length": {"type": "integer"}},
                "required": ["text", "length"]
            },
            "annotations": {"readOnlyHint": true, "idempotentHint": true, "openWorldHint": false}
        },
        {
            "name": "make_image",
            "title": "Make test image",
            "description": "Renders a small PNG test image and returns it as image content. \
                            Without `color` it draws a fixed two-colour test pattern.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "width": {"type": "integer", "minimum": 1, "maximum": 512, "default": 64},
                    "height": {"type": "integer", "minimum": 1, "maximum": 512, "default": 64},
                    "color": {"type": "string", "pattern": "^#[0-9a-fA-F]{6}$",
                              "description": "Optional solid fill colour, #rrggbb"}
                },
                "additionalProperties": false
            },
            "annotations": {"readOnlyHint": true, "idempotentHint": true, "openWorldHint": false}
        }
    ])
}

/// Ok = CallToolResult; Err = message for a tool execution error (`isError: true`).
type ToolResult = Result<Value, String>;

fn tools_call<W: Write>(params: &Value, out: &mut Out<W>) -> Result<Value, RpcError> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or_else(|| RpcError::new(INVALID_PARAMS, "Invalid params for tools/call: 'name' must be a string"))?;
    let args = match params.get("arguments") {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => {
            return Err(RpcError::new(INVALID_PARAMS, "Invalid params for tools/call: 'arguments' must be an object"));
        }
    };
    let progress_token = params.get("_meta").and_then(|m| m.get("progressToken")).cloned();
    let outcome = match name {
        "echo" => tool_echo(&args),
        "make_image" => tool_make_image(&args, progress_token.as_ref(), out),
        // Unknown tool = protocol error.
        _ => return Err(RpcError::new(INVALID_PARAMS, format!("Unknown tool: {name}"))),
    };
    // Bad arguments / failures = tool execution error the model can read and fix.
    Ok(outcome.unwrap_or_else(|msg| json!({"content": [{"type": "text", "text": msg}], "isError": true})))
}

fn tool_echo(args: &Map<String, Value>) -> ToolResult {
    let text = args.get("text").and_then(Value::as_str).ok_or("Missing required argument 'text' (string).")?;
    let structured = json!({"text": text, "length": text.chars().count()});
    Ok(json!({
        // Structured results SHOULD also be serialized into a text block for older clients.
        "content": [{"type": "text", "text": structured.to_string()}],
        "structuredContent": structured
    }))
}

fn tool_make_image<W: Write>(args: &Map<String, Value>, progress: Option<&Value>, out: &mut Out<W>) -> ToolResult {
    let dim = |key: &str| -> Result<u32, String> {
        match args.get(key) {
            None | Some(Value::Null) => Ok(64),
            Some(v) => v
                .as_u64()
                .filter(|n| (1..=512).contains(n))
                .map(|n| n as u32)
                .ok_or_else(|| format!("'{key}' must be an integer from 1 to 512")),
        }
    };
    let (w, h) = (dim("width")?, dim("height")?);
    let fill = match args.get("color") {
        None | Some(Value::Null) => None,
        Some(v) => Some(v.as_str().and_then(parse_hex_color).ok_or("'color' must look like #rrggbb")?),
    };
    notify_progress(out, progress, 1.0, 3.0, "rendering");
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    for _y in 0..h {
        for x in 0..w {
            // Default pattern: left half red, right half blue (not mentioned in the text block,
            // so a correct description proves the model saw the pixels).
            rgb.extend_from_slice(&fill.unwrap_or(if x < w / 2 { [255, 0, 0] } else { [0, 0, 255] }));
        }
    }
    notify_progress(out, progress, 2.0, 3.0, "encoding PNG");
    let png = encode_png_rgb(w, h, &rgb);
    notify_progress(out, progress, 3.0, 3.0, "done");
    Ok(json!({
        "content": [
            {"type": "image", "data": base64(&png), "mimeType": "image/png"},
            {"type": "text", "text": format!("Rendered a {w}x{h} PNG ({} bytes).", png.len())}
        ]
    }))
}

/// Progress notifications are only allowed when the request carried `_meta.progressToken`.
fn notify_progress<W: Write>(out: &mut Out<W>, token: Option<&Value>, progress: f64, total: f64, message: &str) {
    if let Some(token) = token {
        let n = json!({"jsonrpc": "2.0", "method": "notifications/progress",
                       "params": {"progressToken": token, "progress": progress, "total": total, "message": message}});
        let _ = out.send(&n);
    }
}

fn parse_hex_color(s: &str) -> Option<[u8; 3]> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// Minimal PNG encoder: 8-bit RGB, filter 0, zlib with stored (uncompressed) deflate blocks.
fn encode_png_rgb(w: u32, h: u32, rgb: &[u8]) -> Vec<u8> {
    let row = w as usize * 3;
    let mut raw = Vec::with_capacity((row + 1) * h as usize);
    for line in rgb.chunks(row) {
        raw.push(0); // filter type None
        raw.extend_from_slice(line);
    }
    let mut z = vec![0x78, 0x01];
    let mut blocks = raw.chunks(65_535).peekable();
    while let Some(block) = blocks.next() {
        z.push(u8::from(blocks.peek().is_none())); // BFINAL bit, BTYPE=00 (stored)
        let len = block.len() as u16;
        z.extend_from_slice(&len.to_le_bytes());
        z.extend_from_slice(&(!len).to_le_bytes());
        z.extend_from_slice(block);
    }
    z.extend_from_slice(&adler32(&raw).to_be_bytes());
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // bit depth 8, colour type RGB, deflate, filter 0, no interlace
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    png_chunk(&mut png, b"IHDR", &ihdr);
    png_chunk(&mut png, b"IDAT", &z);
    png_chunk(&mut png, b"IEND", &[]);
    png
}

fn png_chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend_from_slice(kind);
    png.extend_from_slice(data);
    let crc = crc32(&png[start..]);
    png.extend_from_slice(&crc.to_be_bytes());
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in bytes {
        a = (a + u32::from(x)) % 65_521;
        b = (b + a) % 65_521;
    }
    (b << 16) | a
}

fn base64(bytes: &[u8]) -> String {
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

fn main() {
    let trace = std::env::var_os("MCP_TRACE_FILE")
        .and_then(|p| OpenOptions::new().create(true).append(true).open(p).ok());
    let mut out = Out { w: io::stdout().lock(), trace };
    let mut input = io::stdin().lock();
    let mut server = Server::default();
    let mut line = Vec::new();
    eprintln!("[{SERVER_NAME}] ready, pid {}", std::process::id());
    loop {
        line.clear();
        match input.read_until(b'\n', &mut line) {
            Ok(0) => break, // EOF: client closed stdin -> exit promptly
            Ok(_) => {}
            Err(e) => {
                eprintln!("[{SERVER_NAME}] stdin error: {e}");
                break;
            }
        }
        let msg = line.trim_ascii(); // also strips a trailing \r
        if msg.is_empty() {
            continue;
        }
        out.trace("<-", msg);
        if let Some(response) = server.handle_line(msg, &mut out)
            && let Err(e) = out.send(&response)
        {
            eprintln!("[{SERVER_NAME}] stdout closed: {e}");
            break;
        }
    }
    eprintln!("[{SERVER_NAME}] exiting");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(server: &mut Server, line: &str) -> (Option<Value>, Vec<Value>) {
        let mut out = Out { w: Vec::new(), trace: None };
        let resp = server.handle_line(line.as_bytes(), &mut out);
        let notes = String::from_utf8(out.w).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        (resp, notes)
    }

    const MODERN_META: &str = r#""_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}"#;

    #[test]
    fn png_and_base64_are_well_formed() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(crc32(b"IEND"), 0xAE42_6082);
        let png = encode_png_rgb(2, 1, &[255, 0, 0, 0, 0, 255]);
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(png.ends_with(&[0xAE, 0x42, 0x60, 0x82]));
    }

    #[test]
    fn legacy_handshake_then_tools() {
        let mut s = Server::default();
        let (r, _) = run(&mut s, r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#);
        assert_eq!(r.unwrap()["result"]["protocolVersion"], "2025-06-18");
        assert!(run(&mut s, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).0.is_none());
        let (r, _) = run(&mut s, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#);
        assert_eq!(r.unwrap()["result"]["tools"][0]["name"], "echo");
        let (r, _) = run(&mut s, r#"{"jsonrpc":"2.0","id":3,"method":"initialize","params":{"protocolVersion":"2099-01-01"}}"#);
        assert_eq!(r.unwrap()["result"]["protocolVersion"], LEGACY_VERSIONS[0]);
    }

    #[test]
    fn modern_requests_and_errors() {
        let mut s = Server::default();
        let (r, _) = run(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":"d","method":"server/discover","params":{{{MODERN_META}}}}}"#));
        let r = r.unwrap();
        assert_eq!(r["result"]["resultType"], "complete");
        assert_eq!(r["result"]["supportedVersions"][0], "2026-07-28");
        assert_eq!(r["result"]["_meta"][META_SERVER_INFO]["name"], SERVER_NAME);
        // missing _meta version without initialize -> -32602
        let (r, _) = run(&mut s, r#"{"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}"#);
        assert_eq!(r.unwrap()["error"]["code"], INVALID_PARAMS);
        // unknown version -> -32022 with supported list
        let (r, _) = run(&mut s, r#"{"jsonrpc":"2.0","id":3,"method":"tools/list","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"1900-01-01"}}}"#);
        let r = r.unwrap();
        assert_eq!(r["error"]["code"], UNSUPPORTED_PROTOCOL_VERSION);
        assert_eq!(r["error"]["data"]["requested"], "1900-01-01");
        // parse error, batch, unknown method, unknown tool, tool error, progress
        assert_eq!(run(&mut s, "{nope").0.unwrap()["error"]["code"], PARSE_ERROR);
        assert_eq!(run(&mut s, "[]").0.unwrap()["error"]["code"], INVALID_REQUEST);
        let (r, _) = run(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":4,"method":"nope/nope","params":{{{MODERN_META}}}}}"#));
        assert_eq!(r.unwrap()["error"]["code"], METHOD_NOT_FOUND);
        let (r, _) = run(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":5,"method":"tools/call","params":{{"name":"nope",{MODERN_META}}}}}"#));
        assert_eq!(r.unwrap()["error"]["code"], INVALID_PARAMS);
        let (r, _) = run(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":6,"method":"tools/call","params":{{"name":"echo","arguments":{{}},{MODERN_META}}}}}"#));
        assert_eq!(r.unwrap()["result"]["isError"], true);
        let meta_with_progress = MODERN_META.replace(r#""_meta":{"#, r#""_meta":{"progressToken":"p1","#);
        let (r, notes) = run(&mut s, &format!(r#"{{"jsonrpc":"2.0","id":7,"method":"tools/call","params":{{"name":"make_image","arguments":{{"width":4,"height":4}},{meta_with_progress}}}}}"#));
        let r = r.unwrap();
        assert_eq!(r["result"]["content"][0]["type"], "image");
        assert_eq!(r["result"]["content"][0]["mimeType"], "image/png");
        assert_eq!(notes.len(), 3);
        assert_eq!(notes[2]["params"]["progressToken"], "p1");
    }
}
```

The tests drive `handle_line` with an in-memory `Vec<u8>` writer, so every handler can be unit-tested without
spawning a process. `MCP_TRACE_FILE` is a debugging aid; drop it or keep it behind an env var.

### Turning it into `superimage-cli mcp`
- Put the loop in `fn run_mcp() -> ExitCode` and call it from the `mcp` subcommand. Nothing else in that
  process may print to stdout: route `log`/`tracing` output to stderr (`tracing_subscriber::fmt().with_writer(std::io::stderr)`),
  and keep any `println!` in shared crates out of this code path.
- Replace `tool_definitions()` / `tools_call()` with the app's engine commands. Keep one tool per engine command,
  `snake_case` names, precise descriptions and schemas, and `"additionalProperties": false`.
- Image results: return the image (base64 PNG/JPEG/WebP) **and** a text block with the file path and parameters.
  Claude Code applies `MAX_MCP_OUTPUT_TOKENS` (default 25,000 tokens) to tool results with images
  and may downscale the inline copy, so send a preview-sized image (e.g. at most 1024 px, JPEG) and keep the
  full-resolution file on disk, referenced by path or `resource_link`.
- Long generations: send `notifications/progress` when a `progressToken` is present. Claude Code's per-call
  timeout is `MCP_TOOL_TIMEOUT` (docs: about 28 h when unset) plus an idle timeout (`CLAUDE_CODE_MCP_TOOL_IDLE_TIMEOUT`,
  30 min for stdio). Per the docs, a main-conversation call still running after 2 min moves to a background task
  (`CLAUDE_CODE_MCP_AUTO_BACKGROUND_MS`, `0` disables). Not exercised here.
- State across calls (open project, selected layer): explicit ids in arguments and results, not process state.
- Config/secrets: read from env vars set in the server's config (`env` in `.mcp.json` or `claude mcp add -e`), never
  from MCP requests (stdio servers don't use the MCP OAuth flow).

## 6. Testing

1. **Unit tests** (in-process, as in the skeleton): `cargo test`.
2. **Pipe test** (no model, bash):
   ```bash
   printf '%s\n' \
    '{"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}' \
    '{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"echo","arguments":{"text":"hi"},"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}}}}' \
    | ./target/release/mcp-demo.exe
   ```
   Every stdout line must parse as JSON. Logs appear on stderr only.
3. **Wire trace**: run with `MCP_TRACE_FILE=<path>` (skeleton feature) to log every line in both directions.
   Claude Code side: `claude --debug=mcp` or `--debug-file <path>`.
4. **End to end with the real Claude Code CLI** (non-interactive, cheap model). The config file avoids quoting trouble:
   ```json
   {"mcpServers":{"demo":{"type":"stdio","command":"C:/path/to/mcp-demo.exe","args":[],
     "env":{"MCP_TRACE_FILE":"C:/path/to/trace.log"}}}}
   ```
   ```bash
   claude -p "Call the echo tool with text hi, then call make_image and describe what you got" \
     --mcp-config ./mcp.json --strict-mcp-config \
     --allowedTools "mcp__demo__echo,mcp__demo__make_image" \
     --output-format json --model haiku --no-session-persistence \
     --setting-sources "" --disable-slash-commands
   ```
   Result (verified): `"is_error": false`, `"subtype": "success"`, 4 turns (one is the ToolSearch), about $0.002.
   Add `--tools ""` to drop the built-in tools: then there is no ToolSearch detour (2 turns for a single echo).
   Use `--output-format stream-json --verbose` to see each `tool_use`/`tool_result` and the `system/init` line
   (`"mcp_servers":[{"name":"demo","status":"connected"}]`, `"tools":[…"mcp__demo__echo"…]`).
   Inline JSON instead of a file also works, both in Git Bash
   (`--mcp-config "{\"mcpServers\":{\"demo\":{\"command\":\"$EXE\",\"args\":[]}}}"`) and in PowerShell 7.7
   (`$cfg = '{"mcpServers":{"demo":{"command":"' + $exe + '","args":[]}}}'; claude -p … --mcp-config $cfg --tools ''`).
   Windows PowerShell 5.1 strips embedded quotes, so use a file there.
   If you run this from inside a Claude Code session, the parent's `CLAUDE*` / `ANTHROPIC_BASE_URL`
   variables are inherited. All verification here ran with them removed (`env -u …`), which mirrors how an app spawns `claude`.

## 7. Registering with Claude Code

```bash
# stdio server with args and env (local scope = default, only you, only this project dir)
claude mcp add superimage -e SUPERIMAGE_DATA=D:/SuperImage -e RUST_LOG=info -- C:/Apps/SuperImage/superimage-cli.exe mcp --profile default
# project scope = writes ./.mcp.json (shared via git; other users must approve it)
claude mcp add -s project superimage -- superimage-cli mcp
# user scope = all your projects (~/.claude.json)
claude mcp add -s user superimage -- superimage-cli mcp
# JSON form
claude mcp add-json superimage '{"type":"stdio","command":"superimage-cli","args":["mcp"],"env":{"RUST_LOG":"info"}}'
claude mcp list                      # health-checks every configured server (including claude.ai connectors)
claude mcp get superimage            # scope, status (✔ Connected / ⏸ Pending approval), command, args, env
claude mcp remove superimage -s local   # -s project / -s user for the other scopes
```
- Syntax: `claude mcp add [options] <name> <commandOrUrl> [args...]`. Put everything after `--` verbatim
  (so the server's own flags aren't parsed by claude). Options: `-s/--scope local|project|user` (default `local`),
  `-e/--env KEY=value` (repeatable), `-t/--transport stdio|sse|http` (default stdio), `-H/--header` (HTTP/SSE).
- **Put `-e` after the server name.** `-e` is variadic: `claude mcp add -e FOO=1 myserver -- cmd` swallows
  `myserver` and fails with `error: missing required argument 'commandOrUrl'` (verified).
- Storage: local → `~/.claude.json` under `projects["<project path>"].mcpServers`. Project → `.mcp.json` in the
  project root, shown as "⏸ Pending approval (run `claude` to approve)" until approved interactively. User →
  `~/.claude.json` top-level `mcpServers`. Precedence: local, project, user, plugin, claude.ai connectors.
- `.mcp.json` written by `claude mcp add -s project` (verified):
  ```json
  {"mcpServers": {"skilltest-proj": {"type": "stdio", "command": "C:/…/mcp-demo.exe", "args": ["serve"], "env": {"FOO": "baz"}}}}
  ```
  Supports `${VAR}` and `${VAR:-default}` in `command`, `args`, `env`, `url`, `headers`; for stdio entries
  `${CLAUDE_PROJECT_DIR:-.}` needs the default form. Optional per-server keys: `"timeout"` (ms, overrides
  `MCP_TOOL_TIMEOUT`), `"alwaysLoad": true` (skip tool-search deferral).
- Other env knobs: `MCP_TIMEOUT` (server startup, ms), `MCP_TOOL_TIMEOUT`, `MAX_MCP_OUTPUT_TOKENS` (default 25000;
  the transcript warns above 10,000), `ENABLE_TOOL_SEARCH=true|false|auto|auto:N`, `MCP_PROTOCOL_NEGOTIATION=auto|legacy`,
  `MCP_SDK_GENERATION=v1|v2`.
- Permission rules for `--allowedTools` / settings: `mcp__superimage__generate_image` (one tool),
  `mcp__superimage__*` (all tools of the server, verified), `mcp__superimage` (whole server, documented for deny rules).
- A Rust `.exe` is started directly (verified). Prefer an absolute path to the exe: Claude Code may be launched with a
  PATH that differs from your shell's. (Node servers via `npx` on native Windows traditionally need `cmd /c npx …`;
  not re-verified here.)

## 8. Pitfalls

1. Anything on stdout that isn't a JSON-RPC line (a stray `println!`, a dependency's banner, a panic message routed to
   stdout) breaks the client. Panics print to stderr by default, which is fine. The skeleton also turns them into `-32603`.
2. Pretty-printed JSON or a raw newline inside a message breaks framing.
3. Forgetting to flush stdout after each message: the client waits forever. `StdoutLock` is line-buffered, but call `flush()` explicitly.
4. Exiting or panicking on an unknown method (`server/discover`, `ping`, `subscriptions/listen`). Answer `-32601`. A crash
   during Claude Code's probe can pin the server to legacy for 7 days.
5. Treating tool argument problems as JSON-RPC errors. The model can't self-correct from `-32602`. Use `isError: true`
   results for anything the model could fix. Reserve `-32602` for an unknown tool or malformed request structure.
6. Relying on client-side schema validation. Claude Code forwarded a value that violated `pattern`.
7. Putting the important result only in `structuredContent`: Claude Code's model sees only `content`.
8. Missing `resultType` / `ttlMs` / `cacheScope` in modern results (required by 2026-07-28). Claude Code tolerated their absence in
   legacy mode, but add them whenever the request carried the modern `_meta` version.
9. Responding to notifications (they have no `id`) or answering with `"id": null` for a valid request.
10. Not exiting on stdin EOF: Claude Code then kills the process tree after 300 ms on Windows, so you lose cleanup.
11. Huge images: they count against `MAX_MCP_OUTPUT_TOKENS` and may be downscaled. Send previews and keep originals on disk.
12. `--strict-mcp-config` matters in tests: without it, every server from your user/project config and the claude.ai
    connectors also load (more tokens, slower, other tools).
13. Process-level state in the modern era: Claude Code may interleave unrelated requests on one process. Pass explicit handles.

Verified on 2026-12-01 with Claude Code 2.1.332 (Windows 11), Rust 1.100.1, serde_json 1.0.154; spec pages
modelcontextprotocol.io/specification/2026-07-28 (versioning, basic, stdio, discover, tools, progress, cancellation,
logging, pagination, subscriptions, schema, changelog) and code.claude.com/docs/en/mcp.
