# UX overhaul (decided 2026-12-02)

The user tested the installed 0.1.0 and found it functional but dry and cumbersome. The goals are:
- more compact;
- much more attractive (an "enterprise" creative app, fun to use);
- one consistent way to handle images everywhere;
- no needless trips from page A to B to C.

This file records what was decided in the interview. Implementation follows it in three stages, with a test build installed for the user after each stage.

**Quality bar, set by the user:** no layout defects of any kind. A label never wraps inside a button or chip; it is truncated, with a tooltip, instead. The app is fully responsive and optimised for 1920 × 1080. Every page is checked at 1920 × 1080, at an intermediate size, at the minimum size and at 150 %.

## Stack

- **egui, eframe and egui_kittest 0.38.** The glow renderer stays.
- **egui_extras 0.38:** tables. Its date picker is not used; the budget period uses a house month and day stepper.
- **egui_plot 0.39:** usage charts.
- **egui_commonmark 0.27:** help texts, Claude answers and release notes.
- **drag 2.1:** dragging files out of the window, on Windows and macOS. Linux offers Copy and Show in folder instead.
- **arboard `file_list`:** copying several files.
- **opener 0.9 `reveal`:** showing a file in the file manager.
- **notify 9 with notify-debouncer-full 0.8:** watch folders.
- **Fonts:** Geist Variable and Geist Mono (OFL) replace Inter and Archivo.

The skills for these live in `~/.claude/skills/`:
- `egui-eframe`
- `egui-visual-effects`
- `egui-extras`
- `egui-plot`
- `egui-commonmark`
- `desktop-file-handoff`

## Look: direction B "Studio Glow"

- **Base:** the Studio look, refined.
- **Glow:** a subtle blue ambient glow at the top of the work area.
- **Gradient:** a blue → indigo → violet gradient (with a bevel and a soft coloured shadow) only on the primary Generate button.
- **Shape:** layered soft shadows on floating surfaces (the prompt box, popovers, dialogs). Radii are 6 for controls, 8 for cards and tiles, and 12 for popovers and dialogs.
- **Light and dark variants are both maintained.** The default follows the system.
- **Labels:** section labels are normal small semibold labels in the text face, not mono capitals. Capitals remain only for status badges (DONE, NEW).
- **Font:** Geist Variable for text and headings, with medium weights and negative tracking on headings. Geist Mono, with tabular figures, for numbers.
- **Density:** compact is the default. It is tightened further: a 4 px spacing base, 28 px controls and 24 px small controls.
- **Motion:** subtle (hover 100–150 ms, popovers 200 ms, reveals 250 ms with ease-out), with new images cross-fading in and skeleton shimmer while generating. Settings offer "Reduced", which sets every duration to 0. Idle CPU stays at 0 %.

## Images: one logic everywhere

This applies to Create results, Library "On this computer", Library "Supermachine cloud", the Queue, and the image picker.

- **Click** selects and shows the **image details** in a right-hand panel. **Ctrl+click** adds to the selection, **Shift+click** selects a range, **Ctrl+A** selects all, and **Esc** clears.
- **Double-click, Space or Enter** opens the **large view**: an overlay inside the window.
  - It zooms and pans (wheel zoom around the cursor; double-click toggles fit and 100 %).
  - Arrow keys go to the previous or next image; a filmstrip runs along the bottom and the details panel sits on the right.
  - The backdrop is a blurred copy of the image. Esc closes.
- **Keyboard, Lightroom style:** arrows move, Space opens large, 1–5 set stars, Delete deletes, Ctrl+A selects all, Esc clears.
- **Getting images out,** for one or many images, everywhere:
  - **Save to…:** pick a folder, never overwrite, and offer recently used folders.
  - **Drag** into Explorer or Finder, or another app.
  - **Copy (Ctrl+C):** one image as pixels, several as files.
  - **Open with…** the default program or a chosen one, and **Show in folder**.
- **File names** come from a template with placeholders (`{prompt}`, `{model}`, `{seed}`, `{date}`, `{n}`, …). The default is the start of the prompt, the date and a number, and it can be changed in Settings. Watch folders use the same template system.
- **Detail panel actions:**
  - view large, save, copy, open with, show in folder;
  - **use values:** load the prompt, seed, model and size into Create;
  - use as reference, upscale and the other tools;
  - **compare:** side by side, or overlaid with a slider;
  - rate, move, delete.
- **Drag an image** from the grid, the Library or Explorer **onto the prompt box** to use it as a reference or for img2img.

## Pages

**Create**
- Image details and the large view as above.
- A **hint line** under the image count when a model makes fewer images per job than requested, for example "Vega makes at most 2 at once: 4 images run as 2 jobs". It is driven by the per-model limits, not by a special case for Vega.

**Library**
- **Supermachine cloud** gets the same detail panel and large view as "On this computer".
- **Cache:** cloud images are cached locally, up to a limit (1 GB by default, oldest removed first), and the cache can be cleared in Settings.
- **Download** one image, several images or whole folders, to the Library or to any folder.
- **Cloud sync**, cloud → computer only (the API cannot upload). It is configured per sync connection:
  - **Scope:** all folders or chosen folders.
  - **Target:** the Library (with metadata, folder structure kept) or any folder (plain files, with subfolders mirroring the cloud).
  - **Deletions:** keep local copies, or mirror them to the recycle bin.
  - **Timing:** automatic (at start, every 15 minutes, after each generation, in the background) plus a "Sync now" button with progress.
  - **Rate limit:** it respects the 60 reads per minute.
