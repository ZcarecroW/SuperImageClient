//! The Claude page: the Claude features that need room of their own, one tab each (ideas,
//! storyboard, model advisor, creative director, auto-tagging).
//!
//! Every tab runs an engine command (`claude.*`); the answers land in the session's Claude state
//! and are drawn from there, so a result stays when the page is left and opened again. A tab whose
//! feature is switched off says why and links to Settings → Claude.

use egui::{CornerRadius, Frame, Margin, RichText, Ui};
use serde_json::{Value, json};
use superimage_claude::StreamEvent;
use superimage_claude::tasks::PromptIdea;
use superimage_core::{ClaudeTask, Estimate, ImageId, LibraryQuery, Model, ModelKind};
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskKind};

use super::settings::{Section, banner};
use crate::app::{App, Page};
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// The widest the page content grows.
const CONTENT_MAX: f32 = 860.0;
/// Width of a slider in a row.
const SLIDER: f32 = 220.0;
/// Width of a number field.
const NUMBER_FIELD: f32 = 96.0;
/// Width of the style field of the storyboard.
const WIDE_FIELD: f32 = 420.0;
/// Height of the director's log before it scrolls.
const LOG_HEIGHT: f32 = 320.0;
/// Width of the "working" indicator.
const PROGRESS: f32 = 120.0;
/// Most characters of a tool call's input shown in the log.
const INPUT_PREVIEW: usize = 180;
/// Library entries looked at to find untagged pictures.
const UNTAGGED_SCAN: u32 = 600;
/// The MCP server's tool prefix, left out in the log.
const TOOL_PREFIX: &str = "mcp__superimage__";

/// The tabs, in order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Ideas,
    Storyboard,
    Advisor,
    Director,
    Tagging,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Ideas, Tab::Storyboard, Tab::Advisor, Tab::Director, Tab::Tagging];

    pub fn label(self) -> &'static str {
        match self {
            Tab::Ideas => "Ideas",
            Tab::Storyboard => "Storyboard",
            Tab::Advisor => "Model advisor",
            Tab::Director => "Creative director",
            Tab::Tagging => "Auto-tag",
        }
    }

    fn task(self) -> ClaudeTask {
        match self {
            Tab::Ideas => ClaudeTask::Ideas,
            Tab::Storyboard => ClaudeTask::Storyboard,
            Tab::Advisor => ClaudeTask::Advisor,
            Tab::Director => ClaudeTask::Director,
            Tab::Tagging => ClaudeTask::Tagging,
        }
    }

    /// The command whose `enabled` check says why the tab cannot work.
    fn command(self) -> &'static str {
        match self {
            Tab::Ideas => c::CLAUDE_IDEAS,
            Tab::Storyboard => c::CLAUDE_STORYBOARD,
            Tab::Advisor => c::CLAUDE_ADVISE,
            Tab::Director => c::CLAUDE_DIRECTOR,
            Tab::Tagging => c::CLAUDE_TAG,
        }
    }
}

/// "Generate all": what queueing every idea costs, shown before anything is queued.
struct GenerateAll {
    /// The prompts it was priced for (a new set of ideas drops it).
    prompts: Vec<String>,
    model: String,
    requests: Vec<Value>,
    estimate: Estimate,
    images: u64,
    problem: Option<String>,
}

pub struct AssistantPage {
    tab: Tab,
    idea: String,
    /// Prompts per request; `None`: the number from Settings → Claude.
    count: Option<u32>,
    story: String,
    shots: u32,
    style: String,
    goal: String,
    director_goal: String,
    budget: String,
    max_images: u32,
    review: bool,
    /// Auto-tag the most recent untagged pictures instead of the selection.
    tag_recent: bool,
    tag_count: u32,
    generate_all: Option<GenerateAll>,
    /// Untagged pictures by (library revision, how many).
    untagged: Option<(u64, u32, Vec<ImageId>)>,
}

