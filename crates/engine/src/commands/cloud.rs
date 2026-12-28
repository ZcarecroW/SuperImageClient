//! The Supermachine gallery: folders, browsing images and videos, importing into the library,
//! downloading into a folder, moving and deleting.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use serde_json::{Value, json};
use superimage_api::{Api, ApiError, ImageQuery, MAX_DOWNLOAD_BYTES};
use superimage_core::naming::{self, NameFields};
use superimage_core::remote::{Folder, FolderSort, Page, Pagination, RemoteImage, RemoteStatus, RemoteVideo};
use superimage_core::{ImageId, LibraryImage, MediaKind, RemoteId, now_millis};
use superimage_library::{AddOptions, Library, SaveSource, local_date_time, name_fields, save_file};

use super::{CommandSpec, Params, needs_key};
use crate::tasks::{TaskId, TaskKind, TaskOutput};
use crate::{CommandError, Session};

pub const CLOUD_FOLDERS: &str = "cloud.folders";
pub const CLOUD_IMAGES: &str = "cloud.images";
pub const CLOUD_VIDEOS: &str = "cloud.videos";
pub const CLOUD_IMPORT: &str = "cloud.import";
pub const CLOUD_DOWNLOAD: &str = "cloud.download";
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
        CLOUD_DOWNLOAD,
        "Download from cloud",
        "Downloads cloud images or videos (ids), or every picture of a cloud folder (folderId), into a folder, named by the file-name template (never overwriting), and/or into the local library (toLibrary; the default without a folder). A whole folder goes into a subfolder named after it. Images already in the library are copied from there.",
        "{ids?: [remote id], folderId?, folder?: absolute path, template?, toLibrary?}",
        download,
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
        api.images(&query)
            .map(|mut listed| {
                // As asked: an empty answer reports page 0.
                listed.pagination.page = page;
                TaskOutput::CloudImages { folder, page: listed }
            })
            .map_err(|error| error.to_string())
    });
    session.cloud.listing = Some(id);
    Ok(json!({ "task": id }))
}

pub(crate) fn images_loaded(session: &mut Session, task: TaskId, folder: Option<RemoteId>, page: Page<RemoteImage>) -> Value {
    let cloud = &mut session.cloud;
    // Another folder was opened meanwhile: only a script that waits for this one wants it.
    if cloud.listing != Some(task) {
        let Pagination { page: number, total_items, .. } = page.pagination;
        return json!({ "images": page.items, "page": number, "hasNext": page.pagination.has_next(), "total": total_items });
    }
    // A next page of the same listing appends; anything else replaces.
    if cloud.folder == folder && page.pagination.page > 1 && page.pagination.page == cloud.page + 1 {
        append(&mut cloud.images, page.items, |image| &image.id);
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
        append(&mut cloud.videos, page.items, |video| &video.id);
    } else {
        cloud.videos = page.items;
    }
    cloud.videos_page = page.pagination.page.max(1);
    cloud.videos_per_page = cloud.videos_per_page.max(page.pagination.per_page);
    cloud.videos_has_next = page.pagination.has_next();
    cloud.videos_total = page.pagination.total_items.max(cloud.videos.len() as u64);
    cloud.error = None;
    json!({ "videos": cloud.videos, "page": cloud.videos_page, "hasNext": cloud.videos_has_next, "total": cloud.videos_total })
}

/// Adds the next page to a listing. Pictures made or deleted since the last page shift what a
/// page holds, so it can repeat some.
fn append<T>(known: &mut Vec<T>, page: Vec<T>, id: impl Fn(&T) -> &RemoteId) {
    let listed: std::collections::HashSet<RemoteId> = known.iter().map(|item| id(item).clone()).collect();
    known.extend(page.into_iter().filter(|item| !listed.contains(id(item))));
}

/// A call to Supermachine or its file server that failed. Cloud runs over many items stop at
/// the second one in a row that is a hiccup: each takes its whole timeout, and the next would too.
#[derive(Clone, Debug)]
pub(crate) struct Trouble {
    pub(crate) message: String,
    pub(crate) hiccup: bool,
}

