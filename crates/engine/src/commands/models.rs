//! Models, accounts and profiles, settings, statistics, watch folders, and the session summary.

use std::collections::HashMap;

use jiff::tz::TimeZone;
use serde_json::{Value, json};
use superimage_api::ModelList;
use superimage_core::first_seen::{Listed, Seen};
use superimage_core::library::ModelNote;
use superimage_core::remote::{Account, Category, Model};
use superimage_core::settings::Profile;
use superimage_core::{ModelKind, RemoteId, Settings, now_millis};

use super::{CommandSpec, Params, always, needs_key};
use crate::tasks::{TaskKind, TaskOutput};
use crate::{CommandError, Notice, Session};

pub const MODELS_REFRESH: &str = "models.refresh";
pub const MODELS_LIST: &str = "models.list";
pub const MODELS_GET: &str = "models.get";
pub const MODELS_SELECT: &str = "models.select";
pub const MODELS_LORAS: &str = "models.loras";
pub const MODELS_CHARACTERS: &str = "models.characters";
pub const MODELS_RELOAD: &str = "models.reload";
pub const MODELS_SET_NOTE: &str = "models.setNote";
pub const MODELS_TOGGLE_FAVORITE: &str = "models.toggleFavorite";
pub const ACCOUNT_REFRESH: &str = "account.refresh";
pub const PROFILE_ADD: &str = "profile.add";
pub const PROFILE_SET_KEY: &str = "profile.setKey";
pub const PROFILE_SWITCH: &str = "profile.switch";
pub const PROFILE_RENAME: &str = "profile.rename";
pub const PROFILE_REMOVE: &str = "profile.remove";
pub const SETTINGS_GET: &str = "settings.get";
pub const SETTINGS_UPDATE: &str = "settings.update";
pub const STATS_USAGE: &str = "stats.usage";
pub const SESSION_INSPECT: &str = "session.inspect";

const fn spec(id: &'static str, label: &'static str, group: &'static str, help: &'static str, params: &'static str, run: super::Run) -> CommandSpec {
    CommandSpec { id, label, group, help, shortcut: None, params, query: false, spends: false, enabled: always, run }
}

