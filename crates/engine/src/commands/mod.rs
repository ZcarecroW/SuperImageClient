//! The command registry: the one list of everything the app can do.
//!
//! Buttons, menus, the command palette, the CLI and the MCP server all name commands by these
//! ids. Ids are stable API: rename a label freely, never an id. A command called without
//! parameters uses defaults (the selection, the form) and never asks.

mod claude;
mod cloud;
mod draft;
mod generate;
mod library;
mod models;
pub mod queue;
mod watch;

use std::path::PathBuf;
use std::sync::OnceLock;

use serde_json::{Value, json};
use superimage_core::{ImageId, ImageRef, RemoteId};

pub use claude::*;
pub use cloud::*;
pub use draft::*;
pub use generate::*;
pub use library::*;
pub use models::*;
pub use queue::{DRAFT_FROM_JOB, QUEUE_GET, QUEUE_RUN_AGAIN};
pub use watch::{WATCH_ADD, WATCH_LIST, WATCH_REMOVE, WATCH_RESCAN, WATCH_UPDATE};
pub(crate) use watch::{watch_found, watch_renamed};

use crate::tasks::{TaskId, TaskKind, TaskOutput};
use crate::{CommandError, Session};

pub type Run = fn(&mut Session, &Value) -> Result<Value, CommandError>;
/// `Err` says why the command cannot run now, in a sentence a user can read.
pub type Enabled = fn(&Session) -> Result<(), &'static str>;

/// Everything the UI, the CLI and automation need to know about a command.
#[derive(Clone, Copy)]
pub struct CommandSpec {
    pub id: &'static str,
    /// English label; it is also the translation key.
    pub label: &'static str,
    /// Where the command palette files it ("Generate", "Library" …).
    pub group: &'static str,
    /// One or two sentences: what it does (palette, `commands` listing, MCP).
    pub help: &'static str,
    /// Default shortcut (`"Ctrl+Shift+Z"`); Ctrl reads as Cmd on macOS.
    pub shortcut: Option<&'static str>,
    /// The parameters, for people and automation: `{name, name?: what it takes, …}`. `?` marks an
    /// optional one, `|` a choice between two. Requests from outside may use only these names
    /// ([`CommandSpec::unknown_param`]); a text that goes on after the `}` allows others.
    pub params: &'static str,
    /// Changes nothing (a query).
    pub query: bool,
    /// May spend credits or gems.
    pub spends: bool,
    pub enabled: Enabled,
    pub run: Run,
}

impl CommandSpec {
    /// The names [`CommandSpec::params`] lists at its first level (`None`: others are taken too).
    fn param_names(&self) -> Option<Vec<&'static str>> {
        let text = self.params.strip_prefix('{')?.strip_suffix('}')?;
        let mut depth = 0i32;
        let mut entries = vec![0];
        for (at, letter) in text.char_indices() {
            match letter {
                '{' | '[' | '(' => depth += 1,
                '}' | ']' | ')' => depth -= 1,
                ',' if depth == 0 => entries.push(at + 1),
                _ => {}
            }
        }
        let ends = entries.iter().skip(1).map(|start| start - 1).chain([text.len()]);
        let names = entries.iter().zip(ends).filter_map(|(start, end)| text.get(*start..end)?.split(':').next());
        Some(names.flat_map(|names| names.split('|')).map(|name| name.trim().trim_end_matches('?')).filter(|name| !name.is_empty()).collect())
    }

    /// The first parameter in `params` that this command does not have, and those it has. It would
    /// be passed over, and that is not harmless: with `id` in place of `ids` a command takes the
    /// selection, and a misspelt input of a paid model is made with its default.
    pub fn unknown_param<'a>(&self, params: &'a Value) -> Option<(&'a str, Vec<&'static str>)> {
        let names = self.param_names()?;
        let unknown = params.as_object()?.keys().find(|name| !names.contains(&name.as_str()))?;
        Some((unknown, names))
    }
}

