# Architecture

## Layers

```text
apps/superimage        apps/superimage-cli        (binaries: arguments, window, platform services)
      |                  |
crates/ui-egui           |              L2  egui shell: tokens, widgets, chrome, menus, panels
      |                  |
crates/engine  <---------+              L1  Session, undo history, command registry
      |
crates/core                             L0  document model, file format
```

A crate depends only on lower layers. `cargo xtask layers` checks it, and checks that nothing below L2 pulls in a UI crate. This is what keeps the engine usable from the CLI, tests and a later web build.

## One way to change the document

```text
panel / menu / shortcut ──app.run(id, params)──┐
superimage-cli run <file> <id> --params {...} ──────┼──> Session::execute ──> CommandSpec.run ──> Session::edit ──> Document
automation client ─────────────────────────────┘                                              (one undo step)
```

- The catalog in `crates/engine/src/commands.rs` is the list of everything the app can do. Each entry has an id, an English label, a menu path, a default shortcut, a parameter description, an `enabled` predicate and a `run` function.
- `Session::edit` snapshots the document, runs the change and records one undo step. An error restores the snapshot. A change that changes nothing leaves no step.
- A gesture (drag, typing run) is `begin_gesture` … `commit_gesture`: one step however many updates it sent. `cancel_gesture` restores the start.
- The selection is the session's (`Session::selected`, the `item.select` command). Commands default to it, so `item.remove` with no parameters removes the selected item. Selecting is not an edit: no undo step, not dirty.
- A disabled command says why: `enabled` returns the reason, and the CLI reports it.
- UI-only actions (file pickers, appearance, language, quit) are `ui.*` ids in `crates/ui-egui/src/menus.rs`. Only these may open a dialog. That file also lists which engine commands appear in which menu.

## The frame

`App` implements `eframe::App`:

- `logic` → `App::step`: restyle on an appearance change, set the language, cancel a gesture on Escape, run shortcuts, guard the close request.
- `ui` → `App::draw`: title bar, options bar, status bar, tool rail, dock, canvas, then dialogs, toasts and the window's resize edges.
- `save`: writes `UiState` (preferences only, never document data).

Tests drive the same two functions through `egui_kittest` and read the accessibility tree.

## Platform services

`Services` holds what only the platform can do (file pickers today). The desktop binary fills it in; tests pass none; a web build would pass browser versions. Panels therefore need no `cfg`.

## Files

- Documents: JSON in an envelope `{ "format", "version", "saved_by", "document" }`. Reading checks size, format, version and item limits before trusting anything, and repairs out-of-range values.
- Saves go through a temporary file beside the destination and a rename, so a crash never leaves half a file.
- Preferences: eframe's storage, key `ui`.