pub(crate) const SPECS: &[CommandSpec] = &[
    CommandSpec {
        enabled: needs_key,
        ..spec(
            MODELS_REFRESH,
            "Refresh models",
            "Models",
            "Loads the model catalog (classic, premium and video models) from Supermachine.",
            "{}",
            refresh_models,
        )
    },
    CommandSpec {
        query: true,
        ..spec(
            MODELS_LIST,
            "List models",
            "Models",
            "The catalog, filtered. Each model says when the app first saw it listed (firstSeen, Unix ms; the API has no dates) and whether it is new (first seen in the last 14 days, after the first listing).",
            "{kind?: classic|premium|video, category?, text?, favorites?, capability?, new?, sort?: name|newest}",
            list_models,
        )
    },
    CommandSpec {
        query: true,
        ..spec(MODELS_GET, "Model details", "Models", "Everything about one model, with your notes.", "{model | id}", get_model)
    },
    spec(MODELS_SELECT, "Show model", "Models", "Shows a model in the model browser.", "{model | id}", select_model),
    CommandSpec {
        enabled: needs_key,
        ..spec(
            MODELS_LORAS,
            "Load LoRA styles",
            "Models",
            "Loads the LoRA styles a model supports, each with its categories.",
            "{model? | id?}",
            loras,
        )
    },
    CommandSpec {
        enabled: needs_key,
        ..spec(
            MODELS_CHARACTERS,
            "Load characters",
            "Models",
            "Loads the consistent characters a model supports, each with its categories.",
            "{model? | id?}",
            characters,
        )
    },
    CommandSpec {
        enabled: needs_key,
        ..spec(
            MODELS_RELOAD,
            "Reload model",
            "Models",
            "Asks Supermachine for one premium model again (its current inputs and price); other models reload with the whole list.",
            "{model? | id?}",
            reload_model,
        )
    },
    spec(MODELS_SET_NOTE, "Edit model notes", "Models", "Your own notes and rating (0-5) for a model.", "{model | id, notes?, rating?}", set_note),
    spec(MODELS_TOGGLE_FAVORITE, "Star model", "Models", "Stars or unstars a model; starred models come first.", "{model | id}", toggle_favorite),
    CommandSpec {
        enabled: needs_key,
        ..spec(ACCOUNT_REFRESH, "Refresh balance", "Account", "Reloads the account: plan, credits and gems.", "{}", refresh_account)
    },
    spec(
        PROFILE_ADD,
        "Add account…",
        "Account",
        "Adds a Supermachine account (the key goes into the system keychain) and switches to it. With verify, Supermachine is asked first and a rejected key is not stored (the answer is a task).",
        "{name, key, verify?}",
        add_profile,
    ),
    spec(
        PROFILE_SET_KEY,
        "Change API key",
        "Account",
        "Replaces the API key of a profile. With verify, Supermachine is asked first (the answer is a task).",
        "{id?, key, verify?}",
        set_key,
    ),
    spec(PROFILE_SWITCH, "Switch account", "Account", "Makes another profile the active one.", "{id}", switch_profile),
    spec(PROFILE_RENAME, "Rename account", "Account", "Renames a profile.", "{id?, name}", rename_profile),
    spec(PROFILE_REMOVE, "Remove account", "Account", "Removes a profile and deletes its key from the keychain.", "{id}", remove_profile),
    CommandSpec { query: true, ..spec(SETTINGS_GET, "Get settings", "Settings", "All preferences.", "{}", get_settings) },
    spec(
        SETTINGS_UPDATE,
        "Change settings",
        "Settings",
        "Changes preferences with a JSON merge patch, e.g. {\"budget\": {\"dailyCredits\": 50}}.",
        "{patch: {group: {setting: value}}}, or the groups themselves",
        update_settings,
    ),
    CommandSpec {
        query: true,
        ..spec(
            STATS_USAGE,
            "Usage statistics",
            "Account",
            "Credits and gems spent per day, model and kind, for every account or one of them.",
            "{days?, profile?: profile id or \"active\"}",
            usage,
        )
    },
    CommandSpec {
        query: true,
        ..spec(SESSION_INSPECT, "Session summary", "Help", "Account, form, queue, selection and spending at a glance.", "{}", inspect)
    },
];

fn failed(error: impl ToString) -> CommandError {
    CommandError::Failed(error.to_string())
}

fn refresh_models(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    if session.busy(&TaskKind::Catalog) {
        return Ok(json!({ "running": true }));
    }
    let api = session.services.api.clone();
    let id = session.start_task(TaskKind::Catalog, "Loading models", move |_| {
        let images = api.models(ModelList::Images).map_err(|error| error.to_string())?;
        // Video models need gems; a failure there should not cost the image catalog.
        let videos = api.models(ModelList::Videos).ok();
        let categories = api.model_categories().ok();
        Ok(TaskOutput::Catalog { images, videos, categories })
    });
    Ok(json!({ "task": id }))
}

pub(crate) fn catalog_loaded(session: &mut Session, images: Vec<Model>, videos: Option<Vec<Model>>, categories: Option<Vec<Category>>) -> Value {
    let mut models = images;
    let complete = videos.is_some();
    // What could not be listed this time stays as it was.
    let videos = videos.unwrap_or_else(|| session.catalog.models.iter().filter(|model| model.kind() == ModelKind::Video).cloned().collect());
    for video in videos {
        if !models.iter().any(|model| model.id == video.id) {
            models.push(video);
        }
    }
    session.catalog.models = models;
    if let Some(categories) = categories {
        session.catalog.categories = categories;
    }
    // A list without the video models (a hiccup) is of use, but not up to date: it is asked for
    // again at the next occasion.
    if complete {
        session.catalog.fetched_at = now_millis();
    }
    // A fresh listing is the moment to try models again that were "not found" before.
    session.catalog.limits.unavailable.clear();
    session.save_catalog();
    let fresh = record_first_seen(session);
    // A fresh form gets a sensible model.
    let missing = session.draft().model_id.as_ref().is_none_or(|id| session.catalog.model(id).is_none());
    if missing && let Some(model) = session.catalog.default_model().cloned() {
        let _ = session.edit("Choose model", |workspace| {
            workspace.draft.adapt_to(&model);
            Ok(())
        });
    }
    json!({
        "models": session.catalog.models.len(),
        "classic": session.catalog.count(ModelKind::Classic),
        "premium": session.catalog.count(ModelKind::GemImage),
        "video": session.catalog.count(ModelKind::Video),
        "new": fresh,
    })
}