impl Default for AssistantPage {
    fn default() -> Self {
        Self {
            tab: Tab::Ideas,
            idea: String::new(),
            count: None,
            story: String::new(),
            shots: 6,
            style: String::new(),
            goal: String::new(),
            director_goal: String::new(),
            budget: "20".into(),
            max_images: 12,
            review: false,
            tag_recent: true,
            tag_count: 10,
            generate_all: None,
            untagged: None,
        }
    }
}

impl AssistantPage {
    /// Shows `tab` the next time the page is drawn.
    pub fn open(&mut self, tab: Tab) {
        self.tab = tab;
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    egui::ScrollArea::vertical().id_salt("assistant-page").auto_shrink([false, false]).show(ui, |ui| {
        Frame::NONE.inner_margin(Margin::same(t.space.pad_dialog as i8)).show(ui, |ui| {
            ui.set_max_width(ui.available_width().min(CONTENT_MAX));
            header(app, ui, &t);
            ui.add_space(t.space.section);
            ui.horizontal_wrapped(|ui| {
                for tab in Tab::ALL {
                    if widgets::chip(ui, tab.label(), app.assistant.tab == tab).on_hover_text(tab.task().help()).clicked() {
                        app.assistant.tab = tab;
                    }
                }
            });
            ui.add_space(t.space.stack);
            let tab = app.assistant.tab;
            let enabled = feature_line(app, ui, &t, tab);
            ui.add_space(t.space.section);
            ui.add_enabled_ui(enabled, |ui| match tab {
                Tab::Ideas => ideas(app, ui, &t),
                Tab::Storyboard => storyboard(app, ui, &t),
                Tab::Advisor => advisor(app, ui, &t),
                Tab::Director => director(app, ui, &t),
                Tab::Tagging => tagging(app, ui, &t),
            });
        });
    });
}

fn open_settings(app: &mut App) {
    app.settings.open(Section::Claude);
    app.go(Page::Settings);
}

/// Title, Claude Code's state, what Claude cost, and the way to the settings.
fn header(app: &mut App, ui: &mut Ui, t: &Tokens) {
    widgets::page_title(ui, "Claude");
    let status = app.session.claude().status.clone();
    let cost = app.session.claude().cost_usd;
    ui.horizontal_wrapped(|ui| {
        match &status {
            Some(Ok((path, version))) => {
                icons::show(ui, Icon::Check, t.size.icon_sm, t.status.good.fg);
                widgets::muted(ui, format!("Claude Code {version}")).on_hover_text(path);
            }
            Some(Err(_)) => {
                icons::show(ui, Icon::Warning, t.size.icon_sm, t.status.bad.fg);
                widgets::muted(ui, "Claude Code is not available");
            }
            None => {
                widgets::muted(ui, if app.session.busy(&TaskKind::ClaudeCheck) { "Looking for Claude Code…" } else { "Claude Code not checked yet" });
            }
        }
        if cost > 0.0 {
            widgets::muted(ui, format!("· ${cost:.2} this session")).on_hover_text("What Claude Code reported for the requests of this session.");
        }
        widgets::info(ui, "Every feature runs through Claude Code on this computer, on your Claude plan or API key. Features that look at pictures send them downscaled and are off until you switch them on.");
        let settings = ui.add(egui::Link::new(RichText::new("Settings → Claude").size(t.font.label).color(t.accent.text)));
        if settings.on_hover_text("Switch features on or off and choose their models.").clicked() {
            open_settings(app);
        }
    });
    if let Some(Err(error)) = &status {
        banner(ui, &t.status.bad, Icon::Warning, error);
    }
}

/// What the tab's feature runs on, or why it is off. Returns whether the tab can be used.
fn feature_line(app: &mut App, ui: &mut Ui, t: &Tokens, tab: Tab) -> bool {
    let task = tab.task();
    let settings = app.session.settings().claude.clone();
    widgets::muted(ui, task.help());
    if settings.is_enabled(task) {
        let current = settings.task(task);
        let effort = if current.effort.is_empty() { "Claude Code's default effort".to_owned() } else { format!("{} effort", current.effort) };
        widgets::faint(ui, format!("Runs on {} with {effort}.", current.model));
        return true;
    }
    ui.add_space(t.space.stack);
    let reason = app.session.disabled_reason(tab.command()).unwrap_or("This Claude feature is switched off in Settings → Claude.");
    banner(ui, &t.status.warn, Icon::Info, reason);
    if widgets::button(ui, "Open Settings → Claude", Variant::Secondary).clicked() {
        open_settings(app);
    }
    false
}

/// A progress line while a feature works, else the feature's last error.
fn working(app: &App, ui: &mut Ui, t: &Tokens, task: ClaudeTask, text: &str) {
    if app.session.busy(&TaskKind::Claude(task)) {
        ui.horizontal(|ui| {
            widgets::progress(ui, None, PROGRESS);
            widgets::muted(ui, text);
        });
    } else if let Some(error) = app.session.claude().error(task) {
        banner(ui, &t.status.bad, Icon::Warning, error);
    }
}

/// A slider row over whole numbers.
fn count_row(ui: &mut Ui, label: &str, help: &str, value: &mut u32, range: std::ops::RangeInclusive<u32>) {
    widgets::row(ui, label, Some(help), |ui, _| {
        let mut number = *value as f32;
        if widgets::slider(ui, &mut number, *range.start() as f32..=*range.end() as f32, 1.0, SLIDER, label).changed() {
            *value = number.round() as u32;
        }
        widgets::mono(ui, value.to_string());
    });
}

/// Body text that wraps and can be selected (prompts, reports).
fn selectable(ui: &mut Ui, text: &str, color: egui::Color32) {
    let t = Tokens::get(ui.ctx());
    ui.add(egui::Label::new(RichText::new(text).size(t.font.label).color(color)).selectable(true).wrap());
}

fn primary(ui: &mut Ui, enabled: bool, label: &str, why: Option<&str>) -> bool {
    let response = ui.add_enabled_ui(enabled, |ui| widgets::button(ui, label, Variant::Primary)).inner;
    let response = match why {
        Some(why) => response.on_disabled_hover_text(why),
        None => response,
    };
    response.clicked()
}

// --- Ideas -----------------------------------------------------------------------------------------

fn ideas(app: &mut App, ui: &mut Ui, t: &Tokens) {
    widgets::section(
        ui,
        "Your idea",
        Some(
            "A few words in any language. Claude writes ready English prompts for the model chosen on the Create page, in that model's prompt style.",
        ),
    );
    widgets::text_area(
        ui,
        &mut app.assistant.idea,
        "Your idea, in any language (e.g. a fox in the snow, watercolour)",
        2,
        egui::Id::unique("assistant-idea"),
    );
    let mut count = app.assistant.count.unwrap_or(app.session.settings().claude.idea_count);
    let before = count;
    count_row(ui, "Prompts", "How many prompts Claude writes. The default is set in Settings → Claude.", &mut count, 1..=12);
    if count != before {
        app.assistant.count = Some(count);
    }
    match app.session.draft_model() {
        Some(model) => widgets::faint(ui, format!("For {}, the model of the Create form.", model.title)),
        None => widgets::faint(ui, "No model is chosen on the Create page, so the prompts are general."),
    };
    ui.add_space(t.space.item);
    let busy = app.session.busy(&TaskKind::Claude(ClaudeTask::Ideas));
    let ready = !busy && !app.assistant.idea.trim().is_empty();
    if primary(ui, ready, "Write prompts", Some("Write a few words about what you want first.")) {
        let idea = app.assistant.idea.trim().to_owned();
        app.run(c::CLAUDE_IDEAS, json!({"idea": idea, "count": count}));
    }
    working(app, ui, t, ClaudeTask::Ideas, "Claude is writing prompts…");
    let found = app.session.claude().ideas.clone();
    if found.is_empty() {
        return;
    }
    ui.add_space(t.space.section);
    let heading = app.session.claude().ideas_for.clone();
    widgets::section(ui, &format!("Prompts for \"{heading}\""), None);
    for (index, idea) in found.iter().enumerate() {
        widgets::card_frame(t).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(&idea.title).family(theme::semibold()).size(t.font.title));
            selectable(ui, &idea.prompt, t.text.normal);
            if !idea.negative_prompt.is_empty() {
                selectable(ui, &format!("Avoid: {}", idea.negative_prompt), t.text.muted);
            }
            if !idea.notes.is_empty() {
                widgets::faint(ui, &idea.notes);
            }
            if widgets::named(widgets::button(ui, "Use this prompt", Variant::Secondary), &format!("Use prompt {}: {}", index + 1, idea.title))
                .on_hover_text("Puts it into the Create form.")
                .clicked()
                && app.run(c::CLAUDE_APPLY, json!({"what": "idea", "index": index})).is_some()
            {
                app.go(Page::Create);
            }
        });
        ui.add_space(t.space.stack);
    }
    generate_all(app, ui, t, &found);
}

