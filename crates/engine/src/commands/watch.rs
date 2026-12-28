//! Watch folders: folders whose new pictures go through a tool by themselves (`crate::watch`).
//!
//! Each folder names its tool and settings, where results go (the library, an output folder or
//! both, named by a `naming` template), what happens to the original (left, moved into
//! `processed/`, or sent to the recycle bin), whether subfolders count, and whether it is a
//! network drive that is polled.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use superimage_core::settings::{WatchFolder, WatchOriginal};
use superimage_core::{ImageRef, ToolKind, now_millis};

use super::{CommandSpec, Params, always, generate};
use crate::watch::{Delivery, PARAM};
use crate::{CommandError, Notice, Session};

pub const WATCH_ADD: &str = "watch.add";
pub const WATCH_UPDATE: &str = "watch.update";
pub const WATCH_REMOVE: &str = "watch.remove";
pub const WATCH_LIST: &str = "watch.list";
pub const WATCH_RESCAN: &str = "watch.rescan";

const fn spec(id: &'static str, label: &'static str, help: &'static str, params: &'static str, run: super::Run) -> CommandSpec {
    CommandSpec { id, label, group: "Tools", help, shortcut: None, params, query: false, spends: false, enabled: always, run }
}

pub(crate) const SPECS: &[CommandSpec] = &[
    spec(
        WATCH_ADD,
        "Add watch folder",
        "Sends every new picture in a folder through a tool automatically. Results go into the library and/or an output folder (named by a template such as {name}_{tool}); the original can stay, move into processed/ or go to the recycle bin.",
        "{path, tool, settings?, output?, library?, template?, original?, subfolders?, poll?, pollSecs?}",
        add,
    ),
    spec(
        WATCH_UPDATE,
        "Change watch folder",
        "Changes a watch folder: switch it on or off, its tool and settings, where results go, the file names, what happens to originals, subfolders, network polling.",
        "{id, enabled?, path?, tool?, settings?, output?, library?, template?, original?, subfolders?, poll?, pollSecs?}",
        update,
    ),
    spec(WATCH_REMOVE, "Remove watch folder", "Stops watching a folder.", "{id}", remove),
    CommandSpec { query: true, ..spec(WATCH_LIST, "List watch folders", "Every watch folder with its options.", "{}", list) },
    spec(
        WATCH_RESCAN,
        "Look in watch folders now",
        "Lists every watch folder again now, for pictures the system did not report (the app also does this when its window regains focus and every minute).",
        "{}",
        rescan,
    ),
];

fn bad(command: &'static str, name: &'static str, expected: &'static str) -> CommandError {
    CommandError::BadParam { command, name, expected }
}

fn add(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(WATCH_ADD, params);
    let path = p.str("path")?;
    let tool = tool(&p)?.ok_or_else(|| bad(WATCH_ADD, "tool", "upscale, removeBackground, instruct or fluxImg2Img"))?;
    let mut folder = WatchFolder { id: superimage_platform::random_id(), path, tool, added_at: now_millis(), ..WatchFolder::default() };
    apply(&p, &mut folder)?;
    check(WATCH_ADD, &folder, &session.settings.watch_folders, &session.own_folders(), true)?;
    let id = folder.id.clone();
    let mut all = session.settings.clone();
    all.watch_folders.push(folder);
    session.set_settings(all);
    Ok(json!({ "id": id }))
}

fn update(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(WATCH_UPDATE, params);
    let id = p.str("id")?;
    let mut all = session.settings.clone();
    // Only a new place is held against the app's own folders: one that is watched already can be
    // changed and switched off wherever it is.
    let own = if p.get("path").is_some() { session.own_folders() } else { Vec::new() };
    let others: Vec<WatchFolder> = all.watch_folders.iter().filter(|folder| folder.id != id).cloned().collect();
    let Some(folder) = all.watch_folders.iter_mut().find(|folder| folder.id == id) else {
        return Err(CommandError::NotFound(format!("There is no watch folder \"{id}\".")));
    };
    if let Some(path) = p.get("path") {
        folder.path = path.as_str().map(str::to_owned).ok_or_else(|| bad(WATCH_UPDATE, "path", "a folder"))?;
    }
    if let Some(enabled) = p.get("enabled") {
        folder.enabled = enabled.as_bool().ok_or_else(|| bad(WATCH_UPDATE, "enabled", "true or false"))?;
    }
    if let Some(tool) = tool(&p)? {
        folder.tool = tool;
    }
    apply(&p, folder)?;
    // A folder that is gone (a drive unplugged) can still be switched off or changed.
    let look = folder.enabled && (p.get("path").is_some() || p.get("enabled").is_some());
    check(WATCH_UPDATE, folder, &others, &own, look)?;
    let answer = serde_json::to_value(&*folder).unwrap_or_default();
    session.set_settings(all);
    Ok(answer)
}

