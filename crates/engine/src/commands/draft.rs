//! Undo/redo, the Create form, presets, snippets and wildcard lists: the workspace commands.

use serde_json::{Map, Value, json};
use superimage_core::draft::{ControlInput, ImageInput, StyleChoice};
use superimage_core::settings::merge;
use superimage_core::wildcards::WildcardList;
use superimage_core::workspace::{MAX_PRESETS, MAX_SNIPPETS, MAX_WILDCARD_LISTS, Preset, PresetScope, Snippet};
use superimage_core::{ComposeMode, Draft, ImageRef, ModelKind};

use super::{CommandSpec, Params, always};
use crate::{CommandError, Session};

/// Why ControlNet is not sent (see `superimage_core::request::CONTROLNET_AVAILABLE`).
pub const CONTROLNET_REFUSED: &str = "Supermachine's API does not accept ControlNet requests at the moment (it answers \"no matching generation method\" for every documented kind), so SuperImage Studio does not send them. Use img2img to start from a picture instead.";

pub const UNDO: &str = "edit.undo";
pub const REDO: &str = "edit.redo";
pub const DRAFT_SET: &str = "draft.set";
pub const DRAFT_SET_MODEL: &str = "draft.setModel";
pub const DRAFT_SET_IMAGE: &str = "draft.setImage";
pub const DRAFT_NEW_SEED: &str = "draft.newSeed";
pub const DRAFT_SWAP_SIZE: &str = "draft.swapSize";
pub const DRAFT_RESET: &str = "draft.reset";
pub const DRAFT_FROM_IMAGE: &str = "draft.fromImage";
pub const DRAFT_USE_PROMPT: &str = "draft.usePrompt";
pub const DRAFT_INSERT_SNIPPET: &str = "draft.insertSnippet";
pub const DRAFT_SET_MODE: &str = "draft.setMode";
pub const PRESET_SAVE: &str = "preset.save";
pub const PRESET_APPLY: &str = "preset.apply";
pub const PRESET_UPDATE: &str = "preset.update";
pub const PRESET_RENAME: &str = "preset.rename";
pub const PRESET_DELETE: &str = "preset.delete";
pub const PRESET_LIST: &str = "preset.list";
pub const SNIPPET_ADD: &str = "snippet.add";
pub const SNIPPET_UPDATE: &str = "snippet.update";
pub const SNIPPET_DELETE: &str = "snippet.delete";
pub const SNIPPET_LIST: &str = "snippet.list";
pub const WILDCARD_SET: &str = "wildcard.set";
pub const WILDCARD_DELETE: &str = "wildcard.delete";
pub const WILDCARD_LIST: &str = "wildcard.list";

const fn spec(id: &'static str, label: &'static str, group: &'static str, help: &'static str, params: &'static str, run: super::Run) -> CommandSpec {
    CommandSpec { id, label, group, help, shortcut: None, params, query: false, spends: false, enabled: always, run }
}

