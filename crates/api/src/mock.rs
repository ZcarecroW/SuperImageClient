//! A simulated Supermachine for tests: a small catalog, jobs that finish after a few polls, and
//! downloads that return a real (tiny) PNG. Behaviour can be scripted per test.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::json;
use superimage_core::RemoteId;
use superimage_core::remote::{
    Account, Category, Character, DryRun, Folder, FolderSort, ImagePrompt, Lora, Model, Page, Pagination, RemoteImage, RemoteStatus, RemoteVideo,
    Submitted,
};
use superimage_core::request::{ClassicRequest, GemRequest, ToolKind, ToolRequest};

use crate::{Api, ApiError, Health, ImageQuery, ModelList, RateStatus};

/// A valid 1×1 RGBA PNG, returned by every download.
pub const MOCK_PNG: &[u8] = &[
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01,
    0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0xF8, 0xCF, 0xC0, 0xF0,
    0x1F, 0x00, 0x05, 0x00, 0x01, 0xFF, 0x89, 0x99, 0x3D, 0x1D, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
];

/// What a simulated submission asks for.
struct Submission<'a> {
    kind: &'a str,
    detail: &'a str,
    count: u32,
    credits: f64,
    gems: f64,
    prompt: &'a str,
    model: &'a str,
    video: bool,
    /// `previousBatchId`: like the real API, the new pictures join that batch.
    chain: Option<&'a RemoteId>,
    /// `folderId`: the cloud folder the new pictures go into (`0`: none).
    folder: Option<&'a RemoteId>,
}

/// Pictures outside folders that a listing without `folderId` shows (the real API's quirk).
const OUTSIDE_FOLDERS_LISTED: usize = 10;

#[derive(Default)]
struct Batch {
    images: Vec<RemoteImage>,
    polls_left: u32,
    fail: Option<String>,
    video: bool,
}

#[derive(Default)]
struct State {
    key: Option<String>,
    account: Account,
    next: u64,
    batches: HashMap<RemoteId, Batch>,
    folders: Vec<Folder>,
    /// Every call, for asserts: ("generate", "Model title"), ("tool", "upscale") …
    calls: Vec<(String, String)>,
    /// The next submissions fail with these errors, in order.
    failures: Vec<ApiError>,
    /// Polls before a batch completes.
    polls_needed: u32,
    /// The next batches end as failed with this reason.
    fail_batches: Option<String>,
    /// Models (by title) that render fewer images per request than asked, as the real API
    /// answers for Vega.
    max_count: HashMap<String, u32>,
    /// Models (by title) the API lists but answers "model not found" for.
    unavailable: Vec<String>,
    /// The next downloads fail with these errors, in order.
    download_failures: Vec<ApiError>,
    /// Whether the catalog has a video model.
    video_models: bool,
    /// What [`Api::health`] says.
    health: Health,
    /// Reads (listings) fail with this while it is set.
    reads_fail: Option<ApiError>,
    /// The first pictures of the next batches fail: how many, and why.
    fail_some: Option<(usize, String)>,
    /// What a video really costs, in gems (else what the price list says).
    video_price: Option<f64>,
    /// Pictures that no listing shows, although they are there.
    unlisted: Vec<RemoteId>,
    /// Asking for a single picture fails with this while it is set.
    lookups_fail: Option<ApiError>,
    /// Image models added by a test.
    more_models: Vec<Model>,
}

/// See the module documentation.
pub struct MockApi {
    state: Mutex<State>,
    models: Vec<Model>,
    /// Makes the bytes a download returns from its URL (default: [`MOCK_PNG`]). Snapshots use
    /// it to show real-looking pictures.
    pictures: Mutex<Option<PictureMaker>>,
}

/// Turns a download URL into image bytes (see [`MockApi::set_pictures`]).
pub type PictureMaker = Box<dyn Fn(&str) -> Vec<u8> + Send + Sync>;

impl Default for MockApi {
    fn default() -> Self {
        Self::new()
    }
}

