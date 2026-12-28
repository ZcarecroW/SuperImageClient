//! One job of the queue in full (`queue.get`), sending it again (`queue.runAgain`) and loading
//! its settings into the form (`draft.fromJob`). The Queue page's details panel, the CLI and the
//! MCP server read the same record.

use serde_json::{Map, Value, json};
use superimage_core::workspace::{Preset, PresetScope};
use superimage_core::{ComposeMode, Draft, Job, JobId, JobRequest, JobState, now_millis};

use super::{CommandSpec, Params, always, needs_key};
use crate::{CommandError, Session};

pub const QUEUE_GET: &str = "queue.get";
pub const QUEUE_RUN_AGAIN: &str = "queue.runAgain";
pub const DRAFT_FROM_JOB: &str = "draft.fromJob";

const fn spec(id: &'static str, label: &'static str, group: &'static str, help: &'static str, params: &'static str, run: super::Run) -> CommandSpec {
    CommandSpec { id, label, group, help, shortcut: None, params, query: false, spends: false, enabled: always, run }
}

pub(crate) const SPECS: &[CommandSpec] = &[
    CommandSpec {
        query: true,
        ..spec(
            QUEUE_GET,
            "Job details",
            "Queue",
            "One job in full: prompt, model, parameters, estimated and charged cost, when it was queued, started and finished, its error with a plain reason, and its pictures.",
            "{id}",
            get,
        )
    },
    CommandSpec {
        spends: true,
        enabled: needs_key,
        ..spec(
            QUEUE_RUN_AGAIN,
            "Run job again",
            "Queue",
            "Queues a copy of a job with the same request (model, prompt, settings, seed as it was); the original stays listed. Above the confirmation threshold it answers NEEDS_CONFIRMATION; run again with confirm: true.",
            "{id, confirm?}",
            run_again,
        )
    },
    spec(
        DRAFT_FROM_JOB,
        "Load job into Create",
        "Create",
        "Loads the settings a job was made with into the form (scope: everything, settings or prompt). Tool jobs have none; load their picture instead.",
        "{id, scope?}",
        from_job,
    ),
];

fn job_param(session: &Session, p: &Params<'_>) -> Result<Job, CommandError> {
    let id = JobId(p.opt_u64("id")?.ok_or(CommandError::BadParam { command: p.command, name: "id", expected: "a job id" })?);
    session.job(id).ok_or_else(|| CommandError::NotFound(format!("There is no job {id} in the queue.")))
}

fn get(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let job = job_param(session, &Params::new(QUEUE_GET, params))?;
    Ok(details(&job, now_millis()))
}

/// Everything about one job, as `queue.get` answers it: the stored record under `job` and the
/// facts derived from it beside.
pub fn details(job: &Job, now: i64) -> Value {
    let (images, text, error) = match &job.state {
        JobState::Done { images, text } => (images.clone(), text.clone(), None),
        JobState::Failed { error } => (Vec::new(), None, Some(error.clone())),
        _ => (Vec::new(), None, None),
    };
    let parameters: Map<String, Value> = parameters(job).into_iter().map(|(name, value)| (name, Value::from(value))).collect();
    json!({
        "id": job.id,
        "status": job.state.label(),
        "label": job.label,
        "model": job.model_title,
        "modelId": job.model_id,
        "prompt": prompt(job),
        "negativePrompt": negative_prompt(job),
        "parameters": parameters,
        "estimate": job.estimate,
        "charged": job.timing.charged,
        "queuedAt": job.created_at,
        "startedAt": job.timing.started_at,
        "finishedAt": job.timing.finished_at,
        "waitedMs": job.timing.waited_ms(job.created_at),
        "tookMs": job.timing.took_ms(now),
        "error": error,
        "reason": error.as_deref().map(failure_reason),
        "images": images,
        "text": text,
        "canCancel": job.cancellable(),
        "canRetry": matches!(job.state, JobState::Failed { .. } | JobState::Cancelled),
        "hasSettings": stored_draft(job).is_some(),
        "job": job,
    })
}