/// The parameters of one `generate.request` for an idea, with the form's model, size and count.
fn request_for(model: &Model, draft: &superimage_core::Draft, idea: &PromptIdea) -> Value {
    let mut params =
        json!({"model": model.id, "prompt": idea.prompt, "width": draft.width, "height": draft.height, "count": draft.count, "title": idea.title});
    if model.kind() == ModelKind::Classic && !idea.negative_prompt.is_empty() {
        params["negativePrompt"] = json!(idea.negative_prompt);
    }
    params
}

fn generate_all(app: &mut App, ui: &mut Ui, t: &Tokens, found: &[PromptIdea]) {
    let prompts: Vec<String> = found.iter().map(|idea| idea.prompt.clone()).collect();
    if app.assistant.generate_all.as_ref().is_some_and(|plan| plan.prompts != prompts) {
        app.assistant.generate_all = None;
    }
    let Some(model) = app.session.draft_model().cloned() else {
        widgets::faint(ui, "Choose a model on the Create page to generate all of them at once.");
        return;
    };
    let Some(plan) = app.assistant.generate_all.as_ref() else {
        let label = format!("Generate all {}…", found.len());
        let response = ui
            .add_enabled_ui(app.session.enabled(c::GENERATE_QUOTE), |ui| widgets::icon_text_button(ui, Icon::Create, &label, Variant::Accent))
            .inner;
        let response = response.on_hover_text(format!(
            "One request per prompt with {}, at the size and image count of the Create form. Shows the price first.",
            model.title
        ));
        if response.clicked() {
            app.assistant.generate_all = Some(price_all(app, &model, found, prompts));
        }
        return;
    };
    let (requests, line, problem) = (plan.requests.clone(), plan_line(plan), plan.problem.clone());
    widgets::card_frame(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(line).size(t.font.body));
        if let Some(problem) = &problem {
            banner(ui, &t.status.warn, Icon::Warning, &format!("Not every prompt can be priced: {problem}"));
        }
        widgets::faint(ui, "Your limits still apply. Nothing is queued until you press Queue.");
        ui.horizontal(|ui| {
            if widgets::button(ui, "Queue them", Variant::Accent).clicked() {
                let mut queued = 0;
                for mut params in requests {
                    params["confirm"] = json!(true);
                    if app.run(c::GENERATE_REQUEST, params).is_some() {
                        queued += 1;
                    }
                }
                app.assistant.generate_all = None;
                if queued > 0 {
                    app.toast(NoticeKind::Success, "Queued", format!("{queued} request(s). Results appear on the Create page and in the Library."));
                }
            }
            if widgets::button(ui, "Cancel", Variant::Ghost).clicked() {
                app.assistant.generate_all = None;
            }
        });
    });
}

