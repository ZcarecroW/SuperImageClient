//! The local library: search, selection, ratings, tags, notes, deleting, importing, exporting.

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use superimage_core::library::normalize_tag;
use superimage_core::{ImageId, LibraryQuery};

use super::{CommandSpec, Params, always};
use crate::tasks::{TaskKind, TaskOutput};
use crate::{CommandError, Session};

pub const LIBRARY_SEARCH: &str = "library.search";
pub const LIBRARY_GET: &str = "library.get";
pub const LIBRARY_SELECT: &str = "library.select";
pub const LIBRARY_RATE: &str = "library.setRating";
pub const LIBRARY_FAVORITE: &str = "library.setFavorite";
pub const LIBRARY_TOGGLE_FAVORITE: &str = "library.toggleFavorite";
pub const LIBRARY_ADD_TAGS: &str = "library.addTags";
pub const LIBRARY_REMOVE_TAGS: &str = "library.removeTags";
pub const LIBRARY_SET_TITLE: &str = "library.setTitle";
pub const LIBRARY_SET_NOTES: &str = "library.setNotes";
pub const LIBRARY_DELETE: &str = "library.delete";
pub const LIBRARY_IMPORT: &str = "library.import";
pub const LIBRARY_SAVE_TO: &str = "library.saveTo";
pub const LIBRARY_EXPORT_ZIP: &str = "library.exportZip";
pub const LIBRARY_CONTACT_SHEET: &str = "library.contactSheet";
pub const LIBRARY_LINEAGE: &str = "library.lineage";
pub const LIBRARY_TAGS: &str = "library.tags";

const fn spec(id: &'static str, label: &'static str, help: &'static str, params: &'static str, run: super::Run) -> CommandSpec {
    CommandSpec { id, label, group: "Library", help, shortcut: None, params, query: false, spends: false, enabled: always, run }
}

pub(crate) const SPECS: &[CommandSpec] = &[
    CommandSpec {
        query: true,
        ..spec(
            LIBRARY_SEARCH,
            "Search library",
            "Finds library images by text (prompt, title, tags, notes) and filters.",
            "{text?, modelId?, kinds?, minRating?, favoritesOnly?, tag?, since?, until?, folderId?, gridId?, parentId?, sort?: newest|oldest|rating|relevance, limit?, offset?}",
            search,
        )
    },
    CommandSpec { query: true, ..spec(LIBRARY_GET, "Get image", "One library image with everything stored about it.", "{id?}", get) },
    spec(LIBRARY_SELECT, "Select images", "Selects library images (what commands act on when given no ids).", "{ids, focus?}", select),
    spec(LIBRARY_RATE, "Rate", "Sets the star rating (0-5) of images.", "{ids?, rating}", set_rating),
    spec(LIBRARY_FAVORITE, "Set favourite", "Marks images as favourites or not.", "{ids?, favorite}", set_favorite),
    CommandSpec {
        shortcut: Some("F"),
        ..spec(LIBRARY_TOGGLE_FAVORITE, "Toggle favourite", "Flips the favourite mark of the selected images.", "{ids?}", toggle_favorite)
    },
    spec(LIBRARY_ADD_TAGS, "Add tags", "Adds tags to images.", "{ids?, tags}", add_tags),
    spec(LIBRARY_REMOVE_TAGS, "Remove tags", "Removes tags from images.", "{ids?, tags}", remove_tags),
    spec(LIBRARY_SET_TITLE, "Set title", "Gives an image a title.", "{id?, title}", set_title),
    spec(LIBRARY_SET_NOTES, "Set notes", "Writes notes on an image.", "{id?, notes}", set_notes),
    // No shortcut here: the window's Delete key goes through a confirmation (ui.library.delete).
    CommandSpec {
        ..spec(
            LIBRARY_DELETE,
            "Delete images",
            "Removes images from the library and moves their files to the recycle bin (keepFiles: true leaves them where they are). With cloud: true also from the Supermachine gallery, for good.",
            "{ids?, keepFiles?, cloud?}",
            delete,
        )
    },
    spec(LIBRARY_IMPORT, "Import images", "Copies image files into the library.", "{paths}", import),
    spec(
        LIBRARY_SAVE_TO,
        "Save to folder",
        "Copies images into a folder, named by the file-name template (Settings → Export, or `template`). Never overwrites: a taken name gets \" (2)\". The folder joins the recent folders.",
        "{ids?, folder: absolute path, template?}",
        save_to,
    ),
    spec(
        LIBRARY_EXPORT_ZIP,
        "Export as ZIP",
        "Writes the images, a JSON file per image with its settings, and an index into a ZIP file.",
        "{ids?, path}",
        export_zip,
    ),
    spec(
        LIBRARY_CONTACT_SHEET,
        "Export contact sheet",
        "Writes the images as one PNG grid (cells: ids in grid order, null for an empty cell).",
        "{ids? | cells?, path, columns?, cell?}",
        contact_sheet,
    ),
    CommandSpec {
        query: true,
        ..spec(LIBRARY_LINEAGE, "Show family", "The image's ancestors and descendants (upscales, edits, variations).", "{id?}", lineage)
    },
    CommandSpec { query: true, ..spec(LIBRARY_TAGS, "List tags", "Every tag with how many images carry it.", "{}", tags) },
];

