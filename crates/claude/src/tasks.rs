//! The prompts behind each Claude feature, their output schemas, and parsers for the answers.
//! Everything here is pure: the engine sends [`Prepared`] through a [`crate::ClaudeRunner`].

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use superimage_core::library::ModelNote;
use superimage_core::remote::{Model, ModelKind};

/// A request without its model and images: system prompt, user message, optional schema.
#[derive(Clone, Debug, PartialEq)]
pub struct Prepared {
    pub system: String,
    pub prompt: String,
    pub schema: Option<Value>,
}

/// What Claude is told about a model.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelBrief {
    pub id: String,
    pub title: String,
    pub kind: String,
    pub description: String,
    pub categories: Vec<String>,
    pub capabilities: Vec<String>,
    pub sizes: Vec<String>,
    pub price: String,
    /// How prompts for this model should be written.
    pub prompt_style: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub user_notes: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_rating: Option<u8>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
}

/// The longest model description passed on (catalog descriptions can be long).
const DESCRIPTION_CHARS: usize = 400;

/// Describes a model for Claude, with the user's own notes when there are any.
pub fn brief(model: &Model, note: Option<&ModelNote>) -> ModelBrief {
    let kind = model.kind();
    let caps = model.capabilities;
    let capabilities = [("img2img", caps.img2img), ("lora", caps.lora), ("character", caps.character), ("controlnet", caps.controlnet)]
        .into_iter()
        .filter(|(_, on)| *on)
        .map(|(name, _)| name.to_owned())
        .collect();
    let sizes = model.config.resolutions.iter().map(|resolution| format!("{}x{}", resolution.width, resolution.height)).collect();
    let price = match (kind, model.price_range()) {
        (ModelKind::Classic, Some((low, high))) => format!("{low}-{high} credits per image"),
        (_, Some((low, high))) if (low - high).abs() < 1e-9 => format!("{low} gems"),
        (_, Some((low, high))) => format!("{low}-{high} gems"),
        (_, None) => "unknown".into(),
    };
    ModelBrief {
        id: model.id.to_string(),
        title: model.title.clone(),
        kind: kind.label().to_owned(),
        description: model.description.chars().take(DESCRIPTION_CHARS).collect::<String>().trim().to_owned(),
        categories: model.categories.iter().map(|category| category.name.clone()).collect(),
        capabilities,
        sizes,
        price,
        prompt_style: prompt_style(model).to_owned(),
        user_notes: note.map(|note| note.notes.clone()).unwrap_or_default(),
        user_rating: note.map(|note| note.rating).filter(|rating| *rating > 0),
        inputs: model.schema().map(|schema| schema.inputs.iter().map(|field| field.name.clone()).collect()).unwrap_or_default(),
    }
}

/// How prompts for a model family read best.
fn prompt_style(model: &Model) -> &'static str {
    let xl = model.config.resolutions.iter().any(|resolution| resolution.is_xl) || model.has_category("SDXL");
    match model.kind() {
        ModelKind::Video => {
            "Natural language describing the shot: subject, action, camera movement, lighting, mood; mention sound or dialogue if the model makes audio."
        }
        ModelKind::GemImage => {
            "Natural, descriptive sentences (40-120 words): subject, setting, composition, lighting, style, text to render in quotes."
        }
        ModelKind::Classic if model.config.resolutions.len() <= 10 && !model.capabilities.lora && !xl => {
            "Natural descriptive sentences or rich comma-separated phrases (30-90 words); this is a modern model that follows full sentences."
        }
        ModelKind::Classic if xl => "Comma-separated phrases with the subject first, 20-60 words; quality and style terms at the end.",
        ModelKind::Classic => {
            "Stable Diffusion 1.5 style: comma-separated keywords and short phrases, subject first, under 60 words; a negative prompt helps."
        }
    }
}

fn house(style: &str) -> String {
    if style.trim().is_empty() { String::new() } else { format!("\nThe user's house style (follow it): {}\n", style.trim()) }
}

fn model_json(model: &ModelBrief) -> String {
    serde_json::to_string_pretty(model).unwrap_or_default()
}

const BASE_SYSTEM: &str = "You are the prompt specialist inside SuperImage Studio, a desktop app for the Supermachine image API. \
Write prompts in English. Be concrete and visual. Never add explanations outside the requested JSON.";

/// One prompt Claude proposed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PromptIdea {
    pub title: String,
    pub prompt: String,
    pub negative_prompt: String,
    pub notes: String,
}

