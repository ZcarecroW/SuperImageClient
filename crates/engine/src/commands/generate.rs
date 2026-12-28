//! Generating, the queue and the image tools.

use base64::Engine as _;
use serde_json::{Map, Value, json};
use superimage_core::budget::{self, BudgetCheck};
use superimage_core::{Cost, Draft, Estimate, ImageRef, Job, JobId, JobState, LibraryImage, MediaKind, ToolKind, now_millis};

use super::{CommandSpec, Params, always, needs_catalog, needs_key};
use crate::planning::{self, Plan, PlanContext};
use crate::tasks::{TaskKind, TaskOutput};
use crate::{CommandError, Notice, Session};

pub const GENERATE_ESTIMATE: &str = "generate.estimate";
pub const GENERATE_RUN: &str = "generate.run";
pub const GENERATE_SHOWCASE: &str = "generate.showcase";
pub const GENERATE_VARIATIONS: &str = "generate.variations";
pub const GENERATE_DRY_RUN: &str = "generate.dryRun";
pub const GENERATE_REQUEST: &str = "generate.request";
pub const GENERATE_REQUESTS: &str = "generate.requests";
pub const GENERATE_QUOTE: &str = "generate.quote";
pub const QUEUE_LIST: &str = "queue.list";
pub const QUEUE_CANCEL: &str = "queue.cancel";
pub const QUEUE_RETRY: &str = "queue.retry";
pub const QUEUE_PAUSE: &str = "queue.pause";
pub const QUEUE_RESUME: &str = "queue.resume";
pub const QUEUE_CLEAR: &str = "queue.clearFinished";
pub const QUEUE_MOVE: &str = "queue.move";
pub const TOOL_RUN: &str = "tool.run";
pub const TOOL_DESCRIBE: &str = "tool.describe";

const fn spec(id: &'static str, label: &'static str, group: &'static str, help: &'static str, params: &'static str, run: super::Run) -> CommandSpec {
    CommandSpec { id, label, group, help, shortcut: None, params, query: false, spends: false, enabled: always, run }
}

pub(crate) const SPECS: &[CommandSpec] = &[
    CommandSpec {
        query: true,
        enabled: needs_catalog,
        ..spec(
            GENERATE_ESTIMATE,
            "Estimate cost",
            "Generate",
            "What Generate would queue: jobs, images and the price, without spending.",
            "{}",
            estimate,
        )
    },
    CommandSpec {
        shortcut: Some("Ctrl+Enter"),
        spends: true,
        enabled: needs_catalog,
        ..spec(
            GENERATE_RUN,
            "Generate",
            "Generate",
            "Queues the form (single, batch or grid). Above the confirmation threshold it answers NEEDS_CONFIRMATION; run again with confirm: true.",
            "{confirm?}",
            run,
        )
    },
    CommandSpec {
        spends: true,
        enabled: needs_catalog,
        ..spec(
            GENERATE_SHOWCASE,
            "Model showcase",
            "Generate",
            "One image per model with the same prompt and seed, to compare models. With estimate, only the price (nothing is queued).",
            "{models: [id], prompt?, confirm?, estimate?}",
            showcase,
        )
    },
    CommandSpec {
        spends: true,
        enabled: needs_catalog,
        ..spec(
            GENERATE_VARIATIONS,
            "Variations",
            "Generate",
            "Makes the image again with new seeds (same model, prompt and settings). With estimate, only the price (nothing is queued).",
            "{id?, count?: 1-8, confirm?, estimate?}",
            variations,
        )
    },
    CommandSpec {
        spends: true,
        enabled: needs_catalog,
        ..spec(
            GENERATE_REQUEST,
            "Generate from parameters",
            "Generate",
            "Queues one request built from the parameters, without touching the Create form (for scripts and agents).",
            REQUEST_PARAMS,
            request,
        )
    },
    CommandSpec {
        spends: true,
        enabled: needs_catalog,
        ..spec(
            GENERATE_REQUESTS,
            "Generate several requests",
            "Generate",
            "Queues several requests (each as in generate.request) as one: they are priced, checked against the limits and confirmed together, all or none. With estimate, only the price.",
            "{requests: [{model, prompt, …}], confirm?, estimate?}",
            requests,
        )
    },
    CommandSpec {
        query: true,
        enabled: needs_catalog,
        ..spec(GENERATE_QUOTE, "Price a request", "Generate", "What generate.request would cost, without spending.", REQUEST_PARAMS, quote)
    },
    CommandSpec {
        enabled: needs_catalog,
        ..spec(
            GENERATE_DRY_RUN,
            "Check price with Supermachine",
            "Generate",
            "Asks Supermachine for the exact price of the form's first job (classic models; uses one request of the 10/min budget).",
            "{}",
            dry_run,
        )
    },
    CommandSpec { query: true, ..spec(QUEUE_LIST, "List jobs", "Queue", "Every job with its state.", "{unfinished?}", list_jobs) },
    CommandSpec {
        shortcut: None,
        ..spec(
            QUEUE_CANCEL,
            "Cancel job",
            "Queue",
            "Cancels jobs. A job Supermachine already accepted still costs its credits.",
            "{ids? | id? | all?}",
            cancel,
        )
    },
    CommandSpec {
        spends: true,
        ..spec(
            QUEUE_RETRY,
            "Retry job",
            "Queue",
            "Queues a failed or cancelled job again (it costs credits again). Above the confirmation threshold it answers NEEDS_CONFIRMATION; run again with confirm: true.",
            "{id | ids, confirm?}",
            retry,
        )
    },
    CommandSpec { enabled: not_paused, ..spec(QUEUE_PAUSE, "Pause queue", "Queue", "Stops sending new jobs; running ones finish.", "{}", pause) },
    CommandSpec {
        // The jobs on hold are paid for once they go out.
        spends: true,
        enabled: paused,
        ..spec(QUEUE_RESUME, "Resume queue", "Queue", "Sends queued and held jobs again, as far as the spending limits allow.", "{}", resume)
    },
    spec(QUEUE_CLEAR, "Clear finished jobs", "Queue", "Removes finished, failed and cancelled jobs from the list.", "{}", clear_finished),
    spec(QUEUE_MOVE, "Move job", "Queue", "Moves a waiting job up or down the queue.", "{id, by: -1|1}", move_job),
    CommandSpec {
        spends: true,
        enabled: needs_key,
        ..spec(
            TOOL_RUN,
            "Run image tool",
            "Tools",
            "Runs a tool on an image: upscale, removeBackground, faceSwap (secondImage is the face), instruct, fluxImg2Img.",
            "{tool, image?: libraryId|path|url, secondImage?, settings?: {factor, upscaler, faceEnhance, instruction, prompt, autoPrompt, denoise}, confirm?}",
            run_tool,
        )
    },
    CommandSpec {
        spends: true,
        enabled: needs_key,
        ..spec(TOOL_DESCRIBE, "Image to prompt", "Tools", "Describes an image as a prompt (0.4 credits; answers at once).", "{image?}", describe)
    },
];

