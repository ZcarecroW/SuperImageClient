//! The composer: everything the Create page's form holds. Part of the workspace, so every change
//! is a command with undo.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::grid::GridPlan;
use crate::ids::{ImageId, RemoteId};
use crate::remote::{Model, ModelKind, number};
use crate::request::{ClassicRequest, ControlNet, DEFAULT_SAMPLER, GenerationOptions, Img2Img, MAX_COUNT};
use crate::wildcards::WildcardMode;

/// Where an input image comes from. Resolved to bytes only when a job is submitted.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "from", content = "value", rename_all = "camelCase")]
pub enum ImageRef {
    /// An image in the local library.
    Library(ImageId),
    /// A file on disk.
    File(String),
    /// An image on the web (a Supermachine result URL).
    Url(String),
}

impl ImageRef {
    pub fn describe(&self) -> String {
        match self {
            ImageRef::Library(id) => format!("Library image #{id}"),
            ImageRef::File(path) => std::path::Path::new(path).file_name().map_or_else(|| path.clone(), |name| name.to_string_lossy().into_owned()),
            ImageRef::Url(url) => url.rsplit('/').next().unwrap_or(url).to_owned(),
        }
    }
}

/// `params` of a picture as they may leave this computer (inside the file, in an export): an input
/// image from disk keeps its name and loses its folders, which name the user.
pub fn without_folders(mut params: Value) -> Value {
    fn walk(value: &mut Value) {
        match value {
            Value::Object(map) => {
                if map.get("from").and_then(Value::as_str) == Some("file")
                    && let Some(Value::String(path)) = map.get_mut("value")
                {
                    *path = path.rsplit(['/', '\\']).next().unwrap_or_default().to_owned();
                }
                map.values_mut().for_each(walk);
            }
            Value::Array(list) => list.iter_mut().for_each(walk),
            _ => {}
        }
    }
    walk(&mut params);
    params
}

/// The three ways the Create page turns the form into jobs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ComposeMode {
    /// One request (up to four images).
    #[default]
    Single,
    /// Many prompts from wildcards, and/or repeats with new seeds.
    Batch,
    /// An X/Y comparison grid.
    Grid,
}