/// Idea (any language, a few words) → `count` ready prompts for `model`.
pub fn ideas(idea: &str, model: &ModelBrief, count: u32, house_style: &str) -> Prepared {
    let system = format!(
        "{BASE_SYSTEM}\nTurn the user's idea into {count} distinct, ready-to-use prompts for the model below. Vary composition, \
lighting and style between them unless the idea fixes them. Follow the model's prompt style. Give a short title per prompt, \
a negative prompt only if the model is a Classic model, and a one-sentence note (e.g. which size suits it).{}\nModel:\n{}",
        house(house_style),
        model_json(model)
    );
    Prepared {
        system,
        prompt: format!("Idea: {}", idea.trim()),
        schema: Some(json!({
            "type": "object",
            "properties": {"prompts": {"type": "array", "items": {"type": "object", "properties": {
                "title": {"type": "string"}, "prompt": {"type": "string"}, "negativePrompt": {"type": "string"}, "notes": {"type": "string"}},
                "required": ["title", "prompt"]}}},
            "required": ["prompts"]
        })),
    }
}

pub fn parse_ideas(value: &Value) -> Vec<PromptIdea> {
    value
        .get("prompts")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| serde_json::from_value::<PromptIdea>(item.clone()).ok())
                .filter(|idea| !idea.prompt.trim().is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// A rewritten prompt.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Rewrite {
    pub prompt: String,
    pub negative_prompt: String,
    /// What was changed, in one or two sentences.
    pub changes: String,
}

/// Rewrites a prompt following an instruction ("more detail", "shorter", "as a watercolor", "for Flux").
pub fn enhance(prompt: &str, negative: &str, instruction: &str, model: &ModelBrief, house_style: &str) -> Prepared {
    let instruction =
        if instruction.trim().is_empty() { "Make it richer and more precise without changing the subject." } else { instruction.trim() };
    Prepared {
        system: format!(
            "{BASE_SYSTEM}\nRewrite the user's prompt as instructed, keeping what they clearly want. Follow the model's prompt style. \
Keep the negative prompt (improve it only for Classic models; leave it empty for others). Say briefly what you changed.{}\nModel:\n{}",
            house(house_style),
            model_json(model)
        ),
        prompt: format!("Instruction: {instruction}\n\nPrompt:\n{}\n\nNegative prompt:\n{}", prompt.trim(), negative.trim()),
        schema: Some(json!({"type": "object", "properties": {
            "prompt": {"type": "string"}, "negativePrompt": {"type": "string"}, "changes": {"type": "string"}}, "required": ["prompt", "changes"]})),
    }
}

pub fn parse_rewrite(value: &Value) -> Option<Rewrite> {
    serde_json::from_value::<Rewrite>(value.clone()).ok().filter(|rewrite| !rewrite.prompt.trim().is_empty())
}

/// Translates text into English, keeping prompt syntax (`{a|b}`, `__list__`, weights) intact.
pub fn translate(text: &str) -> Prepared {
    Prepared {
        system: "Translate the user's image prompt into natural English for an image generator. Keep the meaning, names and any \
syntax such as {a|b}, __name__, (word:1.2) exactly. If it is already English, return it unchanged."
            .into(),
        prompt: text.to_owned(),
        schema: Some(
            json!({"type": "object", "properties": {"text": {"type": "string"}, "sourceLanguage": {"type": "string"}}, "required": ["text"]}),
        ),
    }
}

pub fn parse_translation(value: &Value) -> Option<String> {
    value.get("text").and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

/// Claude's opinion of a result.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Critique {
    /// 1-10: how well the image matches the intent.
    pub score: u8,
    pub summary: String,
    pub problems: Vec<String>,
    pub suggestions: Vec<String>,
    /// The prompt to try next.
    pub prompt: String,
    pub negative_prompt: String,
    /// Settings advice (size, guidance, model …), if any.
    pub settings_advice: String,
}

/// Compares an image (attached by the caller) with what the user wanted.
pub fn critique(intent: &str, prompt: &str, negative: &str, model: &ModelBrief, settings: &str) -> Prepared {
    let intent = if intent.trim().is_empty() { "(not given: judge against the prompt)" } else { intent.trim() };
    Prepared {
        system: format!(
            "{BASE_SYSTEM}\nYou review a generated image. Compare it honestly with the user's intent and the prompt that made it. \
Score 1-10, name concrete problems (anatomy, composition, wrong details, style), give actionable suggestions, and write an \
improved prompt for the same model that fixes them.\nModel:\n{}",
            model_json(model)
        ),
        prompt: format!("Intent: {intent}\n\nPrompt used:\n{}\n\nNegative prompt:\n{}\n\nSettings: {settings}", prompt.trim(), negative.trim()),
        schema: Some(json!({"type": "object", "properties": {
            "score": {"type": "integer", "minimum": 1, "maximum": 10}, "summary": {"type": "string"},
            "problems": {"type": "array", "items": {"type": "string"}}, "suggestions": {"type": "array", "items": {"type": "string"}},
            "prompt": {"type": "string"}, "negativePrompt": {"type": "string"}, "settingsAdvice": {"type": "string"}},
            "required": ["score", "summary", "prompt"]})),
    }
}