/// Prices every idea with `generate.quote` (no request to Supermachine).
fn price_all(app: &mut App, model: &Model, found: &[PromptIdea], prompts: Vec<String>) -> GenerateAll {
    let draft = app.session.draft().clone();
    let requests: Vec<Value> = found.iter().map(|idea| request_for(model, &draft, idea)).collect();
    let mut estimate = Estimate::exact(superimage_core::Cost::ZERO);
    let mut images = 0;
    let mut problem = None;
    for params in &requests {
        match app.session.execute(c::GENERATE_QUOTE, params) {
            Ok(plan) => {
                let one: Estimate = serde_json::from_value(plan["estimate"].clone()).unwrap_or_default();
                estimate = estimate + one;
                images += plan["images"].as_u64().unwrap_or(0);
            }
            Err(error) => problem = Some(error.to_string()),
        }
    }
    GenerateAll { prompts, model: model.title.clone(), requests, estimate, images, problem }
}

fn plan_line(plan: &GenerateAll) -> String {
    format!("{} request(s) with {}: {} picture(s) for {}.", plan.requests.len(), plan.model, plan.images, plan.estimate.describe(),)
}

// --- Storyboard ------------------------------------------------------------------------------------

fn storyboard(app: &mut App, ui: &mut Ui, t: &Tokens) {
    widgets::section(
        ui,
        "Story",
        Some(
            "What the series is about: a story, a comic, a product set. Claude plans shots that belong together (same characters, look and light), one complete prompt each.",
        ),
    );
    widgets::text_area(
        ui,
        &mut app.assistant.story,
        "The story or brief, e.g. a lighthouse keeper's day from dawn to night",
        4,
        egui::Id::unique("assistant-story"),
    );
    count_row(ui, "Shots", "How many pictures the series has (2-24).", &mut app.assistant.shots, 2..=24);
    widgets::row(ui, "Style", Some("Optional wishes for the look; Claude writes a style guide from them that every shot follows."), |ui, _| {
        widgets::text_field(ui, &mut app.assistant.style, "Style wishes (optional), e.g. 1970s film photo", WIDE_FIELD);
    });
    ui.add_space(t.space.item);
    let busy = app.session.busy(&TaskKind::Claude(ClaudeTask::Storyboard));
    if primary(ui, !busy && !app.assistant.story.trim().is_empty(), "Plan the series", Some("Describe the story first.")) {
        let (story, shots, style) = (app.assistant.story.trim().to_owned(), app.assistant.shots, app.assistant.style.trim().to_owned());
        app.run(c::CLAUDE_STORYBOARD, json!({"story": story, "shots": shots, "style": style}));
    }
    working(app, ui, t, ClaudeTask::Storyboard, "Claude is planning the series…");
    let Some(board) = app.session.claude().storyboard.clone() else { return };
    ui.add_space(t.space.section);
    widgets::section(ui, "The plan", None);
    widgets::card_frame(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(&board.title).family(theme::semibold()).size(t.font.heading));
        if !board.style_guide.is_empty() {
            widgets::hud(ui, "Style guide");
            selectable(ui, &board.style_guide, t.text.muted);
        }
        if !board.negative_prompt.is_empty() {
            widgets::hud(ui, "Avoid");
            selectable(ui, &board.negative_prompt, t.text.muted);
        }
    });
    ui.add_space(t.space.stack);
    for (index, shot) in board.shots.iter().enumerate() {
        widgets::card_frame(t).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(format!("{}. {}", index + 1, shot.title)).family(theme::semibold()).size(t.font.title));
            selectable(ui, &shot.prompt, t.text.normal);
            if !shot.notes.is_empty() {
                widgets::faint(ui, &shot.notes);
            }
        });
        ui.add_space(t.space.stack);
    }
    let model = app.session.draft_model().map(|model| model.title.clone());
    match &model {
        Some(model) => widgets::faint(
            ui,
            format!("Each shot is one job with {model} and the settings of the Create form. Above your ask-before amount you are asked first."),
        ),
        None => widgets::faint(ui, "Choose a model on the Create page first: the shots use its settings."),
    };
    let label = format!("Generate the series ({} shots)", board.shots.len());
    let response = ui.add_enabled_ui(model.is_some(), |ui| widgets::icon_text_button(ui, Icon::Create, &label, Variant::Accent)).inner;
    if response.clicked()
        && let Some(answer) = app.run(c::CLAUDE_STORYBOARD_QUEUE, json!({}))
    {
        let jobs = answer["jobs"].as_array().map_or(0, Vec::len);
        app.toast(NoticeKind::Success, "Series queued", format!("{jobs} job(s) for \"{}\".", board.title));
    }
}

