//! Turning the form into jobs: a single request, a batch (wildcards, repeats), a comparison grid,
//! a model showcase, or variations of an image. Pure: reads the catalog, returns jobs to queue.

use serde::Serialize;
use serde_json::{Map, Value, json};
use superimage_core::draft::DraftError;
use superimage_core::grid::{AxisKind, GridError};
use superimage_core::library::GridRef;
use superimage_core::remote::{Model, ModelKind, SchemaField, number};
use superimage_core::request::{ControlNet, GemRequest, Img2Img, ToolKind, ToolRequest};
use superimage_core::wildcards::{self, SplitMix64, WildcardError, WildcardList, WildcardMode};
use superimage_core::{ComposeMode, Draft, Estimate, ImageId, ImageRef, Job, JobId, JobRequest, JobState, RemoteId, cost, now_millis};

use crate::catalog::Catalog;

/// The most jobs one click may queue.
pub const MAX_JOBS: usize = 200;

/// What a click on Generate would do.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    #[serde(skip)]
    pub jobs: Vec<Job>,
    pub job_count: usize,
    pub images: u32,
    pub estimate: Estimate,
    /// Things worth knowing that do not stop the plan ("3 models don't offer this size; adapted").
    pub warnings: Vec<String>,
    /// That the model renders fewer images per request, so the plan was split. Answers carry it
    /// with the warnings; the window shows it in the form already, so it is not a toast.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub split_note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum PlanError {
    #[error(transparent)]
    Draft(#[from] DraftError),
    #[error(transparent)]
    Wildcard(#[from] WildcardError),
    #[error(transparent)]
    Grid(#[from] GridError),
    #[error("The model catalog is not loaded yet. Check your API key, then refresh the models.")]
    NoCatalog,
    #[error("The model \"{0}\" is not in the catalog.")]
    UnknownModel(String),
    #[error("This would queue {0} jobs; at most {MAX_JOBS} can be queued at once.")]
    TooMany(usize),
    #[error(
        "Supermachine does not offer {0} through its API at the moment (it answers \"model not found\"). Choose another model, or refresh the models to try it again."
    )]
    Unavailable(String),
    #[error("{0}")]
    Other(String),
}

/// Shared inputs of every plan.
pub struct PlanContext<'a> {
    pub catalog: &'a Catalog,
    pub wildcards: &'a [WildcardList],
    pub profile_id: &'a str,
    /// Seeds for random choices (prompt sampling, the shared seed of a grid).
    pub seed: u64,
}

impl PlanContext<'_> {
    fn model(&self, id: Option<&RemoteId>) -> Result<&Model, PlanError> {
        if self.catalog.is_empty() {
            return Err(PlanError::NoCatalog);
        }
        let id = id.ok_or(DraftError::NoModel)?;
        self.catalog.model(id).or_else(|| self.catalog.find(id.as_str())).ok_or_else(|| PlanError::UnknownModel(id.to_string()))
    }
}

/// The seed the form asks for. A premium model has a field of its own for it: a seed left from
/// another model's form is not shown there, and so not used.
pub fn form_seed(draft: &Draft, model: &Model) -> Option<u64> {
    match model.kind() {
        ModelKind::Classic => draft.seed,
        ModelKind::GemImage | ModelKind::Video => draft.gem_values.get("seed").and_then(number).filter(|seed| *seed >= 0.0).map(|seed| seed as u64),
    }
}

/// Puts `seed` into the form where `model` reads it.
pub(crate) fn set_form_seed(draft: &mut Draft, model: Option<&Model>, seed: Option<u64>) {
    draft.seed = seed;
    let schema = model.filter(|model| model.kind() != ModelKind::Classic).and_then(Model::schema);
    let field = schema.as_ref().and_then(|schema| schema.field("seed"));
    match (seed, field) {
        (Some(seed), Some(field)) => {
            draft.gem_values.insert("seed".into(), Value::from(seed_for(field, seed)));
        }
        _ => {
            draft.gem_values.remove("seed");
        }
    }
}

