# Architecture

SuperImage Studio follows the ArtCraft app architecture: one native Rust binary on egui, a
layered workspace where nothing below the UI crate knows about egui, and one registry of
commands that every front end uses.

## Data flow

```text
  window (ui-egui) ─┐                         ┌─ queue runner thread ── Supermachine API
  CLI ──────────────┼─ Session::execute(id) ──┤                          (rate limits, retries)
  MCP / control ────┘        │                └─ task threads ──────── Claude Code CLI, cloud,
                              │                                         catalog, imports, exports
                              ▼                        │
            workspace (undo)  settings  selection      ▼  events (mpsc)
            queue (shared)    catalog   Claude state   Session::pump  →  notices, library revision
                              │
                              └── library (SQLite + files, shared by app and CLI, WAL)
```

- **Session** (`crates/engine`) owns the undoable workspace (the Create form, presets, snippets,
  wildcard lists), the selection, settings, the model catalog, the account, Claude's latest
  answers and the cloud listing. Commands change it; `pump()` applies what threads report.
- **Queue runner** (`engine/src/runner.rs`): one thread decides, others wait for the network: one
  sender at a time (in order, within the write budget of 10/min and the parallel-jobs setting)
  and one thread per job that is checked (reads: 60/min). They download the results into the
  library, record spending, and deliver watch folder results (output folder, file names, the
  original). A call that hangs holds up its own job, never the others or the window. A job is
  prepared first (cloud folder, input pictures); right before it is sent the runner looks again
  whether it is still wanted, its account is in use and Supermachine answers.
- **When Supermachine does not answer**: `api` gives up on silence, not on size (`timeout` for a
  read's answer, three times that for a write, 30 s without a byte in a body), never repeats a
  write unless it surely never went out (`write_error`; anything else may have been charged), and
  reports `health()`. During an outage
  the runner sends and checks nothing; a probe asks after 5 s, then ever less often (at most every
  minute). That time does not count against a job's time limit. The window shows it in the title
  bar and on the Queue page. Closing never waits for the network: at most 3 s for a job that is
  being sent (it is saved as "being sent" first, so a crash cannot pay twice).
- **Who has the queue** (`engine/src/ownership.rs`): the window, the CLI and the MCP server can be
  open on one library. A lock on `.superimage/queue.lock` decides which of them restores, saves
  and runs the saved queue; only the window watches folders. A session without it keeps its own
  jobs and hands unfinished ones over when it closes. Jobs persist in the library's cache table;
  after a restart, waiting jobs are held until the user resumes. A job is only ever sent with
  the key of the account it was made for.
- **Settings and workspace shared by programs**: each session knows `settings.json` and
  `workspace.json` as it last read them. When another program changed one, only this session's own
  changes are applied to what is there now (`Settings::with_changes`, `Workspace::adopt`), and
  `generate::guard` reads the limits again before every paid start. A window keeps its own form.
- **Watch folders** (`engine/src/watch.rs`): one thread owns the OS watchers (notify 9 through
  notify-debouncer-full; polling for network drives) and reports each new picture once, after
  it settled (size stable, no writer, whole, header decodes). What was seen in a folder that
  cannot be read for a moment stays seen (network drives report every file as gone and new again).
  Folders the app itself writes to are never watched. The runner keeps it in step with
  the settings; `watch.rescan` lists the folders again when the window regains focus.
- **Tasks**: one-off work (catalog refresh, account, cloud gallery, Claude calls, imports,
  exports) on its own thread, answered with a task id; the result lands in the session.
- **Planning** turns the form into jobs: single, batch (wildcards × repeats), X/Y grid (shared
  seed, cells adapted to each model's sizes), showcase, variations, storyboard shots.
- **Costs** are computed locally from the catalog (`core::cost`); `generate::guard` checks the
  balance, the budgets and the confirmation threshold before anything is queued. A price that is
  only known from below ("from 16 gems") asks first when its highest passes the threshold (an
  agent's `max_cost` and run limits take the highest too); the user's limits count the least it
  costs before it is sent and what really left the balance afterwards. Queued jobs that a lowered limit no longer covers go on hold. What
  Supermachine refunds (failed pictures) is booked back.
- **Cloud sync** (`engine/src/sync.rs`): one way, listing folder by folder. Pictures a running job
  waits for are left to it, a copy is recycled only after Supermachine was asked for its picture,
  and a record that cannot be read stops the run instead of copying everything again.

## Undo

Whole-workspace snapshots (200 steps). A typing run or a slider drag is one gesture = one step;
Escape cancels a gesture. Library edits, settings and the queue are not undoable (they are
facts about files, preferences and money); deletions ask first.

## Claude

`crates/claude` spawns `claude -p` with a lean flag set (no tools, no MCP, no skills, a replaced
system prompt, JSON schema output): about 1.2k input tokens per call. Images go through
stream-json input, downscaled to 768 px JPEG. The creative director is the exception: it gets the
`superimage` MCP server (`superimage-cli mcp --bridge --max-credits … --max-images …`) and
nothing else, so it acts through the same commands and limits as everything else.

## Automation

See `docs/automation.md`: the MCP server (stdio, MCP 2026-07-28 with the 2025-11-25 fallback)
and the control channel (JSON lines on 127.0.0.1 with a per-run token) that lets the MCP server
drive the open window.

## Layers

`cargo xtask layers` enforces: core (0) → api, library, claude, platform (1) → engine (2) →
automation (3) → ui-egui (4) → apps. egui, eframe, winit and rfd only from layer 4 up.
