//! What the Supermachine API returns, as the API really sends it (see the `supermachine-api`
//! skill). Every struct reads leniently: missing fields take defaults, unknown fields are ignored,
//! so a new field on the server never breaks the app.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{RemoteId, optional_remote_id};

/// `GET /user`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Account {
    pub id: RemoteId,
    pub email: String,
    pub name: String,
    pub plan: String,
    pub credits: f64,
    pub gems: f64,
    pub total_credits: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Category {
    pub id: RemoteId,
    pub name: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Capabilities {
    pub img2img: bool,
    pub lora: bool,
    pub character: bool,
    pub controlnet: bool,
}

/// A numeric setting's range on a model (steps, guidance).
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ParamRange {
    pub default: f64,
    pub min: f64,
    pub max: f64,
    pub step: Option<f64>,
}

impl Default for ParamRange {
    fn default() -> Self {
        Self { default: 0.0, min: 0.0, max: 0.0, step: None }
    }
}

impl ParamRange {
    /// Whether the model lets the user change this value at all.
    pub fn is_adjustable(&self) -> bool {
        self.max > self.min
    }

    /// `value` moved into the range (the default when the range is degenerate or the value is not a number).
    pub fn clamp(&self, value: f64) -> f64 {
        if !value.is_finite() {
            return self.default;
        }
        if self.max >= self.min { value.clamp(self.min, self.max) } else { self.default }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Resolution {
    pub id: RemoteId,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub aspect_ratio: String,
    #[serde(rename = "isXL")]
    pub is_xl: bool,
    pub credit_cost: f64,
}

impl Resolution {
    /// "1024 × 768".
    pub fn size_label(&self) -> String {
        format!("{} × {}", self.width, self.height)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelConfig {
    pub guidance: ParamRange,
    pub steps: ParamRange,
    pub resolutions: Vec<Resolution>,
}

/// How a model is paid for and which endpoint generates with it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelKind {
    /// Credits, `POST /generate`, fixed form (prompt, resolution, steps …).
    #[default]
    Classic,
    /// Premium image model: gems, `POST /generate/gem`, form from its input schema.
    GemImage,
    /// Video model: gems, `POST /generate/gem`, results under `/videos`.
    Video,
}

impl ModelKind {
    pub fn label(self) -> &'static str {
        match self {
            ModelKind::Classic => "Classic",
            ModelKind::GemImage => "Premium",
            ModelKind::Video => "Video",
        }
    }

    pub fn uses_gems(self) -> bool {
        self != ModelKind::Classic
    }
}

/// One option of a dropdown or multi-select field.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FieldOption {
    pub label: String,
    /// A string or a number, as the model defines it.
    pub value: Value,
    /// Factor on the gem price when this option is chosen.
    pub gem_multiplier: Option<f64>,
}

/// The kind of control a schema field asks for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FieldKind {
    #[default]
    Text,
    Textarea,
    Number,
    Slider,
    Boolean,
    Dropdown,
    MultiSelect,
    /// One or more images, sent as base64.
    Dropzone,
    ColorPalette,
    /// A kind this build does not know; shown as a JSON text field.
    #[serde(other)]
    Unknown,
}

/// One input of a premium or video model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SchemaField {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: FieldKind,
    pub required: bool,
    pub display_name: String,
    pub description: String,
    pub default: Value,
    pub placeholder: String,
    pub order: i32,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub min_length: Option<u32>,
    pub max_length: Option<u32>,
    pub options: Vec<FieldOption>,
    pub max_files: Option<u32>,
    pub multiple: bool,
    pub accepted_formats: Vec<String>,
    pub max_file_size: Option<u64>,
}

impl SchemaField {
    /// The label to show: the display name, or the field name.
    pub fn label(&self) -> &str {
        if self.display_name.is_empty() { &self.name } else { &self.display_name }
    }

    /// Whether the field takes more than one image.
    pub fn takes_several(&self) -> bool {
        self.multiple || self.max_files.is_some_and(|max| max > 1)
    }