/// `seed` as the field takes it: some models know smaller seeds only, and refuse others.
fn seed_for(field: &SchemaField, seed: u64) -> u64 {
    let most = field.max.filter(|max| *max >= 1.0).map_or(u64::MAX, |max| max as u64);
    if seed > most { seed % most } else { seed }
}

/// `text` with its variations decided (`{a|b}`, `__list__`): one pick, the same for the same seed.
fn decided(text: &str, context: &PlanContext<'_>) -> Result<String, PlanError> {
    if !wildcards::has_variations(text) {
        return Ok(text.to_owned());
    }
    Ok(wildcards::expand_random(text, context.wildcards, 1, context.seed)?.into_iter().next().unwrap_or_default())
}

/// The jobs for the form as it is.
pub fn plan(draft: &Draft, context: &PlanContext<'_>) -> Result<Plan, PlanError> {
    let model = context.model(draft.model_id.as_ref())?;
    let group = format!("g{}", now_millis());
    let mut plan = Plan::default();
    match draft.mode {
        ComposeMode::Single => {
            let prompt = decided(&draft.prompt, context)?;
            plan.jobs.push(job_for(draft, model, &prompt, form_seed(draft, model), None, None, context)?);
        }
        ComposeMode::Batch => {
            let prompts = match draft.batch.wildcard_mode {
                WildcardMode::Matrix => wildcards::expand_all(&draft.prompt, context.wildcards)?,
                WildcardMode::Random => {
                    wildcards::expand_random(&draft.prompt, context.wildcards, draft.batch.random_count.max(1) as usize, context.seed)?
                }
            };
            let repeats = draft.batch.repeats.max(1) as usize;
            let total = prompts.len() * repeats;
            if total > MAX_JOBS {
                return Err(PlanError::TooMany(total));
            }
            // A fixed seed moves on by the pictures of each repeat (a request for four uses four),
            // so the batch can be remade and holds no picture twice.
            let step = u64::from(draft.images_per_job(Some(model)));
            for prompt in &prompts {
                for repeat in 0..repeats {
                    let seed = form_seed(draft, model).map(|seed| seed.wrapping_add(repeat as u64 * step));
                    plan.jobs.push(job_for(draft, model, prompt, seed, Some(&group), None, context)?);
                }
            }
        }
        ComposeMode::Grid => {
            let shared_seed = form_seed(draft, model).unwrap_or_else(|| SplitMix64(context.seed).next_seed());
            let cells = draft.grid.cells(&Draft { seed: Some(shared_seed), ..draft.clone() }, shared_seed)?;
            let axis_name = |axis: &Option<superimage_core::grid::Axis>| axis.as_ref().map(|axis| axis.kind.label().to_owned()).unwrap_or_default();
            let (x_axis, y_axis) = (axis_name(&draft.grid.x), axis_name(&draft.grid.y));
            let mut adapted = 0;
            for cell in cells {
                let cell_model = context.model(cell.draft.model_id.as_ref())?;
                let mut cell_draft = cell.draft.clone();
                if cell_model.id != model.id || cell_model.resolution(cell_draft.width, cell_draft.height).is_none() {
                    let before = (cell_draft.width, cell_draft.height);
                    cell_draft.adapt_to(cell_model);
                    if before != (cell_draft.width, cell_draft.height) {
                        adapted += 1;
                    }
                }
                // A value outside the model's range would be changed silently on the way out, and
                // the grid's labels would then name a value that was never used.
                for axis in [&draft.grid.x, &draft.grid.y].into_iter().flatten() {
                    let (asked, used, range) = match axis.kind {
                        AxisKind::Guidance => (cell_draft.guidance, cell_draft.guidance_for(cell_model), &cell_model.config.guidance),
                        AxisKind::Steps => (cell_draft.steps.map(f64::from), f64::from(cell_draft.steps_for(cell_model)), &cell_model.config.steps),
                        _ => continue,
                    };
                    if let Some(asked) = asked
                        && (asked - used).abs() > 1e-9
                    {
                        return Err(PlanError::Other(format!(
                            "{} {asked} is outside what {} allows ({} to {}).",
                            axis.kind.label(),
                            cell_model.title,
                            range.min,
                            range.max
                        )));
                    }
                }
                let mut x_label = cell.x_label.clone();
                let mut y_label = cell.y_label.clone();
                for (axis, label) in [(&draft.grid.x, &mut x_label), (&draft.grid.y, &mut y_label)] {
                    if axis.as_ref().is_some_and(|axis| axis.kind == AxisKind::Model)
                        && let Some(found) = context.catalog.find(label)
                    {
                        *label = found.title.clone();
                    }
                }
                let grid = GridRef {
                    id: group.clone(),
                    x: cell.x as u32,
                    y: cell.y as u32,
                    x_label,
                    y_label,
                    x_axis: x_axis.clone(),
                    y_axis: y_axis.clone(),
                };
                // Every cell gets the same pick: they differ only by what is compared.
                let prompt = decided(&cell.prompt, context)?;
                plan.jobs.push(job_for(&cell_draft, cell_model, &prompt, cell_draft.seed, Some(&group), Some(grid), context)?);
            }
            if adapted > 0 {
                plan.warnings.push(format!("{adapted} cell(s) use a different size because their model does not offer the chosen one."));
            }
        }
    }
    let before = plan.jobs.len();
    plan.jobs = split_by_limit(std::mem::take(&mut plan.jobs), context.catalog);
    if plan.jobs.len() > before {
        plan.split_note = Some(format!(
            "{} renders at most {} images per request, so this is sent as several requests.",
            model.title,
            context.catalog.max_images(model)
        ));
    }
    finish(plan)
}