/// The prompt the job sent (with style trigger words and character codes), else the one typed.
pub fn prompt(job: &Job) -> String {
    let text = |key: &str| job.params.get(key).and_then(Value::as_str).filter(|text| !text.trim().is_empty()).map(str::to_owned);
    match &job.request {
        JobRequest::Classic { request, .. } if !request.prompt.trim().is_empty() => request.prompt.clone(),
        JobRequest::Gem { request, .. } => {
            request.form_values.get("positivePrompt").and_then(Value::as_str).map(str::to_owned).or_else(|| text("prompt")).unwrap_or_default()
        }
        JobRequest::Tool { request, .. } => {
            // A tool's own words (the instruction, Flux's prompt) say more than the source's prompt.
            let own = ["instruction", "prompt"]
                .iter()
                .find_map(|key| request.settings.get(*key).and_then(Value::as_str).filter(|text| !text.trim().is_empty()).map(str::to_owned));
            own.or_else(|| text("prompt")).unwrap_or_default()
        }
        JobRequest::Classic { .. } => text("prompt").unwrap_or_default(),
    }
}

/// What the job asked to avoid (classic models only).
pub fn negative_prompt(job: &Job) -> String {
    match &job.request {
        JobRequest::Classic { request, .. } => request.negative_prompt.clone(),
        _ => String::new(),
    }
}

/// The job's parameters as labelled values, in reading order (size first, options last).
pub fn parameters(job: &Job) -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = Vec::new();
    let mut push = |label: &str, value: String| rows.push((label.to_owned(), value));
    let named = |key: &str| job.params.get(key).and_then(|value| value.get("name")).and_then(Value::as_str).map(str::to_owned);
    match &job.request {
        JobRequest::Classic { request, img2img, .. } => {
            push("Size", format!("{} × {}", request.width, request.height));
            push("Images", request.count.to_string());
            push("Seed", request.seed.map_or_else(|| "random".to_owned(), |seed| seed.to_string()));
            push("Steps", request.steps.to_string());
            push("Guidance", superimage_core::cost::amount(request.guidance));
            push("Sampler", request.sampler.clone().unwrap_or_else(|| "model default".to_owned()));
            if let Some(style) = named("style").or_else(|| request.style.clone()) {
                push("Style", style);
            }
            if let Some(character) = named("character") {
                push("Character", character);
            }
            if let (Some(source), Some(input)) = (img2img, &request.img2img) {
                push("Start image", format!("{} · strength {}", source.describe(), superimage_core::cost::amount(input.strength)));
            }
            if let Some(options) = request.options.as_ref().filter(|options| options.any()) {
                let on: Vec<&str> = [(options.tiling, "tiling"), (options.face_enhance, "face enhance"), (options.prompt_enhance, "prompt enhance")]
                    .into_iter()
                    .filter_map(|(on, name)| on.then_some(name))
                    .collect();
                push("Options", on.join(", "));
            }
            if let Some(folder) = &request.folder_id {
                push("Cloud folder", folder.to_string());
            }
        }
        JobRequest::Gem { request, video } => {
            push("Kind", if *video { "Video (gems)" } else { "Premium image (gems)" }.to_owned());
            push("Images", job.expected.to_string());
            for (name, value) in &request.form_values {
                if name == "positivePrompt" {
                    continue;
                }
                push(&field_label(name), value_text(value));
            }
            if let Some(folder) = &request.folder_id {
                push("Cloud folder", folder.to_string());
            }
        }
        JobRequest::Tool { request, image, second_image } => {
            push("Tool", request.tool.label().to_owned());
            push("Picture", image.describe());
            if let Some(second) = second_image {
                push("Face from", second.describe());
            }
            for (name, value) in &request.settings {
                if matches!(name.as_str(), "instruction" | "prompt") {
                    continue;
                }
                push(&field_label(name), value_text(value));
            }
        }
    }
    rows
}

/// A readable label for a form or tool field: known ones spelled out, others split at their
/// capitals ("guidanceScale" → "Guidance scale").
fn field_label(name: &str) -> String {
    match name {
        "numberResults" => return "Number of results".to_owned(),
        "negativePrompt" => return "Avoid".to_owned(),
        "autoPrompt" => return "Automatic prompt".to_owned(),
        _ => {}
    }
    let mut label = String::new();
    for (index, c) in name.chars().enumerate() {
        if index == 0 {
            label.extend(c.to_uppercase());
        } else if c.is_uppercase() {
            label.push(' ');
            label.extend(c.to_lowercase());
        } else if c == '_' {
            label.push(' ');
        } else {
            label.push(c);
        }
    }
    label
}