    /// Whether `value`, entered for another model, means something here: one of the options, a
    /// number in the range, a value of the same kind.
    pub fn accepts(&self, value: &Value) -> bool {
        if !self.options.is_empty() {
            return match value {
                Value::Array(chosen) => chosen.iter().all(|item| self.option_for(item).is_some()),
                one => self.option_for(one).is_some(),
            };
        }
        match self.kind {
            FieldKind::Number | FieldKind::Slider => {
                number(value).is_some_and(|number| self.min.is_none_or(|min| number >= min) && self.max.is_none_or(|max| number <= max))
            }
            FieldKind::Boolean => value.is_boolean(),
            FieldKind::Text | FieldKind::Textarea => value.is_string(),
            FieldKind::Dropzone => {
                let picture = |value: &Value| value.is_object() || value.as_str().is_some_and(is_picture_data);
                match value {
                    Value::Array(images) => {
                        self.takes_several() && self.max_files.is_none_or(|max| images.len() <= max as usize) && images.iter().all(picture)
                    }
                    one => picture(one),
                }
            }
            FieldKind::Dropdown | FieldKind::MultiSelect => false,
            FieldKind::ColorPalette | FieldKind::Unknown => true,
        }
    }

    /// What [`SchemaField::accepts`] takes, in words for whoever sent something else.
    pub fn expected(&self) -> String {
        if !self.options.is_empty() {
            let values: Vec<String> =
                self.options.iter().take(20).map(|option| option.value.as_str().map_or_else(|| option.value.to_string(), str::to_owned)).collect();
            return format!("one of {}{}", values.join(", "), if self.options.len() > 20 { " …" } else { "" });
        }
        match self.kind {
            FieldKind::Number | FieldKind::Slider => match (self.min, self.max) {
                (Some(min), Some(max)) => format!("a number from {min} to {max}"),
                (Some(min), None) => format!("a number of at least {min}"),
                (None, Some(max)) => format!("a number of at most {max}"),
                (None, None) => "a number".into(),
            },
            FieldKind::Boolean => "true or false".into(),
            FieldKind::Dropzone if self.takes_several() => "a list of pictures (library ids or https URLs)".into(),
            FieldKind::Dropzone => "a picture (a library id or an https URL)".into(),
            _ => "a text".into(),
        }
    }

    /// The option chosen by `value`, if this field has options.
    pub fn option_for(&self, value: &Value) -> Option<&FieldOption> {
        self.options.iter().find(|option| values_match(&option.value, value))
    }
}

/// Whether a text is a picture itself (base64, with or without a data URL in front).
fn is_picture_data(text: &str) -> bool {
    let data = text.strip_prefix("data:image/").and_then(|rest| rest.split_once(";base64,")).map_or(text, |(_, data)| data);
    data.len() >= 64 && data.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'/' | b'=' | b'\r' | b'\n'))
}

/// A form value as a number: a number, or a text that is one (dropdown options come as either).
pub fn number(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str().and_then(|text| text.trim().parse().ok())).filter(|number| number.is_finite())
}

/// Option values may be numbers in the schema and strings in a form (or the other way round).
pub fn values_match(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::String(x), Value::Number(y)) | (Value::Number(y), Value::String(x)) => x.parse::<f64>().ok() == y.as_f64(),
        _ => a == b,
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InputSchema {
    pub inputs: Vec<SchemaField>,
    pub base_cost: Option<f64>,
    pub min_cost: Option<f64>,
    pub max_cost: Option<f64>,
}

impl InputSchema {
    pub fn field(&self, name: &str) -> Option<&SchemaField> {
        self.inputs.iter().find(|field| field.name == name)
    }

    /// Fields in the order the model wants them shown.
    pub fn ordered(&self) -> Vec<&SchemaField> {
        let mut fields: Vec<&SchemaField> = self.inputs.iter().collect();
        fields.sort_by_key(|field| field.order);
        fields
    }
}

/// A generation model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Model {
    pub id: RemoteId,
    pub slug: String,
    pub title: String,
    pub description: String,
    /// `"diy"` (classic), `"image"` (premium image) or `"video"`.
    #[serde(rename = "type")]
    pub type_name: String,
    pub featured_image: Option<String>,
    pub categories: Vec<Category>,
    pub uses_gems: bool,
    pub gem_price: Option<f64>,
    pub capabilities: Capabilities,
    pub config: ModelConfig,
    pub input_schema: Option<InputSchema>,
    /// `GET /models/gems` puts the fields here instead of in `inputSchema`.
    pub inputs: Vec<SchemaField>,
}

impl Model {
    pub fn kind(&self) -> ModelKind {
        if self.type_name == "video" {
            ModelKind::Video
        } else if self.uses_gems || self.input_schema.is_some() || !self.inputs.is_empty() {
            ModelKind::GemImage
        } else {
            ModelKind::Classic
        }
    }