/// Splits classic jobs that ask for more images than their model renders per request.
fn split_by_limit(jobs: Vec<Job>, catalog: &Catalog) -> Vec<Job> {
    let mut out = Vec::with_capacity(jobs.len());
    for job in jobs {
        match job.model_id.as_ref().and_then(|id| catalog.model(id)) {
            Some(model) if matches!(job.request, JobRequest::Classic { .. }) => out.extend(split_job(job, catalog.max_images(model))),
            _ => out.push(job),
        }
    }
    out
}

/// A classic job as jobs of at most `max` images each; any other job comes back as it is. A
/// fixed seed moves on by the images before each part, so no picture is made twice.
pub(crate) fn split_job(job: Job, max: u32) -> Vec<Job> {
    let JobRequest::Classic { request, .. } = &job.request else { return vec![job] };
    let count = request.count;
    if max == 0 || count <= max {
        return vec![job];
    }
    let mut parts = Vec::new();
    let mut done = 0;
    while done < count {
        let images = (count - done).min(max);
        let mut part = job.clone();
        if let JobRequest::Classic { request, .. } = &mut part.request {
            request.count = images;
            request.seed = request.seed.map(|seed| seed.wrapping_add(u64::from(done)));
        }
        part.expected = images;
        part.estimate = job.estimate.scaled(f64::from(images) / f64::from(count));
        parts.push(part);
        done += images;
    }
    parts
}

/// One image per model with the same prompt: a quick way to compare models.
pub fn showcase(base: &Draft, models: &[RemoteId], prompt: &str, context: &PlanContext<'_>) -> Result<Plan, PlanError> {
    if prompt.trim().is_empty() {
        return Err(DraftError::NoPrompt.into());
    }
    let group = format!("showcase{}", now_millis());
    let prompt = decided(prompt, context)?;
    let prompt = prompt.as_str();
    let asked = context.model(base.model_id.as_ref()).map_or(base.seed, |model| form_seed(base, model));
    let seed = asked.unwrap_or_else(|| SplitMix64(context.seed).next_seed());
    let mut plan = Plan::default();
    for (index, id) in models.iter().enumerate() {
        let model = context.model(Some(id))?;
        let mut draft = Draft { prompt: prompt.to_owned(), count: 1, seed: Some(seed), mode: ComposeMode::Single, ..base.clone() };
        draft.gem_values = Map::new();
        draft.adapt_to(model);
        let grid = GridRef {
            id: group.clone(),
            x: index as u32,
            y: 0,
            x_label: model.title.clone(),
            y_label: String::new(),
            x_axis: "Model".into(),
            y_axis: String::new(),
        };
        plan.jobs.push(job_for(&draft, model, prompt, Some(seed), Some(&group), Some(grid), context)?);
    }
    finish(plan)
}