impl MockApi {
    pub fn new() -> Self {
        let models: Vec<Model> = serde_json::from_value(json!([
            {"id": "classic-1", "slug": "mock-general", "title": "Mock General", "type": "diy", "description": "A classic model.",
             "categories": [{"id": "c1", "name": "Universal"}], "usesGems": false,
             "capabilities": {"img2img": true, "lora": true, "character": true, "controlnet": true},
             "config": {"guidance": {"default": 7, "min": 5, "max": 12, "step": 1}, "steps": {"default": 20, "min": 20, "max": 80, "step": 5},
                        "resolutions": [{"id": "r1", "name": "Square (512x512)", "width": 512, "height": 512, "aspectRatio": "Square", "creditCost": 1},
                                        {"id": "r2", "name": "Square (1024x1024)", "width": 1024, "height": 1024, "aspectRatio": "Square", "creditCost": 1.5}]}},
            {"id": "classic-2", "slug": "mock-xl", "title": "Mock XL", "type": "diy", "usesGems": false,
             "capabilities": {"img2img": true},
             "config": {"guidance": {"default": 7, "min": 5, "max": 12}, "steps": {"default": 30, "min": 20, "max": 40},
                        "resolutions": [{"id": "r3", "name": "Square (1024x1024) XL", "width": 1024, "height": 1024, "isXL": true, "creditCost": 2}]}},
            {"id": "gem-1", "slug": "mock-premium", "title": "Mock Premium", "type": "image", "usesGems": true, "gemPrice": 60,
             "inputSchema": {"inputs": [
                {"name": "positivePrompt", "type": "textarea", "required": true, "displayName": "Prompt", "order": 1},
                {"name": "numberResults", "type": "slider", "default": 1, "min": 1, "max": 4, "order": 2},
                {"name": "dimensions", "type": "dropdown", "default": "1024x1024", "order": 3,
                 "options": [{"label": "Square", "value": "1024x1024"}, {"label": "Wide", "value": "1344x768", "gemMultiplier": 1.5}]}]}}
        ]))
        .unwrap_or_default();
        let state = State {
            account: Account {
                id: "u1".into(),
                email: "test@example.com".into(),
                name: "Tester".into(),
                plan: "Master".into(),
                credits: 100.0,
                gems: 500.0,
                total_credits: 100.0,
            },
            next: 1,
            polls_needed: 1,
            ..State::default()
        };
        Self { state: Mutex::new(state), models, pictures: Mutex::new(None) }
    }

    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        match self.state.lock() {
            Ok(mut state) => f(&mut state),
            Err(poisoned) => f(&mut poisoned.into_inner()),
        }
    }

    /// Downloads return `make(url)` instead of the 1×1 PNG.
    pub fn set_pictures(&self, make: PictureMaker) {
        if let Ok(mut pictures) = self.pictures.lock() {
            *pictures = Some(make);
        }
    }

    /// The next download fails with `error` (call repeatedly to queue several).
    pub fn fail_next_download(&self, error: ApiError) {
        self.with(|state| state.download_failures.push(error));
    }

    /// The catalog gets a video model ("Mock Video").
    pub fn add_video_model(&self) {
        self.with(|state| state.video_models = true);
    }

    /// What [`Api::health`] says from now on.
    pub fn set_health(&self, health: Health) {
        self.with(|state| state.health = health);
    }

    /// Listings of styles, characters, videos and folders fail with `error` (or work again).
    pub fn fail_reads(&self, error: Option<ApiError>) {
        self.with(|state| state.reads_fail = error);
    }

    fn read<T>(&self, answer: impl FnOnce() -> Result<T, ApiError>) -> Result<T, ApiError> {
        match self.with(|state| state.reads_fail.clone()) {
            Some(error) => Err(error),
            None => answer(),
        }
    }

    /// How many polls a batch reports "generating" before it completes.
    pub fn set_polls_needed(&self, polls: u32) {
        self.with(|state| state.polls_needed = polls);
    }

    /// The next submission fails with `error` (call repeatedly to queue several).
    pub fn fail_next_submission(&self, error: ApiError) {
        self.with(|state| state.failures.push(error));
    }

    /// Batches created from now on end as failed with `reason`.
    pub fn fail_batches(&self, reason: Option<&str>) {
        self.with(|state| state.fail_batches = reason.map(str::to_owned));
    }

    /// The first `count` pictures of batches created from now on fail with `reason`.
    pub fn fail_first_pictures(&self, count: usize, reason: &str) {
        self.with(|state| state.fail_some = Some((count, reason.to_owned())));
    }

    /// Videos cost `gems`, whatever their price list says (some prices depend on the length).
    pub fn set_video_price(&self, gems: f64) {
        self.with(|state| state.video_price = Some(gems));
    }

    /// No listing shows the picture any more, although it is still there: what a sync sees of one
    /// that moves to another folder while the folders are listed one after another.
    pub fn hide_from_listings(&self, id: &RemoteId) {
        self.with(|state| state.unlisted.push(id.clone()));
    }

    /// Asking for a single picture fails with `error` (or works again); each question is noted as
    /// the call ("image", id).
    pub fn fail_lookups(&self, error: Option<ApiError>) {
        self.with(|state| state.lookups_fail = error);
    }

    /// The catalog gets another image model, written as the API lists it.
    pub fn add_model(&self, model: serde_json::Value) {
        if let Ok(model) = serde_json::from_value(model) {
            self.with(|state| state.more_models.push(model));
        }
    }

    /// `title` refuses requests for more than `max` images, naming the limit like the real API.
    pub fn set_max_count(&self, title: &str, max: u32) {
        self.with(|state| state.max_count.insert(title.to_owned(), max));
    }

    /// `title` stays listed but `/generate` answers "model not found" for it.
    pub fn set_unavailable(&self, title: &str) {
        self.with(|state| state.unavailable.push(title.to_owned()));
    }

    /// A finished video in the gallery (as if made earlier); returns its id.
    pub fn seed_video(&self, prompt: &str) -> RemoteId {
        self.with(|state| {
            let batch_id = RemoteId(format!("batch-{}", state.next));
            let id = RemoteId(format!("video-{}", state.next));
            state.next += 1;
            let image = RemoteImage {
                id: id.clone(),
                batch_id: batch_id.clone(),
                url: Some(format!("https://mock.invalid/{id}.png")),
                status: RemoteStatus::Completed,
                prompt: prompt.to_owned(),
                model: "Mock Video".into(),
                ..RemoteImage::default()
            };
            state.batches.insert(batch_id, Batch { images: vec![image], polls_left: 0, fail: None, video: true });
            id
        })
    }

    /// A finished picture in the gallery, in `folder` (or outside folders), as if made earlier on
    /// supermachine.art; returns its id.
    pub fn seed_image(&self, folder: Option<&RemoteId>, prompt: &str) -> RemoteId {
        self.with(|state| {
            let batch_id = RemoteId(format!("batch-{}", state.next));
            let id = RemoteId(format!("img-{}", state.next));
            state.next += 1;
            let image = RemoteImage {
                id: id.clone(),
                batch_id: batch_id.clone(),
                url: Some(format!("https://mock.invalid/{id}.png")),
                status: RemoteStatus::Completed,
                prompt: prompt.to_owned(),
                model: "mock-general".into(),
                width: 512,
                height: 512,
                seed: Some(state.next),
                folder_id: folder.cloned(),
                created_at: "2026-11-30T12:00:00Z".into(),
                ..RemoteImage::default()
            };
            state.batches.insert(batch_id, Batch { images: vec![image], polls_left: 0, fail: None, video: false });
            id
        })
    }

    /// How many pictures `folder` holds now.
    fn count_in(state: &State, folder: &RemoteId) -> u64 {
        state
            .batches
            .values()
            .filter(|batch| !batch.video)
            .flat_map(|batch| &batch.images)
            .filter(|image| image.folder_id.as_ref() == Some(folder))
            .count() as u64
    }

    pub fn set_balance(&self, credits: f64, gems: f64) {
        self.with(|state| {
            state.account.credits = credits;
            state.account.gems = gems;
        });
    }

    /// Every call so far, as (kind, detail).
    pub fn calls(&self) -> Vec<(String, String)> {
        self.with(|state| state.calls.clone())
    }

    fn require_key(state: &State) -> Result<(), ApiError> {
        if state.key.is_some() { Ok(()) } else { Err(ApiError::NoKey) }
    }

    fn submit(&self, submission: Submission<'_>) -> Result<Submitted, ApiError> {
        let Submission { kind, detail, count, credits, gems, prompt, model, video, chain, folder } = submission;
        let folder = folder.filter(|folder| !folder.is_empty() && folder.as_str() != "0").cloned();
        self.with(|state| {
            Self::require_key(state)?;
            state.calls.push((kind.to_owned(), detail.to_owned()));
            if !state.failures.is_empty() {
                return Err(state.failures.remove(0));
            }
            if state.account.credits + 1e-9 < credits {
                return Err(ApiError::InsufficientCredits(format!("Not enough credits. Required: {credits}, Available: {}", state.account.credits)));
            }
            if state.account.gems + 1e-9 < gems {
                return Err(ApiError::InsufficientCredits("Not enough gems".into()));
            }
            state.account.credits -= credits;
            state.account.gems -= gems;
            let chained = chain.filter(|chain| state.batches.contains_key(*chain)).cloned();
            let batch_id = chained.clone().unwrap_or_else(|| RemoteId(format!("batch-{}", state.next)));
            state.next += 1;
            let mut images = Vec::new();
            for index in 0..count.max(1) as usize {
                let id = RemoteId(format!("img-{}", state.next));
                state.next += 1;
                images.push(RemoteImage {
                    error: state.fail_some.as_ref().filter(|(failing, _)| index < *failing).map(|(_, reason)| reason.clone()),
                    id: id.clone(),
                    batch_id: batch_id.clone(),
                    url: Some(format!("https://mock.invalid/{id}.png")),
                    status: RemoteStatus::Generating,
                    prompt: prompt.to_owned(),
                    model: model.to_owned(),
                    width: 512,
                    height: 512,
                    seed: Some(state.next),
                    folder_id: folder.clone(),
                    created_at: "2026-12-01T00:00:00Z".into(),
                    ..RemoteImage::default()
                });
            }
            let task_id = (kind == "gem").then(|| format!("task-{batch_id}"));
            let polls = state.polls_needed;
            let fail = state.fail_batches.clone();
            match chained.as_ref().and_then(|chained| state.batches.get_mut(chained)) {
                Some(batch) => {
                    batch.images.extend(images);
                    batch.polls_left = polls;
                }
                None => {
                    state.batches.insert(batch_id.clone(), Batch { images, polls_left: polls, fail, video });
                }
            }
            Ok(Submitted {
                batch_id,
                method: "Vanilla/text2img".into(),
                type_name: "GENERATE".into(),
                task_id,
                credits_remaining: Some(state.account.credits),
                gems_remaining: Some(state.account.gems),
                ..Submitted::default()
            })
        })
    }

    /// The validation answers of the real API for an unusable model or too many images.
    fn refuse(&self, title: &str, count: u32) -> Result<(), ApiError> {
        self.with(|state| {
            if state.unavailable.iter().any(|name| name == title) {
                state.calls.push(("refused".into(), title.to_owned()));
                return Err(ApiError::Invalid { message: "model not found".into(), available_resolutions: Vec::new() });
            }
            match state.max_count.get(title) {
                Some(max) if count > *max => {
                    state.calls.push(("refused".into(), title.to_owned()));
                    let short = title.split_whitespace().last().unwrap_or(title);
                    Err(ApiError::Invalid { message: format!("{short} renders at most {max} images per request"), available_resolutions: Vec::new() })
                }
                _ => Ok(()),
            }
        })
    }

    fn poll(&self, batch_id: &RemoteId) -> Vec<RemoteImage> {
        self.with(|state| {
            let Some(batch) = state.batches.get_mut(batch_id) else { return Vec::new() };
            if batch.polls_left > 0 {
                batch.polls_left -= 1;
                return batch.images.iter().map(|image| RemoteImage { url: None, ..image.clone() }).collect();
            }
            batch.images.iter().map(|image| batch.as_listed(image)).collect()
        })
    }
}