/// A form value as text: numbers without trailing zeros, yes and no, pictures by name.
fn value_text(value: &Value) -> String {
    if let Ok(image) = serde_json::from_value::<superimage_core::ImageRef>(value.clone()) {
        return image.describe();
    }
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(true) => "yes".to_owned(),
        Value::Bool(false) => "no".to_owned(),
        Value::Number(number) => number.as_f64().map_or_else(|| number.to_string(), superimage_core::cost::amount),
        Value::Array(items) => items.iter().map(value_text).collect::<Vec<_>>().join(", "),
        Value::Null => "—".to_owned(),
        Value::Object(_) => value.to_string(),
    }
}

/// Why a job failed, in plain words with what to do next. `error` is the job's error text.
pub fn failure_reason(error: &str) -> &'static str {
    let lower = error.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|needle| lower.contains(needle));
    if has(&["app closed while this job was being sent"]) {
        "The app closed while it sent this job, so it cannot tell whether Supermachine took it. Look in the cloud gallery before you retry, or you may pay twice."
    } else if has(&["may still have been charged"]) {
        "No answer came back, so the app cannot tell whether Supermachine took the job. Look in the cloud gallery before you retry, or you may pay twice."
    } else if has(&["was removed from the app"]) {
        "The account this job belonged to is no longer in the app. Retry makes it with the account in use now."
    } else if has(&["fetching the result stopped"]) {
        "Something went wrong in the app while it fetched the result. The pictures should be in the cloud gallery: import them from there instead of paying again."
    } else if has(&["not enough credits", "not enough gems", "insufficient"]) {
        "The account did not have enough credits or gems when the job was sent. Nothing was charged. Top up on supermachine.art, then retry."
    } else if has(&["rejected the api key", "no api key"]) {
        "Supermachine did not accept the API key. Check it in Settings, then retry. Nothing was charged."
    } else if has(&["no api access"]) {
        "This Supermachine plan has no API access. Nothing was charged."
    } else if has(&["model not found", "does not offer"]) {
        "Supermachine does not offer this model through its API right now. Nothing was charged. Load the job into Create and choose another model."
    } else if has(&["sizes it offers", "resolution"]) {
        "The model does not make pictures at this size. Nothing was charged. Load the job into Create and pick one of the sizes the model offers."
    } else if has(&["did not finish within"]) {
        "Supermachine took longer than the time limit in Settings. The pictures may still arrive in the cloud gallery: look there before you retry."
    } else if has(&["gave up checking"]) {
        "The app could not ask Supermachine about this job for too long. The pictures may be in the cloud gallery: look there before you retry."
    } else if has(&["couldn't download the result"]) {
        "Supermachine made the pictures but the download failed. They are in the cloud gallery; import them from there instead of paying again."
    } else if has(&["couldn't read", "larger than allowed"]) {
        "An input picture could not be read: it was moved, deleted or is too large. Nothing was charged. Pick the picture again, then retry."
    } else if has(&["too many requests"]) {
        "Supermachine's per-minute limit was used up and the retries ran out. Nothing was charged. Retry in a minute."
    } else if has(&["couldn't reach supermachine"]) {
        "The app could not reach Supermachine (no internet, a firewall, or Supermachine is down). Check the connection, then retry."
    } else if has(&["nsfw", "safety", "moderation", "inappropriate", "content policy"]) {
        "Supermachine's content filter refused the prompt or the picture. Change the wording, then try again."
    } else if has(&["had a problem (http"]) {
        "Supermachine had a server problem. It may or may not have taken the job: look in the cloud gallery before you retry."
    } else if has(&["failed without a reason"]) {
        "Supermachine failed the job without saying why. It refunds jobs it fails; retrying often works."
    } else {
        "Supermachine or the app reported the error above. Retry, or load the job into Create to change its settings first."
    }
}

fn run_again(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(QUEUE_RUN_AGAIN, params);
    let confirmed = p.bool_or("confirm", false)?;
    let job = job_param(session, &p)?;
    super::generate::guard(session, QUEUE_RUN_AGAIN, &job.estimate, confirmed)?;
    let mut copy = session.renewed(&job);
    // A copy stands alone: it is not part of the batch or grid sheet the original belonged to.
    copy.group = None;
    copy.grid = None;
    let estimate = copy.estimate.clone();
    let ids = session.queue_jobs(vec![copy]);
    Ok(json!({ "jobs": ids, "estimate": estimate, "from": job.id }))
}

