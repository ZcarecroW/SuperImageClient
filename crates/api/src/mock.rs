//! A simulated Supermachine for tests: a small catalog, jobs that finish after a few polls, and
//! downloads that return a real (tiny) PNG. Behaviour can be scripted per test.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::json;
use superimage_core::RemoteId;
use superimage_core::remote::{
    Account, Category, Character, DryRun, Folder, ImagePrompt, Lora, Model, Page, Pagination, RemoteImage, RemoteStatus, RemoteVideo, Submitted,
};
use superimage_core::request::{ClassicRequest, GemRequest, ToolKind, ToolRequest};

use crate::{Api, ApiError, ImageQuery, ModelList, RateStatus};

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
}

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
}

/// See the module documentation.
pub struct MockApi {
    state: Mutex<State>,
    models: Vec<Model>,
}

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
        Self { state: Mutex::new(state), models }
    }

    fn with<T>(&self, f: impl FnOnce(&mut State) -> T) -> T {
        match self.state.lock() {
            Ok(mut state) => f(&mut state),
            Err(poisoned) => f(&mut poisoned.into_inner()),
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
        let Submission { kind, detail, count, credits, gems, prompt, model, video } = submission;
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
            let batch_id = RemoteId(format!("batch-{}", state.next));
            state.next += 1;
            let mut images = Vec::new();
            for _ in 0..count.max(1) {
                let id = RemoteId(format!("img-{}", state.next));
                state.next += 1;
                images.push(RemoteImage {
                    id: id.clone(),
                    batch_id: batch_id.clone(),
                    url: Some(format!("https://mock.invalid/{id}.png")),
                    status: RemoteStatus::Generating,
                    prompt: prompt.to_owned(),
                    model: model.to_owned(),
                    width: 512,
                    height: 512,
                    seed: Some(state.next),
                    created_at: "2026-12-01T00:00:00Z".into(),
                    ..RemoteImage::default()
                });
            }
            let batch = Batch { images, polls_left: state.polls_needed, fail: state.fail_batches.clone(), video };
            state.batches.insert(batch_id.clone(), batch);
            Ok(Submitted {
                batch_id,
                method: "Vanilla/text2img".into(),
                type_name: "GENERATE".into(),
                credits_remaining: Some(state.account.credits),
                gems_remaining: Some(state.account.gems),
                ..Submitted::default()
            })
        })
    }

    fn poll(&self, batch_id: &RemoteId) -> Vec<RemoteImage> {
        self.with(|state| {
            let Some(batch) = state.batches.get_mut(batch_id) else { return Vec::new() };
            if batch.polls_left > 0 {
                batch.polls_left -= 1;
                return batch.images.iter().map(|image| RemoteImage { url: None, ..image.clone() }).collect();
            }
            batch
                .images
                .iter()
                .map(|image| match &batch.fail {
                    Some(reason) => RemoteImage { status: RemoteStatus::Failed, url: None, error: Some(reason.clone()), ..image.clone() },
                    None => RemoteImage { status: RemoteStatus::Completed, ..image.clone() },
                })
                .collect()
        })
    }
}