/// Every command, in palette order.
pub fn catalog() -> &'static [CommandSpec] {
    static CATALOG: OnceLock<Vec<CommandSpec>> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let mut all = Vec::new();
        all.extend_from_slice(draft::SPECS);
        all.extend_from_slice(generate::SPECS);
        all.extend_from_slice(library::SPECS);
        all.extend_from_slice(cloud::SPECS);
        all.extend_from_slice(crate::sync::SPECS);
        all.extend_from_slice(models::SPECS);
        all.extend_from_slice(claude::SPECS);
        all.extend_from_slice(queue::SPECS);
        all.extend_from_slice(watch::SPECS);
        all
    })
}

pub fn find(id: &str) -> Option<&'static CommandSpec> {
    catalog().iter().find(|spec| spec.id == id)
}

/// The catalog as JSON, for `superimage-cli commands` and automation clients.
pub fn list(session: &Session) -> Value {
    catalog()
        .iter()
        .map(|spec| {
            let enabled = (spec.enabled)(session);
            json!({
                "id": spec.id, "label": spec.label, "group": spec.group, "help": spec.help, "shortcut": spec.shortcut,
                "params": spec.params, "query": spec.query, "spends": spec.spends, "enabled": enabled.is_ok(), "why": enabled.err(),
            })
        })
        .collect()
}

pub(crate) fn always(_: &Session) -> Result<(), &'static str> {
    Ok(())
}

pub(crate) fn needs_key(session: &Session) -> Result<(), &'static str> {
    if session.has_key() { Ok(()) } else { Err("Add a Supermachine API key first (Settings → Accounts).") }
}

pub(crate) fn needs_catalog(session: &Session) -> Result<(), &'static str> {
    needs_key(session)?;
    if session.catalog.is_empty() { Err("The model list is not loaded yet.") } else { Ok(()) }
}

/// Reads command parameters with typed errors.
pub(crate) struct Params<'a> {
    pub command: &'static str,
    pub value: &'a Value,
}

impl<'a> Params<'a> {
    pub fn new(command: &'static str, value: &'a Value) -> Self {
        Self { command, value }
    }

    fn bad(&self, name: &'static str, expected: &'static str) -> CommandError {
        CommandError::BadParam { command: self.command, name, expected }
    }