pub(crate) const SPECS: &[CommandSpec] = &[
    CommandSpec {
        shortcut: Some("Ctrl+Z"),
        enabled: can_undo,
        ..spec(UNDO, "Undo", "Edit", "Takes back the last change to the form, presets or snippets.", "{}", undo)
    },
    CommandSpec { shortcut: Some("Ctrl+Shift+Z"), enabled: can_redo, ..spec(REDO, "Redo", "Edit", "Puts back what Undo took back.", "{}", redo) },
    spec(
        DRAFT_SET,
        "Change the form",
        "Create",
        "Changes fields of the Create form: prompt, negativePrompt, width, height, count, seed, steps, guidance, sampler, options, folderId, batch, grid, gemValues … (a JSON merge patch).",
        "{model? | modelId?, mode?: single|batch|grid, prompt?, negativePrompt?, width?, height?, count?, seed?, steps?, guidance?, sampler?, style?, character?, img2img?, controlnet?, options?, folderId?, gemValues?, batch?, grid?, remixOf?}",
        set_draft,
    ),
    spec(
        DRAFT_SET_MODEL,
        "Choose model",
        "Create",
        "Switches the form to a model (id, slug or title) and adapts size and settings to it.",
        "{model | id}",
        set_model,
    ),
    spec(
        DRAFT_SET_IMAGE,
        "Set input image",
        "Create",
        "Sets or clears an input image: slot \"img2img\", \"controlnet\" or a premium model's image field.",
        "{slot, image?: libraryId|path|url|null, append?, strength?, kind?}",
        set_image,
    ),
    spec(DRAFT_NEW_SEED, "New random seed", "Create", "Fixes the seed to a new random number (so the result can be remade).", "{}", new_seed),
    spec(
        DRAFT_SWAP_SIZE,
        "Swap width and height",
        "Create",
        "Turns portrait into landscape and back, if the model offers that size.",
        "{}",
        swap_size,
    ),
    spec(DRAFT_RESET, "Reset the form", "Create", "Clears prompt and settings; keeps the model.", "{}", reset),
    spec(
        DRAFT_FROM_IMAGE,
        "Remix image",
        "Create",
        "Loads the settings that made a library image into the form (scope: everything, settings or prompt).",
        "{id?, scope?}",
        from_image,
    ),
    spec(
        DRAFT_USE_PROMPT,
        "Use prompt",
        "Create",
        "Puts a prompt (and optionally a negative prompt) into the form.",
        "{prompt, negativePrompt?}",
        use_prompt,
    ),
    spec(
        DRAFT_INSERT_SNIPPET,
        "Insert snippet",
        "Create",
        "Adds a snippet to the prompt (or the negative prompt for negative snippets).",
        "{id}",
        insert_snippet,
    ),
    spec(
        DRAFT_SET_MODE,
        "Set compose mode",
        "Create",
        "Single image, batch (wildcards and repeats) or comparison grid.",
        "{mode: single|batch|grid}",
        set_mode,
    ),
    spec(
        PRESET_SAVE,
        "Save preset…",
        "Presets",
        "Saves the form as a new preset.",
        "{name, scope?: everything|settings|prompt, description?}",
        save_preset,
    ),
    spec(PRESET_APPLY, "Apply preset", "Presets", "Loads a preset into the form.", "{id}", apply_preset),
    spec(PRESET_UPDATE, "Update preset", "Presets", "Overwrites a preset with the current form.", "{id}", update_preset),
    spec(PRESET_RENAME, "Rename preset", "Presets", "Renames a preset.", "{id, name, description?}", rename_preset),
    spec(PRESET_DELETE, "Delete preset", "Presets", "Deletes a preset (undo brings it back).", "{id}", delete_preset),
    CommandSpec { query: true, ..spec(PRESET_LIST, "List presets", "Presets", "Every preset.", "{}", list_presets) },
    spec(SNIPPET_ADD, "Add snippet", "Snippets", "Adds a reusable piece of prompt text.", "{category, name, text, negative?}", add_snippet),
    spec(SNIPPET_UPDATE, "Edit snippet", "Snippets", "Changes a snippet.", "{id, category?, name?, text?, negative?}", update_snippet),
    spec(SNIPPET_DELETE, "Delete snippet", "Snippets", "Deletes a snippet.", "{id}", delete_snippet),
    CommandSpec { query: true, ..spec(SNIPPET_LIST, "List snippets", "Snippets", "Every snippet.", "{}", list_snippets) },
    spec(
        WILDCARD_SET,
        "Save wildcard list",
        "Snippets",
        "Creates or replaces a wildcard list, used in prompts as __name__.",
        "{name, values}",
        set_wildcard,
    ),
    spec(WILDCARD_DELETE, "Delete wildcard list", "Snippets", "Deletes a wildcard list.", "{name}", delete_wildcard),
    CommandSpec { query: true, ..spec(WILDCARD_LIST, "List wildcard lists", "Snippets", "Every wildcard list.", "{}", list_wildcards) },
];

fn can_undo(session: &Session) -> Result<(), &'static str> {
    if session.can_undo() { Ok(()) } else { Err("There is nothing to undo.") }
}

fn can_redo(session: &Session) -> Result<(), &'static str> {
    if session.can_redo() { Ok(()) } else { Err("There is nothing to redo.") }
}

fn undo(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let label = session.undo_label().map(str::to_owned);
    Ok(json!({ "undone": session.undo(), "label": label }))
}

fn redo(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let label = session.redo_label().map(str::to_owned);
    Ok(json!({ "redone": session.redo(), "label": label }))
}

