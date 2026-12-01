//! The Queue page: every job with its state, in three groups (running, waiting, finished), with
//! pause and resume, cancel, retry and reordering, and the API budget the queue works within.

use std::collections::{HashMap, HashSet};

use egui::{Align, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use serde_json::json;
use superimage_core::{Estimate, ImageId, Job, JobId, JobState, LibraryImage, now_millis};
use superimage_engine::commands as c;

use crate::app::{App, Page};
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// Side of a result thumbnail in a finished job's row.
const THUMB: f32 = 48.0;
/// Results shown in one row; the rest are counted.
const MAX_THUMBS: usize = 8;
/// Width of the moving bar of a running job.
const PROGRESS_WIDTH: f32 = 180.0;
/// Width of the column that holds the state badges, so the labels line up.
const BADGE_COLUMN: f32 = 104.0;
/// Width of the parallel-jobs dropdown.
const PARALLEL_WIDTH: f32 = 56.0;
/// Width of the keyboard focus ring on a group's header.
const FOCUS_RING: f32 = 2.0;
/// The most jobs that may run at once (the settings allow 1-10).
const MAX_PARALLEL: u32 = 10;

const BUDGET_HELP: &str = "Supermachine allows 10 sends (new jobs, tool runs) and 60 checks (job status, listings) per minute. When a budget is used up, the queue waits for the next minute and then carries on by itself. Nothing is lost.";
const PARALLEL_HELP: &str =
    "How many jobs run at the same time. More finishes a batch sooner but uses the budget of 10 sends a minute faster. 4 is a good balance.";
const RUNNING_HELP: &str = "Sent to Supermachine and being made. Cancelling a job Supermachine already accepted still costs its credits.";
const WAITING_HELP: &str = "Waiting for their turn, for the parallel-jobs limit or for the API budget. Nothing is charged before a job is sent. The arrows change the order.";
const FINISHED_HELP: &str = "Newest first. Clear finished removes them from this list; their pictures stay in the library.";

#[derive(Default)]
pub struct QueuePage {
    /// Groups (a batch, a grid) the user opened, per section.
    open_groups: HashSet<(Section, String)>,
    /// Library records of results, dropped when the library changes.
    results: Option<(u64, HashMap<ImageId, Option<LibraryImage>>)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Section {
    Running,
    Waiting,
    Finished,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Section::Running => "Running",
            Section::Waiting => "Waiting",
            Section::Finished => "Finished",
        }
    }

    fn help(self) -> &'static str {
        match self {
            Section::Running => RUNNING_HELP,
            Section::Waiting => WAITING_HELP,
            Section::Finished => FINISHED_HELP,
        }
    }

    fn holds(self, state: &JobState) -> bool {
        match self {
            Section::Running => state.is_active(),
            Section::Waiting => is_waiting(state),
            Section::Finished => state.is_finished(),
        }
    }
}

fn is_waiting(state: &JobState) -> bool {
    matches!(state, JobState::Queued | JobState::Held { .. })
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let jobs = app.session.jobs();
    Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| {
        header(app, ui, &t, &jobs);
        if jobs.is_empty() {
            let body = "Generations and tool runs appear here while they are made. They keep running while you work on other pages.";
            if widgets::empty_state(ui, Icon::Queue, "The queue is empty", body, Some("Go to Create")) {
                app.go(Page::Create);
            }
            return;
        }
        let order: Vec<JobId> = jobs.iter().map(|job| job.id).collect();
        egui::ScrollArea::vertical().id_salt("queue-jobs").auto_shrink([false, false]).show(ui, |ui| {
            for section in [Section::Running, Section::Waiting, Section::Finished] {
                let mut members: Vec<&Job> = jobs.iter().filter(|job| section.holds(&job.state)).collect();
                if members.is_empty() {
                    continue;
                }
                if section == Section::Finished {
                    members.sort_by_key(|job| std::cmp::Reverse((job.created_at, job.id.0)));
                }
                section_block(app, ui, &t, section, &members, &order);
            }
        });
    });
}