impl From<ApiError> for Trouble {
    fn from(error: ApiError) -> Self {
        Self { message: error.to_string(), hiccup: error.is_outage() }
    }
}

impl From<String> for Trouble {
    fn from(message: String) -> Self {
        Self { message, hiccup: false }
    }
}

/// Counts hiccups in a row over the items of one run.
#[derive(Default)]
pub(crate) struct Hiccups(u32);

impl Hiccups {
    pub(crate) fn note<T>(&mut self, result: &Result<T, Trouble>) {
        self.0 = match result {
            Err(trouble) if trouble.hiccup => self.0 + 1,
            _ => 0,
        };
    }

    /// Why the run should stop, when it should: `left` items were not tried.
    pub(crate) fn stop(&self, left: usize) -> Option<String> {
        (self.0 >= 2 && left > 0).then(|| format!("Stopped: the server is not answering. {left} more not tried."))
    }
}

/// A gallery item: the listed one when known, else asked for by id (a picture first, then a video).
#[derive(Clone)]
pub(crate) enum Remote {
    Image(RemoteImage),
    Video(RemoteVideo),
}

impl Remote {
    fn id(&self) -> &RemoteId {
        match self {
            Remote::Image(image) => &image.id,
            Remote::Video(video) => &video.id,
        }
    }
}

/// A gallery item and its file.
pub(crate) struct Fetched {
    pub(crate) item: Remote,
    pub(crate) bytes: Vec<u8>,
    /// A video's still, for its thumbnail.
    still: Option<Vec<u8>>,
}

/// Everything a download task needs, gathered on the calling thread: the items already listed,
/// the model names, and how the library stores what comes in. Cloud sync uses it too.
pub(crate) struct Downloader {
    pub(crate) api: Arc<dyn Api>,
    pub(crate) library: Arc<Library>,
    known: Vec<Remote>,
    /// (slug, id, title) of every model: the gallery names a model by slug (new items) or title
    /// (old items and videos).
    models: Vec<(String, RemoteId, String)>,
    profile: String,
    embed: bool,
}

impl Downloader {
    pub(crate) fn new(session: &Session, ids: &[RemoteId]) -> Self {
        let known = ids
            .iter()
            .filter_map(|id| {
                let image = session.cloud.images.iter().find(|image| &image.id == id).cloned().map(Remote::Image);
                image.or_else(|| session.cloud.videos.iter().find(|video| &video.id == id).cloned().map(Remote::Video))
            })
            .collect();
        Self {
            api: session.services.api.clone(),
            library: session.services.library.clone(),
            known,
            models: session.catalog.models.iter().map(|model| (model.slug.clone(), model.id.clone(), model.title.clone())).collect(),
            profile: session.active_profile_id(),
            embed: session.settings.library.embed_metadata,
        }
    }

    fn model_of(&self, name: &str) -> Option<&(String, RemoteId, String)> {
        self.models.iter().find(|(slug, _, title)| slug == name || title.eq_ignore_ascii_case(name))
    }

    /// The listed item, else asked for by id.
    fn item(&self, remote: &RemoteId) -> Result<Remote, Trouble> {
        if let Some(item) = self.known.iter().find(|item| item.id() == remote) {
            return Ok(item.clone());
        }
        match self.api.image(remote) {
            Ok(image) => Ok(Remote::Image(image)),
            Err(ApiError::NotFound(_)) => self.api.video(remote).map(Remote::Video).map_err(Trouble::from),
            Err(error) => Err(error.into()),
        }
    }

    /// Downloads a finished item's file (and a video's still).
    pub(crate) fn fetch(&self, item: Remote) -> Result<Fetched, Trouble> {
        let (url, still_url) = match &item {
            Remote::Image(image) => (image.url.clone().filter(|_| image.status == RemoteStatus::Completed), None),
            Remote::Video(video) => (video.url.clone().filter(|_| video.status == RemoteStatus::Completed), video.thumbnail.clone()),
        };
        let url = url.ok_or_else(|| "not finished".to_owned())?;
        let bytes = self.api.download(&url, MAX_DOWNLOAD_BYTES)?;
        let still = still_url.and_then(|thumbnail| self.api.download(&thumbnail, STILL_MAX_BYTES).ok());
        Ok(Fetched { item, bytes, still })
    }