fn remove(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let id = Params::new(WATCH_REMOVE, params).str("id")?;
    let mut settings = session.settings.clone();
    let before = settings.watch_folders.len();
    settings.watch_folders.retain(|folder| folder.id != id);
    if settings.watch_folders.len() == before {
        return Err(CommandError::NotFound(format!("There is no watch folder \"{id}\".")));
    }
    session.set_settings(settings);
    Ok(Value::Null)
}

fn list(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    Ok(serde_json::to_value(&session.settings.watch_folders).unwrap_or_default())
}

fn rescan(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    session.shared.rescan_watch_folders();
    Ok(json!({ "folders": session.settings.watch_folders.iter().filter(|folder| folder.enabled).count() }))
}

/// The `tool` parameter, if given: one that needs a single picture and no answer from the user.
fn tool(p: &Params<'_>) -> Result<Option<ToolKind>, CommandError> {
    let Some(value) = p.get("tool") else { return Ok(None) };
    let tool: ToolKind =
        serde_json::from_value(value.clone()).map_err(|_| bad(p.command, "tool", "upscale, removeBackground, instruct or fluxImg2Img"))?;
    if matches!(tool, ToolKind::FaceSwap | ToolKind::ImageToPrompt) {
        return Err(bad(p.command, "tool", "a tool that needs one image (not face swap or image to prompt)"));
    }
    Ok(Some(tool))
}

/// Applies the options both commands take.
fn apply(p: &Params<'_>, folder: &mut WatchFolder) -> Result<(), CommandError> {
    let command = p.command;
    if let Some(settings) = p.get("settings") {
        folder.settings = settings.as_object().cloned().ok_or_else(|| bad(command, "settings", "an object"))?;
    }
    if let Some(output) = p.get("output") {
        folder.output_folder = output.as_str().ok_or_else(|| bad(command, "output", "a folder, or \"\" for none"))?.trim().to_owned();
    }
    if let Some(library) = p.get("library") {
        folder.to_library = library.as_bool().ok_or_else(|| bad(command, "library", "true or false"))?;
    }
    if let Some(template) = p.get("template") {
        let template = template.as_str().ok_or_else(|| bad(command, "template", "a file-name template such as {name}_{tool}"))?;
        folder.name_template = template.trim().chars().filter(|c| !c.is_control()).take(superimage_core::naming::MAX_TEMPLATE_CHARS).collect();
    }
    if let Some(original) = p.get("original") {
        folder.original =
            serde_json::from_value::<WatchOriginal>(original.clone()).map_err(|_| bad(command, "original", "leave, processed or recycleBin"))?;
    }
    if let Some(subfolders) = p.get("subfolders") {
        folder.subfolders = subfolders.as_bool().ok_or_else(|| bad(command, "subfolders", "true or false"))?;
    }
    if let Some(poll) = p.get("poll") {
        folder.poll = poll.as_bool().ok_or_else(|| bad(command, "poll", "true or false"))?;
    }
    if let Some(secs) = p.get("pollSecs") {
        let secs = secs.as_u64().ok_or_else(|| bad(command, "pollSecs", "seconds, 2 to 60"))?;
        folder.poll_secs = u32::try_from(secs).unwrap_or(u32::MAX).clamp(*WatchFolder::POLL_RANGE.start(), *WatchFolder::POLL_RANGE.end());
    }
    Ok(())
}