// --- Model advisor ---------------------------------------------------------------------------------

fn advisor(app: &mut App, ui: &mut Ui, t: &Tokens) {
    widgets::section(
        ui,
        "What do you want to make?",
        Some("Claude compares the models in the catalog (prices, abilities, your own ratings and notes) and recommends up to four."),
    );
    widgets::text_area(
        ui,
        &mut app.assistant.goal,
        "Your goal, e.g. product photos of shoes on white, cheap and sharp",
        3,
        egui::Id::unique("assistant-goal"),
    );
    ui.add_space(t.space.item);
    let busy = app.session.busy(&TaskKind::Claude(ClaudeTask::Advisor));
    let loaded = !app.session.catalog().is_empty();
    let why = if loaded { "Describe what you want to make first." } else { "The model list is not loaded yet." };
    if primary(ui, !busy && loaded && !app.assistant.goal.trim().is_empty(), "Recommend models", Some(why)) {
        let goal = app.assistant.goal.trim().to_owned();
        app.run(c::CLAUDE_ADVISE, json!({"goal": goal}));
    }
    working(app, ui, t, ClaudeTask::Advisor, "Claude is comparing models…");
    let Some(advice) = app.session.claude().advice.clone() else { return };
    ui.add_space(t.space.section);
    let goal = app.session.claude().advice_goal.clone();
    widgets::section(ui, &format!("For \"{goal}\""), None);
    if !advice.summary.is_empty() {
        selectable(ui, &advice.summary, t.text.muted);
        ui.add_space(t.space.stack);
    }
    for recommendation in &advice.recommendations {
        let model = app.session.catalog().find(&recommendation.model_id).or_else(|| app.session.catalog().find(&recommendation.title)).cloned();
        widgets::card_frame(t).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let title = model.as_ref().map_or(recommendation.title.as_str(), |model| model.title.as_str());
                ui.label(RichText::new(title).family(theme::semibold()).size(t.font.title));
                if let Some(model) = &model {
                    let color = if model.kind().uses_gems() { t.status.badge } else { t.text.muted };
                    widgets::badge(ui, model.kind().label(), color);
                }
            });
            selectable(ui, &recommendation.why, t.text.normal);
            if !recommendation.tips.is_empty() {
                selectable(ui, &format!("Tips: {}", recommendation.tips), t.text.muted);
            }
            let response =
                ui.add_enabled_ui(model.is_some(), |ui| widgets::button(ui, &format!("Use {}", recommendation.title), Variant::Secondary)).inner;
            let response = response.on_disabled_hover_text("This model is not in the model list.");
            if response.clicked()
                && let Some(model) = &model
                && app.run(c::DRAFT_SET_MODEL, json!({"model": model.id})).is_some()
            {
                app.go(Page::Create);
            }
        });
        ui.add_space(t.space.stack);
    }
}