fn not_paused(session: &Session) -> Result<(), &'static str> {
    if session.queue_paused() { Err("The queue is already paused.") } else { Ok(()) }
}

fn paused(session: &Session) -> Result<(), &'static str> {
    let queue = session.shared.queue();
    if queue.paused || queue.jobs.iter().any(|job| matches!(job.state, JobState::Held { .. })) { Ok(()) } else { Err("The queue is running.") }
}

/// Parameters of `generate.request` / `generate.quote`.
const REQUEST_PARAMS: &str = "{model, prompt, negativePrompt?, width?, height?, count?: 1-4, repeats?: 1-20, seed?, steps?, guidance?, sampler?, style?: lora slug, character?: embed code, img2img?: {image, strength}, controlnet?: {image, kind}, options?: {tiling, faceEnhance, promptEnhance}, folderId?, inputs?: premium/video form values, title?, confirm?}";

/// A form built from request parameters, adapted to the model, plus a title for the results.
fn request_draft(session: &Session, p: &Params<'_>) -> Result<(Draft, Option<String>), CommandError> {
    let key = p.str("model")?;
    let model =
        session.catalog.find(&key).cloned().ok_or_else(|| CommandError::NotFound(format!("There is no model \"{key}\". List models first.")))?;
    let mut draft = Draft { prompt: p.str("prompt")?, ..Draft::default() };
    draft.adapt_to(&model);
    if let Some(negative) = p.opt_str("negativePrompt")? {
        draft.negative_prompt = negative;
    }
    if let (Some(width), Some(height)) = (p.opt_u64("width")?, p.opt_u64("height")?) {
        draft.width = width.min(16_384) as u32;
        draft.height = height.min(16_384) as u32;
    }
    if let Some(count) = p.opt_u64("count")? {
        draft.count = count.clamp(1, superimage_core::request::MAX_COUNT.into()) as u32;
    }
    if let Some(repeats) = p.opt_u64("repeats")?.filter(|repeats| *repeats > 1) {
        draft.mode = superimage_core::ComposeMode::Batch;
        draft.batch.repeats = repeats.min(20) as u32;
    }
    draft.seed = p.opt_u64("seed")?;
    draft.steps = p.opt_u64("steps")?.map(|steps| steps.min(500) as u32);
    draft.guidance = p.opt_f64("guidance")?;
    draft.sampler = p.opt_str("sampler")?;
    draft.folder_id = p.opt_remote_id("folderId")?;
    if let Some(slug) = p.opt_str("style")?.filter(|slug| !slug.trim().is_empty()) {
        let lora = session.catalog.loras.get(&model.id).and_then(|loras| loras.iter().find(|lora| lora.slug == slug));
        draft.style = Some(match lora {
            Some(lora) => super::draft::style_from_lora(lora),
            None => superimage_core::draft::StyleChoice { slug: slug.clone(), name: slug, trigger_words: Vec::new(), add_trigger_words: false },
        });
    }
    if let Some(code) = p.opt_str("character")?.filter(|code| !code.trim().is_empty()) {
        draft.character = Some(superimage_core::draft::CharacterChoice { name: code.clone(), embed_code: code });
    }
    if let Some(input) = p.get("img2img") {
        let nested = Params::new(p.command, input);
        if let Some(image) = nested.image_ref("image")? {
            draft.img2img = Some(superimage_core::draft::ImageInput { image, strength: nested.opt_f64("strength")?.unwrap_or(0.6).clamp(0.0, 1.0) });
        }
    }
    if let Some(input) = p.get("controlnet").filter(|input| !input.is_null()) {
        if !superimage_core::request::CONTROLNET_AVAILABLE {
            return Err(CommandError::Failed(super::draft::CONTROLNET_REFUSED.into()));
        }
        let nested = Params::new(p.command, input);
        if let Some(image) = nested.image_ref("image")? {
            draft.controlnet = Some(superimage_core::draft::ControlInput { image, kind: nested.opt_str("kind")?.unwrap_or_else(|| "canny".into()) });
        }
    }
    if let Some(options) = p.get("options") {
        draft.options = serde_json::from_value(options.clone()).map_err(|_| CommandError::BadParam {
            command: p.command,
            name: "options",
            expected: "{tiling, faceEnhance, promptEnhance}",
        })?;
    }
    if let Some(Value::Object(inputs)) = p.get("inputs") {
        for (name, value) in inputs {
            draft.gem_values.insert(name.clone(), checked_input(&model, name, value)?);
        }
    }
    // Keep only what the model can do (an agent may pass more than it supports).
    let width_height = (draft.width, draft.height);
    let (style, character, img2img, controlnet) = (draft.style.clone(), draft.character.clone(), draft.img2img.clone(), draft.controlnet.clone());
    draft.adapt_to(&model);
    if model.resolution(width_height.0, width_height.1).is_some() || model.config.resolutions.is_empty() {
        draft.width = width_height.0;
        draft.height = width_height.1;
    }
    let caps = model.capabilities;
    draft.style = style.filter(|_| caps.lora || model.kind() == superimage_core::ModelKind::Classic);
    draft.character = character.filter(|_| caps.character);
    draft.img2img = img2img.filter(|_| caps.img2img);
    draft.controlnet = controlnet.filter(|_| caps.controlnet);
    if draft.seed.is_some() {
        let seed = draft.seed;
        planning::set_form_seed(&mut draft, Some(&model), seed);
    }
    Ok((draft, p.opt_str("title")?))
}

