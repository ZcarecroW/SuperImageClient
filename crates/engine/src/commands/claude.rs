//! Claude features. Each starts a background task through the configured Claude runner; the
//! answer lands in [`crate::ClaudeState`].

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use base64::Engine as _;
use serde_json::{Value, json};
use superimage_claude::tasks::{self, ChatMessage, ModelBrief, Prepared};
use superimage_claude::{Attachment, ClaudeError, ClaudeRequest, ClaudeResponse, ClaudeRunner, StreamEvent};
use superimage_core::{ClaudeTask, ComposeMode, ImageId, ModelKind};

use super::{CommandSpec, Params, always};
use crate::events::Event;
use crate::tasks::{TaskId, TaskKind, TaskOutput};
use crate::{CommandError, Notice, Session};

pub const CLAUDE_CHECK: &str = "claude.check";
pub const CLAUDE_IDEAS: &str = "claude.ideas";
pub const CLAUDE_ENHANCE: &str = "claude.enhance";
pub const CLAUDE_TRANSLATE: &str = "claude.translate";
pub const CLAUDE_CRITIQUE: &str = "claude.critique";
pub const CLAUDE_TAG: &str = "claude.tag";
pub const CLAUDE_ADVISE: &str = "claude.advise";
pub const CLAUDE_STORYBOARD: &str = "claude.storyboard";
pub const CLAUDE_STORYBOARD_QUEUE: &str = "claude.storyboardQueue";
pub const CLAUDE_CHAT: &str = "claude.chat";
pub const CLAUDE_CHAT_CLEAR: &str = "claude.chatClear";
pub const CLAUDE_DIRECTOR: &str = "claude.director";
pub const CLAUDE_STOP: &str = "claude.stop";
pub const CLAUDE_APPLY: &str = "claude.apply";

const fn spec(
    id: &'static str,
    label: &'static str,
    help: &'static str,
    params: &'static str,
    enabled: super::Enabled,
    run: super::Run,
) -> CommandSpec {
    CommandSpec { id, label, group: "Claude", help, shortcut: None, params, query: false, spends: false, enabled, run }
}

macro_rules! enabled_for {
    ($name:ident, $task:expr) => {
        fn $name(session: &Session) -> Result<(), &'static str> {
            claude_on(session, $task)
        }
    };
}

enabled_for!(ideas_on, ClaudeTask::Ideas);
enabled_for!(enhance_on, ClaudeTask::Enhance);
enabled_for!(translate_on, ClaudeTask::Translate);
enabled_for!(critique_on, ClaudeTask::Critique);
enabled_for!(tagging_on, ClaudeTask::Tagging);
enabled_for!(advisor_on, ClaudeTask::Advisor);
enabled_for!(storyboard_on, ClaudeTask::Storyboard);
enabled_for!(chat_on, ClaudeTask::Chat);
enabled_for!(director_on, ClaudeTask::Director);