/// A LoRA style chosen for a classic model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct StyleChoice {
    pub slug: String,
    pub name: String,
    pub trigger_words: Vec<String>,
    /// Add the trigger words to the prompt (the documented way LoRAs activate).
    pub add_trigger_words: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct CharacterChoice {
    pub name: String,
    pub embed_code: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInput {
    pub image: ImageRef,
    /// img2img: 0..1, higher changes more.
    pub strength: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlInput {
    pub image: ImageRef,
    /// canny, openpose, depth, composition, superclone.
    pub kind: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BatchSettings {
    /// How each prompt is repeated with new seeds.
    pub repeats: u32,
    pub wildcard_mode: WildcardMode,
    /// Random mode: how many prompts to draw.
    pub random_count: u32,
}

impl Default for BatchSettings {
    fn default() -> Self {
        Self { repeats: 1, wildcard_mode: WildcardMode::Matrix, random_count: 4 }
    }
}

/// The form.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Draft {
    pub model_id: Option<RemoteId>,
    pub mode: ComposeMode,
    pub prompt: String,
    pub negative_prompt: String,
    pub width: u32,
    pub height: u32,
    /// Images per request, 1-4.
    pub count: u32,
    /// `None`: a new random seed per job.
    pub seed: Option<u64>,
    /// `None`: the model's default.
    pub steps: Option<u32>,
    /// `None`: the model's default.
    pub guidance: Option<f64>,
    /// `None`: the API's default sampler.
    pub sampler: Option<String>,
    pub style: Option<StyleChoice>,
    pub character: Option<CharacterChoice>,
    pub img2img: Option<ImageInput>,
    pub controlnet: Option<ControlInput>,
    pub options: GenerationOptions,
    pub folder_id: Option<RemoteId>,
    /// Values of a premium/video model's schema fields, by field name. Image fields hold
    /// serialized [`ImageRef`]s (or a list of them).
    pub gem_values: Map<String, Value>,
    pub batch: BatchSettings,
    pub grid: GridPlan,
    /// The library image this form was loaded from (Remix): results become its family, and
    /// Supermachine links the new batch to that image's (`previousBatchId`).
    pub remix_of: Option<ImageId>,
}

impl Default for Draft {
    fn default() -> Self {
        Self {
            model_id: None,
            mode: ComposeMode::Single,
            prompt: String::new(),
            negative_prompt: String::new(),
            width: 1024,
            height: 1024,
            count: 1,
            seed: None,
            steps: None,
            guidance: None,
            sampler: None,
            style: None,
            character: None,
            img2img: None,
            controlnet: None,
            options: GenerationOptions::default(),
            folder_id: None,
            gem_values: Map::new(),
            batch: BatchSettings::default(),
            grid: GridPlan::default(),
            remix_of: None,
        }
    }
}

/// Why the form cannot be sent as it is.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum DraftError {
    #[error("Choose a model first.")]
    NoModel,
    #[error("Write a prompt first.")]
    NoPrompt,
    #[error("{model} does not offer {width} × {height}. Pick one of its sizes.")]
    UnsupportedSize { model: String, width: u32, height: u32 },
    #[error("{0} is a premium or video model; it is sent with its own form.")]
    NotClassic(String),
    #[error("\"{field}\" is required.")]
    MissingField { field: String },
}

impl Draft {
    /// The prompt as sent: the character's embed code first, then the text, then any missing
    /// LoRA trigger words.
    pub fn effective_prompt(&self, prompt: &str) -> String {
        let mut text = prompt.trim().to_owned();
        if let Some(character) = &self.character
            && !character.embed_code.is_empty()
            && !text.contains(&character.embed_code)
        {
            text = format!("{}, {text}", character.embed_code);
        }
        if let Some(style) = &self.style
            && style.add_trigger_words
        {
            let lower = text.to_lowercase();
            let missing: Vec<&str> =
                style.trigger_words.iter().map(String::as_str).filter(|word| !word.is_empty() && !lower.contains(&word.to_lowercase())).collect();
            if !missing.is_empty() {
                text = format!("{text}, {}", missing.join(", "));
            }
        }
        text.trim_matches(|c: char| c == ',' || c.is_whitespace()).to_owned()
    }

    /// Steps for `model`: the chosen value within the model's range, or its default.
    pub fn steps_for(&self, model: &Model) -> u32 {
        let range = &model.config.steps;
        let value = self.steps.map_or(range.default, f64::from);
        let value = if range.max > 0.0 { range.clamp(value) } else { value };
        if value.is_finite() && value >= 1.0 { value.round() as u32 } else { 20 }
    }

    pub fn guidance_for(&self, model: &Model) -> f64 {
        let range = &model.config.guidance;
        let value = self.guidance.unwrap_or(range.default);
        let value = if range.max > 0.0 { range.clamp(value) } else { value };
        if value.is_finite() && value > 0.0 { value } else { 7.0 }
    }

    /// The classic request for one prompt. Input images are passed in already encoded (the
    /// engine resolves [`ImageRef`]s), keyed by `"img2img"` and `"controlnet"`.
    pub fn classic_request(
        &self,
        model: &Model,
        prompt: &str,
        seed: Option<u64>,
        img2img_b64: Option<String>,
        controlnet_b64: Option<String>,
    ) -> Result<ClassicRequest, DraftError> {
        if model.kind() != ModelKind::Classic {
            return Err(DraftError::NotClassic(model.title.clone()));
        }
        let prompt = self.effective_prompt(prompt);
        if prompt.is_empty() {
            return Err(DraftError::NoPrompt);
        }
        if !model.config.resolutions.is_empty() && model.resolution(self.width, self.height).is_none() {
            return Err(DraftError::UnsupportedSize { model: model.title.clone(), width: self.width, height: self.height });
        }
        let caps = model.capabilities;
        Ok(ClassicRequest {
            model: model.title.clone(),
            prompt,
            negative_prompt: self.negative_prompt.trim().to_owned(),
            width: self.width,
            height: self.height,
            steps: self.steps_for(model),
            guidance: self.guidance_for(model),
            sampler: self.sampler.clone().filter(|sampler| !sampler.is_empty() && sampler != DEFAULT_SAMPLER),
            seed,
            count: self.count.clamp(1, MAX_COUNT),
            folder_id: self.folder_id.clone(),
            previous_batch_id: None,
            img2img: match (&self.img2img, img2img_b64) {
                (Some(input), Some(image)) if caps.img2img => Some(Img2Img { image, strength: input.strength.clamp(0.0, 1.0) }),
                _ => None,
            },
            controlnet: match (&self.controlnet, controlnet_b64) {
                (Some(input), Some(image)) if caps.controlnet => Some(ControlNet { image, module_id: 1, kind: input.kind.clone() }),
                _ => None,
            },
            options: self.options.any().then_some(self.options),
            style: self.style.as_ref().map(|style| style.slug.clone()).filter(|slug| !slug.is_empty()),
            dry_run: false,
        })
    }

    /// Moves the form onto `model`: a size it offers, steps and guidance in its range, and
    /// drops what it cannot do (LoRA, character, img2img, ControlNet).
    pub fn adapt_to(&mut self, model: &Model) {
        self.model_id = Some(model.id.clone());
        if model.kind() == ModelKind::Classic {
            if model.resolution(self.width, self.height).is_none()
                && let Some(resolution) = model.default_resolution()
            {
                self.width = resolution.width;
                self.height = resolution.height;
            }
            let caps = model.capabilities;
            if !caps.lora {
                self.style = None;
            }
            if !caps.character {
                self.character = None;
            }
            if !caps.img2img {
                self.img2img = None;
            }
            if !caps.controlnet {
                self.controlnet = None;
            }
            self.steps = self.steps.map(|steps| self.steps_for_value(model, steps));
            self.guidance = self.guidance.map(|guidance| model.config.guidance.clamp(guidance));
        } else if let Some(schema) = model.schema() {
            // Keep values that still mean something; fill the rest from the schema's defaults.
            let mut values = Map::new();
            for field in &schema.inputs {
                let kept = self.gem_values.get(&field.name).filter(|value| field.accepts(value)).cloned();
                let value = kept.or_else(|| (!field.default.is_null()).then(|| field.default.clone()));
                if let Some(value) = value {
                    values.insert(field.name.clone(), value);
                }
            }
            if let Some(field) = schema.field("positivePrompt")
                && values.get(&field.name).and_then(Value::as_str).is_none_or(str::is_empty)
                && !self.prompt.is_empty()
            {
                values.insert(field.name.clone(), Value::from(self.prompt.clone()));
            }
            self.gem_values = values;
        }
    }

    fn steps_for_value(&self, model: &Model, steps: u32) -> u32 {
        let range = &model.config.steps;
        if range.max > 0.0 { range.clamp(f64::from(steps)).round() as u32 } else { steps }
    }

    /// The images this draft would make per job.
    pub fn images_per_job(&self, model: Option<&Model>) -> u32 {
        match model.map(Model::kind) {
            Some(ModelKind::GemImage | ModelKind::Video) => {
                self.gem_values.get("numberResults").and_then(number).map_or(1, |n| n.round().clamp(1.0, 20.0) as u32)
            }
            _ => self.count.clamp(1, MAX_COUNT),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remote::{Capabilities, ModelConfig, ParamRange, Resolution};

    fn sd15() -> Model {
        Model {
            id: "m1".into(),
            title: "Supermachine General".into(),
            type_name: "diy".into(),
            capabilities: Capabilities { img2img: true, lora: true, character: true, controlnet: false },
            config: ModelConfig {
                guidance: ParamRange { default: 7.0, min: 5.0, max: 12.0, step: Some(1.0) },
                steps: ParamRange { default: 20.0, min: 20.0, max: 80.0, step: Some(5.0) },
                resolutions: vec![
                    Resolution { width: 512, height: 512, credit_cost: 1.0, ..Default::default() },
                    Resolution { width: 768, height: 768, credit_cost: 1.3, ..Default::default() },
                ],
            },
            ..Default::default()
        }
    }

    #[test]
    fn the_effective_prompt_adds_the_character_and_only_missing_trigger_words() {
        let draft = Draft {
            character: Some(CharacterChoice { name: "Anna".into(), embed_code: "anna_v1".into() }),
            style: Some(StyleChoice {
                slug: "s".into(),
                trigger_words: vec!["lineart".into(), "simple background".into()],
                add_trigger_words: true,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert_eq!(draft.effective_prompt("a fox, Lineart"), "anna_v1, a fox, Lineart, simple background");
    }

    #[test]
    fn adapting_to_a_model_lands_on_a_size_and_ranges_it_supports() {
        let mut draft = Draft {
            width: 1344,
            height: 768,
            steps: Some(5),
            guidance: Some(30.0),
            controlnet: Some(ControlInput { image: ImageRef::File("x.png".into()), kind: "canny".into() }),
            ..Default::default()
        };
        let model = sd15();
        draft.adapt_to(&model);
        assert!(model.resolution(draft.width, draft.height).is_some());
        assert_eq!(draft.steps, Some(20));
        assert_eq!(draft.guidance, Some(12.0));
        assert!(draft.controlnet.is_none(), "the model has no ControlNet");
        let request = draft.classic_request(&model, "a fox", Some(7), None, None).unwrap();
        assert_eq!((request.width, request.steps, request.seed), (draft.width, 20, Some(7)));
    }

    #[test]
    fn a_premium_form_keeps_only_what_the_next_model_understands() {
        let schema = serde_json::json!({"inputs": [
            {"name": "positivePrompt", "type": "textarea", "required": true},
            {"name": "dimensions", "type": "dropdown", "default": "1280x720", "options": [{"value": "1280x720"}, {"value": "1920x1080"}]},
            {"name": "duration", "type": "slider", "default": 5, "min": 3, "max": 8},
            {"name": "audio", "type": "boolean", "default": false},
            {"name": "numberResults", "type": "dropdown", "default": "1", "options": [{"value": "1"}, {"value": "2"}]},
            {"name": "frameImages", "type": "dropzone", "maxFiles": 2},
            {"name": "inputImage", "type": "dropzone"},
        ]});
        let model = Model { type_name: "video".into(), input_schema: serde_json::from_value(schema).unwrap(), ..Default::default() };
        let image = serde_json::json!({"from": "library", "value": 7});
        let values = serde_json::json!({
            "dimensions": "1366x768", "duration": 10, "audio": true, "numberResults": 2, "frameImages": [image, image], "inputImage": [image, image],
        });
        let mut draft = Draft { prompt: "an eagle".into(), gem_values: values.as_object().cloned().unwrap(), ..Default::default() };
        draft.adapt_to(&model);
        assert_eq!(draft.gem_values["dimensions"], "1280x720", "a size this model does not offer");
        assert_eq!(draft.gem_values["duration"], 5, "longer than this model goes");
        assert_eq!(draft.gem_values["audio"], true, "still means the same");
        assert_eq!(draft.gem_values["frameImages"].as_array().map(Vec::len), Some(2));
        assert!(!draft.gem_values.contains_key("inputImage"), "two pictures do not fit a slot for one");
        assert_eq!(draft.images_per_job(Some(&model)), 2);
        draft.gem_values.insert("numberResults".into(), "2".into());
        assert_eq!(draft.images_per_job(Some(&model)), 2, "an option may be a text");
    }

    #[test]
    fn an_unsupported_size_or_empty_prompt_is_refused_with_a_reason() {
        let model = sd15();
        let draft = Draft { width: 999, height: 999, ..Default::default() };
        assert!(matches!(draft.classic_request(&model, "x", None, None, None), Err(DraftError::UnsupportedSize { .. })));
        let draft = Draft { width: 512, height: 512, ..Default::default() };
        assert_eq!(draft.classic_request(&model, "  ", None, None, None), Err(DraftError::NoPrompt));
    }
}