/// Notes the models this listing shows for the first time (the API gives no date) and says so
/// when there are new ones. Returns their titles.
fn record_first_seen(session: &mut Session) -> Vec<String> {
    let listing: Vec<Listed<'_>> =
        session.catalog.models.iter().map(|model| Listed { id: &model.id, title: &model.title, kind: model.kind() }).collect();
    let fresh = match session.services.library.record_models_seen(&listing, now_millis()) {
        Ok(ids) => ids,
        Err(error) => {
            log::warn!("couldn't note when the models were first seen: {error}");
            Vec::new()
        }
    };
    let titles: Vec<String> = fresh.iter().filter_map(|id| session.catalog.model(id)).map(|model| model.title.clone()).collect();
    if !titles.is_empty() {
        let title = if titles.len() == 1 { "A new model on Supermachine".to_owned() } else { format!("{} new models on Supermachine", titles.len()) };
        session.notice(Notice::info(title, format!("{}. Sort the Models page by newest to see them first.", titles.join(", "))));
    }
    titles
}

/// When each model was first listed: the record, else the start-order guess (a catalog loaded
/// from the cache before this library ever recorded a listing).
pub fn first_seen_of(session: &Session) -> HashMap<RemoteId, Seen> {
    let mut seen = session.library().models_seen().unwrap_or_default();
    for model in &session.catalog.models {
        seen.entry(model.id.clone()).or_insert_with(|| Seen::assumed(&model.title));
    }
    seen
}

fn seen_json(seen: Option<&Seen>, now: i64) -> Value {
    match seen {
        Some(seen) => json!({ "firstSeen": seen.first_seen, "initial": seen.initial, "new": seen.is_new(now) }),
        None => json!({ "firstSeen": null, "initial": true, "new": false }),
    }
}

fn model_of(session: &Session, p: &Params<'_>) -> Result<Model, CommandError> {
    let key = p.opt_str("model")?.or(p.opt_str("id")?);
    let model = match key {
        Some(key) => session.catalog.find(&key),
        None => session.selection.model.as_ref().and_then(|id| session.catalog.model(id)).or_else(|| session.draft_model()),
    };
    model.cloned().ok_or_else(|| CommandError::NotFound("No such model; refresh the models or check the id.".into()))
}

