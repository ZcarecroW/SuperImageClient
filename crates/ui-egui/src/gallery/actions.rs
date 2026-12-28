//! What can be done with pictures, the same everywhere: the details panel, the context menu,
//! the bulk bar of a multi-selection and the keyboard all call [`run`]. Each action says why it
//! cannot run instead of silently doing nothing ([`check`]).
//!
//! Cloud pictures are not on this computer. Actions that need a file (copy, open with) first
//! download them with `cloud.download` into the app's cache and finish when the task does
//! ([`Waiting`], [`pump`]).

use std::path::PathBuf;
use std::sync::mpsc::TryRecvError;

use egui::Ui;
use serde_json::{Value, json};
use superimage_core::remote::{FieldKind, ModelKind};
use superimage_core::request::ToolKind;
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskId};

use super::{Item, Key, Source, cloud_id, local_id};
use crate::app::{App, Dialog};
use crate::icons::Icon;

/// Saves pictures into a folder with names from the file-name template (`docs/ux-overhaul.md`).
pub const LIBRARY_SAVE_TO: &str = "library.saveTo";
/// Downloads cloud pictures into a folder or the library.
pub const CLOUD_DOWNLOAD: &str = "cloud.download";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    ViewLarge,
    Compare,
    SaveTo,
    Copy,
    CopyPrompt,
    OpenWith,
    ShowInFolder,
    UseValues,
    UseAsReference,
    Variations,
    Upscale,
    RemoveBackground,
    Import,
    Delete,
}

impl Action {
    /// The order of the menus and the details panel, grouped: view, get out, reuse, organise.
    pub const MENU: [&[Action]; 4] = [
        &[Action::ViewLarge, Action::Compare, Action::ShowInFolder],
        &[Action::SaveTo, Action::Copy, Action::CopyPrompt, Action::OpenWith],
        &[Action::UseValues, Action::UseAsReference, Action::Variations, Action::Upscale, Action::RemoveBackground, Action::Import],
        &[Action::Delete],
    ];

    pub fn label(self) -> &'static str {
        match self {
            Action::ViewLarge => "View large",
            Action::Compare => "Compare",
            Action::SaveTo => "Save to…",
            Action::Copy => "Copy",
            Action::CopyPrompt => "Copy prompt",
            Action::OpenWith => "Open with…",
            Action::ShowInFolder => "Show in folder",
            Action::UseValues => "Use its settings",
            Action::UseAsReference => "Use as reference",
            Action::Variations => "Variations",
            Action::Upscale => "Upscale ×2",
            Action::RemoveBackground => "Remove background",
            Action::Import => "Import to library",
            Action::Delete => "Delete…",
        }
    }

    /// What the action does, for tooltips and the "i" hints.
    pub fn help(self) -> &'static str {
        match self {
            Action::ViewLarge => "Opens the large view: zoom with the wheel, arrows for the next picture, Esc to close (Space).",
            Action::Compare => "Shows two pictures side by side or over each other with a slider.",
            Action::SaveTo => "Saves copies into a folder you choose, named by your file-name template. Nothing is overwritten.",
            Action::Copy => {
                "One picture is copied as an image (paste it into an editor); several are copied as files (paste them into a folder) (Ctrl+C)."
            }
            Action::CopyPrompt => "Copies the prompt as text.",
            Action::OpenWith => "Opens the picture in another program on this computer.",
            Action::ShowInFolder => "Opens the folder that holds the file, with the file selected.",
            Action::UseValues => "Loads its prompt, model, size, seed and settings into Create, to make more like it.",
            Action::UseAsReference => "Puts the picture into Create as the reference image, where the chosen model takes one.",
            Action::Variations => "Makes it again with the same settings and 4 new seeds (costs credits).",
            Action::Upscale => "Makes a larger copy with twice the width and height (costs credits).",
            Action::RemoveBackground => "Makes a copy with a transparent background (costs credits).",
            Action::Import => "Downloads the picture into the library on this computer.",
            Action::Delete => "Deletes the picture. Library pictures go to the recycle bin; cloud deletions cannot be undone.",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Action::ViewLarge => Icon::Expand,
            Action::Compare => Icon::Compare,
            Action::SaveTo => Icon::Download,
            Action::Copy | Action::CopyPrompt => Icon::Copy,
            Action::OpenWith => Icon::OpenExternal,
            Action::ShowInFolder => Icon::Folder,
            Action::UseValues => Icon::Create,
            Action::UseAsReference => Icon::Library,
            Action::Variations => Icon::Dice,
            Action::Upscale => Icon::Expand,
            Action::RemoveBackground => Icon::Tools,
            Action::Import => Icon::Download,
            Action::Delete => Icon::Trash,
        }
    }
}