/// Applies a merge patch to the form and checks the result still reads as a form.
fn set_draft(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let Value::Object(patch) = params else {
        return Err(CommandError::BadParam { command: DRAFT_SET, name: "params", expected: "an object of form fields" });
    };
    let mut patch = patch.clone();
    let model = patch.remove("modelId").or_else(|| patch.remove("model")).and_then(|model| model.as_str().map(str::to_owned));
    // Looked up before anything changes: an unknown model must not leave half of the request done.
    let model = match model {
        Some(key) => Some(session.model_by_key(&key).cloned().ok_or_else(|| CommandError::NotFound(format!("There is no model \"{key}\".")))?),
        None => None,
    };
    let label = match (&model, patch.len()) {
        (Some(_), 0) => "Choose model",
        (None, 1) if patch.contains_key("prompt") => "Edit prompt",
        _ => "Change settings",
    };
    let sets_seed = patch.contains_key("seed");
    let current = session.draft_model().cloned();
    session.edit(label, |workspace| {
        let mut value = serde_json::to_value(&workspace.draft).map_err(|error| CommandError::Failed(error.to_string()))?;
        merge(&mut value, &Value::Object(patch));
        let mut draft: Draft = serde_json::from_value(value).map_err(|_| CommandError::BadParam {
            command: DRAFT_SET,
            name: "params",
            expected: "form fields with values of the right type",
        })?;
        draft.count = draft.count.clamp(1, superimage_core::request::MAX_COUNT);
        draft.batch.repeats = draft.batch.repeats.clamp(1, 50);
        draft.batch.random_count = draft.batch.random_count.clamp(1, 200);
        if let Some(model) = &model {
            draft.adapt_to(model);
        }
        if sets_seed {
            let seed = draft.seed;
            crate::planning::set_form_seed(&mut draft, model.as_ref().or(current.as_ref()), seed);
        }
        workspace.draft = draft;
        Ok(())
    })?;
    Ok(model.map_or(Value::Null, |model| json!({ "model": model.id, "title": model.title, "kind": model.kind() })))
}

fn set_model(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let key = Params::new(DRAFT_SET_MODEL, params).str("model").or_else(|_| Params::new(DRAFT_SET_MODEL, params).str("id"))?;
    let model = session.model_by_key(&key).cloned().ok_or_else(|| CommandError::NotFound(format!("There is no model \"{key}\".")))?;
    session.edit("Choose model", |workspace| {
        workspace.draft.adapt_to(&model);
        Ok(())
    })?;
    Ok(json!({ "model": model.id, "title": model.title, "kind": model.kind() }))
}

fn set_image(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(DRAFT_SET_IMAGE, params);
    let slot = p.str("slot")?;
    let image = p.image_ref("image")?;
    let strength = p.opt_f64("strength")?;
    let kind = p.opt_str("kind")?;
    session.edit("Set input image", |workspace| {
        let draft = &mut workspace.draft;
        match slot.as_str() {
            "img2img" => {
                draft.img2img = image.map(|image| ImageInput {
                    image,
                    strength: strength.or(draft.img2img.as_ref().map(|input| input.strength)).unwrap_or(0.6).clamp(0.0, 1.0),
                });
            }
            "controlnet" if image.is_some() && !superimage_core::request::CONTROLNET_AVAILABLE => {
                return Err(CommandError::Failed(CONTROLNET_REFUSED.into()));
            }
            "controlnet" => {
                draft.controlnet = image.map(|image| ControlInput {
                    image,
                    kind: kind.clone().or(draft.controlnet.as_ref().map(|input| input.kind.clone())).unwrap_or_else(|| "canny".to_owned()),
                });
            }
            field => match image {
                Some(image) => {
                    let value = serde_json::to_value(&image).map_err(|error| CommandError::Failed(error.to_string()))?;
                    // A field that takes several images collects them.
                    let append = params.get("append").and_then(Value::as_bool).unwrap_or(false);
                    let entry = draft.gem_values.entry(field.to_owned()).or_insert(Value::Null);
                    if append {
                        let mut list = match entry.take() {
                            Value::Array(items) => items,
                            Value::Null => Vec::new(),
                            other => vec![other],
                        };
                        list.push(value);
                        *entry = Value::Array(list);
                    } else {
                        *entry = value;
                    }
                }
                None => {
                    draft.gem_values.remove(field);
                }
            },
        }
        Ok(())
    })?;
    Ok(Value::Null)
}

fn new_seed(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let seed = session.random.next_seed();
    let model = session.draft_model().cloned();
    session.edit("New seed", |workspace| {
        crate::planning::set_form_seed(&mut workspace.draft, model.as_ref(), Some(seed));
        Ok(())
    })?;
    Ok(json!({ "seed": seed }))
}

