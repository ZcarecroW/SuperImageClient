# Rules for changes in this repository

SuperImage Studio is a native desktop app in pure Rust (egui/eframe), a headless CLI over the same engine, and nothing else: no handwritten JavaScript or TypeScript, no Tauri, Electron or web view.

## Layout

```text
crates/ core (L0) | engine (L1) | ui-egui (L2)
apps/   superimage (desktop) | superimage-cli (headless)
xtask/  ci | layers
```

A crate depends only on strictly lower layers, and nothing below `ui-egui` uses egui, eframe, winit or rfd. Register a new crate in `xtask/src/main.rs` (`LAYERS`).

## Conventions

1. **Every change to the document is an engine command.** Add a `CommandSpec` with its `run` function in `crates/engine/src/commands.rs`, and one line in `crates/ui-egui/src/menus.rs` if it belongs in a menu. Panels call `app.run(id, params)`; they never touch the document. A command run with no parameters uses defaults and never opens a dialog: it acts on the session's selection.
2. **Command ids are stable API.** Rename labels freely, never ids. UI-only commands (file pickers, appearance, language, quitting) start with `ui.` and live in `crates/ui-egui/src/menus.rs`.
3. **One gesture, one undo step.** A drag or a typing run is `begin_gesture` … `commit_gesture`; Escape is `cancel_gesture`.
4. **Colours and sizes come from `theme::Tokens`.** No colour literal and no bare size outside `theme.rs`. A dimension of one widget's own drawing is a named, doc-commented `const` in its file.
5. **Text goes through `tr("English text")`.** The English text is the key. Feature changes add English only. The language is one setting per process: UI tests run in English and none switches it.
6. **Every control has a role and a name** in the accessibility tree, works by keyboard, and shows focus. The UI tests keep kittest's accessibility check on.
7. **Non-test code does not panic** and has no `unsafe`. Files and command parameters are untrusted: check sizes and ranges before trusting them; a parser never panics or hangs.
8. **Do not present partial or placeholder behaviour as success.** Say what is missing, in the UI and in CLI results.
9. **Tests earn their place.** Test logic with room for mistakes (state machines, formats, gestures) and bugs that were hard to find. Do not test wiring, defaults or library behaviour. Assert relations, not exact values, with inputs that differ from the defaults so the test can fail. A crash fix adds its input to the hostile-input sweep. One integration binary per crate: `tests/it/main.rs`.
10. **Every asset is our own or under a listed licence**, recorded in `ATTRIBUTION.md` in the same change. No other product's code, icons, wording or trademarked feature names.

## Checks

```sh
cargo xtask ci                                   # before calling work done
cargo test -p <crate>                            # while working
cargo clippy -p <crate> --all-targets -- -D warnings
```

Report what ran and what did not; a check that did not run is not a pass. Fix what a lint reports instead of silencing it.