/// An action waiting for a task (a download) to finish.
pub struct Waiting {
    pub task: TaskId,
    pub action: Action,
    pub count: usize,
}

/// Whether `action` can run on `items`; the error says why not, in words for a tooltip.
pub fn check(action: Action, items: &[Item]) -> Result<(), &'static str> {
    if items.is_empty() {
        return Err("Select a picture first: click it, Ctrl+click or Shift+click for more.");
    }
    let one = items.len() == 1;
    let ready = items.iter().all(Item::ready);
    let local = items.iter().all(|item| item.source() == Source::Local);
    let cloud = items.iter().all(|item| item.source() == Source::Cloud);
    match action {
        Action::ViewLarge | Action::SaveTo | Action::Copy if !ready => Err("A picture is still being made."),
        Action::ViewLarge | Action::SaveTo | Action::Copy => Ok(()),
        Action::Compare if items.len() != 2 => Err("Select exactly two pictures to compare."),
        Action::Compare if !ready => Err("A picture is still being made."),
        Action::OpenWith | Action::UseValues | Action::UseAsReference | Action::Upscale | Action::RemoveBackground | Action::CopyPrompt if !one => {
            Err("Select one picture.")
        }
        Action::OpenWith | Action::UseAsReference | Action::Upscale | Action::RemoveBackground if !ready => Err("The picture is still being made."),
        Action::CopyPrompt if items[0].prompt().trim().is_empty() => Err("This picture has no prompt."),
        Action::ShowInFolder if !local => Err("Cloud pictures are not on this computer. Save or import them first."),
        Action::Import if !cloud => Err("Only cloud pictures can be imported; library pictures are here already."),
        Action::Import if !ready => Err("A picture is still being made."),
        Action::Delete if !local && !cloud => Err("Select library pictures or cloud pictures, not both."),
        Action::Variations if !one => Err("Select one picture."),
        Action::Variations => match &items[0] {
            Item::Local(image) if image.params.get("draft").is_some() => Ok(()),
            Item::Local(_) => Err("This picture has no stored settings (it was imported)."),
            Item::Cloud(_) => Err("Only library pictures keep their settings. Import it first."),
        },
        Action::UseAsReference | Action::Upscale | Action::RemoveBackground if items[0].is_video() => Err("This works on pictures, not videos."),
        _ => Ok(()),
    }
}

/// The local ids and the cloud ids of `items`.
fn split(items: &[Item]) -> (Vec<i64>, Vec<String>) {
    let keys: Vec<Key> = items.iter().map(Item::key).collect();
    let local = keys.iter().filter_map(local_id).map(|id| id.0).collect();
    let cloud = keys.iter().filter_map(cloud_id).map(|id| id.to_string()).collect();
    (local, cloud)
}

/// The image reference a command takes for one picture: a library id or the cloud URL.
fn image_param(item: &Item) -> Value {
    match item {
        Item::Local(image) => json!(image.id.0),
        Item::Cloud(_) => json!(item.url().unwrap_or_default()),
    }
}