    /// The input schema of a premium or video model, from either place the API puts it.
    pub fn schema(&self) -> Option<InputSchema> {
        match &self.input_schema {
            Some(schema) => Some(schema.clone()),
            None if !self.inputs.is_empty() => Some(InputSchema { inputs: self.inputs.clone(), ..InputSchema::default() }),
            None => None,
        }
    }

    pub fn resolution(&self, width: u32, height: u32) -> Option<&Resolution> {
        self.config.resolutions.iter().find(|resolution| resolution.width == width && resolution.height == height)
    }

    /// The resolution a new form starts with: the first square one, else the first.
    pub fn default_resolution(&self) -> Option<&Resolution> {
        let resolutions = &self.config.resolutions;
        resolutions.iter().find(|resolution| resolution.width == resolution.height && resolution.width >= 768).or_else(|| resolutions.first())
    }

    /// Cheapest and dearest price of one image, in credits (classic) or gems.
    pub fn price_range(&self) -> Option<(f64, f64)> {
        match self.kind() {
            ModelKind::Classic => {
                let costs = self.config.resolutions.iter().map(|resolution| resolution.credit_cost);
                let min = costs.clone().fold(f64::INFINITY, f64::min);
                let max = costs.fold(f64::NEG_INFINITY, f64::max);
                (min.is_finite() && max.is_finite()).then_some((min, max))
            }
            ModelKind::GemImage | ModelKind::Video => {
                let schema = self.schema();
                let min = schema.as_ref().and_then(|schema| schema.min_cost).or(self.gem_price).filter(|price| *price > 0.0);
                let max = schema.as_ref().and_then(|schema| schema.max_cost).or(min);
                min.zip(max)
            }
        }
    }

    pub fn has_category(&self, name: &str) -> bool {
        self.categories.iter().any(|category| category.name.eq_ignore_ascii_case(name))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Strength {
    pub default: f64,
    pub min: f64,
    pub max: f64,
}

impl Default for Strength {
    fn default() -> Self {
        Self { default: 1.0, min: 0.0, max: 1.0 }
    }
}

/// A LoRA style for a model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Lora {
    pub id: RemoteId,
    pub name: String,
    pub slug: String,
    pub trigger_words: Vec<String>,
    pub featured_image: Option<String>,
    pub strength: Strength,
    pub has_negative_prompt: bool,
    /// Category names, filled in by the client: the API lists LoRAs per `categoryId` and does
    /// not name the category on the item.
    pub categories: Vec<String>,
}

/// A consistent character for a model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Character {
    pub id: RemoteId,
    pub slug: String,
    pub name: String,
    pub description: String,
    pub embed_code: String,
    pub featured_image: Option<String>,
    pub compatible_model_id: RemoteId,
    /// Category names, filled in by the client (see [`Lora::categories`]).
    pub categories: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Folder {
    pub id: RemoteId,
    pub name: String,
    pub image_count: u64,
    pub cover_url: Option<String>,
    pub created_at: String,
}

/// The order `GET /folders` lists folders in (`sortBy` and `orderBy`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FolderSort {
    /// Newest first: the API's default.
    #[default]
    Newest,
    Oldest,
    NameAscending,
    NameDescending,
}

impl FolderSort {
    pub const ALL: [FolderSort; 4] = [FolderSort::Newest, FolderSort::Oldest, FolderSort::NameAscending, FolderSort::NameDescending];

    /// The `sortBy` and `orderBy` query values.
    pub fn query(self) -> (&'static str, &'static str) {
        match self {
            FolderSort::Newest => ("createdAt", "desc"),
            FolderSort::Oldest => ("createdAt", "asc"),
            FolderSort::NameAscending => ("name", "asc"),
            FolderSort::NameDescending => ("name", "desc"),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FolderSort::Newest => "Newest first",
            FolderSort::Oldest => "Oldest first",
            FolderSort::NameAscending => "Name A-Z",
            FolderSort::NameDescending => "Name Z-A",
        }
    }
}

/// Where a remote image or video is in its life.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteStatus {
    #[default]
    Generating,
    Completed,
    Failed,
    #[serde(other)]
    Unknown,
}

/// An image in the Supermachine gallery (`GET /images`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RemoteImage {
    pub id: RemoteId,
    pub batch_id: RemoteId,
    pub url: Option<String>,
    pub status: RemoteStatus,
    pub error: Option<String>,
    pub prompt: String,
    pub negative_prompt: String,
    /// The model's slug.
    pub model: String,
    pub width: u32,
    pub height: u32,
    pub steps: Option<f64>,
    pub guidance: Option<f64>,
    pub seed: Option<u64>,
    #[serde(deserialize_with = "optional_remote_id")]
    pub folder_id: Option<RemoteId>,
    pub created_at: String,
}

