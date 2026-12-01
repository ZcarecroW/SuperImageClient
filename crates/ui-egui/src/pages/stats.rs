//! The Usage page: what was spent (credits and gems) per day, model and kind, what is left, and
//! how close the budget limits are.

use std::collections::HashMap;

use chrono::{Days, NaiveDate};
use egui::{Align2, CornerRadius, FontFamily, FontId, Frame, Margin, Rect, RichText, Sense, Ui, pos2, vec2};
use serde_json::{Value, json};
use superimage_core::cost::amount;
use superimage_core::library::{UsageReport, UsageRow};
use superimage_core::{Cost, ToolKind};
use superimage_engine::commands as c;

use crate::app::{App, Page};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// The ranges offered, in days.
const RANGES: [u32; 4] = [7, 30, 90, 365];
/// The range shown first.
const DEFAULT_RANGE: u32 = 30;
/// Ranges longer than this are drawn per week instead of per day.
const WEEKLY_ABOVE: u32 = 90;
/// Height of the credits band of the chart.
const CREDIT_BAND: f32 = 150.0;
/// Height of the gems band of the chart.
const GEM_BAND: f32 = 64.0;
/// Room left of the bars for the value labels.
const AXIS_GUTTER: f32 = 44.0;
/// Room above a band for its title.
const BAND_TITLE: f32 = 18.0;
/// Room under the bars for the date labels.
const DATE_ROW: f32 = 18.0;
/// Gap between the two bands.
const BAND_GAP: f32 = 12.0;
/// Gap between neighbouring bars.
const BAR_GAP: f32 = 2.0;
/// Rounding of a bar's top corners.
const BAR_RADIUS: f32 = 4.0;
/// Narrowest a stat tile may get before the row wraps.
const TILE_MIN: f32 = 190.0;
/// Narrowest a usage table may get before the two stack.
const TABLE_MIN: f32 = 340.0;
/// Width of a budget meter.
const METER_WIDTH: f32 = 200.0;
/// Which of the data palette's colours the gem series uses (the first is close to the accent,
/// which the credit series uses).
const GEM_SERIES: usize = 1;

const CLAUDE_HELP: &str = "What the Claude features cost this session, in US dollars, as the Claude Code CLI reports it. It is paid through your Claude subscription or plan, not with Supermachine credits.";
const BUDGET_HELP: &str = "The limits stop the queue before it spends more than you allow. Today counts from midnight, the session from when the app started. Change them in Settings → Costs.";

#[derive(Default)]
pub struct StatsPage {
    /// The chosen range, in days (`None`: the default).
    days: Option<u32>,
    /// The last answer of `stats.usage`, by (days, library revision, session spending).
    cache: Option<(CacheKey, Result<UsageReport, String>)>,
    /// The chart's numbers are shown as a table.
    table: bool,
}

type CacheKey = (u32, u64, u64, u64);

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let days = app.stats.days.unwrap_or(DEFAULT_RANGE);
    let report = report(app, days);
    Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("usage").auto_shrink([false, false]).show(ui, |ui| {
            header(app, ui, &t, days);
            match report {
                Ok(report) => body(app, ui, &t, &report, days),
                Err(error) => {
                    ui.add_space(t.space.section);
                    ui.label(RichText::new(format!("Couldn't read the statistics: {error}")).color(t.status.bad.fg));
                }
            }
            ui.add_space(t.space.section);
        });
    });
}

/// `stats.usage` for the range, asked again only when something could have changed.
fn report(app: &mut App, days: u32) -> Result<UsageReport, String> {
    let session = app.session.spent().session;
    let key = (days, app.session.library_revision(), session.credits.to_bits(), session.gems.to_bits());
    if app.stats.cache.as_ref().is_none_or(|(seen, _)| *seen != key) {
        let answer = app.session.execute(c::STATS_USAGE, &json!({"days": days})).map_err(|error| error.to_string());
        let report = answer.and_then(|answer| {
            serde_json::from_value::<UsageReport>(answer.get("report").cloned().unwrap_or(Value::Null)).map_err(|error| error.to_string())
        });
        app.stats.cache = Some((key, report));
    }
    app.stats.cache.as_ref().map_or_else(|| Err("not loaded".to_owned()), |(_, report)| report.clone())
}