/// Runs `action` on `items`. `order` is the grid the pictures came from (the large view steps
/// through it); pass the items themselves when there is no grid.
pub fn run(app: &mut App, ui: &Ui, action: Action, items: &[Item], order: &[Key]) {
    if let Err(reason) = check(action, items) {
        app.toast(NoticeKind::Info, action.label().trim_end_matches('…'), reason);
        return;
    }
    let (local, cloud) = split(items);
    match action {
        Action::ViewLarge => {
            let start = items[0].key();
            let order = if order.contains(&start) { order.to_vec() } else { items.iter().map(Item::key).collect() };
            super::lightbox::open(app, order, start);
        }
        Action::Compare => super::lightbox::compare(app, items[0].key(), items[1].key()),
        Action::SaveTo => save_to(app, &local, &cloud, None),
        Action::Copy => copy(app, ui, items),
        Action::CopyPrompt => {
            ui.ctx().copy_text(items[0].prompt().to_owned());
            app.toast(NoticeKind::Success, "Copied", "The prompt is on the clipboard.");
        }
        Action::OpenWith => match items[0].path(app) {
            Some(path) => open_with(app, &path),
            None => download_then(app, &cloud, Action::OpenWith),
        },
        Action::ShowInFolder => {
            let paths: Vec<PathBuf> = items.iter().filter_map(|item| item.path(app)).collect();
            reveal(app, &paths);
        }
        Action::UseValues => use_values(app, &items[0]),
        Action::UseAsReference => use_as_reference(app, image_param(&items[0])),
        Action::Variations => {
            app.run(c::GENERATE_VARIATIONS, json!({"id": local[0], "count": 4}));
        }
        Action::Upscale => {
            app.run(c::TOOL_RUN, json!({"tool": "upscale", "image": image_param(&items[0]), "settings": {"factor": 2.0}}));
        }
        Action::RemoveBackground => {
            app.run(c::TOOL_RUN, json!({"tool": "removeBackground", "image": image_param(&items[0])}));
        }
        Action::Import => {
            if let Some(task) = app.run_task(c::CLOUD_IMPORT, json!({"ids": cloud})) {
                app.toast(NoticeKind::Info, "Importing", format!("{} into the library.", crate::widgets::count(cloud.len(), "picture", "pictures")));
                app.gallery.waiting.push(Waiting { task, action: Action::Import, count: cloud.len() });
            }
        }
        Action::Delete => {
            if local.is_empty() {
                let ids = cloud.into_iter().map(superimage_core::RemoteId::from).collect();
                app.dialog = Some(Dialog::ConfirmCloudDelete { ids, videos: false });
            } else {
                app.dialog = Some(Dialog::ConfirmDelete { ids: local.into_iter().map(superimage_core::ImageId).collect(), cloud: false });
            }
        }
    }
}

/// Whether the form's model takes a picture (a start image or a picture field of its own).
pub fn takes_reference(app: &App) -> bool {
    app.session.draft_model().is_some_and(|model| match model.kind() {
        ModelKind::Classic => model.capabilities.img2img,
        _ => model.schema().is_some_and(|schema| schema.inputs.iter().any(|field| field.kind == FieldKind::Dropzone)),
    })
}

/// Puts a picture where the form's model takes one: the start image, or a premium model's first
/// picture field. A model that takes none would leave it out of a paid request without a word.
pub fn use_as_reference(app: &mut App, image: Value) {
    let (slot, append, label) = match app.session.draft_model() {
        Some(model) if model.kind() != ModelKind::Classic => {
            let schema = model.schema().unwrap_or_default();
            let Some(field) = schema.ordered().into_iter().find(|field| field.kind == FieldKind::Dropzone).cloned() else {
                return no_reference(app);
            };
            (field.name.clone(), field.takes_several(), field.label().to_owned())
        }
        Some(model) if !model.capabilities.img2img => return no_reference(app),
        _ => ("img2img".to_owned(), false, "Start image".to_owned()),
    };
    if app.run(c::DRAFT_SET_IMAGE, json!({"slot": slot, "image": image, "append": append})).is_some() {
        app.toast(NoticeKind::Success, "Reference set", format!("Create uses this picture ({label})."));
    }
}

fn no_reference(app: &mut App) {
    let title = app.session.draft_model().map(|model| model.title.clone()).unwrap_or_default();
    app.toast(
        NoticeKind::Info,
        "This model takes no picture",
        format!("{title} works from the prompt only. Choose another model on the Create page, then use the picture as reference."),
    );
}

