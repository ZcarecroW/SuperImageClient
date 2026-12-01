//! The Supermachine gallery: folders, browsing images and videos, importing into the library,
//! moving and deleting.

use serde_json::{Value, json};
use superimage_api::{ImageQuery, MAX_DOWNLOAD_BYTES};
use superimage_core::remote::{Folder, FolderSort, Page, RemoteImage, RemoteStatus, RemoteVideo};
use superimage_core::{LibraryImage, MediaKind, RemoteId, now_millis};
use superimage_library::AddOptions;

use super::{CommandSpec, Params, needs_key};
use crate::tasks::{TaskKind, TaskOutput};
use crate::{CommandError, Session};

pub const CLOUD_FOLDERS: &str = "cloud.folders";
pub const CLOUD_IMAGES: &str = "cloud.images";
pub const CLOUD_VIDEOS: &str = "cloud.videos";
pub const CLOUD_IMPORT: &str = "cloud.import";
pub const CLOUD_DELETE: &str = "cloud.delete";
pub const CLOUD_CREATE_FOLDER: &str = "cloud.createFolder";
pub const CLOUD_RENAME_FOLDER: &str = "cloud.renameFolder";
pub const CLOUD_DELETE_FOLDER: &str = "cloud.deleteFolder";
pub const CLOUD_MOVE: &str = "cloud.move";

/// Gallery pictures per listed page (the API honours up to 100; a page should fill a screen).
const IMAGES_PER_PAGE: u32 = 40;
/// A video file is large; a still is enough for the thumbnail.
const STILL_MAX_BYTES: u64 = 32 * 1024 * 1024;

const fn spec(id: &'static str, label: &'static str, help: &'static str, params: &'static str, run: super::Run) -> CommandSpec {
    CommandSpec { id, label, group: "Cloud", help, shortcut: None, params, query: false, spends: false, enabled: needs_key, run }
}

pub(crate) const SPECS: &[CommandSpec] = &[
    spec(
        CLOUD_FOLDERS,
        "Refresh cloud folders",
        "Lists your Supermachine folders, in the order chosen (kept for next time).",
        "{sort?: newest|oldest|nameAscending|nameDescending}",
        folders,
    ),
    spec(
        CLOUD_IMAGES,
        "Browse cloud gallery",
        "Lists images in the Supermachine gallery: one folder, or (no folderId) the newest images outside folders.",
        "{folderId?, page?}",
        images,
    ),
    spec(CLOUD_VIDEOS, "Browse cloud videos", "Lists the videos in the Supermachine gallery, newest first.", "{page?}", videos),
    spec(
        CLOUD_IMPORT,
        "Import from cloud",
        "Downloads cloud images or videos into the local library (already imported ones are skipped).",
        "{ids: [remote id]}",
        import,
    ),
    spec(
        CLOUD_DELETE,
        "Delete from cloud",
        "Deletes pictures (or, with videos: true, videos) from the Supermachine gallery for good. The library on this computer keeps its copies.",
        "{ids: [remote id], videos?}",
        delete,
    ),
    spec(CLOUD_CREATE_FOLDER, "New cloud folder", "Creates a folder in the Supermachine gallery.", "{name}", create_folder),
    spec(CLOUD_RENAME_FOLDER, "Rename cloud folder", "Renames a Supermachine folder.", "{id, name}", rename_folder),
    spec(
        CLOUD_DELETE_FOLDER,
        "Delete cloud folder",
        "Deletes a Supermachine folder; its images move to uncategorised unless deleteImages is true.",
        "{id, deleteImages?}",
        delete_folder,
    ),
    spec(
        CLOUD_MOVE,
        "Move to cloud folder",
        "Moves images into a Supermachine folder (library ids or remote ids; folderId null = uncategorised).",
        "{ids?, remoteIds?, folderId?}",
        move_images,
    ),
];

fn folders(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLOUD_FOLDERS, params);
    if let Some(sort) = p.opt_str("sort")? {
        let sort: FolderSort = serde_json::from_value(Value::from(sort)).map_err(|_| CommandError::BadParam {
            command: CLOUD_FOLDERS,
            name: "sort",
            expected: "newest, oldest, nameAscending or nameDescending",
        })?;
        if sort != session.settings.library.cloud_folder_sort {
            let mut settings = session.settings.clone();
            settings.library.cloud_folder_sort = sort;
            session.set_settings(settings);
        }
    }
    let api = session.services.api.clone();
    let sort = session.settings.library.cloud_folder_sort;
    let id = session
        .start_task(TaskKind::Cloud, "Listing cloud folders", move |_| api.folders(sort).map(TaskOutput::Folders).map_err(|error| error.to_string()));
    Ok(json!({ "task": id }))
}