/// One value of `inputs` as the form keeps it. A value the model does not take is refused: the form
/// would put its default there without a word, and the wrong thing would be made and paid for.
fn checked_input(model: &superimage_core::Model, name: &str, value: &Value) -> Result<Value, CommandError> {
    let schema = model.schema().unwrap_or_default();
    let Some(field) = schema.field(name) else {
        let names: Vec<&str> = schema.inputs.iter().map(|field| field.name.as_str()).collect();
        let has = if names.is_empty() { "it takes none".to_owned() } else { format!("it has {}", names.join(", ")) };
        return Err(CommandError::Failed(format!("{} has no input \"{name}\"; {has}.", model.title)));
    };
    if value.is_null() {
        return Ok(Value::Null);
    }
    let value = match field.kind {
        // A field for several pictures is a list, also of one.
        superimage_core::remote::FieldKind::Dropzone if field.takes_several() && !value.is_array() => Value::Array(vec![picture_input(value)]),
        superimage_core::remote::FieldKind::Dropzone => picture_input(value),
        _ => value.clone(),
    };
    if field.accepts(&value) {
        Ok(value)
    } else {
        Err(CommandError::Failed(format!("{}: the input \"{name}\" takes {}.", model.title, field.expected())))
    }
}

/// A picture for a form field, from a library id, `"#3"` or an https URL. A bare file name is not
/// taken for one: files are named as `{"from": "file", "value": …}`, which is what is checked when
/// an agent asks.
fn picture_input(value: &Value) -> Value {
    let picture = |value: &Value| {
        let id = value.as_i64().or_else(|| value.as_str().and_then(|text| text.trim().strip_prefix('#')?.parse().ok()));
        let image = match (id, value.as_str().map(str::trim)) {
            (Some(id), _) => ImageRef::Library(superimage_core::ImageId(id)),
            (None, Some(url)) if url.starts_with("https://") => ImageRef::Url(url.to_owned()),
            _ => return value.clone(),
        };
        serde_json::to_value(image).unwrap_or(Value::Null)
    };
    match value {
        Value::Array(list) => Value::Array(list.iter().map(picture).collect()),
        one => picture(one),
    }
}