/// A tool job on one image.
pub fn tool_job(
    tool: ToolKind,
    image: ImageRef,
    second: Option<ImageRef>,
    settings: Map<String, Value>,
    parent: Option<ImageId>,
    prompt: &str,
    profile_id: &str,
) -> Job {
    let request = ToolRequest { tool, image: String::new(), second_image: None, settings: settings.clone(), folder_id: None };
    let estimate = cost::tool(tool);
    let title = match tool {
        ToolKind::Upscale => format!("Upscaled ×{}", settings.get("factor").and_then(Value::as_f64).map_or_else(|| "1.5".to_owned(), cost::amount)),
        other => other.label().to_owned(),
    };
    Job {
        id: JobId(0),
        label: format!("{} · {}", tool.label(), image.describe()),
        request: JobRequest::Tool { request, image, second_image: second },
        state: JobState::Queued,
        estimate,
        expected: 1,
        created_at: now_millis(),
        group: None,
        grid: None,
        parent,
        model_id: None,
        model_title: tool.label().to_owned(),
        params: json!({"tool": tool, "settings": settings, "prompt": prompt, "title": title}),
        attempts: 0,
        profile_id: profile_id.to_owned(),
        timing: Default::default(),
    }
}

pub(crate) fn finish(mut plan: Plan) -> Result<Plan, PlanError> {
    if plan.jobs.len() > MAX_JOBS {
        return Err(PlanError::TooMany(plan.jobs.len()));
    }
    plan.job_count = plan.jobs.len();
    plan.images = plan.jobs.iter().map(|job| job.expected).sum();
    plan.estimate = plan.jobs.iter().map(|job| job.estimate.clone()).sum();
    Ok(plan)
}