// --- Header --------------------------------------------------------------------------------------

fn header(app: &mut App, ui: &mut Ui, t: &Tokens, jobs: &[Job]) {
    let running = jobs.iter().filter(|job| job.state.is_active()).count();
    let waiting = jobs.iter().filter(|job| is_waiting(&job.state)).count();
    let finished = jobs.iter().filter(|job| job.state.is_finished()).count();
    let held = jobs.iter().filter(|job| matches!(job.state, JobState::Held { .. })).count();
    let pending: Estimate = jobs.iter().filter(|job| !job.state.is_finished()).map(|job| job.estimate.clone()).sum();
    ui.horizontal(|ui| {
        widgets::page_title(ui, "Queue");
        ui.add_space(t.space.section);
        let summary = if running + waiting == 0 {
            if finished == 0 { "Nothing running".to_owned() } else { format!("Nothing running · {finished} finished") }
        } else {
            format!("{running} running · {waiting} waiting · ≈ {} pending", pending.cost.describe())
        };
        widgets::muted(ui, summary);
    });
    ui.add_space(t.space.tight);
    ui.horizontal_wrapped(|ui| {
        if app.session.enabled(c::QUEUE_RESUME) {
            let response =
                widgets::icon_text_button(ui, Icon::Play, "Resume queue", Variant::Accent).on_hover_text("Sends the waiting and held jobs.");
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
        let clear = ui.add_enabled_ui(finished > 0, |ui| widgets::icon_text_button(ui, Icon::Trash, "Clear finished", Variant::Ghost)).inner;
        let help = "Removes finished, failed and cancelled jobs from this list. Their pictures stay in the library.";
        if clear.on_hover_text(help).on_disabled_hover_text("Nothing has finished yet.").clicked() {
            app.run(c::QUEUE_CLEAR, json!({}));
        }
        ui.add_space(t.space.section);
        budget_line(app, ui, t);
        ui.add_space(t.space.section);
        widgets::hud(ui, "Parallel jobs");
        widgets::info(ui, PARALLEL_HELP);
        let current = app.session.settings().generation.parallel_jobs;
        let options: Vec<(u32, String)> = (1..=MAX_PARALLEL).map(|count| (count, count.to_string())).collect();
        if let Some(count) = widgets::dropdown(ui, "queue-parallel", "Parallel jobs", &current, &options, PARALLEL_WIDTH) {
            app.run(c::SETTINGS_UPDATE, json!({"patch": {"generation": {"parallelJobs": count}}}));
        }
    });
    if app.session.queue_paused() || held > 0 {
        ui.add_space(t.space.stack);
        let text = if held > 0 {
            format!("{held} job(s) from the last session are on hold, so nothing is sent twice by surprise. Resume the queue to send them.")
        } else {
            "The queue is paused: new jobs wait until you resume it. Jobs already sent still finish.".to_owned()
        };
        notice(ui, t, Icon::Pause, &text);
    }
    ui.add_space(t.space.item);
}

/// The API budget: sends and checks left this minute.
fn budget_line(app: &App, ui: &mut Ui, t: &Tokens) {
    let rate = app.session.rate_status();
    widgets::hud(ui, "API budget");
    widgets::info(ui, BUDGET_HELP);
    if rate.writes.limit == 0 && rate.reads.limit == 0 {
        widgets::faint(ui, "known after the first request");
        return;
    }
    widgets::mono(
        ui,
        format!("sends {}/{} · checks {}/{} left this minute", rate.writes.remaining, rate.writes.limit, rate.reads.remaining, rate.reads.limit),
    );
    let now = now_millis();
    for (budget, name) in [(rate.writes, "Sends"), (rate.reads, "Checks")] {
        let wait = budget.reset_at * 1000 - now;
        if budget.limit > 0 && budget.remaining == 0 && wait > 0 {
            widgets::badge(ui, &format!("{name} used up · {} s", (wait + 999) / 1000), t.status.warn.fg)
                .on_hover_text("The queue waits for the next minute and then carries on by itself.");
        }
    }
}

/// A quiet warning strip with an icon.
fn notice(ui: &mut Ui, t: &Tokens, icon: Icon, text: &str) {
    let tone = &t.status.warn;
    Frame::new()
        .fill(tone.bg)
        .stroke(Stroke::new(t.hairline().width, tone.border))
        .inner_margin(Margin::symmetric(t.space.pad_control as i8, t.space.stack as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icons::show(ui, icon, t.size.icon_sm, tone.fg);
                ui.label(RichText::new(text).size(t.font.label).color(t.text.normal));
            });
        });
}