pub(crate) const SPECS: &[CommandSpec] = &[
    spec(CLAUDE_CHECK, "Check Claude Code", "Finds the Claude Code CLI and reports its version.", "{}", always, check),
    spec(
        CLAUDE_IDEAS,
        "Idea to prompts",
        "Claude turns a short idea (any language) into ready prompts for the chosen model.",
        "{idea, count?}",
        ideas_on,
        ideas,
    ),
    spec(
        CLAUDE_ENHANCE,
        "Improve prompt",
        "Claude rewrites the form's prompt (instruction: \"more detail\", \"shorter\", \"as a watercolor\" …).",
        "{instruction?}",
        enhance_on,
        enhance,
    ),
    spec(
        CLAUDE_TRANSLATE,
        "Translate prompt to English",
        "Claude translates the form's prompt into English, keeping wildcard syntax.",
        "{}",
        translate_on,
        translate,
    ),
    spec(
        CLAUDE_CRITIQUE,
        "Critique image",
        "Claude looks at an image and your intent, scores it and proposes a better prompt (sends the image).",
        "{id?, intent?}",
        critique_on,
        critique,
    ),
    spec(CLAUDE_TAG, "Auto-tag images", "Claude gives images a title and tags (sends each image).", "{ids?}", tagging_on, tag),
    spec(CLAUDE_ADVISE, "Ask which model", "Claude recommends models for a goal, from the catalog and your notes.", "{goal}", advisor_on, advise),
    spec(
        CLAUDE_STORYBOARD,
        "Plan a series",
        "Claude plans a consistent series of images as prompts.",
        "{story, shots?, style?}",
        storyboard_on,
        storyboard,
    ),
    CommandSpec {
        spends: true,
        ..spec(
            CLAUDE_STORYBOARD_QUEUE,
            "Generate the series",
            "Queues one job per planned shot with the form's model and settings.",
            "{shots?: [index], confirm?, estimate?}",
            storyboard_on,
            storyboard_queue,
        )
    },
    spec(
        CLAUDE_CHAT,
        "Chat with Claude",
        "Sends a chat message; Claude knows the form and, if allowed, sees the selected image.",
        "{message, includeImage?}",
        chat_on,
        chat,
    ),
    spec(CLAUDE_CHAT_CLEAR, "Clear chat", "Starts the chat over.", "{}", always, chat_clear),
    CommandSpec {
        spends: true,
        ..spec(
            CLAUDE_DIRECTOR,
            "Start creative director",
            "An agent works towards a goal on its own: it plans, generates, reviews and iterates within a credit and image budget.",
            "{goal, budget?: credits, maxImages?, review?, confirm?}",
            director_on,
            director,
        )
    },
    spec(CLAUDE_STOP, "Stop Claude", "Stops the running Claude task(s) (the director too).", "{task?}", always, stop),
    spec(
        CLAUDE_APPLY,
        "Use Claude's suggestion",
        "Puts a suggestion into the form: what = idea (with index), rewrite, translation, critique or description.",
        "{what, index?}",
        always,
        apply_suggestion,
    ),
];

fn claude_on(session: &Session, task: ClaudeTask) -> Result<(), &'static str> {
    let settings = &session.settings.claude;
    if !settings.enabled {
        return Err("Claude is switched off in Settings → Claude.");
    }
    if !settings.task(task).enabled {
        return Err(if task.sends_images() {
            "This Claude feature sends images and is off by default. Switch it on in Settings → Claude."
        } else {
            "This Claude feature is switched off in Settings → Claude."
        });
    }
    if session.busy(&TaskKind::Claude(task)) {
        return Err("Claude is still working on the last request.");
    }
    Ok(())
}

fn check(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let runner = session.services.claude.clone();
    let id = session.start_task(TaskKind::ClaudeCheck, "Checking Claude Code", move |_| {
        runner
            .check()
            .map(|(path, version)| TaskOutput::ClaudeChecked { path: path.to_string_lossy().into_owned(), version })
            .map_err(|error| error.to_string())
    });
    Ok(json!({ "task": id }))
}

/// What Claude is told about the form's model.
fn model_brief(session: &Session) -> ModelBrief {
    match session.draft_model() {
        Some(model) => {
            let note = session.library().model_note(&model.id).ok();
            tasks::brief(model, note.as_ref())
        }
        None => ModelBrief { title: "unknown model".into(), prompt_style: "Natural descriptive sentences.".into(), ..ModelBrief::default() },
    }
}

/// Starts one Claude request for `task` on a worker; `finish` turns the answer into output. The
/// `images` are read and downscaled on the worker too.
fn start(
    session: &mut Session,
    task: ClaudeTask,
    label: &str,
    prepared: Prepared,
    images: Vec<ImageId>,
    finish: impl FnOnce(ClaudeResponse) -> Result<TaskOutput, String> + Send + 'static,
) -> Result<Value, CommandError> {
    let mut request = request_for(session, task, prepared, Vec::new());
    let runner = session.services.claude.clone();
    let library = session.services.library.clone();
    let max_side = session.settings.claude.image_max_side;
    session.claude.clear_error(task);
    let id = session.start_task(TaskKind::Claude(task), label, move |cancel| {
        for image in images {
            request.images.push(attachment(&library, image, max_side)?);
        }
        let response = runner.run(&request, &cancel).map_err(|error| error.to_string())?;
        finish(response)
    });
    Ok(json!({ "task": id }))
}

