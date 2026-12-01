//! What the app sends to the API. Images travel as base64 text (without a data-URI prefix).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::ids::RemoteId;

/// The largest number of images one classic request may ask for.
pub const MAX_COUNT: u32 = 4;
/// Upscale factors the API accepts.
pub const UPSCALE_FACTORS: [f64; 6] = [1.5, 2.0, 2.5, 3.0, 3.5, 4.0];
/// Upscaler models the API accepts.
pub const UPSCALERS: [&str; 2] = ["R-ESRGAN 4x+", "R-ESRGAN 4x+ Anime6B"];
/// ControlNet guidance types as documented. The API refuses every documented ControlNet request
/// ("no matching generation method"; see the `supermachine-api` skill), so the app does not
/// offer it; the type stays so it can be switched on when the API documents its module ids.
pub const CONTROLNET_TYPES: [&str; 5] = ["canny", "openpose", "depth", "composition", "superclone"];
/// Whether ControlNet requests are sent at all (see [`CONTROLNET_TYPES`]).
pub const CONTROLNET_AVAILABLE: bool = false;
/// The sampler the API uses when none is given.
pub const DEFAULT_SAMPLER: &str = "Restart";
/// The samplers Supermachine offers (its web app's list). The API does not check the name, so a
/// name outside this list would be ignored without an error.
pub const SAMPLERS: [&str; 14] = [
    "Restart",
    "Euler a",
    "Euler",
    "LMS",
    "Heun",
    "DPM2",
    "DPM2 a",
    "DPM++ 2S a",
    "DPM++ 2M",
    "LMS Karras",
    "DPM2 Karras",
    "DPM2 a Karras",
    "DPM++ 2M Karras",
    "DPM++ 2S a Karras",
];

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Img2Img {
    pub image: String,
    /// 0 to 1: higher changes more.
    pub strength: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ControlNet {
    pub image: String,
    pub module_id: u32,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct GenerationOptions {
    pub tiling: bool,
    pub face_enhance: bool,
    pub prompt_enhance: bool,
}

impl GenerationOptions {
    pub fn any(&self) -> bool {
        self.tiling || self.face_enhance || self.prompt_enhance
    }
}

/// `POST /generate`: a classic (credit) model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClassicRequest {
    /// The model's title, which is how this endpoint names models.
    pub model: String,
    pub prompt: String,
    #[serde(skip_serializing_if = "String::is_empty", default)]
    pub negative_prompt: String,
    pub width: u32,
    pub height: u32,
    pub steps: u32,
    pub guidance: f64,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub sampler: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub seed: Option<u64>,
    pub count: u32,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub folder_id: Option<RemoteId>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub previous_batch_id: Option<RemoteId>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub img2img: Option<Img2Img>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub controlnet: Option<ControlNet>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub options: Option<GenerationOptions>,
    /// A LoRA slug (undocumented; see the `supermachine-api` skill).
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub style: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub dry_run: bool,
}

/// `POST /generate/gem`: a premium image model or a video model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GemRequest {
    pub model_id: RemoteId,
    pub form_values: Map<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub folder_id: Option<RemoteId>,
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub previous_task_id: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not", default)]
    pub dry_run: bool,
}

/// The image tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolKind {
    ImageToPrompt,
    RemoveBackground,
    FaceSwap,
    Upscale,
    Instruct,
    FluxImg2Img,
}

impl ToolKind {
    pub const ALL: [ToolKind; 6] =
        [ToolKind::Upscale, ToolKind::RemoveBackground, ToolKind::Instruct, ToolKind::FluxImg2Img, ToolKind::FaceSwap, ToolKind::ImageToPrompt];