    /// Adds a downloaded item to the library, with what the gallery knows about it.
    pub(crate) fn store(&self, fetched: &Fetched) -> Result<LibraryImage, String> {
        let stored = match &fetched.item {
            Remote::Image(image) => {
                let model = self.model_of(&image.model);
                let record = LibraryImage {
                    remote_id: Some(image.id.clone()),
                    batch_id: Some(image.batch_id.clone()),
                    kind: MediaKind::Generated,
                    url: image.url.clone(),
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
                    profile_id: self.profile.clone(),
                    ..LibraryImage::default()
                };
                self.library.add(&fetched.bytes, record, &AddOptions { embed_metadata: self.embed, extension_hint: None })
            }
            Remote::Video(video) => {
                let model = self.model_of(&video.model);
                let record = LibraryImage {
                    remote_id: Some(video.id.clone()),
                    batch_id: Some(video.batch_id.clone()),
                    kind: MediaKind::Video,
                    url: video.url.clone(),
                    width: 1,
                    prompt: video.prompt.clone(),
                    model_id: model.map(|(_, id, _)| id.clone()),
                    model_title: model.map_or_else(|| video.model.clone(), |(_, _, title)| title.clone()),
                    params: json!({"importedFromCloud": true, "createdInCloud": video.created_at}),
                    created_at: now_millis(),
                    profile_id: self.profile.clone(),
                    ..LibraryImage::default()
                };
                let extension = superimage_library::sniff_extension(&fetched.bytes).unwrap_or("mp4");
                self.library.add_video(&fetched.bytes, extension, fetched.still.as_deref(), record)
            }
        };
        stored.map_err(|error| error.to_string())
    }

    /// The file-name template's values for a gallery item.
    pub(crate) fn name_fields(&self, item: &Remote) -> NameFields {
        let (prompt, model, created_at, url) = match item {
            Remote::Image(image) => (&image.prompt, &image.model, &image.created_at, &image.url),
            Remote::Video(video) => (&video.prompt, &video.model, &video.created_at, &video.url),
        };
        let (seed, width, height) = match item {
            Remote::Image(image) => (image.seed, image.width, image.height),
            Remote::Video(_) => (None, 0, 0),
        };
        let (date, time) = local_date_time(created_millis(created_at));
        NameFields {
            prompt: prompt.clone(),
            model: self.model_of(model).map_or_else(|| model.clone(), |(_, _, title)| title.clone()),
            seed,
            width,
            height,
            date,
            time,
            id: item.id().to_string(),
            name: url.as_deref().map(url_stem).unwrap_or_default().to_owned(),
            tool: String::new(),
        }
    }
}

/// Unix milliseconds of the gallery's creation time (RFC 3339); now if it cannot be read.
fn created_millis(created_at: &str) -> i64 {
    created_at.trim().parse::<jiff::Timestamp>().map_or_else(|_| now_millis(), jiff::Timestamp::as_millisecond)
}

/// The file name in a download URL, without its extension.
fn url_stem(url: &str) -> &str {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let file = path.rsplit('/').next().unwrap_or_default();
    file.rsplit_once('.').map_or(file, |(stem, _)| stem)
}

/// Remote ids from `ids`: a text (comma-separated), a number, or a list of texts and numbers.
fn remote_ids(command: &'static str, params: &Value) -> Result<Vec<RemoteId>, CommandError> {
    let bad = || CommandError::BadParam { command, name: "ids", expected: "remote image or video ids" };
    let one = |value: &Value| match value {
        Value::String(text) => Ok(text.split(',').map(str::trim).filter(|id| !id.is_empty()).map(RemoteId::from).collect::<Vec<_>>()),
        Value::Number(number) => Ok(vec![RemoteId(number.to_string())]),
        _ => Err(bad()),
    };
    let ids: Vec<RemoteId> = match params.get("ids") {
        Some(Value::Array(items)) => items.iter().map(one).collect::<Result<Vec<_>, _>>()?.into_iter().flatten().collect(),
        Some(value) => one(value)?,
        None => Vec::new(),
    };
    if ids.is_empty() { Err(bad()) } else { Ok(ids) }
}