// --- Sections and groups -------------------------------------------------------------------------

enum Entry<'a> {
    Job(&'a Job),
    /// Jobs started together (a batch, a grid, a showcase), by group id.
    Group(String, Vec<&'a Job>),
}

/// The section's jobs, with jobs that share a group gathered where the first of them stands.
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

fn section_block(app: &mut App, ui: &mut Ui, t: &Tokens, section: Section, members: &[&Job], order: &[JobId]) {
    widgets::section(ui, &format!("{} · {}", section.title(), members.len()), Some(section.help()));
    let waiting: Vec<JobId> = if section == Section::Waiting { members.iter().map(|job| job.id).collect() } else { Vec::new() };
    for entry in entries(members) {
        match entry {
            Entry::Job(job) => job_row(app, ui, t, job, &waiting, order),
            Entry::Group(key, jobs) => group_block(app, ui, t, section, &key, &jobs, &waiting, order),
        }
        ui.add_space(t.space.tight);
    }
    ui.add_space(t.space.section);
}

/// What kind of group the jobs were started as.
fn group_kind(jobs: &[&Job]) -> &'static str {
    let Some(first) = jobs.first() else { return "Batch" };
    if first.group.as_deref().is_some_and(|group| group.starts_with("showcase")) {
        "Model showcase"
    } else if first.grid.is_some() {
        "Grid"
    } else {
        "Batch"
    }
}

/// "2 done · 1 failed" for a group's header.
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

#[allow(clippy::too_many_arguments)]
fn group_block(app: &mut App, ui: &mut Ui, t: &Tokens, section: Section, key: &str, jobs: &[&Job], waiting: &[JobId], order: &[JobId]) {
    let state_key = (section, key.to_owned());
    let open = app.queue.open_groups.contains(&state_key);
    let cost: Estimate = jobs.iter().map(|job| job.estimate.clone()).sum();
    let title = format!("{} · {} jobs · {}", group_kind(jobs), jobs.len(), cost.describe());
    let first_label = jobs.first().map(|job| job.label.clone()).unwrap_or_default();
    let (low, high) = (jobs.iter().map(|job| job.id.0).min().unwrap_or(0), jobs.iter().map(|job| job.id.0).max().unwrap_or(0));
    let name = format!("{title}: {first_label} (jobs {low}-{high})");

    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), t.size.control_md), Sense::click());
    let fill = if response.hovered() { t.state.hover } else { t.state.wash };
    ui.painter().rect(rect, CornerRadius::ZERO, fill, t.hairline(), egui::StrokeKind::Inside);
    let chevron = Rect::from_min_size(pos2(rect.left() + t.space.item, rect.center().y - t.size.icon_sm / 2.0), vec2(t.size.icon_sm, t.size.icon_sm));
    icons::paint(ui, chevron, if open { Icon::ChevronDown } else { Icon::ChevronRight }, t.size.icon_sm, t.text.muted);
    let text_left = chevron.right() + t.space.item;
    let counts = ui.painter().layout_no_wrap(state_counts(jobs), FontId::new(t.font.caption, FontFamily::Proportional), t.text.faint);
    let counts_left = rect.right() - t.space.pad_control - counts.size().x;
    let title_galley = ui.painter().layout_no_wrap(title.clone(), FontId::new(t.font.label, theme::semibold()), t.text.normal);
    let title_width = title_galley.size().x;
    ui.painter().galley(pos2(text_left, rect.center().y - title_galley.size().y / 2.0), title_galley, t.text.normal);
    let label_left = text_left + title_width + t.space.item;
    let label =
        widgets::elided(ui, &first_label, FontId::new(t.font.label, FontFamily::Proportional), t.text.muted, counts_left - label_left - t.space.item);
    ui.painter().galley(pos2(label_left, rect.center().y - label.size().y / 2.0), label, t.text.muted);
    ui.painter().galley(pos2(counts_left, rect.center().y - counts.size().y / 2.0), counts, t.text.faint);
    if response.has_focus() {
        ui.painter().rect_stroke(rect, CornerRadius::ZERO, Stroke::new(FOCUS_RING, t.line.focus), egui::StrokeKind::Inside);
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::DisclosureTriangle, true, open, &name));
    let hint = if open { "Click to fold the group" } else { "Click to show the jobs of this group" };
    if response.on_hover_text(hint).clicked() {
        if open {
            app.queue.open_groups.remove(&state_key);
        } else {
            app.queue.open_groups.insert(state_key);
        }
    }
    if open {
        ui.indent(("queue-group", section, key), |ui| {
            for job in jobs {
                ui.add_space(t.space.tight);
                job_row(app, ui, t, job, waiting, order);
            }
        });
    }
}