/// What `action` costs on `items`, for the actions that are paid.
pub fn price(app: &mut App, action: Action, items: &[Item]) -> Option<String> {
    let kind = match action {
        Action::Upscale => ToolKind::Upscale,
        Action::RemoveBackground => ToolKind::RemoveBackground,
        Action::Variations => {
            let [Item::Local(image)] = items else { return None };
            // Not a paid start: with `estimate` nothing is queued.
            let plan = app.session.execute(c::GENERATE_VARIATIONS, &json!({"id": image.id.0, "count": 4, "estimate": true})).ok()?;
            return serde_json::from_value::<superimage_core::Estimate>(plan["estimate"].clone()).ok().map(|estimate| estimate.describe());
        }
        _ => return None,
    };
    Some(superimage_core::cost::tool(kind).describe())
}

/// "Use its settings": a library picture loads everything it was made with; a cloud picture
/// brings what the gallery knows (model, prompt, size, seed, steps, guidance).
fn use_values(app: &mut App, item: &Item) {
    let done = match item {
        Item::Local(image) => app.run(c::DRAFT_FROM_IMAGE, json!({"id": image.id.0})).is_some(),
        Item::Cloud(image) => {
            let mut values = json!({"prompt": image.prompt, "negativePrompt": image.negative_prompt, "width": image.width, "height": image.height});
            if let Some(seed) = image.seed {
                values["seed"] = json!(seed);
            }
            if app.session.catalog().find(&image.model).is_some() {
                values["model"] = json!(image.model);
            }
            if let Some(steps) = image.steps {
                values["steps"] = json!(steps.round() as u32);
            }
            if let Some(guidance) = image.guidance {
                values["guidance"] = json!(guidance);
            }
            app.run(c::DRAFT_SET, values).is_some()
        }
    };
    if done {
        app.toast(NoticeKind::Success, "Settings loaded", "Create has this picture's settings. Change what you like and generate.");
    }
}

/// Saves into `folder`, or asks for one.
fn save_to(app: &mut App, local: &[i64], cloud: &[String], folder: Option<String>) {
    let folder_text = match folder {
        Some(folder) => folder,
        None => {
            let Some(pick) = app.platform.pick_folder.as_ref() else {
                app.toast(NoticeKind::Info, "Save to", "Choosing a folder is not available here.");
                return;
            };
            let Some(folder) = pick() else { return };
            folder.display().to_string()
        }
    };
    if !local.is_empty()
        && let Some(task) = app.run_task(LIBRARY_SAVE_TO, json!({"ids": local, "folder": folder_text}))
    {
        app.gallery.waiting.push(Waiting { task, action: Action::SaveTo, count: local.len() });
    }
    if !cloud.is_empty()
        && let Some(task) = app.run_task(CLOUD_DOWNLOAD, json!({"ids": cloud, "folder": folder_text}))
    {
        app.toast(
            NoticeKind::Info,
            "Downloading",
            format!("{} to {folder_text}.", crate::widgets::count(cloud.len(), "cloud picture", "cloud pictures")),
        );
        app.gallery.waiting.push(Waiting { task, action: Action::SaveTo, count: cloud.len() });
    }
}

fn copy(app: &mut App, ui: &Ui, items: &[Item]) {
    if items.iter().any(|item| item.source() == Source::Cloud) {
        let (_, cloud) = split(items);
        download_then(app, &cloud, Action::Copy);
        return;
    }
    if let [Item::Local(image)] = items {
        let (library, image) = (app.session.library().clone(), image.clone());
        copy_pixels(app, ui, move || library.image_rgba(&image, COPY_SIDE).map_err(|error| error.to_string()));
        return;
    }
    let paths: Vec<PathBuf> = items.iter().filter_map(|item| item.path(app)).collect();
    copy_files(app, &paths);
}

/// Longest side of a picture on the clipboard.
const COPY_SIDE: u32 = 4096;