pub fn parse_critique(value: &Value) -> Option<Critique> {
    let mut critique: Critique = serde_json::from_value(value.clone()).ok()?;
    critique.score = critique.score.clamp(1, 10);
    Some(critique)
}

/// A title and tags for a library image.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Tagging {
    pub title: String,
    pub tags: Vec<String>,
    pub description: String,
}

/// Titles and tags an image (attached by the caller). Reusing existing tags keeps the library tidy.
pub fn tagging(prompt: &str, existing_tags: &[String]) -> Prepared {
    let known = if existing_tags.is_empty() { "none yet".to_owned() } else { existing_tags.iter().take(150).cloned().collect::<Vec<_>>().join(", ") };
    Prepared {
        system: "You catalogue images for a personal library. Give a short title (2-6 words, no quotes), 4-10 lowercase tags \
(subject, setting, style, colours, mood; prefer tags from the existing list when they fit), and a one-sentence description."
            .into(),
        prompt: format!("Prompt that made the image (may be empty): {}\nExisting tags: {known}", prompt.trim()),
        schema: Some(json!({"type": "object", "properties": {
            "title": {"type": "string"}, "tags": {"type": "array", "items": {"type": "string"}}, "description": {"type": "string"}},
            "required": ["title", "tags"]})),
    }
}