// --- One job -------------------------------------------------------------------------------------

fn state_color(t: &Tokens, state: &JobState) -> egui::Color32 {
    match state {
        JobState::Queued => t.text.muted,
        JobState::Held { .. } => t.status.warn.fg,
        JobState::Submitting | JobState::Running { .. } | JobState::Downloading { .. } => t.accent.text,
        JobState::Done { .. } => t.status.good.fg,
        JobState::Failed { .. } => t.status.bad.fg,
        JobState::Cancelled => t.text.faint,
    }
}

fn job_row(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job, waiting: &[JobId], order: &[JobId]) {
    let frame =
        Frame::new().fill(t.surface.panel).stroke(t.hairline()).inner_margin(Margin::symmetric(t.space.pad_control as i8, t.space.stack as i8));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(BADGE_COLUMN, t.size.control_md), Layout::left_to_right(Align::Center), |ui| {
                ui.set_min_width(BADGE_COLUMN);
                widgets::badge(ui, job.state.label(), state_color(t, &job.state));
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                actions(app, ui, t, job, waiting, order);
                ui.add_space(t.space.item);
                widgets::faint(ui, super::when(job.created_at));
                let estimate_help = job
                    .estimate
                    .note
                    .clone()
                    .unwrap_or_else(|| "Estimated from the model's price list. Supermachine charges when it accepts the job.".to_owned());
                widgets::mono(ui, job.estimate.describe()).on_hover_text(estimate_help);
                let width = ui.available_width();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    let galley = widgets::elided(ui, &job.label, FontId::new(t.font.body, FontFamily::Proportional), t.text.normal, width);
                    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
                    ui.painter().galley(rect.min, galley, t.text.normal);
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &job.label));
                    response.on_hover_text(&job.label);
                });
            });
        });
        details(app, ui, t, job);
    });
}