fn import(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let ids = remote_ids(CLOUD_IMPORT, params)?;
    let downloader = Downloader::new(session, &ids);
    let id = session.start_task(TaskKind::Cloud, "Importing from the cloud gallery", move |cancel| {
        let mut imported = Vec::new();
        let mut skipped = 0;
        let mut errors = Vec::new();
        let mut hiccups = Hiccups::default();
        for (index, remote) in ids.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if let Some(why) = hiccups.stop(ids.len() - index) {
                errors.push(why);
                break;
            }
            if downloader.library.by_remote_id(remote).ok().flatten().is_some() {
                skipped += 1;
                continue;
            }
            let stored = downloader.item(remote).and_then(|item| downloader.fetch(item)).and_then(|fetched| Ok(downloader.store(&fetched)?));
            hiccups.note(&stored);
            match stored {
                Ok(stored) => imported.push(stored.id),
                Err(error) => errors.push(format!("{remote}: {}", error.message)),
            }
        }
        Ok(TaskOutput::Done(json!({ "imported": imported, "skipped": skipped, "errors": errors, "libraryChanged": true })))
    });
    Ok(json!({ "task": id }))
}

/// What a download did.
#[derive(Default)]
struct DownloadReport {
    paths: Vec<PathBuf>,
    imported: Vec<ImageId>,
    skipped: usize,
    errors: Vec<String>,
    cancelled: bool,
}

fn download(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLOUD_DOWNLOAD, params);
    let cloud_folder = p.opt_remote_id("folderId")?;
    // A whole folder needs no ids; ids alone need no folder.
    let ids = if cloud_folder.is_some() && p.get("ids").is_none() { Vec::new() } else { remote_ids(CLOUD_DOWNLOAD, params)? };
    let folder = p.opt_folder("folder")?;
    let to_library = p.bool_or("toLibrary", folder.is_none())?;
    if folder.is_none() && !to_library {
        return Err(CommandError::BadParam { command: CLOUD_DOWNLOAD, name: "folder", expected: "an absolute folder path, or toLibrary: true" });
    }
    let template = p.template("template", session)?;
    let mut downloader = Downloader::new(session, &ids);
    let cache = superimage_library::DiskCache::at(&session.services.data_dir.join("cache"));
    let folder_name = cloud_folder
        .as_ref()
        .map(|id| session.cloud.folders.iter().find(|known| &known.id == id).map_or_else(|| id.to_string(), |known| known.name.clone()));
    let label = match (&folder_name, &folder, ids.len()) {
        (Some(name), Some(_), _) => format!("Downloading the folder {name}"),
        (Some(name), None, _) => format!("Importing the folder {name}"),
        (None, Some(_), 1) => "Downloading an image".to_owned(),
        (None, Some(_), count) => format!("Downloading {count} images"),
        (None, None, _) => "Importing from the cloud gallery".to_owned(),
    };
    let id = session.start_task(TaskKind::Cloud, &label, move |cancel| {
        let mut ids = ids;
        // A folder: its pictures, listed page by page within the read budget, into a subfolder
        // named after it.
        let mut target = folder.clone();
        if let (Some(cloud_folder), Some(name)) = (&cloud_folder, &folder_name) {
            let listed = crate::sync::list_folder(downloader.api.as_ref(), cloud_folder, &cancel)?;
            if ids.is_empty() {
                ids = listed.iter().filter(|image| image.status == RemoteStatus::Completed).map(|image| image.id.clone()).collect();
            }
            downloader.known.extend(listed.into_iter().map(Remote::Image));
            target = target.map(|root| root.join(naming::sanitize_file_name(name)));
        }
        if let Some(target) = &target {
            std::fs::create_dir_all(target).map_err(|error| format!("Couldn't create {}: {error}", target.display()))?;
        }
        let report = downloader.download_all(&ids, target.as_deref(), to_library, &template, &cancel);
        // Downloads into the app's cache (for copy and "open with") count towards its limit.
        for path in &report.paths {
            cache.adopt(path);
        }
        if report.paths.is_empty() && report.imported.is_empty() && report.skipped == 0 && !report.errors.is_empty() {
            return Err(super::library::summarize(&report.errors));
        }
        let mut answer = json!({
            "paths": super::library::paths_json(&report.paths),
            "imported": report.imported,
            "skipped": report.skipped,
            "errors": report.errors,
            "cancelled": report.cancelled,
            "libraryChanged": !report.imported.is_empty(),
        });
        Ok(match (folder, target) {
            // The folder chosen joins the recent folders; the answer names where the files are.
            (Some(folder), Some(target)) => {
                answer["folder"] = Value::from(target.to_string_lossy().into_owned());
                TaskOutput::SavedTo { folder, answer }
            }
            _ => TaskOutput::Done(answer),
        })
    });
    // Not a listing: the gallery does not show "loading" while it runs.
    session.sync.note_background(id);
    Ok(json!({ "task": id }))
}

