//! The Queue page: what is being made now, what waits for its turn, and the history of every
//! job, grouped by day. Each row shows the job's pictures, a status pill, the model, the start of
//! the prompt, the cost and how long it took.
//!
//! Clicking a job shows its details on the right, in place: prompt, model, parameters, cost,
//! times, the error with a plain reason, and its pictures, with run again, load into Create,
//! cancel or retry. Clicking one of its pictures shows the same picture details as every other
//! page (`gallery::details`); "Back to the job" returns. The Library opens only when asked for.
//! In a narrow window the details float over the right edge instead of docking.

use std::collections::{HashMap, HashSet};

use chrono::{Datelike as _, NaiveDate, TimeZone as _};
use egui::{
    Align, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Key as EguiKey, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, UiBuilder,
    Vec2, pos2, vec2,
};
use serde_json::{Value, json};
use superimage_core::{Cost, Estimate, ImageId, Job, JobId, JobRequest, JobState, LibraryImage, now_millis};
use superimage_engine::NoticeKind;
use superimage_engine::commands::{self as c, queue as q};

use crate::app::{App, Page};
use crate::fx::foundations::{ease_standard, fade};
use crate::fx::tiles::{SkeletonStyle, cover_uv, paint_skeleton, rounded_image, skeleton_phase};
use crate::gallery::actions::{self, Action};
use crate::gallery::{self, Item, Key, Picks, Source};
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// Side of a picture in a job's row.
const ROW_THUMB: f32 = 40.0;
/// Pictures a row shows at most; a "+n" on the last one counts the rest.
const ROW_THUMBS: usize = 4;
/// Height of a job's row.
const ROW_HEIGHT: f32 = 56.0;
/// Gap between the pictures of a row.
const THUMB_GAP: f32 = 4.0;
/// Widths of the cost, duration and time columns, so they line up from row to row.
const COST_COLUMN: f32 = 92.0;
const DURATION_COLUMN: f32 = 64.0;
const TIME_COLUMN: f32 = 52.0;
/// Room for one button in a row (Retry, Cancel), and for Cancel with the two arrows.
const ONE_BUTTON: f32 = 96.0;
const WAITING_BUTTONS: f32 = 176.0;
/// Rows narrower than this leave out the time column; narrower than the next, the duration too
/// and show two pictures, then one.
const WIDE_ROW: f32 = 820.0;
const MEDIUM_ROW: f32 = 600.0;
const NARROW_ROW: f32 = 440.0;
/// Width of the accent bar on the left of the selected row.
const SELECTED_BAR: f32 = 3.0;
/// Width of the keyboard focus ring.
const FOCUS_RING: f32 = 2.0;
/// Letter spacing of a status pill's capitals, as a share of the font size.
const PILL_TRACKING: f32 = 0.08;
/// Room around a pill's text: horizontal, vertical.
const PILL_PAD: Vec2 = vec2(6.0, 2.0);
/// Height of the moving bar under a running job's row.
const PROGRESS_BAR: f32 = 2.0;
/// Share of the row the moving bar covers.
const PROGRESS_SHARE: f32 = 0.28;
/// Narrowest side of a result picture in the details.
const RESULT_MIN: f32 = 104.0;
/// Results the details show at most for a running job (skeletons).
const MAX_SKELETONS: u32 = 8;
/// Width of the label column of the details' facts.
const FACT_LABEL: f32 = 84.0;
/// Arm length and stroke of the "back" chevron.
const BACK_CHEVRON: f32 = 4.0;
const BACK_STROKE: f32 = 1.5;
/// What a push button adds to its label's width: side padding and the icon's gap.
const BUTTON_CHROME: f32 = 36.0;
/// Corner radius of the selected row's bar and of the progress bar.
const BAR_RADIUS: u8 = 1;
/// Width of the parallel-jobs dropdown (the narrowest a house dropdown gets).
const PARALLEL_WIDTH: f32 = 90.0;
/// The most jobs that may run at once (the settings allow 1-10).
const MAX_PARALLEL: u32 = 10;

const BUDGET_HELP: &str = "Supermachine allows 10 sends (new jobs, tool runs) and 60 checks (job status, listings) per minute. When a budget is used up, the queue waits for the next minute and then carries on by itself. Nothing is lost.";
const PARALLEL_HELP: &str =
    "How many jobs run at the same time. More finishes a batch sooner but uses the budget of 10 sends a minute faster. 4 is a good balance.";
const RUNNING_HELP: &str = "Sent to Supermachine and being made. Cancelling a job Supermachine already accepted still costs its credits.";
const WAITING_HELP: &str = "Waiting for their turn, for the parallel-jobs limit or for the API budget. Nothing is charged before a job is sent. The arrows change the order.";
const HISTORY_HELP: &str = "Every finished, failed and cancelled job, newest first. Click one to see its details, run it again or load it into Create. Clear finished empties the list; the pictures stay in the library.";
const CHARGED_HELP: &str = "What Supermachine took when it accepted the job: its own figure for tools, the price list for generations. Supermachine refunds jobs it fails itself; nothing is charged for a job it never accepted.";
const RUN_AGAIN_HELP: &str = "Sends the same request again: same model, prompt, settings and seed (a random seed stays random, so you get new pictures). This job stays in the list.";
const LOAD_HELP: &str = "Puts this job's prompt, model, size, seed and settings into Create and opens it, to change something and generate again.";
const LIBRARY_HELP: &str = "Opens the Library with this job's pictures selected.";

#[derive(Default)]
pub struct QueuePage {
    /// Groups (a batch, a grid) the user opened, by section and group id.
    open_groups: HashSet<String>,
    /// Library records of results, dropped when the library changes.
    results: Option<(u64, HashMap<ImageId, Option<LibraryImage>>)>,
    /// The job whose details show on the right.
    selected: Option<JobId>,
    /// One of the job's pictures shows instead of the job ("Back to the job" returns).
    picture: bool,
    /// Scroll the selected row into view on the next frame (keyboard moves).
    reveal: bool,
}

impl QueuePage {
    /// Shows `job`'s details (or closes them with `None`), as a click on its row does.
    pub fn select(&mut self, job: Option<JobId>) {
        self.selected = job;
        self.picture = false;
        self.reveal = job.is_some();
    }

    /// The job whose details are open.
    pub fn selected(&self) -> Option<JobId> {
        self.selected
    }
}

fn is_waiting(state: &JobState) -> bool {
    matches!(state, JobState::Queued | JobState::Held { .. })
}

/// When a finished job ended (its creation time for jobs saved before that was recorded).
fn ended(job: &Job) -> i64 {
    job.timing.finished_at.unwrap_or(job.created_at)
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let jobs = app.session.jobs();
    // A job that is gone (cleared) closes its details; a picture whose details were closed (Esc,
    // the panel's close button) returns to its job.
    if app.queue.selected.is_some_and(|id| !jobs.iter().any(|job| job.id == id)) {
        app.queue.select(None);
    }
    if app.queue.picture && !gallery::details::wanted(app, Source::Local) {
        app.queue.picture = false;
    }
    let selected = app.queue.selected.and_then(|id| jobs.iter().find(|job| job.id == id).cloned());
    let floating = selected.as_ref().is_some_and(|job| dock(app, ui, &t, job));
    let central = egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| page(app, ui, &t, &jobs, floating));
    if floating && let Some(job) = &selected {
        float(app, ui.ctx(), central.response.rect, job);
    }
}

// --- Details panel: docked or floating -----------------------------------------------------------

/// Docks the details on the right while the list keeps [`gallery::details::MIN_WORK_AREA`];
/// returns true when they must float instead.
fn dock(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job) -> bool {
    if ui.available_width() - t.size.inspector < gallery::details::MIN_WORK_AREA {
        return true;
    }
    egui::Panel::right("queue-details")
        .default_size(t.size.inspector)
        .size_range(280.0..=560.0)
        .resizable(true)
        .frame(Frame::NONE.fill(t.surface.panel))
        .show(ui, |ui| panel(app, ui, job));
    false
}

/// The details floating over the right edge of `area` with the popover shadow (a narrow window).
fn float(app: &mut App, ctx: &egui::Context, area: Rect, job: &Job) {
    let t = Tokens::get(ctx);
    let width = gallery::details::float_width(&t, area);
    let rect = Rect::from_min_max(pos2(area.right() - width, area.top()), area.max);
    egui::Area::new(egui::Id::unique("queue-details-float")).order(egui::Order::Foreground).fixed_pos(rect.min).constrain(false).show(ctx, |ui| {
        let radius = CornerRadius::ZERO;
        crate::fx::depth::paint_shadows(ui.painter(), rect, radius, &t.fx.elevation.popover);
        ui.painter().rect_filled(rect, radius, t.surface.panel);
        ui.painter().vline(rect.left() + 0.5, rect.y_range(), Stroke::new(1.0, t.line.control_edge));
        let mut inner = ui.new_child(UiBuilder::new().max_rect(rect));
        inner.set_clip_rect(rect);
        panel(app, &mut inner, job);
    });
}

/// The job's details, or one of its pictures' details.
fn panel(app: &mut App, ui: &mut Ui, job: &Job) {
    let t = Tokens::get(ui.ctx());
    if app.queue.picture {
        back_bar(app, ui, &t, job);
        gallery::details::panel(app, ui, Source::Local);
        // Arrows step through this job's pictures, Space views large, Esc returns to the job.
        let order = result_keys(job);
        let grid = gallery::tile::Grid::new(app, Source::Local, order, 1);
        gallery::tile::keyboard(app, ui, &grid);
        return;
    }
    header(app, ui, &t, job);
    egui::ScrollArea::vertical().id_salt(("queue-details", job.id.0)).auto_shrink([false, false]).show(ui, |ui| {
        Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| details(app, ui, &t, job));
    });
}