/// The second line of a row: the model, progress, the reason a job waits or failed, results.
fn details(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job) {
    let model = (!job.model_title.is_empty() && !job.label.starts_with(&job.model_title)).then(|| job.model_title.clone());
    let has_more = model.is_some() || !matches!(job.state, JobState::Queued | JobState::Cancelled);
    if !has_more {
        return;
    }
    ui.horizontal(|ui| {
        ui.add_space(BADGE_COLUMN + ui.spacing().item_spacing.x);
        ui.vertical(|ui| {
            if let Some(model) = model {
                widgets::faint(ui, model);
            }
            match &job.state {
                JobState::Submitting => {
                    ui.horizontal(|ui| {
                        widgets::progress(ui, None, PROGRESS_WIDTH);
                        widgets::faint(ui, "Sending to Supermachine…");
                    });
                }
                JobState::Running { since, .. } => {
                    ui.horizontal(|ui| {
                        widgets::progress(ui, None, PROGRESS_WIDTH);
                        widgets::faint(ui, format!("Accepted {}", super::when(*since)));
                    });
                }
                JobState::Downloading { .. } => {
                    ui.horizontal(|ui| {
                        widgets::progress(ui, None, PROGRESS_WIDTH);
                        widgets::faint(ui, "Downloading the results into the library…");
                    });
                }
                JobState::Held { reason } => {
                    ui.label(RichText::new(reason).size(t.font.label).color(t.status.warn.fg));
                }
                JobState::Failed { error } => {
                    ui.add(egui::Label::new(RichText::new(error).size(t.font.label).color(t.status.bad.fg)).selectable(true));
                }
                JobState::Done { images, text } => {
                    if let Some(text) = text {
                        ui.add(egui::Label::new(RichText::new(text).size(t.font.label).color(t.text.muted)).selectable(true));
                    }
                    thumbnails(app, ui, t, job, images);
                }
                JobState::Queued | JobState::Cancelled => {}
            }
        });
    });
}

fn thumbnails(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job, images: &[ImageId]) {
    if images.is_empty() {
        return;
    }
    let mut shown = 0;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = t.space.inline;
        for (index, id) in images.iter().take(MAX_THUMBS).enumerate() {
            let Some(image) = result(app, *id) else { continue };
            shown += 1;
            let response = super::image_tile(app, ui, &image, THUMB, false);
            let name = format!("Open result {} of job {} in the Library: {}", index + 1, job.id, image.display_name());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
            if response.clicked() {
                app.focus_image(*id);
                app.go(Page::Library);
            }
        }
        if images.len() > MAX_THUMBS {
            widgets::faint(ui, format!("+{} more", images.len() - MAX_THUMBS));
        }
    });
    if shown == 0 {
        widgets::faint(ui, "The results are no longer in the library.");
    }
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

/// The row's buttons, right to left.
fn actions(app: &mut App, ui: &mut Ui, t: &Tokens, job: &Job, waiting: &[JobId], order: &[JobId]) {
    let target = format!("job {}: {}", job.id, job.label);
    match &job.state {
        JobState::Done { images, .. } => {
            if let Some(first) = images.first().copied() {
                let response = named_button(ui, Some(Icon::Library), "Show results", &format!("Show results of {target}"), Variant::Secondary);
                if response.on_hover_text("Opens the first picture in the Library.").clicked() {
                    app.focus_image(first);
                    app.go(Page::Library);
                }
            }
        }
        JobState::Failed { .. } | JobState::Cancelled => {
            let response = named_button(ui, Some(Icon::Refresh), "Retry", &format!("Retry {target}"), Variant::Secondary);
            if response.on_hover_text(format!("Queues it again ({}).", job.estimate.describe())).clicked() {
                app.run(c::QUEUE_RETRY, json!({"id": job.id.0}));
            }
        }
        state => {
            let note = match state {
                JobState::Running { .. } | JobState::Downloading { .. } => {
                    "Stops waiting for it. Supermachine already accepted this job, so it still costs its credits."
                }
                JobState::Submitting => "Stops it. If Supermachine accepts it at this moment, it still costs its credits.",
                _ => "Takes it out of the queue before it is sent. Nothing is charged.",
            };
            let response = named_button(ui, Some(Icon::Close), "Cancel", &format!("Cancel {target}"), Variant::Ghost);
            if response.on_hover_text(note).clicked() {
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