impl Batch {
    /// An image as the gallery shows it now: generating while polls are left, then finished.
    fn as_listed(&self, image: &RemoteImage) -> RemoteImage {
        if self.polls_left > 0 {
            return RemoteImage { url: None, ..image.clone() };
        }
        match self.fail.as_ref().or(image.error.as_ref()) {
            Some(reason) => RemoteImage { status: RemoteStatus::Failed, url: None, error: Some(reason.clone()), ..image.clone() },
            None => RemoteImage { status: RemoteStatus::Completed, ..image.clone() },
        }
    }
}

fn page<T>(items: Vec<T>) -> Page<T> {
    let total = items.len() as u64;
    Page { items, pagination: Pagination { page: 1, per_page: 20, total_items: total, total_pages: Some(1), has_more: None } }
}

/// Page `page` (1-based) of `items`, `per_page` at a time (20 when 0), like the gallery listing.
fn paged<T>(items: Vec<T>, page: u32, per_page: u32) -> Page<T> {
    let per_page = if per_page == 0 { 20 } else { per_page.min(100) };
    let page = page.max(1);
    let total = items.len() as u64;
    let pages = u32::try_from(total.div_ceil(u64::from(per_page))).unwrap_or(u32::MAX).max(1);
    let start = ((page - 1) as usize).saturating_mul(per_page as usize);
    let items: Vec<T> = items.into_iter().skip(start).take(per_page as usize).collect();
    Page { items, pagination: Pagination { page, per_page, total_items: total, total_pages: Some(pages), has_more: None } }
}