pub fn parse_tagging(value: &Value) -> Option<Tagging> {
    serde_json::from_value::<Tagging>(value.clone()).ok().filter(|tagging| !tagging.title.trim().is_empty() || !tagging.tags.is_empty())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Recommendation {
    pub model_id: String,
    pub title: String,
    pub why: String,
    pub tips: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Advice {
    pub summary: String,
    pub recommendations: Vec<Recommendation>,
}

/// "Which model for …?" over the catalog (with the user's notes and ratings).
pub fn advisor(goal: &str, models: &[ModelBrief]) -> Prepared {
    let catalog: Vec<Value> = models
        .iter()
        .map(|model| {
            json!({"id": model.id, "title": model.title, "kind": model.kind, "categories": model.categories, "price": model.price,
                   "capabilities": model.capabilities, "about": model.description.chars().take(160).collect::<String>(),
                   "userNotes": model.user_notes, "userRating": model.user_rating})
        })
        .collect();
    Prepared {
        system: "You advise which image or video models to use, choosing only from the catalog given. Recommend 1-4 models, best \
first, with the reason in one or two sentences and practical tips (size, prompt style, settings). Weigh price against quality, \
and respect the user's own ratings and notes."
            .into(),
        prompt: format!("Goal: {}\n\nCatalog:\n{}", goal.trim(), serde_json::to_string(&catalog).unwrap_or_default()),
        schema: Some(json!({"type": "object", "properties": {"summary": {"type": "string"}, "recommendations": {"type": "array", "items": {
            "type": "object", "properties": {"modelId": {"type": "string"}, "title": {"type": "string"}, "why": {"type": "string"}, "tips": {"type": "string"}},
            "required": ["modelId", "title", "why"]}}}, "required": ["recommendations"]})),
    }
}

pub fn parse_advice(value: &Value) -> Option<Advice> {
    serde_json::from_value::<Advice>(value.clone()).ok().filter(|advice| !advice.recommendations.is_empty())
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Shot {
    pub title: String,
    pub prompt: String,
    pub notes: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Storyboard {
    pub title: String,
    /// The shared look, repeated in every prompt.
    pub style_guide: String,
    pub negative_prompt: String,
    pub shots: Vec<Shot>,
}

/// Plans a consistent series of images.
pub fn storyboard(story: &str, shots: u32, model: &ModelBrief, style_notes: &str, house_style: &str) -> Prepared {
    Prepared {
        system: format!(
            "{BASE_SYSTEM}\nPlan a series of {shots} images that read as one set: the same characters (describe them identically in \
every prompt), the same style, lighting and palette. Write a short style guide, then one complete, self-contained prompt per \
shot (each prompt must repeat the character and style descriptions, because every image is generated separately).{}\nModel:\n{}",
            house(house_style),
            model_json(model)
        ),
        prompt: format!(
            "Story or brief:\n{}\n\nStyle wishes: {}",
            story.trim(),
            if style_notes.trim().is_empty() { "your choice" } else { style_notes.trim() }
        ),
        schema: Some(json!({"type": "object", "properties": {
            "title": {"type": "string"}, "styleGuide": {"type": "string"}, "negativePrompt": {"type": "string"},
            "shots": {"type": "array", "items": {"type": "object", "properties": {"title": {"type": "string"}, "prompt": {"type": "string"}, "notes": {"type": "string"}},
                "required": ["title", "prompt"]}}}, "required": ["title", "shots"]})),
    }
}

pub fn parse_storyboard(value: &Value) -> Option<Storyboard> {
    serde_json::from_value::<Storyboard>(value.clone()).ok().filter(|board| !board.shots.is_empty())
}

/// One message of the chat sidebar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMessage {
    /// "user" or "assistant".
    pub role: String,
    pub text: String,
}

/// The longest transcript passed on, in messages; older ones are dropped.
const CHAT_HISTORY: usize = 30;

/// The chat sidebar: the whole (recent) transcript plus what the user is working on.
pub fn chat(history: &[ChatMessage], context: &str) -> Prepared {
    let start = history.len().saturating_sub(CHAT_HISTORY);
    let transcript: Vec<String> = history[start..].iter().map(|message| format!("{}: {}", message.role.to_uppercase(), message.text)).collect();
    Prepared {
        system: format!(
            "You are the assistant inside SuperImage Studio, a desktop app for generating images with the Supermachine API. Help \
with prompts, models, settings and creative direction. Be brief and practical. When you propose a prompt, put it alone in a \
fenced code block marked `prompt` so the app can offer a button to use it.\n\nWhat the user is working on:\n{context}"
        ),
        prompt: transcript.join("\n\n"),
        schema: None,
    }
}

/// Prompts proposed in a chat answer: the contents of ```prompt fenced blocks.
pub fn prompts_in(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find("```prompt") {
        let after = &rest[start + "```prompt".len()..];
        let Some(end) = after.find("```") else { break };
        let prompt = after[..end].trim();
        if !prompt.is_empty() {
            found.push(prompt.to_owned());
        }
        rest = &after[end + 3..];
    }
    found
}

/// The creative director agent's instructions. It works through the SuperImage MCP tools.
pub fn director(goal: &str, budget_credits: f64, max_images: u32, models: &[ModelBrief], allow_review: bool) -> Prepared {
    let review = if allow_review {
        "After each batch, look at the results with the `view_image` tool (generate_image also returns small previews) and judge them against the goal before deciding the next step."
    } else {
        "You cannot look at images in this run; judge by the prompts and settings, and vary them deliberately."
    };
    let catalog: Vec<Value> = models
        .iter()
        .map(|model| json!({"id": model.id, "title": model.title, "kind": model.kind, "price": model.price, "style": model.prompt_style}))
        .collect();
    Prepared {
        system: format!(
            "You are the creative director inside SuperImage Studio. You reach the user's Supermachine account through the \
`superimage` MCP tools. Work towards the goal in rounds: plan, generate a few images (check prices with `estimate_cost`; `list_models` and `get_model` tell you sizes and styles), wait for them, \
review, refine. Hard limits: spend at most {budget} credits and make at most {max_images} images in total; the tools refuse \
anything beyond. Prefer classic credit models unless the goal needs a premium model. {review} Rate the images you consider \
good (4-5 stars) with `rate_images` and tag them \"director\" with `tag_images`. Finish with a short report: what you made, the best image ids, \
and the prompts that worked.\n\nModels you may use:\n{catalog}",
            budget = superimage_core::cost::amount(budget_credits),
            catalog = serde_json::to_string(&catalog).unwrap_or_default()
        ),
        prompt: format!("Goal: {}", goal.trim()),
        schema: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ideas_parse_and_skip_empty_prompts() {
        let value = json!({"prompts": [{"title": "A", "prompt": "a fox", "negativePrompt": "blur"}, {"title": "B", "prompt": "  "}, {"bad": 1}]});
        let ideas = parse_ideas(&value);
        assert_eq!(ideas.len(), 1);
        assert_eq!(ideas[0].negative_prompt, "blur");
    }

    #[test]
    fn chat_answers_yield_their_fenced_prompts() {
        let text = "Try this:\n```prompt\na red fox, watercolor\n```\nor\n```prompt\n\n```\n```prompt\nan owl";
        assert_eq!(prompts_in(text), vec!["a red fox, watercolor".to_owned()]);
    }

    #[test]
    fn a_model_brief_tells_the_prompt_style_of_its_family() {
        let sd15: Model = serde_json::from_value(json!({"title": "Old", "type": "diy", "capabilities": {"lora": true},
            "config": {"resolutions": [{"width": 512, "height": 512, "creditCost": 1}]}}))
        .unwrap();
        let premium: Model = serde_json::from_value(json!({"title": "New", "type": "image", "usesGems": true, "gemPrice": 60})).unwrap();
        assert!(brief(&sd15, None).prompt_style.contains("1.5"));
        assert!(brief(&premium, None).prompt_style.contains("sentences"));
        assert_eq!(brief(&premium, None).price, "60 gems");
    }

    #[test]
    fn a_critique_score_is_kept_in_range() {
        let critique = parse_critique(&json!({"score": 42, "summary": "ok", "prompt": "p"})).unwrap();
        assert_eq!(critique.score, 10);
    }
}