fn header(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), t.size.panel_header), Sense::hover());
    let title = format!("Job {}", job.id);
    ui.painter().text(
        pos2(rect.left() + t.space.pad_panel, rect.center().y),
        Align2::LEFT_CENTER,
        &title,
        FontId::new(t.font.title, theme::semibold()),
        t.text.normal,
    );
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("Details of job {}", job.id)));
    let close =
        Rect::from_center_size(pos2(rect.right() - t.space.pad_panel - t.size.control_sm / 2.0, rect.center().y), Vec2::splat(t.size.control_sm));
    let mut child = ui.new_child(UiBuilder::new().max_rect(close));
    if widgets::icon_button(&mut child, Icon::Close, "Close the job details (Esc)", t.size.control_sm, false).clicked() {
        app.queue.select(None);
    }
}

/// "Back to the job" above a picture's details.
fn back_bar(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), t.size.panel_header), Sense::click());
    let hover = response.hovered() || response.has_focus();
    if hover {
        ui.painter().rect_filled(rect, CornerRadius::ZERO, t.state.hover);
    }
    let arrow = Rect::from_center_size(pos2(rect.left() + t.space.pad_panel + t.size.icon_sm / 2.0, rect.center().y), Vec2::splat(t.size.icon_sm));
    // A chevron pointing left (the icon set has only the right one).
    let ink = if hover { t.text.normal } else { t.text.muted };
    let (tip, arm) = (pos2(arrow.center().x - BACK_CHEVRON / 2.0, arrow.center().y), vec2(BACK_CHEVRON, BACK_CHEVRON));
    ui.painter().line(vec![tip + vec2(arm.x, -arm.y), tip, tip + arm], Stroke::new(BACK_STROKE, ink));
    let text_left = arrow.right() + t.space.item;
    let label = format!("Back to job {} · {}", job.id, model_name(job));
    let galley =
        widgets::elided(ui, &label, FontId::new(t.font.label, theme::semibold()), t.text.normal, rect.right() - text_left - t.space.pad_panel);
    ui.painter().galley(pos2(text_left, rect.center().y - galley.size().y / 2.0), galley, t.text.normal);
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
    if response.has_focus() {
        ui.painter().rect_stroke(rect.shrink(1.0), CornerRadius::ZERO, Stroke::new(FOCUS_RING, t.line.focus), egui::StrokeKind::Inside);
    }
    let name = format!("Back to the details of job {}", job.id);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    if response.clicked() {
        app.queue.picture = false;
    }
}

/// The body of a job's details.
fn details(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job) {
    // Title: the status and the model.
    ui.horizontal(|ui| {
        pill(ui, t, &job.state);
        widgets::fitted(ui, &model_name(job), FontId::new(t.font.title, theme::semibold()), t.text.normal);
    });
    widgets::faint(ui, subtitle(job));
    ui.add_space(t.space.item);
    match &job.state {
        JobState::Failed { error } => problem(ui, t, &t.status.bad, "What went wrong", q::failure_reason(error), Some(error.as_str())),
        JobState::Held { reason } => problem(ui, t, &t.status.warn, "On hold", reason, None),
        JobState::Cancelled => {
            let text = if job.timing.started_at.is_some() || job.timing.charged.is_some() {
                "Cancelled after Supermachine accepted it, so it still cost its credits. Its pictures may appear in the cloud gallery."
            } else {
                "Cancelled before it was sent. Nothing was charged."
            };
            problem(ui, t, &t.status.warn, "Cancelled", text, None);
        }
        _ => {}
    }
    if let Some(account) = app.session.job_waits_for_account(job).map(str::to_owned) {
        let text = format!("This job belongs to the account \"{account}\". It goes on when you switch back to it (Settings → Accounts).");
        problem(ui, t, &t.status.warn, "Waits for its account", &text, None);
    }
    results(app, ui, t, job);
    ui.add_space(t.space.item);
    job_actions(app, ui, t, job);
    prompt(app, ui, t, job);
    widgets::section(ui, "Settings", Some("What the job asked Supermachine for. Load into Create puts these into the form."));
    let mut rows: Vec<(String, String)> = vec![("Model".to_owned(), model_name(job))];
    rows.extend(q::parameters(job));
    facts(ui, t, &rows);
    widgets::section(ui, "Cost", Some(CHARGED_HELP));
    facts(ui, t, &cost_rows(job));
    widgets::section(ui, "Time", Some("When the job was queued, when Supermachine accepted it and when it ended."));
    facts(ui, t, &time_rows(job, now_millis()));
}

/// "Job 12 · batch · 2 attempts" under the title.
fn subtitle(job: &Job) -> String {
    let mut parts = vec![format!("Job {}", job.id)];
    if job.group.is_some() {
        parts.push(if job.grid.is_some() { "part of a grid".to_owned() } else { "part of a batch".to_owned() });
    }
    if job.attempts > 0 {
        parts.push(format!("{} attempts", job.attempts + 1));
    }
    parts.push(format!("queued {}", super::when(job.created_at)));
    parts.join(" · ")
}

/// A tinted card: a title, a plain explanation, and the error as Supermachine or the app put it.
fn problem(ui: &mut Ui, t: &Tokens, tone: &theme::Tone, title: &str, text: &str, raw: Option<&str>) {
    Frame::new()
        .fill(tone.bg)
        .stroke(Stroke::new(1.0, tone.border))
        .corner_radius(CornerRadius::same(t.radius.surface))
        .inner_margin(Margin::same(t.space.pad_control as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icons::show(ui, Icon::Warning, t.size.icon_sm, tone.fg);
                ui.label(RichText::new(title).family(theme::semibold()).size(t.font.label).color(tone.fg));
            });
            ui.add(egui::Label::new(RichText::new(text).size(t.font.label).color(t.text.normal)).selectable(true).wrap());
            if let Some(raw) = raw {
                ui.add_space(t.space.tight);
                ui.add(egui::Label::new(RichText::new(raw).size(t.font.caption).color(t.text.muted)).selectable(true).wrap());
            }
        });
    ui.add_space(t.space.item);
}

/// The job's pictures as gallery tiles, or skeletons while it is being made.
fn results(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job) {
    let gap = t.space.inline * 2.0;
    let width = ui.available_width();
    match &job.state {
        JobState::Done { images, text } => {
            if let Some(text) = text {
                ui.add(egui::Label::new(RichText::new(text).size(t.font.label)).selectable(true).wrap());
            }
            if images.is_empty() {
                return;
            }
            let records: Vec<LibraryImage> = images.iter().filter_map(|id| result(app, *id)).collect();
            if records.is_empty() {
                widgets::faint(ui, "Its pictures are no longer in the library.");
                return;
            }
            let columns = columns_for(width, gap, records.len());
            let side = ((width - gap * (columns as f32 - 1.0)) / columns as f32).floor();
            let order = result_keys(job);
            let grid = gallery::tile::Grid::new(app, Source::Local, order, columns);
            for row in records.chunks(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for image in row {
                        let item = Item::local(image);
                        let response = gallery::tile::tile(app, ui, &item, side, &grid);
                        if response.clicked() {
                            // The tile picked the picture: its details replace the job's.
                            app.queue.picture = true;
                        }
                    }
                });
                ui.add_space(gap);
            }
            if records.len() < images.len() {
                widgets::faint(ui, format!("{} of its pictures are no longer in the library.", images.len() - records.len()));
            }
        }
        state if state.is_active() || is_waiting(state) => {
            let count = job.expected.clamp(1, MAX_SKELETONS) as usize;
            let columns = columns_for(width, gap, count);
            let side = ((width - gap * (columns as f32 - 1.0)) / columns as f32).floor();
            let aspect = aspect(job);
            let waiting = is_waiting(state);
            let phase = if waiting { 0.0 } else { skeleton_phase(ui, &t.fx) };
            let text = progress_text(job, now_millis());
            for row in 0..count.div_ceil(columns) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for _ in 0..columns.min(count - row * columns) {
                        let (rect, response) = ui.allocate_exact_size(vec2(side, (side * aspect).min(side * 1.5)), Sense::hover());
                        let radius = CornerRadius::same(t.radius.surface);
                        ui.painter().rect_filled(rect, radius, t.surface.sunken);
                        let style = if waiting { SkeletonStyle::Pulse } else { SkeletonStyle::Shimmer };
                        paint_skeleton(ui.painter(), rect, radius, style, phase, &t.fx);
                        ui.painter().rect_stroke(rect, radius, t.hairline(), egui::StrokeKind::Inside);
                        let galley =
                            widgets::elided(ui, &text, FontId::new(t.font.caption, theme::medium()), t.text.muted, rect.width() - t.space.item * 2.0);
                        ui.painter().galley(rect.center() - galley.size() / 2.0, galley, t.text.muted);
                        let name = format!("{text}: picture of job {}", job.id);
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, &name));
                    }
                });
                ui.add_space(gap);
            }
        }
        _ => {}
    }
}

/// Columns for `count` pictures in `width`: as many as fit at [`RESULT_MIN`], at most four.
fn columns_for(width: f32, gap: f32, count: usize) -> usize {
    let fit = ((width + gap) / (RESULT_MIN + gap)).floor().max(1.0) as usize;
    fit.clamp(1, 4).min(count.max(1))
}

/// Height over width of the job's pictures (square when the job does not say).
fn aspect(job: &Job) -> f32 {
    let (width, height) = match &job.request {
        JobRequest::Classic { request, .. } => (request.width, request.height),
        _ => (
            job.params.get("width").and_then(Value::as_u64).unwrap_or(0) as u32,
            job.params.get("height").and_then(Value::as_u64).unwrap_or(0) as u32,
        ),
    };
    if width > 0 && height > 0 { height as f32 / width as f32 } else { 1.0 }
}