fn request_plan(session: &mut Session, params: &Value, command: &'static str) -> Result<Plan, CommandError> {
    let p = Params::new(command, params);
    let (draft, title) = request_draft(session, &p)?;
    let seed = session.random.next_u64();
    let profile = session.active_profile_id();
    let context = PlanContext { catalog: &session.catalog, wildcards: &session.workspace().wildcards, profile_id: &profile, seed };
    let mut plan = planning::plan(&draft, &context).map_err(|error| CommandError::Failed(error.to_string()))?;
    if draft.seed.is_some()
        && let Some(model) = session.catalog.find(&p.str("model")?)
        && planning::form_seed(&draft, model).is_none()
    {
        plan.warnings.push(format!("{} takes no seed: the result is random.", model.title));
    }
    if let Some(title) = title {
        for job in &mut plan.jobs {
            if let Some(params) = job.params.as_object_mut() {
                params.insert("title".into(), Value::from(title.clone()));
            }
        }
    }
    Ok(plan)
}

fn request(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let confirmed = Params::new(GENERATE_REQUEST, params).bool_or("confirm", false)?;
    let plan = request_plan(session, params, GENERATE_REQUEST)?;
    queue_plan(session, GENERATE_REQUEST, plan, confirmed)
}

fn requests(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(GENERATE_REQUESTS, params);
    let confirmed = p.bool_or("confirm", false)?;
    let list = match p.get("requests") {
        Some(Value::Array(list)) if !list.is_empty() => list,
        _ => {
            return Err(CommandError::BadParam {
                command: GENERATE_REQUESTS,
                name: "requests",
                expected: "a list of requests, each as in generate.request",
            });
        }
    };
    let mut all = Plan::default();
    for params in list {
        let plan = request_plan(session, params, GENERATE_REQUESTS)?;
        all.jobs.extend(plan.jobs);
        for warning in plan.warnings {
            if !all.warnings.contains(&warning) {
                all.warnings.push(warning);
            }
        }
        all.split_note = all.split_note.or(plan.split_note);
    }
    let all = planning::finish(all).map_err(|error| CommandError::Failed(error.to_string()))?;
    if p.bool_or("estimate", false)? {
        return Ok(serde_json::to_value(&all).unwrap_or_default());
    }
    queue_plan(session, GENERATE_REQUESTS, all, confirmed)
}

fn quote(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let plan = request_plan(session, params, GENERATE_QUOTE)?;
    Ok(serde_json::to_value(&plan).unwrap_or_default())
}

/// The plan for the current form.
pub(crate) fn current_plan(session: &mut Session) -> Result<Plan, CommandError> {
    let seed = session.random.next_u64();
    let profile = session.active_profile_id();
    let context = PlanContext { catalog: &session.catalog, wildcards: &session.workspace().wildcards, profile_id: &profile, seed };
    planning::plan(session.draft(), &context).map_err(|error| CommandError::Failed(error.to_string()))
}

fn estimate(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let plan = current_plan(session)?;
    Ok(serde_json::to_value(&plan).unwrap_or_default())
}