/// A video in the Supermachine gallery (`GET /videos`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RemoteVideo {
    pub id: RemoteId,
    pub batch_id: RemoteId,
    pub url: Option<String>,
    pub thumbnail: Option<String>,
    pub status: RemoteStatus,
    pub error: Option<String>,
    pub prompt: String,
    /// The model's title.
    pub model: String,
    pub created_at: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Pagination {
    pub page: u32,
    pub per_page: u32,
    pub total_items: u64,
    pub total_pages: Option<u32>,
    pub has_more: Option<bool>,
}

impl Pagination {
    /// Whether a page after `page` exists.
    pub fn has_next(&self) -> bool {
        match (self.has_more, self.total_pages) {
            (Some(more), _) => more,
            (None, Some(pages)) => self.page < pages,
            (None, None) => false,
        }
    }
}

/// One page of a listing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub pagination: Pagination,
}

impl<T> Default for Page<T> {
    fn default() -> Self {
        Self { items: Vec::new(), pagination: Pagination::default() }
    }
}

/// The answer to a submitted generation or async tool.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Submitted {
    pub batch_id: RemoteId,
    pub method: String,
    #[serde(rename = "type")]
    pub type_name: String,
    pub task_id: Option<String>,
    pub tool: Option<String>,
    pub credits_cost: Option<f64>,
    pub credits_remaining: Option<f64>,
    pub gems_remaining: Option<f64>,
}

/// `dryRun: true` on `POST /generate`: what the job would cost.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DryRun {
    pub each_cost: f64,
    pub model: String,
    pub width: u32,
    pub height: u32,
    pub method: String,
    pub style: Option<Value>,
}

/// `POST /tools/image-to-prompt`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ImagePrompt {
    pub prompt: String,
    pub credits_cost: f64,
    pub credits_remaining: Option<f64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_real_classic_model_reads_and_is_priced_from_its_resolutions() {
        let json = r#"{"id":"pw77ym1w11a78vp","slug":"supermachine-general","title":"Supermachine General","type":"diy",
            "usesGems":false,"gemPrice":null,"capabilities":{"img2img":true,"lora":true,"character":true,"controlnet":true},
            "config":{"guidance":{"default":7,"max":12,"min":5,"step":1},"steps":{"default":20,"max":80,"min":20,"step":5},
            "resolutions":[{"id":"a","name":"Square (512x512)","width":512,"height":512,"aspectRatio":"Square","isXL":false,"creditCost":1},
                           {"id":"b","name":"Square (1024x1024)","width":1024,"height":1024,"aspectRatio":"Square","isXL":false,"creditCost":1.5}]},
            "somethingNew": [1,2,3]}"#;
        let model: Model = serde_json::from_str(json).unwrap();
        assert_eq!(model.kind(), ModelKind::Classic);
        assert_eq!(model.price_range(), Some((1.0, 1.5)));
        assert_eq!(model.default_resolution().map(|r| r.width), Some(1024));
    }

    #[test]
    fn gem_models_from_either_endpoint_expose_their_schema() {
        let listing: Model = serde_json::from_str(
            r#"{"type":"image","usesGems":true,"gemPrice":60,"inputSchema":{"inputs":[{"name":"positivePrompt","type":"textarea"}]}}"#,
        )
        .unwrap();
        let gems: Model = serde_json::from_str(r#"{"gemPrice":30,"inputs":[{"name":"positivePrompt","type":"textarea"},{"name":"x","type":"color_palette"},{"name":"y","type":"brand_new_kind"}]}"#).unwrap();
        assert_eq!(listing.kind(), ModelKind::GemImage);
        assert_eq!(gems.kind(), ModelKind::GemImage);
        let schema = gems.schema().unwrap();
        assert_eq!(schema.inputs[1].kind, FieldKind::ColorPalette);
        assert_eq!(schema.inputs[2].kind, FieldKind::Unknown);
    }

    #[test]
    fn option_values_match_across_number_and_text() {
        assert!(values_match(&Value::from(6), &Value::from("6")));
        assert!(values_match(&Value::from("1366x768"), &Value::from("1366x768")));
        assert!(!values_match(&Value::from(6), &Value::from(10)));
    }
}