fn request_for(session: &Session, task: ClaudeTask, prepared: Prepared, images: Vec<Attachment>) -> ClaudeRequest {
    let settings = session.settings.claude.task(task);
    ClaudeRequest {
        model: settings.model,
        effort: settings.effort,
        system: prepared.system,
        prompt: prepared.prompt,
        images,
        json_schema: prepared.schema,
        timeout: Duration::from_secs(u64::from(session.settings.claude.timeout_secs)),
        mcp_config: None,
        allowed_tools: Vec::new(),
    }
}

fn structured(response: &ClaudeResponse) -> Result<&Value, String> {
    response.structured.as_ref().ok_or_else(|| "Claude answered without the expected structure. Try again.".to_owned())
}

fn ideas(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLAUDE_IDEAS, params);
    let idea = p.str("idea")?;
    if idea.trim().is_empty() {
        return Err(CommandError::BadParam { command: CLAUDE_IDEAS, name: "idea", expected: "a few words about what you want" });
    }
    let count = p.opt_u64("count")?.map_or(session.settings.claude.idea_count, |count| count.clamp(1, 12) as u32);
    let prepared = tasks::ideas(&idea, &model_brief(session), count, &session.settings.claude.house_style);
    session.claude.ideas_for = idea;
    start(session, ClaudeTask::Ideas, "Writing prompts", prepared, Vec::new(), |response| {
        let ideas = tasks::parse_ideas(structured(&response)?);
        if ideas.is_empty() { Err("Claude returned no prompts.".into()) } else { Ok(TaskOutput::Ideas(ideas)) }
    })
}

fn enhance(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let instruction = Params::new(CLAUDE_ENHANCE, params).opt_str("instruction")?.unwrap_or_default();
    let draft = session.draft();
    if draft.prompt.trim().is_empty() {
        return Err(CommandError::Failed("Write a prompt first; Claude improves what is there.".into()));
    }
    let prepared = tasks::enhance(&draft.prompt, &draft.negative_prompt, &instruction, &model_brief(session), &session.settings.claude.house_style);
    start(session, ClaudeTask::Enhance, "Improving the prompt", prepared, Vec::new(), |response| {
        tasks::parse_rewrite(structured(&response)?).map(TaskOutput::Rewrite).ok_or_else(|| "Claude returned no prompt.".into())
    })
}

fn translate(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    let text = session.draft().prompt.clone();
    if text.trim().is_empty() {
        return Err(CommandError::Failed("There is no prompt to translate.".into()));
    }
    start(session, ClaudeTask::Translate, "Translating", tasks::translate(&text), Vec::new(), |response| {
        tasks::parse_translation(structured(&response)?).map(TaskOutput::Translation).ok_or_else(|| "Claude returned no translation.".into())
    })
}

/// A library image downscaled for Claude (fewer tokens), as an attachment. Reads and re-encodes
/// the file: call it on a worker, never in a command.
fn attachment(library: &superimage_library::Library, id: ImageId, max_side: u32) -> Result<Attachment, String> {
    let bytes = library.read_file(id).map_err(|error| format!("Image #{id}: {error}"))?;
    let jpeg = superimage_library::downscale_jpeg(&bytes, max_side, 85).map_err(|error| format!("Image #{id}: {error}"))?;
    Ok(Attachment { media_type: "image/jpeg".into(), base64: base64::engine::general_purpose::STANDARD.encode(jpeg) })
}

fn critique(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLAUDE_CRITIQUE, params);
    let id = p.image("id", session)?;
    let intent = p.opt_str("intent")?.unwrap_or_default();
    let image = session
        .library()
        .get(id)
        .map_err(|error| CommandError::Failed(error.to_string()))?
        .ok_or_else(|| CommandError::NotFound(format!("There is no library image #{id}.")))?;
    if image.is_video() {
        return Err(CommandError::Failed("Claude can critique images, not videos.".into()));
    }
    let brief = image
        .model_id
        .as_ref()
        .and_then(|model| session.catalog.model(model))
        .map(|model| tasks::brief(model, None))
        .unwrap_or_else(|| model_brief(session));
    let settings = format!(
        "{} × {}, model {}, seed {:?}, {}",
        image.width,
        image.height,
        image.model_title,
        image.seed,
        image.params.get("steps").map(Value::to_string).unwrap_or_default()
    );
    let prepared = tasks::critique(&intent, &image.prompt, &image.negative_prompt, &brief, &settings);
    start(session, ClaudeTask::Critique, "Reviewing the image", prepared, vec![id], move |response| {
        tasks::parse_critique(structured(&response)?)
            .map(|critique| TaskOutput::Critique { image: id, critique })
            .ok_or_else(|| "Claude returned no review.".into())
    })
}

