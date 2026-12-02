//! The local library's records. Storage lives in `superimage-library`; these are the shapes
//! everyone shares.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{ImageId, RemoteId};

/// How a library entry came to be.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MediaKind {
    /// Text (or image) to image with a classic or premium model.
    #[default]
    Generated,
    Upscaled,
    BackgroundRemoved,
    FaceSwapped,
    Edited,
    Reimagined,
    /// A video (stored file is the video; the thumbnail is a still).
    Video,
    /// Brought in from disk or from the cloud gallery.
    Imported,
}

impl MediaKind {
    pub const ALL: [MediaKind; 8] = [
        MediaKind::Generated,
        MediaKind::Upscaled,
        MediaKind::BackgroundRemoved,
        MediaKind::FaceSwapped,
        MediaKind::Edited,
        MediaKind::Reimagined,
        MediaKind::Video,
        MediaKind::Imported,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MediaKind::Generated => "Generated",
            MediaKind::Upscaled => "Upscaled",
            MediaKind::BackgroundRemoved => "Background removed",
            MediaKind::FaceSwapped => "Face swapped",
            MediaKind::Edited => "Edited",
            MediaKind::Reimagined => "Reimagined",
            MediaKind::Video => "Video",
            MediaKind::Imported => "Imported",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            MediaKind::Generated => "generated",
            MediaKind::Upscaled => "upscaled",
            MediaKind::BackgroundRemoved => "backgroundRemoved",
            MediaKind::FaceSwapped => "faceSwapped",
            MediaKind::Edited => "edited",
            MediaKind::Reimagined => "reimagined",
            MediaKind::Video => "video",
            MediaKind::Imported => "imported",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        MediaKind::ALL.into_iter().find(|kind| kind.as_str() == text)
    }
}

/// One image (or video) in the local library.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LibraryImage {
    pub id: ImageId,
    /// The Supermachine image or video id, when it came from the API.
    pub remote_id: Option<RemoteId>,
    pub batch_id: Option<RemoteId>,
    pub kind: MediaKind,
    /// Path of the file, relative to the library folder.
    pub file: String,
    /// Path of the thumbnail (JPEG), relative to the library folder.
    pub thumb: String,
    /// The remote URL the file was downloaded from.
    pub url: Option<String>,
    pub width: u32,
    pub height: u32,
    pub prompt: String,
    pub negative_prompt: String,
    pub model_id: Option<RemoteId>,
    /// The model's title as shown to people.
    pub model_title: String,
    /// Everything else that made the image: steps, guidance, sampler, style, gem form values…
    pub params: Value,
    pub seed: Option<u64>,
    /// What this image cost (its share of the job).
    pub cost_credits: f64,
    pub cost_gems: f64,
    /// Unix milliseconds.
    pub created_at: i64,
    /// 0 (unrated) to 5.
    pub rating: u8,
    pub favorite: bool,
    pub tags: Vec<String>,
    pub title: String,
    pub notes: String,
    /// The image this one was made from (upscale of, edit of, variation of …).
    pub parent_id: Option<ImageId>,
    pub folder_id: Option<RemoteId>,
    /// The profile (account) that made it.
    pub profile_id: String,
    /// Grid this image belongs to, with its cell.
    pub grid: Option<GridRef>,
}

/// Where an image sits in a comparison grid.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GridRef {
    /// Shared by every image of one grid.
    pub id: String,
    pub x: u32,
    pub y: u32,
    pub x_label: String,
    pub y_label: String,
    pub x_axis: String,
    pub y_axis: String,
}

impl LibraryImage {
    /// The name to show: the title, else the start of the prompt.
    pub fn display_name(&self) -> String {
        if !self.title.trim().is_empty() {
            return self.title.trim().to_owned();
        }
        let prompt = self.prompt.trim();
        if prompt.is_empty() {
            return format!("{} #{}", self.kind.label(), self.id);
        }
        let mut name: String = prompt.chars().take(60).collect();
        if prompt.chars().count() > 60 {
            name.push('…');
        }
        name
    }