/// What a skeleton says: "Generating · 0:12", "Waiting for its turn".
fn progress_text(job: &Job, now: i64) -> String {
    match &job.state {
        JobState::Submitting => "Sending…".to_owned(),
        JobState::Running { since, .. } => format!("Generating · {}", clock(now - job.timing.started_at.unwrap_or(*since))),
        JobState::Downloading { .. } => "Downloading…".to_owned(),
        JobState::Held { .. } => "On hold".to_owned(),
        _ => "Waiting for its turn".to_owned(),
    }
}

/// Run again, load into Create, retry or cancel, and the Library on request.
fn job_actions(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job) {
    let id = job.id;
    let has_settings = q::stored_draft(job).is_some();
    let gap = t.space.inline;
    let full = ui.available_width();
    let half = ((full - gap) / 2.0).floor();
    let (main_icon, main_label, main_help) = match &job.state {
        JobState::Failed { .. } | JobState::Cancelled => (Icon::Refresh, "Retry", "Queues this job again in its place, with the same request."),
        state if state.is_finished() => (Icon::Refresh, "Run again", RUN_AGAIN_HELP),
        _ => (Icon::Close, "Cancel", cancel_note(&job.state)),
    };
    let finished = job.state.is_finished();
    let measure = |label: &str| {
        ui.painter().layout_no_wrap(label.to_owned(), FontId::new(t.font.label, theme::semibold()), t.text.normal).size().x
            + t.size.icon_sm
            + BUTTON_CHROME
    };
    let width = if measure(main_label).max(measure("Load into Create")) <= half { half } else { full.floor() };
    let mut clicked_main = false;
    let mut clicked_load = false;
    let layout = if width < full.floor() { Layout::left_to_right(Align::Center) } else { Layout::top_down(Align::Min) };
    ui.with_layout(layout, |ui| {
        ui.spacing_mut().item_spacing = vec2(gap, gap);
        let variant = if finished { Variant::Primary } else { Variant::Secondary };
        let main = widgets::button_full(ui, Some(main_icon), main_label, variant, width);
        let main = widgets::named(main, &format!("{main_label} (details of job {id})"));
        let main_cost = if finished { format!("{main_help} Costs {}.", job.estimate.describe()) } else { main_help.to_owned() };
        clicked_main = main.on_hover_text(main_cost).clicked();
        let load = ui
            .add_enabled_ui(has_settings, |ui| {
                widgets::named(
                    widgets::button_full(ui, Some(Icon::Create), "Load into Create", Variant::Secondary, width),
                    &format!("Load job {id} into Create"),
                )
            })
            .inner
            .on_hover_text(LOAD_HELP)
            .on_disabled_hover_text("A tool run has no Create settings. Open one of its pictures and use its settings instead.");
        clicked_load = load.clicked();
    });
    // Money is explicit: say what the main action costs, in the panel, not only in a tooltip.
    if finished {
        ui.add_space(t.space.tight);
        ui.horizontal(|ui| {
            widgets::faint(ui, format!("{} costs {}", main_label, job.estimate.describe()));
            widgets::info(ui, if main_label == "Retry" { "A retry is a new request and is charged like the first one." } else { RUN_AGAIN_HELP });
        });
    }
    let pictures: Vec<i64> = match &job.state {
        JobState::Done { images, .. } => images.iter().map(|image| image.0).collect(),
        _ => Vec::new(),
    };
    if !pictures.is_empty() {
        // As wide as the buttons above and on the panel's content edge like them (a ghost
        // button's label would sit its padding further in).
        ui.add_space(t.space.stack);
        let library = widgets::named(
            widgets::button_full(ui, Some(Icon::Library), "Show in library", Variant::Secondary, width),
            &format!("Show the pictures of job {id} in the library"),
        );
        if library.on_hover_text(LIBRARY_HELP).clicked() {
            app.run(c::LIBRARY_SELECT, json!({"ids": pictures, "focus": pictures[0]}));
            app.ui.show_inspector = true;
            app.go(Page::Library);
        }
    }
    if clicked_main {
        main_action(app, job);
    }
    if clicked_load && app.run(c::DRAFT_FROM_JOB, json!({"id": id.0})).is_some() {
        app.toast(NoticeKind::Success, "Settings loaded", "Create has this job's settings. Change what you like and generate.");
        app.go(Page::Create);
    }
}

fn cancel_note(state: &JobState) -> &'static str {
    match state {
        JobState::Running { .. } | JobState::Downloading { .. } => {
            "Stops waiting for it. Supermachine already accepted this job, so it still costs its credits."
        }
        JobState::Submitting => "Stops it. If Supermachine accepts it at this moment, it still costs its credits.",
        _ => "Takes it out of the queue before it is sent. Nothing is charged.",
    }
}

/// Retry, run again or cancel `job`; the details follow a retried or repeated job to its copy.
fn main_action(app: &mut App, job: &Job) {
    let id = job.id.0;
    let answer = match &job.state {
        JobState::Failed { .. } | JobState::Cancelled => app.run(c::QUEUE_RETRY, json!({"id": id})),
        state if state.is_finished() => app.run(c::QUEUE_RUN_AGAIN, json!({"id": id})),
        _ => {
            app.run(c::QUEUE_CANCEL, json!({"ids": [id]}));
            None
        }
    };
    if let Some(new) = new_job(answer.as_ref()) {
        app.queue.select(Some(new));
    }
}

/// The first job a command queued, from its answer.
fn new_job(answer: Option<&Value>) -> Option<JobId> {
    answer.and_then(|answer| answer.get("jobs")).and_then(|jobs| jobs.get(0)).and_then(Value::as_u64).map(JobId)
}

/// The prompt (selectable, with a copy button) and what to avoid.
fn prompt(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job) {
    let text = q::prompt(job);
    if text.trim().is_empty() {
        return;
    }
    let title = if matches!(job.request, JobRequest::Tool { .. }) { "Prompt or instruction" } else { "Prompt" };
    // The heading of `widgets::section`, with the copy button beside it: its space above is
    // added here, outside the row (inside, it would push the heading off the content edge).
    ui.add_space(t.space.stack);
    ui.horizontal(|ui| {
        widgets::hud(ui, title);
        if widgets::icon_button(ui, Icon::Copy, &format!("Copy the prompt of job {}", job.id), t.size.control_sm, false).clicked() {
            ui.ctx().copy_text(text.clone());
            app.toast(NoticeKind::Success, "Copied", "The prompt is on the clipboard.");
        }
    });
    ui.add(egui::Label::new(RichText::new(&text).size(t.font.label)).selectable(true).wrap());
    let negative = q::negative_prompt(job);
    if !negative.trim().is_empty() {
        ui.add_space(t.space.stack);
        widgets::hud(ui, "Avoid");
        ui.add(egui::Label::new(RichText::new(negative).size(t.font.label).color(t.text.muted)).selectable(true).wrap());
    }
}

/// Label and value rows; values are selectable and wrap (nothing is cut off).
fn facts(ui: &mut Ui, t: &Tokens, rows: &[(String, String)]) {
    for (label, value) in rows {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = t.space.item;
            let (rect, _) = ui.allocate_exact_size(vec2(FACT_LABEL, t.font.label + t.space.inline), Sense::hover());
            let galley = widgets::elided(ui, label, FontId::new(t.font.label, FontFamily::Proportional), t.text.faint, FACT_LABEL);
            ui.painter().galley(rect.min, galley, t.text.faint);
            ui.add(egui::Label::new(RichText::new(value).size(t.font.label)).selectable(true).wrap());
        });
    }
}

fn cost_rows(job: &Job) -> Vec<(String, String)> {
    let charged = match (&job.timing.charged, &job.state) {
        (Some(cost), _) => cost.describe(),
        (None, state) if state.is_finished() => "nothing".to_owned(),
        (None, _) => "not yet (charged when Supermachine accepts it)".to_owned(),
    };
    let mut rows = vec![("Estimated".to_owned(), job.estimate.describe()), ("Charged".to_owned(), charged)];
    if let Some(note) = &job.estimate.note {
        rows.push(("Note".to_owned(), note.clone()));
    }
    rows
}

fn time_rows(job: &Job, now: i64) -> Vec<(String, String)> {
    let mut rows = vec![("Queued".to_owned(), exact_time(job.created_at))];
    if let Some(started) = job.timing.started_at {
        rows.push(("Started".to_owned(), exact_time(started)));
    }
    if let Some(finished) = job.timing.finished_at {
        rows.push(("Finished".to_owned(), exact_time(finished)));
    }
    if let Some(waited) = job.timing.waited_ms(job.created_at) {
        rows.push(("Waited".to_owned(), words(waited)));
    }
    match job.timing.took_ms(now) {
        Some(took) if job.state.is_finished() => rows.push(("Took".to_owned(), words(took))),
        Some(took) => rows.push(("Running for".to_owned(), words(took))),
        None if !job.state.is_finished() => rows.push(("Started".to_owned(), "not yet".to_owned())),
        None => {}
    }
    rows
}

// --- Page ----------------------------------------------------------------------------------------