fn tag(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let ids = Params::new(CLAUDE_TAG, params).images("ids", session)?;
    let ids: Vec<ImageId> = ids.into_iter().take(100).collect();
    let existing: Vec<String> = session.library().all_tags().unwrap_or_default().into_iter().map(|(tag, _)| tag).collect();
    let images = session.library().get_many(&ids).map_err(|error| CommandError::Failed(error.to_string()))?;
    let mut work = Vec::new();
    for image in images.into_iter().filter(|image| !image.is_video()) {
        let prepared = tasks::tagging(&image.prompt, &existing);
        work.push((image.id, request_for(session, ClaudeTask::Tagging, prepared, Vec::new())));
    }
    if work.is_empty() {
        return Err(CommandError::Failed("There are no images to tag (videos are skipped).".into()));
    }
    let runner = session.services.claude.clone();
    let library = session.services.library.clone();
    let max_side = session.settings.claude.image_max_side;
    session.claude.clear_error(ClaudeTask::Tagging);
    let id = session.start_task(TaskKind::Claude(ClaudeTask::Tagging), &format!("Tagging {} image(s)", work.len()), move |cancel| {
        let mut done = Vec::new();
        let mut failed = 0;
        let mut last_error = None;
        for (image, mut request) in work {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            // Read here, on the worker: up to 100 files. One unreadable file is one failure.
            match attachment(&library, image, max_side) {
                Ok(attached) => request.images = vec![attached],
                Err(error) => {
                    failed += 1;
                    last_error = Some(error);
                    continue;
                }
            }
            let answer = match runner.run(&request, &cancel) {
                Ok(response) => response.structured.as_ref().and_then(tasks::parse_tagging),
                // Stopped by the user: not a failure of this image.
                Err(ClaudeError::Cancelled) => break,
                // Not installed or not signed in: the next image would fail the same way.
                Err(error) if is_setup_problem(&error) && done.is_empty() => return Err(error.to_string()),
                Err(error) => {
                    last_error = Some(error.to_string());
                    None
                }
            };
            match answer {
                Some(tagging) => {
                    // Store as each answer arrives, so a cancelled run keeps what it did.
                    if !tagging.title.trim().is_empty() {
                        let _ = library.set_title(image, tagging.title.trim());
                    }
                    let _ = library.add_tags(&[image], &tagging.tags);
                    done.push((image, tagging));
                }
                None => failed += 1,
            }
        }
        match last_error {
            Some(error) if done.is_empty() => Err(error),
            _ => Ok(TaskOutput::Tagged { done, failed }),
        }
    });
    Ok(json!({ "task": id }))
}

fn advise(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let goal = Params::new(CLAUDE_ADVISE, params).str("goal")?;
    if session.catalog.is_empty() {
        return Err(CommandError::Failed("Load the models first.".into()));
    }
    let notes = session.library().model_notes().unwrap_or_default();
    let briefs: Vec<ModelBrief> =
        session.catalog.models.iter().map(|model| tasks::brief(model, notes.iter().find(|note| note.model_id == model.id))).collect();
    session.claude.advice_goal = goal.clone();
    start(session, ClaudeTask::Advisor, "Choosing models", tasks::advisor(&goal, &briefs), Vec::new(), |response| {
        tasks::parse_advice(structured(&response)?).map(TaskOutput::Advice).ok_or_else(|| "Claude recommended nothing.".into())
    })
}

fn storyboard(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLAUDE_STORYBOARD, params);
    let story = p.str("story")?;
    let shots = p.opt_u64("shots")?.unwrap_or(6).clamp(2, 24) as u32;
    let style = p.opt_str("style")?.unwrap_or_default();
    let prepared = tasks::storyboard(&story, shots, &model_brief(session), &style, &session.settings.claude.house_style);
    start(session, ClaudeTask::Storyboard, "Planning the series", prepared, Vec::new(), |response| {
        tasks::parse_storyboard(structured(&response)?).map(TaskOutput::Storyboard).ok_or_else(|| "Claude planned no shots.".into())
    })
}