pub(crate) fn folders_loaded(session: &mut Session, mut folders: Vec<Folder>) -> Value {
    // The API sorts names by their bytes ("Zebra" before "apple"); people expect A to Z.
    match session.settings.library.cloud_folder_sort {
        FolderSort::NameAscending => folders.sort_by_cached_key(|folder| folder.name.to_lowercase()),
        FolderSort::NameDescending => folders.sort_by_cached_key(|folder| std::cmp::Reverse(folder.name.to_lowercase())),
        FolderSort::Newest | FolderSort::Oldest => {}
    }
    session.cloud.folders = folders;
    session.cloud.folders_loaded = true;
    session.cloud.error = None;
    serde_json::to_value(&session.cloud.folders).unwrap_or_default()
}

/// Pictures were moved; the folders asked for again one by one get their new counts and covers.
pub(crate) fn moved(session: &mut Session, moved: usize, changed: Vec<Folder>) -> Value {
    for fresh in &changed {
        if let Some(folder) = session.cloud.folders.iter_mut().find(|folder| folder.id == fresh.id) {
            *folder = fresh.clone();
        }
    }
    json!({ "moved": moved, "folders": changed })
}

fn images(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLOUD_IMAGES, params);
    let folder = p.opt_remote_id("folderId")?;
    let page = p.opt_u64("page")?.unwrap_or(1).clamp(1, 100_000) as u32;
    let api = session.services.api.clone();
    let query = ImageQuery { batch_id: None, folder_id: folder.clone(), page, per_page: IMAGES_PER_PAGE };
    let id = session.start_task(TaskKind::Cloud, "Listing the cloud gallery", move |_| {
        api.images(&query).map(|page| TaskOutput::CloudImages { folder, page }).map_err(|error| error.to_string())
    });
    Ok(json!({ "task": id }))
}

pub(crate) fn images_loaded(session: &mut Session, folder: Option<RemoteId>, page: Page<RemoteImage>) -> Value {
    let cloud = &mut session.cloud;
    // A next page of the same listing appends; anything else replaces.
    if cloud.folder == folder && page.pagination.page > 1 && page.pagination.page == cloud.page + 1 {
        cloud.images.extend(page.items);
    } else {
        cloud.images = page.items;
    }
    cloud.folder = folder;
    cloud.page = page.pagination.page.max(1);
    cloud.has_next = page.pagination.has_next();
    cloud.total = page.pagination.total_items;
    cloud.error = None;
    json!({ "images": cloud.images, "page": cloud.page, "hasNext": cloud.has_next, "total": cloud.total })
}

fn videos(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let page = Params::new(CLOUD_VIDEOS, params).opt_u64("page")?.unwrap_or(1).clamp(1, 100_000) as u32;
    let api = session.services.api.clone();
    let id = session.start_task(TaskKind::Cloud, "Listing the cloud videos", move |_| {
        api.videos(None, page)
            .map(|mut listed| {
                // An empty answer reports page 0; keep the page that was asked for.
                listed.pagination.page = page;
                TaskOutput::CloudVideos(listed)
            })
            .map_err(|error| error.to_string())
    });
    Ok(json!({ "task": id }))
}

pub(crate) fn videos_loaded(session: &mut Session, page: Page<RemoteVideo>) -> Value {
    let cloud = &mut session.cloud;
    if page.pagination.page > 1 && page.pagination.page == cloud.videos_page + 1 {
        cloud.videos.extend(page.items);
    } else {
        cloud.videos = page.items;
    }
    cloud.videos_page = page.pagination.page.max(1);
    cloud.videos_has_next = page.pagination.has_next();
    cloud.videos_total = page.pagination.total_items.max(cloud.videos.len() as u64);
    cloud.error = None;
    json!({ "videos": cloud.videos, "page": cloud.videos_page, "hasNext": cloud.videos_has_next, "total": cloud.videos_total })
}

/// What to import: the listed item when known, else asked for by id (an image first, then a video).
enum Remote {
    Image(RemoteImage),
    Video(RemoteVideo),
}

