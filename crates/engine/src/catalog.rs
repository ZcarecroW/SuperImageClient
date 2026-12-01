//! The model catalog as last fetched: models, categories, and LoRAs/characters per model.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use superimage_core::remote::{Category, Character, Lora, Model, ModelKind};
use superimage_core::request::MAX_COUNT;
use superimage_core::{RemoteId, now_millis};

/// Re-fetch the catalog when it is older than this.
pub const MAX_AGE_MS: i64 = 12 * 60 * 60 * 1000;
/// How long a model that answered "model not found" stays marked unavailable (a catalog refresh
/// clears the mark sooner).
pub const UNAVAILABLE_FOR_MS: i64 = 24 * 60 * 60 * 1000;
/// Images per request of the models that render fewer than [`MAX_COUNT`], as measured on
/// 2026-12-01 (the API does not list it; see the `supermachine-api` skill). Newer limits are
/// learned from the API's answer and kept in [`ModelLimits`].
const KNOWN_MAX_IMAGES: [(&str, u32); 2] = [("supermachine-vega", 2), ("supermachine-vega-text", 2)];

/// What the API refused for a model and the listing does not say: learned from its answers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelLimits {
    /// "<name> renders at most N images per request".
    pub max_images: HashMap<RemoteId, u32>,
    /// "model not found" although listed: Unix ms when it was seen.
    pub unavailable: HashMap<RemoteId, i64>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Catalog {
    pub models: Vec<Model>,
    pub categories: Vec<Category>,
    /// Unix ms of the fetch; 0 = never.
    pub fetched_at: i64,
    #[serde(skip)]
    pub loras: HashMap<RemoteId, Vec<Lora>>,
    #[serde(skip)]
    pub characters: HashMap<RemoteId, Vec<Character>>,
    /// LoRA and character categories, asked for once.
    #[serde(skip)]
    pub lora_categories: Vec<Category>,
    #[serde(skip)]
    pub character_categories: Vec<Category>,
    pub limits: ModelLimits,
}

impl Catalog {
    pub fn model(&self, id: &RemoteId) -> Option<&Model> {
        self.models.iter().find(|model| &model.id == id)
    }

    /// Finds a model by id, slug or title (scripts and agents use any of them).
    pub fn find(&self, key: &str) -> Option<&Model> {
        let key = key.trim();
        self.models
            .iter()
            .find(|model| model.id.as_str() == key)
            .or_else(|| self.models.iter().find(|model| model.slug == key))
            .or_else(|| self.models.iter().find(|model| model.title.eq_ignore_ascii_case(key)))
    }

    /// The most images one request for `model` may ask for.
    pub fn max_images(&self, model: &Model) -> u32 {
        self.limits
            .max_images
            .get(&model.id)
            .copied()
            .or_else(|| KNOWN_MAX_IMAGES.iter().find(|(slug, _)| *slug == model.slug).map(|(_, max)| *max))
            .unwrap_or(MAX_COUNT)
            .clamp(1, MAX_COUNT)
    }

    /// Whether the API recently answered "model not found" for `model`.
    pub fn is_unavailable(&self, model: &Model) -> bool {
        self.limits.unavailable.get(&model.id).is_some_and(|since| now_millis() - since < UNAVAILABLE_FOR_MS)
    }

    pub fn by_slug(&self, slug: &str) -> Option<&Model> {
        self.models.iter().find(|model| model.slug == slug)
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    pub fn count(&self, kind: ModelKind) -> usize {
        self.models.iter().filter(|model| model.kind() == kind).count()
    }

    /// The model a fresh form starts with: a well-known general classic model, else the first classic one.
    pub fn default_model(&self) -> Option<&Model> {
        ["supermachine-general", "supermachine-vega", "supermachine-nova"]
            .iter()
            .find_map(|slug| self.by_slug(slug))
            .or_else(|| self.models.iter().find(|model| model.kind() == ModelKind::Classic && !model.config.resolutions.is_empty()))
            .or_else(|| self.models.first())
    }
}