impl Downloader {
    /// Downloads `ids` into `folder` (named by `template`) and/or the library. What the library
    /// has already is copied from there, not downloaded again. Stops when the folder fails.
    fn download_all(&self, ids: &[RemoteId], folder: Option<&Path>, to_library: bool, template: &str, cancel: &AtomicBool) -> DownloadReport {
        let mut report = DownloadReport::default();
        let total = ids.len();
        let mut hiccups = Hiccups::default();
        for (index, remote) in ids.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                break;
            }
            if let Some(why) = hiccups.stop(total - index) {
                report.errors.push(why);
                break;
            }
            let local = self.library.by_remote_id(remote).ok().flatten().filter(|image| self.library.file_path(image).is_file());
            let saved = match local {
                Some(image) => {
                    if to_library {
                        report.skipped += 1;
                    }
                    let Some(folder) = folder else { continue };
                    let extension = Path::new(&image.file).extension().map(|extension| extension.to_string_lossy().into_owned()).unwrap_or_default();
                    // `{id}` is the Supermachine id throughout a download.
                    let fields = NameFields { id: remote.to_string(), ..name_fields(&image) };
                    let name = naming::file_name(template, &fields, index + 1, total, &extension);
                    save_file(folder, &name, SaveSource::File(&self.library.file_path(&image)))
                }
                None => {
                    let fetched = self.item(remote).and_then(|item| self.fetch(item));
                    hiccups.note(&fetched);
                    let fetched = match fetched {
                        Ok(fetched) => fetched,
                        Err(error) => {
                            report.errors.push(format!("{remote}: {}", error.message));
                            continue;
                        }
                    };
                    if to_library {
                        match self.store(&fetched) {
                            Ok(stored) => report.imported.push(stored.id),
                            Err(error) => report.errors.push(format!("{remote}: {error}")),
                        }
                    }
                    let Some(folder) = folder else { continue };
                    let fallback = if matches!(fetched.item, Remote::Video(_)) { "mp4" } else { "png" };
                    let extension = superimage_library::sniff_extension(&fetched.bytes).unwrap_or(fallback);
                    let name = naming::file_name(template, &self.name_fields(&fetched.item), index + 1, total, extension);
                    save_file(folder, &name, SaveSource::Bytes(&fetched.bytes))
                }
            };
            match saved {
                Ok(path) => report.paths.push(path),
                Err(error) => {
                    report.errors.push(format!("{remote}: {}", error.message));
                    if error.fatal {
                        let left = total - index - 1;
                        if left > 0 {
                            report.errors.push(format!("{left} more not saved"));
                        }
                        break;
                    }
                }
            }
        }
        report
    }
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
        let mut hiccups = Hiccups::default();
        for (index, id) in ids.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            if let Some(why) = hiccups.stop(ids.len() - index) {
                errors.push(why);
                break;
            }
            let result = delete_remote(api.as_ref(), id, videos);
            hiccups.note(&result);
            match result {
                Ok(()) => deleted.push(id.clone()),
                Err(error) => errors.push(format!("{id}: {}", error.message)),
            }
        }
        Ok(TaskOutput::CloudDeleted { ids: deleted, videos, errors })
    });
    Ok(json!({ "task": id }))
}