/// Checks the budget and the balance; asks for confirmation above the threshold.
pub(crate) fn guard(session: &mut Session, command: &'static str, estimate: &Estimate, confirmed: bool) -> Result<(), CommandError> {
    let cost = estimate.cost;
    // The limits as they are now: another window or a command may have changed them.
    session.refresh_settings();
    // The jobs still waiting take their share first. Those under way are paid: the balance and
    // the spending below have them already.
    let waiting = crate::runner::unpaid_cost(&session.shared.queue(), &session.active_profile_id());
    let needed = cost + waiting;
    if let Some(account) = session.account() {
        if cost.credits > 0.0 && needed.credits > account.credits + 1e-9 {
            return Err(CommandError::Blocked(format!(
                "Not enough credits: this needs {} (with the queue), the account has {}.",
                superimage_core::cost::amount(needed.credits),
                superimage_core::cost::amount(account.credits)
            )));
        }
        if cost.gems > 0.0 && needed.gems > account.gems + 1e-9 {
            return Err(CommandError::Blocked(format!(
                "Not enough gems: this needs {} (with the queue), the account has {}.",
                superimage_core::cost::amount(needed.gems),
                superimage_core::cost::amount(account.gems)
            )));
        }
    }
    let spent = session.spent_now().map_err(|error| {
        CommandError::Failed(format!("The spending records could not be read, so the limits cannot be checked and nothing was started: {error}"))
    })?;
    let committed = budget::Spent { today: spent.today + waiting, session: spent.session + waiting, month: spent.month + waiting };
    match budget::check(&session.settings.budget, committed, estimate) {
        BudgetCheck::Allowed => Ok(()),
        BudgetCheck::Blocked { reason } => Err(CommandError::Blocked(reason)),
        // The window's "this time anyway" also answers the usual question.
        BudgetCheck::OverMonthlyLimit { .. } if session.over_limit_allowed() => Ok(()),
        BudgetCheck::OverMonthlyLimit { reason } => Err(CommandError::OverMonthlyLimit { command, reason, cost }),
        BudgetCheck::NeedsConfirmation { reason } if !confirmed => Err(CommandError::NeedsConfirmation { command, reason, cost }),
        BudgetCheck::NeedsConfirmation { .. } => Ok(()),
    }
}

fn queue_plan(session: &mut Session, command: &'static str, plan: Plan, confirmed: bool) -> Result<Value, CommandError> {
    guard(session, command, &plan.estimate, confirmed)?;
    let images = plan.images;
    let estimate = plan.estimate.clone();
    let warnings = plan.warnings.clone();
    let split_note = plan.split_note.clone();
    let ids = session.queue_jobs(plan.jobs);
    for warning in &warnings {
        session.notice(Notice::info("Note", warning.clone()));
    }
    let answered: Vec<String> = warnings.into_iter().chain(split_note).collect();
    Ok(json!({ "jobs": ids, "images": images, "estimate": estimate, "warnings": answered }))
}

fn run(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let confirmed = Params::new(GENERATE_RUN, params).bool_or("confirm", false)?;
    let plan = current_plan(session)?;
    queue_plan(session, GENERATE_RUN, plan, confirmed)
}

fn showcase(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(GENERATE_SHOWCASE, params);
    let confirmed = p.bool_or("confirm", false)?;
    let mut models = Vec::new();
    for key in p.strings("models")? {
        let model = session.catalog.find(&key).ok_or_else(|| CommandError::NotFound(format!("There is no model \"{key}\".")))?;
        models.push(model.id.clone());
    }
    if models.is_empty() {
        return Err(CommandError::BadParam { command: GENERATE_SHOWCASE, name: "models", expected: "one or more model ids" });
    }
    let prompt = p.opt_str("prompt")?.filter(|prompt| !prompt.trim().is_empty()).unwrap_or_else(|| session.draft().prompt.clone());
    let seed = session.random.next_u64();
    let profile = session.active_profile_id();
    let context = PlanContext { catalog: &session.catalog, wildcards: &session.workspace().wildcards, profile_id: &profile, seed };
    let plan = planning::showcase(session.draft(), &models, &prompt, &context).map_err(|error| CommandError::Failed(error.to_string()))?;
    // `estimate`: the price of exactly these jobs, nothing queued (the model page shows it).
    if p.bool_or("estimate", false)? {
        return Ok(serde_json::to_value(&plan).unwrap_or_default());
    }
    queue_plan(session, GENERATE_SHOWCASE, plan, confirmed)
}