// --- Creative director -----------------------------------------------------------------------------

fn director(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let running = app.session.claude().director.running;
    widgets::section(
        ui,
        "Goal",
        Some(
            "Describe the result you want. The director plans, generates through SuperImage Studio's tools, judges the results and tries again until the goal is met or the budget is used.",
        ),
    );
    widgets::text_area(
        ui,
        &mut app.assistant.director_goal,
        "What the director should achieve, e.g. a poster for a jazz night, three strong options",
        3,
        egui::Id::unique("assistant-director-goal"),
    );
    let budget =
        app.assistant.budget.trim().replace(',', ".").parse::<f64>().ok().filter(|budget| budget.is_finite() && (1.0..=10_000.0).contains(budget));
    widgets::row(
        ui,
        "Budget",
        Some("The most credits the director may spend (1-10,000). It stops when they are used up; your limits in Settings → Costs apply as well."),
        |ui, _| {
            widgets::text_field(ui, &mut app.assistant.budget, "Credit budget", NUMBER_FIELD);
            widgets::faint(ui, if budget.is_some() { "credits" } else { "credits · a number from 1 to 10,000" });
        },
    );
    count_row(ui, "Pictures", "The most pictures the director may make.", &mut app.assistant.max_images, 1..=50);
    let critique = app.session.settings().claude.is_enabled(ClaudeTask::Critique);
    ui.horizontal(|ui| {
        let mut review = app.assistant.review && critique;
        ui.add_enabled_ui(critique, |ui| {
            if widgets::toggle(ui, &mut review, "Let Claude look at the pictures").changed() {
                app.assistant.review = review;
            }
        });
        widgets::info(
            ui,
            "Claude sees each result (downscaled) to judge it and improve the next prompt. Better results, but every look costs many more tokens. Needs \"Critique image\" switched on in Settings → Claude.",
        );
    });
    if !critique {
        widgets::faint(ui, "Off: \"Critique image\" is switched off, so the director works from the prompts alone.");
    }
    ui.add_space(t.space.item);
    ui.horizontal(|ui| {
        if running {
            if widgets::icon_text_button(ui, Icon::Pause, "Stop the director", Variant::Danger).clicked() {
                app.run(c::CLAUDE_STOP, json!({}));
            }
            widgets::progress(ui, None, PROGRESS);
            widgets::muted(ui, "Working…");
        } else {
            let ready = budget.is_some() && !app.assistant.director_goal.trim().is_empty();
            if primary(ui, ready, "Start the director", Some("Give it a goal and a budget first.")) {
                let goal = app.assistant.director_goal.trim().to_owned();
                let params = json!({"goal": goal, "budget": budget.unwrap_or_default(), "maxImages": app.assistant.max_images, "review": app.assistant.review && critique});
                app.run(c::CLAUDE_DIRECTOR, params);
            }
        }
    });
    director_log(app, ui, t);
}