fn storyboard_queue(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLAUDE_STORYBOARD_QUEUE, params);
    let confirmed = p.bool_or("confirm", false)?;
    let board = session.claude.storyboard.clone().ok_or_else(|| CommandError::Failed("Plan a series first.".into()))?;
    let chosen: Vec<usize> = match p.get("shots") {
        Some(Value::Array(items)) => items.iter().filter_map(Value::as_u64).map(|index| index as usize).collect(),
        _ => (0..board.shots.len()).collect(),
    };
    let seed = session.random.next_u64();
    let profile = session.active_profile_id();
    let mut base = session.draft().clone();
    base.mode = ComposeMode::Single;
    // Models without a negative prompt leave it out.
    if !board.negative_prompt.trim().is_empty() {
        base.negative_prompt = board.negative_prompt.clone();
    }
    let group = format!("story{}", superimage_core::now_millis());
    let mut jobs = Vec::new();
    for (position, index) in chosen.iter().enumerate() {
        let Some(shot) = board.shots.get(*index) else { continue };
        let draft = superimage_core::Draft { prompt: shot.prompt.clone(), ..base.clone() };
        let context = crate::planning::PlanContext {
            catalog: &session.catalog,
            wildcards: &[],
            profile_id: &profile,
            seed: seed.wrapping_add(position as u64),
        };
        let mut plan = crate::planning::plan(&draft, &context).map_err(|error| CommandError::Failed(error.to_string()))?;
        for job in &mut plan.jobs {
            job.group = Some(group.clone());
            job.label = format!("{} · {}", board.title, shot.title);
            if let Some(params) = job.params.as_object_mut() {
                params.insert("title".into(), Value::from(format!("{}: {}", board.title, shot.title)));
            }
        }
        jobs.extend(plan.jobs);
    }
    let estimate: superimage_core::Estimate = jobs.iter().map(|job| job.estimate.clone()).sum();
    if p.bool_or("estimate", false)? {
        return Ok(json!({ "jobCount": jobs.len(), "estimate": estimate }));
    }
    super::generate::guard(session, CLAUDE_STORYBOARD_QUEUE, &estimate, confirmed)?;
    let ids = session.queue_jobs(jobs);
    Ok(json!({ "jobs": ids }))
}

/// What the chat is told about the user's work.
fn chat_context(session: &Session) -> String {
    let draft = session.draft();
    let model = session.draft_model().map_or_else(|| "none".to_owned(), |model| format!("{} ({})", model.title, model.kind().label()));
    format!(
        "Model: {model}\nPrompt: {}\nNegative prompt: {}\nSize: {} × {}, images per job: {}, seed: {:?}",
        draft.prompt, draft.negative_prompt, draft.width, draft.height, draft.count, draft.seed
    )
}

fn chat(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLAUDE_CHAT, params);
    let message = p.str("message")?;
    if message.trim().is_empty() {
        return Err(CommandError::BadParam { command: CLAUDE_CHAT, name: "message", expected: "a message" });
    }
    let include_image = p.bool_or("includeImage", false)?;
    let mut images = Vec::new();
    let mut context = chat_context(session);
    if include_image && let Some(id) = session.focused_image() {
        if !session.settings.claude.is_enabled(ClaudeTask::Critique) {
            return Err(CommandError::Failed("Sending images to Claude is off. Switch on \"Critique image\" in Settings → Claude.".into()));
        }
        images.push(id);
        context.push_str(&format!("\nThe attached image is library image #{id}."));
    }
    session.claude.chat.push(ChatMessage { role: "user".into(), text: message });
    let prepared = tasks::chat(&session.claude.chat, &context);
    start(session, ClaudeTask::Chat, "Claude is answering", prepared, images, |response| Ok(TaskOutput::ChatReply(response.text)))
}

fn chat_clear(session: &mut Session, _: &Value) -> Result<Value, CommandError> {
    session.claude.chat.clear();
    session.claude.clear_error(ClaudeTask::Chat);
    // An answer still on its way would start the new chat with a reply to nothing.
    let answering: Vec<TaskId> =
        session.tasks.values().filter(|task| task.outcome.is_none() && task.kind == TaskKind::Claude(ClaudeTask::Chat)).map(|task| task.id).collect();
    for id in answering {
        session.cancel_task(id);
    }
    Ok(Value::Null)
}