fn failed(error: impl ToString) -> CommandError {
    CommandError::Failed(error.to_string())
}

fn search(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let query: LibraryQuery = serde_json::from_value(params.clone()).map_err(|_| CommandError::BadParam {
        command: LIBRARY_SEARCH,
        name: "params",
        expected: "search fields (see `commands`)",
    })?;
    let query = LibraryQuery { limit: query.limit.clamp(1, 1000), ..query };
    let result = session.library().search(&query).map_err(failed)?;
    Ok(json!({ "total": result.total, "images": result.images }))
}

fn get(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let id = Params::new(LIBRARY_GET, params).image("id", session)?;
    let image = session.library().get(id).map_err(failed)?.ok_or_else(|| CommandError::NotFound(format!("There is no library image #{id}.")))?;
    let path = session.library().file_path(&image);
    let mut value = serde_json::to_value(&image).unwrap_or_default();
    if let Some(object) = value.as_object_mut() {
        object.insert("path".into(), Value::from(path.to_string_lossy().into_owned()));
    }
    Ok(value)
}

/// Selecting is not an edit: no undo step.
fn select(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(LIBRARY_SELECT, params);
    let ids: Vec<ImageId> = match p.get("ids") {
        None => Vec::new(),
        Some(Value::Array(none)) if none.is_empty() => Vec::new(),
        Some(_) => p.images("ids", session)?,
    };
    let focus = match p.get("focus") {
        Some(_) => Some(p.image("focus", session)?),
        None => ids.last().copied(),
    };
    session.selection.images = ids;
    session.selection.focus = focus;
    Ok(Value::Null)
}

fn set_rating(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(LIBRARY_RATE, params);
    let ids = p.images("ids", session)?;
    let rating = p.opt_u64("rating")?.filter(|rating| *rating <= 5).ok_or(CommandError::BadParam {
        command: LIBRARY_RATE,
        name: "rating",
        expected: "0 to 5",
    })? as u8;
    let changed = session.library().set_rating(&ids, rating).map_err(failed)?;
    session.library_changed();
    Ok(json!({ "changed": changed }))
}

fn set_favorite(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(LIBRARY_FAVORITE, params);
    let ids = p.images("ids", session)?;
    let favorite = p.bool_or("favorite", true)?;
    let changed = session.library().set_favorite(&ids, favorite).map_err(failed)?;
    session.library_changed();
    Ok(json!({ "changed": changed }))
}

fn toggle_favorite(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let ids = Params::new(LIBRARY_TOGGLE_FAVORITE, params).images("ids", session)?;
    let images = session.library().get_many(&ids).map_err(failed)?;
    // All on unless all are already on.
    let favorite = !images.iter().all(|image| image.favorite);
    session.library().set_favorite(&ids, favorite).map_err(failed)?;
    session.library_changed();
    Ok(json!({ "favorite": favorite }))
}

fn tag_list(p: &Params<'_>) -> Result<Vec<String>, CommandError> {
    let tags: Vec<String> = p.strings("tags")?.iter().filter_map(|tag| normalize_tag(tag)).collect();
    if tags.is_empty() { Err(CommandError::BadParam { command: p.command, name: "tags", expected: "one or more tags" }) } else { Ok(tags) }
}

fn add_tags(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(LIBRARY_ADD_TAGS, params);
    let ids = p.images("ids", session)?;
    let tags = tag_list(&p)?;
    let changed = session.library().add_tags(&ids, &tags).map_err(failed)?;
    session.library_changed();
    Ok(json!({ "changed": changed }))
}

fn remove_tags(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(LIBRARY_REMOVE_TAGS, params);
    let ids = p.images("ids", session)?;
    let tags = tag_list(&p)?;
    let changed = session.library().remove_tags(&ids, &tags).map_err(failed)?;
    session.library_changed();
    Ok(json!({ "changed": changed }))
}

fn set_title(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(LIBRARY_SET_TITLE, params);
    let id = p.image("id", session)?;
    let title = p.str("title")?;
    session.library().set_title(id, title.trim()).map_err(failed)?;
    session.library_changed();
    Ok(Value::Null)
}

fn set_notes(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(LIBRARY_SET_NOTES, params);
    let id = p.image("id", session)?;
    let notes = p.str("notes")?;
    session.library().set_notes(id, &notes).map_err(failed)?;
    session.library_changed();
    Ok(Value::Null)
}