    pub fn get(&self, name: &str) -> Option<&'a Value> {
        self.value.get(name).filter(|value| !value.is_null())
    }

    pub fn str(&self, name: &'static str) -> Result<String, CommandError> {
        self.get(name).and_then(Value::as_str).map(str::to_owned).ok_or_else(|| self.bad(name, "text"))
    }

    pub fn opt_str(&self, name: &'static str) -> Result<Option<String>, CommandError> {
        match self.get(name) {
            None => Ok(None),
            Some(value) => value.as_str().map(|text| Some(text.to_owned())).ok_or_else(|| self.bad(name, "text")),
        }
    }

    pub fn opt_u64(&self, name: &'static str) -> Result<Option<u64>, CommandError> {
        match self.get(name) {
            None => Ok(None),
            Some(value) => value
                .as_u64()
                .or_else(|| value.as_f64().filter(|number| number.is_finite() && *number >= 0.0 && number.fract() == 0.0).map(|number| number as u64))
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
                .map(Some)
                .ok_or_else(|| self.bad(name, "a whole number")),
        }
    }

    pub fn opt_f64(&self, name: &'static str) -> Result<Option<f64>, CommandError> {
        match self.get(name) {
            None => Ok(None),
            Some(value) => value
                .as_f64()
                .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
                .filter(|number: &f64| number.is_finite())
                .map(Some)
                .ok_or_else(|| self.bad(name, "a number")),
        }
    }

    pub fn bool_or(&self, name: &'static str, default: bool) -> Result<bool, CommandError> {
        match self.get(name) {
            None => Ok(default),
            Some(value) => value.as_bool().ok_or_else(|| self.bad(name, "true or false")),
        }
    }

    pub fn strings(&self, name: &'static str) -> Result<Vec<String>, CommandError> {
        match self.get(name) {
            None => Ok(Vec::new()),
            Some(Value::String(text)) => Ok(text.split(',').map(str::trim).filter(|part| !part.is_empty()).map(str::to_owned).collect()),
            Some(Value::Array(items)) => {
                items.iter().map(|item| item.as_str().map(str::to_owned).ok_or_else(|| self.bad(name, "a list of texts"))).collect()
            }
            Some(_) => Err(self.bad(name, "a list of texts")),
        }
    }

    pub fn remote_id(&self, name: &'static str) -> Result<RemoteId, CommandError> {
        self.opt_remote_id(name)?.ok_or_else(|| self.bad(name, "an id"))
    }

    pub fn opt_remote_id(&self, name: &'static str) -> Result<Option<RemoteId>, CommandError> {
        match self.get(name) {
            None => Ok(None),
            Some(Value::String(text)) if !text.trim().is_empty() => Ok(Some(RemoteId::from(text.trim()))),
            Some(Value::Number(number)) => Ok(Some(RemoteId(number.to_string()))),
            Some(_) => Err(self.bad(name, "an id")),
        }
    }

    /// A folder to write into: an absolute path (a relative one would depend on where the app or
    /// the CLI was started). `None` when not given.
    pub fn opt_folder(&self, name: &'static str) -> Result<Option<PathBuf>, CommandError> {
        let Some(text) = self.opt_str(name)? else { return Ok(None) };
        let path = PathBuf::from(text.trim());
        if text.trim().is_empty() || text.contains('\0') || !path.is_absolute() {
            return Err(self.bad(name, "an absolute folder path"));
        }
        Ok(Some(path))
    }

    /// A file-name template (see `superimage_core::naming`), else the one in the settings.
    pub fn template(&self, name: &'static str, session: &Session) -> Result<String, CommandError> {
        Ok(match self.opt_str(name)? {
            Some(template) if !template.trim().is_empty() => superimage_core::naming::normalize_template(&template),
            _ => session.settings.export.name_template.clone(),
        })
    }

    /// Image ids from `name` (a number or a list), else the selection, else the focused image. An
    /// empty list is a mistake of the caller, not a wish for the selection: it may be a deletion.
    pub fn images(&self, name: &'static str, session: &Session) -> Result<Vec<ImageId>, CommandError> {
        let ids: Vec<ImageId> = match self.get(name) {
            None if session.selection.images.is_empty() => session.focused_image().into_iter().collect(),
            None => session.selection.images.clone(),
            Some(Value::Array(items)) => items.iter().map(|item| self.image_id_of(item, name)).collect::<Result<_, _>>()?,
            Some(single) => vec![self.image_id_of(single, name)?],
        };
        if ids.is_empty() { Err(self.bad(name, "library image ids, or a selection")) } else { Ok(ids) }
    }

    /// One image id from `name`, else the focused image.
    pub fn image(&self, name: &'static str, session: &Session) -> Result<ImageId, CommandError> {
        match self.get(name) {
            None => session.focused_image().ok_or_else(|| self.bad(name, "a library image id, or a selected image")),
            Some(value) => self.image_id_of(value, name),
        }
    }

    fn image_id_of(&self, value: &Value, name: &'static str) -> Result<ImageId, CommandError> {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.trim().trim_start_matches('#').parse().ok()))
            .map(ImageId)
            .ok_or_else(|| self.bad(name, "a library image id"))
    }

    /// An input image: `{"from":"library","value":3}`, a library id number, `"#3"`, a URL or a file path.
    pub fn image_ref(&self, name: &'static str) -> Result<Option<ImageRef>, CommandError> {
        let Some(value) = self.get(name) else { return Ok(None) };
        if let Ok(image) = serde_json::from_value::<ImageRef>(value.clone()) {
            return Ok(Some(image));
        }
        if let Some(id) = value.as_i64() {
            return Ok(Some(ImageRef::Library(ImageId(id))));
        }
        let Some(text) = value.as_str().map(str::trim).filter(|text| !text.is_empty()) else {
            return Err(self.bad(name, "a library image id, a file path or an https URL"));
        };
        if let Some(id) = text.strip_prefix('#').and_then(|id| id.parse().ok()) {
            return Ok(Some(ImageRef::Library(ImageId(id))));
        }
        if text.starts_with("https://") {
            return Ok(Some(ImageRef::Url(text.to_owned())));
        }
        if text.contains("://") {
            return Err(self.bad(name, "an https URL"));
        }
        Ok(Some(ImageRef::File(PathBuf::from(text).to_string_lossy().into_owned())))
    }
}