fn director(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLAUDE_DIRECTOR, params);
    let goal = p.str("goal")?;
    let budget = p.opt_f64("budget")?.unwrap_or(20.0).clamp(1.0, 10_000.0);
    let max_images = p.opt_u64("maxImages")?.unwrap_or(12).clamp(1, 200) as u32;
    let review = p.bool_or("review", true)?;
    let Some(cli) = session.cli_exe().filter(|path| path.exists()) else {
        return Err(CommandError::Failed(
            "The creative director needs superimage-cli next to the app (it is the agent's MCP server). Reinstall the app.".into(),
        ));
    };
    // Its budget is what it may spend: above the ask-before amount, the user confirms it first.
    let planned = superimage_core::Estimate::exact(superimage_core::Cost::credits(budget));
    super::generate::guard(session, CLAUDE_DIRECTOR, &planned, p.bool_or("confirm", false)?)?;
    let briefs: Vec<ModelBrief> =
        session.catalog.models.iter().filter(|model| model.kind() != ModelKind::Video).map(|model| tasks::brief(model, None)).collect();
    let prepared = tasks::director(&goal, budget, max_images, &briefs, review);
    let mut request = request_for(session, ClaudeTask::Director, prepared, Vec::new());
    request.timeout = Duration::from_secs(60 * 60);
    let mut args = vec![
        "mcp".to_owned(),
        "--max-credits".to_owned(),
        budget.to_string(),
        "--max-images".to_owned(),
        max_images.to_string(),
        "--bridge".to_owned(),
    ];
    if !review {
        args.push("--no-images".to_owned());
    }
    request.mcp_config = Some(json!({ "mcpServers": { "superimage": { "command": cli.to_string_lossy(), "args": args } } }));
    request.allowed_tools = vec!["mcp__superimage".to_owned()];
    let runner = session.services.claude.clone();
    let events = session.events_tx.clone();
    let id = session.start_task(TaskKind::Claude(ClaudeTask::Director), "Creative director", move |cancel| {
        let mut on_event = |event: StreamEvent| {
            let _ = events.send(Event::Stream(event));
        };
        let response = runner.run_streaming(&request, &cancel, &mut on_event).map_err(|error| error.to_string())?;
        Ok(TaskOutput::DirectorDone { report: response.text })
    });
    // Stopping the director and stopping its task are the same flag.
    let cancel = session.tasks.get(&id).map_or_else(|| Arc::new(AtomicBool::new(false)), |task| task.cancel.clone());
    session.claude.director = crate::DirectorState { running: true, goal, budget, log: Vec::new(), report: None, error: None, cancel };
    Ok(json!({ "task": id }))
}

fn stop(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let only = Params::new(CLAUDE_STOP, params).opt_u64("task")?.map(TaskId);
    let running: Vec<TaskId> = session
        .tasks
        .values()
        .filter(|task| task.outcome.is_none() && matches!(task.kind, TaskKind::Claude(_)) && only.is_none_or(|id| id == task.id))
        .map(|task| task.id)
        .collect();
    for id in &running {
        session.cancel_task(*id);
    }
    // Stopping one task (which the director's own may be) leaves the others at work.
    if only.is_none() {
        session.claude.director.cancel.store(true, Ordering::Relaxed);
    }
    Ok(json!({ "stopped": running.len() }))
}