/// Puts one picture on the clipboard as an image. `read` runs on its own thread: a large picture
/// takes a moment to decode, and a library on a network drive may not answer. [`pump`] finishes it.
fn copy_pixels(app: &mut App, ui: &Ui, read: impl FnOnce() -> Result<superimage_library::Rgba, String> + Send + 'static) {
    let (sender, receiver) = std::sync::mpsc::channel();
    let repaint = ui.ctx().clone();
    let spawned = std::thread::Builder::new().name("superimage-copy".into()).spawn(move || {
        let _ = sender.send(read().map(|rgba| egui::ColorImage::from_rgba_unmultiplied([rgba.width as usize, rgba.height as usize], &rgba.pixels)));
        repaint.request_repaint();
    });
    match spawned {
        // Only the newest copy counts: an older one must not replace it on the clipboard.
        Ok(_) => app.gallery.copying = Some(receiver),
        Err(error) => app.toast(NoticeKind::Error, "Couldn't copy the picture", error.to_string()),
    }
}

/// Takes in the picture a copy has read.
fn finish_copy(app: &mut App, ui: &Ui) {
    let Some(receiver) = &app.gallery.copying else { return };
    let result = match receiver.try_recv() {
        Ok(result) => result,
        Err(TryRecvError::Empty) => return,
        Err(TryRecvError::Disconnected) => Err("The picture could not be read.".to_owned()),
    };
    app.gallery.copying = None;
    match result {
        Ok(picture) => {
            ui.ctx().copy_image(picture);
            app.toast(NoticeKind::Success, "Copied", "The picture is on the clipboard. Paste it into an editor or a chat.");
        }
        Err(error) => app.toast(NoticeKind::Error, "Couldn't copy the picture", error),
    }
}

/// Puts files on the clipboard, so they paste into a folder.
fn copy_files(app: &mut App, paths: &[PathBuf]) {
    if !app.platform.desktop {
        return;
    }
    match super::os::copy_files(paths) {
        Ok(()) => app.toast(
            NoticeKind::Success,
            "Copied",
            format!("{} on the clipboard. Paste into a folder to copy.", crate::widgets::count(paths.len(), "file", "files")),
        ),
        Err(error) => app.toast(NoticeKind::Error, "Couldn't copy the files", error),
    }
}

fn open_with(app: &mut App, path: &std::path::Path) {
    if !app.platform.desktop {
        return;
    }
    if let Err(error) = super::os::open_with_chooser(path) {
        app.toast(NoticeKind::Error, "Couldn't open the file", error);
    }
}

fn reveal(app: &mut App, paths: &[PathBuf]) {
    if !app.platform.desktop || paths.is_empty() {
        return;
    }
    if let Err(error) = super::os::reveal(paths) {
        app.toast(NoticeKind::Error, "Couldn't show the folder", error);
    }
}

/// Downloads cloud pictures into the app's cache, then runs `action` on the files.
fn download_then(app: &mut App, cloud: &[String], action: Action) {
    let folder = app.cache_dir.join("files").display().to_string();
    if let Some(task) = app.run_task(CLOUD_DOWNLOAD, json!({"ids": cloud, "folder": folder, "template": "{id}"})) {
        app.toast(NoticeKind::Info, "Downloading", format!("{} from the cloud first.", crate::widgets::count(cloud.len(), "picture", "pictures")));
        app.gallery.waiting.push(Waiting { task, action, count: cloud.len() });
    }
}

/// Finishes actions whose downloads are done. Call once per frame.
pub fn pump(app: &mut App, ui: &Ui) {
    finish_copy(app, ui);
    if app.gallery.waiting.is_empty() {
        return;
    }
    let mut still = Vec::new();
    for waiting in std::mem::take(&mut app.gallery.waiting) {
        let outcome = app.session.task(waiting.task).map(|task| task.outcome.clone());
        match outcome {
            Some(None) => still.push(waiting),
            Some(Some(Ok(answer))) => finished(app, ui, &waiting, &answer),
            // The engine reports failures itself.
            Some(Some(Err(_))) | None => {}
        }
    }
    app.gallery.waiting.extend(still);
}