fn variations(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(GENERATE_VARIATIONS, params);
    let id = p.image("id", session)?;
    let count = p.opt_u64("count")?.unwrap_or(4).clamp(1, 8) as u32;
    let confirmed = p.bool_or("confirm", false)?;
    let image = session
        .library()
        .get(id)
        .map_err(|error| CommandError::Failed(error.to_string()))?
        .ok_or_else(|| CommandError::NotFound(format!("There is no library image #{id}.")))?;
    let mut draft: Draft = image.params.get("draft").and_then(|draft| serde_json::from_value(draft.clone()).ok()).ok_or_else(|| {
        CommandError::Failed("This image has no stored settings (it was imported or made by a tool), so it cannot be varied.".into())
    })?;
    if let Some(prompt) = image.params.get("promptAsTyped").and_then(Value::as_str) {
        draft.prompt = prompt.to_owned();
    }
    draft.mode = superimage_core::ComposeMode::Batch;
    draft.batch = superimage_core::draft::BatchSettings { repeats: count, ..Default::default() };
    planning::set_form_seed(&mut draft, None, None);
    draft.count = 1;
    let seed = session.random.next_u64();
    let profile = session.active_profile_id();
    let context = PlanContext { catalog: &session.catalog, wildcards: &session.workspace().wildcards, profile_id: &profile, seed };
    let mut plan = planning::plan(&draft, &context).map_err(|error| CommandError::Failed(error.to_string()))?;
    for job in &mut plan.jobs {
        job.parent = Some(id);
    }
    if p.bool_or("estimate", false)? {
        return Ok(serde_json::to_value(&plan).unwrap_or_default());
    }
    queue_plan(session, GENERATE_VARIATIONS, plan, confirmed)
}

fn dry_run(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let plan = current_plan(session)?;
    let Some(superimage_core::JobRequest::Classic { request, .. }) = plan.jobs.first().map(|job| job.request.clone()) else {
        return Err(CommandError::Failed("Only classic (credit) models can be priced by Supermachine in advance.".into()));
    };
    let api = session.services.api.clone();
    let mut request = request;
    request.dry_run = true;
    let id = session.start_task(TaskKind::Other("price".into()), "Checking the price with Supermachine", move |_| {
        let answer = api.dry_run(&request).map_err(|error| crate::runner::describe_api_error(&error))?;
        Ok(TaskOutput::Done(serde_json::to_value(&answer).unwrap_or_default()))
    });
    Ok(json!({ "task": id }))
}

fn list_jobs(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let unfinished = Params::new(QUEUE_LIST, params).bool_or("unfinished", false)?;
    let jobs: Vec<Value> = session
        .jobs()
        .into_iter()
        .filter(|job| !unfinished || !job.state.is_finished())
        .map(|job| {
            json!({"id": job.id, "label": job.label, "state": job.state, "estimate": job.estimate, "expected": job.expected,
                   "createdAt": job.created_at, "group": job.group, "model": job.model_title, "parent": job.parent})
        })
        .collect();
    Ok(Value::Array(jobs))
}

fn job_ids(p: &Params<'_>) -> Result<Vec<JobId>, CommandError> {
    let ids: Vec<JobId> = match p.get("ids").or_else(|| p.get("id")) {
        None => Vec::new(),
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_u64).map(JobId).collect(),
        Some(value) => value.as_u64().map(JobId).into_iter().collect(),
    };
    Ok(ids)
}

fn cancel(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(QUEUE_CANCEL, params);
    let all = p.bool_or("all", false)?;
    let ids = job_ids(&p)?;
    if ids.is_empty() && !all {
        return Err(CommandError::BadParam { command: QUEUE_CANCEL, name: "ids", expected: "job ids, or all: true" });
    }
    let mut cancelled = 0;
    {
        let mut queue = session.shared.queue();
        for job in queue.jobs.iter_mut().filter(|job| all || ids.contains(&job.id)) {
            if job.cancellable() {
                job.enter(JobState::Cancelled, now_millis());
                cancelled += 1;
            }
        }
        queue.dirty = true;
    }
    Ok(json!({ "cancelled": cancelled }))
}

fn retry(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let ids = job_ids(&Params::new(QUEUE_RETRY, params))?;
    let jobs: Vec<Job> = session
        .jobs()
        .into_iter()
        .filter(|job| ids.contains(&job.id) && matches!(job.state, JobState::Failed { .. } | JobState::Cancelled))
        .collect();
    if jobs.is_empty() {
        return Err(CommandError::NotFound("No failed or cancelled job with that id.".into()));
    }
    let estimate: Estimate = jobs.iter().map(|job| job.estimate.clone()).sum();
    guard(session, QUEUE_RETRY, &estimate, params.get("confirm").and_then(Value::as_bool).unwrap_or(false))?;
    // The new jobs replace the failed ones: a second click finds nothing left to retry, so a
    // double click cannot pay twice.
    let retried: Vec<JobId> = jobs.iter().map(|job| job.id).collect();
    {
        let mut queue = session.shared.queue();
        queue.jobs.retain(|job| !retried.contains(&job.id));
        queue.dirty = true;
    }
    let fresh: Vec<Job> = jobs.iter().map(|job| session.renewed(job)).collect();
    let new_ids = session.queue_jobs(fresh);
    Ok(json!({ "jobs": new_ids }))
}

