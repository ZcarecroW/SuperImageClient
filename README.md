# SuperImage Studio

A native desktop app in pure Rust (egui/eframe): no Electron, no web view.

```sh
cargo run -p superimage                 # the desktop app
cargo run -p superimage-cli -- commands # everything the app can do, as JSON
cargo xtask ci                     # the gate: format, layers, clippy, tests
```

Render the window to PNG files without opening it (needs a GPU):

```sh
SUPERIMAGE_SNAPSHOT_DIR=shots cargo test -p superimage-ui-egui --test snapshot -- --ignored
```

## Not there yet

- It draws in egui's bundled font and with a handful of line glyphs drawn in code; no interface font or icon set is bundled.
- The file pickers block the window while they are open.
- No installer yet.

## Layout

| Path | Layer | What |
|---|---|---|
| `crates/core` | 0 | Document model and file format. No UI, no I/O beyond bytes. |
| `crates/engine` | 1 | The session: document, undo history, command registry. |
| `crates/ui-egui` | 2 | The egui shell: theme tokens, widgets, window chrome, menus, panels. |
| `apps/superimage` | top | Desktop binary: arguments, window, platform services. |
| `apps/superimage-cli` | top | The engine without a window, for scripts and automation. |
| `xtask` | tool | `cargo xtask ci`, `cargo xtask layers`. |

How the pieces fit: [docs/architecture.md](docs/architecture.md). Rules for changes: [AGENTS.md](AGENTS.md).

## Licence

MIT OR Apache-2.0, at your option. Third-party assets are listed in [ATTRIBUTION.md](ATTRIBUTION.md).