    pub fn label(self) -> &'static str {
        match self {
            ToolKind::ImageToPrompt => "Image to prompt",
            ToolKind::RemoveBackground => "Remove background",
            ToolKind::FaceSwap => "Face swap",
            ToolKind::Upscale => "Upscale",
            ToolKind::Instruct => "Edit with instructions",
            ToolKind::FluxImg2Img => "Reimagine (Flux)",
        }
    }

    /// A sentence for the "i" hint.
    pub fn help(self) -> &'static str {
        match self {
            ToolKind::ImageToPrompt => "Describes an image as a text prompt you can reuse. Returns at once.",
            ToolKind::RemoveBackground => "Cuts out the subject and makes the background transparent (PNG).",
            ToolKind::FaceSwap => "Puts the face from one image onto the person in another. Works best with clear, front-facing faces.",
            ToolKind::Upscale => {
                "Enlarges an image up to 4× with AI detail. Face enhance improves portraits; use the Anime upscaler for illustrations."
            }
            ToolKind::Instruct => "Changes an image the way you describe (\"make it sunset\", \"add a hat\") while keeping its composition.",
            ToolKind::FluxImg2Img => "Redraws an image with the Flux model. Low denoise keeps the original, high denoise reimagines it.",
        }
    }

    /// API path below `/v1`.
    pub fn path(self) -> &'static str {
        match self {
            ToolKind::ImageToPrompt => "tools/image-to-prompt",
            ToolKind::RemoveBackground => "tools/remove-background",
            ToolKind::FaceSwap => "tools/faceswap",
            ToolKind::Upscale => "tools/upscale",
            ToolKind::Instruct => "tools/instruct",
            ToolKind::FluxImg2Img => "tools/flux-img2img",
        }
    }

    /// Price in credits.
    pub fn cost(self) -> f64 {
        match self {
            ToolKind::ImageToPrompt => 0.4,
            _ => 2.0,
        }
    }

    /// Whether the answer comes at once (no batch to poll).
    pub fn is_sync(self) -> bool {
        self == ToolKind::ImageToPrompt
    }

    /// Whether the tool needs a second image (the face).
    pub fn needs_second_image(self) -> bool {
        self == ToolKind::FaceSwap
    }
}

/// One tool call. `image` (and `second_image` for face swap: the face) are base64.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolRequest {
    pub tool: ToolKind,
    pub image: String,
    #[serde(default)]
    pub second_image: Option<String>,
    /// Tool settings: `upscaler`, `factor`, `faceEnhance`, `instruction`, `prompt`, `autoPrompt`, `denoise`.
    #[serde(default)]
    pub settings: Map<String, Value>,
    #[serde(default)]
    pub folder_id: Option<RemoteId>,
}

impl ToolRequest {
    /// The JSON body the endpoint expects.
    pub fn body(&self) -> Value {
        let mut body = Map::new();
        match self.tool {
            ToolKind::FaceSwap => {
                body.insert("targetImage".into(), Value::from(self.image.clone()));
                body.insert("faceImage".into(), Value::from(self.second_image.clone().unwrap_or_default()));
            }
            _ => {
                body.insert("image".into(), Value::from(self.image.clone()));
            }
        }
        let allowed: &[&str] = match self.tool {
            ToolKind::Upscale => &["upscaler", "factor", "faceEnhance"],
            ToolKind::Instruct => &["instruction"],
            ToolKind::FluxImg2Img => &["prompt", "autoPrompt", "denoise"],
            ToolKind::ImageToPrompt | ToolKind::RemoveBackground | ToolKind::FaceSwap => &[],
        };
        for key in allowed {
            if let Some(value) = self.settings.get(*key) {
                body.insert((*key).to_owned(), value.clone());
            }
        }
        if let Some(folder) = &self.folder_id
            && !self.tool.is_sync()
        {
            body.insert("folderId".into(), Value::from(folder.0.clone()));
        }
        Value::Object(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn face_swap_names_its_two_images_as_the_api_does_and_drops_foreign_settings() {
        let mut settings = Map::new();
        settings.insert("factor".into(), Value::from(2.0));
        let request = ToolRequest { tool: ToolKind::FaceSwap, image: "TARGET".into(), second_image: Some("FACE".into()), settings, folder_id: None };
        let body = request.body();
        assert_eq!(body["targetImage"], "TARGET");
        assert_eq!(body["faceImage"], "FACE");
        assert!(body.get("factor").is_none());
    }

    #[test]
    fn a_classic_request_leaves_out_what_was_not_set() {
        let request = ClassicRequest {
            model: "M".into(),
            prompt: "p".into(),
            width: 512,
            height: 512,
            steps: 20,
            guidance: 7.0,
            count: 1,
            ..Default::default()
        };
        let body = serde_json::to_value(&request).unwrap();
        for absent in ["seed", "img2img", "style", "dryRun", "negativePrompt"] {
            assert!(body.get(absent).is_none(), "{absent} should be absent");
        }
    }
}