fn pause(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    session.shared.queue().paused = true;
    Ok(Value::Null)
}

fn resume(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    session.refresh_settings();
    {
        // Paused until the limits were looked at, or the runner takes one that does not fit.
        let mut queue = session.shared.queue();
        queue.paused = true;
        for job in &mut queue.jobs {
            if matches!(job.state, JobState::Held { .. }) {
                job.state = JobState::Queued;
            }
        }
        queue.dirty = true;
    }
    session.hold_over_limits();
    session.shared.queue().paused = false;
    session.shared.wake();
    Ok(Value::Null)
}

fn clear_finished(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let mut queue = session.shared.queue();
    let before = queue.jobs.len();
    queue.jobs.retain(|job| !job.state.is_finished());
    queue.dirty = true;
    Ok(json!({ "removed": before - queue.jobs.len() }))
}

fn move_job(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(QUEUE_MOVE, params);
    let id = JobId(p.opt_u64("id")?.ok_or(CommandError::BadParam { command: QUEUE_MOVE, name: "id", expected: "a job id" })?);
    let by = p.opt_f64("by")?.unwrap_or(-1.0);
    let mut queue = session.shared.queue();
    let Some(index) = queue.jobs.iter().position(|job| job.id == id) else { return Err(CommandError::NotFound(format!("There is no job {id}."))) };
    let target = if by < 0.0 { index.checked_sub(1) } else { (index + 1 < queue.jobs.len()).then_some(index + 1) };
    if let Some(target) = target {
        queue.jobs.swap(index, target);
        queue.dirty = true;
    }
    Ok(Value::Null)
}

fn tool_kind(p: &Params<'_>) -> Result<ToolKind, CommandError> {
    let name = p.str("tool")?;
    serde_json::from_value(Value::from(name.clone())).map_err(|_| CommandError::BadParam {
        command: p.command,
        name: "tool",
        expected: "upscale, removeBackground, faceSwap, instruct, fluxImg2Img or imageToPrompt",
    })
}

/// The input image of a tool: the parameter, else the focused library image.
fn tool_image(session: &Session, p: &Params<'_>, name: &'static str) -> Result<Option<ImageRef>, CommandError> {
    match p.image_ref(name)? {
        Some(image) => Ok(Some(image)),
        None if name == "image" => Ok(session.focused_image().map(ImageRef::Library)),
        None => Ok(None),
    }
}

fn run_tool(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(TOOL_RUN, params);
    let tool = tool_kind(&p)?;
    if tool == ToolKind::ImageToPrompt {
        return describe(session, params);
    }
    let image = tool_image(session, &p, "image")?.ok_or(CommandError::BadParam {
        command: TOOL_RUN,
        name: "image",
        expected: "an image (library id, file or URL)",
    })?;
    let second = tool_image(session, &p, "secondImage")?;
    if tool.needs_second_image() && second.is_none() {
        return Err(CommandError::BadParam { command: TOOL_RUN, name: "secondImage", expected: "the image with the face to use" });
    }
    let settings: Map<String, Value> = match p.get("settings") {
        Some(Value::Object(map)) => map.clone(),
        Some(_) => return Err(CommandError::BadParam { command: TOOL_RUN, name: "settings", expected: "an object" }),
        None => Map::new(),
    };
    validate_tool_settings(tool, &settings)?;
    let confirmed = p.bool_or("confirm", false)?;
    let job = tool_job_for(session, tool, image, second, settings);
    guard(session, TOOL_RUN, &job.estimate, confirmed)?;
    let ids = session.queue_jobs(vec![job]);
    Ok(json!({ "jobs": ids }))
}