fn header(app: &mut App, ui: &mut Ui, t: &Tokens, days: u32) {
    ui.horizontal(|ui| {
        widgets::page_title(ui, "Usage");
        ui.add_space(t.space.section);
        widgets::hud(ui, "Range");
        for range in RANGES {
            if widgets::chip(ui, &format!("{range} days"), range == days).clicked() {
                app.stats.days = Some(range);
            }
        }
        widgets::info(ui, "Spending is recorded when Supermachine accepts a job, on this computer, for every account you use here.");
    });
}

fn body(app: &mut App, ui: &mut Ui, t: &Tokens, report: &UsageReport, days: u32) {
    let range = format!("last {days} days");
    widgets::section(ui, &format!("The {range}"), None);
    let total = &report.total;
    let per_day = total.credits / f64::from(days.max(1));
    tiles(
        ui,
        t,
        &[
            Tile {
                title: "Credits spent",
                value: amount(total.credits),
                detail: format!("about {} credits a day", amount(per_day)),
                help: None,
                range: Some(&range),
            },
            Tile { title: "Gems spent", value: amount(total.gems), detail: "premium and video models".into(), help: None, range: Some(&range) },
            Tile { title: "Images", value: total.images.to_string(), detail: "results received".into(), help: None, range: Some(&range) },
            Tile { title: "Jobs", value: total.jobs.to_string(), detail: "sent to Supermachine".into(), help: None, range: Some(&range) },
        ],
    );
    ui.add_space(t.space.section);
    widgets::section(ui, "Now", None);
    let spent = app.session.spent();
    let (balance, balance_detail) = match app.session.account() {
        Some(account) => (format!("{} credits", amount(account.credits)), format!("{} gems · {} plan", amount(account.gems), account.plan)),
        None if !app.session.has_key() => ("—".to_owned(), "add an API key in Settings → Accounts".to_owned()),
        None => ("—".to_owned(), app.session.account_error().map_or_else(|| "loading…".to_owned(), str::to_owned)),
    };
    let claude = app.session.claude().cost_usd;
    let claude_text = if claude > 0.0 && claude < 0.01 { "< $0.01".to_owned() } else { format!("${claude:.2}") };
    tiles(
        ui,
        t,
        &[
            Tile { title: "Today", value: spent_text(spent.today), detail: "this account, since midnight".into(), help: None, range: None },
            Tile { title: "This session", value: spent_text(spent.session), detail: "since the app started".into(), help: None, range: None },
            Tile { title: "Balance", value: balance, detail: balance_detail, help: None, range: None },
            Tile {
                title: "Claude this session",
                value: claude_text,
                detail: "as the Claude Code CLI reports it".into(),
                help: Some(CLAUDE_HELP),
                range: None,
            },
        ],
    );

    let weekly = days > WEEKLY_ABOVE;
    let buckets = buckets(report, days);
    ui.add_space(t.space.section);
    let per = if weekly { "week" } else { "day" };
    widgets::section(
        ui,
        &format!("Spending per {per}"),
        Some("Hover a bar for its numbers. Credits and gems have their own scales, so each has its own band."),
    );
    if total.jobs == 0 {
        widgets::faint(ui, format!("Nothing was spent in the {range}."));
    } else {
        chart(ui, t, &buckets, per, &range);
        let label = if app.stats.table { "Hide the numbers" } else { "Show the numbers as a table" };
        if widgets::button(ui, label, Variant::Ghost).clicked() {
            app.stats.table = !app.stats.table;
        }
        if app.stats.table {
            bucket_table(ui, t, &buckets, weekly);
        }
    }

    ui.add_space(t.space.section);
    let wide = ui.available_width() >= 2.0 * TABLE_MIN + t.space.section;
    if wide {
        ui.columns(2, |columns| {
            if let [left, right] = columns {
                widgets::section(left, "By model", None);
                usage_table(left, t, "usage-by-model", "Model", &report.by_model, &|key: &str| key.to_owned());
                widgets::section(right, "By kind", None);
                usage_table(right, t, "usage-by-kind", "Kind", &report.by_kind, &kind_name);
            }
        });
    } else {
        widgets::section(ui, "By model", None);
        usage_table(ui, t, "usage-by-model", "Model", &report.by_model, &|key: &str| key.to_owned());
        ui.add_space(t.space.item);
        widgets::section(ui, "By kind", None);
        usage_table(ui, t, "usage-by-kind", "Kind", &report.by_kind, &kind_name);
    }

    ui.add_space(t.space.section);
    budget(app, ui, t);
}