fn page(app: &mut App, ui: &mut Ui, t: &Tokens, jobs: &[Job], floating: bool) {
    // The floating details cover the right edge: the list keeps to the left of them.
    if floating {
        let reserve = gallery::details::float_width(t, ui.max_rect());
        ui.set_max_width((ui.available_width() - reserve).max(0.0));
    }
    Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| {
        header_bar(app, ui, t, jobs);
        if jobs.is_empty() {
            let body = "Generations and tool runs show here while they are made, and stay as a history: click one to see its pictures, run it again or load it into Create.";
            if widgets::empty_state(ui, Icon::Queue, "Nothing in the queue yet", body, Some("Go to Create")) {
                app.go(Page::Create);
            }
            return;
        }
        let order: Vec<JobId> = jobs.iter().map(|job| job.id).collect();
        let mut shown: Vec<JobId> = Vec::new();
        egui::ScrollArea::vertical().id_salt("queue-jobs").auto_shrink([false, false]).show(ui, |ui| {
            let running: Vec<&Job> = jobs.iter().filter(|job| job.state.is_active()).collect();
            let waiting: Vec<&Job> = jobs.iter().filter(|job| is_waiting(&job.state)).collect();
            let style = RowStyle::for_width(ui.available_width());
            if !running.is_empty() {
                section_title(ui, t, &format!("Running · {}", running.len()), Some(RUNNING_HELP), None);
                let style = RowStyle { actions: ONE_BUTTON, ..style };
                list(app, ui, t, "running", &running, &style, &[], &order, &mut shown);
            }
            if !waiting.is_empty() {
                section_title(ui, t, &format!("Waiting · {}", waiting.len()), Some(WAITING_HELP), None);
                let ids: Vec<JobId> = waiting.iter().map(|job| job.id).collect();
                let style = RowStyle { actions: WAITING_BUTTONS, ..style };
                list(app, ui, t, "waiting", &waiting, &style, &ids, &order, &mut shown);
            }
            history(app, ui, t, jobs, &style, &order, &mut shown);
            ui.add_space(t.space.section);
        });
        keyboard(app, ui, &shown);
    });
}

fn header_bar(app: &mut App, ui: &mut Ui, t: &Tokens, jobs: &[Job]) {
    let running = jobs.iter().filter(|job| job.state.is_active()).count();
    let waiting = jobs.iter().filter(|job| is_waiting(&job.state)).count();
    let finished = jobs.iter().filter(|job| job.state.is_finished()).count();
    let held = jobs.iter().filter(|job| matches!(job.state, JobState::Held { .. })).count();
    let pending: Estimate = jobs.iter().filter(|job| !job.state.is_finished()).map(|job| job.estimate.clone()).sum();
    ui.horizontal(|ui| {
        widgets::page_title(ui, "Queue");
        ui.add_space(t.space.section);
        let mut summary = if running + waiting == 0 {
            if finished == 0 { "Nothing running".to_owned() } else { format!("Nothing running · {finished} in the history") }
        } else {
            format!("{running} running · {waiting} waiting · ≈ {} pending", pending.cost.describe())
        };
        if app.queue.selected.is_none() && !jobs.is_empty() {
            summary.push_str(" · click a job for its details");
        }
        let font = FontId::new(t.font.body, FontFamily::Proportional);
        widgets::fitted(ui, &summary, font, t.text.muted);
    });
    ui.add_space(t.space.tight);
    toolbar(app, ui, t, finished);
    if app.session.queue_paused() || held > 0 {
        ui.add_space(t.space.stack);
        let text = if held > 0 {
            format!(
                "On hold from the last session: {}, so nothing is sent twice by surprise. Resume the queue to send {}.",
                crate::widgets::count(held, "job", "jobs"),
                if held == 1 { "it" } else { "them" }
            )
        } else {
            "The queue is paused: new jobs wait until you resume it. Jobs already sent still finish.".to_owned()
        };
        notice(ui, t, Icon::Pause, &text);
    }
    if let Some(outage) = app.session.health().outage {
        ui.add_space(t.space.stack);
        let why = outage.error.trim_end_matches('.');
        let text = if running + waiting == 0 {
            format!("{why}. The app asks again by itself.")
        } else {
            format!("{why}. Nothing is lost: waiting jobs are sent, and running ones checked, as soon as it is back. The app asks by itself.")
        };
        notice(ui, t, Icon::Warning, &text);
    }
    ui.add_space(t.space.item);
}

/// The toolbar under the title: pause or resume and clear finished, the parallel jobs, the API
/// budget, on one centre line at one height. Where that line does not fit, the API budget takes a
/// second row (and in a narrower list still, the parallel jobs a row of their own): never a
/// staircase of wrapped items.
fn toolbar(app: &mut App, ui: &mut Ui, t: &Tokens, finished: usize) {
    let gap = t.space.section;
    let spacing = ui.spacing().item_spacing.x;
    let resume = app.session.enabled(c::QUEUE_RESUME);
    let budget = budget_text(app);
    let label = FontId::new(t.font.label, theme::semibold());
    let text_width = |text: &str, font: FontId| ui.painter().layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER).size().x;
    let button = |text: &str| text_width(text, label.clone()) + t.size.icon_sm + BUTTON_CHROME;
    let labelled = |text: &str| text_width(text, label.clone()) + spacing + t.size.icon_sm + spacing;
    let buttons = button(if resume { "Resume queue" } else { "Pause queue" }) + spacing + button("Clear finished");
    let parallel = labelled("Parallel jobs") + PARALLEL_WIDTH;
    let budget_font =
        if budget.known { FontId::new(t.font.mono, FontFamily::Monospace) } else { FontId::new(t.font.caption, FontFamily::Proportional) };
    let badges: f32 = budget.used_up.iter().map(|(text, _)| spacing + widgets::badge_width(ui, text)).sum();
    let budget_width = labelled("API budget") + text_width(&budget.text, budget_font) + badges;
    // Between two groups: the gap and the item spacing after the first one's last widget.
    let rows = toolbar_rows(ui.available_width(), gap + spacing, [buttons, parallel, budget_width]);
    for (number, row) in rows.iter().enumerate() {
        if number > 0 {
            ui.add_space(t.space.stack);
        }
        ui.horizontal(|ui| {
            for (index, group) in row.iter().enumerate() {
                if index > 0 {
                    ui.add_space(gap);
                }
                match group {
                    Group::Buttons => queue_buttons(app, ui, resume, finished),
                    Group::Parallel => parallel_jobs(app, ui),
                    Group::Budget => budget_line(ui, &budget),
                }
            }
        });
    }
}

/// The parts of the queue's toolbar, which keep together when it takes more than one row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    Buttons,
    Parallel,
    Budget,
}

/// The toolbar's rows in `room`, from the widths of its groups (buttons, parallel jobs, API
/// budget) and the room `between` two groups: all on one line where they fit, else the budget on
/// a second row, else one row each.
fn toolbar_rows(room: f32, between: f32, [buttons, parallel, budget]: [f32; 3]) -> &'static [&'static [Group]] {
    if buttons + between + parallel + between + budget <= room {
        &[&[Group::Buttons, Group::Parallel, Group::Budget]]
    } else if buttons + between + parallel <= room {
        &[&[Group::Buttons, Group::Parallel], &[Group::Budget]]
    } else {
        &[&[Group::Buttons], &[Group::Parallel], &[Group::Budget]]
    }
}

fn queue_buttons(app: &mut App, ui: &mut Ui, resume: bool, finished: usize) {
    if resume {
        let response = widgets::icon_text_button(ui, Icon::Play, "Resume queue", Variant::Accent).on_hover_text("Sends the waiting and held jobs.");
        if response.clicked() {
            app.run(c::QUEUE_RESUME, json!({}));
        }
    } else {
        let response = widgets::icon_text_button(ui, Icon::Pause, "Pause queue", Variant::Secondary)
            .on_hover_text("Stops sending new jobs. Jobs already sent still finish.");
        if response.clicked() {
            app.run(c::QUEUE_PAUSE, json!({}));
        }
    }
    let clear = ui.add_enabled(finished > 0, |ui: &mut Ui| widgets::icon_text_button(ui, Icon::Trash, "Clear finished", Variant::Ghost));
    let help = "Removes finished, failed and cancelled jobs from this list. Their pictures stay in the library.";
    if clear.on_hover_text(help).on_disabled_hover_text("Nothing has finished yet.").clicked() {
        app.run(c::QUEUE_CLEAR, json!({}));
    }
}

fn parallel_jobs(app: &mut App, ui: &mut Ui) {
    widgets::hud(ui, "Parallel jobs");
    widgets::info(ui, PARALLEL_HELP);
    let current = app.session.settings().generation.parallel_jobs;
    let options: Vec<(u32, String)> = (1..=MAX_PARALLEL).map(|count| (count, count.to_string())).collect();
    if let Some(count) = widgets::dropdown(ui, "queue-parallel", "Parallel jobs", &current, &options, PARALLEL_WIDTH) {
        app.run(c::SETTINGS_UPDATE, json!({"patch": {"generation": {"parallelJobs": count}}}));
    }
}

/// What the API budget line says: sends and checks left this minute, and the budgets used up.
struct Budget {
    /// Whether Supermachine has reported its limits yet.
    known: bool,
    text: String,
    /// "Sends used up · 12 s" and its tooltip, per budget used up.
    used_up: Vec<(String, &'static str)>,
}

fn budget_text(app: &App) -> Budget {
    let rate = app.session.rate_status();
    if rate.writes.limit == 0 && rate.reads.limit == 0 {
        return Budget { known: false, text: "known after the first request".to_owned(), used_up: Vec::new() };
    }
    let text =
        format!("sends {}/{} · checks {}/{} left this minute", rate.writes.remaining, rate.writes.limit, rate.reads.remaining, rate.reads.limit);
    let now = now_millis();
    let used_up = [(rate.writes, "Sends"), (rate.reads, "Checks")]
        .into_iter()
        .filter_map(|(budget, name)| {
            let wait = budget.reset_at * 1000 - now;
            (budget.limit > 0 && budget.remaining == 0 && wait > 0).then(|| {
                (format!("{name} used up · {} s", (wait + 999) / 1000), "The queue waits for the next minute and then carries on by itself.")
            })
        })
        .collect();
    Budget { known: true, text, used_up }
}

/// The API budget: sends and checks left this minute.
fn budget_line(ui: &mut Ui, budget: &Budget) {
    let t = Tokens::get(ui.ctx());
    widgets::hud(ui, "API budget");
    widgets::info(ui, BUDGET_HELP);
    if budget.known {
        widgets::mono(ui, &budget.text);
    } else {
        widgets::faint(ui, &budget.text);
    }
    for (text, help) in &budget.used_up {
        widgets::badge(ui, text, t.status.warn.fg).on_hover_text(*help);
    }
}

/// A quiet warning strip with an icon.
fn notice(ui: &mut Ui, t: &Tokens, icon: Icon, text: &str) {
    let tone = &t.status.warn;
    Frame::new()
        .fill(tone.bg)
        .stroke(Stroke::new(t.hairline().width, tone.border))
        .corner_radius(CornerRadius::same(t.radius.control))
        .inner_margin(Margin::symmetric(t.space.pad_control as i8, t.space.stack as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icons::show(ui, icon, t.size.icon_sm, tone.fg);
                ui.add(egui::Label::new(RichText::new(text).size(t.font.label).color(t.text.normal)).wrap());
            });
        });
}