fn delete(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(LIBRARY_DELETE, params);
    let ids = p.images("ids", session)?;
    let keep_files = p.bool_or("keepFiles", false)?;
    let cloud = p.bool_or("cloud", false)?;
    // Only the account in use can delete in the cloud: for another one's pictures Supermachine
    // answers that they are not there.
    let mut others = 0;
    let mut remote = Vec::new();
    if cloud {
        let account = session.active_profile_id();
        for image in session.library().get_many(&ids).map_err(failed)? {
            let Some(id) = image.remote_id else { continue };
            if image.profile_id.is_empty() || image.profile_id == account {
                remote.push((id, image.kind));
            } else {
                others += 1;
            }
        }
    }
    // Files go to the recycle bin, never away for good: the entries go at once, the files on a
    // background thread (the system's recycle bin is slow on Windows).
    let deleted = if keep_files {
        session.library().delete(&ids, false).map_err(failed)?
    } else {
        let (deleted, leftovers) = session.library().remove_for_recycling(&ids).map_err(failed)?;
        let library = session.services.library.clone();
        let count = leftovers.files.len();
        session.start_task(TaskKind::Other("recycle".into()), "Moving pictures to the recycle bin", move |_| {
            let errors = library.recycle_leftovers(&leftovers);
            if errors.is_empty() {
                Ok(TaskOutput::Done(json!({ "recycled": count })))
            } else {
                Err(format!(
                    "{} of {count} file(s) could not go to the recycle bin and stay in the library folder: {}",
                    errors.len(),
                    errors.join("; ")
                ))
            }
        });
        deleted
    };
    session.selection.images.retain(|id| !ids.contains(id));
    if session.selection.focus.is_some_and(|focus| ids.contains(&focus)) {
        session.selection.focus = None;
    }
    session.library_changed();
    if others > 0 {
        session.notice(crate::Notice::error(
            "Not deleted from the cloud",
            format!("{others} picture(s) belong to another account. Switch to it (Settings → Accounts) and delete them in its cloud gallery."),
        ));
    }
    if !remote.is_empty() {
        let api = session.services.api.clone();
        session.start_task(TaskKind::Cloud, "Deleting from the cloud gallery", move |cancel| {
            let mut failures = 0;
            let mut hiccups = super::cloud::Hiccups::default();
            for (index, (id, kind)) in remote.iter().enumerate() {
                let left = remote.len() - index;
                // Another account is in use now: its key must not be used for this one's pictures.
                if cancel.load(Ordering::Relaxed) {
                    return Err(format!("{left} image(s) were not deleted from the cloud gallery: the account changed meanwhile."));
                }
                if hiccups.stop(left).is_some() {
                    failures += left;
                    break;
                }
                let result = super::cloud::delete_remote(api.as_ref(), id, *kind == superimage_core::MediaKind::Video);
                hiccups.note(&result);
                if result.is_err() {
                    failures += 1;
                }
            }
            if failures > 0 {
                Err(format!("{failures} image(s) could not be deleted from the cloud gallery."))
            } else {
                Ok(TaskOutput::Done(json!({ "deletedInCloud": remote.len() })))
            }
        });
    }
    Ok(json!({ "deleted": deleted, "notDeletedInCloud": others }))
}

fn import(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let paths: Vec<PathBuf> = Params::new(LIBRARY_IMPORT, params).strings("paths")?.into_iter().map(PathBuf::from).collect();
    if paths.is_empty() {
        return Err(CommandError::BadParam { command: LIBRARY_IMPORT, name: "paths", expected: "image file paths" });
    }
    let library = session.services.library.clone();
    let profile = session.active_profile_id();
    let id = session.start_task(TaskKind::Other("import".into()), "Importing images", move |_| {
        let mut imported = Vec::new();
        let mut errors = Vec::new();
        for path in &paths {
            let record = superimage_core::LibraryImage { profile_id: profile.clone(), ..super::generate::imported_record("") };
            match library.import_file(path, record) {
                Ok(image) => imported.push(image.id),
                Err(error) => errors.push(format!("{}: {error}", path.display())),
            }
        }
        Ok(TaskOutput::Done(json!({ "imported": imported, "errors": errors, "libraryChanged": true })))
    });
    Ok(json!({ "task": id }))
}

