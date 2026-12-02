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
- **Queue runner**: one thread sends queued jobs within the write budget (10/min) and the
  parallel-jobs setting, polls running batches within the read budget (60/min), downloads the
  results into the library, records spending, and delivers watch folder results (output folder,
  file names, the original). Jobs persist in the library's cache table; after a restart,
  waiting jobs are held until the user resumes.
- **Watch folders** (`engine/src/watch.rs`): one thread owns the OS watchers (notify 9 through
  notify-debouncer-full; polling for network drives) and reports each new picture once, after
  it settled (size stable, no writer, whole, header decodes). The runner keeps it in step with
  the settings; `watch.rescan` lists the folders again when the window regains focus.
- **Tasks**: one-off work (catalog refresh, account, cloud gallery, Claude calls, imports,
  exports) on its own thread, answered with a task id; the result lands in the session.
- **Planning** turns the form into jobs: single, batch (wildcards × repeats), X/Y grid (shared
  seed, cells adapted to each model's sizes), showcase, variations, storyboard shots.
- **Costs** are computed locally from the catalog (`core::cost`); `generate::guard` checks the
  balance, the budgets and the confirmation threshold before anything is queued.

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