fn apply_suggestion(session: &mut Session, params: &Value) -> Result<Value, CommandError> {
    let p = Params::new(CLAUDE_APPLY, params);
    let what = p.str("what")?;
    let (prompt, negative) = match what.as_str() {
        "idea" => {
            let index = p.opt_u64("index")?.unwrap_or(0) as usize;
            let idea = session.claude.ideas.get(index).cloned().ok_or_else(|| CommandError::NotFound("There is no such idea.".into()))?;
            (idea.prompt, Some(idea.negative_prompt).filter(|negative| !negative.is_empty()))
        }
        "rewrite" => {
            let rewrite = session.claude.rewrite.clone().ok_or_else(|| CommandError::NotFound("There is no rewrite.".into()))?;
            (rewrite.prompt, Some(rewrite.negative_prompt).filter(|negative| !negative.is_empty()))
        }
        "translation" => (session.claude.translation.clone().ok_or_else(|| CommandError::NotFound("There is no translation.".into()))?, None),
        "critique" => {
            let (_, critique) = session.claude.critique.clone().ok_or_else(|| CommandError::NotFound("There is no review.".into()))?;
            (critique.prompt, Some(critique.negative_prompt).filter(|negative| !negative.is_empty()))
        }
        "description" => (
            session
                .claude
                .descriptions
                .last()
                .map(|(_, text)| text.clone())
                .ok_or_else(|| CommandError::NotFound("There is no description.".into()))?,
            None,
        ),
        _ => {
            return Err(CommandError::BadParam {
                command: CLAUDE_APPLY,
                name: "what",
                expected: "idea, rewrite, translation, critique or description",
            });
        }
    };
    session.edit("Use Claude's prompt", |workspace| {
        workspace.draft.prompt = prompt;
        if let Some(negative) = negative {
            workspace.draft.negative_prompt = negative;
        }
        Ok(())
    })?;
    // Taken: it is not offered again when the prompt changes.
    if matches!(what.as_str(), "rewrite" | "translation") {
        session.claude.rewrite = None;
        session.claude.translation = None;
    }
    Ok(Value::Null)
}

/// Folds a Claude answer into the state.
pub(crate) fn apply(session: &mut Session, _id: TaskId, output: TaskOutput) -> Value {
    let state = &mut session.claude;
    match output {
        TaskOutput::Ideas(ideas) => {
            state.ideas = ideas;
            serde_json::to_value(&state.ideas).unwrap_or_default()
        }
        // The form offers the newest answer: an older one of the other kind is out of date.
        TaskOutput::Rewrite(rewrite) => {
            let value = serde_json::to_value(&rewrite).unwrap_or_default();
            state.rewrite = Some(rewrite);
            state.translation = None;
            value
        }
        TaskOutput::Translation(text) => {
            state.translation = Some(text.clone());
            state.rewrite = None;
            json!({ "text": text })
        }
        TaskOutput::Critique { image, critique } => {
            let value = serde_json::to_value(&critique).unwrap_or_default();
            state.critique = Some((image, critique));
            value
        }
        TaskOutput::Tagged { done, failed } => {
            state.tagged = done.len();
            let value = json!({ "tagged": done.len(), "failed": failed });
            if failed > 0 {
                session.notice(Notice::error("Some images were not tagged", format!("{failed} image(s) got no answer from Claude.")));
            }
            session.library_changed();
            value
        }
        TaskOutput::Advice(advice) => {
            let value = serde_json::to_value(&advice).unwrap_or_default();
            state.advice = Some(advice);
            value
        }
        TaskOutput::Storyboard(board) => {
            let value = serde_json::to_value(&board).unwrap_or_default();
            state.storyboard = Some(board);
            value
        }
        TaskOutput::ChatReply(text) => {
            if !state.chat.is_empty() {
                state.chat.push(ChatMessage { role: "assistant".into(), text: text.clone() });
            }
            json!({ "reply": text })
        }
        TaskOutput::DirectorDone { report } => {
            state.director.running = false;
            state.director.report = Some(report.clone());
            session.library_changed();
            session.notice(Notice {
                kind: crate::NoticeKind::Success,
                title: "The creative director finished".into(),
                body: report.chars().take(200).collect(),
                desktop: true,
            });
            json!({ "report": report })
        }
        TaskOutput::ClaudeChecked { path, version } => {
            state.status = Some(Ok((path.clone(), version.clone())));
            json!({ "path": path, "version": version })
        }
        _ => Value::Null,
    }
}

/// Maps Claude errors for scripts (kept for the CLI's exit codes).
pub fn is_setup_problem(error: &ClaudeError) -> bool {
    matches!(error, ClaudeError::NotFound | ClaudeError::NotLoggedIn(_))
}

/// Runs a Claude request directly (the CLI's `claude` subcommands, which wait anyway).
pub fn run_blocking(runner: &dyn ClaudeRunner, request: &ClaudeRequest) -> Result<ClaudeResponse, ClaudeError> {
    runner.run(request, &AtomicBool::new(false))
}