fn save_to(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(LIBRARY_SAVE_TO, params);
    let ids = p.images("ids", session)?;
    let folder =
        p.opt_folder("folder")?.ok_or(CommandError::BadParam { command: LIBRARY_SAVE_TO, name: "folder", expected: "an absolute folder path" })?;
    let template = p.template("template", session)?;
    let library = session.services.library.clone();
    let label = if ids.len() == 1 { "Saving an image".to_owned() } else { format!("Saving {} images", ids.len()) };
    let id = session.start_task(TaskKind::Other("export".into()), &label, move |cancel| {
        let report = library.save_to(&ids, &folder, &template, &cancel).map_err(|error| error.to_string())?;
        if report.written.is_empty() && !report.errors.is_empty() {
            return Err(summarize(&report.errors));
        }
        let answer = json!({
            "folder": folder.to_string_lossy(),
            "paths": paths_json(&report.written),
            "errors": report.errors,
            "cancelled": report.cancelled,
        });
        Ok(TaskOutput::SavedTo { folder, answer })
    });
    Ok(json!({ "task": id }))
}

/// Paths as JSON text (`json!` would panic on a path that is not valid Unicode).
pub(crate) fn paths_json(paths: &[PathBuf]) -> Vec<String> {
    paths.iter().map(|path| path.to_string_lossy().into_owned()).collect()
}

/// The first few error lines, for a notice.
pub(crate) fn summarize(errors: &[String]) -> String {
    let mut text = errors.iter().take(3).cloned().collect::<Vec<_>>().join("\n");
    if errors.len() > 3 {
        text.push_str(&format!("\n… and {} more", errors.len() - 3));
    }
    text
}

/// Puts `folder` first in Settings → Export's recent folders.
pub(crate) fn remember_folder(session: &mut Session, folder: &std::path::Path) {
    // Not the app's own (pictures fetched for the clipboard wait in its cache): what is saved
    // there goes when the cache does.
    if folder.starts_with(&session.services.data_dir) {
        return;
    }
    let mut settings = session.settings.clone();
    if settings.export.remember_folder(&folder.to_string_lossy()) {
        session.set_settings(settings);
    }
}

fn export_zip(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(LIBRARY_EXPORT_ZIP, params);
    let ids = p.images("ids", session)?;
    let path = PathBuf::from(p.str("path")?);
    let library = session.services.library.clone();
    let id = session.start_task(TaskKind::Other("export".into()), "Exporting a ZIP", move |_| {
        // Beside the target first: an export that fails leaves no half ZIP, and an older file of
        // that name stays as it was.
        let mut name = std::ffi::OsString::from(".");
        name.push(path.file_name().ok_or_else(|| format!("{} is not a file path.", path.display()))?);
        name.push(format!(".{}.part", superimage_platform::random_id()));
        let staged = path.with_file_name(name);
        let count = std::fs::File::create(&staged)
            .map_err(|error| format!("Couldn't create {}: {error}", path.display()))
            .and_then(|file| library.export_zip(&ids, std::io::BufWriter::new(file)).map_err(|error| error.to_string()))
            .and_then(|count| std::fs::rename(&staged, &path).map(|()| count).map_err(|error| format!("Couldn't write {}: {error}", path.display())))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&staged);
            })?;
        Ok(TaskOutput::Done(json!({ "written": path.to_string_lossy(), "images": count })))
    });
    Ok(json!({ "task": id }))
}

fn contact_sheet(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(LIBRARY_CONTACT_SHEET, params);
    // `cells` lays a comparison grid out cell by cell (null: an empty cell); otherwise `ids`.
    let cells: Vec<Option<ImageId>> = match p.get("cells") {
        Some(Value::Array(items)) => items.iter().map(|item| item.as_i64().map(ImageId)).collect(),
        Some(_) => return Err(CommandError::BadParam { command: LIBRARY_CONTACT_SHEET, name: "cells", expected: "an array of image ids or null" }),
        None => p.images("ids", session)?.into_iter().map(Some).collect(),
    };
    let path = PathBuf::from(p.str("path")?);
    let columns = p.opt_u64("columns")?.unwrap_or_else(|| (cells.len() as f64).sqrt().ceil() as u64).clamp(1, 64) as u32;
    let cell = p.opt_u64("cell")?.unwrap_or(512).clamp(64, 2048) as u32;
    let library = session.services.library.clone();
    let id = session.start_task(TaskKind::Other("export".into()), "Exporting a contact sheet", move |_| {
        let png = library.contact_sheet_cells(&cells, columns, cell).map_err(|error| error.to_string())?;
        superimage_platform::write_atomic(&path, &png).map_err(|error| format!("Couldn't write {}: {error}", path.display()))?;
        Ok(TaskOutput::Done(json!({ "written": path.to_string_lossy() })))
    });
    Ok(json!({ "task": id }))
}

fn lineage(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let id = Params::new(LIBRARY_LINEAGE, params).image("id", session)?;
    let family = session.library().lineage(id).map_err(failed)?;
    Ok(serde_json::to_value(family).unwrap_or_default())
}

fn tags(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let tags = session.library().all_tags().map_err(failed)?;
    Ok(Value::Array(tags.into_iter().map(|(tag, count)| json!({ "tag": tag, "count": count })).collect()))
}