/// A section's title with its count, an optional "i" and an optional summary on the right.
fn section_title(ui: &mut Ui, t: &Tokens, title: &str, help: Option<&str>, summary: Option<String>) {
    ui.add_space(t.space.section);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).family(theme::semibold()).size(t.font.title).color(t.text.normal));
        if let Some(help) = help {
            widgets::info(ui, help);
        }
        if let Some(summary) = summary {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(t.space.pad_control);
                widgets::fitted(ui, &summary, FontId::new(t.font.mono, FontFamily::Monospace), t.text.faint);
            });
        }
    });
    ui.add_space(t.space.stack);
}

/// Finished jobs, newest first, in one section per day.
fn history(app: &mut App, ui: &mut Ui, t: &Tokens, jobs: &[Job], style: &RowStyle, order: &[JobId], shown: &mut Vec<JobId>) {
    let mut finished: Vec<&Job> = jobs.iter().filter(|job| job.state.is_finished()).collect();
    if finished.is_empty() {
        return;
    }
    finished.sort_by_key(|job| std::cmp::Reverse((ended(job), job.id.0)));
    let retry = finished.iter().any(|job| matches!(job.state, JobState::Failed { .. } | JobState::Cancelled));
    let style = RowStyle { actions: if retry { ONE_BUTTON } else { 0.0 }, ..*style };
    let today = chrono::Local::now().date_naive();
    let mut days: Vec<(NaiveDate, Vec<&Job>)> = Vec::new();
    for job in finished {
        let day = local_day(ended(job)).unwrap_or(today);
        match days.last_mut() {
            Some((seen, members)) if *seen == day => members.push(job),
            _ => days.push((day, vec![job])),
        }
    }
    for (index, (day, members)) in days.iter().enumerate() {
        let spent: Cost = members.iter().filter_map(|job| job.timing.charged).sum();
        let pictures: usize = members.iter().map(|job| results_of(job).len()).sum();
        let mut summary = format!("{} job{}", members.len(), if members.len() == 1 { "" } else { "s" });
        if pictures > 0 {
            summary.push_str(&format!(" · {pictures} picture{}", if pictures == 1 { "" } else { "s" }));
        }
        if !spent.is_zero() {
            summary.push_str(&format!(" · {}", spent.describe()));
        }
        let help = (index == 0).then_some(HISTORY_HELP);
        section_title(ui, t, &day_label(*day, today), help, Some(summary));
        list(app, ui, t, &format!("day-{day}"), members, &style, &[], order, shown);
    }
}

/// A day's name: Today, Yesterday, a weekday this week, else the date.
fn day_label(day: NaiveDate, today: NaiveDate) -> String {
    match (today - day).num_days() {
        0 => "Today".to_owned(),
        1 => "Yesterday".to_owned(),
        2..=6 => day.format("%A").to_string(),
        _ if day.year() == today.year() => day.format("%A, %-d %B").to_string(),
        _ => day.format("%-d %B %Y").to_string(),
    }
}

fn local_day(millis: i64) -> Option<NaiveDate> {
    chrono::Local.timestamp_millis_opt(millis).single().map(|time| time.date_naive())
}

// --- Rows ----------------------------------------------------------------------------------------

/// Which columns a list's rows show at its width.
#[derive(Clone, Copy)]
struct RowStyle {
    thumbs: usize,
    duration: bool,
    time: bool,
    /// Room kept on the right for the rows' buttons (0: none).
    actions: f32,
}

impl RowStyle {
    fn for_width(width: f32) -> Self {
        let thumbs = if width >= WIDE_ROW {
            ROW_THUMBS
        } else if width >= NARROW_ROW {
            2
        } else {
            1
        };
        RowStyle { thumbs, duration: width >= MEDIUM_ROW, time: width >= WIDE_ROW, actions: 0.0 }
    }
}

enum Entry<'a> {
    Job(&'a Job),
    /// Jobs started together (a batch, a grid, a showcase), by group id.
    Group(String, Vec<&'a Job>),
}

/// The jobs in order, with jobs that share a group gathered where the first of them stands.
fn entries<'a>(members: &[&'a Job]) -> Vec<Entry<'a>> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for job in members {
        if let Some(group) = job.group.as_deref() {
            *counts.entry(group).or_default() += 1;
        }
    }
    let mut entries: Vec<Entry<'a>> = Vec::new();
    let mut placed: HashMap<String, usize> = HashMap::new();
    for &job in members {
        let shared = job.group.as_deref().filter(|group| counts.get(group).copied().unwrap_or(0) > 1);
        match shared {
            Some(group) => match placed.get(group) {
                Some(&index) => {
                    if let Some(Entry::Group(_, jobs)) = entries.get_mut(index) {
                        jobs.push(job);
                    }
                }
                None => {
                    placed.insert(group.to_owned(), entries.len());
                    entries.push(Entry::Group(group.to_owned(), vec![job]));
                }
            },
            None => entries.push(Entry::Job(job)),
        }
    }
    entries
}

#[allow(clippy::too_many_arguments)]
fn list(
    app: &mut App,
    ui: &mut Ui,
    t: &Tokens,
    section: &str,
    members: &[&Job],
    style: &RowStyle,
    waiting: &[JobId],
    order: &[JobId],
    shown: &mut Vec<JobId>,
) {
    for entry in entries(members) {
        match entry {
            Entry::Job(job) => {
                shown.push(job.id);
                job_row(app, ui, t, job, style, waiting, order);
            }
            Entry::Group(key, jobs) => {
                let open_key = format!("{section}:{key}");
                let open = app.queue.open_groups.contains(&open_key);
                if group_row(app, ui, t, &jobs, style, open) {
                    if open {
                        app.queue.open_groups.remove(&open_key);
                    } else {
                        app.queue.open_groups.insert(open_key);
                    }
                }
                if open {
                    ui.indent(("queue-group", section, &key), |ui| {
                        let style = RowStyle::for_width(ui.available_width());
                        let style = RowStyle { actions: style_actions(&jobs, waiting), ..style };
                        for job in &jobs {
                            shown.push(job.id);
                            job_row(app, ui, t, job, &style, waiting, order);
                        }
                    });
                }
            }
        }
    }
}

/// The room a group's rows keep for buttons.
fn style_actions(jobs: &[&Job], waiting: &[JobId]) -> f32 {
    if jobs.iter().any(|job| waiting.contains(&job.id)) {
        WAITING_BUTTONS
    } else if jobs.iter().any(|job| !matches!(job.state, JobState::Done { .. })) {
        ONE_BUTTON
    } else {
        0.0
    }
}

/// The parts of a row: pictures on the left, text in the middle, figures and buttons on the right.
struct RowLayout {
    rect: Rect,
    strip: Rect,
    text: Rect,
    cost: Rect,
    duration: Option<Rect>,
    time: Option<Rect>,
    actions: Option<Rect>,
}

fn row_layout(t: &Tokens, rect: Rect, style: &RowStyle) -> RowLayout {
    let inner = rect.shrink2(vec2(t.space.pad_control, (ROW_HEIGHT - ROW_THUMB) / 2.0));
    let strip_width = style.thumbs as f32 * ROW_THUMB + (style.thumbs as f32 - 1.0) * THUMB_GAP;
    let strip = Rect::from_min_size(inner.min, vec2(strip_width, ROW_THUMB));
    let mut right = inner.right();
    let mut column = |width: f32| {
        let rect = Rect::from_min_max(pos2(right - width, inner.top()), pos2(right, inner.bottom()));
        right -= width;
        rect
    };
    let actions = (style.actions > 0.0).then(|| column(style.actions));
    let time = style.time.then(|| column(TIME_COLUMN));
    let duration = style.duration.then(|| column(DURATION_COLUMN));
    let cost = column(COST_COLUMN);
    let text = Rect::from_min_max(pos2(strip.right() + t.space.section, inner.top()), pos2(cost.left() - t.space.item, inner.bottom()));
    RowLayout { rect, strip, text, cost, duration, time, actions }
}

/// The row's background: hover and selection, animated.
fn paint_row(ui: &Ui, t: &Tokens, response: &egui::Response, selected: bool) {
    let rect = response.rect;
    let hovered = widgets::pointer_over(ui, response) || response.has_focus();
    let m = &t.fx.motion;
    let hover =
        ui.ctx().animate_bool_with_time_and_easing(response.id.with("hover"), hovered, if hovered { m.hover_in } else { m.hover_out }, ease_standard);
    let radius = CornerRadius::same(t.radius.surface);
    if selected {
        ui.painter().rect(rect, radius, t.state.selected, Stroke::new(1.0, fade(t.accent.solid, 0.45)), egui::StrokeKind::Inside);
        let bar = Rect::from_min_size(pos2(rect.left() + 1.0, rect.top() + t.space.item), vec2(SELECTED_BAR, rect.height() - 2.0 * t.space.item));
        ui.painter().rect_filled(bar, CornerRadius::same(BAR_RADIUS), t.accent.solid);
    } else if hover > 0.0 {
        ui.painter().rect_filled(rect, radius, fade(t.state.hover, hover));
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect, radius, Stroke::new(FOCUS_RING, t.line.focus), egui::StrokeKind::Inside);
    }
}