fn spent_text(cost: Cost) -> String {
    if cost.is_zero() { "0 credits".to_owned() } else { cost.describe() }
}

/// The readable name of a spending kind.
fn kind_name(key: &str) -> String {
    match key {
        "generate" => "Images".to_owned(),
        "gem" => "Premium images".to_owned(),
        "video" => "Videos".to_owned(),
        other => serde_json::from_value::<ToolKind>(Value::from(other)).map_or_else(|_| other.to_owned(), |tool| tool.label().to_owned()),
    }
}

// --- Tiles ---------------------------------------------------------------------------------------

struct Tile<'a> {
    title: &'static str,
    value: String,
    detail: String,
    help: Option<&'static str>,
    /// The range the number covers, for the accessible name.
    range: Option<&'a str>,
}

/// A row of big numbers that wraps on narrow windows.
fn tiles(ui: &mut Ui, t: &Tokens, tiles: &[Tile<'_>]) {
    let gap = t.space.item;
    let available = ui.available_width();
    let columns = (((available + gap) / (TILE_MIN + gap)).floor() as usize).clamp(1, tiles.len().max(1));
    let width = (available - gap * (columns as f32 - 1.0)) / columns as f32;
    for row in tiles.chunks(columns) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for tile in row {
                tile_frame(ui, t, tile, width);
            }
        });
        ui.add_space(gap);
    }
}

fn tile_frame(ui: &mut Ui, t: &Tokens, tile: &Tile<'_>, width: f32) {
    let pad = t.space.pad_control;
    let frame = Frame::new().fill(t.surface.panel).stroke(t.hairline()).inner_margin(Margin::same(pad as i8));
    let response = frame
        .show(ui, |ui| {
            let inner = width - 2.0 * pad - 2.0 * t.hairline().width;
            ui.set_width(inner);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = t.space.tight;
                ui.horizontal(|ui| {
                    widgets::hud(ui, tile.title);
                    if let Some(help) = tile.help {
                        widgets::info(ui, help);
                    }
                });
                ui.label(RichText::new(&tile.value).family(theme::display()).size(t.font.display).color(t.text.normal));
                ui.add(egui::Label::new(RichText::new(&tile.detail).size(t.font.caption).color(t.text.faint)).truncate());
            });
        })
        .response;
    let name = match tile.range {
        Some(range) => format!("{} ({range}): {}", tile.title, tile.value),
        None => format!("{}: {}", tile.title, tile.value),
    };
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
}

// --- Chart ---------------------------------------------------------------------------------------

/// One bar: a day, or a week on long ranges.
#[derive(Clone, Debug, PartialEq)]
struct Bucket {
    start: NaiveDate,
    end: NaiveDate,
    credits: f64,
    gems: f64,
    images: u64,
    jobs: u64,
}

impl Bucket {
    fn name(&self) -> String {
        if self.start == self.end {
            self.start.format("%a %b %-d").to_string()
        } else {
            format!("{} – {}", self.start.format("%b %-d"), self.end.format("%b %-d"))
        }
    }
}

