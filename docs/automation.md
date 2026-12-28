# Automation: CLI, MCP server, control channel

## CLI

`superimage-cli` prints JSON on stdout and `error: …` on stderr; exit 0 success, 1 failure,
2 usage error. `superimage-cli commands` lists every command (id, label, params, whether it
spends); `superimage-cli run <id> --params '{…}' [--confirm]` runs any of them and waits for what
it starts. A parameter or a setting that does not exist is refused, here, in the MCP tools and in the
control channel: passed over, `id` in place of `ids` would mean the selected pictures, and a
misspelt limit none at all.

## MCP server

```sh
claude mcp add --scope user superimage -- superimage-cli mcp [--max-credits N] [--max-gems N] [--max-images N] [--no-images] [--allow-read DIR]
```

- Speaks MCP on stdio. Answers `server/discover` (revision 2026-07-28, stateless) and the legacy
  `initialize` handshake (2025-11-25); Claude Code 2.1 probes the first and falls back.
- When SuperImage Studio is running, the server drives the window through the control channel
  (results appear live); otherwise it runs its own headless session on the same library.
- Tools: `get_account`, `list_models`, `get_model`, `estimate_cost`, `generate_image` (waits and
  returns library ids, file paths and small previews), `wait_for_jobs`, `run_tool`,
  `describe_image`, `search_library`, `view_image`, `rate_images`, `tag_images`,
  `set_image_title`, `queue_status`, `cancel_jobs`, `list_presets`, `show_in_app`,
  `list_commands`, `run_command` (every app command except those that spend, which go through the
  typed tools, and the user's own: accounts and keys, spending limits, Claude, watch folders,
  updates, the library's place).
- Spending: the app's budgets apply; `--max-credits/--max-gems/--max-images` cap one server run
  (the creative director uses them); without them, a price above the user's confirmation
  threshold is refused until the call names a `max_cost` (so the agent has to ask the user).
- Several requests at once: the command `generate.requests` prices, checks and queues them together
  (window and CLI). An agent's `max_cost`, its run limits and the user's threshold are compared with
  the highest price a model may take when Supermachine publishes none.
- Image arguments are library ids (`12`, `"#12"`) or https URLs. Local files are read only inside
  `--allow-read` folders, whichever tool or command names them (premium form fields and
  `library.import` too), and an export through `run_command` never replaces a file.

## Control channel

The app listens on `127.0.0.1:<random port>` and writes `control.json` (port, pid) and
`control.token` (64 hex digits, owner-only) into its data folder; both are removed on exit.
`superimage --no-control` turns it off.

One JSON object per line; the first must authenticate:

```json
{"id":1,"method":"auth","params":{"token":"…"}}                         → {"id":1,"ok":true}
{"id":2,"method":"command.run","params":{"id":"library.search","params":{"text":"fox"}}}
                                                                         → {"id":2,"ok":true,"result":{…}}
```

Methods: `ping`, `command.run {id, params}`, `command.list`, `session.inspect`,
`jobs.get {ids}`, `task.get {id}`, `ui.show {page?, imageId?}`. Limits: 8 MiB per request,
16 connections, 10 s to authenticate, 120 s per answer. `superimage-cli send <method> [json]`
talks to it from a terminal; `send <method> -` reads the JSON from stdin (for a key, which then
stays out of the process list).

The channel also keeps the app to one window per data folder: a second start finds the running
app here, calls `ui.show` (which restores and focuses its window) and exits.