fn list_models(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(MODELS_LIST, params);
    let kind = p.opt_str("kind")?;
    let category = p.opt_str("category")?.map(|category| category.to_lowercase());
    let text = p.opt_str("text")?.map(|text| text.to_lowercase());
    let favorites = p.bool_or("favorites", false)?;
    let capability = p.opt_str("capability")?;
    let only_new = p.bool_or("new", false)?;
    let newest = match p.opt_str("sort")?.as_deref() {
        None | Some("name" | "listed") => false,
        Some("newest") => true,
        Some(_) => return Err(CommandError::BadParam { command: MODELS_LIST, name: "sort", expected: "name or newest" }),
    };
    let seen = first_seen_of(session);
    let now = now_millis();
    let starred = &session.settings.favorite_models;
    let mut models: Vec<&Model> = session.catalog.models.iter().collect();
    if newest {
        let time = |model: &Model| seen.get(&model.id).map_or(i64::MIN, |seen| seen.first_seen);
        models.sort_by(|a, b| time(b).cmp(&time(a)).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())));
    }
    let models: Vec<Value> = models
        .into_iter()
        .filter(|model| match kind.as_deref() {
            Some("classic") => model.kind() == ModelKind::Classic,
            Some("premium" | "gem") => model.kind() == ModelKind::GemImage,
            Some("video") => model.kind() == ModelKind::Video,
            _ => true,
        })
        .filter(|model| category.as_ref().is_none_or(|category| model.categories.iter().any(|c| c.name.to_lowercase() == *category)))
        .filter(|model| text.as_ref().is_none_or(|text| model.title.to_lowercase().contains(text) || model.description.to_lowercase().contains(text)))
        .filter(|model| !favorites || starred.contains(&model.id.0))
        .filter(|model| !only_new || seen.get(&model.id).is_some_and(|seen| seen.is_new(now)))
        .filter(|model| match capability.as_deref() {
            Some("img2img") => model.capabilities.img2img,
            Some("lora") => model.capabilities.lora,
            Some("character") => model.capabilities.character,
            Some("controlnet") => model.capabilities.controlnet,
            _ => true,
        })
        .map(|model| {
            let mut item = json!({"id": model.id, "slug": model.slug, "title": model.title, "kind": model.kind(), "categories": model.categories.iter().map(|c| &c.name).collect::<Vec<_>>(),
                   "price": model.price_range(), "capabilities": model.capabilities, "favorite": starred.contains(&model.id.0)});
            if let (Some(item), Value::Object(seen)) = (item.as_object_mut(), seen_json(seen.get(&model.id), now)) {
                item.extend(seen);
            }
            item
        })
        .collect();
    Ok(Value::Array(models))
}

fn get_model(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let model = model_of(session, &Params::new(MODELS_GET, params))?;
    let note = session.library().model_note(&model.id).unwrap_or_default();
    let seen = first_seen_of(session).remove(&model.id);
    Ok(json!({ "model": model, "kind": model.kind(), "price": model.price_range(), "note": note,
               "seen": seen_json(seen.as_ref(), now_millis()),
               "loras": session.catalog.loras.get(&model.id), "characters": session.catalog.characters.get(&model.id) }))
}

fn select_model(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let model = model_of(session, &Params::new(MODELS_SELECT, params))?;
    session.selection.model = Some(model.id.clone());
    Ok(Value::Null)
}

fn loras(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let model = model_of(session, &Params::new(MODELS_LORAS, params))?;
    if let Some(loras) = session.catalog.loras.get(&model.id) {
        return Ok(json!({ "loras": loras }));
    }
    let api = session.services.api.clone();
    let id = model.id.clone();
    let known = session.catalog.lora_categories.clone();
    let task = session.start_task(TaskKind::Loras(model.id.clone()), "Loading LoRA styles", move |_| {
        let mut loras = api.loras(&id, None).map_err(|error| error.to_string())?;
        let categories = if known.is_empty() { api.lora_categories().unwrap_or_default() } else { known };
        // The items do not name their category: list each category once and note it.
        if !loras.is_empty() {
            for category in &categories {
                let Ok(members) = api.loras(&id, Some(&category.id)) else { continue };
                for lora in loras.iter_mut().filter(|lora| members.iter().any(|member| member.id == lora.id)) {
                    lora.categories.push(category.name.clone());
                }
            }
        }
        Ok(TaskOutput::Loras { model: id, loras, categories })
    });
    Ok(json!({ "task": task }))
}

fn characters(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let model = model_of(session, &Params::new(MODELS_CHARACTERS, params))?;
    if let Some(characters) = session.catalog.characters.get(&model.id) {
        return Ok(json!({ "characters": characters }));
    }
    let api = session.services.api.clone();
    let id = model.id.clone();
    let known = session.catalog.character_categories.clone();
    let task = session.start_task(TaskKind::Characters(model.id.clone()), "Loading characters", move |_| {
        let mut characters = api.characters(&id, None).map_err(|error| error.to_string())?;
        let categories = if known.is_empty() { api.character_categories().unwrap_or_default() } else { known };
        if !characters.is_empty() {
            for category in &categories {
                let Ok(members) = api.characters(&id, Some(&category.id)) else { continue };
                for character in characters.iter_mut().filter(|character| members.iter().any(|member| member.id == character.id)) {
                    character.categories.push(category.name.clone());
                }
            }
        }
        Ok(TaskOutput::Characters { model: id, characters, categories })
    });
    Ok(json!({ "task": task }))
}