/// Every day (or week) of the range, including the ones without spending, oldest first.
fn buckets(report: &UsageReport, days: u32) -> Vec<Bucket> {
    let today = chrono::Local::now().date_naive();
    let by_day: HashMap<&str, &UsageRow> = report.by_day.iter().map(|row| (row.key.as_str(), row)).collect();
    let step = if days > WEEKLY_ABOVE { 7 } else { 1 };
    let Some(first) = today.checked_sub_days(Days::new(u64::from(days.max(1)) - 1)) else { return Vec::new() };
    let mut buckets = Vec::new();
    let mut start = first;
    while start <= today {
        let end = start.checked_add_days(Days::new(step - 1)).map_or(today, |end| end.min(today));
        let mut bucket = Bucket { start, end, credits: 0.0, gems: 0.0, images: 0, jobs: 0 };
        let mut day = start;
        while day <= end {
            if let Some(row) = by_day.get(day.format("%Y-%m-%d").to_string().as_str()) {
                bucket.credits += row.credits;
                bucket.gems += row.gems;
                bucket.images += row.images;
                bucket.jobs += row.jobs;
            }
            let Some(next) = day.succ_opt() else { break };
            day = next;
        }
        buckets.push(bucket);
        let Some(next) = end.succ_opt() else { break };
        start = next;
    }
    buckets
}

/// Bars of credits (and, below with its own scale, gems) per bucket, with a tooltip per bar.
fn chart(ui: &mut Ui, t: &Tokens, buckets: &[Bucket], per: &str, range: &str) {
    if buckets.is_empty() {
        return;
    }
    let any_gems = buckets.iter().any(|bucket| bucket.gems > 0.0);
    let height = BAND_TITLE + CREDIT_BAND + DATE_ROW + if any_gems { BAND_GAP + BAND_TITLE + GEM_BAND } else { 0.0 };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    let plot_left = rect.left() + AXIS_GUTTER;
    let slot = (rect.right() - plot_left) / buckets.len() as f32;
    let hovered = response
        .hover_pos()
        .filter(|pointer| pointer.x >= plot_left)
        .map(|pointer| ((pointer.x - plot_left) / slot).floor() as usize)
        .filter(|index| *index < buckets.len());
    let hud = FontId::new(t.font.hud, theme::hud());

    let credit_top = rect.top() + BAND_TITLE;
    let credit_band = Rect::from_min_max(pos2(plot_left, credit_top), pos2(rect.right(), credit_top + CREDIT_BAND));
    let gem_top = credit_band.bottom() + DATE_ROW + BAND_GAP + BAND_TITLE;
    let gem_band = Rect::from_min_max(pos2(plot_left, gem_top), pos2(rect.right(), gem_top + GEM_BAND));
    if let Some(index) = hovered {
        let x = plot_left + slot * index as f32;
        let bottom = if any_gems { gem_band.bottom() } else { credit_band.bottom() };
        painter.rect_filled(Rect::from_min_max(pos2(x, credit_band.top()), pos2(x + slot, bottom)), CornerRadius::ZERO, t.state.hover);
    }
    let credits: Vec<f64> = buckets.iter().map(|bucket| bucket.credits).collect();
    band(&painter, t, credit_band, &credits, slot, t.accent.solid, "Credits");
    if any_gems {
        let gems: Vec<f64> = buckets.iter().map(|bucket| bucket.gems).collect();
        band(&painter, t, gem_band, &gems, slot, theme::DATA_SERIES[GEM_SERIES], "Gems");
    }
    // Dates under the credit bars: the first, the middle and the last bucket.
    let last = buckets.len() - 1;
    let mut marks = vec![(0, Align2::LEFT_TOP), (last, Align2::RIGHT_TOP)];
    if last >= 4 {
        marks.push((last / 2, Align2::CENTER_TOP));
    }
    for (index, align) in marks {
        let Some(bucket) = buckets.get(index) else { continue };
        let x = match align {
            Align2::LEFT_TOP => plot_left + slot * index as f32,
            Align2::RIGHT_TOP => plot_left + slot * (index + 1) as f32,
            _ => plot_left + slot * (index as f32 + 0.5),
        };
        painter.text(pos2(x, credit_band.bottom() + t.space.tight), align, bucket.start.format("%b %-d").to_string(), hud.clone(), t.text.faint);
    }
    if !any_gems {
        painter.text(pos2(rect.right(), rect.top()), Align2::RIGHT_TOP, "No gems spent", hud.clone(), t.text.faint);
    }

    let total: f64 = credits.iter().sum();
    let busiest = buckets.iter().max_by(|a, b| a.credits.total_cmp(&b.credits));
    let mut summary = format!("Bar chart of credits per {per}, {range}: {} credits in all", amount(total));
    if let Some(busiest) = busiest.filter(|bucket| bucket.credits > 0.0) {
        summary.push_str(&format!(", most on {} ({} credits)", busiest.name(), amount(busiest.credits)));
    }
    let gems: f64 = buckets.iter().map(|bucket| bucket.gems).sum();
    summary.push_str(&if gems > 0.0 { format!(". Gems: {} in all.", amount(gems)) } else { ". No gems spent.".to_owned() });
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &summary));
    if let Some(bucket) = hovered.and_then(|index| buckets.get(index)) {
        response.on_hover_ui_at_pointer(|ui| {
            ui.label(RichText::new(bucket.name()).family(theme::semibold()).size(t.font.label));
            for line in [
                format!("{} credits", amount(bucket.credits)),
                format!("{} gems", amount(bucket.gems)),
                format!("{} image(s) · {} job(s)", bucket.images, bucket.jobs),
            ] {
                ui.label(RichText::new(line).family(FontFamily::Monospace).size(t.font.mono).color(t.text.muted));
            }
        });
    }
}