/// The number in a mock id (`img-12`), for newest-first order.
fn serial(id: &RemoteId) -> u64 {
    id.as_str().rsplit('-').next().and_then(|digits| digits.parse().ok()).unwrap_or(0)
}

impl Api for MockApi {
    fn set_key(&self, key: Option<String>) {
        self.with(|state| state.key = key);
    }
    fn has_key(&self) -> bool {
        self.with(|state| state.key.is_some())
    }
    fn rate_status(&self) -> RateStatus {
        RateStatus::default()
    }
    fn health(&self) -> Health {
        self.with(|state| state.health.clone())
    }
    fn account(&self) -> Result<Account, ApiError> {
        self.with(|state| {
            Self::require_key(state)?;
            if state.key.as_deref().is_some_and(|key| key.contains("bad")) {
                return Err(ApiError::Unauthorized);
            }
            Ok(state.account.clone())
        })
    }
    /// Keys containing "bad" are rejected.
    fn check_key(&self, key: &str) -> Result<Account, ApiError> {
        self.with(|state| if key.contains("bad") { Err(ApiError::Unauthorized) } else { Ok(state.account.clone()) })
    }
    fn models(&self, list: ModelList) -> Result<Vec<Model>, ApiError> {
        self.with(|state| Self::require_key(state))?;
        Ok(match list {
            ModelList::Images => {
                let mut models = self.models.clone();
                self.with(|state| models.extend(state.more_models.iter().cloned()));
                models
            }
            ModelList::Videos => {
                let video =
                    json!([{"id": "video-1", "slug": "mock-video", "title": "Mock Video", "type": "video", "usesGems": true, "gemPrice": 200}]);
                let listed =
                    || Ok(if self.with(|state| state.video_models) { serde_json::from_value(video).unwrap_or_default() } else { Vec::new() });
                self.read(listed)?
            }
        })
    }
    fn gem_models(&self) -> Result<Vec<Model>, ApiError> {
        Ok(self.models.iter().filter(|model| model.uses_gems).cloned().collect())
    }
    /// Like the real endpoint: id, slug, title, price and `inputs`, nothing else.
    fn gem_model(&self, id: &RemoteId) -> Result<Model, ApiError> {
        let model = self
            .models
            .iter()
            .find(|model| &model.id == id && model.type_name == "image")
            .ok_or_else(|| ApiError::NotFound(format!("GEM model with ID {id} not found")))?;
        self.with(|state| state.calls.push(("gemModel".into(), id.to_string())));
        Ok(Model {
            id: model.id.clone(),
            slug: model.slug.clone(),
            title: model.title.clone(),
            gem_price: model.gem_price,
            inputs: model.schema().map(|schema| schema.inputs).unwrap_or_default(),
            ..Model::default()
        })
    }
    fn model_categories(&self) -> Result<Vec<Category>, ApiError> {
        Ok(vec![Category { id: "c1".into(), name: "Universal".into() }])
    }
    /// One style, "Line art", in the category "Styles"; "Environment" is empty.
    fn loras(&self, _model_id: &RemoteId, category: Option<&RemoteId>) -> Result<Vec<Lora>, ApiError> {
        if category.is_some_and(|category| category.as_str() != "lc-styles") {
            return Ok(Vec::new());
        }
        self.read(|| Ok(()))?;
        Ok(vec![Lora { id: "l1".into(), name: "Line art".into(), slug: "line-art".into(), trigger_words: vec!["lineart".into()], ..Lora::default() }])
    }
    fn lora_categories(&self) -> Result<Vec<Category>, ApiError> {
        Ok(vec![Category { id: "lc-styles".into(), name: "Styles".into() }, Category { id: "lc-env".into(), name: "Environment".into() }])
    }
    /// One character, Anna, in the category "Female".
    fn characters(&self, model_id: &RemoteId, category: Option<&RemoteId>) -> Result<Vec<Character>, ApiError> {
        if category.is_some_and(|category| category.as_str() != "cc-female") {
            return Ok(Vec::new());
        }
        self.read(|| Ok(()))?;
        Ok(vec![Character {
            id: "ch1".into(),
            name: "Anna".into(),
            embed_code: "anna_v1".into(),
            compatible_model_id: model_id.clone(),
            ..Character::default()
        }])
    }
    fn character_categories(&self) -> Result<Vec<Category>, ApiError> {
        Ok(vec![Category { id: "cc-female".into(), name: "Female".into() }, Category { id: "cc-male".into(), name: "Male".into() }])
    }
    fn generate(&self, request: &ClassicRequest) -> Result<Submitted, ApiError> {
        let model = self
            .models
            .iter()
            .find(|model| model.title == request.model)
            .ok_or_else(|| ApiError::Invalid { message: format!("Model \"{}\" not found", request.model), available_resolutions: Vec::new() })?;
        let each = model.resolution(request.width, request.height).map(|resolution| resolution.credit_cost).ok_or_else(|| ApiError::Invalid {
            message: format!("Resolution {}x{} is not supported by \"{}\".", request.width, request.height, model.title),
            available_resolutions: model.config.resolutions.iter().map(|r| format!("{}x{} ({})", r.width, r.height, r.name)).collect(),
        })?;
        self.refuse(&request.model, request.count)?;
        if let Some(previous) = &request.previous_batch_id {
            self.with(|state| state.calls.push(("chain".into(), previous.to_string())));
        }
        self.submit(Submission {
            kind: "generate",
            detail: &request.model,
            count: request.count,
            credits: each * f64::from(request.count),
            gems: 0.0,
            prompt: &request.prompt,
            model: &model.slug,
            video: false,
            chain: request.previous_batch_id.as_ref(),
            folder: request.folder_id.as_ref(),
        })
    }
    fn dry_run(&self, request: &ClassicRequest) -> Result<DryRun, ApiError> {
        self.refuse(&request.model, request.count)?;
        let model = self.models.iter().find(|model| model.title == request.model);
        let each = model.and_then(|model| model.resolution(request.width, request.height)).map_or(0.0, |resolution| resolution.credit_cost);
        Ok(DryRun {
            each_cost: each,
            model: request.model.clone(),
            width: request.width,
            height: request.height,
            method: "Vanilla/text2img".into(),
            style: None,
        })
    }
    fn generate_gem(&self, request: &GemRequest) -> Result<Submitted, ApiError> {
        let mut videos = self.models(ModelList::Videos)?;
        self.with(|state| videos.extend(state.more_models.iter().cloned()));
        let model = self.models.iter().chain(&videos).find(|model| model.id == request.model_id).ok_or_else(|| ApiError::NotFound("model".into()))?;
        let estimate = superimage_core::cost::gem(model, &request.form_values);
        let count = request.form_values.get("numberResults").and_then(serde_json::Value::as_u64).unwrap_or(1) as u32;
        let prompt = request.form_values.get("positivePrompt").and_then(serde_json::Value::as_str).unwrap_or_default().to_owned();
        let video = model.type_name == "video";
        let gems = self.with(|state| state.video_price).filter(|_| video).unwrap_or(estimate.cost.gems);
        if let Some(previous) = &request.previous_task_id {
            self.with(|state| state.calls.push(("chain".into(), previous.clone())));
        }
        self.submit(Submission {
            kind: "gem",
            detail: &model.title,
            count,
            credits: 0.0,
            gems,
            prompt: &prompt,
            model: &model.slug,
            video,
            chain: None,
            folder: request.folder_id.as_ref(),
        })
    }
    fn tool(&self, request: &ToolRequest) -> Result<Submitted, ApiError> {
        if request.tool == ToolKind::ImageToPrompt {
            return Err(ApiError::Invalid { message: "image-to-prompt is synchronous".into(), available_resolutions: Vec::new() });
        }
        if request.image.is_empty() {
            return Err(ApiError::Invalid {
                message: "Invalid image format. Provide a base64 encoded image.".into(),
                available_resolutions: Vec::new(),
            });
        }
        let name = request.tool.path().trim_start_matches("tools/").to_owned();
        let mut submitted = self.submit(Submission {
            kind: "tool",
            detail: &name,
            count: 1,
            credits: request.tool.cost(),
            gems: 0.0,
            prompt: "",
            model: "",
            video: false,
            chain: None,
            folder: request.folder_id.as_ref(),
        })?;
        submitted.tool = Some(name);
        submitted.credits_cost = Some(request.tool.cost());
        Ok(submitted)
    }
    fn image_to_prompt(&self, image: &str) -> Result<ImagePrompt, ApiError> {
        if image.is_empty() {
            return Err(ApiError::Invalid { message: "Invalid image format.".into(), available_resolutions: Vec::new() });
        }
        self.with(|state| {
            state.calls.push(("tool".into(), "image-to-prompt".into()));
            state.account.credits -= 0.4;
            Ok(ImagePrompt { prompt: "a mock description of the image".into(), credits_cost: 0.4, credits_remaining: Some(state.account.credits) })
        })
    }
    fn images(&self, query: &ImageQuery) -> Result<Page<RemoteImage>, ApiError> {
        self.with(|state| Self::require_key(state))?;
        match &query.batch_id {
            Some(batch) => Ok(page(self.poll(batch))),
            // The gallery, newest first: one folder's pictures, or (like the real API) only the
            // 10 newest pictures outside folders.
            None => {
                let mut images: Vec<RemoteImage> = self.with(|state| {
                    state.calls.push(("images".into(), query.folder_id.as_ref().map(ToString::to_string).unwrap_or_default()));
                    state
                        .batches
                        .values()
                        .filter(|batch| !batch.video)
                        .flat_map(|batch| batch.images.iter().map(|image| batch.as_listed(image)))
                        .filter(|image| image.folder_id == query.folder_id && !state.unlisted.contains(&image.id))
                        .collect()
                });
                images.sort_by_key(|image| std::cmp::Reverse(serial(&image.id)));
                if query.folder_id.is_none() {
                    images.truncate(OUTSIDE_FOLDERS_LISTED);
                }
                Ok(paged(images, query.page, query.per_page))
            }
        }
    }
    fn image(&self, id: &RemoteId) -> Result<RemoteImage, ApiError> {
        self.with(|state| {
            state.calls.push(("image".into(), id.to_string()));
            state.lookups_fail.clone().map_or(Ok(()), Err)
        })?;
        self.with(|state| {
            state.batches.values().find_map(|batch| batch.images.iter().find(|image| &image.id == id).map(|image| batch.as_listed(image)))
        })
        .ok_or_else(|| ApiError::NotFound(format!("image {id}")))
    }
    fn move_image(&self, id: &RemoteId, folder: Option<&RemoteId>) -> Result<(), ApiError> {
        self.with(|state| {
            state.calls.push(("move".into(), format!("{id}->{}", folder.map_or("0", RemoteId::as_str))));
            let folder = folder.filter(|folder| !folder.is_empty() && folder.as_str() != "0").cloned();
            for image in state.batches.values_mut().flat_map(|batch| batch.images.iter_mut()).filter(|image| &image.id == id) {
                image.folder_id = folder.clone();
            }
        });
        Ok(())
    }
    fn delete_image(&self, id: &RemoteId) -> Result<(), ApiError> {
        self.with(|state| {
            state.calls.push(("deleteImage".into(), id.to_string()));
            for batch in state.batches.values_mut() {
                batch.images.retain(|image| &image.id != id);
            }
        });
        Ok(())
    }
    fn videos(&self, batch_id: Option<&RemoteId>, _page: u32) -> Result<Page<RemoteVideo>, ApiError> {
        let images = match batch_id {
            Some(batch) => self.poll(batch),
            // The gallery: every finished video batch.
            None => self.with(|state| {
                state
                    .batches
                    .values()
                    .filter(|batch| batch.video && batch.polls_left == 0)
                    .flat_map(|batch| batch.images.iter().map(|image| RemoteImage { status: RemoteStatus::Completed, ..image.clone() }))
                    .collect()
            }),
        };
        Ok(page(
            images
                .into_iter()
                .map(|image| RemoteVideo {
                    id: image.id,
                    batch_id: image.batch_id,
                    url: image.url.map(|url| url.replace(".png", ".mp4")),
                    thumbnail: Some("https://mock.invalid/thumb.png".into()),
                    status: image.status,
                    error: image.error,
                    prompt: image.prompt,
                    model: image.model,
                    created_at: image.created_at,
                })
                .collect(),
        ))
    }
    fn video(&self, id: &RemoteId) -> Result<RemoteVideo, ApiError> {
        Err(ApiError::NotFound(format!("video {id}")))
    }
    fn delete_video(&self, id: &RemoteId) -> Result<(), ApiError> {
        self.with(|state| {
            state.calls.push(("deleteVideo".into(), id.to_string()));
            for batch in state.batches.values_mut() {
                batch.images.retain(|image| &image.id != id);
            }
        });
        Ok(())
    }
    fn folders(&self, sort: FolderSort) -> Result<Vec<Folder>, ApiError> {
        self.read(|| Ok(()))?;
        let mut folders = self.with(|state| {
            state.calls.push(("folders".into(), format!("{sort:?}")));
            state.folders.iter().map(|folder| Folder { image_count: Self::count_in(state, &folder.id), ..folder.clone() }).collect::<Vec<_>>()
        });
        match sort {
            FolderSort::Newest => folders.reverse(),
            FolderSort::Oldest => {}
            // Like the real API: by bytes, capitals first.
            FolderSort::NameAscending => folders.sort_by(|a, b| a.name.cmp(&b.name)),
            FolderSort::NameDescending => folders.sort_by(|a, b| b.name.cmp(&a.name)),
        }
        Ok(folders)
    }
    fn folder(&self, id: &RemoteId) -> Result<Folder, ApiError> {
        self.with(|state| {
            state.folders.iter().find(|folder| &folder.id == id).map(|folder| Folder { image_count: Self::count_in(state, id), ..folder.clone() })
        })
        .ok_or_else(|| ApiError::NotFound(format!("folder {id}")))
    }
    fn create_folder(&self, name: &str) -> Result<Folder, ApiError> {
        Ok(self.with(|state| {
            state.calls.push(("createFolder".into(), name.to_owned()));
            let folder = Folder { id: RemoteId(format!("folder-{}", state.next)), name: name.to_owned(), ..Folder::default() };
            state.next += 1;
            state.folders.push(folder.clone());
            folder
        }))
    }
    fn rename_folder(&self, id: &RemoteId, name: &str) -> Result<(), ApiError> {
        self.with(|state| match state.folders.iter_mut().find(|folder| &folder.id == id) {
            Some(folder) => {
                folder.name = name.to_owned();
                Ok(())
            }
            None => Err(ApiError::NotFound(format!("folder {id}"))),
        })
    }
    /// Like the real API: the pictures move outside folders, or are deleted with the folder.
    fn delete_folder(&self, id: &RemoteId, delete_images: bool) -> Result<(), ApiError> {
        self.with(|state| {
            state.folders.retain(|folder| &folder.id != id);
            for batch in state.batches.values_mut() {
                if delete_images {
                    batch.images.retain(|image| image.folder_id.as_ref() != Some(id));
                } else {
                    for image in batch.images.iter_mut().filter(|image| image.folder_id.as_ref() == Some(id)) {
                        image.folder_id = None;
                    }
                }
            }
        });
        Ok(())
    }
    fn download(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, ApiError> {
        if !url.starts_with("https://") {
            return Err(ApiError::Network("only https downloads are allowed".into()));
        }
        if let Some(error) = self.with(|state| (!state.download_failures.is_empty()).then(|| state.download_failures.remove(0))) {
            return Err(error);
        }
        let bytes = match self.pictures.lock() {
            Ok(pictures) => pictures.as_ref().map_or_else(|| MOCK_PNG.to_vec(), |make| make(url)),
            Err(_) => MOCK_PNG.to_vec(),
        };
        if (bytes.len() as u64) > max_bytes {
            return Err(ApiError::TooLarge(max_bytes));
        }
        Ok(bytes)
    }
}