/// A pill's text: capitals in the badge face, slightly tracked.
fn pill_text(ui: &Ui, t: &Tokens, text: &str, ink: Color32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    let format = egui::TextFormat {
        font_id: FontId::new(t.font.hud, theme::hud()),
        color: ink,
        extra_letter_spacing: t.font.hud * PILL_TRACKING,
        ..Default::default()
    };
    job.append(&text.to_uppercase(), 0.0, format);
    ui.painter().layout_job(job)
}

/// A status pill painted at `left_center`: capitals on the state's tone. Returns its rect.
fn paint_pill(ui: &Ui, t: &Tokens, left_center: egui::Pos2, text: &str, tone: Tone) -> Rect {
    let galley = pill_text(ui, t, text, tone.fg);
    let rect = Rect::from_min_size(pos2(left_center.x, left_center.y - (galley.size().y + 2.0 * PILL_PAD.y) / 2.0), galley.size() + 2.0 * PILL_PAD);
    ui.painter().rect(rect, CornerRadius::same(t.radius.control), tone.bg, Stroke::new(1.0, tone.border), egui::StrokeKind::Inside);
    ui.painter().galley(rect.min + PILL_PAD, galley, tone.fg);
    rect
}

/// A status pill as a widget (the details' title).
fn pill(ui: &mut Ui, t: &Tokens, state: &JobState) {
    let label = state.label();
    let width = pill_text(ui, t, label, t.text.normal).size().x + 2.0 * PILL_PAD.x;
    let (rect, response) = ui.allocate_exact_size(vec2(width, t.size.control_sm), Sense::hover());
    paint_pill(ui, t, pos2(rect.left(), rect.center().y), label, tone(t, state));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("Status: {label}")));
}

#[derive(Clone, Copy)]
struct Tone {
    fg: Color32,
    bg: Color32,
    border: Color32,
}

fn tone(t: &Tokens, state: &JobState) -> Tone {
    let from = |tone: &theme::Tone| Tone { fg: tone.fg, bg: tone.bg, border: tone.border };
    match state {
        JobState::Done { .. } => from(&t.status.good),
        JobState::Failed { .. } => from(&t.status.bad),
        JobState::Held { .. } => from(&t.status.warn),
        JobState::Submitting | JobState::Running { .. } | JobState::Downloading { .. } => {
            Tone { fg: t.accent.text, bg: t.accent.soft, border: fade(t.accent.solid, 0.45) }
        }
        JobState::Queued | JobState::Cancelled => Tone { fg: t.text.muted, bg: t.state.wash, border: t.line.control_edge },
    }
}

/// The model's title, or the label's start when the job has none.
fn model_name(job: &Job) -> String {
    if job.model_title.is_empty() { job.label.split(" · ").next().unwrap_or_default().to_owned() } else { job.model_title.clone() }
}

/// The start of the prompt for a row (the label when the job has no prompt).
fn row_prompt(job: &Job) -> String {
    let text = q::prompt(job);
    let text = if text.trim().is_empty() { job.label.clone() } else { text };
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One job: a row that selects it, with its pictures, state, model, prompt, cost and duration.
fn job_row(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job, style: &RowStyle, waiting: &[JobId], order: &[JobId]) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let selected = app.queue.selected == Some(job.id);
    let layout = row_layout(t, rect, style);
    let now = now_millis();
    if ui.is_rect_visible(rect) {
        paint_row(ui, t, &response, selected);
        // Line one: the state and the model; line two: the start of the prompt.
        let line_one = layout.text.top() + layout.text.height() * 0.28;
        let line_two = layout.text.top() + layout.text.height() * 0.76;
        let pill = paint_pill(ui, t, pos2(layout.text.left(), line_one), job.state.label(), tone(t, &job.state));
        let title_left = pill.right() + t.space.item;
        let title =
            widgets::elided(ui, &model_name(job), FontId::new(t.font.body, theme::semibold()), t.text.normal, layout.text.right() - title_left);
        ui.painter().galley(pos2(title_left, line_one - title.size().y / 2.0), title, t.text.normal);
        let (second, ink) = match &job.state {
            JobState::Held { reason } => (reason.clone(), t.status.warn.fg),
            JobState::Failed { error } => {
                (format!("{} · {}", q::failure_reason(error).split(". ").next().unwrap_or_default(), row_prompt(job)), t.status.bad.fg)
            }
            _ => match app.session.job_waits_for_account(job) {
                Some(account) => (format!("Waits for the account {account} · {}", row_prompt(job)), t.status.warn.fg),
                None => (row_prompt(job), t.text.muted),
            },
        };
        let galley = widgets::elided(ui, &second, FontId::new(t.font.label, FontFamily::Proportional), ink, layout.text.width());
        ui.painter().galley(pos2(layout.text.left(), line_two - galley.size().y / 2.0), galley, ink);
        figures(ui, t, &layout, &job_cost(t, job), job_duration(job, now), job.state.is_active(), ended_or_created(job));
        if job.state.is_active() {
            progress_bar(ui, t, rect);
        }
    }
    // The pictures and buttons sit on top of the row: they get their own clicks.
    strip(app, ui, t, job, &layout, style.thumbs);
    if let Some(actions_rect) = layout.actions {
        let mut child = ui.new_child(UiBuilder::new().max_rect(actions_rect).layout(Layout::right_to_left(Align::Center)));
        row_actions(app, &mut child, t, job, waiting, order);
    }
    let name = format!("Job {} · {} · {}: {}", job.id, job.state.label(), model_name(job), row_prompt(job));
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, &name));
    if selected && app.queue.reveal {
        response.scroll_to_me(None);
        app.queue.reveal = false;
    }
    if response.clicked() {
        app.queue.select(if selected { None } else { Some(job.id) });
        app.queue.reveal = false;
    }
}

/// The time a row shows: when it ended, or when it was queued.
fn ended_or_created(job: &Job) -> i64 {
    if job.state.is_finished() { ended(job) } else { job.created_at }
}

/// Cost, duration and time, right-aligned in their columns.
fn figures(ui: &Ui, t: &Tokens, layout: &RowLayout, cost: &(String, Color32), duration: Option<String>, live: bool, at: i64) {
    let mono = FontId::new(t.font.mono, FontFamily::Monospace);
    let center = layout.rect.center().y;
    let right_text = |rect: Rect, text: &str, ink: Color32, font: FontId| {
        let galley = widgets::elided(ui, text, font, ink, rect.width() - t.space.item);
        ui.painter().galley(pos2(rect.right() - galley.size().x, center - galley.size().y / 2.0), galley, ink);
    };
    right_text(layout.cost, &cost.0, cost.1, mono.clone());
    if let (Some(rect), Some(text)) = (layout.duration, duration) {
        right_text(rect, &text, if live { t.accent.text } else { t.text.muted }, mono.clone());
    }
    if let Some(rect) = layout.time {
        right_text(rect, &clock_time(at), t.text.faint, FontId::new(t.font.label, FontFamily::Proportional));
    }
}

/// The cost a row shows, and its ink: charged, estimated (≈) or nothing.
fn job_cost(t: &Tokens, job: &Job) -> (String, Color32) {
    match (&job.timing.charged, &job.state) {
        (Some(cost), _) => (short_cost(cost), t.text.normal),
        (None, state) if state.is_finished() => ("—".to_owned(), t.text.faint),
        (None, _) => (format!("≈ {}", short_cost(&job.estimate.cost)), t.text.muted),
    }
}

/// "1.5 cr", "60 gems", "2 cr + 60 gems", "free".
fn short_cost(cost: &Cost) -> String {
    let amount = superimage_core::cost::amount;
    match (cost.credits > 1e-9, cost.gems > 1e-9) {
        (true, true) => format!("{} cr + {} gems", amount(cost.credits), amount(cost.gems)),
        (true, false) => format!("{} cr", amount(cost.credits)),
        (false, true) => format!("{} gems", amount(cost.gems)),
        (false, false) => "free".to_owned(),
    }
}

/// How long a row's job took (or has been running).
fn job_duration(job: &Job, now: i64) -> Option<String> {
    job.timing.took_ms(now).map(clock)
}

/// A thin bar moving along the bottom of a running job's row.
fn progress_bar(ui: &Ui, t: &Tokens, rect: Rect) {
    let phase = skeleton_phase(ui, &t.fx);
    let track = Rect::from_min_max(
        pos2(rect.left() + t.space.item, rect.bottom() - PROGRESS_BAR - 1.0),
        pos2(rect.right() - t.space.item, rect.bottom() - 1.0),
    );
    ui.painter().rect_filled(track, CornerRadius::same(BAR_RADIUS), fade(t.accent.solid, 0.15));
    let length = track.width() * PROGRESS_SHARE;
    let x = track.left() - length + (track.width() + length) * phase;
    let bar = Rect::from_min_max(pos2(x.max(track.left()), track.top()), pos2((x + length).min(track.right()), track.bottom()));
    if bar.width() > 0.0 {
        ui.painter().rect_filled(bar, CornerRadius::same(BAR_RADIUS), t.accent.solid);
    }
}