/// One series: a title above, the largest value and 0 on the left, bars from the baseline.
fn band(painter: &egui::Painter, t: &Tokens, area: Rect, values: &[f64], slot: f32, color: egui::Color32, title: &str) {
    let hud = FontId::new(t.font.hud, theme::hud());
    painter.text(pos2(area.left() - AXIS_GUTTER, area.top() - BAND_TITLE), Align2::LEFT_TOP, title.to_uppercase(), hud.clone(), t.text.muted);
    let max = values.iter().copied().fold(0.0, f64::max);
    let line = t.hairline();
    painter.hline(area.x_range(), area.bottom() - line.width / 2.0, line);
    painter.hline(area.x_range(), area.top() + line.width / 2.0, egui::Stroke::new(line.width, t.state.wash));
    let label_x = area.left() - t.space.item;
    painter.text(pos2(label_x, area.top()), Align2::RIGHT_TOP, amount(max), hud.clone(), t.text.faint);
    painter.text(pos2(label_x, area.bottom()), Align2::RIGHT_BOTTOM, "0", hud, t.text.faint);
    if max <= 0.0 {
        return;
    }
    let width = (slot - BAR_GAP).max(1.0);
    for (index, value) in values.iter().enumerate() {
        if *value <= 0.0 {
            continue;
        }
        let height = ((value / max) as f32 * area.height()).max(1.0);
        let left = area.left() + slot * index as f32 + (slot - width) / 2.0;
        let bar = Rect::from_min_max(pos2(left, area.bottom() - height), pos2(left + width, area.bottom()));
        let radius = BAR_RADIUS.min(width / 2.0).min(height) as u8;
        painter.rect_filled(bar, CornerRadius { nw: radius, ne: radius, sw: 0, se: 0 }, color);
    }
}

/// The chart's numbers, for reading them exactly (and for screen readers).
fn bucket_table(ui: &mut Ui, t: &Tokens, buckets: &[Bucket], weekly: bool) {
    let active: Vec<&Bucket> = buckets.iter().rev().filter(|bucket| bucket.jobs > 0).collect();
    if active.is_empty() {
        widgets::faint(ui, "Nothing was spent in this range.");
        return;
    }
    egui::Grid::new("usage-per-day").num_columns(5).spacing(vec2(t.space.section, t.space.stack)).min_row_height(t.size.control_sm).show(ui, |ui| {
        for heading in [if weekly { "Week" } else { "Day" }, "Credits", "Gems", "Images", "Jobs"] {
            widgets::hud(ui, heading);
        }
        ui.end_row();
        for bucket in active {
            ui.label(RichText::new(bucket.name()).size(t.font.label));
            widgets::mono(ui, amount(bucket.credits));
            widgets::mono(ui, amount(bucket.gems));
            widgets::mono(ui, bucket.images.to_string());
            widgets::mono(ui, bucket.jobs.to_string());
            ui.end_row();
        }
    });
}

