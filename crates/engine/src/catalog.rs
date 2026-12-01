//! The model catalog as last fetched: models, categories, and LoRAs/characters per model.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use superimage_core::RemoteId;
use superimage_core::remote::{Category, Character, Lora, Model, ModelKind};

/// Re-fetch the catalog when it is older than this.
pub const MAX_AGE_MS: i64 = 12 * 60 * 60 * 1000;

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