    pub fn is_video(&self) -> bool {
        self.kind == MediaKind::Video
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SortOrder {
    #[default]
    Newest,
    Oldest,
    Rating,
    /// Best text match first (only meaningful with a search text).
    Relevance,
}

/// A library search. Every field narrows the result; defaults match everything.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LibraryQuery {
    /// Full-text search over prompt, title, tags and notes.
    pub text: String,
    pub model_id: Option<RemoteId>,
    pub kinds: Vec<MediaKind>,
    pub min_rating: u8,
    pub favorites_only: bool,
    pub tag: Option<String>,
    /// Unix milliseconds, inclusive.
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub folder_id: Option<RemoteId>,
    pub grid_id: Option<String>,
    pub parent_id: Option<ImageId>,
    pub sort: SortOrder,
    pub limit: u32,
    pub offset: u32,
}

impl Default for LibraryQuery {
    fn default() -> Self {
        Self {
            text: String::new(),
            model_id: None,
            kinds: Vec::new(),
            min_rating: 0,
            favorites_only: false,
            tag: None,
            since: None,
            until: None,
            folder_id: None,
            grid_id: None,
            parent_id: None,
            sort: SortOrder::Newest,
            limit: 200,
            offset: 0,
        }
    }
}

impl LibraryQuery {
    /// Whether any filter beyond paging is set.
    pub fn is_filtered(&self) -> bool {
        let plain = LibraryQuery { limit: self.limit, offset: self.offset, sort: self.sort, ..LibraryQuery::default() };
        *self != plain
    }
}

/// The user's own notes on a model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ModelNote {
    pub model_id: RemoteId,
    pub notes: String,
    /// 0 (unrated) to 5.
    pub rating: u8,
    /// Unix milliseconds of the last generation with it.
    pub last_used: i64,
    pub uses: u64,
}

/// One spend, recorded when a job is accepted by the API.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SpendEvent {
    /// Unix milliseconds.
    pub at: i64,
    pub profile_id: String,
    /// "generate", "gem", "video" or a tool id.
    pub kind: String,
    pub model_title: String,
    pub credits: f64,
    pub gems: f64,
    pub images: u32,
}

/// Spending grouped by one key (a day "2026-12-01", a model, a kind).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UsageRow {
    pub key: String,
    pub credits: f64,
    pub gems: f64,
    pub images: u64,
    pub jobs: u64,
}

/// Spending of one model on one day (the Usage page stacks a day's bar by model).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DayModelRow {
    /// The local day, "2026-12-01".
    pub day: String,
    /// The model's title, "(no model)" for tools and other spending without one.
    pub model: String,
    pub credits: f64,
    pub gems: f64,
    pub images: u64,
    pub jobs: u64,
}

/// What `stats.usage` answers.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UsageReport {
    pub by_day: Vec<UsageRow>,
    pub by_model: Vec<UsageRow>,
    pub by_kind: Vec<UsageRow>,
    pub total: UsageRow,
    pub today: UsageRow,
    /// Every (day, model) pair with spending, by day, then biggest first.
    pub by_day_model: Vec<DayModelRow>,
}

/// Normalises a user-typed tag: trimmed, lower case, inner whitespace collapsed, at most 48 chars.
pub fn normalize_tag(tag: &str) -> Option<String> {
    let tag: String = tag.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().chars().take(48).collect();
    (!tag.is_empty()).then_some(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fall_back_from_title_to_prompt_to_kind() {
        let mut image = LibraryImage { id: ImageId(3), prompt: "x".repeat(80), ..Default::default() };
        assert!(image.display_name().ends_with('…'));
        image.title = "Sunset".into();
        assert_eq!(image.display_name(), "Sunset");
        let empty = LibraryImage { id: ImageId(4), kind: MediaKind::Upscaled, ..Default::default() };
        assert_eq!(empty.display_name(), "Upscaled #4");
    }

    #[test]
    fn tags_are_normalised_and_empty_ones_dropped() {
        assert_eq!(normalize_tag("  Golden   Hour "), Some("golden hour".to_owned()));
        assert_eq!(normalize_tag("   "), None);
    }
}