/// Deletes one item. One that is gone already (a first try whose answer got lost) is deleted.
pub(crate) fn delete_remote(api: &dyn Api, id: &RemoteId, video: bool) -> Result<(), Trouble> {
    match if video { api.delete_video(id) } else { api.delete_image(id) } {
        Ok(()) | Err(ApiError::NotFound(_)) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn deleted(session: &mut Session, ids: &[RemoteId], videos: bool, errors: Vec<String>) -> Value {
    let cloud = &mut session.cloud;
    if videos {
        cloud.videos.retain(|video| !ids.contains(&video.id));
        cloud.videos_total = cloud.videos_total.saturating_sub(ids.len() as u64);
        cloud.videos_page = page_after_deletion(cloud.videos_page, cloud.videos.len(), cloud.videos_per_page, cloud.videos_has_next);
    } else {
        cloud.images.retain(|image| !ids.contains(&image.id));
        cloud.total = cloud.total.saturating_sub(ids.len() as u64);
        cloud.page = page_after_deletion(cloud.page, cloud.images.len(), IMAGES_PER_PAGE, cloud.has_next);
    }
    json!({ "deleted": ids, "errors": errors })
}

/// The last page listed after a deletion. What follows moved up: the listing goes on with the page
/// that holds the next ones now (it repeats some, see `append`; page 1 starts over), or they would
/// never be shown.
fn page_after_deletion(page: u32, left: usize, per_page: u32, has_next: bool) -> u32 {
    if has_next && per_page > 0 { page.min(u32::try_from(left).unwrap_or(u32::MAX) / per_page) } else { page }
}

/// The folders after one was changed. If only the listing fails, the change itself is done, and
/// saying otherwise would make the user do it twice.
fn relist(api: &dyn Api, sort: FolderSort, done: &str) -> Result<TaskOutput, String> {
    api.folders(sort).map(TaskOutput::Folders).map_err(|error| format!("The folder was {done}, but the list could not be refreshed: {error}"))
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
        relist(api.as_ref(), sort, "created")
    });
    Ok(json!({ "task": id }))
}

fn rename_folder(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLOUD_RENAME_FOLDER, params);
    let folder = p.remote_id("id")?;
    let name = p.str("name")?;
    // The app's folder for new pictures is looked up again (it may be this one).
    session.shared.cloud_folder.forget();
    let api = session.services.api.clone();
    let sort = session.settings.library.cloud_folder_sort;
    let id = session.start_task(TaskKind::Cloud, "Renaming a cloud folder", move |_| {
        api.rename_folder(&folder, &name).map_err(|error| error.to_string())?;
        relist(api.as_ref(), sort, "renamed")
    });
    Ok(json!({ "task": id }))
}

fn delete_folder(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLOUD_DELETE_FOLDER, params);
    let folder = p.remote_id("id")?;
    let delete_images = p.bool_or("deleteImages", false)?;
    session.shared.cloud_folder.forget();
    let api = session.services.api.clone();
    let sort = session.settings.library.cloud_folder_sort;
    let id = session.start_task(TaskKind::Cloud, "Deleting a cloud folder", move |_| {
        api.delete_folder(&folder, delete_images).map_err(|error| error.to_string())?;
        relist(api.as_ref(), sort, "deleted")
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
    let library = session.services.library.clone();
    let id = session.start_task(TaskKind::Cloud, "Moving images in the cloud", move |_| {
        let mut moved = 0;
        let mut noted = false;
        for id in &remote {
            if let Err(error) = api.move_image(id, folder.as_ref()) {
                return Err(if moved == 0 { error.to_string() } else { format!("{moved} of {} moved, then it stopped: {error}", remote.len()) });
            }
            moved += 1;
            // The copy in the library knows its cloud folder too.
            if let Ok(Some(copy)) = library.by_remote_id(id) {
                noted |= library.set_folder(copy.id, folder.as_ref()).is_ok();
            }
        }
        // One folder at a time is cheaper than listing them all again.
        let changed: Vec<Folder> = touched.iter().filter_map(|id| api.folder(id).ok()).collect();
        Ok(TaskOutput::Moved { moved, library: noted, folders: changed })
    });
    Ok(json!({ "task": id }))
}