/// The row's pictures: results (click shows a picture's details), skeletons while it is made, or
/// a mark for a failed or cancelled job.
fn strip(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job, layout: &RowLayout, slots: usize) {
    let radius = CornerRadius::same(t.radius.control);
    let slot = |index: usize| Rect::from_min_size(layout.strip.min + vec2(index as f32 * (ROW_THUMB + THUMB_GAP), 0.0), Vec2::splat(ROW_THUMB));
    let visible = ui.is_rect_visible(layout.strip);
    match &job.state {
        JobState::Done { images, .. } if !images.is_empty() => {
            let order = result_keys(job);
            for (index, id) in images.iter().take(slots).enumerate() {
                let rect = slot(index);
                let response = ui.interact(rect, ui.scope_id().with(("queue-thumb", job.id.0, id.0)), Sense::click());
                let record = result(app, *id);
                if visible {
                    ui.painter().rect_filled(rect, radius, t.surface.sunken);
                    let texture = record.as_ref().and_then(|image| Item::local(image).thumb(app));
                    match (&record, texture) {
                        (_, Some(texture)) => {
                            let uv = cover_uv(texture.resolution_vec2(), rect.size());
                            ui.painter().add(rounded_image(rect, radius, texture.id(), uv, Color32::WHITE));
                        }
                        // Deleted from the library since: a quiet mark, not a "loading" pulse.
                        (None, None) => {
                            ui.painter().rect_filled(rect, radius, t.state.wash);
                            let icon = Rect::from_center_size(rect.center(), Vec2::splat(t.size.icon_sm));
                            icons::paint(ui, icon, Icon::Trash, t.size.icon_sm, t.text.faint);
                        }
                        (Some(_), None) => paint_skeleton(ui.painter(), rect, radius, SkeletonStyle::Pulse, 0.0, &t.fx),
                    }
                    let more = images.len().saturating_sub(slots);
                    if index + 1 == slots && more > 0 {
                        ui.painter().rect_filled(rect, radius, t.surface.scrim);
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            format!("+{}", more + 1),
                            FontId::new(t.font.label, theme::semibold()),
                            t.fx.ink_on_color,
                        );
                    }
                    let ring = if response.hovered() || response.has_focus() { t.line.focus } else { t.line.divider };
                    ui.painter().rect_stroke(rect, radius, Stroke::new(1.0, ring), egui::StrokeKind::Inside);
                }
                let name = format!("Picture #{} of job {}", id.0, job.id);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &name));
                let Some(record) = record else {
                    response.on_hover_text("This picture was deleted from the library (its file is in the recycle bin).");
                    continue;
                };
                let item = Item::local(&record);
                if response.double_clicked() {
                    actions::run(app, ui, Action::ViewLarge, std::slice::from_ref(&item), &order);
                } else if response.clicked() {
                    open_picture(app, job.id, *id, &order);
                }
                response.on_hover_text("Click for this picture's details, double-click to view it large").context_menu(|ui| {
                    actions::menu(app, ui, std::slice::from_ref(&item), &order);
                });
            }
        }
        state if visible && (state.is_active() || is_waiting(state)) => {
            let waiting = is_waiting(state);
            let phase = if waiting { 0.0 } else { skeleton_phase(ui, &t.fx) };
            for index in 0..(job.expected.max(1) as usize).min(slots) {
                let rect = slot(index);
                ui.painter().rect_filled(rect, radius, t.surface.sunken);
                paint_skeleton(ui.painter(), rect, radius, if waiting { SkeletonStyle::Pulse } else { SkeletonStyle::Shimmer }, phase, &t.fx);
                ui.painter().rect_stroke(rect, radius, t.hairline(), egui::StrokeKind::Inside);
            }
        }
        state if visible => {
            let rect = slot(0);
            let (icon, fill, ink) = match state {
                JobState::Failed { .. } => (Icon::Warning, t.status.bad.bg, t.status.bad.fg),
                JobState::Cancelled => (Icon::Close, t.state.wash, t.text.faint),
                _ => (Icon::Library, t.state.wash, t.text.faint),
            };
            ui.painter().rect(rect, radius, fill, t.hairline(), egui::StrokeKind::Inside);
            icons::paint(ui, rect, icon, t.size.icon_md, ink);
        }
        _ => {}
    }
}

/// Shows one of `job`'s pictures in the details (selecting it the way every grid does).
fn open_picture(app: &mut App, job: JobId, image: ImageId, order: &[Key]) {
    let key = Key::Local(image);
    gallery::set_picks(app, Source::Local, Picks { selected: vec![key.clone()], focus: Some(key.clone()), anchor: Some(key) });
    app.gallery.order = order.to_vec();
    app.ui.show_inspector = true;
    app.queue.selected = Some(job);
    app.queue.picture = true;
}

/// The library keys of a job's pictures, in order.
fn result_keys(job: &Job) -> Vec<Key> {
    results_of(job).iter().copied().map(Key::Local).collect()
}

fn results_of(job: &Job) -> &[ImageId] {
    match &job.state {
        JobState::Done { images, .. } => images,
        _ => &[],
    }
}

/// A batch, grid or showcase: one row that folds its jobs. Returns whether it was clicked.
fn group_row(app: &mut App, ui: &mut Ui, t: &Tokens, jobs: &[&Job], style: &RowStyle, open: bool) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW_HEIGHT), Sense::click());
    let style = RowStyle { actions: 0.0, ..*style };
    let layout = row_layout(t, rect, &style);
    let kind = group_kind(jobs);
    let now = now_millis();
    if ui.is_rect_visible(rect) {
        paint_row(ui, t, &response, false);
        let line_one = layout.text.top() + layout.text.height() * 0.28;
        let line_two = layout.text.top() + layout.text.height() * 0.76;
        let chevron = Rect::from_center_size(pos2(layout.text.left() + t.size.icon_sm / 2.0, line_one), Vec2::splat(t.size.icon_sm));
        icons::paint(ui, chevron, if open { Icon::ChevronDown } else { Icon::ChevronRight }, t.size.icon_sm, t.text.muted);
        let pill = paint_pill(ui, t, pos2(chevron.right() + t.space.inline, line_one), kind, group_tone(t, jobs));
        let models: HashSet<&str> = jobs.iter().map(|job| job.model_title.as_str()).collect();
        let title = if models.len() == 1 {
            format!("{} jobs · {}", jobs.len(), model_name(jobs[0]))
        } else {
            format!("{} jobs · {} models", jobs.len(), models.len())
        };
        let title_left = pill.right() + t.space.item;
        let galley = widgets::elided(ui, &title, FontId::new(t.font.body, theme::semibold()), t.text.normal, layout.text.right() - title_left);
        ui.painter().galley(pos2(title_left, line_one - galley.size().y / 2.0), galley, t.text.normal);
        let second = format!("{} · {}", state_counts(jobs), jobs.first().map(|job| row_prompt(job)).unwrap_or_default());
        let galley = widgets::elided(ui, &second, FontId::new(t.font.label, FontFamily::Proportional), t.text.muted, layout.text.width());
        ui.painter().galley(pos2(layout.text.left(), line_two - galley.size().y / 2.0), galley, t.text.muted);
        let charged: Cost = jobs.iter().filter_map(|job| job.timing.charged).sum();
        let cost = if charged.is_zero() && jobs.iter().any(|job| !job.state.is_finished()) {
            let estimate: Cost = jobs.iter().map(|job| job.estimate.cost).sum();
            (format!("≈ {}", short_cost(&estimate)), t.text.muted)
        } else if charged.is_zero() {
            ("—".to_owned(), t.text.faint)
        } else {
            (short_cost(&charged), t.text.normal)
        };
        let start = jobs.iter().filter_map(|job| job.timing.started_at).min();
        let end = jobs.iter().all(|job| job.state.is_finished()).then(|| jobs.iter().filter_map(|job| job.timing.finished_at).max()).flatten();
        let duration = start.map(|start| clock(end.unwrap_or(now) - start));
        let live = jobs.iter().any(|job| job.state.is_active());
        let at = jobs.iter().map(|job| ended_or_created(job)).max().unwrap_or(now);
        figures(ui, t, &layout, &cost, duration, live, at);
        if live {
            progress_bar(ui, t, rect);
        }
        // The group's first pictures (skeletons for jobs still being made).
        let radius = CornerRadius::same(t.radius.control);
        let mut index = 0;
        for job in jobs {
            for id in results_of(job) {
                if index >= style.thumbs {
                    break;
                }
                let slot = Rect::from_min_size(layout.strip.min + vec2(index as f32 * (ROW_THUMB + THUMB_GAP), 0.0), Vec2::splat(ROW_THUMB));
                ui.painter().rect_filled(slot, radius, t.surface.sunken);
                if let Some(texture) = result(app, *id).and_then(|image| Item::local(&image).thumb(app)) {
                    ui.painter().add(rounded_image(slot, radius, texture.id(), cover_uv(texture.resolution_vec2(), slot.size()), Color32::WHITE));
                }
                ui.painter().rect_stroke(slot, radius, t.hairline(), egui::StrokeKind::Inside);
                index += 1;
            }
        }
        if index == 0 {
            let slot = Rect::from_min_size(layout.strip.min, Vec2::splat(ROW_THUMB));
            ui.painter().rect_filled(slot, radius, t.surface.sunken);
            paint_skeleton(
                ui.painter(),
                slot,
                radius,
                if live { SkeletonStyle::Shimmer } else { SkeletonStyle::Pulse },
                if live { skeleton_phase(ui, &t.fx) } else { 0.0 },
                &t.fx,
            );
        }
    }
    let (low, high) = (jobs.iter().map(|job| job.id.0).min().unwrap_or(0), jobs.iter().map(|job| job.id.0).max().unwrap_or(0));
    let name = format!("{kind} of {} jobs (jobs {low}-{high}): {}", jobs.len(), state_counts(jobs));
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::DisclosureTriangle, true, open, &name));
    let hint = if open { "Click to fold the group" } else { "Click to show the jobs of this group" };
    response.on_hover_text(hint).clicked()
}

/// What kind of group the jobs were started as.
fn group_kind(jobs: &[&Job]) -> &'static str {
    let Some(first) = jobs.first() else { return "Batch" };
    if first.group.as_deref().is_some_and(|group| group.starts_with("showcase")) {
        "Showcase"
    } else if first.grid.is_some() {
        "Grid"
    } else {
        "Batch"
    }
}