// --- Tables --------------------------------------------------------------------------------------

fn usage_table(ui: &mut Ui, t: &Tokens, id: &str, first: &str, rows: &[UsageRow], name: &dyn Fn(&str) -> String) {
    if rows.is_empty() {
        widgets::faint(ui, "Nothing spent in this range.");
        return;
    }
    egui::Grid::new(id).num_columns(5).spacing(vec2(t.space.section, t.space.stack)).min_row_height(t.size.control_sm).show(ui, |ui| {
        for heading in [first, "Credits", "Gems", "Images", "Jobs"] {
            widgets::hud(ui, heading);
        }
        ui.end_row();
        for row in rows {
            ui.label(RichText::new(name(&row.key)).size(t.font.label));
            widgets::mono(ui, amount(row.credits));
            widgets::mono(ui, amount(row.gems));
            widgets::mono(ui, row.images.to_string());
            widgets::mono(ui, row.jobs.to_string());
            ui.end_row();
        }
    });
}

// --- Budget --------------------------------------------------------------------------------------

fn budget(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let budget = app.session.settings().budget.clone();
    let spent = app.session.spent();
    widgets::section(ui, "Budget", Some(BUDGET_HELP));
    let limits = [
        ("Credits today", spent.today.credits, budget.daily_credits, "credits"),
        ("Gems today", spent.today.gems, budget.daily_gems, "gems"),
        ("Credits this session", spent.session.credits, budget.session_credits, "credits"),
        ("Gems this session", spent.session.gems, budget.session_gems, "gems"),
    ];
    egui::Grid::new("usage-budget").num_columns(3).spacing(vec2(t.space.section, t.space.stack)).min_row_height(t.size.control_sm).show(ui, |ui| {
        for (label, used, limit, unit) in limits {
            ui.label(RichText::new(label).size(t.font.label).color(t.text.muted));
            match limit {
                Some(limit) => {
                    let fraction = if limit > 0.0 { (used / limit) as f32 } else { 1.0 };
                    widgets::progress(ui, Some(fraction), METER_WIDTH);
                    ui.horizontal(|ui| {
                        widgets::mono(ui, format!("{} of {} {unit} used", amount(used), amount(limit)));
                        if used + 1e-9 >= limit {
                            widgets::badge(ui, "Reached", t.status.bad.fg)
                                .on_hover_text("The queue holds new jobs of this kind until the limit is raised or the day (or session) is over.");
                        }
                    });
                }
                None => {
                    widgets::faint(ui, "No limit");
                    widgets::mono(ui, format!("{} {unit} used", amount(used)));
                }
            }
            ui.end_row();
        }
    });
    ui.add_space(t.space.stack);
    let ask = match (budget.confirm_above_credits > 0.0, budget.confirm_above_gems > 0.0) {
        (true, true) => format!(
            "Asks before anything that costs more than {} credits or {} gems at once.",
            amount(budget.confirm_above_credits),
            amount(budget.confirm_above_gems)
        ),
        (true, false) => format!("Asks before anything that costs more than {} credits at once.", amount(budget.confirm_above_credits)),
        (false, true) => format!("Asks before anything that costs more than {} gems at once.", amount(budget.confirm_above_gems)),
        (false, false) => "Never asks before spending.".to_owned(),
    };
    widgets::muted(ui, ask);
    ui.add_space(t.space.tight);
    if ui.link(RichText::new("Change limits").size(t.font.label).color(t.accent.text)).on_hover_text("Settings → Costs").clicked() {
        app.go(Page::Settings);
    }
}