/// The form a job was made with: the stored form (with the job's own prompt and seed), else one
/// rebuilt from a classic request. Tool jobs have none.
pub fn stored_draft(job: &Job) -> Option<Draft> {
    let stored: Option<Draft> = job.params.get("draft").and_then(|draft| serde_json::from_value(draft.clone()).ok());
    let mut draft = match (&job.request, stored) {
        (JobRequest::Tool { .. }, _) => return None,
        (_, Some(draft)) => draft,
        (JobRequest::Classic { request, .. }, None) => Draft {
            model_id: job.model_id.clone(),
            prompt: request.prompt.clone(),
            negative_prompt: request.negative_prompt.clone(),
            width: request.width,
            height: request.height,
            count: request.count,
            seed: request.seed,
            steps: Some(request.steps),
            guidance: Some(request.guidance),
            sampler: request.sampler.clone(),
            ..Draft::default()
        },
        (JobRequest::Gem { .. }, None) => return None,
    };
    if let Some(prompt) = job.params.get("promptAsTyped").and_then(Value::as_str) {
        prompt.clone_into(&mut draft.prompt);
    }
    // One job of a batch or grid: its own model, seed and image count, as one picture set.
    if job.model_id.is_some() {
        draft.model_id.clone_from(&job.model_id);
    }
    if let JobRequest::Classic { request, .. } = &job.request {
        draft.seed = request.seed.or(draft.seed);
        draft.count = request.count.max(1);
    }
    draft.mode = ComposeMode::Single;
    Some(draft)
}

fn from_job(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(DRAFT_FROM_JOB, params);
    let scope = match p.opt_str("scope")?.as_deref() {
        None | Some("everything") => PresetScope::Everything,
        Some("settings") => PresetScope::Settings,
        Some("prompt") => PresetScope::Prompt,
        Some(_) => return Err(CommandError::BadParam { command: DRAFT_FROM_JOB, name: "scope", expected: "everything, settings or prompt" }),
    };
    let job = job_param(session, &p)?;
    let mut draft = stored_draft(&job).ok_or_else(|| {
        CommandError::Failed("This job has no Create settings (a tool run or an old premium job). Load one of its pictures instead.".into())
    })?;
    let first = match &job.state {
        JobState::Done { images, .. } => images.first().copied(),
        _ => None,
    };
    // The seed a picture was really made with beats the one asked for (a random one).
    if let Some(seed) = first.and_then(|id| session.library().get(id).ok().flatten()).and_then(|image| image.seed) {
        let model = draft.model_id.as_ref().and_then(|id| session.catalog.model(id));
        crate::planning::set_form_seed(&mut draft, model, Some(seed));
    }
    let preset = Preset { scope, draft, ..Preset::default() };
    session.edit("Load job", |workspace| {
        workspace.draft = preset.apply_to(&workspace.draft);
        workspace.draft.remix_of = first;
        Ok(())
    })?;
    Ok(json!({ "job": job.id, "from": first }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_failure_gets_its_own_reason_and_the_rest_a_general_one() {
        let general = failure_reason("something nobody expected");
        let known = [
            "Not enough credits: this needs 4, the account has 1.",
            "Supermachine rejected the API key. Check it in Settings → Accounts.",
            "Supermachine did not finish within 5 minutes. The results may still appear in your cloud gallery.",
            "Couldn't read C:/x.png: not found",
            "Couldn't reach Supermachine: timed out",
            "The app closed while this job was being sent. Check the cloud gallery before sending it again.",
            "Supermachine did not answer: timed out. It may still have been charged: check the cloud gallery before you retry.",
            "The account this job belongs to was removed from the app.",
            "Fetching the result stopped with an internal error. It may be in your cloud gallery.",
        ];
        let reasons: Vec<&str> = known.iter().map(|error| failure_reason(error)).collect();
        for (error, reason) in known.iter().zip(&reasons) {
            assert_ne!(*reason, general, "{error} has a reason of its own");
        }
        let distinct: std::collections::HashSet<&&str> = reasons.iter().collect();
        assert_eq!(distinct.len(), reasons.len(), "each failure explains itself differently");
    }

    #[test]
    fn form_fields_read_as_words() {
        assert_eq!(field_label("guidanceScale"), "Guidance scale");
        assert_eq!(field_label("aspect_ratio"), "Aspect ratio");
        assert_eq!(field_label("numberResults"), "Number of results");
        assert_eq!(value_text(&json!(1.50)), "1.5");
        assert_eq!(value_text(&json!(true)), "yes");
        assert_eq!(value_text(&json!({"from": "file", "value": "C:/pictures/cat.png"})), "cat.png");
    }
}
