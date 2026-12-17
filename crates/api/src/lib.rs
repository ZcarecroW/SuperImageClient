//! The Supermachine HTTP client (layer 1: no UI). See the `supermachine-api` skill for how the
//! API really behaves, and `rust-http-client` for ureq 3.
//!
//! [`Api`] is the interface the engine uses; [`HttpApi`] talks to the real service and
//! [`MockApi`] (feature `mock`) simulates it for tests. Every call blocks: call them from worker
//! threads, never from the UI thread.
#![forbid(unsafe_code)]
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

mod error;
mod http;
#[cfg(feature = "mock")]
mod mock;
/// GitHub release checks and verified downloads for the self-updater.
pub mod updates;

pub use error::ApiError;
pub use http::{ApiConfig, HttpApi};
#[cfg(feature = "mock")]
pub use mock::{MOCK_PNG, MockApi};
use serde::Serialize;
use superimage_core::RemoteId;
use superimage_core::remote::{
    Account, Category, Character, DryRun, Folder, FolderSort, ImagePrompt, Lora, Model, Page, RemoteImage, RemoteVideo, Submitted,
};
use superimage_core::request::{ClassicRequest, GemRequest, ToolRequest};

/// The production endpoint.
pub const DEFAULT_BASE_URL: &str = "https://dev.supermachine.art/v1";
/// The largest download accepted (a 4× upscale PNG can be large; videos larger still).
pub const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024;

/// One of the two rate-limit budgets, as the last response reported it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RateBudget {
    /// Requests allowed per window (10 for writes, 60 for reads); 0 = not known yet.
    pub limit: u32,
    pub remaining: u32,
    /// Unix seconds when the window resets.
    pub reset_at: i64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RateStatus {
    pub reads: RateBudget,
    pub writes: RateBudget,
}

/// How Supermachine is doing, judged by the calls this app made (file downloads do not count:
/// they come from another server).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Health {
    /// Set while the last call got no usable answer.
    pub outage: Option<Outage>,
    /// How long the oldest call still under way has been waiting.
    pub waiting: Option<std::time::Duration>,
}

/// Supermachine is not answering.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Outage {
    /// Unix ms of the first call that failed.
    pub since: i64,
    /// What the last one said, in words for the user.
    pub error: String,
}

/// Which models `models` lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModelList {
    /// Classic and premium image models (`GET /models`).
    Images,
    /// Video models (`GET /models?type=video`).
    Videos,
}

/// A gallery listing request (`GET /images`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImageQuery {
    pub batch_id: Option<RemoteId>,
    pub folder_id: Option<RemoteId>,
    pub page: u32,
    pub per_page: u32,
}

/// Everything the app asks of Supermachine. Listing calls that the API pages (`models`, `loras`,
/// `characters`, `folders`) fetch every page and return the whole list.
pub trait Api: Send + Sync {
    /// Sets (or clears) the API key used from now on.
    fn set_key(&self, key: Option<String>);
    fn has_key(&self) -> bool;
    /// The rate-limit budgets as the last responses reported them.
    fn rate_status(&self) -> RateStatus;
    /// Whether Supermachine answers at the moment (always, for a simulated one).
    fn health(&self) -> Health {
        Health::default()
    }
    /// Asks Supermachine for a sign of life: one free read, no retries.
    fn probe(&self) -> Result<(), ApiError> {
        self.account().map(drop)
    }

    fn account(&self) -> Result<Account, ApiError>;
    /// The account `key` belongs to, asked with that key instead of the current one: whether
    /// Supermachine accepts a key before it is stored. One request, no retries.
    fn check_key(&self, key: &str) -> Result<Account, ApiError>;
    fn models(&self, list: ModelList) -> Result<Vec<Model>, ApiError>;
    fn gem_models(&self) -> Result<Vec<Model>, ApiError>;
    /// One premium image model (`GET /models/gems/id/:id`): its current inputs and price. Video
    /// models are not served here (404).
    fn gem_model(&self, id: &RemoteId) -> Result<Model, ApiError>;
    fn model_categories(&self) -> Result<Vec<Category>, ApiError>;
    /// The model's LoRA styles, all or one category's.
    fn loras(&self, model_id: &RemoteId, category: Option<&RemoteId>) -> Result<Vec<Lora>, ApiError>;
    fn lora_categories(&self) -> Result<Vec<Category>, ApiError>;
    /// The model's characters, all or one category's.
    fn characters(&self, model_id: &RemoteId, category: Option<&RemoteId>) -> Result<Vec<Character>, ApiError>;
    fn character_categories(&self) -> Result<Vec<Category>, ApiError>;

    /// `POST /generate`.
    fn generate(&self, request: &ClassicRequest) -> Result<Submitted, ApiError>;
    /// `POST /generate` with `dryRun: true`: the price without spending (uses the write budget).
    fn dry_run(&self, request: &ClassicRequest) -> Result<DryRun, ApiError>;
    /// `POST /generate/gem`.
    fn generate_gem(&self, request: &GemRequest) -> Result<Submitted, ApiError>;
    /// An asynchronous tool (`POST /tools/…`); `ImageToPrompt` is refused here, see [`Api::image_to_prompt`].
    fn tool(&self, request: &ToolRequest) -> Result<Submitted, ApiError>;
    /// `POST /tools/image-to-prompt` (answers at once). `image` is base64.
    fn image_to_prompt(&self, image: &str) -> Result<ImagePrompt, ApiError>;

    fn images(&self, query: &ImageQuery) -> Result<Page<RemoteImage>, ApiError>;
    fn image(&self, id: &RemoteId) -> Result<RemoteImage, ApiError>;
    /// `folder` `None` moves to "uncategorised" (folder 0).
    fn move_image(&self, id: &RemoteId, folder: Option<&RemoteId>) -> Result<(), ApiError>;
    fn delete_image(&self, id: &RemoteId) -> Result<(), ApiError>;
    fn videos(&self, batch_id: Option<&RemoteId>, page: u32) -> Result<Page<RemoteVideo>, ApiError>;
    fn video(&self, id: &RemoteId) -> Result<RemoteVideo, ApiError>;
    fn delete_video(&self, id: &RemoteId) -> Result<(), ApiError>;

    fn folders(&self, sort: FolderSort) -> Result<Vec<Folder>, ApiError>;
    /// One folder (`GET /folders/:id`), e.g. its picture count after a move.
    fn folder(&self, id: &RemoteId) -> Result<Folder, ApiError>;
    fn create_folder(&self, name: &str) -> Result<Folder, ApiError>;
    fn rename_folder(&self, id: &RemoteId, name: &str) -> Result<(), ApiError>;
    fn delete_folder(&self, id: &RemoteId, delete_images: bool) -> Result<(), ApiError>;

    /// Downloads a result file (no auth header; `https` only), refusing more than `max_bytes`.
    fn download(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, ApiError>;
}