fn reload_model(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let model = model_of(session, &Params::new(MODELS_RELOAD, params))?;
    if model.kind() != ModelKind::GemImage {
        // Classic and video models come only with the whole listing.
        return refresh_models(session, &Value::Null);
    }
    let api = session.services.api.clone();
    let id = model.id.clone();
    let task = session.start_task(TaskKind::Model(model.id.clone()), "Loading the model again", move |_| {
        api.gem_model(&id).map(|model| TaskOutput::ModelReloaded(Box::new(model))).map_err(|error| error.to_string())
    });
    Ok(json!({ "task": task }))
}

/// Folds a premium model asked for again into the catalog: its price and inputs (the single
/// answer carries nothing else).
pub(crate) fn model_reloaded(session: &mut Session, fresh: Model) -> Value {
    let Some(model) = session.catalog.models.iter_mut().find(|model| model.id == fresh.id) else {
        return json!({ "reloaded": false });
    };
    if fresh.gem_price.is_some() {
        model.gem_price = fresh.gem_price;
    }
    if !fresh.inputs.is_empty() {
        match model.input_schema.as_mut() {
            Some(schema) => {
                schema.inputs = fresh.inputs;
                if let Some(price) = fresh.gem_price.filter(|price| *price > 0.0) {
                    schema.base_cost = Some(price);
                }
            }
            None => model.inputs = fresh.inputs,
        }
    }
    if !fresh.description.is_empty() {
        model.description = fresh.description;
    }
    if fresh.featured_image.is_some() {
        model.featured_image = fresh.featured_image;
    }
    let answer = json!({ "reloaded": true, "model": model.id, "price": model.price_range() });
    session.save_catalog();
    answer
}

fn set_note(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(MODELS_SET_NOTE, params);
    let model = model_of(session, &p)?;
    let mut note = session.library().model_note(&model.id).unwrap_or(ModelNote { model_id: model.id.clone(), ..ModelNote::default() });
    if let Some(notes) = p.opt_str("notes")? {
        note.notes = notes;
    }
    if let Some(rating) = p.opt_u64("rating")? {
        note.rating = rating.min(5) as u8;
    }
    session.library().set_model_note(&note).map_err(failed)?;
    session.library_changed();
    Ok(Value::Null)
}

fn toggle_favorite(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let model = model_of(session, &Params::new(MODELS_TOGGLE_FAVORITE, params))?;
    let mut settings = session.settings.clone();
    let starred = if settings.favorite_models.contains(&model.id.0) {
        settings.favorite_models.retain(|id| id != &model.id.0);
        false
    } else {
        settings.favorite_models.push(model.id.0.clone());
        true
    };
    session.set_settings(settings);
    Ok(json!({ "favorite": starred }))
}

fn refresh_account(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let api = session.services.api.clone();
    let profile_id = session.active_profile_id();
    let id = session.start_task(TaskKind::Account, "Loading the account", move |_| {
        api.account().map(|account| TaskOutput::Account { profile_id, account }).map_err(|error| error.to_string())
    });
    Ok(json!({ "task": id }))
}

pub(crate) fn account_loaded(session: &mut Session, profile_id: &str, account: Account) -> Value {
    let mut settings = session.settings.clone();
    if let Some(profile) = settings.profiles.iter_mut().find(|profile| profile.id == profile_id)
        && profile.email != account.email
    {
        profile.email = account.email.clone();
        session.set_settings(settings);
    }
    // Ignore an answer that arrives after the user switched to another profile.
    if session.active_profile_id() == profile_id || profile_id.is_empty() {
        session.shared.note_balance(profile_id, Some(account.credits), Some(account.gems));
        session.account = Some(account.clone());
        session.account_error = None;
    }
    serde_json::to_value(&account).unwrap_or_default()
}

