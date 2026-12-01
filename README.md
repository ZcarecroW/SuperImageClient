<p align="center"><img src="assets/app-icon/superimage-128.png" width="96" alt="SuperImage Studio icon"></p>

# SuperImage Studio

A fast, native desktop studio for the [supermachine.art](https://supermachine.art) image and
video API — with a searchable local library, a job queue, comparison grids, and Claude as your
prompt partner. Windows, macOS and Linux. Written in Rust (egui), no Electron.

> Unofficial client. You need a Supermachine account with API access (Master plan, or a
> Lifetime Deal 3X or above) and its API key (supermachine.art → Profile → API).

## What it does

**Create**
- 115+ models: classic credit models (with sizes, steps, guidance, sampler, LoRA styles,
  consistent characters, image-to-image), premium gem models and video models (their
  own forms, built from each model's schema).
- Exact prices before you spend, a confirmation above your threshold, daily and session budgets.
- **Batch** with `{red|blue|green}` alternatives and `__wildcard__` lists, repeats with new seeds.
- **X/Y grids**: compare models, seeds, guidance, steps, sizes, samplers, styles or prompt words
  side by side, with one shared seed so only the compared setting changes.
- Presets, a snippet library, variations, remix of any result.

**Library**
- Every result is downloaded with its settings (also embedded in the PNG), searchable by
  prompt, title, tags and notes; ratings, favourites, tags, notes.
- Family view (image → upscale → edit), compare 2-4 images or before/after with a slider,
  export as ZIP with JSON sidecars or as a contact sheet.
- Browse your Supermachine cloud gallery, folders and videos; import, organise and delete.

**Tools** — upscale (up to 4×), remove background, face swap, edit by instruction, reimagine
with Flux, image to prompt; drag & drop and paste anywhere; watch folders that process new
images automatically.

**Claude** (through your local [Claude Code](https://claude.com/claude-code) CLI — no extra API
key): idea → prompts (any language), improve and translate prompts, review a result and suggest
a better prompt, auto-tag your library, recommend models, plan storyboards, a chat beside your
work, and a **creative director** agent that generates, reviews and iterates on its own within
a budget. Features that send images to Claude are off until you switch them on.

**Automation** — every action is a command: the command palette (Ctrl+K), the `superimage-cli`
command line, and an **MCP server** so Claude Code can generate, search your library and drive the
window:

```sh
claude mcp add --scope user superimage -- superimage-cli mcp
```

## Install

Download the installer for your system from
[Releases](https://github.com/ZcarecroW/SuperImageClient/releases): `.msi` (Windows), `.dmg`
(macOS, universal), `.AppImage` / `.deb` / `.tar.gz` (Linux). The builds are not code-signed yet:
Windows SmartScreen and macOS Gatekeeper ask once (macOS: right-click → Open). The app can
update itself from GitHub Releases; downloads are checked against `SHA256SUMS.txt` (this guards
against broken downloads, not against a compromised release).

On first start, paste your API key. It is stored in the system keychain (Windows Credential
Manager, macOS Keychain, Linux Secret Service), never in a file. `SUPERIMAGE_API_KEY` overrides
it for scripts.

## Command line

```sh
superimage-cli account
superimage-cli models --kind classic
superimage-cli generate --model "Supermachine General" --prompt "a red fox in snow, watercolor" --size 512x512 --out ./out
superimage-cli tool upscale "#12" --set factor=2
superimage-cli search fox
superimage-cli commands            # every command; `superimage-cli run <id> --params '{…}'` runs one
superimage-cli mcp                 # MCP server on stdio (drives the running app if it is open)
```

## Build from source

Rust 1.95 or newer (stable).

```sh
cargo run -p superimage            # the app
cargo run -p superimage-cli -- --help
cargo xtask ci                     # format, layer check, clippy -D warnings, tests
```

Linux needs a C compiler and `pkg-config`; the window libraries (X11/Wayland, GL, xkbcommon) are
loaded at run time.

## Licence

SuperImage Studio is free software under the **GNU General Public License v3.0 or later**
(`LICENSE`): you may use, study, share and change it; if you distribute it or a changed
version, you must publish the full source under the same licence.

Bundled assets keep their own licences (see `ATTRIBUTION.md`): the Inter, Archivo and Geist Mono
fonts (SIL OFL 1.1), and **Nucleo icons, which are not open source** and are used under the
project owner's Nucleo licence — forks that redistribute the app need their own licence or must
replace them. The interface follows the ArtCraft "Studio" look; it is not affiliated with
ArtCraft or Supermachine.