fn swap_size(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let draft = session.draft().clone();
    if let Some(model) = session.draft_model()
        && model.kind() == ModelKind::Classic
        && model.resolution(draft.height, draft.width).is_none()
    {
        return Err(CommandError::Failed(format!("{} does not offer {} × {}.", model.title, draft.height, draft.width)));
    }
    session.edit("Swap size", |workspace| {
        let draft = &mut workspace.draft;
        std::mem::swap(&mut draft.width, &mut draft.height);
        Ok(())
    })?;
    Ok(Value::Null)
}

fn reset(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let model = session.draft_model().cloned();
    session.edit("Reset form", |workspace| {
        let mut draft = Draft::default();
        if let Some(model) = &model {
            draft.adapt_to(model);
        }
        workspace.draft = draft;
        Ok(())
    })?;
    Ok(Value::Null)
}

fn from_image(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(DRAFT_FROM_IMAGE, params);
    let id = p.image("id", session)?;
    let scope = match p.opt_str("scope")?.as_deref() {
        None | Some("everything") => PresetScope::Everything,
        Some("settings") => PresetScope::Settings,
        Some("prompt") => PresetScope::Prompt,
        Some(_) => return Err(CommandError::BadParam { command: DRAFT_FROM_IMAGE, name: "scope", expected: "everything, settings or prompt" }),
    };
    let image = session
        .library()
        .get(id)
        .map_err(|error| CommandError::Failed(error.to_string()))?
        .ok_or_else(|| CommandError::NotFound(format!("There is no library image #{id}.")))?;
    // The form that made it travels in the params; older or imported images fall back to fields.
    let mut stored: Draft = image.params.get("draft").and_then(|draft| serde_json::from_value(draft.clone()).ok()).unwrap_or_else(|| Draft {
        model_id: image.model_id.clone(),
        prompt: image.prompt.clone(),
        negative_prompt: image.negative_prompt.clone(),
        width: image.width,
        height: image.height,
        seed: image.seed,
        steps: image.params.get("steps").and_then(Value::as_u64).map(|steps| steps as u32),
        guidance: image.params.get("guidance").and_then(Value::as_f64),
        ..Draft::default()
    });
    if let Some(as_typed) = image.params.get("promptAsTyped").and_then(Value::as_str) {
        stored.prompt = as_typed.to_owned();
    }
    if let Some(seed) = image.seed {
        let model = stored.model_id.as_ref().and_then(|id| session.catalog.model(id));
        crate::planning::set_form_seed(&mut stored, model, Some(seed));
    }
    stored.mode = ComposeMode::Single;
    let preset = Preset { scope, draft: stored, ..Preset::default() };
    session.edit("Remix", |workspace| {
        workspace.draft = preset.apply_to(&workspace.draft);
        workspace.draft.remix_of = Some(id);
        Ok(())
    })?;
    Ok(json!({ "from": id }))
}

fn use_prompt(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(DRAFT_USE_PROMPT, params);
    let prompt = p.str("prompt")?;
    let negative = p.opt_str("negativePrompt")?;
    session.edit("Use prompt", |workspace| {
        workspace.draft.prompt = prompt;
        if let Some(negative) = negative {
            workspace.draft.negative_prompt = negative;
        }
        Ok(())
    })?;
    Ok(Value::Null)
}

/// Appends `text` to a comma-separated prompt.
pub(crate) fn append_phrase(prompt: &str, text: &str) -> String {
    let prompt = prompt.trim_end().trim_end_matches(',');
    if prompt.trim().is_empty() { text.trim().to_owned() } else { format!("{prompt}, {}", text.trim()) }
}

fn insert_snippet(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let id = Params::new(DRAFT_INSERT_SNIPPET, params).opt_u64("id")?.ok_or(CommandError::BadParam {
        command: DRAFT_INSERT_SNIPPET,
        name: "id",
        expected: "a snippet id",
    })?;
    let snippet = session.workspace().snippet(id).cloned().ok_or_else(|| CommandError::NotFound(format!("There is no snippet {id}.")))?;
    session.edit("Insert snippet", |workspace| {
        let draft = &mut workspace.draft;
        if snippet.negative {
            draft.negative_prompt = append_phrase(&draft.negative_prompt, &snippet.text);
        } else {
            draft.prompt = append_phrase(&draft.prompt, &snippet.text);
        }
        Ok(())
    })?;
    Ok(Value::Null)
}

fn set_mode(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let mode = match Params::new(DRAFT_SET_MODE, params).str("mode")?.as_str() {
        "single" => ComposeMode::Single,
        "batch" => ComposeMode::Batch,
        "grid" => ComposeMode::Grid,
        _ => return Err(CommandError::BadParam { command: DRAFT_SET_MODE, name: "mode", expected: "single, batch or grid" }),
    };
    session.edit("Change mode", |workspace| {
        workspace.draft.mode = mode;
        Ok(())
    })?;
    Ok(Value::Null)
}