/// "…r17rto": the end of a key, enough to tell keys apart.
fn key_hint(key: &str) -> String {
    let tail: String = key.chars().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect();
    format!("…{tail}")
}

fn valid_key(command: &'static str, key: &str) -> Result<String, CommandError> {
    let key = key.trim().to_owned();
    if key.len() < 8 || key.contains(char::is_whitespace) {
        return Err(CommandError::BadParam { command, name: "key", expected: "a Supermachine API key (sk-…)" });
    }
    Ok(key)
}

/// Asks Supermachine whether it accepts `key` (on a worker); the task's answer stores it.
fn start_key_check(session: &mut Session, profile: Option<String>, name: String, key: String) -> Result<Value, CommandError> {
    let api = session.services.api.clone();
    let id = session.start_task(TaskKind::KeyCheck, "Checking the API key", move |_| {
        api.check_key(&key).map(|account| TaskOutput::KeyChecked { profile, name, key, account }).map_err(|error| match error {
            superimage_api::ApiError::Unauthorized => {
                "Supermachine does not accept this key. Copy it again from supermachine.art → Profile → API.".to_owned()
            }
            other => other.to_string(),
        })
    });
    Ok(json!({ "task": id }))
}

/// A checked key arrived: store it, unless the dialog that asked was cancelled meanwhile.
pub(crate) fn key_checked(
    session: &mut Session,
    task: crate::tasks::TaskId,
    profile: Option<String>,
    name: String,
    key: String,
    account: Account,
) -> Result<Value, String> {
    if session.tasks.get(&task).is_some_and(|record| record.cancel.load(std::sync::atomic::Ordering::Relaxed)) {
        return Err("Cancelled; the key was not stored.".into());
    }
    let id = match profile {
        None => store_profile(session, name, &key).map_err(|error| error.to_string())?,
        Some(id) => {
            store_key(session, &id, &key).map_err(|error| error.to_string())?;
            id
        }
    };
    if id == session.active_profile_id() {
        session.apply_key();
        account_loaded(session, &id, account);
        if session.catalog_is_stale() {
            refresh_models(session, &Value::Null).map_err(|error| error.to_string())?;
        }
    }
    Ok(json!({ "id": id }))
}

fn store_profile(session: &mut Session, name: String, key: &str) -> Result<String, CommandError> {
    let id = superimage_platform::random_id();
    session.services.keys.set(&id, key).map_err(|error| CommandError::Failed(format!("Couldn't store the key: {error}")))?;
    let mut settings = session.settings.clone();
    settings.profiles.push(Profile { id: id.clone(), name, email: String::new(), key_hint: key_hint(key) });
    settings.active_profile = id.clone();
    session.set_settings(settings);
    Ok(id)
}

fn store_key(session: &mut Session, id: &str, key: &str) -> Result<(), CommandError> {
    session.services.keys.set(id, key).map_err(|error| CommandError::Failed(format!("Couldn't store the key: {error}")))?;
    let mut settings = session.settings.clone();
    if let Some(profile) = settings.profiles.iter_mut().find(|profile| profile.id == id) {
        profile.key_hint = key_hint(key);
    }
    session.set_settings(settings);
    Ok(())
}

fn add_profile(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(PROFILE_ADD, params);
    let key = valid_key(PROFILE_ADD, &p.str("key")?)?;
    let name =
        p.opt_str("name")?.filter(|name| !name.trim().is_empty()).unwrap_or_else(|| format!("Account {}", session.settings.profiles.len() + 1));
    if p.bool_or("verify", false)? {
        return start_key_check(session, None, name, key);
    }
    let id = store_profile(session, name, &key)?;
    session.apply_key();
    refresh_account(session, &Value::Null)?;
    if session.catalog_is_stale() {
        refresh_models(session, &Value::Null)?;
    }
    Ok(json!({ "id": id }))
}