/// Whether the folder can be watched as it is set: the folders exist (the output folder may be
/// created), results never land where they would be picked up again, and a result has somewhere
/// to go. `own`: the folders the app itself puts pictures in. `look`: whether the folder has to be
/// there now.
fn check(command: &'static str, folder: &WatchFolder, others: &[WatchFolder], own: &[PathBuf], look: bool) -> Result<(), CommandError> {
    let path = folder.path.trim();
    if path.is_empty() || !Path::new(path).is_absolute() {
        return Err(bad(command, "path", "the full path of a folder"));
    }
    if look && !Path::new(path).is_dir() {
        return Err(CommandError::Failed(format!("{path} is not a folder.")));
    }
    if folder.enabled
        && let Some(dir) = own.iter().find(|dir| crate::watch::inside(Path::new(path), dir))
    {
        return Err(CommandError::Failed(format!(
            "The app puts pictures into {} itself (the library, or a cloud sync), so every result would be processed again. Watch another folder.",
            dir.display()
        )));
    }
    if others.iter().any(|other| same(Path::new(path), Path::new(other.path.trim()))) {
        return Err(CommandError::Failed(format!("{path} is watched already. Change that watch folder instead.")));
    }
    let output = folder.output_folder.trim();
    if output.is_empty() {
        if !folder.to_library {
            return Err(CommandError::Failed("Choose an output folder, or keep the results in the library: they have to go somewhere.".into()));
        }
    } else {
        let output_path = PathBuf::from(output);
        if !output_path.is_absolute() {
            return Err(bad(command, "output", "the full path of a folder"));
        }
        // A subfolder of the watched folder is fine (it is never watched); the folder itself is not.
        if same(&output_path, Path::new(path)) {
            return Err(CommandError::Failed(
                "The output folder cannot be the watched folder: the results would be processed again. Choose another one, such as a subfolder."
                    .into(),
            ));
        }
        if others.iter().any(|other| other.enabled && watched_by(other, &output_path)) {
            return Err(CommandError::Failed(format!("{output} is watched by another watch folder: its results would be processed again.")));
        }
    }
    if folder.tool == ToolKind::Instruct && folder.settings.get("instruction").and_then(Value::as_str).is_none_or(|text| text.trim().is_empty()) {
        return Err(bad(command, "settings.instruction", "what to change, e.g. \"make it sunset\""));
    }
    if folder.tool == ToolKind::FluxImg2Img
        && !folder.settings.get("autoPrompt").and_then(Value::as_bool).unwrap_or(true)
        && folder.settings.get("prompt").and_then(Value::as_str).is_none_or(|text| text.trim().is_empty())
    {
        return Err(bad(command, "settings.prompt", "a prompt when autoPrompt is false"));
    }
    Ok(())
}

fn same(a: &Path, b: &Path) -> bool {
    crate::watch::inside(a, b) && crate::watch::inside(b, a)
}

/// Whether files written into `dir` would be picked up by `folder`.
fn watched_by(folder: &WatchFolder, dir: &Path) -> bool {
    let root = Path::new(folder.path.trim());
    let excluded = crate::watch::inside(dir, &root.join(WatchFolder::PROCESSED))
        || (!folder.output_folder.trim().is_empty() && crate::watch::inside(dir, Path::new(folder.output_folder.trim())));
    !excluded && if folder.subfolders { crate::watch::inside(dir, root) } else { same(dir, root) }
}

/// A picture has another name now: the job that waits for it, or will move it away, follows.
pub(crate) fn watch_renamed(session: &mut Session, from: &Path, to: &Path) {
    let (from, to) = (from.to_string_lossy(), to.to_string_lossy());
    let mut queue = session.shared.queue();
    let mut found = false;
    for job in queue.jobs.iter_mut().filter(|job| !job.state.is_finished()) {
        let source = job.params.get_mut(PARAM).and_then(|delivery| delivery.get_mut("source"));
        let Some(source) = source.filter(|source| source.as_str() == Some(&*from)) else { continue };
        *source = Value::from(&*to);
        if let superimage_core::JobRequest::Tool { image: ImageRef::File(path), .. } = &mut job.request
            && *path == from
        {
            *path = to.to_string();
        }
        found = true;
    }
    queue.dirty |= found;
}

/// A picture appeared in a watch folder: queue its tool (the budget limits apply; nothing asks).
/// The job carries where its result goes and what happens to the original.
pub(crate) fn watch_found(session: &mut Session, folder_id: &str, path: PathBuf, stamp: (u64, i64)) {
    let Some(folder) = session.settings.watch_folders.iter().find(|folder| folder.id == folder_id && folder.enabled).cloned() else { return };
    let image = ImageRef::File(path.to_string_lossy().into_owned());
    let name = image.describe();
    let mut job = generate::tool_job_for(session, folder.tool, image, None, folder.settings.clone());
    let delivery = serde_json::to_value(Delivery::new(&folder, &path, Some(stamp))).unwrap_or_default();
    match &mut job.params {
        Value::Object(params) => {
            params.insert(PARAM.into(), delivery);
        }
        other => {
            let mut params = Map::new();
            params.insert(PARAM.into(), delivery);
            *other = Value::Object(params);
        }
    }
    match generate::guard(session, generate::TOOL_RUN, &job.estimate, true) {
        Ok(()) => {
            session.queue_jobs(vec![job]);
            session.notice(Notice::info("Watch folder", format!("{} → {}", name, folder.tool.label())));
        }
        Err(error) => session.notice(Notice::error("Watch folder skipped a file", format!("{name}: {error}"))),
    }
}