/// A group's pill: running while any runs, bad when all failed, warn when some did, else good.
fn group_tone(t: &Tokens, jobs: &[&Job]) -> Tone {
    if let Some(active) = jobs.iter().find(|job| job.state.is_active()) {
        return tone(t, &active.state);
    }
    let failed = jobs.iter().filter(|job| matches!(job.state, JobState::Failed { .. })).count();
    let done = jobs.iter().filter(|job| matches!(job.state, JobState::Done { .. })).count();
    let from = |tone: &theme::Tone| Tone { fg: tone.fg, bg: tone.bg, border: tone.border };
    if done == jobs.len() {
        from(&t.status.good)
    } else if failed == jobs.len() {
        from(&t.status.bad)
    } else if failed > 0 {
        from(&t.status.warn)
    } else {
        tone(t, &JobState::Queued)
    }
}

/// "2 done · 1 failed" for a group's row.
fn state_counts(jobs: &[&Job]) -> String {
    let mut counts: Vec<(&'static str, usize)> = Vec::new();
    for job in jobs {
        let label = job.state.label();
        match counts.iter_mut().find(|(seen, _)| *seen == label) {
            Some((_, count)) => *count += 1,
            None => counts.push((label, 1)),
        }
    }
    counts.iter().map(|(label, count)| format!("{count} {}", label.to_lowercase())).collect::<Vec<_>>().join(" · ")
}

/// A result's library record (cached until the library changes).
fn result(app: &mut App, id: ImageId) -> Option<LibraryImage> {
    let revision = app.session.library_revision();
    if app.queue.results.as_ref().is_none_or(|(seen, _)| *seen != revision) {
        app.queue.results = Some((revision, HashMap::new()));
    }
    if let Some(found) = app.queue.results.as_ref().and_then(|(_, records)| records.get(&id)) {
        return found.clone();
    }
    let found = app.session.library().get(id).ok().flatten();
    if let Some((_, records)) = app.queue.results.as_mut() {
        records.insert(id, found.clone());
    }
    found
}

/// A push button whose accessible name says which item it acts on (the visible label is short).
pub(super) fn named_button(ui: &mut Ui, icon: Option<Icon>, label: &str, name: &str, variant: Variant) -> egui::Response {
    let enabled = ui.is_enabled();
    let response = widgets::button_full(ui, icon, label, variant, 0.0);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    response
}

/// The row's buttons, right to left: retry a failed job, cancel or reorder a waiting one.
fn row_actions(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job, waiting: &[JobId], order: &[JobId]) {
    let target = format!("job {}: {}", job.id, job.label);
    match &job.state {
        JobState::Done { .. } => {}
        JobState::Failed { .. } | JobState::Cancelled => {
            let response = named_button(ui, Some(Icon::Refresh), "Retry", &format!("Retry {target}"), Variant::Secondary);
            if response.on_hover_text(format!("Queues it again ({}).", job.estimate.describe())).clicked() {
                let answer = app.run(c::QUEUE_RETRY, json!({"id": job.id.0}));
                // Open details follow the job to its retry.
                if app.queue.selected == Some(job.id)
                    && let Some(new) = new_job(answer.as_ref())
                {
                    app.queue.select(Some(new));
                }
            }
        }
        state => {
            let response = named_button(ui, Some(Icon::Close), "Cancel", &format!("Cancel {target}"), Variant::Ghost);
            if response.on_hover_text(cancel_note(state)).clicked() {
                app.run(c::QUEUE_CANCEL, json!({"ids": [job.id.0]}));
            }
            if let Some(index) = waiting.iter().position(|id| *id == job.id) {
                let next = waiting.get(index + 1).copied();
                let previous = index.checked_sub(1).and_then(|before| waiting.get(before).copied());
                ui.add_space(t.space.inline);
                let down = ui.add_enabled_ui(next.is_some(), |ui| named_button(ui, None, "↓", &format!("Move down {target}"), Variant::Ghost)).inner;
                if down.on_hover_text("Send it later").clicked()
                    && let Some(next) = next
                {
                    move_past(app, job.id, next, order);
                }
                let up = ui.add_enabled_ui(previous.is_some(), |ui| named_button(ui, None, "↑", &format!("Move up {target}"), Variant::Ghost)).inner;
                if up.on_hover_text("Send it sooner").clicked()
                    && let Some(previous) = previous
                {
                    move_past(app, job.id, previous, order);
                }
            }
        }
    }
}

/// Moves `id` past the waiting job `other` (which may be several places away in the queue, with
/// running or finished jobs between them).
fn move_past(app: &mut App, id: JobId, other: JobId, order: &[JobId]) {
    let (Some(from), Some(to)) = (order.iter().position(|job| *job == id), order.iter().position(|job| *job == other)) else { return };
    let by = if to < from { -1 } else { 1 };
    for _ in 0..from.abs_diff(to) {
        if app.run(c::QUEUE_MOVE, json!({"id": id.0, "by": by})).is_none() {
            break;
        }
    }
}

/// The list's keyboard: up and down move between jobs, Esc closes the details. Nothing happens
/// while a text field has the keyboard, a window is open or a picture's details show.
fn keyboard(app: &mut App, ui: &Ui, shown: &[JobId]) {
    if app.queue.picture || app.gallery.lightbox.is_some() || app.dialog.is_some() || ui.ctx().egui_wants_keyboard_input() {
        return;
    }
    let (up, down, escape) =
        ui.input(|input| (input.key_pressed(EguiKey::ArrowUp), input.key_pressed(EguiKey::ArrowDown), input.key_pressed(EguiKey::Escape)));
    if escape && app.queue.selected.is_some() {
        app.queue.select(None);
        return;
    }
    let step: isize = match (up, down) {
        (true, false) => -1,
        (false, true) => 1,
        _ => return,
    };
    if shown.is_empty() {
        return;
    }
    let current = app.queue.selected.and_then(|id| shown.iter().position(|shown| *shown == id));
    let next = match current {
        Some(index) => (index as isize + step).clamp(0, shown.len() as isize - 1) as usize,
        None => 0,
    };
    app.queue.select(Some(shown[next]));
}

// --- Formatting ----------------------------------------------------------------------------------

/// A duration as a clock: "0:08", "12:40", "1:02:03".
fn clock(ms: i64) -> String {
    let seconds = (ms.max(0) + 500) / 1000;
    let (hours, minutes, seconds) = (seconds / 3600, (seconds % 3600) / 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// A duration in words: "8 s", "1 min 12 s", "2 h 5 min".
fn words(ms: i64) -> String {
    let seconds = (ms.max(0) + 500) / 1000;
    match seconds {
        ..60 => format!("{seconds} s"),
        60..3600 => format!("{} min {} s", seconds / 60, seconds % 60),
        _ => format!("{} h {} min", seconds / 3600, (seconds % 3600) / 60),
    }
}

/// "14:32" for a row's time column.
fn clock_time(millis: i64) -> String {
    chrono::Local.timestamp_millis_opt(millis).single().map(|time| time.format("%H:%M").to_string()).unwrap_or_default()
}

/// "14:32:05" today, "yesterday 14:32", else "2026-11-30 14:32".
fn exact_time(millis: i64) -> String {
    let Some(time) = chrono::Local.timestamp_millis_opt(millis).single() else { return String::new() };
    let today = chrono::Local::now().date_naive();
    match (today - time.date_naive()).num_days() {
        0 => time.format("%H:%M:%S").to_string(),
        1 => format!("yesterday {}", time.format("%H:%M")),
        _ => time.format("%Y-%m-%d %H:%M").to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_read_as_people_say_them() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        assert_eq!(day_label(today, today), "Today");
        assert_eq!(day_label(NaiveDate::from_ymd_opt(2026, 12, 1).unwrap(), today), "Yesterday");
        assert_eq!(day_label(NaiveDate::from_ymd_opt(2026, 11, 28).unwrap(), today), "Saturday");
        assert_eq!(day_label(NaiveDate::from_ymd_opt(2026, 10, 5).unwrap(), today), "Monday, 5 October");
        assert_eq!(day_label(NaiveDate::from_ymd_opt(2025, 12, 31).unwrap(), today), "31 December 2025");
    }

    #[test]
    fn durations_round_to_whole_seconds_and_grow_units() {
        assert_eq!(clock(8_400), "0:08");
        assert_eq!(clock(8_600), "0:09");
        assert_eq!(clock(754_000), "12:34");
        assert_eq!(clock(3_723_000), "1:02:03");
        assert_eq!(clock(-5), "0:00", "a clock that ran backwards shows nothing");
        assert_eq!(words(8_000), "8 s");
        assert_eq!(words(72_000), "1 min 12 s");
        assert_eq!(words(7_500_000), "2 h 5 min");
    }

    #[test]
    fn the_toolbar_takes_whole_groups_to_new_rows_instead_of_wrapping() {
        let widths = [260.0, 190.0, 240.0];
        let between = 18.0;
        let one_line: f32 = widths.iter().sum::<f32>() + 2.0 * between;
        assert_eq!(toolbar_rows(one_line, between, widths), [&[Group::Buttons, Group::Parallel, Group::Budget][..]]);
        let two = toolbar_rows(one_line - 1.0, between, widths);
        assert_eq!(two, [&[Group::Buttons, Group::Parallel][..], &[Group::Budget][..]], "the budget moves down as a whole");
        let three = toolbar_rows(widths[0] + between + widths[1] - 1.0, between, widths);
        assert_eq!(three.len(), 3);
        for rows in [two, three] {
            let order: Vec<Group> = rows.iter().flat_map(|row| row.iter().copied()).collect();
            assert_eq!(order, [Group::Buttons, Group::Parallel, Group::Budget], "every group once, in reading order");
        }
    }

    #[test]
    fn narrow_rows_drop_columns_before_the_cost() {
        let wide = RowStyle::for_width(WIDE_ROW);
        let medium = RowStyle::for_width(MEDIUM_ROW);
        let narrow = RowStyle::for_width(NARROW_ROW - 1.0);
        assert!(wide.time && wide.duration && wide.thumbs == ROW_THUMBS);
        assert!(!medium.time && medium.duration && medium.thumbs < wide.thumbs);
        assert!(!narrow.duration && narrow.thumbs < medium.thumbs);
    }
}