/// Folds a finished task's output into the session and returns the JSON for scripts.
pub(crate) fn apply_task_output(session: &mut Session, id: TaskId, output: TaskOutput) -> Result<Value, String> {
    Ok(match output {
        TaskOutput::Account { profile_id, account } => models::account_loaded(session, &profile_id, account),
        TaskOutput::KeyChecked { profile, name, key, account } => return models::key_checked(session, id, profile, name, key, account),
        TaskOutput::Catalog { images, videos, categories } => models::catalog_loaded(session, images, videos, categories),
        TaskOutput::Loras { model, loras, categories } => {
            let answer = json!({"model": model, "loras": loras});
            if !categories.is_empty() {
                session.catalog.lora_categories = categories;
            }
            session.catalog.loras.insert(model, loras);
            answer
        }
        TaskOutput::Characters { model, characters, categories } => {
            let answer = json!({"model": model, "characters": characters});
            if !categories.is_empty() {
                session.catalog.character_categories = categories;
            }
            session.catalog.characters.insert(model, characters);
            answer
        }
        TaskOutput::ModelReloaded(model) => models::model_reloaded(session, *model),
        // A listing cancelled by an account change belongs to the previous account.
        TaskOutput::Folders(_)
        | TaskOutput::Moved { .. }
        | TaskOutput::CloudImages { .. }
        | TaskOutput::CloudVideos(_)
        | TaskOutput::CloudDeleted { .. }
            if cancelled(session, id) =>
        {
            return Err("The account changed meanwhile.".into());
        }
        TaskOutput::Folders(folders) => cloud::folders_loaded(session, folders),
        TaskOutput::Moved { moved, library, folders } => {
            if library {
                session.library_changed();
            }
            cloud::moved(session, moved, folders)
        }
        TaskOutput::CloudImages { folder, page } => cloud::images_loaded(session, id, folder, page),
        TaskOutput::CloudVideos(page) => cloud::videos_loaded(session, page),
        TaskOutput::CloudDeleted { ids, videos, errors } => cloud::deleted(session, &ids, videos, errors),
        TaskOutput::Described { about, profile, text, credits, credits_left } => {
            generate::described(session, about, profile, text, credits, credits_left)
        }
        TaskOutput::Done(value) => {
            if value.get("libraryChanged").and_then(Value::as_bool) == Some(true) {
                session.library_changed();
            }
            value
        }
        TaskOutput::SavedTo { folder, answer } => {
            if answer.get("paths").and_then(Value::as_array).is_some_and(|paths| !paths.is_empty()) {
                library::remember_folder(session, &folder);
            }
            if answer.get("libraryChanged").and_then(Value::as_bool) == Some(true) {
                session.library_changed();
            }
            answer
        }
        other => claude::apply(session, id, other),
    })
}

fn cancelled(session: &Session, id: TaskId) -> bool {
    session.tasks.get(&id).is_some_and(|task| task.cancel.load(std::sync::atomic::Ordering::Relaxed))
}

/// Records why a task failed where its panel looks.
pub(crate) fn task_failed(session: &mut Session, kind: &TaskKind, error: &str) {
    match kind {
        // The chat was cleared while Claude was answering.
        TaskKind::Claude(superimage_core::ClaudeTask::Chat) if session.claude.chat.is_empty() => {}
        TaskKind::Claude(task) => {
            session.claude.set_error(*task, error.to_owned());
            if *task == superimage_core::ClaudeTask::Director {
                session.claude.director.running = false;
                session.claude.director.error = Some(error.to_owned());
            }
        }
        TaskKind::ClaudeCheck => session.claude.status = Some(Err(error.to_owned())),
        TaskKind::Account => session.account_error = Some(error.to_owned()),
        // The dialog that asked shows it next to the key; the pages show "Load again" in place.
        TaskKind::KeyCheck | TaskKind::Loras(_) | TaskKind::Characters(_) => {}
        TaskKind::Cloud => session.cloud.error = Some(error.to_owned()),
        TaskKind::Catalog => session.notice(crate::Notice::error("Couldn't load the models", error)),
        _ => session.notice(crate::Notice::error("Something failed", error)),
    }
}