/// Whether one more fits: a file with more entries than the app reads would not open again.
fn room(there: usize, most: usize, what: &str) -> Result<(), CommandError> {
    if there < most {
        Ok(())
    } else {
        Err(CommandError::Failed(format!("There are {there} {what} already, the most the app keeps. Delete some first.")))
    }
}

fn scope_of(p: &Params<'_>) -> Result<PresetScope, CommandError> {
    match p.opt_str("scope")?.as_deref() {
        None | Some("everything") => Ok(PresetScope::Everything),
        Some("settings") => Ok(PresetScope::Settings),
        Some("prompt") => Ok(PresetScope::Prompt),
        Some(_) => Err(CommandError::BadParam { command: p.command, name: "scope", expected: "everything, settings or prompt" }),
    }
}

fn preset_id(p: &Params<'_>) -> Result<u64, CommandError> {
    p.opt_u64("id")?.ok_or(CommandError::BadParam { command: p.command, name: "id", expected: "a preset id" })
}

fn save_preset(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(PRESET_SAVE, params);
    let name = p.str("name")?.trim().to_owned();
    if name.is_empty() {
        return Err(CommandError::BadParam { command: PRESET_SAVE, name: "name", expected: "a name" });
    }
    let scope = scope_of(&p)?;
    let description = p.opt_str("description")?.unwrap_or_default();
    let id = session.edit("Save preset", |workspace| {
        room(workspace.presets.len(), MAX_PRESETS, "presets")?;
        let id = workspace.next_id();
        let draft = workspace.draft.clone();
        workspace.presets.push(Preset { id, name, scope, draft, description });
        Ok(id)
    })?;
    Ok(json!({ "id": id }))
}

fn apply_preset(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let id = preset_id(&Params::new(PRESET_APPLY, params))?;
    let preset = session.workspace().preset(id).cloned().ok_or_else(|| CommandError::NotFound(format!("There is no preset {id}.")))?;
    let model = preset.draft.model_id.as_ref().and_then(|model| session.catalog.model(model)).cloned();
    session.edit("Apply preset", |workspace| {
        let mut draft = preset.apply_to(&workspace.draft);
        if let Some(model) = &model {
            draft.adapt_to(model);
        }
        workspace.draft = draft;
        Ok(())
    })?;
    Ok(Value::Null)
}

fn update_preset(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let id = preset_id(&Params::new(PRESET_UPDATE, params))?;
    session.edit("Update preset", |workspace| {
        let draft = workspace.draft.clone();
        let preset =
            workspace.presets.iter_mut().find(|preset| preset.id == id).ok_or_else(|| CommandError::NotFound(format!("There is no preset {id}.")))?;
        preset.draft = draft;
        Ok(())
    })?;
    Ok(Value::Null)
}

fn rename_preset(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(PRESET_RENAME, params);
    let id = preset_id(&p)?;
    let name = p.str("name")?;
    let description = p.opt_str("description")?;
    let scope = if p.get("scope").is_some() { Some(scope_of(&p)?) } else { None };
    session.edit("Rename preset", |workspace| {
        let preset =
            workspace.presets.iter_mut().find(|preset| preset.id == id).ok_or_else(|| CommandError::NotFound(format!("There is no preset {id}.")))?;
        preset.name = name;
        if let Some(description) = description {
            preset.description = description;
        }
        if let Some(scope) = scope {
            preset.scope = scope;
        }
        Ok(())
    })?;
    Ok(Value::Null)
}

fn delete_preset(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let id = preset_id(&Params::new(PRESET_DELETE, params))?;
    session.edit("Delete preset", |workspace| {
        let before = workspace.presets.len();
        workspace.presets.retain(|preset| preset.id != id);
        if workspace.presets.len() == before { Err(CommandError::NotFound(format!("There is no preset {id}."))) } else { Ok(()) }
    })?;
    Ok(Value::Null)
}

fn list_presets(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    Ok(serde_json::to_value(&session.workspace().presets).unwrap_or_default())
}