fn validate_tool_settings(tool: ToolKind, settings: &Map<String, Value>) -> Result<(), CommandError> {
    let bad = |name: &'static str, expected: &'static str| CommandError::BadParam { command: TOOL_RUN, name, expected };
    match tool {
        ToolKind::Upscale => {
            if let Some(factor) = settings.get("factor")
                && !factor
                    .as_f64()
                    .is_some_and(|factor| superimage_core::request::UPSCALE_FACTORS.iter().any(|allowed| (allowed - factor).abs() < 1e-9))
            {
                return Err(bad("settings.factor", "1.5, 2, 2.5, 3, 3.5 or 4"));
            }
            if let Some(upscaler) = settings.get("upscaler")
                && !upscaler.as_str().is_some_and(|name| superimage_core::request::UPSCALERS.contains(&name))
            {
                return Err(bad("settings.upscaler", "\"R-ESRGAN 4x+\" or \"R-ESRGAN 4x+ Anime6B\""));
            }
        }
        ToolKind::Instruct => {
            if settings.get("instruction").and_then(Value::as_str).is_none_or(|text| text.trim().is_empty()) {
                return Err(bad("settings.instruction", "what to change, e.g. \"make it sunset\""));
            }
        }
        ToolKind::FluxImg2Img => {
            let auto = settings.get("autoPrompt").and_then(Value::as_bool).unwrap_or(true);
            if !auto && settings.get("prompt").and_then(Value::as_str).is_none_or(|text| text.trim().is_empty()) {
                return Err(bad("settings.prompt", "a prompt when autoPrompt is false"));
            }
            if let Some(denoise) = settings.get("denoise")
                && !denoise.as_f64().is_some_and(|denoise| (0.0..=1.0).contains(&denoise))
            {
                return Err(bad("settings.denoise", "a number from 0 to 1"));
            }
        }
        ToolKind::ImageToPrompt | ToolKind::RemoveBackground | ToolKind::FaceSwap => {}
    }
    Ok(())
}

/// A tool job with the parent image's prompt carried along (for the library and lineage).
pub(crate) fn tool_job_for(session: &Session, tool: ToolKind, image: ImageRef, second: Option<ImageRef>, settings: Map<String, Value>) -> Job {
    let parent = match image {
        ImageRef::Library(id) => Some(id),
        _ => None,
    };
    let prompt = parent.and_then(|id| session.library().get(id).ok().flatten()).map(|image| image.prompt).unwrap_or_default();
    planning::tool_job(tool, image, second, settings, parent, &prompt, &session.active_profile_id())
}

fn describe(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(TOOL_DESCRIBE, params);
    let image = tool_image(session, &p, "image")?.ok_or(CommandError::BadParam {
        command: TOOL_DESCRIBE,
        name: "image",
        expected: "an image (library id, file or URL)",
    })?;
    guard(session, TOOL_DESCRIBE, &Estimate::exact(Cost::credits(ToolKind::ImageToPrompt.cost())), true)?;
    let api = session.services.api.clone();
    let library = session.services.library.clone();
    let label = image.describe();
    let profile = session.active_profile_id();
    let (about, payer) = (label.clone(), profile.clone());
    let id = session.start_task(TaskKind::ImageToPrompt, "Describing the image", move |_| {
        let bytes = crate::runner::read_image(&library, api.as_ref(), &image).map_err(|error| error.to_string())?;
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        let answer = api.image_to_prompt(&encoded).map_err(|error| crate::runner::describe_api_error(&error))?;
        let credits = if answer.credits_cost > 0.0 { answer.credits_cost } else { ToolKind::ImageToPrompt.cost() };
        Ok(TaskOutput::Described { about, profile: payer, text: answer.prompt, credits, credits_left: answer.credits_remaining })
    });
    session.claude.descriptions.retain(|(name, _)| name != &label);
    Ok(json!({ "task": id }))
}

/// An image was described: `about` names it, `profile` paid `credits` for it.
pub(crate) fn described(session: &mut Session, about: String, profile: String, text: String, credits: f64, credits_left: Option<f64>) -> Value {
    // Paid like the other tools, so it counts in today's spending and the statistics too.
    session.spent_session += Cost::credits(credits);
    session.spend_revision += 1;
    session.shared.note_balance(&profile, credits_left, None);
    if profile == session.active_profile_id()
        && let Some(account) = session.account.as_mut()
    {
        account.credits = credits_left.unwrap_or(account.credits - credits);
    }
    let event = superimage_core::library::SpendEvent {
        at: now_millis(),
        profile_id: profile,
        kind: serde_json::to_value(ToolKind::ImageToPrompt).ok().and_then(|kind| kind.as_str().map(str::to_owned)).unwrap_or_default(),
        model_title: ToolKind::ImageToPrompt.label().to_owned(),
        credits,
        gems: 0.0,
        images: 0,
    };
    if let Err(error) = session.library().record_spend(&event) {
        log::warn!("couldn't record spending: {error}");
    }
    session.library_changed();
    session.claude.descriptions.push((about, text.clone()));
    json!({ "prompt": text })
}

/// A library record for an image dropped or pasted into the app.
pub fn imported_record(prompt: &str) -> LibraryImage {
    LibraryImage { kind: MediaKind::Imported, prompt: prompt.to_owned(), created_at: now_millis(), ..LibraryImage::default() }
}
