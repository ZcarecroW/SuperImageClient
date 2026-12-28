# Working on SuperImage Studio

Read `docs/SPEC.md` (what the app does) and `docs/architecture.md` (how) first. Project skills
in `.claude/skills/` hold verified, current knowledge of the Supermachine API and of the crate
versions used here (ureq 3, rusqlite 0.44, image 0.25, zip 9, keyring 4, resvg 0.51, jiff 1, the MCP
2026-07-28 protocol, Claude Code headless, release packaging): read the one you need before
changing that area — the versions are newer than most training data.

## Layout

```text
crates/core        L0  model: API types, the form (draft), wildcards, grids, costs, budgets,
                       jobs, library records, settings, PNG text chunks. No I/O.
crates/api         L1  Supermachine HTTP client (rate limits, retries), GitHub updates, MockApi
crates/library     L1  files + thumbnails + SQLite/FTS5 index, spending, model notes, export
crates/claude      L1  Claude Code CLI runner (headless), prompts and parsers per feature
crates/platform    L1  keychain, app folders, notifications, image clipboard, open/reveal
crates/engine      L2  Session (workspace + undo, selection, settings), command registry,
                       queue runner thread, background tasks, planning (batch, grid, showcase)
crates/automation  L3  MCP server (stdio, dual-era), control channel into the running app
crates/ui-egui     L4  the egui shell: theme tokens, widgets, Nucleo icons, pages
apps/superimage        desktop binary (window, control server, file pickers)
apps/superimage-cli    CLI and `mcp` entry point
xtask                  `cargo xtask ci | layers | icons`
```

## Rules

- **Every change is a command.** Panels call `app.run(id, params)`; the CLI and MCP reach the
  same commands. Write the command first (`crates/engine/src/commands/*`: stable id, label,
  group, help, params text, `enabled` with a reason, `run`), then the panel. Ids never change.
  The params text names every parameter: requests from outside may use no other.
- **The UI thread never blocks**: network, disk-heavy and process work runs in the queue runner
  or a background task and reports through `Session::pump`.
- **Money is explicit**: anything that spends goes through `generate::guard` (balance, budgets,
  confirmation threshold). Never retry a POST after a 5xx (it may have been charged).
- **No secrets** in files, logs, fixtures or commits. The test key for live tests is read from a
  file named by an environment variable and never printed.
- **Studio look via tokens**: no colour or size literals outside `theme.rs`; house widgets from
  `widgets.rs`; only the bundled Nucleo icons (`icons.rs`; at most 100 Nucleo files may be in
  this public repository — there are 100 now: none more fits; replace one to add one).
- **Self-explanatory UI**: every non-obvious control gets an "i" hint; advanced settings are
  collapsed; empty states say what to do.
- **Accessibility**: every control has a distinct accessible name (kittest fails otherwise),
  works from the keyboard and shows focus.
- **Never crash**: no `unwrap`/`expect`/`panic` outside tests, no `unsafe`. Commands run under a
  panic guard.
- Tests guard real regressions and must be able to fail; assert relations, not chosen values.

## Checks

```sh
cargo xtask ci        # fmt --check, layers, clippy --all-targets -D warnings, tests, tidy
cargo xtask tidy      # only the last step: removes the folders tests left in %TEMP%
SUPERIMAGE_SNAPSHOT_DIR=shots cargo test -p superimage-ui-egui --test snapshot -- --ignored   # look at every page
SUPERIMAGE_LIVE_KEY_FILE=<file> cargo test -p superimage-api --test it -- --ignored         # free live API calls
```

Report what ran and what did not; a check that did not run is not a pass.