- **Cloud folder for new images:** the app's own new images go into a cloud folder ("SuperImage Studio" by default, changeable per job in Create). They stay listable, because the API lists only the 10 newest images that are in no folder. Older web images in no folder get a hint to move them into a folder on supermachine.art.

**Models**
- **Sort by newest.** The API has no date. The app ships a start order, copied once from the visible "New" tab on supermachine.art. After that it records when each model first appears, and shows a NEW badge and a "Newest" sort. A request to Supermachine to add a date to the public API will be drafted for the user.
- The details panel groups its information in **accordions**.
- **Long values** (characters, LoRAs …) open **floating in-app panels** when clicked. Several can be open side by side. Each can be moved, its text can be selected, and it has a Copy button. They never appear as OS windows.
- "Copy ID" gets an "i" hint explaining what the id is for (MCP, CLI, support).

**Queue**
- Clicking a job shows its **details in the Queue itself**: prompt, model, parameters, cost, duration, error and images. Actions: run again, load into Create, cancel or retry.
- Clicking an image shows the same image details as everywhere else.
- The Library opens only when asked for.
- The history is designed to look good, not dry.

**Tools**
- **One image picker for everything.** It has tabs for Recent, Library, Supermachine cloud and This computer, with search and thumbnails. You can also drop an image onto the tool or paste one with Ctrl+V. Create's reference images use the same picker.
- **Watch folders.** Each watch folder has:
  - an output folder, in addition to or instead of the Library;
  - renaming by prefix, suffix or a template;
  - a choice of what happens to the original: leave it, move it to `processed/`, or move it to the recycle bin;
  - an option to include subfolders;
  - a network-drive mode that polls every few seconds.
- **Wildcards.** A short explanation with an example. Starter lists (light, style, colours, camera) can be adopted with one click. A live preview reads "your next 4 prompts could look like this…", and a list is inserted into the prompt with one click.

**Claude**
- A start page with one **card per feature**. Each card says what the feature is good for and shows an example result; for instance, a storyboard is six connected scenes of one story in a consistent style. Each card also shows the cost and has a "Try it" button with example data filled in.

**Usage**
- Real charts:
  - budget progress (used of limit, reset date, projection to the period end);
  - spending per day, stacked by model;
  - top models and images (images per model, cost per image);
  - Claude costs by feature.

**Settings**
- **Costs:**
  - A monthly limit that repeats automatically, from a start day: the 1st by default, or any day, such as the billing day.
  - Warnings at 75 % and 90 %.
  - At 100 % nothing paid starts unless the user confirms "this time anyway". MCP agents cannot confirm.
- **Claude:**
  - Features that send images explain how well Claude judges images.
  - This is researched from Anthropic's documentation and written into the hint.
- **Integrations (MCP):**
  - The MCP server reaches everything the UI can do, deleting images and folders included.
  - Local deletions go to the system recycle bin.
  - Cloud deletions are permanent, so they need a confirmation in the app window.
- **Appearance:** compact is the default, plus the "Reduced motion" switch.

## Testing

- Most behaviour is tested against the mock API.
- Live tests on the user's account may spend up to **500 credits** in total for this overhaul.
- Tests run in isolated folders and leave nothing in the user's Pictures folder, settings or keychain.

## Notes for stage 1, found while writing the skills

Moving SuperImage from egui 0.37 to 0.38 (details in the `egui-eframe` skill, `references/migration-0.37-to-0.38.md`):
- `theme.rs`:
  - `code_bg_color` becomes `visuals.code.bg_color`.
  - `visuals.striped` (deprecated) becomes `visuals.grid.striped` and `visuals.table.striped`.
- `app.rs` and `icons.rs`: `ColorImage` fields are private. Use `ColorImage::new`, `.size()` and `.pixels()`.
- `Id::new` is deprecated. Use `Id::unique` or `IdSalt::new`.
- `CollapsingHeader::new` takes atoms. Remembered open or closed states reset once.
- Single-line text fields keep the explicit `.align(Align2::LEFT_CENTER)`.
- **Emoji:** egui 0.38 ships no emoji glyphs by default. Check labels for symbols such as ✓, and turn on eframe's `system_fonts` (or egui's `monochrome_emoji_fonts`).
- **Markdown:**
  - eframe needs its `links` feature, or links in Markdown do not open.
  - The theme's `override_text_color` hides link colour, so clear it in a scope around Markdown.
- **The repo skill `rust-desktop-integrations`** still shows `img.pixels` from 0.37. Update it with the migration.
- **Snapshot tests on Windows:** if parallel snapshot tests crash with an access violation, use `WGPU_BACKEND=vulkan` or `--test-threads=1`.

Before or during stage 1:
- Copy the order of the "New" tab on supermachine.art. Read only the visible text, in the user's Brave through Claude in Chrome.
- Research how well Claude judges images, for the Settings → Claude hint.
- Draft the request asking Supermachine to add a creation date to `/models`.