fn import(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let ids: Vec<RemoteId> = Params::new(CLOUD_IMPORT, params)
        .strings("ids")?
        .into_iter()
        .map(RemoteId::from)
        .chain(params.get("ids").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_u64).map(|id| RemoteId(id.to_string())))
        .collect();
    if ids.is_empty() {
        return Err(CommandError::BadParam { command: CLOUD_IMPORT, name: "ids", expected: "remote image or video ids" });
    }
    let known: Vec<Remote> = ids
        .iter()
        .filter_map(|id| {
            let image = session.cloud.images.iter().find(|image| &image.id == id).cloned().map(Remote::Image);
            image.or_else(|| session.cloud.videos.iter().find(|video| &video.id == id).cloned().map(Remote::Video))
        })
        .collect();
    let api = session.services.api.clone();
    let library = session.services.library.clone();
    let profile = session.active_profile_id();
    let models: Vec<(String, RemoteId, String)> =
        session.catalog.models.iter().map(|model| (model.slug.clone(), model.id.clone(), model.title.clone())).collect();
    let embed = session.settings.library.embed_metadata;
    let id = session.start_task(TaskKind::Cloud, "Importing from the cloud gallery", move |_| {
        let mut imported = Vec::new();
        let mut skipped = 0;
        let mut errors = Vec::new();
        // The gallery names a model by slug (new items) or title (old items and videos).
        let model_of = |name: &str| models.iter().find(|(slug, _, title)| slug == name || title.eq_ignore_ascii_case(name));
        for remote in &ids {
            if library.by_remote_id(remote).ok().flatten().is_some() {
                skipped += 1;
                continue;
            }
            let item = match known.iter().find(|item| match item {
                Remote::Image(image) => &image.id == remote,
                Remote::Video(video) => &video.id == remote,
            }) {
                Some(Remote::Image(image)) => Remote::Image(image.clone()),
                Some(Remote::Video(video)) => Remote::Video(video.clone()),
                None => match api.image(remote) {
                    Ok(image) => Remote::Image(image),
                    Err(_) => match api.video(remote) {
                        Ok(video) => Remote::Video(video),
                        Err(error) => {
                            errors.push(format!("{remote}: {error}"));
                            continue;
                        }
                    },
                },
            };
            let stored = match item {
                Remote::Image(image) => {
                    let Some(url) = image.url.clone().filter(|_| image.status == RemoteStatus::Completed) else {
                        errors.push(format!("{remote}: not finished"));
                        continue;
                    };
                    let bytes = match api.download(&url, MAX_DOWNLOAD_BYTES) {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            errors.push(format!("{remote}: {error}"));
                            continue;
                        }
                    };
                    let model = model_of(&image.model);
                    let record = LibraryImage {
                        remote_id: Some(image.id.clone()),
                        batch_id: Some(image.batch_id.clone()),
                        kind: MediaKind::Generated,
                        url: Some(url),
                        width: image.width,
                        height: image.height,
                        prompt: image.prompt.clone(),
                        negative_prompt: image.negative_prompt.clone(),
                        model_id: model.map(|(_, id, _)| id.clone()),
                        model_title: model.map_or_else(|| image.model.clone(), |(_, _, title)| title.clone()),
                        params: json!({"steps": image.steps, "guidance": image.guidance, "importedFromCloud": true, "createdInCloud": image.created_at}),
                        seed: image.seed,
                        created_at: now_millis(),
                        folder_id: image.folder_id.clone(),
                        profile_id: profile.clone(),
                        ..LibraryImage::default()
                    };
                    library.add(&bytes, record, &AddOptions { embed_metadata: embed, extension_hint: None })
                }
                Remote::Video(video) => {
                    let Some(url) = video.url.clone().filter(|_| video.status == RemoteStatus::Completed) else {
                        errors.push(format!("{remote}: not finished"));
                        continue;
                    };
                    let bytes = match api.download(&url, MAX_DOWNLOAD_BYTES) {
                        Ok(bytes) => bytes,
                        Err(error) => {
                            errors.push(format!("{remote}: {error}"));
                            continue;
                        }
                    };
                    let still = video.thumbnail.as_ref().and_then(|thumbnail| api.download(thumbnail, STILL_MAX_BYTES).ok());
                    let model = model_of(&video.model);
                    let record = LibraryImage {
                        remote_id: Some(video.id.clone()),
                        batch_id: Some(video.batch_id.clone()),
                        kind: MediaKind::Video,
                        url: Some(url),
                        width: 1,
                        prompt: video.prompt.clone(),
                        model_id: model.map(|(_, id, _)| id.clone()),
                        model_title: model.map_or_else(|| video.model.clone(), |(_, _, title)| title.clone()),
                        params: json!({"importedFromCloud": true, "createdInCloud": video.created_at}),
                        created_at: now_millis(),
                        profile_id: profile.clone(),
                        ..LibraryImage::default()
                    };
                    let extension = superimage_library::sniff_extension(&bytes).unwrap_or("mp4");
                    library.add_video(&bytes, extension, still.as_deref(), record)
                }
            };
            match stored {
                Ok(stored) => imported.push(stored.id),
                Err(error) => errors.push(format!("{remote}: {error}")),
            }
        }
        Ok(TaskOutput::Done(json!({ "imported": imported, "skipped": skipped, "errors": errors, "libraryChanged": true })))
    });
    Ok(json!({ "task": id }))
}