fn page<T>(items: Vec<T>) -> Page<T> {
    let total = items.len() as u64;
    Page { items, pagination: Pagination { page: 1, per_page: 20, total_items: total, total_pages: Some(1), has_more: None } }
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
            ModelList::Images => self.models.clone(),
            ModelList::Videos => Vec::new(),
        })
    }
    fn gem_models(&self) -> Result<Vec<Model>, ApiError> {
        Ok(self.models.iter().filter(|model| model.uses_gems).cloned().collect())
    }
    fn model_categories(&self) -> Result<Vec<Category>, ApiError> {
        Ok(vec![Category { id: "c1".into(), name: "Universal".into() }])
    }
    fn loras(&self, _model_id: &RemoteId) -> Result<Vec<Lora>, ApiError> {
        Ok(vec![Lora { id: "l1".into(), name: "Line art".into(), slug: "line-art".into(), trigger_words: vec!["lineart".into()], ..Lora::default() }])
    }
    fn lora_categories(&self) -> Result<Vec<Category>, ApiError> {
        Ok(Vec::new())
    }
    fn characters(&self, model_id: &RemoteId) -> Result<Vec<Character>, ApiError> {
        Ok(vec![Character {
            id: "ch1".into(),
            name: "Anna".into(),
            embed_code: "anna_v1".into(),
            compatible_model_id: model_id.clone(),
            ..Character::default()
        }])
    }
    fn character_categories(&self) -> Result<Vec<Category>, ApiError> {
        Ok(Vec::new())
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
        self.submit(Submission {
            kind: "generate",
            detail: &request.model,
            count: request.count,
            credits: each * f64::from(request.count),
            gems: 0.0,
            prompt: &request.prompt,
            model: &model.slug,
            video: false,
        })
    }
    fn dry_run(&self, request: &ClassicRequest) -> Result<DryRun, ApiError> {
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
        let model = self.models.iter().find(|model| model.id == request.model_id).ok_or_else(|| ApiError::NotFound("model".into()))?;
        let estimate = superimage_core::cost::gem(model, &request.form_values);
        let count = request.form_values.get("numberResults").and_then(serde_json::Value::as_u64).unwrap_or(1) as u32;
        let prompt = request.form_values.get("positivePrompt").and_then(serde_json::Value::as_str).unwrap_or_default().to_owned();
        let video = model.type_name == "video";
        self.submit(Submission {
            kind: "gem",
            detail: &model.title,
            count,
            credits: 0.0,
            gems: estimate.cost.gems,
            prompt: &prompt,
            model: &model.slug,
            video,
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
            None => Ok(page(
                self.with(|state| state.batches.values().filter(|batch| !batch.video).flat_map(|batch| batch.images.iter().cloned()).collect()),
            )),
        }
    }
    fn image(&self, id: &RemoteId) -> Result<RemoteImage, ApiError> {
        self.with(|state| state.batches.values().flat_map(|batch| batch.images.iter()).find(|image| &image.id == id).cloned())
            .ok_or_else(|| ApiError::NotFound(format!("image {id}")))
    }
    fn move_image(&self, id: &RemoteId, folder: Option<&RemoteId>) -> Result<(), ApiError> {
        self.with(|state| {
            state.calls.push(("move".into(), format!("{id}->{}", folder.map_or("0", RemoteId::as_str))));
        });
        Ok(())
    }
    fn delete_image(&self, id: &RemoteId) -> Result<(), ApiError> {
        self.with(|state| state.calls.push(("deleteImage".into(), id.to_string())));
        Ok(())
    }
    fn videos(&self, batch_id: Option<&RemoteId>, _page: u32) -> Result<Page<RemoteVideo>, ApiError> {
        let images = match batch_id {
            Some(batch) => self.poll(batch),
            None => Vec::new(),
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
    fn delete_video(&self, _id: &RemoteId) -> Result<(), ApiError> {
        Ok(())
    }
    fn folders(&self) -> Result<Vec<Folder>, ApiError> {
        Ok(self.with(|state| state.folders.clone()))
    }
    fn create_folder(&self, name: &str) -> Result<Folder, ApiError> {
        Ok(self.with(|state| {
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
    fn delete_folder(&self, id: &RemoteId, _delete_images: bool) -> Result<(), ApiError> {
        self.with(|state| state.folders.retain(|folder| &folder.id != id));
        Ok(())
    }
    fn download(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, ApiError> {
        if !url.starts_with("https://") {
            return Err(ApiError::Network("only https downloads are allowed".into()));
        }
        if (MOCK_PNG.len() as u64) > max_bytes {
            return Err(ApiError::TooLarge(max_bytes));
        }
        Ok(MOCK_PNG.to_vec())
    }
}
