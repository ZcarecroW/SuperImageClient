# SuperImage Studio: product specification

SuperImage Studio is an unofficial, open-source desktop client for the
[supermachine.art](https://supermachine.art) image and video generation API. It runs on Windows,
macOS and Linux, is written in Rust with egui (ArtCraft style, Studio look) and is English only.

This file records what the app does and why. `docs/architecture.md` says how it is built.

## Principles

- **Self-explanatory.** Every non-obvious control has an "i" hint that explains it on hover.
  Defaults are sensible; advanced settings sit behind expanders and the Settings page, so the
  window never looks overloaded.
- **Everything configurable**, nothing required: the app works with only an API key.
- **Scriptable.** Every action is an engine command, reachable from menus, the command palette,
  the CLI and the MCP server (for Claude Code).
- **Honest about money.** Credits and gems are shown before anything is spent; budgets and a
  confirmation threshold protect the user.
- **Token-aware.** Claude features that send images (critique, auto-tagging) are opt-in; images
  are downscaled before they are sent.

## Feature list

### Accounts

- Several **profiles** (name + API key). The key is typed in the app, validated with `GET /user`,
  and stored in the OS keychain (Windows Credential Manager, macOS Keychain, Linux Secret
  Service). Never in files or logs. `SUPERIMAGE_API_KEY` overrides for scripts and CI.
- Balance chips (credits, gems, plan) in the title bar, refreshed after each job.

### Create

- **Model picker** with search, favourites first, recently used, model cards.
- **Classic form** (credit models): prompt, negative prompt, resolution chips from the model's
  list with credit cost, count 1-4, seed (random/fixed, lock), steps and guidance within the
  model's range, sampler (Supermachine's 14), LoRA style (`style` + trigger words), character
  (embed code), img2img (image + strength), options (tiling, face enhance, prompt enhance),
  target folder. ControlNet is documented by the API but every request is refused ("no
  matching generation method"), so it is not offered (`CONTROLNET_AVAILABLE`).
- **Per-model limits the API does not list**: a model that renders fewer images per request
  (Vega: 2) has larger requests split into several (seeds continue, no picture twice); the limit
  is learned from the API's answer and kept with the catalog. A listed model the API answers
  "model not found" for is marked unavailable until the models are refreshed.
- **Schema form** (GEM image and video models): a form generated from the model's `inputSchema`
  (text, textarea, number, slider, boolean, dropdown, multi-select, image drop zones), gem cost
  from multipliers.
- **Modes**: Single, Batch (wildcards / prompt matrix, N variations), Grid (X/Y comparison).
  - Wildcards: `{red|green|blue}` alternatives and `__name__` lists from the snippet library;
    matrix mode expands every combination (capped), random mode samples N.
  - X/Y grid: axes over model, seed, guidance, steps, resolution, sampler, style, or prompt
    search/replace; results shown as a labelled grid and exportable as one contact sheet.
- **Presets**: save the whole form (or parts) as a named preset; apply with one click.
- **Snippet library**: reusable prompt fragments (lighting, camera, style, negative lists) in
  categories; insert by click or by typing `/` in the prompt.
- **Cost preview** on the Generate button and beside every other paid action; confirmation above a
  threshold; daily and session budgets that stop the queue (waiting jobs go on hold); a monthly limit from a chosen start day (the billing day, say)
  that warns at 75 % and 90 % and at 100 % lets a paid start through only when the user says
  "this time anyway" in the window (agents cannot). A held key or a double click starts one job,
  and Enter does not answer the question it opened.
- A picture dragged from the grid onto the prompt box becomes the reference picture, where the
  model takes one (a premium model's own picture field too).

### Queue

- Every request is a job: queued → submitting → running → downloading → done / failed /
  cancelled. Writes respect the 10/min budget, polls the 60/min budget (from response headers).
- Pause, resume, cancel, retry, reorder; jobs survive a restart (persisted).
- When Supermachine hangs or is down, the window stays usable and says so (title bar, Queue page).
  Waiting jobs stay in the queue and go on by themselves once it answers again; results that could
  not be downloaded are fetched later. A job that got no answer while it was sent fails with the
  advice to look in the cloud gallery first: it may have been charged.
- A job belongs to the account it was made with; it waits while another one is in use. Retry and
  Run again use the account in use now.
- One window per library. The CLI and a headless MCP server beside it keep to their own jobs.
- Desktop notification (optional sound) when a job or batch finishes while the window is in the
  background.

### Library

- Every result is downloaded automatically into a local library (files + SQLite index), with the
  generation parameters embedded in the PNG (`parameters` text chunk) and stored in the index.
- **Search** (full text over prompt, title, tags, notes), filters (model, kind, rating,
  favourite, tag, date, cloud folder), sort.
- Ratings (0-5), favourite, tags, title, notes.
- **Lineage**: parent/child links (image → upscale → edit …) shown as a family strip.
- **Remix**: load an image's settings into the form; the results join that image's family and
  Supermachine links the new batch to the old one (`previousBatchId`, `previousTaskId` for
  premium models). **Variations** (same settings, new seeds or small changes).
- **Compare**: 2-4 images side by side, or two with a before/after slider.
- **Export**: copy image / prompt, save as, export selection as ZIP (images + JSON sidecars),
  contact sheet PNG.
- **Cloud**: browse the Supermachine gallery, its folders (sorted by date or name) and its
  videos; import pictures and videos into the library; move pictures between folders (only the
  touched folders are asked for again); create/rename/delete folders; delete pictures and videos
  from the gallery (asks first). The API lists only the 10 newest pictures outside folders; the
  app says so.

### Models

- Browser with cards (featured image, title, categories, capability badges, cost range, credits
  or gems) and filters (type, category, capability, favourites).
- Detail: description, resolutions with costs, step/guidance ranges, capabilities, input schema
  (GEM/video), LoRAs and characters (with previews, trigger words, embed codes, "use" buttons,
  narrowed by Supermachine's categories). A premium model can be reloaded on its own
  (`GET /models/gems/id/:id`).
- Own notes, rating and favourite per model; "last used".
- **Showcase**: generate one image per selected model from a test prompt to compare models.

### Tools

- Upscale, remove background, face swap, instruct edit, Flux img2img, image to prompt. Input from
  the one image picker (recent pictures, library search, the Supermachine cloud gallery, a file),
  by drag & drop or paste; output lands in the library with lineage. Create's reference images
  use the same picker.
- **Watch folders**: new images in a folder (optionally its subfolders; polled on network
  drives) are sent through a chosen tool automatically. Results go into the library and/or an
  output folder, named by a file-name template (prefix, suffix or placeholders); the original
  stays, moves into `processed/` or goes to the recycle bin.
- **Wildcard lists**: explained with an example, starter lists (light, style, colours, camera)
  adopted with one click, a live preview of the next prompts, insert into the prompt with one click.

### Claude (through the local Claude Code CLI, `claude -p`)

Each task has its own model setting (defaults in brackets) and can be switched off:

| Task | Default model | Sends images |
|---|---|---|
| Idea → prompts (N prompts for the chosen model, negative prompt, settings hints) | sonnet | no |
| Enhance / rewrite prompt (more detail, shorter, another style, for another model) | sonnet | no |
| Translate prompt to English | haiku | no |
| Critique & iterate (compare result with intent, propose next prompt) | sonnet | yes, opt-in |
| Auto-tag & title library images | haiku | yes, opt-in |
| Model advisor ("which model for …?") | sonnet | no |
| Storyboard / series planner | sonnet | no |
| Chat sidebar (context: current prompt and selected image) | sonnet | optional |
| Creative director agent (plans, generates through the MCP server, reviews, iterates within a credit budget) | opus | yes, opt-in |

Claude calls run without tools, MCP servers or skills unless the task needs them, which keeps a
call around 2k tokens.

### Automation

- `superimage-cli`: account, models, generate, tools, library search/export, queue, commands.
- `superimage-cli mcp`: an MCP server for Claude Code. Headless (works without the app) or
  bridged to the running app (results appear live). Budgets apply to agents too.
  - Agents reach what the window can do: every read, and every change except API keys and
    accounts, Claude's features, watch folders, and the spending settings. Paid work goes through
    typed tools that apply the limits.
  - Deleting from the library sends the files to the recycle bin (for everyone, not only
    agents). Deleting from the Supermachine gallery cannot be undone, so an agent's request
    opens a confirmation in the app window; without the app it is refused.
- Settings → Integrations shows the `claude mcp add` command and can register it.

### Comfort

- Command palette (Ctrl+K) over every command, with shortcuts.
- Drag & drop and paste images anywhere they make sense; copy results to the clipboard.
- Usage statistics: credits and gems per day, model and tool; budget status. Charts are
  egui_plot charts and egui progress bars, not hand-painted ones.
- Appearance: System (the default), Light or Dark, as three icons in the title bar.
- The large view zooms around its middle (wheel, Ctrl+wheel, pinch), never towards the pointer,
  and the arrow keys step through the whole folder or cloud folder it was opened from, loading
  the next batch near the end.
- Self-update from GitHub Releases (checksum-verified), opt-out. A pre-release build (an alpha)
  follows pre-releases, a stable build stable releases only. Automatic by default: a new version
  downloads in the background and installs when the app closes, or at once with "Restart to
  update" in the title bar (the app starts again, and says so if the installation failed); a restart
  waits until the queue is empty.
  Settings → Updates also checks and installs on request.

## Out of scope (for now)

- Account management that needs a web session (key regeneration, purchases).
- Inpainting with masks (the API has no mask endpoint).
- Other interface languages.