fn add_snippet(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(SNIPPET_ADD, params);
    let text = p.str("text")?;
    let name = p.opt_str("name")?.filter(|name| !name.trim().is_empty()).unwrap_or_else(|| text.chars().take(24).collect());
    let category = p.opt_str("category")?.filter(|category| !category.trim().is_empty()).unwrap_or_else(|| "Mine".to_owned());
    let negative = p.bool_or("negative", false)?;
    let id = session.edit("Add snippet", |workspace| {
        room(workspace.snippets.len(), MAX_SNIPPETS, "snippets")?;
        let id = workspace.next_id();
        workspace.snippets.push(Snippet { id, category, name, text, negative });
        Ok(id)
    })?;
    Ok(json!({ "id": id }))
}

fn update_snippet(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(SNIPPET_UPDATE, params);
    let id = p.opt_u64("id")?.ok_or(CommandError::BadParam { command: SNIPPET_UPDATE, name: "id", expected: "a snippet id" })?;
    let (category, name, text) = (p.opt_str("category")?, p.opt_str("name")?, p.opt_str("text")?);
    let negative = p.get("negative").and_then(Value::as_bool);
    session.edit("Edit snippet", |workspace| {
        let snippet = workspace
            .snippets
            .iter_mut()
            .find(|snippet| snippet.id == id)
            .ok_or_else(|| CommandError::NotFound(format!("There is no snippet {id}.")))?;
        if let Some(category) = category {
            snippet.category = category;
        }
        if let Some(name) = name {
            snippet.name = name;
        }
        if let Some(text) = text {
            snippet.text = text;
        }
        if let Some(negative) = negative {
            snippet.negative = negative;
        }
        Ok(())
    })?;
    Ok(Value::Null)
}

fn delete_snippet(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let id = Params::new(SNIPPET_DELETE, params).opt_u64("id")?.ok_or(CommandError::BadParam {
        command: SNIPPET_DELETE,
        name: "id",
        expected: "a snippet id",
    })?;
    session.edit("Delete snippet", |workspace| {
        let before = workspace.snippets.len();
        workspace.snippets.retain(|snippet| snippet.id != id);
        if workspace.snippets.len() == before { Err(CommandError::NotFound(format!("There is no snippet {id}."))) } else { Ok(()) }
    })?;
    Ok(Value::Null)
}

fn list_snippets(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    Ok(serde_json::to_value(&session.workspace().snippets).unwrap_or_default())
}

fn set_wildcard(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(WILDCARD_SET, params);
    let name: String = p.str("name")?.trim().chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect();
    if name.is_empty() {
        return Err(CommandError::BadParam { command: WILDCARD_SET, name: "name", expected: "letters, digits, - or _" });
    }
    let values: Vec<String> = match p.get("values") {
        Some(Value::String(text)) => text.lines().map(str::trim).filter(|line| !line.is_empty()).map(str::to_owned).collect(),
        _ => p.strings("values")?,
    };
    session.edit("Save wildcard list", |workspace| {
        match workspace.wildcards.iter_mut().find(|list| list.name.eq_ignore_ascii_case(&name)) {
            Some(list) => list.values = values,
            None => {
                room(workspace.wildcards.len(), MAX_WILDCARD_LISTS, "wildcard lists")?;
                workspace.wildcards.push(WildcardList { name: name.clone(), values });
            }
        }
        Ok(())
    })?;
    Ok(json!({ "name": name }))
}

fn delete_wildcard(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let name = Params::new(WILDCARD_DELETE, params).str("name")?;
    session.edit("Delete wildcard list", |workspace| {
        let before = workspace.wildcards.len();
        workspace.wildcards.retain(|list| !list.name.eq_ignore_ascii_case(&name));
        if workspace.wildcards.len() == before { Err(CommandError::NotFound(format!("There is no wildcard list \"{name}\"."))) } else { Ok(()) }
    })?;
    Ok(Value::Null)
}

fn list_wildcards(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    Ok(serde_json::to_value(&session.workspace().wildcards).unwrap_or_default())
}

/// The style picked for the form from a LoRA (trigger words are added to the prompt by default).
pub fn style_from_lora(lora: &superimage_core::remote::Lora) -> StyleChoice {
    StyleChoice { slug: lora.slug.clone(), name: lora.name.clone(), trigger_words: lora.trigger_words.clone(), add_trigger_words: true }
}

/// A JSON object with one image reference, for `draft.setImage`.
pub fn image_param(image: &ImageRef) -> Value {
    serde_json::to_value(image).unwrap_or_default()
}

/// Gem form values for a field (helper for panels).
pub fn gem_value<'a>(draft: &'a Draft, field: &str) -> Option<&'a Value> {
    draft.gem_values.get(field)
}

/// An empty object, for commands without parameters.
pub fn no_params() -> Value {
    Value::Object(Map::new())
}