fn finished(app: &mut App, ui: &Ui, waiting: &Waiting, answer: &Value) {
    let paths: Vec<PathBuf> =
        answer["paths"].as_array().map(|paths| paths.iter().filter_map(Value::as_str).map(PathBuf::from).collect()).unwrap_or_default();
    match waiting.action {
        Action::SaveTo => {
            let folder = answer["folder"]
                .as_str()
                .map(str::to_owned)
                .or_else(|| paths.first().and_then(|path| path.parent()).map(|dir| dir.display().to_string()));
            let body = match folder {
                Some(folder) => format!("{} of {} saved in {folder}.", paths.len(), crate::widgets::count(waiting.count, "picture", "pictures")),
                None => format!("{} of {} saved.", paths.len(), crate::widgets::count(waiting.count, "picture", "pictures")),
            };
            report(app, "Saved", body, answer);
        }
        Action::Import => {
            let imported = answer["imported"].as_array().map_or(0, Vec::len);
            let mut body = format!("{} now in the library.", crate::widgets::count(imported, "picture", "pictures"));
            let skipped = answer["skipped"].as_u64().unwrap_or(0);
            if skipped > 0 {
                body.push_str(&format!(" Already there: {skipped}."));
            }
            report(app, "Imported", body, answer);
        }
        Action::Copy => match paths.as_slice() {
            [] => app.toast(NoticeKind::Error, "Couldn't copy the picture", "It could not be downloaded."),
            [one] => {
                let path = one.clone();
                copy_pixels(app, ui, move || {
                    let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
                    superimage_library::decode_rgba(&bytes, COPY_SIDE).map_err(|error| error.to_string())
                });
            }
            _ => copy_files(app, &paths),
        },
        Action::OpenWith => {
            if let Some(path) = paths.first() {
                open_with(app, path);
            }
        }
        _ => {}
    }
}

/// Says how it went, and what failed: "3 of 5 saved" alone does not tell why.
fn report(app: &mut App, title: &str, mut body: String, answer: &Value) {
    let errors: Vec<&str> = answer["errors"].as_array().map(|errors| errors.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
    if errors.is_empty() {
        app.toast(NoticeKind::Success, title, body);
    } else {
        body.push_str(&format!(" {} failed: {}", errors.len(), errors.join("; ")));
        app.toast(NoticeKind::Error, format!("{title} with problems"), body);
    }
}

/// Where to save: the recently used folders, then "Choose a folder…".
pub fn save_menu(app: &mut App, ui: &mut Ui, items: &[Item]) {
    let (local, cloud) = split(items);
    let recent = app.session.settings().export.recent_folders.clone();
    for folder in recent {
        let name = std::path::Path::new(&folder).file_name().map_or_else(|| folder.clone(), |name| name.to_string_lossy().into_owned());
        if ui.button(&name).on_hover_text(&folder).clicked() {
            save_to(app, &local, &cloud, Some(folder));
            ui.close();
        }
    }
    ui.separator();
    if ui.button("Choose a folder…").clicked() {
        ui.close();
        save_to(app, &local, &cloud, None);
    }
}

/// The actions as menu entries (context menu, the large view's menu): grouped, each disabled
/// with its reason when it cannot run.
pub fn menu(app: &mut App, ui: &mut Ui, items: &[Item], order: &[Key]) {
    for (index, group) in Action::MENU.iter().enumerate() {
        if index > 0 {
            ui.separator();
        }
        for &action in group.iter() {
            if action == Action::Import && items.iter().all(|item| item.source() == Source::Local) {
                continue;
            }
            if action == Action::ShowInFolder && items.iter().all(|item| item.source() == Source::Cloud) {
                continue;
            }
            let allowed = check(action, items);
            if action == Action::SaveTo && allowed.is_ok() && !app.session.settings().export.recent_folders.is_empty() {
                ui.menu_button("Save to", |ui| save_menu(app, ui, items));
                continue;
            }
            let mut button = egui::Button::new(action.label());
            // Money is explicit: a paid action says what it costs before the click.
            if allowed.is_ok()
                && let Some(price) = price(app, action, items)
            {
                button = button.shortcut_text(price);
            }
            let response = ui.add_enabled(allowed.is_ok(), button);
            let response = match allowed {
                Ok(()) => response.on_hover_text(action.help()),
                Err(reason) => response.on_disabled_hover_text(reason),
            };
            if response.clicked() {
                run(app, ui, action, items, order);
                ui.close();
            }
        }
    }
}