/// The job for one prompt with `model`.
fn job_for(
    draft: &Draft,
    model: &Model,
    prompt: &str,
    seed: Option<u64>,
    group: Option<&String>,
    grid: Option<GridRef>,
    context: &PlanContext<'_>,
) -> Result<Job, PlanError> {
    if context.catalog.is_unavailable(model) {
        return Err(PlanError::Unavailable(model.title.clone()));
    }
    let (request, estimate, expected) = match model.kind() {
        ModelKind::Classic => {
            let mut request = draft.classic_request(model, prompt, seed, None, None)?;
            // Input images travel as references and are read when the job is sent.
            let caps = model.capabilities;
            let img2img = draft.img2img.as_ref().filter(|_| caps.img2img);
            let controlnet = draft.controlnet.as_ref().filter(|_| caps.controlnet && superimage_core::request::CONTROLNET_AVAILABLE);
            if let Some(input) = img2img {
                request.img2img = Some(Img2Img { image: String::new(), strength: input.strength.clamp(0.0, 1.0) });
            }
            if let Some(input) = controlnet {
                request.controlnet = Some(ControlNet { image: String::new(), module_id: 1, kind: input.kind.clone() });
            }
            let estimate = cost::classic(model, request.width, request.height, request.count);
            let expected = request.count;
            (
                JobRequest::Classic {
                    request,
                    img2img: img2img.map(|input| input.image.clone()),
                    controlnet: controlnet.map(|input| input.image.clone()),
                },
                estimate,
                expected,
            )
        }
        ModelKind::GemImage | ModelKind::Video => {
            let schema = model.schema().unwrap_or_default();
            let mut values = draft.gem_values.clone();
            if schema.field("positivePrompt").is_some() {
                let text = draft.effective_prompt(prompt);
                if text.is_empty() {
                    return Err(DraftError::NoPrompt.into());
                }
                values.insert("positivePrompt".into(), Value::from(text));
            }
            if schema.field("negativePrompt").is_some() && !draft.negative_prompt.trim().is_empty() {
                values.insert("negativePrompt".into(), Value::from(draft.negative_prompt.trim()));
            }
            if let (Some(seed), Some(field)) = (seed, schema.field("seed")) {
                values.insert("seed".into(), Value::from(seed_for(field, seed)));
            }
            for field in &schema.inputs {
                let missing = values.get(&field.name).is_none_or(|value| value.is_null() || value.as_str().is_some_and(str::is_empty));
                if field.required && missing {
                    return Err(DraftError::MissingField { field: field.label().to_owned() }.into());
                }
            }
            // An empty text is no answer: a model may ask for at least a few letters.
            values.retain(|_, value| !value.is_null() && value.as_str() != Some(""));
            let estimate = cost::gem(model, &values);
            let expected = draft.images_per_job(Some(model));
            let video = model.kind() == ModelKind::Video;
            (
                JobRequest::Gem {
                    request: GemRequest {
                        model_id: model.id.clone(),
                        form_values: values,
                        folder_id: draft.folder_id.clone(),
                        previous_task_id: None,
                        dry_run: false,
                    },
                    video,
                },
                estimate,
                expected,
            )
        }
    };
    let shown_prompt = draft.effective_prompt(prompt);
    let short: String = shown_prompt.chars().take(60).collect();
    Ok(Job {
        id: JobId(0),
        label: format!("{} · {short}", model.title),
        request,
        state: JobState::Queued,
        estimate,
        expected,
        created_at: now_millis(),
        group: group.cloned(),
        grid,
        // The start image, else the image the form was remixed from.
        parent: draft
            .img2img
            .as_ref()
            .and_then(|input| match input.image {
                ImageRef::Library(id) => Some(id),
                _ => None,
            })
            .or(draft.remix_of),
        model_id: Some(model.id.clone()),
        model_title: model.title.clone(),
        params: json!({
            "prompt": shown_prompt,
            "promptAsTyped": prompt,
            "negativePrompt": draft.negative_prompt,
            "width": draft.width,
            "height": draft.height,
            "steps": draft.steps_for(model),
            "guidance": draft.guidance_for(model),
            "sampler": draft.sampler,
            "seed": seed,
            "style": draft.style,
            "character": draft.character,
            "options": draft.options,
            "gemValues": if model.kind() == ModelKind::Classic { Value::Null } else { Value::Object(draft.gem_values.clone()) },
            "model": model.title,
            "modelId": model.id,
            "draft": draft,
        }),
        attempts: 0,
        profile_id: context.profile_id.to_owned(),
        timing: Default::default(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use superimage_core::grid::{Axis, GridPlan};

    fn catalog() -> Catalog {
        let models: Vec<Model> = serde_json::from_value(json!([
            {"id": "a", "title": "Alpha", "type": "diy", "config": {"steps": {"default": 20, "min": 20, "max": 40}, "guidance": {"default": 7, "min": 5, "max": 12},
              "resolutions": [{"width": 512, "height": 512, "creditCost": 1}, {"width": 768, "height": 768, "creditCost": 1.3}]}},
            {"id": "b", "title": "Beta", "type": "diy", "config": {"resolutions": [{"width": 1024, "height": 1024, "creditCost": 2}]}},
            {"id": "g", "title": "Gem", "type": "image", "usesGems": true, "gemPrice": 60,
             "inputSchema": {"inputs": [{"name": "positivePrompt", "type": "textarea", "required": true}, {"name": "numberResults", "type": "slider", "default": 2}]}}
        ]))
        .unwrap();
        Catalog { models, fetched_at: 1, ..Catalog::default() }
    }

    fn context(catalog: &Catalog) -> PlanContext<'_> {
        PlanContext { catalog, wildcards: &[], profile_id: "p", seed: 7 }
    }

    #[test]
    fn a_batch_queues_every_prompt_times_repeats_and_prices_them_all() {
        let catalog = catalog();
        let draft = Draft {
            model_id: Some("a".into()),
            mode: ComposeMode::Batch,
            prompt: "a {red|blue} fox".into(),
            width: 512,
            height: 512,
            count: 2,
            batch: superimage_core::draft::BatchSettings { repeats: 3, ..Default::default() },
            ..Default::default()
        };
        let plan = plan(&draft, &context(&catalog)).unwrap();
        assert_eq!(plan.job_count, 6);
        assert_eq!(plan.images, 12);
        assert!((plan.estimate.cost.credits - 12.0).abs() < 1e-9);
        assert!(plan.jobs.iter().all(|job| job.group == plan.jobs[0].group));
    }

    #[test]
    fn a_model_grid_adapts_each_cell_to_its_model_and_says_so() {
        let catalog = catalog();
        let draft = Draft {
            model_id: Some("a".into()),
            mode: ComposeMode::Grid,
            prompt: "a fox".into(),
            width: 512,
            height: 512,
            grid: GridPlan { x: Some(Axis { kind: AxisKind::Model, values: vec!["a".into(), "b".into()] }), y: None },
            ..Default::default()
        };
        let plan = plan(&draft, &context(&catalog)).unwrap();
        assert_eq!(plan.job_count, 2);
        let JobRequest::Classic { request, .. } = &plan.jobs[1].request else { panic!("classic") };
        assert_eq!((request.width, request.model.as_str()), (1024, "Beta"));
        assert_eq!(plan.jobs[1].grid.as_ref().unwrap().x_label, "Beta");
        assert!(!plan.warnings.is_empty());
        // Every cell shares one seed, so only the model differs.
        let seeds: Vec<Option<u64>> = plan
            .jobs
            .iter()
            .map(|job| match &job.request {
                JobRequest::Classic { request, .. } => request.seed,
                _ => None,
            })
            .collect();
        assert!(seeds[0].is_some() && seeds[0] == seeds[1]);
    }

    #[test]
    fn a_grid_value_outside_the_models_range_is_refused_not_changed_silently() {
        let catalog = catalog();
        let grid =
            |kind, values: &[&str]| GridPlan { x: Some(Axis { kind, values: values.iter().map(|value| (*value).to_owned()).collect() }), y: None };
        let draft = |plan| Draft {
            model_id: Some("a".into()),
            mode: ComposeMode::Grid,
            prompt: "a fox".into(),
            width: 512,
            height: 512,
            grid: plan,
            ..Default::default()
        };
        // Alpha allows guidance 5 to 12 and 20 to 40 steps.
        let low = plan(&draft(grid(AxisKind::Guidance, &["4", "9"])), &context(&catalog)).unwrap_err().to_string();
        assert!(low.contains("Guidance 4") && low.contains("5 to 12"), "{low}");
        let many = plan(&draft(grid(AxisKind::Steps, &["30", "60"])), &context(&catalog)).unwrap_err().to_string();
        assert!(many.contains("Steps 60") && many.contains("20 to 40"), "{many}");
        assert!(plan(&draft(grid(AxisKind::Guidance, &["5", "12"])), &context(&catalog)).is_ok(), "the range's ends are allowed");
    }

    #[test]
    fn a_premium_model_needs_its_required_fields_and_counts_its_results() {
        let catalog = catalog();
        let empty = Draft { model_id: Some("g".into()), ..Default::default() };
        assert!(matches!(plan(&empty, &context(&catalog)), Err(PlanError::Draft(DraftError::NoPrompt))));
        let mut draft = Draft { model_id: Some("g".into()), prompt: "a fox".into(), ..Default::default() };
        draft.adapt_to(catalog.model(&"g".into()).unwrap());
        let plan = plan(&draft, &context(&catalog)).unwrap();
        assert_eq!(plan.images, 2);
        assert!((plan.estimate.cost.gems - 120.0).abs() < 1e-9);
    }

    fn seeds(plan: &Plan) -> Vec<Option<u64>> {
        let seed = |job: &Job| match &job.request {
            JobRequest::Classic { request, .. } => request.seed,
            JobRequest::Gem { request, .. } => request.form_values.get("seed").and_then(Value::as_u64),
            JobRequest::Tool { .. } => None,
        };
        plan.jobs.iter().map(seed).collect()
    }

    #[test]
    fn the_repeats_of_a_batch_with_a_fixed_seed_make_no_picture_twice() {
        let mut catalog = catalog();
        let draft = Draft {
            model_id: Some("a".into()),
            mode: ComposeMode::Batch,
            prompt: "a fox".into(),
            width: 512,
            height: 512,
            count: 4,
            seed: Some(100),
            batch: superimage_core::draft::BatchSettings { repeats: 3, ..Default::default() },
            ..Default::default()
        };
        // A request for four pictures uses four seeds.
        assert_eq!(seeds(&plan(&draft, &context(&catalog)).unwrap()), [Some(100), Some(104), Some(108)]);
        // The same twelve when the model renders only two at a time.
        catalog.limits.max_images.insert("a".into(), 2);
        let split: Vec<u64> = seeds(&plan(&draft, &context(&catalog)).unwrap()).into_iter().flatten().collect();
        assert_eq!(split, [100, 102, 104, 106, 108, 110]);
    }

    #[test]
    fn a_premium_model_uses_the_seed_its_form_shows() {
        let mut catalog = catalog();
        catalog.models.extend(
            serde_json::from_value::<Vec<Model>>(json!([{"id": "s", "title": "Seeded", "type": "image", "usesGems": true, "gemPrice": 5,
                "inputSchema": {"inputs": [{"name": "positivePrompt", "type": "textarea"}, {"name": "seed", "type": "number", "max": 1000}]}}]))
            .unwrap(),
        );
        // 77 is left from another model's form and not shown for this one.
        let mut draft = Draft { model_id: Some("s".into()), prompt: "a fox".into(), seed: Some(77), ..Default::default() };
        assert_eq!(seeds(&plan(&draft, &context(&catalog)).unwrap()), [None], "a random seed, as the empty field says");
        draft.gem_values.insert("seed".into(), json!(40));
        assert_eq!(seeds(&plan(&draft, &context(&catalog)).unwrap()), [Some(40)]);
        // What a library picture's seed or the dice set shows in that field, within its range.
        set_form_seed(&mut draft, catalog.model(&"s".into()), Some(123_456));
        let shown = draft.gem_values["seed"].as_u64().unwrap();
        assert!(shown <= 1000);
        assert_eq!(seeds(&plan(&draft, &context(&catalog)).unwrap()), [Some(shown)]);
        set_form_seed(&mut draft, catalog.model(&"s".into()), None);
        assert_eq!(seeds(&plan(&draft, &context(&catalog)).unwrap()), [None]);
    }

    #[test]
    fn every_cell_of_a_grid_and_every_model_of_a_showcase_gets_the_same_wording() {
        let catalog = catalog();
        let draft = Draft {
            model_id: Some("a".into()),
            mode: ComposeMode::Grid,
            prompt: "a {red|blue|green|white|black} fox".into(),
            width: 512,
            height: 512,
            grid: GridPlan { x: Some(Axis { kind: AxisKind::Steps, values: vec!["20".into(), "25".into(), "30".into(), "35".into()] }), y: None },
            ..Default::default()
        };
        let prompts = |plan: Plan| -> Vec<String> {
            let prompt = |job: &Job| match &job.request {
                JobRequest::Classic { request, .. } => request.prompt.clone(),
                JobRequest::Gem { request, .. } => request.form_values["positivePrompt"].as_str().unwrap_or_default().to_owned(),
                JobRequest::Tool { .. } => String::new(),
            };
            plan.jobs.iter().map(prompt).collect()
        };
        for prompts in [
            prompts(plan(&draft, &context(&catalog)).unwrap()),
            prompts(showcase(&draft, &["a".into(), "b".into(), "g".into()], &draft.prompt, &context(&catalog)).unwrap()),
        ] {
            assert!(prompts.len() > 2 && prompts.iter().all(|prompt| prompt == &prompts[0] && !prompt.contains('{')), "{prompts:?}");
        }
    }

    #[test]
    fn without_a_catalog_or_model_the_plan_says_what_is_missing() {
        let empty = Catalog::default();
        assert_eq!(plan(&Draft::default(), &context(&empty)).unwrap_err(), PlanError::NoCatalog);
        let catalog = catalog();
        assert!(matches!(plan(&Draft::default(), &context(&catalog)), Err(PlanError::Draft(DraftError::NoModel))));
    }
}