fn profile_id(session: &Session, p: &Params<'_>) -> Result<String, CommandError> {
    let id = p.opt_str("id")?.unwrap_or_else(|| session.active_profile_id());
    if session.settings.profiles.iter().any(|profile| profile.id == id) {
        Ok(id)
    } else {
        Err(CommandError::NotFound(format!("There is no profile \"{id}\".")))
    }
}

fn set_key(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(PROFILE_SET_KEY, params);
    let id = profile_id(session, &p)?;
    let key = valid_key(PROFILE_SET_KEY, &p.str("key")?)?;
    if p.bool_or("verify", false)? {
        return start_key_check(session, Some(id), String::new(), key);
    }
    store_key(session, &id, &key)?;
    if id == session.active_profile_id() {
        session.apply_key();
        refresh_account(session, &Value::Null)?;
    }
    Ok(Value::Null)
}

fn switch_profile(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let id = profile_id(session, &Params::new(PROFILE_SWITCH, params))?;
    let mut settings = session.settings.clone();
    settings.active_profile = id;
    session.set_settings(settings);
    session.apply_key();
    if session.has_key() {
        refresh_account(session, &Value::Null)?;
    }
    Ok(Value::Null)
}

fn rename_profile(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(PROFILE_RENAME, params);
    let id = profile_id(session, &p)?;
    let name = p.str("name")?;
    let mut settings = session.settings.clone();
    if let Some(profile) = settings.profiles.iter_mut().find(|profile| profile.id == id) {
        profile.name = name;
    }
    session.set_settings(settings);
    Ok(Value::Null)
}

fn remove_profile(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let id = profile_id(session, &Params::new(PROFILE_REMOVE, params))?;
    if let Err(error) = session.services.keys.delete(&id) {
        session.notice(Notice::error("The key could not be removed from the keychain", error.to_string()));
    }
    let mut settings = session.settings.clone();
    settings.profiles.retain(|profile| profile.id != id);
    if settings.active_profile == id {
        settings.active_profile = settings.profiles.first().map(|profile| profile.id.clone()).unwrap_or_default();
    }
    session.set_settings(settings);
    session.apply_key();
    // Another profile may have become the active one: show its balance.
    if session.has_key() {
        refresh_account(session, &Value::Null)?;
    }
    Ok(Value::Null)
}

fn get_settings(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    Ok(serde_json::to_value(session.settings()).unwrap_or_default())
}

fn update_settings(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let patch = params.get("patch").cloned().unwrap_or_else(|| params.clone());
    // Profiles change through their own commands (the keychain must follow).
    if patch.get("profiles").is_some() {
        return Err(CommandError::BadParam { command: SETTINGS_UPDATE, name: "patch.profiles", expected: "profile.* commands instead" });
    }
    let settings: Settings =
        session.settings.patched(&patch).map_err(|error| CommandError::Failed(format!("The settings change was not applied: {error}")))?;
    session.set_settings(settings);
    Ok(serde_json::to_value(session.settings()).unwrap_or_default())
}

fn usage(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let params = Params::new(STATS_USAGE, params);
    let days = params.opt_u64("days")?.unwrap_or(30).clamp(1, 3650) as i64;
    let profile = params.opt_str("profile")?.map(|id| if id == "active" { session.active_profile_id() } else { id });
    // The first moment of the first day: counted in days, not in 24 hours, or a clock change would cut it.
    let first = crate::today().checked_sub(jiff::Span::new().days(days - 1)).unwrap_or_else(|_| crate::today());
    let report = session.library().usage(crate::start_of_day(first), &TimeZone::system(), profile.as_deref()).map_err(failed)?;
    Ok(json!({ "days": days, "report": report, "spent": session.spent() }))
}

fn inspect(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    Ok(session.inspect())
}

/// The model ids a script may name: id, slug or title.
pub fn resolve_model(session: &Session, key: &str) -> Option<RemoteId> {
    session.catalog.find(key).map(|model| model.id.clone())
}