fn director_log(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let state = &app.session.claude().director;
    let (running, log, report, error) = (state.running, state.log.clone(), state.report.clone(), state.error.clone());
    if log.is_empty() && report.is_none() && error.is_none() {
        return;
    }
    ui.add_space(t.space.section);
    widgets::section(ui, "What it does", Some("Claude's notes, the tools it calls and what they answer, as they happen."));
    Frame::new()
        .fill(t.surface.sunken)
        .stroke(t.hairline())
        .corner_radius(CornerRadius::same(t.radius.control))
        .inner_margin(Margin::same(t.space.pad_control as i8))
        .show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("director-log").max_height(LOG_HEIGHT).auto_shrink([false, true]).stick_to_bottom(true).show(
                ui,
                |ui| {
                    ui.set_width(ui.available_width());
                    for event in &log {
                        log_line(ui, t, event);
                    }
                    if running {
                        widgets::progress(ui, None, PROGRESS);
                    }
                },
            );
        });
    if let Some(error) = &error {
        banner(ui, &t.status.bad, Icon::Warning, &format!("The director stopped: {error}"));
    }
    if let Some(report) = &report {
        ui.add_space(t.space.item);
        widgets::section(ui, "Report", None);
        selectable(ui, report, t.text.normal);
    }
    if !running {
        ui.add_space(t.space.item);
        if widgets::icon_text_button(ui, Icon::Library, "Show the pictures it made", Variant::Secondary).clicked() {
            app.go(Page::Library);
            app.toast(NoticeKind::Info, "Search for the tag director", "The director tags the pictures it likes best with \"director\".");
        }
    }
}

fn log_line(ui: &mut Ui, t: &Tokens, event: &StreamEvent) {
    match event {
        StreamEvent::Text { text } => selectable(ui, text, t.text.normal),
        StreamEvent::ToolCall { name, input } => {
            ui.horizontal(|ui| {
                icons::show(ui, Icon::Tools, t.size.icon_sm, t.text.faint);
                widgets::mono(ui, name.trim_start_matches(TOOL_PREFIX));
                let input: String = serde_json::to_string(input).unwrap_or_default().chars().take(INPUT_PREVIEW).collect();
                widgets::faint(ui, input);
            });
        }
        StreamEvent::ToolResult { name, summary, is_error } => {
            let (icon, color) = if *is_error { (Icon::Warning, t.status.bad.fg) } else { (Icon::Check, t.text.faint) };
            ui.horizontal(|ui| {
                icons::show(ui, icon, t.size.icon_sm, color);
                ui.add(
                    egui::Label::new(RichText::new(format!("{}: {summary}", name.trim_start_matches(TOOL_PREFIX))).size(t.font.caption).color(color))
                        .wrap(),
                );
            });
        }
    }
}