fn delete(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLOUD_DELETE, params);
    let ids: Vec<RemoteId> = p.strings("ids")?.into_iter().map(RemoteId::from).filter(|id| !id.is_empty()).collect();
    if ids.is_empty() {
        return Err(CommandError::BadParam { command: CLOUD_DELETE, name: "ids", expected: "remote image or video ids" });
    }
    let videos = p.bool_or("videos", false)?;
    let api = session.services.api.clone();
    let id = session.start_task(TaskKind::Cloud, if videos { "Deleting cloud videos" } else { "Deleting cloud pictures" }, move |cancel| {
        let mut deleted = Vec::new();
        let mut errors = Vec::new();
        for id in &ids {
            if cancel.load(std::sync::atomic::Ordering::Relaxed) {
                break;
            }
            let result = if videos { api.delete_video(id) } else { api.delete_image(id) };
            match result {
                Ok(()) => deleted.push(id.clone()),
                Err(error) => errors.push(format!("{id}: {error}")),
            }
        }
        Ok(TaskOutput::CloudDeleted { ids: deleted, videos, errors })
    });
    Ok(json!({ "task": id }))
}

pub(crate) fn deleted(session: &mut Session, ids: &[RemoteId], videos: bool, errors: Vec<String>) -> Value {
    let cloud = &mut session.cloud;
    if videos {
        cloud.videos.retain(|video| !ids.contains(&video.id));
        cloud.videos_total = cloud.videos_total.saturating_sub(ids.len() as u64);
    } else {
        cloud.images.retain(|image| !ids.contains(&image.id));
        cloud.total = cloud.total.saturating_sub(ids.len() as u64);
    }
    json!({ "deleted": ids, "errors": errors })
}

fn create_folder(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let name = Params::new(CLOUD_CREATE_FOLDER, params).str("name")?.trim().to_owned();
    if name.is_empty() {
        return Err(CommandError::BadParam { command: CLOUD_CREATE_FOLDER, name: "name", expected: "a name" });
    }
    let api = session.services.api.clone();
    let sort = session.settings.library.cloud_folder_sort;
    let id = session.start_task(TaskKind::Cloud, "Creating a cloud folder", move |_| {
        api.create_folder(&name).map_err(|error| error.to_string())?;
        api.folders(sort).map(TaskOutput::Folders).map_err(|error| error.to_string())
    });
    Ok(json!({ "task": id }))
}

fn rename_folder(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLOUD_RENAME_FOLDER, params);
    let folder = p.remote_id("id")?;
    let name = p.str("name")?;
    let api = session.services.api.clone();
    let sort = session.settings.library.cloud_folder_sort;
    let id = session.start_task(TaskKind::Cloud, "Renaming a cloud folder", move |_| {
        api.rename_folder(&folder, &name).map_err(|error| error.to_string())?;
        api.folders(sort).map(TaskOutput::Folders).map_err(|error| error.to_string())
    });
    Ok(json!({ "task": id }))
}

fn delete_folder(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLOUD_DELETE_FOLDER, params);
    let folder = p.remote_id("id")?;
    let delete_images = p.bool_or("deleteImages", false)?;
    let api = session.services.api.clone();
    let sort = session.settings.library.cloud_folder_sort;
    let id = session.start_task(TaskKind::Cloud, "Deleting a cloud folder", move |_| {
        api.delete_folder(&folder, delete_images).map_err(|error| error.to_string())?;
        api.folders(sort).map(TaskOutput::Folders).map_err(|error| error.to_string())
    });
    Ok(json!({ "task": id }))
}

fn move_images(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLOUD_MOVE, params);
    let folder = p.opt_remote_id("folderId")?;
    let mut remote: Vec<RemoteId> = p.strings("remoteIds")?.into_iter().map(RemoteId::from).collect();
    if remote.is_empty() {
        let ids = p.images("ids", session)?;
        remote = ids.iter().filter_map(|id| session.remote_id_of(*id)).collect();
    }
    if remote.is_empty() {
        return Err(CommandError::Failed("These images are not in the Supermachine gallery (imported from disk).".into()));
    }
    // The folders whose counts change: the target and wherever the pictures are now.
    let mut touched: Vec<RemoteId> = folder.iter().cloned().collect();
    for id in &remote {
        let from = session.cloud.images.iter().find(|image| &image.id == id).and_then(|image| image.folder_id.clone());
        if let Some(from) = from.filter(|from| !touched.contains(from)) {
            touched.push(from);
        }
    }
    let api = session.services.api.clone();
    let id = session.start_task(TaskKind::Cloud, "Moving images in the cloud", move |_| {
        let mut moved = 0;
        for id in &remote {
            api.move_image(id, folder.as_ref()).map_err(|error| error.to_string())?;
            moved += 1;
        }
        // One folder at a time is cheaper than listing them all again.
        let changed: Vec<Folder> = touched.iter().filter_map(|id| api.folder(id).ok()).collect();
        Ok(TaskOutput::Moved { moved, folders: changed })
    });
    Ok(json!({ "task": id }))
}