// --- Auto-tag --------------------------------------------------------------------------------------

/// The most recent pictures without tags (videos are skipped), cached per library revision.
fn untagged(app: &mut App, count: u32) -> Vec<ImageId> {
    let revision = app.session.library_revision();
    if let Some((seen, wanted, ids)) = &app.assistant.untagged
        && *seen == revision
        && *wanted == count
    {
        return ids.clone();
    }
    let query = LibraryQuery { limit: UNTAGGED_SCAN, ..LibraryQuery::default() };
    let ids: Vec<ImageId> = app
        .session
        .library()
        .search(&query)
        .map(|result| {
            result.images.into_iter().filter(|image| image.tags.is_empty() && !image.is_video()).take(count as usize).map(|image| image.id).collect()
        })
        .unwrap_or_default();
    app.assistant.untagged = Some((revision, count, ids.clone()));
    ids
}

fn tagging(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let selection = app.session.selection().images.clone();
    widgets::section(ui, "Which pictures", Some("Claude gives each picture a short title and a few tags for search. Tags it already has are kept."));
    ui.horizontal(|ui| {
        if widgets::chip(ui, "Most recent without tags", app.assistant.tag_recent).clicked() {
            app.assistant.tag_recent = true;
        }
        if widgets::chip(ui, &format!("The selected pictures ({})", selection.len()), !app.assistant.tag_recent).clicked() {
            app.assistant.tag_recent = false;
        }
    });
    let ids = if app.assistant.tag_recent {
        count_row(ui, "How many", "At most this many of the newest pictures that have no tags yet.", &mut app.assistant.tag_count, 1..=100);
        let count = app.assistant.tag_count;
        untagged(app, count)
    } else {
        selection
    };
    let max_side = app.session.settings().claude.image_max_side;
    if ids.is_empty() {
        widgets::faint(
            ui,
            if app.assistant.tag_recent { "Every picture has tags already." } else { "Select pictures in the Library or on the Create page first." },
        );
    } else {
        widgets::faint(ui, format!("{} picture(s) will be tagged.", ids.len()));
    }
    banner(
        ui,
        &t.status.warn,
        Icon::Info,
        &format!(
            "Each picture is sent to Claude, at most {max_side} px on its longest side: one request per picture, which costs tokens for every image. Videos are skipped."
        ),
    );
    ui.add_space(t.space.item);
    let busy = app.session.busy(&TaskKind::Claude(ClaudeTask::Tagging));
    // One run tags at most 100 pictures (the engine's limit): the button says so.
    let label = match ids.len() {
        1 => "Tag 1 picture".to_owned(),
        n if n > 100 => format!("Tag the first 100 of {n} pictures"),
        n => format!("Tag {n} pictures"),
    };
    ui.horizontal(|ui| {
        if primary(ui, !busy && !ids.is_empty(), &label, Some("Choose pictures first.")) {
            let raw: Vec<i64> = ids.iter().map(|id| id.0).collect();
            app.run(c::CLAUDE_TAG, json!({"ids": raw}));
        }
        if busy && widgets::button(ui, "Stop", Variant::Ghost).on_hover_text("Pictures tagged so far keep their tags.").clicked() {
            app.run(c::CLAUDE_STOP, json!({}));
        }
    });
    working(app, ui, t, ClaudeTask::Tagging, "Claude is tagging; each picture is saved as its answer arrives…");
    let tagged = app.session.claude().tagged;
    if !busy && tagged > 0 {
        banner(ui, &t.status.good, Icon::Check, &format!("Tagged {tagged} picture(s). Search the Library for their new tags."));
    }
}
