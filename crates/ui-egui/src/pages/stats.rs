//! The Usage page: a dashboard of what was spent (credits and gems), on which models, how close
//! the budget limits are, and what Claude cost this session.
//!
//! - Four stat cards (credits, images, today, balance) with tabular figures and a faint glow.
//! - Budget (a ring for the main limit, meters for the others, the reset and a projection),
//!   this month (cumulative spending with a dashed projection to the month's end) and the share
//!   of spending (a donut by model or kind).
//! - Spending per day (per week on a year), stacked by model, with legend chips.
//! - Top models (credits, images or cost per image) and Claude's costs by feature.
//!
//! Cards sit side by side while each keeps [`CARD_MIN`] points and stack otherwise, so the page
//! scrolls at the minimum window and no chart overflows its card. The plots are egui_plot 0.39
//! dashboard charts (no pan, no zoom; see the egui-plot skill, `references/dashboard.md`); the
//! ring and the donut are painted. Plots are invisible to screen readers, so each chart names
//! itself with a one-sentence summary and has a "Show the numbers" table twin.
//!
//! The numbers come from `stats.usage` (asked again only when the range, the library, the
//! session's spending or the day changes) and from the session (balance, budget, Claude).

use std::collections::{BTreeSet, HashMap};
use std::f32::consts::{FRAC_PI_2, TAU};
use std::ops::RangeInclusive;
use std::sync::Arc;

use chrono::{Datelike, Days, Local, Months, NaiveDate, NaiveTime, Timelike};
use egui::epaint::{BandPoint, BandShape, PathShape, PathStroke, RectShape};
use egui::{
    Align, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, Mesh, PopupAnchor, Pos2, Rect, Response, RichText, Sense, Shape,
    Stroke, StrokeKind, Ui, UiBuilder, WidgetInfo, pos2, vec2,
};
use egui_plot::{
    Axis, AxisHints, GridInput, GridMark, HLine, HoverPosition, Line, LineStyle, Plot, PlotBounds, PlotGeometry, PlotItem, PlotItemBase, PlotPoint,
    PlotPoints, PlotTransform, Points, Span, Text,
};
use serde_json::{Value, json};
use superimage_core::ToolKind;
use superimage_core::library::{UsageReport, UsageRow};
use superimage_engine::FeatureSpend;
use superimage_engine::commands as c;

use crate::app::{App, Page};
use crate::fx::depth::{cached_texture, radial_glow_image};
use crate::fx::foundations::{OklabStops, fade, mix_oklab, recolor, tessellator};
use crate::fx::gradients::{LinearGradient, conic_border, linear_gradient_mesh};
use crate::fx::typography::paint_tabular;
use crate::icons::Icon;
use crate::pages::settings::Section;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

// --- Constants -----------------------------------------------------------------------------------

/// The ranges offered, in days.
const RANGES: [u32; 4] = [7, 30, 90, 365];
/// The range shown first.
const DEFAULT_RANGE: u32 = 30;
/// Ranges longer than this are drawn per week instead of per day.
const WEEKLY_ABOVE: u32 = 90;
/// How the library groups spending without a model (tools, for example).
const NO_MODEL: &str = "(no model)";
/// Colours in the data palette. Past the last but one, models share the last ("Other models").
const MAX_SERIES: usize = theme::DATA_SERIES.len();

/// Warning tints: amber from 75 %, orange from 90 %, red from 100 % of a limit.
const WARN: f64 = 0.75;
const ALERT: f64 = 0.9;
const OVER: f64 = 1.0;
/// A day's projection waits until this share of the day is over (two hours).
const DAY_PROJECTION_AFTER: f64 = 2.0 / 24.0;
/// A month's projection waits for this many days of the month (without a recent pace).
const MONTH_PROJECTION_AFTER: f64 = 1.0;
/// From this many days on, a month is projected at its own pace, before at the recent one.
const MONTH_OWN_PACE_AFTER: f64 = 7.0;
/// The days the recent pace is taken from.
const RECENT_DAYS: u32 = 30;

/// Narrowest a stat card gets before the row breaks into two.
const STAT_MIN: f32 = 168.0;
/// Narrowest a chart card gets beside another before the cards stack.
const CARD_MIN: f32 = 340.0;
/// From this content width, three cards share a row.
const WIDE: f32 = 1240.0;
/// The big number of a stat card, relative to the display size.
const STAT_SCALE: f32 = 1.3;
/// Room around a pill's text: horizontal, vertical.
const PILL_PAD: egui::Vec2 = vec2(10.0, 4.0);
/// How strong a pill's fill is, relative to its text colour.
const PILL_FILL: f32 = 0.14;
/// Height of a sparkline.
const SPARK_HEIGHT: f32 = 30.0;
/// Width of a sparkline's line and the radius of its end point.
const SPARK_LINE: f32 = 1.5;
const SPARK_DOT: f32 = 2.5;
/// Opacity of the area under a sparkline, dark and light.
const SPARK_AREA: [f32; 2] = [0.34, 0.2];
/// Height of a thin meter.
const METER_HEIGHT: f32 = 4.0;
/// A legend swatch and the rounding of its corners.
const SWATCH: f32 = 10.0;
const SWATCH_RADIUS: u8 = 2;
/// Width of a keyboard focus ring and its distance from the control.
const FOCUS_RING: f32 = 2.0;
/// The stat cards' corner glow: its centre left of the top right corner (a share of the card's
/// width) and its size (shares of the card's width and height).
const GLOW_CENTER: f32 = 0.2;
const GLOW_SIZE: (f32, f32) = (1.5, 2.2);
/// The sheen at the top of a stat card fades out at this share of its height.
const SHEEN_END: f32 = 0.4;
/// How bright the rim on the lit corner is, and where the light comes from (degrees).
const RIM_BRIGHT: f32 = 0.6;
const RIM_LIGHT: f32 = 315.0;

/// The budget ring: its size, the thickness of its band and of the 75 / 90 % notches, the glow
/// under the arc (width as a multiple of the band, opacity).
const RING: f32 = 128.0;
const RING_BAND: f32 = 12.0;
const RING_NOTCH: f32 = 2.0;
const RING_GLOW: (f32, f32) = (2.0, 0.14);
/// Dashes of the empty ring.
const RING_DASHES: usize = 36;
/// Room the budget text needs beside the ring.
const BUDGET_TEXT_MIN: f32 = 210.0;

/// The donut: its size and the thickness of its ring, as a share of the size.
const DONUT: f32 = 148.0;
const DONUT_BAND: f32 = 0.16;
/// The gap between slices, in points along the ring, and how much a hovered slice grows.
const DONUT_GAP: f32 = 1.5;
const DONUT_GROW: f32 = 3.0;
/// Room the donut's legend needs beside it.
const LEGEND_MIN: f32 = 150.0;

/// Heights of the per-day and the month chart.
const PER_DAY_HEIGHT: f32 = 220.0;
const MONTH_HEIGHT: f32 = 176.0;
/// One row of a horizontal bar chart, and the space added under the rows.
const BAR_ROW: f32 = 28.0;
const BAR_PAD: f32 = 8.0;
/// Rows a horizontal bar chart shows at most (the table lists everything).
const BAR_ROWS: usize = 8;
/// Thickness of a horizontal bar as a share of its row; width of a day's bar as a share of the day.
const BAR_THICKNESS: f64 = 0.62;
const BAR_SHARE: f64 = 0.72;
/// Rounding of a bar's free end, and the gap between stacked segments.
const BAR_RADIUS: f32 = 4.0;
const STACK_GAP: f32 = 1.0;
/// Room left of the value axis.
const Y_GUTTER: f32 = 44.0;
/// Room for the names left of horizontal bars: least, most, and padding.
const NAME_GUTTER: (f32, f32, f32) = (64.0, 150.0, 12.0);
/// Room between a bar's end and its number.
const VALUE_GAP: f32 = 6.0;
/// Least room between two date labels; on a year (weekly bars), months are labelled.
const DATE_LABEL_GAP: f64 = 64.0;
const DATE_LABEL_GAP_YEAR: f64 = 120.0;
/// Space above the highest bar, as a share of the scale's top.
const HEADROOM: f64 = 1.04;
/// Room above the month's highest value (spent, projection or limit) before the scale is chosen.
const MONTH_ROOM: f64 = 1.08;
/// The month chart's line, its "today" dot and the card-coloured halo under it, the projection's
/// line, dash and end point, and the limit line and its dash.
const LINE_WIDTH: f32 = 2.0;
const TODAY_DOT: f32 = 3.5;
const TODAY_HALO: f32 = 6.0;
const PROJECTION_WIDTH: f32 = 1.5;
const PROJECTION_DASH: f32 = 5.0;
const PROJECTION_DOT: f32 = 3.0;
const LIMIT_WIDTH: f32 = 1.25;
const LIMIT_DASH: f32 = 6.0;
/// How far the limit's label sits above its line, as a share of the scale's top.
const LIMIT_LABEL_LIFT: f64 = 0.012;
/// Washes of the 75-90 %, 90-100 % and over-100 % zones, relative to their tint.
const ZONE_WASH: [f32; 3] = [0.08, 0.16, 0.1];
/// Opacity of the area under the month's line, dark and light.
const MONTH_AREA: [f32; 2] = [0.32, 0.2];
/// Width of the zero line and the grid's hairlines.
const HAIRLINE: f32 = 1.0;
/// Distance of a tooltip from the pointer.
const TOOLTIP_GAP: f32 = 12.0;
/// Widest a legend chip's label gets before it is cut.
const CHIP_LABEL_MAX: f32 = 160.0;
/// Room a legend chip adds around its label (swatch included).
const CHIP_ROOM: f32 = 30.0;
/// Space between the columns of a numbers table.
const TABLE_GAP: f32 = 18.0;

const RANGE_HELP: &str =
    "Spending is recorded on this computer when Supermachine accepts a job, for every account you use here. Days are local days.";
const CREDITS_HELP: &str = "Credits spent in the range. The percentage compares with the same number of days before it.";
const IMAGES_HELP: &str = "Results received in the range, and what one cost on average.";
const TODAY_HELP: &str = "What this account spent since midnight. The daily limit in Settings → Costs counts the same.";
const BALANCE_HELP: &str = "What Supermachine reports for this account, updated after each job.";
const BUDGET_HELP: &str = "The limits in Settings → Costs stop paid work before it spends more than you allow. The month counts from its start day, today from midnight, the session from when the app started. The tint turns amber at 75 %, orange at 90 % and red at 100 %.";
const MONTH_HELP: &str = "Credits spent since the month began. The dashed line continues the pace to the month's last day: the pace of the last 30 days during the first week, the month's own pace after that.";
const SHARE_HELP: &str = "How the range's spending splits between models or kinds of work (images, premium images, videos, tools).";
const PER_DAY_HELP: &str = "Each bar is one day (one week on a year), split by model. The chips switch models off and on. Hover a bar for its numbers, or show them as a table.";
const TOP_HELP: &str = "Your models ranked by credits, by images, or by what one image cost on average.";
const CLAUDE_HELP: &str = "What the Claude features cost this session, in US dollars, as the Claude Code CLI reports it. It is paid through your Claude plan, not with Supermachine credits, and the app does not keep it after it closes.";

// --- State ---------------------------------------------------------------------------------------

/// The page's cards; each chart's "Show the numbers" switch is stored by card.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Card {
    Budget,
    Month,
    Share,
    PerDay,
    Top,
    Claude,
}

/// What the per-day chart stacks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Unit {
    #[default]
    Credits,
    Gems,
}

impl Unit {
    fn name(self) -> &'static str {
        match self {
            Unit::Credits => "credits",
            Unit::Gems => "gems",
        }
    }
}

/// What the top-models chart ranks by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Rank {
    #[default]
    Credits,
    Images,
    PerImage,
}

/// What the share donut splits by.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum ShareBy {
    #[default]
    Models,
    Kinds,
}

#[derive(Default)]
pub struct StatsPage {
    /// The chosen range, in days (`None`: the default).
    days: Option<u32>,
    /// What the page draws, by (days, library revision, session spending, today).
    cache: Option<(CacheKey, Result<Arc<Usage>, String>)>,
    /// Cards whose numbers are shown as a table instead of the chart.
    numbers: BTreeSet<Card>,
    /// Models the per-day chart leaves out (its legend chips), by label.
    hidden: BTreeSet<String>,
    unit: Unit,
    rank: Rank,
    share: ShareBy,
}

type CacheKey = (u32, u64, u64, u64, i32);

impl StatsPage {
    /// Shows the last `days` days (one of 7, 30, 90 and 365; others are taken as they are).
    pub fn set_range(&mut self, days: u32) {
        self.days = Some(days.clamp(1, 3650));
    }

    /// Shows every chart's numbers as a table (`true`) or every chart (`false`).
    pub fn show_all_numbers(&mut self, on: bool) {
        self.numbers.clear();
        if on {
            self.numbers.extend([Card::Budget, Card::Month, Card::Share, Card::PerDay, Card::Top, Card::Claude]);
        }
    }
}

// --- Data ----------------------------------------------------------------------------------------

/// Everything the page draws, built once per change of the numbers.
struct Usage {
    days: u32,
    report: UsageReport,
    /// The totals of the same number of days before the range (for the trend).
    previous: Option<UsageRow>,
    /// The range's models in colour order, biggest spender first.
    series: Vec<Series>,
    /// A model's title → its index in `series`.
    index: HashMap<String, usize>,
    /// Every day of the range (every week on long ranges), oldest first.
    buckets: Vec<Bucket>,
    month: Month,
}

/// One model in the charts (or "Other models", past the palette).
struct Series {
    label: String,
    /// Index into the data palette; a model keeps its colour in every chart of the page.
    color: usize,
}

/// One bar of the per-day chart: a day, or a week on long ranges.
struct Bucket {
    start: NaiveDate,
    end: NaiveDate,
    /// Per series.
    credits: Vec<f64>,
    gems: Vec<f64>,
    images: u64,
    jobs: u64,
}

impl Bucket {
    fn center(&self) -> f64 {
        (day_x(self.start) + day_x(self.end)) / 2.0
    }

    fn days(&self) -> f64 {
        day_x(self.end) - day_x(self.start) + 1.0
    }

    fn values(&self, unit: Unit) -> &[f64] {
        match unit {
            Unit::Credits => &self.credits,
            Unit::Gems => &self.gems,
        }
    }

    fn total(&self, unit: Unit) -> f64 {
        self.values(unit).iter().sum()
    }

    fn title(&self) -> String {
        if self.start == self.end {
            self.start.format("%a, %b %-d").to_string()
        } else {
            format!("{} – {}", self.start.format("%b %-d"), self.end.format("%b %-d"))
        }
    }
}

/// The budget month: from its first day to today, and where it ends.
struct Month {
    first: NaiveDate,
    last: NaiveDate,
    /// Credits spent per day, from `first` to today.
    per_day: Vec<f64>,
    /// The monthly credit limit, once Settings → Costs has one.
    limit: Option<f64>,
    /// Credits a day over the last [`RECENT_DAYS`] days: the pace early in a month.
    recent_per_day: Option<f64>,
}

impl Month {
    fn spent(&self) -> f64 {
        self.per_day.iter().sum()
    }

    fn days(&self) -> f64 {
        day_x(self.last) - day_x(self.first) + 1.0
    }

    /// Where the pace ends on the last day; `today` is the share of today that is over. The
    /// month's own pace once [`MONTH_OWN_PACE_AFTER`] days are behind, before that the recent pace
    /// (a month's first days say little), else the month's own pace after a day.
    fn projected(&self, today: f64) -> Option<f64> {
        let elapsed = self.per_day.len().saturating_sub(1) as f64 + today.clamp(0.0, 1.0);
        let spent = self.spent();
        let left = (self.days() - elapsed).max(0.0);
        let own = (elapsed > 0.0 && spent > 0.0).then(|| spent / elapsed);
        let rate = match (own, self.recent_per_day.filter(|rate| *rate > 0.0)) {
            (Some(own), _) if elapsed >= MONTH_OWN_PACE_AFTER => own,
            (_, Some(recent)) => recent,
            (Some(own), None) if elapsed >= MONTH_PROJECTION_AFTER => own,
            _ => return None,
        };
        Some(spent + rate * left)
    }

    /// Cumulative spending, one point per day so far.
    fn cumulative(&self) -> Vec<PlotPoint> {
        let mut sum = 0.0;
        let mut points = Vec::with_capacity(self.per_day.len());
        for (day, spent) in self.first.iter_days().zip(&self.per_day) {
            sum += spent;
            points.push(PlotPoint::new(day_x(day), sum));
        }
        points
    }
}

fn usage(app: &mut App, days: u32) -> Result<Arc<Usage>, String> {
    let today = Local::now().date_naive();
    let session = app.session.spent().session;
    let key = (days, app.session.library_revision(), session.credits.to_bits(), session.gems.to_bits(), today.num_days_from_ce());
    if app.stats.cache.as_ref().is_none_or(|(seen, _)| *seen != key) {
        let built = build(app, days, today).map(Arc::new);
        app.stats.cache = Some((key, built));
    }
    app.stats.cache.as_ref().map_or_else(|| Err("not loaded".to_owned()), |(_, usage)| usage.clone())
}

/// `stats.usage` for the last `days` days.
fn ask(app: &mut App, days: u32) -> Result<UsageReport, String> {
    let answer = app.session.execute(c::STATS_USAGE, &json!({ "days": days })).map_err(|error| error.to_string())?;
    serde_json::from_value(answer.get("report").cloned().unwrap_or(Value::Null)).map_err(|error| error.to_string())
}

fn build(app: &mut App, days: u32, today: NaiveDate) -> Result<Usage, String> {
    let report = ask(app, days)?;
    // The range and the same number of days before it, minus the range: the days before.
    let previous = ask(app, days.saturating_mul(2)).ok().map(|both| minus(&both.total, &report.total));
    let budget = app.session.settings().budget.clone();
    let (first, last) = superimage_engine::budget_month(today, budget.month_start_day);
    let span = u32::try_from((today - first).num_days() + 1).unwrap_or(1).max(1);
    let month_report = if span <= days { None } else { Some(ask(app, span)?) };
    let by_day: HashMap<&str, f64> = month_report.as_ref().unwrap_or(&report).by_day.iter().map(|row| (row.key.as_str(), row.credits)).collect();
    let per_day = first.iter_days().take_while(|day| *day <= today).map(|day| by_day.get(day_key(day).as_str()).copied().unwrap_or(0.0)).collect();
    let recent = if days >= RECENT_DAYS { None } else { Some(ask(app, RECENT_DAYS)?) };
    let recent_per_day = Some(recent_credits(recent.as_ref().unwrap_or(&report), today) / f64::from(RECENT_DAYS));
    let month = Month { first, last, per_day, limit: budget.monthly_credits, recent_per_day };
    let (series, index) = series(&report);
    let buckets = buckets(&report, &index, series.len(), days, today);
    Ok(Usage { days, report, previous, series, index, buckets, month })
}

/// Credits of the last [`RECENT_DAYS`] days (today included) in a report that covers them.
fn recent_credits(report: &UsageReport, today: NaiveDate) -> f64 {
    let Some(first) = today.checked_sub_days(Days::new(u64::from(RECENT_DAYS) - 1)) else { return 0.0 };
    let first = day_key(first);
    report.by_day.iter().filter(|row| row.key >= first).map(|row| row.credits).sum()
}

fn minus(both: &UsageRow, range: &UsageRow) -> UsageRow {
    UsageRow {
        key: String::new(),
        credits: (both.credits - range.credits).max(0.0),
        gems: (both.gems - range.gems).max(0.0),
        images: both.images.saturating_sub(range.images),
        jobs: both.jobs.saturating_sub(range.jobs),
    }
}

fn day_key(day: NaiveDate) -> String {
    day.format("%Y-%m-%d").to_string()
}

/// The models in colour order; when there are more than colours, the last colour is "Other models".
fn series(report: &UsageReport) -> (Vec<Series>, HashMap<String, usize>) {
    let crowded = report.by_model.len() > MAX_SERIES;
    let mut series = Vec::new();
    let mut index = HashMap::new();
    for (position, row) in report.by_model.iter().enumerate() {
        if crowded && position >= MAX_SERIES - 1 {
            if series.len() < MAX_SERIES {
                series.push(Series { label: "Other models".to_owned(), color: MAX_SERIES - 1 });
            }
            index.insert(row.key.clone(), MAX_SERIES - 1);
        } else {
            index.insert(row.key.clone(), series.len());
            series.push(Series { label: model_label(&row.key), color: position });
        }
    }
    (series, index)
}

/// Every day (or week, cut back from today) of the range, with the spending split by series.
fn buckets(report: &UsageReport, index: &HashMap<String, usize>, count: usize, days: u32, today: NaiveDate) -> Vec<Bucket> {
    let step = if days > WEEKLY_ABOVE { 7 } else { 1 };
    let Some(first) = today.checked_sub_days(Days::new(u64::from(days.max(1)) - 1)) else { return Vec::new() };
    let mut buckets = Vec::new();
    let mut end = today;
    while end >= first {
        let start = end.checked_sub_days(Days::new(step - 1)).map_or(first, |start| start.max(first));
        buckets.push(Bucket { start, end, credits: vec![0.0; count], gems: vec![0.0; count], images: 0, jobs: 0 });
        let Some(previous) = start.pred_opt() else { break };
        end = previous;
    }
    buckets.reverse();
    for row in &report.by_day_model {
        let Ok(day) = NaiveDate::parse_from_str(&row.day, "%Y-%m-%d") else { continue };
        let Some(bucket) = buckets.iter_mut().find(|bucket| (bucket.start..=bucket.end).contains(&day)) else { continue };
        if let Some(series) = index.get(&row.model).copied() {
            if let Some(slot) = bucket.credits.get_mut(series) {
                *slot += row.credits;
            }
            if let Some(slot) = bucket.gems.get_mut(series) {
                *slot += row.gems;
            }
        }
        bucket.images += row.images;
        bucket.jobs += row.jobs;
    }
    buckets
}

/// How a model is called on the page.
fn model_label(key: &str) -> String {
    if key == NO_MODEL { "No model (tools)".to_owned() } else { key.to_owned() }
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

// --- Numbers -------------------------------------------------------------------------------------

/// A number for people: thousands grouped, at most two decimals, no trailing zeros
/// ("12,480", "15.4").
fn figure(value: f64) -> String {
    if !value.is_finite() {
        return "—".to_owned();
    }
    let rounded = (value.abs() * 100.0).round() / 100.0;
    let whole = rounded.trunc() as u64;
    let cents = ((rounded - rounded.trunc()) * 100.0).round() as u64;
    let digits = whole.to_string();
    let mut out = String::new();
    if value < 0.0 && (whole > 0 || cents > 0) {
        out.push('-');
    }
    for (position, digit) in digits.chars().enumerate() {
        if position > 0 && (digits.len() - position).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    if cents > 0 {
        out.push('.');
        out.push_str(format!("{cents:02}").trim_end_matches('0'));
    }
    out
}

/// Tick text: `950`, `1k`, `1.25k`, `12.3k`, `3.4M`.
fn compact(value: f64) -> String {
    let (div, suffix) = match value.abs() {
        v if v >= 1e6 => (1e6, "M"),
        v if v >= 1e3 => (1e3, "k"),
        _ => (1.0, ""),
    };
    let scaled = value / div;
    let decimals = (0..3)
        .find(|decimals| {
            let shifted = scaled * 10f64.powi(*decimals);
            (shifted - shifted.round()).abs() < 1e-6
        })
        .unwrap_or(1) as usize;
    format!("{scaled:.decimals$}{suffix}")
}

/// An estimate: whole numbers from 10 on, one decimal below ("about 112 a day", "about 0.4").
fn about(value: f64) -> String {
    if value.abs() >= 10.0 { figure(value.round()) } else { figure((value * 10.0).round() / 10.0) }
}

/// "1 credit", "2.5 credits".
fn credits(value: f64) -> String {
    let text = about(value);
    if text == "1" { "1 credit".to_owned() } else { format!("{text} credits") }
}

fn percent(share: f64) -> String {
    format!("{:.0} %", share * 100.0)
}

fn signed_percent(change: f64) -> String {
    format!("{}{:.0} %", if change >= 0.0 { "+" } else { "-" }, (change * 100.0).abs())
}

fn usd(value: f64) -> String {
    if value > 0.0 && value < 0.01 { "< $0.01".to_owned() } else { format!("${value:.2}") }
}

fn plural(count: u64, one: &str, many: &str) -> String {
    format!("{} {}", figure(count as f64), if count == 1 { one } else { many })
}

/// A "nice" axis: ticks at multiples of 1, 2, 2.5 or 5 × 10ⁿ from 0 up to `top`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct NiceScale {
    step: f64,
    top: f64,
}

impl NiceScale {
    fn new(max: f64, max_ticks: u32) -> Self {
        let max = if max.is_finite() && max > 0.0 { max } else { 1.0 };
        let ticks = f64::from(max_ticks.max(1));
        let magnitude = 10f64.powf((max / ticks).log10().floor());
        let step =
            [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().map(|m| m * magnitude).find(|step| (max / step).ceil() <= ticks).unwrap_or(10.0 * magnitude);
        Self { step, top: (max / step).ceil() * step }
    }

    fn marks(&self, input: &GridInput) -> Vec<GridMark> {
        let (min, max) = input.bounds;
        let first = (min / self.step).ceil() as i64;
        let last = (max / self.step + 1e-9).floor() as i64;
        (first..=last).map(|i| GridMark { value: i as f64 * self.step, step_size: self.step }).collect()
    }
}

/// The colour for a share of a limit: accent, then amber from 75 %, orange from 90 %, red from 100 %.
fn level_color(t: &Tokens, share: f64) -> Color32 {
    if share >= OVER {
        t.status.bad.fg
    } else if share >= ALERT {
        mix_oklab(t.status.warn.fg, t.status.bad.fg, 0.5)
    } else if share >= WARN {
        t.status.warn.fg
    } else {
        t.accent.solid
    }
}

fn series_color(index: usize) -> Color32 {
    theme::DATA_SERIES[index % MAX_SERIES]
}

/// The share of today that is over.
fn day_fraction(now: NaiveTime) -> f64 {
    f64::from(now.num_seconds_from_midnight()) / 86_400.0
}

// --- Dates as x values ---------------------------------------------------------------------------

/// A date as a plot x value: whole days since 0001-01-01; a day is centred on its value.
fn day_x(date: NaiveDate) -> f64 {
    f64::from(date.num_days_from_ce())
}

fn x_day(x: f64) -> Option<NaiveDate> {
    if !x.is_finite() || x.abs() > 1e8 {
        return None;
    }
    NaiveDate::from_num_days_from_ce_opt(x.round() as i32)
}

/// Approximate length of a month, the `step_size` of monthly marks.
const MONTH_DAYS: f64 = 30.44;

/// Ticks for a date axis: every day, every 2nd day, Mondays, every other Monday or month starts,
/// the finest that keeps labels `min_px` apart.
fn date_marks(input: &GridInput, min_px: f64) -> Vec<GridMark> {
    let px_per_day = 8.0 / input.base_step_size.max(f64::EPSILON);
    let days_per_label = min_px / px_per_day;
    let (Some(first), Some(last)) = (x_day(input.bounds.0.ceil()), x_day(input.bounds.1.floor())) else {
        return Vec::new();
    };
    let mut marks = Vec::new();
    let mut push = |date: NaiveDate, step_size: f64| marks.push(GridMark { value: day_x(date), step_size });
    match [1, 2, 7, 14].into_iter().find(|step| f64::from(*step) >= days_per_label) {
        Some(step @ (1 | 2)) => {
            for date in first.iter_days().take_while(|date| *date <= last) {
                if date.num_days_from_ce().rem_euclid(step) == 0 {
                    push(date, f64::from(step));
                }
            }
        }
        Some(step) => {
            let back = Days::new(u64::from(first.weekday().num_days_from_monday()));
            let mut date = first.checked_sub_days(back).unwrap_or(first);
            while date <= last {
                if date >= first {
                    push(date, f64::from(step));
                }
                let Some(next) = date.checked_add_days(Days::new(u64::from(step.unsigned_abs()))) else { break };
                date = next;
            }
        }
        None => {
            let every = if days_per_label <= MONTH_DAYS {
                1
            } else if days_per_label <= 2.0 * MONTH_DAYS {
                2
            } else {
                3
            };
            let Some(mut date) = first.with_day(1) else { return Vec::new() };
            while date <= last {
                if date >= first && date.month0() % every == 0 {
                    push(date, MONTH_DAYS * f64::from(every));
                }
                let Some(next) = date.checked_add_months(Months::new(1)) else { break };
                date = next;
            }
        }
    }
    marks
}

/// Tick text for [`date_marks`]: `Nov 3` for days and weeks, `Nov` / `Jan 2027` for months.
fn date_tick(mark: GridMark, _range: &RangeInclusive<f64>) -> String {
    let Some(date) = x_day(mark.value) else { return String::new() };
    if mark.step_size >= 28.0 { date.format(if date.month() == 1 { "%b %Y" } else { "%b" }).to_string() } else { date.format("%b %-d").to_string() }
}

// --- Page ----------------------------------------------------------------------------------------

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let days = app.stats.days.unwrap_or(DEFAULT_RANGE);
    let usage = usage(app, days);
    Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("usage").auto_shrink([false, false]).show(ui, |ui| {
            header(app, ui, &t, days);
            ui.add_space(t.space.section);
            match usage {
                Ok(usage) => body(app, ui, &t, &usage),
                Err(error) => {
                    ui.label(RichText::new(format!("Couldn't read the statistics: {error}")).color(t.status.bad.fg));
                }
            }
        });
    });
}

fn header(app: &mut App, ui: &mut Ui, t: &Tokens, days: u32) {
    ui.horizontal_wrapped(|ui| {
        widgets::page_title(ui, "Usage");
        ui.add_space(t.space.section);
        for range in RANGES {
            if widgets::chip(ui, &format!("{range} days"), range == days).clicked() {
                app.stats.days = Some(range);
            }
        }
        widgets::info(ui, RANGE_HELP);
    });
}

fn body(app: &mut App, ui: &mut Ui, t: &Tokens, usage: &Usage) {
    stat_cards(app, ui, t, usage);
    let wide = ui.available_width() >= WIDE;
    let rows: &[&[(Card, f32)]] = if wide {
        &[&[(Card::Budget, 1.0), (Card::Month, 1.0), (Card::Share, 1.0)], &[(Card::PerDay, 1.0)], &[(Card::Top, 2.0), (Card::Claude, 1.0)]]
    } else {
        &[&[(Card::Budget, 1.0), (Card::Month, 1.0)], &[(Card::PerDay, 1.0)], &[(Card::Top, 1.0), (Card::Share, 1.0)], &[(Card::Claude, 1.0)]]
    };
    for (number, row) in rows.iter().enumerate() {
        let weights: Vec<f32> = row.iter().map(|(_, weight)| *weight).collect();
        card_row(ui, t, ("usage-row", wide, number), Look::Plain, &weights, CARD_MIN, |ui, i| match row[i].0 {
            Card::Budget => budget_card(app, ui, t),
            Card::Month => month_card(app, ui, t, usage),
            Card::Share => share_card(app, ui, t, usage),
            Card::PerDay => per_day_card(app, ui, t, usage),
            Card::Top => top_card(app, ui, t, usage),
            Card::Claude => claude_card(app, ui, t),
        });
    }
}

// --- Cards ---------------------------------------------------------------------------------------

/// What a card row paints behind its cards.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Plain,
    /// The stat cards: a faint corner glow, a sheen and a rim lit from the top left.
    Glow,
}

/// The width of a card of `weight` in a line of cards whose weights add up to `total`: weights
/// count columns of one shared grid, and a card of weight 2 spans two columns and the gap between
/// them. So the lines of a page share their column edges (2 + 1 lines up with 1 + 1 + 1).
fn span_width(width: f32, gap: f32, total: f32, weight: f32) -> f32 {
    let column = (width - gap * (total - 1.0)) / total.max(f32::EPSILON);
    column * weight + gap * (weight - 1.0)
}

/// Which cards share a line: all of them when each keeps `min` points, else halves, else one by one.
fn arrange(width: f32, gap: f32, weights: &[f32], min: f32) -> Vec<Vec<usize>> {
    let fits = |group: &[usize]| {
        let total: f32 = group.iter().map(|i| weights[*i]).sum();
        total > 0.0 && group.iter().all(|i| span_width(width, gap, total, weights[*i]) >= min)
    };
    let all: Vec<usize> = (0..weights.len()).collect();
    for size in [all.len(), all.len().div_ceil(2)] {
        let groups: Vec<Vec<usize>> = all.chunks(size.max(1)).map(<[usize]>::to_vec).collect();
        if size > 1 && groups.iter().all(|group| fits(group)) {
            return groups;
        }
    }
    all.into_iter().map(|i| vec![i]).collect()
}

/// Lays out cards side by side (see [`arrange`]) and gives the cards of a line one height: the
/// backgrounds are painted with the height the line had last time, and a change is redrawn at once.
fn card_row(
    ui: &mut Ui,
    t: &Tokens,
    salt: impl std::hash::Hash + std::fmt::Debug + Copy,
    look: Look,
    weights: &[f32],
    min: f32,
    mut add: impl FnMut(&mut Ui, usize),
) {
    let gap = t.space.section;
    let pad = t.space.pad_panel;
    let width = ui.available_width();
    for group in arrange(width, gap, weights, min) {
        let id = ui.scope_id().with(salt).with(group.first().copied());
        let remembered = ui.data(|data| data.get_temp::<f32>(id)).unwrap_or(0.0);
        let total: f32 = group.iter().map(|i| weights[*i]).sum();
        let origin = ui.cursor().min;
        let mut x = origin.x;
        let mut rects = Vec::with_capacity(group.len());
        for i in &group {
            let card_width = span_width(width, gap, total, weights[*i]);
            rects.push(Rect::from_min_size(pos2(x, origin.y), vec2(card_width, remembered)));
            x += card_width + gap;
        }
        if remembered > 0.0 {
            for rect in &rects {
                paint_card(ui, t, *rect, look);
            }
        }
        let mut tallest: f32 = 0.0;
        for (rect, i) in rects.iter().zip(&group) {
            let inner = Rect::from_min_size(rect.min + vec2(pad, pad), vec2(rect.width() - 2.0 * pad, f32::INFINITY));
            let mut child = ui.new_child(UiBuilder::new().id_salt((salt, *i)).max_rect(inner).layout(Layout::top_down(Align::Min)));
            child.shrink_clip_rect(Rect::from_min_max(rect.min, pos2(rect.max.x, f32::INFINITY)));
            add(&mut child, *i);
            tallest = tallest.max(child.min_rect().height() + 2.0 * pad);
        }
        if (tallest - remembered).abs() > 0.5 {
            ui.data_mut(|data| data.insert_temp(id, tallest));
            ui.ctx().request_discard("usage card heights");
            ui.ctx().request_repaint();
        }
        ui.advance_cursor_after_rect(Rect::from_min_size(origin, vec2(width, tallest)));
        ui.add_space(gap);
    }
}

fn paint_card(ui: &Ui, t: &Tokens, rect: Rect, look: Look) {
    let painter = ui.painter();
    let radius = CornerRadius::same(t.radius.surface);
    if look == Look::Plain {
        painter.rect(rect, radius, t.surface.raised, Stroke::new(1.0, t.line.divider), StrokeKind::Inside);
        return;
    }
    let fx = &t.fx;
    painter.rect_filled(rect, radius, t.surface.raised);
    // A faint blue light from the top right: a glow texture as the card's fill, so the rounded
    // corners clip it.
    let color = fx.ambient;
    let version = u64::from(u32::from_be_bytes(color.to_array()));
    if let Some(texture) = cached_texture(ui.ctx(), egui::Id::unique("usage-card-glow"), version, || radial_glow_image([128, 128], color)) {
        let glow = Rect::from_center_size(
            rect.right_top() + vec2(-rect.width() * GLOW_CENTER, 0.0),
            vec2(rect.width() * GLOW_SIZE.0, rect.height() * GLOW_SIZE.1),
        );
        let uv = Rect::from_min_max(((rect.min - glow.min) / glow.size()).to_pos2(), ((rect.max - glow.min) / glow.size()).to_pos2());
        painter.add(RectShape::filled(rect, radius, Color32::WHITE).with_texture(texture.id(), uv));
    }
    let sheen = LinearGradient::new(180.0, &[(0.0, fx.sheen), (SHEEN_END, fade(fx.sheen, 0.0))]);
    painter.add(linear_gradient_mesh(ui.ctx(), rect, radius, &sheen, 2));
    painter.add(conic_border(rect, radius, HAIRLINE, fade(fx.rim_bright, RIM_BRIGHT), fx.rim_dim, vec![RIM_LIGHT]));
}

/// A card's title row: the title and its "i" on the left, the "Show the numbers" switch on the
/// right (when `switch`). Returns whether the numbers are shown.
fn card_title(ui: &mut Ui, t: &Tokens, numbers: &mut BTreeSet<Card>, card: Card, title: &str, help: &str, switch: bool) -> bool {
    let mut on = switch && numbers.contains(&card);
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).family(theme::semibold()).size(t.font.title).color(t.text.normal));
        widgets::info(ui, help);
        if switch {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let (icon, label) = if on { (Icon::Stats, "Show the chart") } else { (Icon::Grid, "Show the numbers") };
                let response = widgets::named(widgets::icon_text_button(ui, icon, label, Variant::Ghost), &format!("{label}: {title}"));
                if response.clicked() {
                    on = !on;
                }
            });
        }
    });
    if on {
        numbers.insert(card);
    } else {
        numbers.remove(&card);
    }
    on
}

/// A big number in tabular figures with an optional pill beside it; `name` is what a screen
/// reader says for it.
fn big_value(ui: &mut Ui, t: &Tokens, value: &str, scale: f32, pill: Option<(&str, Color32)>, name: &str) {
    let font = FontId::new(t.font.display * scale, theme::display());
    let height = ui.painter().layout_no_wrap("0".to_owned(), font.clone(), t.text.normal).size().y;
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    let drawn = paint_tabular(&painter, rect.left_bottom(), Align::Min, value, &font, t.text.normal);
    if let Some((text, color)) = pill {
        let galley = painter.layout_no_wrap(text.to_owned(), FontId::new(t.font.caption, theme::hud()), color);
        let size = galley.size() + PILL_PAD;
        let pill = Rect::from_min_size(pos2(drawn.right() + t.space.item, rect.center().y - size.y / 2.0), size);
        if pill.right() <= rect.right() {
            painter.rect_filled(pill, CornerRadius::same(t.radius.control), fade(color, PILL_FILL));
            painter.galley(pill.center() - galley.size() / 2.0, galley, color);
        }
    }
    let name = name.to_owned();
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &name));
}

/// The line under a card's big number.
fn detail(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(t.font.caption).color(t.text.faint)).truncate());
}

/// A choice chip whose accessible name says what it chooses ("Rank models by images").
fn choice(ui: &mut Ui, label: &str, name: &str, selected: bool) -> bool {
    let response = widgets::chip(ui, label, selected);
    let enabled = response.enabled();
    response.widget_info(|| WidgetInfo::selected(egui::Role::Button, enabled, selected, name));
    response.clicked()
}

/// A legend entry that switches a series on and off: focusable, announced as a checkbox.
fn legend_chip(ui: &mut Ui, t: &Tokens, color: Color32, label: &str, shown: bool) -> Response {
    let font = FontId::new(t.font.label, FontFamily::Proportional);
    let full = ui.painter().layout_no_wrap(label.to_owned(), font.clone(), t.text.normal);
    let cut = full.size().x > CHIP_LABEL_MAX;
    let galley = if cut { widgets::elided(ui, label, font, t.text.normal, CHIP_LABEL_MAX) } else { full };
    let size = vec2(galley.size().x + CHIP_ROOM, t.size.control_sm);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let radius = CornerRadius::same(t.radius.control);
    let painter = ui.painter();
    let fill = if response.hovered() { t.state.hover } else { Color32::TRANSPARENT };
    painter.rect(rect, radius, fill, Stroke::new(1.0, t.line.control_edge), StrokeKind::Inside);
    let dot = Rect::from_center_size(pos2(rect.left() + CHIP_ROOM / 2.0 - 1.0, rect.center().y), vec2(SWATCH, SWATCH));
    if shown {
        painter.rect_filled(dot, CornerRadius::same(SWATCH_RADIUS), color);
    } else {
        painter.rect_stroke(dot, CornerRadius::same(SWATCH_RADIUS), Stroke::new(1.0, t.text.faint), StrokeKind::Inside);
    }
    let ink = if shown { t.text.normal } else { t.text.faint };
    painter.galley_with_override_text_color(pos2(dot.right() + t.space.stack, rect.center().y - galley.size().y / 2.0), galley, ink);
    if response.has_focus() {
        painter.rect_stroke(rect.expand(FOCUS_RING), radius, Stroke::new(FOCUS_RING, t.line.focus), StrokeKind::Outside);
    }
    response.widget_info(|| WidgetInfo::selected(egui::Role::CheckBox, true, shown, label));
    if cut { response.on_hover_text(label) } else { response }
}

fn swatch(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(SWATCH, SWATCH), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(SWATCH_RADIUS), color);
}

/// A thin meter of `share` (0..1 and more) with notches at 75 and 90 %.
fn meter(ui: &mut Ui, t: &Tokens, share: f64, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), METER_HEIGHT), Sense::hover());
    let radius = CornerRadius::same((METER_HEIGHT / 2.0) as u8);
    let painter = ui.painter();
    painter.rect_filled(rect, radius, t.line.control_edge);
    let filled = Rect::from_min_size(rect.min, vec2(rect.width() * share.clamp(0.0, 1.0) as f32, rect.height()));
    if filled.width() > 0.5 {
        painter.rect_filled(filled, radius, color);
    }
    for mark in [WARN, ALERT] {
        painter.vline(rect.left() + rect.width() * mark as f32, rect.y_range(), Stroke::new(RING_NOTCH, t.surface.raised));
    }
}

/// A "Show the numbers" table: a text column, then numbers right-aligned in the mono face.
/// Scrolls sideways when the card is narrower; every row is one sentence for screen readers.
fn table(ui: &mut Ui, t: &Tokens, id: &str, headings: &[&str], rows: &[Vec<String>]) {
    if rows.is_empty() {
        widgets::faint(ui, "Nothing to list.");
        return;
    }
    let text = FontId::new(t.font.label, FontFamily::Proportional);
    let mono = FontId::new(t.font.mono, FontFamily::Monospace);
    let head = FontId::new(t.font.label, theme::semibold());
    let measure = |ui: &Ui, value: &str, font: &FontId| ui.painter().layout_no_wrap(value.to_owned(), font.clone(), Color32::PLACEHOLDER).size().x;
    // A column of numbers (or "—") is right-aligned in the mono face; words stay left-aligned.
    let is_number = |cell: &str| cell == "—" || cell.starts_with(|c: char| c.is_ascii_digit() || matches!(c, '$' | '<' | '-' | '+'));
    let numeric: Vec<bool> =
        (0..headings.len()).map(|column| column > 0 && rows.iter().all(|row| row.get(column).is_none_or(|cell| is_number(cell)))).collect();
    // A column of numbers shows each with as many decimals as the most precise one ("384.0"
    // over "173.5"), so the right-aligned figures line up on their decimal points.
    let decimals: Vec<usize> = (0..headings.len())
        .map(
            |column| if numeric[column] { rows.iter().filter_map(|row| row.get(column)).map(|cell| decimals_of(cell)).max().unwrap_or(0) } else { 0 },
        )
        .collect();
    let rows: Vec<Vec<String>> = rows
        .iter()
        .map(|row| row.iter().enumerate().map(|(column, cell)| with_decimals(cell, decimals.get(column).copied().unwrap_or(0))).collect())
        .collect();
    let rows = rows.as_slice();
    let mut widths: Vec<f32> = headings.iter().map(|heading| measure(ui, heading, &head)).collect();
    for row in rows {
        for (column, cell) in row.iter().enumerate().take(widths.len()) {
            widths[column] = widths[column].max(measure(ui, cell, if numeric[column] { &mono } else { &text }));
        }
    }
    let pad = t.space.item;
    let needed = widths.iter().sum::<f32>() + TABLE_GAP * (widths.len() as f32 - 1.0) + 2.0 * pad;
    let row_height = t.size.control_sm;
    egui::ScrollArea::horizontal().id_salt(id).auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        let width = needed.max(ui.available_width());
        let cells = |ui: &Ui, rect: Rect, values: &[String], heading: bool| {
            let painter = ui.painter();
            let mut x = rect.left() + pad;
            for (column, value) in values.iter().enumerate().take(widths.len()) {
                let (font, ink) = match (heading, column, numeric[column]) {
                    (true, _, _) => (head.clone(), t.text.muted),
                    (false, 0, _) => (text.clone(), t.text.normal),
                    (false, _, true) => (mono.clone(), t.text.muted),
                    (false, _, false) => (text.clone(), t.text.muted),
                };
                let (anchor, at) = if numeric[column] { (Align2::RIGHT_CENTER, x + widths[column]) } else { (Align2::LEFT_CENTER, x) };
                painter.text(pos2(at, rect.center().y), anchor, value, font, ink);
                x += widths[column] + TABLE_GAP;
            }
        };
        let (rect, _) = ui.allocate_exact_size(vec2(width, row_height), Sense::hover());
        let titles: Vec<String> = headings.iter().map(|heading| (*heading).to_owned()).collect();
        cells(ui, rect, &titles, true);
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, t.line.control_edge));
        for row in rows {
            let (rect, response) = ui.allocate_exact_size(vec2(width, row_height), Sense::hover());
            if response.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(t.radius.control), t.state.hover);
            }
            cells(ui, rect, row, false);
            ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
            let mut sentence = row.first().cloned().unwrap_or_default();
            for (heading, value) in headings.iter().zip(row).skip(1) {
                sentence.push_str(&format!(", {}: {value}", heading.to_lowercase()));
            }
            response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &sentence));
        }
    });
}

/// Whether `cell` is a plain figure ("1,234.5", "-3"): digits with group commas and at most one
/// decimal point, no unit or symbol.
fn plain_figure(cell: &str) -> bool {
    let digits = cell.strip_prefix(['-', '+']).unwrap_or(cell);
    digits.starts_with(|c: char| c.is_ascii_digit())
        && digits.chars().all(|c| c.is_ascii_digit() || c == ',' || c == '.')
        && digits.matches('.').count() <= 1
}

/// The decimals a plain figure shows (0 for anything else).
fn decimals_of(cell: &str) -> usize {
    if plain_figure(cell) { cell.split_once('.').map_or(0, |(_, fraction)| fraction.len()) } else { 0 }
}

/// `cell` with at least `decimals` decimals when it is a plain figure ("384" → "384.0"); any
/// other cell ("—", "$0.13") as it is.
fn with_decimals(cell: &str, decimals: usize) -> String {
    let have = decimals_of(cell);
    if !plain_figure(cell) || have >= decimals {
        return cell.to_owned();
    }
    let mut out = cell.to_owned();
    if have == 0 {
        out.push('.');
    }
    out.extend(std::iter::repeat_n('0', decimals - have));
    out
}

// --- Stat cards ----------------------------------------------------------------------------------

struct Stat {
    title: &'static str,
    help: &'static str,
    value: String,
    /// A small tag beside the value (a trend, a share of the limit) and its colour.
    pill: Option<(String, Color32)>,
    detail: String,
    /// What a screen reader says for the number.
    name: String,
    /// A sparkline under the detail.
    spark: Option<Vec<f64>>,
    /// A thin meter under the detail: the share of a limit and its colour.
    meter: Option<(f64, Color32)>,
}

fn stat_cards(app: &App, ui: &mut Ui, t: &Tokens, usage: &Usage) {
    let range = format!("last {} days", usage.days);
    let total = &usage.report.total;
    let trend = usage.previous.as_ref().filter(|before| before.credits > 0.0).map(|before| (total.credits - before.credits) / before.credits);
    let mut credits_detail = format!("about {} a day", about(total.credits / f64::from(usage.days.max(1))));
    if total.gems > 0.0 {
        credits_detail.push_str(&format!(" · {} gems", figure(total.gems)));
    }
    let images_detail = if total.images > 0 {
        format!("{} · {} each", plural(total.jobs, "job", "jobs"), credits(total.credits / total.images as f64))
    } else {
        plural(total.jobs, "job", "jobs")
    };

    let spent = app.session.spent();
    let daily = app.session.settings().budget.daily_credits.filter(|limit| *limit > 0.0);
    let today_share = daily.map(|limit| spent.today.credits / limit);
    let mut today_detail = match daily {
        Some(limit) => format!("of {} credits today", figure(limit)),
        None => "credits since midnight".to_owned(),
    };
    if spent.today.gems > 0.0 {
        today_detail.push_str(&format!(" · {} gems", figure(spent.today.gems)));
    }
    let (balance, balance_detail) = match app.session.account() {
        Some(account) => (figure(account.credits), format!("credits left · {} gems · {} plan", figure(account.gems), account.plan)),
        None if !app.session.has_key() => ("—".to_owned(), "add an API key in Settings → Accounts".to_owned()),
        None => ("—".to_owned(), app.session.account_error().map_or_else(|| "loading…".to_owned(), str::to_owned)),
    };
    let stats = [
        Stat {
            title: "Credits spent",
            help: CREDITS_HELP,
            value: figure(total.credits),
            pill: trend.map(|change| (signed_percent(change), t.text.muted)),
            detail: credits_detail,
            name: format!("Credits spent ({range}): {}", figure(total.credits)),
            spark: Some(usage.buckets.iter().map(|bucket| bucket.total(Unit::Credits)).collect()),
            meter: None,
        },
        Stat {
            title: "Images",
            help: IMAGES_HELP,
            value: figure(total.images as f64),
            pill: None,
            detail: images_detail,
            name: format!("Images ({range}): {}", total.images),
            spark: Some(usage.buckets.iter().map(|bucket| bucket.images as f64).collect()),
            meter: None,
        },
        Stat {
            title: "Spent today",
            help: TODAY_HELP,
            value: figure(spent.today.credits),
            pill: today_share.map(|share| (percent(share), level_color(t, share))),
            detail: today_detail,
            name: format!("Spent today: {} credits", figure(spent.today.credits)),
            spark: None,
            meter: today_share.map(|share| (share, level_color(t, share))),
        },
        Stat {
            title: "Balance",
            help: BALANCE_HELP,
            name: format!("Balance: {balance} credits"),
            value: balance,
            pill: None,
            detail: balance_detail,
            spark: None,
            meter: None,
        },
    ];
    card_row(ui, t, "usage-stats", Look::Glow, &[1.0; 4], STAT_MIN, |ui, i| {
        if let Some(stat) = stats.get(i) {
            stat_card(ui, t, stat);
        }
    });
}

fn stat_card(ui: &mut Ui, t: &Tokens, stat: &Stat) {
    ui.spacing_mut().item_spacing.y = t.space.inline;
    ui.horizontal(|ui| {
        widgets::hud(ui, stat.title);
        widgets::info(ui, stat.help);
    });
    big_value(ui, t, &stat.value, STAT_SCALE, stat.pill.as_ref().map(|(text, color)| (text.as_str(), *color)), &stat.name);
    detail(ui, t, &stat.detail);
    if let Some(values) = &stat.spark {
        ui.add_space(t.space.tight);
        sparkline(ui, t, values);
    }
    if let Some((share, color)) = stat.meter {
        ui.add_space(t.space.stack);
        meter(ui, t, share, color);
    }
}

/// A small area chart along the bottom of a stat card, in the brand colours.
fn sparkline(ui: &mut Ui, t: &Tokens, values: &[f64]) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), SPARK_HEIGHT), Sense::hover());
    let painter = ui.painter();
    let max = values.iter().copied().fold(0.0, f64::max);
    if values.len() < 2 || max <= 0.0 {
        painter.hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
        return;
    }
    let step = rect.width() / (values.len() - 1) as f32;
    let points: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, value)| pos2(rect.left() + step * i as f32, rect.bottom() - rect.height() * (value / max) as f32))
        .collect();
    let fx = &t.fx;
    let band = BandShape::filled(points.iter().map(|point| BandPoint::new(point.x, point.y..=rect.bottom())).collect(), Color32::WHITE);
    let mut mesh = Mesh::default();
    tessellator(ui.ctx()).tessellate_band(&band, &mut mesh);
    let top = fade(fx.brand[1], if fx.dark { SPARK_AREA[0] } else { SPARK_AREA[1] });
    let stops = OklabStops::new(&[(0.0, top), (1.0, fade(top, 0.0))]);
    recolor(&mut mesh, |pos| stops.sample((pos.y - rect.top()) / rect.height().max(1.0)));
    painter.add(mesh);
    let line = OklabStops::new(&fx.brand_stops());
    let left = rect.left();
    let span = rect.width().max(1.0);
    painter.add(PathShape::line(points.clone(), PathStroke::new_uv(SPARK_LINE, move |_, pos| line.sample((pos.x - left) / span))));
    if let Some(end) = points.last() {
        painter.circle_filled(*end, SPARK_DOT, fx.brand[2]);
    }
}

// --- Budget --------------------------------------------------------------------------------------

/// A spending limit from Settings → Costs and what was spent against it.
struct Limit {
    name: &'static str,
    unit: &'static str,
    used: f64,
    limit: f64,
    resets: Resets,
}

/// When a limit's count starts again.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Resets {
    Midnight,
    AppStart,
    /// The next budget month starts on this day.
    Month(NaiveDate),
}

impl Limit {
    fn share(&self) -> f64 {
        if self.limit > 0.0 { self.used / self.limit } else { OVER }
    }

    /// Where a daily limit's spending ends at midnight at today's pace.
    fn projected(&self, now: NaiveTime) -> Option<f64> {
        let elapsed = day_fraction(now);
        (self.resets == Resets::Midnight && elapsed >= DAY_PROJECTION_AFTER && self.used > 0.0).then(|| self.used / elapsed)
    }

    /// When today's pace reaches the limit, if that is before midnight.
    fn reached_at(&self, now: NaiveTime) -> Option<NaiveTime> {
        let elapsed = f64::from(now.num_seconds_from_midnight());
        if self.resets != Resets::Midnight || self.used <= 0.0 || self.used >= self.limit || day_fraction(now) < DAY_PROJECTION_AFTER {
            return None;
        }
        let at = self.limit / (self.used / elapsed);
        (at < 86_400.0).then(|| NaiveTime::from_num_seconds_from_midnight_opt(at as u32, 0)).flatten()
    }

    fn resets(&self, today: NaiveDate) -> String {
        match self.resets {
            Resets::Midnight => {
                let tomorrow = today.succ_opt().unwrap_or(today);
                format!("Resets at midnight · {}", tomorrow.format("%a, %b %-d"))
            }
            Resets::AppStart => "Resets when the app starts again".to_owned(),
            Resets::Month(next) => format!("A new budget month starts {}", next.format("%a, %b %-d")),
        }
    }
}

/// The limits that are set, the monthly ones first: the month is the budget most people plan by.
fn limits(app: &App) -> Vec<Limit> {
    let budget = &app.session.settings().budget;
    let spent = app.session.spent();
    let (_, last) = superimage_engine::budget_month(Local::now().date_naive(), budget.month_start_day);
    let month = Resets::Month(last.succ_opt().unwrap_or(last));
    [
        ("Credits this month", "credits", spent.month.credits, budget.monthly_credits, month),
        ("Gems this month", "gems", spent.month.gems, budget.monthly_gems, month),
        ("Credits today", "credits", spent.today.credits, budget.daily_credits, Resets::Midnight),
        ("Credits this session", "credits", spent.session.credits, budget.session_credits, Resets::AppStart),
        ("Gems today", "gems", spent.today.gems, budget.daily_gems, Resets::Midnight),
        ("Gems this session", "gems", spent.session.gems, budget.session_gems, Resets::AppStart),
    ]
    .into_iter()
    .filter_map(|(name, unit, used, limit, resets)| limit.map(|limit| Limit { name, unit, used, limit, resets }))
    .collect()
}

fn budget_card(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let limits = limits(app);
    let numbers = card_title(ui, t, &mut app.stats.numbers, Card::Budget, "Budget", BUDGET_HELP, !limits.is_empty());
    let now = Local::now();
    let today = now.date_naive();
    let Some(main) = limits.first() else {
        budget_empty(app, ui, t);
        return;
    };
    if numbers {
        let rows: Vec<Vec<String>> = limits
            .iter()
            .map(|limit| {
                let projection = limit.projected(now.time()).map_or_else(|| "—".to_owned(), about);
                vec![limit.name.to_owned(), figure(limit.used), figure(limit.limit), percent(limit.share()), projection]
            })
            .collect();
        table(ui, t, "usage-budget-numbers", &["Limit", "Used", "Allowed", "Share", "By midnight"], &rows);
    } else {
        ui.add_space(t.space.stack);
        let share = main.share();
        let color = level_color(t, share);
        let projection = main.projected(now.time());
        let reached = main.reached_at(now.time());
        let pace = match (projection, reached) {
            _ if main.used >= main.limit => "Limit reached: the queue holds new paid jobs".to_owned(),
            (_, Some(at)) => format!("At this pace the limit is reached around {}", at.format("%H:%M")),
            (Some(projected), None) => format!("At this pace about {} by midnight", about(projected)),
            (None, None) if main.resets == Resets::Midnight => "Too early in the day for a projection".to_owned(),
            (None, None) => "No projection: a session has no fixed end".to_owned(),
        };
        let pace_color = projection.map_or(t.text.faint, |projected| level_color(t, projected / main.limit.max(f64::MIN_POSITIVE)));
        let text = |ui: &mut Ui| {
            ui.spacing_mut().item_spacing.y = t.space.tight;
            big_value(
                ui,
                t,
                &format!("{} of {}", figure(main.used), figure(main.limit)),
                1.0,
                None,
                &format!("{}: {} of {} {} used", main.name, figure(main.used), figure(main.limit), main.unit),
            );
            ui.label(
                RichText::new(format!("{} {}", main.unit, main.name.split_once(' ').map_or("", |(_, when)| when)))
                    .size(t.font.label)
                    .color(t.text.muted),
            );
            ui.add_space(t.space.stack);
            detail(ui, t, &main.resets(today));
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(SWATCH, SWATCH), Sense::hover());
                ui.painter().circle_filled(dot.center(), SWATCH / 2.0 - 1.0, pace_color);
                ui.add(egui::Label::new(RichText::new(&pace).size(t.font.caption).color(t.text.muted)).truncate());
            });
        };
        let summary = format!(
            "Budget ring: {} of {} {} used ({}), {}. {}.",
            figure(main.used),
            figure(main.limit),
            main.name.to_lowercase(),
            percent(share),
            main.resets(today).to_lowercase(),
            pace
        );
        if ui.available_width() >= RING + t.space.section + BUDGET_TEXT_MIN {
            ui.horizontal(|ui| {
                ring(ui, t, Some(share), color, &percent(share), "used", &summary);
                ui.add_space(t.space.section);
                ui.vertical(text);
            });
        } else {
            ring(ui, t, Some(share), color, &percent(share), "used", &summary);
            ui.add_space(t.space.item);
            text(ui);
        }
        for limit in limits.iter().skip(1) {
            ui.add_space(t.space.item);
            ui.horizontal(|ui| {
                ui.label(RichText::new(limit.name).size(t.font.label).color(t.text.muted));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    widgets::mono(ui, format!("{} of {} {}", figure(limit.used), figure(limit.limit), limit.unit));
                });
            });
            meter(ui, t, limit.share(), level_color(t, limit.share()));
        }
    }
    ui.add_space(t.space.item);
    if ui.link(RichText::new("Change limits").size(t.font.label).color(t.accent.text)).on_hover_text("Settings → Costs").clicked() {
        open_costs(app);
    }
}

fn open_costs(app: &mut App) {
    app.settings.open(Section::Costs);
    app.go(Page::Settings);
}

/// No limit is set: an empty ring and a way to set one.
fn budget_empty(app: &mut App, ui: &mut Ui, t: &Tokens) {
    ui.add_space(t.space.stack);
    let spent = app.session.spent().today;
    let mut clicked = false;
    let mut text = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = t.space.inline;
        ui.label(RichText::new("No spending limit set").family(theme::semibold()).size(t.font.body).color(t.text.normal));
        ui.label(
            RichText::new("A monthly, daily or session limit stops paid work before it spends more than you allow.")
                .size(t.font.label)
                .color(t.text.muted),
        );
        detail(ui, t, &format!("Spent today: {} credits", figure(spent.credits)));
        ui.add_space(t.space.stack);
        clicked = widgets::named(widgets::button(ui, "Set a limit", Variant::Secondary), "Set a spending limit in Settings → Costs").clicked();
    };
    let summary = "Budget ring: no spending limit is set.";
    if ui.available_width() >= RING + t.space.section + BUDGET_TEXT_MIN {
        ui.horizontal(|ui| {
            ring(ui, t, None, t.text.faint, "—", "no limit", summary);
            ui.add_space(t.space.section);
            ui.vertical(text);
        });
    } else {
        ring(ui, t, None, t.text.faint, "—", "no limit", summary);
        ui.add_space(t.space.item);
        text(ui);
    }
    if clicked {
        open_costs(app);
    }
}

/// The budget ring: the share of the limit as an arc from 12 o'clock, notches at 75 and 90 %, the
/// share in the middle. `None` draws an empty, dashed ring.
fn ring(ui: &mut Ui, t: &Tokens, share: Option<f64>, color: Color32, big: &str, small: &str, summary: &str) {
    let (rect, response) = ui.allocate_exact_size(vec2(RING, RING), Sense::hover());
    let painter = ui.painter();
    let center = rect.center();
    // The arc's glow is the widest stroke: it ends on the ring's square, never in the card's
    // padding.
    let radius = RING / 2.0 - RING_BAND * RING_GLOW.0 / 2.0;
    match share {
        Some(share) => {
            painter.circle_stroke(center, radius, Stroke::new(RING_BAND, t.line.control_edge));
            // Notches at 75 and 90 % in the open track; the arc covers the ones it has passed.
            for mark in [WARN, ALERT] {
                let angle = mark as f32 * TAU - FRAC_PI_2;
                let direction = vec2(angle.cos(), angle.sin());
                let reach = RING_BAND / 2.0 + 1.0;
                painter.line_segment(
                    [center + direction * (radius - reach), center + direction * (radius + reach)],
                    Stroke::new(RING_NOTCH, t.surface.raised),
                );
            }
            let sweep = share.clamp(0.0, 1.0) as f32 * TAU;
            if sweep > 0.0 {
                let points = arc(center, radius, 0.0, sweep);
                painter.add(Shape::line(points.clone(), Stroke::new(RING_BAND * RING_GLOW.0, fade(color, RING_GLOW.1))));
                if let (Some(first), Some(last)) = (points.first().copied(), points.last().copied()) {
                    painter.add(Shape::line(points, Stroke::new(RING_BAND, color)));
                    if sweep < TAU {
                        painter.circle_filled(first, RING_BAND / 2.0, color);
                        painter.circle_filled(last, RING_BAND / 2.0, color);
                    }
                }
            }
        }
        None => {
            let step = TAU / RING_DASHES as f32;
            for dash in 0..RING_DASHES {
                let start = step * dash as f32;
                painter.add(Shape::line(arc(center, radius, start, start + step * 0.55), Stroke::new(RING_BAND / 3.0, t.line.control_edge)));
            }
        }
    }
    painter.text(center - vec2(0.0, 1.0), Align2::CENTER_BOTTOM, big, FontId::new(t.font.display, theme::display()), t.text.normal);
    painter.text(center + vec2(0.0, 2.0), Align2::CENTER_TOP, small, FontId::new(t.font.caption, FontFamily::Proportional), t.text.faint);
    let summary = summary.to_owned();
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Image, true, &summary));
}

/// Points along a circle from angle `a0` to `a1` (radians, 0 at 12 o'clock, clockwise), about
/// one every 2 degrees so the stroke stays round.
fn arc(center: Pos2, radius: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let steps = (((a1 - a0) / 0.035).ceil() as usize).max(2);
    (0..=steps)
        .map(|i| {
            let angle = a0 + (a1 - a0) * i as f32 / steps as f32 - FRAC_PI_2;
            pos2(center.x + radius * angle.cos(), center.y + radius * angle.sin())
        })
        .collect()
}

// --- This month ----------------------------------------------------------------------------------

fn month_card(app: &mut App, ui: &mut Ui, t: &Tokens, usage: &Usage) {
    let month = &usage.month;
    let numbers = card_title(ui, t, &mut app.stats.numbers, Card::Month, "This month", MONTH_HELP, true);
    let spent = month.spent();
    let projected = month.projected(day_fraction(Local::now().time()));
    let since = month.first.format("%b %-d");
    let line = match projected {
        Some(projected) => format!("credits since {since} · about {} by {}", about(projected), month.last.format("%b %-d")),
        None => format!("credits since {since}"),
    };
    big_value(ui, t, &figure(spent), 1.0, None, &format!("This month: {} credits since {since}", figure(spent)));
    detail(ui, t, &line);
    ui.add_space(t.space.stack);
    if numbers {
        let mut sum = 0.0;
        // Summed oldest first, listed newest first. (A reversed zip over `iter_days` panics: its
        // length is that of every date chrono knows.)
        let mut rows: Vec<Vec<String>> = month
            .first
            .iter_days()
            .zip(&month.per_day)
            .map(|(day, credits)| {
                sum += credits;
                vec![day.format("%a, %b %-d").to_string(), figure(*credits), figure(sum)]
            })
            .collect();
        rows.reverse();
        table(ui, t, "usage-month-numbers", &["Day", "Credits", "So far"], &rows);
    } else {
        month_chart(ui, t, month, projected);
    }
}

/// Cumulative credits this month, the dashed projection to the last day, and (with a monthly
/// limit) tinted 75 / 90 / 100 % zones and the limit line.
fn month_chart(ui: &mut Ui, t: &Tokens, month: &Month, projected: Option<f64>) {
    let ct = ChartTheme::new(t);
    let points = month.cumulative();
    let spent = month.spent();
    let limit = month.limit.filter(|limit| *limit > 0.0);
    let color = limit.map_or(t.accent.solid, |limit| level_color(t, spent / limit));
    let scale = NiceScale::new(spent.max(projected.unwrap_or(0.0)).max(limit.unwrap_or(0.0)) * MONTH_ROOM, 4);
    let (x0, x1) = (day_x(month.first), day_x(month.last));
    let first = month.first;
    let per_day = month.per_day.clone();
    let hover_points = points.clone();
    let last_point = points.last().copied();
    let label = move |pos: &HoverPosition<'_>| -> Option<String> {
        let (HoverPosition::NearDataPoint { position, .. } | HoverPosition::Elsewhere { position }) = *pos;
        let day = x_day(position.x)?;
        let index = usize::try_from((day - first).num_days()).ok()?;
        let date = day.format("%a, %b %-d");
        match (hover_points.get(index), per_day.get(index)) {
            (Some(point), Some(that_day)) => Some(format!("{date}\n{} credits that day, {} so far", figure(*that_day), figure(point.y))),
            _ => {
                // Along the dashed projection, from today's point to the last day.
                let (today, projected) = (last_point?, projected?);
                let x = day_x(day);
                let along = if x1 > today.x { (x - today.x) / (x1 - today.x) } else { 1.0 };
                (x <= x1).then(|| format!("{date}\nAt this pace: about {} credits", about(today.y + (projected - today.y) * along)))
            }
        }
    };
    let plot = dashboard_plot("usage-month", &ct, MONTH_HEIGHT)
        .show_x(true)
        .cursor_color(ct.axis)
        .label_formatter(label)
        .x_grid_spacer(|input| date_marks(&input, DATE_LABEL_GAP))
        .y_grid_spacer(move |input| scale.marks(&input))
        .custom_x_axes(vec![AxisHints::new_x().formatter(date_tick).tick_label_color(ct.faint).tick_label_font(ct.tick.clone())])
        .custom_y_axes(vec![value_axis(&ct)]);
    let response = plot
        .show(ui, |plot_ui| {
            plot_ui.set_plot_bounds(PlotBounds::from_min_max([x0 - 0.5, 0.0], [x1 + 0.5, scale.top * HEADROOM]));
            if let Some(limit) = limit {
                let zones = [
                    (WARN, ALERT, fade(t.status.warn.fg, ZONE_WASH[0])),
                    (ALERT, OVER, fade(t.status.warn.fg, ZONE_WASH[1])),
                    (OVER, f64::INFINITY, fade(t.status.bad.fg, ZONE_WASH[2])),
                ];
                for (from, to, fill) in zones {
                    plot_ui.span(Span::new("", from * limit..=to * limit).axis(Axis::Y).fill(fill).border_width(0.0));
                }
                plot_ui.hline(HLine::new("", limit).color(t.status.bad.fg).width(LIMIT_WIDTH).style(LineStyle::Dashed { length: LIMIT_DASH }));
                let text = RichText::new(format!("Limit {}", compact(limit))).font(ct.tick.clone());
                plot_ui.text(
                    Text::new("", PlotPoint::new(x0, limit + scale.top * LIMIT_LABEL_LIFT), text).color(t.status.bad.fg).anchor(Align2::LEFT_BOTTOM),
                );
            }
            if let Some(today) = points.last().copied() {
                if points.len() >= 2 {
                    plot_ui.add(GradientArea::new(points.clone(), color, if t.fx.dark { MONTH_AREA[0] } else { MONTH_AREA[1] }));
                }
                if let Some(projected) = projected.filter(|_| today.x < x1) {
                    let ahead = limit.map_or(ct.muted, |limit| level_color(t, projected / limit));
                    let end = PlotPoint::new(x1, projected);
                    plot_ui.line(
                        Line::new("Projection", PlotPoints::Owned(vec![today, end]))
                            .color(ahead)
                            .width(PROJECTION_WIDTH)
                            .style(LineStyle::Dashed { length: PROJECTION_DASH }),
                    );
                    plot_ui.points(Points::new("", vec![[end.x, end.y]]).radius(PROJECTION_DOT).color(ahead).allow_hover(false));
                }
                plot_ui.line(Line::new("Spent", PlotPoints::Owned(points.clone())).color(color).width(LINE_WIDTH));
                plot_ui.points(Points::new("", vec![[today.x, today.y]]).radius(TODAY_HALO).color(ct.card).allow_hover(false));
                plot_ui.points(Points::new("", vec![[today.x, today.y]]).radius(TODAY_DOT).color(color).allow_hover(false));
            }
            plot_ui.hline(HLine::new("", 0.0).color(ct.axis).width(HAIRLINE));
        })
        .response;
    let mut summary = format!("Line chart: {} credits spent since {}", figure(spent), month.first.format("%b %-d"));
    if let Some(projected) = projected {
        summary.push_str(&format!(", about {} by {} at this pace", about(projected), month.last.format("%b %-d")));
    }
    if let Some(limit) = limit {
        summary.push_str(&format!(", of a {} credit limit ({})", figure(limit), percent(spent / limit)));
    }
    summary.push('.');
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Image, true, &summary));
}

// --- Share ---------------------------------------------------------------------------------------

/// One slice of the donut.
struct Slice {
    label: String,
    value: f64,
    color: Color32,
}

fn share_card(app: &mut App, ui: &mut Ui, t: &Tokens, usage: &Usage) {
    let numbers = card_title(ui, t, &mut app.stats.numbers, Card::Share, "Share of spending", SHARE_HELP, true);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t.space.inline;
        for (by, label, name) in [(ShareBy::Models, "Models", "Share by model"), (ShareBy::Kinds, "Kinds", "Share by kind")] {
            if choice(ui, label, name, app.stats.share == by) {
                app.stats.share = by;
            }
        }
    });
    ui.add_space(t.space.stack);
    let by = app.stats.share;
    let report = &usage.report;
    // Credits when anything cost credits, gems otherwise (premium models only).
    let unit = if report.total.credits > 0.0 || report.total.gems <= 0.0 { Unit::Credits } else { Unit::Gems };
    let value = |row: &UsageRow| if unit == Unit::Credits { row.credits } else { row.gems };
    let slices: Vec<Slice> = match by {
        ShareBy::Models => {
            let mut slices: Vec<Slice> =
                usage.series.iter().map(|series| Slice { label: series.label.clone(), value: 0.0, color: series_color(series.color) }).collect();
            for row in &report.by_model {
                if let Some(slice) = usage.index.get(&row.key).and_then(|index| slices.get_mut(*index)) {
                    slice.value += value(row);
                }
            }
            slices
        }
        ShareBy::Kinds => report
            .by_kind
            .iter()
            .enumerate()
            .map(|(i, row)| Slice { label: kind_name(&row.key), value: value(row), color: series_color(MAX_SERIES - 1 - i % MAX_SERIES) })
            .collect(),
    };
    let mut slices: Vec<Slice> = slices.into_iter().filter(|slice| slice.value > 0.0).collect();
    slices.sort_by(|a, b| b.value.total_cmp(&a.value));
    let total: f64 = slices.iter().map(|slice| slice.value).sum();
    let what = if by == ShareBy::Models { plural(slices.len() as u64, "model", "models") } else { plural(slices.len() as u64, "kind", "kinds") };
    big_value(ui, t, &what, 1.0, None, &format!("Share of spending: {what}"));
    detail(ui, t, &format!("of {} {} in the last {} days", figure(total), unit.name(), usage.days));
    ui.add_space(t.space.stack);
    if slices.is_empty() {
        widgets::muted(ui, format!("Nothing was spent in the last {} days.", usage.days));
        return;
    }
    if numbers {
        let rows: Vec<Vec<String>> =
            slices.iter().map(|slice| vec![slice.label.clone(), figure(slice.value), percent(slice.value / total)]).collect();
        let first = if by == ShareBy::Models { "Model" } else { "Kind" };
        let amount = if unit == Unit::Credits { "Credits" } else { "Gems" };
        table(ui, t, "usage-share-numbers", &[first, amount, "Share"], &rows);
        return;
    }
    let beside = ui.available_width() >= DONUT + t.space.section + LEGEND_MIN;
    let legend = |ui: &mut Ui, hovered: Option<usize>| {
        ui.spacing_mut().item_spacing.y = t.space.tight;
        for (i, slice) in slices.iter().enumerate() {
            legend_row(ui, t, slice, slice.value / total, hovered == Some(i));
        }
    };
    if beside {
        ui.horizontal(|ui| {
            let hovered = donut(ui, t, &slices, unit.name());
            ui.add_space(t.space.section);
            ui.vertical(|ui| legend(ui, hovered));
        });
    } else {
        let hovered = donut(ui, t, &slices, unit.name());
        ui.add_space(t.space.item);
        legend(ui, hovered);
    }
}

/// One line of the donut's legend: a swatch, the label (cut to fit) and the share.
fn legend_row(ui: &mut Ui, t: &Tokens, slice: &Slice, share: f64, lit: bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), t.size.control_sm), Sense::hover());
    let painter = ui.painter();
    let dot = Rect::from_center_size(pos2(rect.left() + SWATCH / 2.0, rect.center().y), vec2(SWATCH, SWATCH));
    painter.rect_filled(dot, CornerRadius::same(SWATCH_RADIUS), slice.color);
    let ink = if lit { t.text.normal } else { t.text.muted };
    let number = painter.layout_no_wrap(percent(share), FontId::new(t.font.mono, FontFamily::Monospace), t.text.normal);
    let room = rect.width() - SWATCH - t.space.stack - number.size().x - t.space.item;
    let family = if lit { theme::semibold() } else { FontFamily::Proportional };
    let label = widgets::elided(ui, &slice.label, FontId::new(t.font.label, family), ink, room);
    let cut =
        label.size().x + 0.5 < ui.painter().layout_no_wrap(slice.label.clone(), FontId::new(t.font.label, FontFamily::Proportional), ink).size().x;
    painter.galley(pos2(dot.right() + t.space.stack, rect.center().y - label.size().y / 2.0), label, ink);
    painter.galley(pos2(rect.right() - number.size().x, rect.center().y - number.size().y / 2.0), number, t.text.normal);
    let name = format!("{}: {}", slice.label, percent(share));
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &name));
    if cut {
        let _ = response.on_hover_text(&slice.label);
    }
}

/// A donut (egui_plot has no pie): one thick, anti-aliased arc per slice with a small gap, the
/// total or the hovered share in the hole, and a tooltip per slice. Returns the hovered slice.
fn donut(ui: &mut Ui, t: &Tokens, slices: &[Slice], unit: &str) -> Option<usize> {
    let (rect, response) = ui.allocate_exact_size(vec2(DONUT, DONUT), Sense::hover());
    let thickness = DONUT * DONUT_BAND;
    let outer = DONUT / 2.0 - DONUT_GROW;
    let mid = outer - thickness / 2.0;
    let center = rect.center();
    let total: f64 = slices.iter().map(|slice| slice.value.max(0.0)).sum();
    let hovered = response.hover_pos().and_then(|pointer| {
        let offset = pointer - center;
        let distance = offset.length();
        if total <= 0.0 || distance < outer - thickness - 2.0 || distance > outer + DONUT_GROW {
            return None;
        }
        let angle = (offset.y.atan2(offset.x) + FRAC_PI_2).rem_euclid(TAU);
        let mut start = 0.0;
        slices.iter().position(|slice| {
            let sweep = (slice.value.max(0.0) / total) as f32 * TAU;
            let hit = (start..start + sweep).contains(&angle);
            start += sweep;
            hit
        })
    });
    let painter = ui.painter();
    if total <= 0.0 {
        painter.circle_stroke(center, mid, Stroke::new(thickness, t.line.divider));
    } else {
        let gap = if slices.len() > 1 { DONUT_GAP / mid } else { 0.0 };
        let mut start = 0.0;
        for (i, slice) in slices.iter().enumerate() {
            let sweep = (slice.value.max(0.0) / total) as f32 * TAU;
            if sweep > gap {
                let grow = if hovered == Some(i) { DONUT_GROW } else { 0.0 };
                let points = arc(center, mid + grow / 2.0, start + gap / 2.0, start + sweep - gap / 2.0);
                painter.add(Shape::line(points, Stroke::new(thickness + grow, slice.color)));
            }
            start += sweep;
        }
    }
    let (big, small) = match hovered.and_then(|i| slices.get(i)) {
        Some(slice) => (percent(slice.value / total), slice.label.clone()),
        None => (compact(total), unit.to_owned()),
    };
    let small = widgets::elided(ui, &small, FontId::new(t.font.caption, FontFamily::Proportional), t.text.faint, 2.0 * (mid - thickness / 2.0) - 8.0);
    painter.text(center - vec2(0.0, 1.0), Align2::CENTER_BOTTOM, big, FontId::new(t.font.display, theme::display()), t.text.normal);
    painter.galley(center + vec2(-small.size().x / 2.0, 2.0), small, t.text.faint);
    if let Some(slice) = hovered.and_then(|i| slices.get(i)) {
        tooltip(ui, &response, |ui| {
            ui.label(RichText::new(&slice.label).family(theme::semibold()).size(t.font.label).color(t.text.normal));
            ui.label(
                RichText::new(format!("{} {unit} · {}", figure(slice.value), percent(slice.value / total)))
                    .family(FontFamily::Monospace)
                    .size(t.font.mono)
                    .color(t.text.muted),
            );
        });
    }
    let parts: Vec<String> = slices.iter().map(|slice| format!("{} {}", slice.label, percent(slice.value / total.max(f64::MIN_POSITIVE)))).collect();
    let summary = format!("Donut chart: share of {} {unit}. {}.", figure(total), parts.join(", "));
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Image, true, &summary));
    hovered
}

fn tooltip(ui: &Ui, response: &Response, add: impl FnOnce(&mut Ui)) {
    let _ = egui::Tooltip::always_open(ui.ctx().clone(), response.layer_id, response.id, PopupAnchor::Pointer).gap(TOOLTIP_GAP).show(add);
}

// --- Spending per day ----------------------------------------------------------------------------

fn per_day_card(app: &mut App, ui: &mut Ui, t: &Tokens, usage: &Usage) {
    let weekly = usage.days > WEEKLY_ABOVE;
    let title = if weekly { "Spending per week" } else { "Spending per day" };
    let any_gems = usage.report.total.gems > 0.0;
    let unit = if any_gems { app.stats.unit } else { Unit::Credits };
    let numbers = card_title(ui, t, &mut app.stats.numbers, Card::PerDay, title, PER_DAY_HELP, usage.report.total.jobs > 0);
    let total: f64 = usage.buckets.iter().map(|bucket| bucket.total(unit)).sum();
    let busiest = usage.buckets.iter().filter(|bucket| bucket.total(unit) > 0.0).max_by(|a, b| a.total(unit).total_cmp(&b.total(unit)));
    let mut line = format!("{} in the last {} days", unit.name(), usage.days);
    if let Some(busiest) = busiest {
        line.push_str(&format!(" · most on {} ({})", busiest.title(), figure(busiest.total(unit))));
    }
    big_value(ui, t, &figure(total), 1.0, None, &format!("{title}: {} {} in the last {} days", figure(total), unit.name(), usage.days));
    detail(ui, t, &line);
    ui.add_space(t.space.stack);
    if usage.report.total.jobs == 0 {
        widgets::muted(ui, format!("Nothing was spent in the last {} days. Generated images show up here by day and model.", usage.days));
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = t.space.inline;
        if any_gems {
            for (choice_unit, label) in [(Unit::Credits, "Credits"), (Unit::Gems, "Gems")] {
                let name = format!("Spending per day in {}", choice_unit.name());
                if choice(ui, label, &name, unit == choice_unit) {
                    app.stats.unit = choice_unit;
                }
            }
            ui.add_space(t.space.section);
        }
        for (i, series) in usage.series.iter().enumerate() {
            if usage.buckets.iter().all(|bucket| bucket.values(unit).get(i).copied().unwrap_or(0.0) <= 0.0) {
                continue;
            }
            let shown = !app.stats.hidden.contains(&series.label);
            if legend_chip(ui, t, series_color(series.color), &series.label, shown).clicked() {
                if shown {
                    app.stats.hidden.insert(series.label.clone());
                } else {
                    app.stats.hidden.remove(&series.label);
                }
            }
        }
    });
    ui.add_space(t.space.stack);
    if numbers {
        let rows: Vec<Vec<String>> = usage
            .buckets
            .iter()
            .rev()
            .filter(|bucket| bucket.jobs > 0)
            .map(|bucket| {
                let top = bucket
                    .values(unit)
                    .iter()
                    .enumerate()
                    .filter(|(_, value)| **value > 0.0)
                    .max_by(|a, b| a.1.total_cmp(b.1))
                    .and_then(|(i, _)| usage.series.get(i))
                    .map_or_else(|| "—".to_owned(), |series| series.label.clone());
                vec![
                    bucket.title(),
                    figure(bucket.total(Unit::Credits)),
                    figure(bucket.total(Unit::Gems)),
                    bucket.images.to_string(),
                    bucket.jobs.to_string(),
                    top,
                ]
            })
            .collect();
        let first = if weekly { "Week" } else { "Day" };
        table(ui, t, "usage-per-day-numbers", &[first, "Credits", "Gems", "Images", "Jobs", "Top model"], &rows);
    } else {
        per_day_chart(ui, t, usage, unit, &app.stats.hidden);
    }
}

fn per_day_chart(ui: &mut Ui, t: &Tokens, usage: &Usage, unit: Unit, hidden: &BTreeSet<String>) {
    let ct = ChartTheme::new(t);
    let shown = |series: usize| usage.series.get(series).is_some_and(|series| !hidden.contains(&series.label));
    let count = usage.series.len();
    let mut segments = Vec::new();
    let mut max_total: f64 = 0.0;
    for bucket in &usage.buckets {
        let values = bucket.values(unit);
        let top = (0..count).rev().find(|series| shown(*series) && values.get(*series).copied().unwrap_or(0.0) > 0.0);
        let mut base = 0.0;
        for (series, value) in values.iter().enumerate() {
            if !shown(series) || *value <= 0.0 {
                continue;
            }
            let color = usage.series.get(series).map_or(ct.muted, |series| series_color(series.color));
            segments.push(Segment {
                at: bucket.center(),
                thickness: bucket.days() * BAR_SHARE,
                from: base,
                to: base + value,
                round: Some(series) == top,
                color,
            });
            base += value;
        }
        max_total = max_total.max(base);
    }
    let scale = NiceScale::new(max_total, 4);
    let x_range = match (usage.buckets.first(), usage.buckets.last()) {
        (Some(first), Some(last)) => [day_x(first.start) - 0.5, day_x(last.end) + 0.5],
        _ => [0.0, 1.0],
    };
    let label_gap = if usage.days > WEEKLY_ABOVE { DATE_LABEL_GAP_YEAR } else { DATE_LABEL_GAP };
    let plot = dashboard_plot("usage-per-day", &ct, PER_DAY_HEIGHT)
        .x_grid_spacer(move |input| date_marks(&input, label_gap))
        .y_grid_spacer(move |input| scale.marks(&input))
        .custom_x_axes(vec![AxisHints::new_x().formatter(date_tick).tick_label_color(ct.faint).tick_label_font(ct.tick.clone())])
        .custom_y_axes(vec![value_axis(&ct)]);
    let result = plot.show(ui, |plot_ui| {
        plot_ui.set_plot_bounds(PlotBounds::from_min_max([x_range[0], 0.0], [x_range[1], scale.top * HEADROOM]));
        let pointer = plot_ui.response().hovered().then(|| plot_ui.pointer_coordinate()).flatten();
        let hovered = pointer
            .and_then(|pointer| usage.buckets.iter().position(|bucket| (day_x(bucket.start) - 0.5..day_x(bucket.end) + 0.5).contains(&pointer.x)));
        if let Some(bucket) = hovered.and_then(|i| usage.buckets.get(i)) {
            plot_ui.span(Span::new("", day_x(bucket.start) - 0.5..=day_x(bucket.end) + 0.5).fill(ct.hover).border_width(0.0));
        }
        plot_ui.add(RoundedBars::new("usage-per-day-bars", segments, false));
        plot_ui.hline(HLine::new("", 0.0).color(ct.axis).width(HAIRLINE));
        hovered
    });
    let response = result.response;
    if let Some(bucket) = result.inner.and_then(|i| usage.buckets.get(i)) {
        tooltip(ui, &response, |ui| {
            ui.label(RichText::new(bucket.title()).family(theme::semibold()).size(t.font.label).color(t.text.normal));
            let values = bucket.values(unit);
            let mut rows: Vec<(usize, f64)> = values.iter().copied().enumerate().filter(|(series, value)| shown(*series) && *value > 0.0).collect();
            rows.sort_by(|a, b| b.1.total_cmp(&a.1));
            let total: f64 = rows.iter().map(|(_, value)| value).sum();
            ui.label(RichText::new(format!("{} {}", figure(total), unit.name())).family(FontFamily::Monospace).size(t.font.mono).color(t.text.muted));
            if !rows.is_empty() {
                ui.add_space(t.space.inline);
                egui::Grid::new("usage-per-day-tooltip").num_columns(2).spacing(vec2(t.space.section, t.space.tight)).show(ui, |ui| {
                    for (series, value) in rows {
                        let Some(series) = usage.series.get(series) else { continue };
                        ui.horizontal(|ui| {
                            swatch(ui, series_color(series.color));
                            ui.label(RichText::new(&series.label).size(t.font.label).color(t.text.normal));
                        });
                        ui.label(RichText::new(figure(value)).family(FontFamily::Monospace).size(t.font.mono).color(t.text.muted));
                        ui.end_row();
                    }
                });
            }
            ui.add_space(t.space.inline);
            ui.label(
                RichText::new(format!("{} · {}", plural(bucket.images, "image", "images"), plural(bucket.jobs, "job", "jobs")))
                    .size(t.font.caption)
                    .color(t.text.faint),
            );
        });
    }
    let per = if usage.days > WEEKLY_ABOVE { "week" } else { "day" };
    let shown_total =
        |bucket: &Bucket| -> f64 { bucket.values(unit).iter().enumerate().filter(|(series, _)| shown(*series)).map(|(_, value)| value).sum() };
    let total: f64 = usage.buckets.iter().map(shown_total).sum();
    let mut summary = format!("Bar chart: {} per {per} by model, last {} days, {} in all", unit.name(), usage.days, figure(total));
    if let Some(busiest) = usage.buckets.iter().filter(|bucket| shown_total(bucket) > 0.0).max_by(|a, b| shown_total(a).total_cmp(&shown_total(b))) {
        summary.push_str(&format!(", most on {} ({})", busiest.title(), figure(shown_total(busiest))));
    }
    if !hidden.is_empty() {
        summary.push_str(&format!("; hidden: {}", hidden.iter().cloned().collect::<Vec<_>>().join(", ")));
    }
    summary.push('.');
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Image, true, &summary));
}

// --- Top models ----------------------------------------------------------------------------------

fn top_card(app: &mut App, ui: &mut Ui, t: &Tokens, usage: &Usage) {
    let report = &usage.report;
    let numbers = card_title(ui, t, &mut app.stats.numbers, Card::Top, "Top models", TOP_HELP, !report.by_model.is_empty());
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t.space.inline;
        for (rank, label, name) in [
            (Rank::Credits, "Credits", "Rank models by credits"),
            (Rank::Images, "Images", "Rank models by images"),
            (Rank::PerImage, "Per image", "Rank models by cost per image"),
        ] {
            if choice(ui, label, name, app.stats.rank == rank) {
                app.stats.rank = rank;
            }
        }
    });
    ui.add_space(t.space.stack);
    let rank = app.stats.rank;
    let per_image = |row: &UsageRow| if row.images > 0 { row.credits / row.images as f64 } else { 0.0 };
    let measure = |row: &UsageRow| match rank {
        Rank::Credits => row.credits,
        Rank::Images => row.images as f64,
        Rank::PerImage => per_image(row),
    };
    let mut ranked: Vec<&UsageRow> = report.by_model.iter().filter(|row| measure(row) > 0.0).collect();
    ranked.sort_by(|a, b| measure(b).total_cmp(&measure(a)));
    match ranked.first() {
        Some(best) => {
            let label = model_label(&best.key);
            let line = format!(
                "{} credits · {} · {} credits per image",
                figure(best.credits),
                plural(best.images, "image", "images"),
                figure(per_image(best))
            );
            let room = ui.available_width();
            let font = FontId::new(t.font.display, theme::display());
            let galley = widgets::elided(ui, &label, font, t.text.normal, room);
            let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
            ui.painter().galley(rect.min, galley, t.text.normal);
            let name = format!("Top model: {label}, {line}");
            response.widget_info(|| WidgetInfo::labeled(egui::Role::Label, true, &name));
            detail(ui, t, &line);
        }
        None => {
            big_value(ui, t, "—", 1.0, None, "Top model: none");
            detail(ui, t, &format!("nothing spent in the last {} days", usage.days));
        }
    }
    ui.add_space(t.space.stack);
    if report.by_model.is_empty() {
        widgets::muted(ui, format!("Nothing was spent in the last {} days.", usage.days));
        return;
    }
    if numbers {
        let mut rows: Vec<&UsageRow> = report.by_model.iter().collect();
        rows.sort_by(|a, b| measure(b).total_cmp(&measure(a)));
        let rows: Vec<Vec<String>> = rows
            .iter()
            .map(|row| {
                let each = if row.images > 0 { figure(per_image(row)) } else { "—".to_owned() };
                vec![model_label(&row.key), row.images.to_string(), figure(row.credits), figure(row.gems), each, row.jobs.to_string()]
            })
            .collect();
        table(ui, t, "usage-top-numbers", &["Model", "Images", "Credits", "Gems", "Per image", "Jobs"], &rows);
        return;
    }
    if ranked.is_empty() {
        widgets::muted(ui, "No model made images in this range.");
        return;
    }
    let other = usage.series.iter().find(|series| series.label == "Other models").map(|series| series.color);
    let rows: Vec<HBar> = ranked
        .iter()
        .take(BAR_ROWS)
        .map(|row| {
            let color = usage
                .index
                .get(&row.key)
                .and_then(|index| usage.series.get(*index))
                .map(|series| series.color)
                .or(other)
                .map_or(t.accent.solid, series_color);
            let value = measure(row);
            let text = if rank == Rank::Images { figure(value) } else { compact_figure(value) };
            HBar { label: model_label(&row.key), value, color, text }
        })
        .collect();
    let what = match rank {
        Rank::Credits => "credits per model",
        Rank::Images => "images per model",
        Rank::PerImage => "credits per image, per model",
    };
    let hovered = hbars(ui, t, "usage-top", &rows, what);
    if let Some((response, index)) = hovered
        && let Some(row) = ranked.get(index)
    {
        tooltip(ui, &response, |ui| {
            ui.label(RichText::new(model_label(&row.key)).family(theme::semibold()).size(t.font.label).color(t.text.normal));
            for line in [
                format!("{} credits{}", figure(row.credits), if row.gems > 0.0 { format!(" · {} gems", figure(row.gems)) } else { String::new() }),
                format!("{} · {}", plural(row.images, "image", "images"), plural(row.jobs, "job", "jobs")),
                format!("{} credits per image", figure(per_image(row))),
            ] {
                ui.label(RichText::new(line).family(FontFamily::Monospace).size(t.font.mono).color(t.text.muted));
            }
        });
    }
}

/// A bar's number: compact from 10,000 on ("12.5k"), else the figure.
fn compact_figure(value: f64) -> String {
    if value >= 1e4 { compact((value / 100.0).round() * 100.0) } else { figure(value) }
}

// --- Claude --------------------------------------------------------------------------------------

fn claude_card(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let claude = app.session.claude();
    let spends: Vec<FeatureSpend> = claude.by_feature.iter().copied().filter(|spend| spend.answers > 0).collect();
    let total = claude.cost_usd;
    let answers: u32 = spends.iter().map(|spend| spend.answers).sum();
    let numbers = card_title(ui, t, &mut app.stats.numbers, Card::Claude, "Claude this session", CLAUDE_HELP, !spends.is_empty());
    let line = if answers > 0 {
        format!("{} · paid through your Claude plan", plural(u64::from(answers), "answer", "answers"))
    } else {
        "paid through your Claude plan, not with credits".to_owned()
    };
    big_value(ui, t, &usd(total), 1.0, None, &format!("Claude this session: {}", usd(total)));
    detail(ui, t, &line);
    ui.add_space(t.space.stack);
    if spends.is_empty() {
        widgets::muted(ui, "No Claude answers yet this session. What each feature costs shows up here.");
        return;
    }
    let mut ranked = spends.clone();
    ranked.sort_by(|a, b| b.cost_usd.total_cmp(&a.cost_usd));
    if numbers {
        let rows: Vec<Vec<String>> = ranked
            .iter()
            .map(|spend| {
                let each = spend.cost_usd / f64::from(spend.answers.max(1));
                vec![
                    spend.task.label().to_owned(),
                    spend.answers.to_string(),
                    usd(spend.cost_usd),
                    usd(each),
                    percent(spend.cost_usd / total.max(f64::MIN_POSITIVE)),
                ]
            })
            .collect();
        table(ui, t, "usage-claude-numbers", &["Feature", "Answers", "Cost", "Per answer", "Share"], &rows);
        return;
    }
    let color = t.fx.brand[1];
    let rows: Vec<HBar> =
        ranked.iter().map(|spend| HBar { label: spend.task.label().to_owned(), value: spend.cost_usd, color, text: usd(spend.cost_usd) }).collect();
    if let Some((response, index)) = hbars(ui, t, "usage-claude", &rows, "US dollars per Claude feature")
        && let Some(spend) = ranked.get(index)
    {
        tooltip(ui, &response, |ui| {
            ui.label(RichText::new(spend.task.label()).family(theme::semibold()).size(t.font.label).color(t.text.normal));
            ui.label(RichText::new(spend.task.help()).size(t.font.caption).color(t.text.faint));
            let each = spend.cost_usd / f64::from(spend.answers.max(1));
            for line in [usd(spend.cost_usd), format!("{} · {} each", plural(u64::from(spend.answers), "answer", "answers"), usd(each))] {
                ui.label(RichText::new(line).family(FontFamily::Monospace).size(t.font.mono).color(t.text.muted));
            }
        });
    }
}

// --- Charts --------------------------------------------------------------------------------------

/// The chart colours and fonts, from the theme tokens.
struct ChartTheme {
    muted: Color32,
    faint: Color32,
    grid: Color32,
    axis: Color32,
    hover: Color32,
    card: Color32,
    tick: FontId,
    label: FontId,
}

impl ChartTheme {
    fn new(t: &Tokens) -> Self {
        Self {
            muted: t.text.muted,
            faint: t.text.faint,
            grid: t.line.divider,
            axis: t.line.control_edge,
            hover: t.state.hover,
            card: t.surface.raised,
            tick: FontId::new(t.font.caption, FontFamily::Monospace),
            label: FontId::new(t.font.label, FontFamily::Proportional),
        }
    }
}

/// A dashboard chart: nothing pans or zooms (the page scrolls over it), no built-in hover, no
/// frame, horizontal grid lines only.
fn dashboard_plot<'a>(id: &'a str, ct: &ChartTheme, height: f32) -> Plot<'a> {
    Plot::new(id)
        .height(height)
        .allow_drag(false)
        .allow_zoom(false)
        .allow_scroll(false)
        .allow_boxed_zoom(false)
        .allow_double_click_reset(false)
        .allow_axis_zoom_drag(false)
        .sense(Sense::hover())
        .show_x(false)
        .show_y(false)
        .show_background(false)
        .show_grid([false, true])
        .grid_color(ct.grid)
        .grid_fade(0.0)
}

/// The value axis left of a chart: compact numbers in the mono face.
fn value_axis<'a>(ct: &ChartTheme) -> AxisHints<'a> {
    AxisHints::new_y().formatter(|mark, _| compact(mark.value)).min_thickness(Y_GUTTER).tick_label_color(ct.faint).tick_label_font(ct.tick.clone())
}

/// One row of a horizontal bar chart.
struct HBar {
    label: String,
    value: f64,
    color: Color32,
    /// The number printed after the bar.
    text: String,
}

/// Horizontal bars, largest on top, names on the left (cut to fit; the table has them whole) and
/// the number after each bar. Returns the plot's response and the hovered row.
fn hbars(ui: &mut Ui, t: &Tokens, id: &str, rows: &[HBar], what: &str) -> Option<(Response, usize)> {
    let ct = ChartTheme::new(t);
    let count = rows.len().max(1);
    let max = rows.iter().map(|row| row.value).fold(0.0, f64::max);
    let max = if max > 0.0 { max } else { 1.0 };
    let width = |ui: &Ui, text: &str, font: &FontId| ui.painter().layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER).size().x;
    let (least, most, pad) = NAME_GUTTER;
    let widest = rows.iter().map(|row| width(ui, &row.label, &ct.label)).fold(0.0, f32::max);
    let gutter = (widest + pad).clamp(least, most.min(ui.available_width() * 0.4).max(least));
    let names: Vec<String> = rows.iter().map(|row| cut_to(ui, &row.label, &ct.label, gutter - pad)).collect();
    // Room right of the longest bar for its number.
    let data_px = (ui.available_width() - gutter).max(1.0);
    let text_px = rows.iter().map(|row| width(ui, &row.text, &ct.tick)).fold(0.0, f32::max) + 2.0 * VALUE_GAP;
    let room = text_px.min(data_px * 0.5);
    let x_max = max * f64::from(data_px / (data_px - room).max(1.0));
    let nudge = x_max * f64::from(VALUE_GAP / data_px);
    let y_of = move |i: usize| (count - 1 - i) as f64;
    let segments: Vec<Segment> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| row.value > 0.0)
        .map(|(i, row)| Segment { at: y_of(i), thickness: BAR_THICKNESS, from: 0.0, to: row.value, round: true, color: row.color })
        .collect();
    let y_axis = AxisHints::new_y()
        .formatter(move |mark, _| {
            let index = count as f64 - 1.0 - mark.value;
            if (index - index.round()).abs() > 1e-6 || index < -0.5 {
                return String::new();
            }
            names.get(index.round() as usize).cloned().unwrap_or_default()
        })
        .label_spacing(8.0..=10.0)
        .min_thickness(gutter)
        .tick_label_color(ct.muted)
        .tick_label_font(ct.label.clone());
    let plot = dashboard_plot(id, &ct, BAR_ROW * count as f32 + BAR_PAD)
        .show_grid(false)
        .show_axes([false, true])
        .y_grid_spacer(|input| {
            let (low, high) = input.bounds;
            (low.ceil() as i64..=high.floor() as i64).map(|i| GridMark { value: i as f64, step_size: 1.0 }).collect()
        })
        .custom_y_axes(vec![y_axis]);
    let result = plot.show(ui, |plot_ui| {
        plot_ui.set_plot_bounds(PlotBounds::from_min_max([0.0, -0.5], [x_max, count as f64 - 0.5]));
        let pointer = plot_ui.response().hovered().then(|| plot_ui.pointer_coordinate()).flatten();
        let hovered = pointer.and_then(|pointer| {
            let row = (count as f64 - 1.0 - pointer.y).round();
            (row >= 0.0 && (row as usize) < rows.len()).then_some(row as usize)
        });
        if let Some(i) = hovered {
            plot_ui.span(Span::new("", y_of(i) - 0.5..=y_of(i) + 0.5).axis(Axis::Y).fill(ct.hover).border_width(0.0));
        }
        plot_ui.add(RoundedBars::new(id, segments, true));
        for (i, row) in rows.iter().enumerate() {
            let text = RichText::new(&row.text).font(ct.tick.clone());
            plot_ui.text(Text::new("", PlotPoint::new(row.value + nudge, y_of(i)), text).color(ct.muted).anchor(Align2::LEFT_CENTER));
        }
        hovered
    });
    let summary = format!("Bar chart: {what}. {}.", rows.iter().map(|row| format!("{} {}", row.label, row.text)).collect::<Vec<_>>().join(", "));
    let response = result.response;
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Image, true, &summary));
    result.inner.map(|index| (response, index))
}

/// `text` cut with "…" to at most `room` points.
fn cut_to(ui: &Ui, text: &str, font: &FontId, room: f32) -> String {
    let fits = |candidate: &str| ui.painter().layout_no_wrap(candidate.to_owned(), font.clone(), Color32::PLACEHOLDER).size().x <= room;
    if fits(text) {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut keep = chars.len();
    while keep > 1 {
        keep -= 1;
        let candidate: String = chars[..keep].iter().collect::<String>().trim_end().to_owned() + "…";
        if fits(&candidate) {
            return candidate;
        }
    }
    "…".to_owned()
}

/// One bar or stacked part, in plot units: `at` is the centre on the category axis, `from..to`
/// the value range.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Segment {
    at: f64,
    thickness: f64,
    from: f64,
    to: f64,
    /// Round the free end (the topmost part of a stack).
    round: bool,
    color: Color32,
}

/// Bars with a rounded free end (egui_plot's `BarChart` draws square corners), vertical or
/// horizontal, with a hairline gap between stacked parts.
struct RoundedBars {
    base: PlotItemBase,
    segments: Vec<Segment>,
    horizontal: bool,
}

impl RoundedBars {
    fn new(name: &str, segments: Vec<Segment>, horizontal: bool) -> Self {
        Self { base: PlotItemBase::new(name.to_owned()), segments, horizontal }
    }

    fn rect(&self, segment: &Segment, transform: &PlotTransform) -> Rect {
        let half = segment.thickness / 2.0;
        let (a, b) = if self.horizontal {
            (PlotPoint::new(segment.from, segment.at - half), PlotPoint::new(segment.to, segment.at + half))
        } else {
            (PlotPoint::new(segment.at - half, segment.from), PlotPoint::new(segment.at + half, segment.to))
        };
        let mut rect = transform.rect_from_values(&a, &b);
        if segment.from > 0.0 {
            if self.horizontal {
                rect.min.x += STACK_GAP;
            } else {
                rect.max.y -= STACK_GAP;
            }
        }
        rect
    }
}

impl PlotItem for RoundedBars {
    fn shapes(&self, _ui: &Ui, transform: &PlotTransform, shapes: &mut Vec<Shape>) {
        for segment in &self.segments {
            let rect = self.rect(segment, transform);
            if rect.width() <= 0.0 || rect.height() <= 0.0 {
                continue;
            }
            let (across, along) = if self.horizontal { (rect.height(), rect.width()) } else { (rect.width(), rect.height()) };
            let r = if segment.round { BAR_RADIUS.min(across / 2.0).min(along) as u8 } else { 0 };
            let corners = if self.horizontal { CornerRadius { nw: 0, ne: r, sw: 0, se: r } } else { CornerRadius { nw: r, ne: r, sw: 0, se: 0 } };
            shapes.push(Shape::Rect(RectShape::filled(rect, corners, segment.color)));
        }
    }

    fn initialize(&mut self, _x_range: RangeInclusive<f64>) {}

    fn color(&self) -> Color32 {
        self.segments.first().map_or(Color32::TRANSPARENT, |segment| segment.color)
    }

    fn geometry(&self) -> PlotGeometry<'_> {
        // The page finds the hovered bar itself (a column or a row); no built-in hover.
        PlotGeometry::None
    }

    fn bounds(&self) -> PlotBounds {
        let mut bounds = PlotBounds::NOTHING;
        for segment in &self.segments {
            let half = segment.thickness / 2.0;
            let (a, b) = if self.horizontal {
                (PlotPoint::new(segment.from, segment.at - half), PlotPoint::new(segment.to, segment.at + half))
            } else {
                (PlotPoint::new(segment.at - half, segment.from), PlotPoint::new(segment.at + half, segment.to))
            };
            bounds.extend_with(&a);
            bounds.extend_with(&b);
        }
        bounds
    }

    fn base(&self) -> &PlotItemBase {
        &self.base
    }

    fn base_mut(&mut self) -> &mut PlotItemBase {
        &mut self.base
    }
}

/// The area under a line, fading from `color` at the line to transparent at zero (`Line::fill`
/// has one flat alpha only).
struct GradientArea {
    base: PlotItemBase,
    points: Vec<PlotPoint>,
    color: Color32,
    /// Opacity right under the line.
    strength: f32,
}

impl GradientArea {
    fn new(points: Vec<PlotPoint>, color: Color32, strength: f32) -> Self {
        Self { base: PlotItemBase::new(String::new()), points, color, strength }
    }
}

impl PlotItem for GradientArea {
    fn shapes(&self, _ui: &Ui, transform: &PlotTransform, shapes: &mut Vec<Shape>) {
        if self.points.len() < 2 {
            return;
        }
        let top = fade(self.color, self.strength);
        let bottom = fade(self.color, 0.0);
        let base_y = transform.position_from_point_y(0.0);
        let mut mesh = Mesh::default();
        for (i, point) in self.points.iter().enumerate() {
            let pos = transform.position_from_point(point);
            mesh.colored_vertex(pos, top);
            mesh.colored_vertex(pos2(pos.x, base_y), bottom);
            if i > 0 {
                let n = (2 * i) as u32;
                mesh.add_triangle(n - 2, n - 1, n);
                mesh.add_triangle(n - 1, n, n + 1);
            }
        }
        shapes.push(Shape::mesh(mesh));
    }

    fn initialize(&mut self, _x_range: RangeInclusive<f64>) {}

    fn color(&self) -> Color32 {
        self.color
    }

    fn geometry(&self) -> PlotGeometry<'_> {
        PlotGeometry::None
    }

    fn bounds(&self) -> PlotBounds {
        let mut bounds = PlotBounds::NOTHING;
        for point in &self.points {
            bounds.extend_with(point);
        }
        bounds.extend_with_y(0.0);
        bounds
    }

    fn base(&self) -> &PlotItemBase {
        &self.base
    }

    fn base_mut(&mut self) -> &mut PlotItemBase {
        &mut self.base
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    #[test]
    fn a_budget_month_runs_from_its_start_day_to_the_day_before_the_next() {
        assert_eq!(superimage_engine::budget_month(date(2026, 12, 2), 1), (date(2026, 12, 1), date(2026, 12, 31)));
        assert_eq!(
            superimage_engine::budget_month(date(2026, 12, 2), 15),
            (date(2026, 11, 15), date(2026, 12, 14)),
            "before the start day: last month's period"
        );
        assert_eq!(superimage_engine::budget_month(date(2026, 12, 20), 15), (date(2026, 12, 15), date(2027, 1, 14)));
        assert_eq!(
            superimage_engine::budget_month(date(2027, 2, 28), 31),
            (date(2027, 2, 28), date(2027, 3, 30)),
            "a short month starts on its last day"
        );
        assert_eq!(superimage_engine::budget_month(date(2027, 1, 30), 31), (date(2026, 12, 31), date(2027, 1, 30)));
    }

    #[test]
    fn figures_group_thousands_and_drop_trailing_zeros() {
        assert_eq!(figure(12_480.0), "12,480");
        assert_eq!(figure(1_234_567.5), "1,234,567.5");
        assert_eq!(figure(15.40), "15.4");
        assert_eq!(figure(0.25), "0.25");
        assert_eq!(figure(999.999), "1,000");
        assert_eq!(figure(-3.0), "-3");
        assert_eq!(compact(1250.0), "1.25k");
        assert_eq!(compact(950.0), "950");
    }

    #[test]
    fn the_tint_follows_the_share_of_the_limit() {
        let t = Tokens::resolve(theme::Mode::Dark, theme::Density::Compact, false);
        let tints: Vec<Color32> = [0.5, 0.75, 0.89, 0.9, 1.0, 1.4].iter().map(|share| level_color(&t, *share)).collect();
        assert_eq!(tints[0], t.accent.solid);
        assert_eq!(tints[1], t.status.warn.fg, "amber from 75 %");
        assert_eq!(tints[2], tints[1]);
        assert!(tints[3] != tints[1] && tints[3] != tints[4], "orange from 90 %, between amber and red");
        assert_eq!(tints[4], t.status.bad.fg, "red from 100 %");
        assert_eq!(tints[5], tints[4]);
    }

    #[test]
    fn a_projection_waits_for_part_of_the_period_and_follows_the_pace() {
        let limit = Limit { name: "Credits today", unit: "credits", used: 300.0, limit: 500.0, resets: Resets::Midnight };
        let early = NaiveTime::from_hms_opt(1, 0, 0).unwrap();
        let noon = NaiveTime::from_hms_opt(12, 0, 0).unwrap();
        assert_eq!(limit.projected(early), None, "too early in the day");
        assert_eq!(limit.projected(noon), Some(600.0), "half the day, half the spending");
        let reached = limit.reached_at(noon).unwrap();
        assert_eq!(reached, NaiveTime::from_hms_opt(20, 0, 0).unwrap(), "500 at 25 an hour");
        let session = Limit { resets: Resets::AppStart, ..limit };
        assert_eq!(session.projected(noon), None, "a session has no end to project to");

        let month = Month { first: date(2026, 11, 1), last: date(2026, 11, 30), per_day: vec![10.0; 10], limit: None, recent_per_day: Some(50.0) };
        let own = month.projected(0.0).unwrap_or_default();
        assert!((own - 100.0 / 9.0 * 30.0).abs() < 1e-9, "after a week, the month's own pace: nine full days and the start of the tenth");
        let early = Month { per_day: vec![10.0, 10.0], recent_per_day: Some(20.0), ..month };
        assert_eq!(early.projected(0.5), Some(20.0 + 20.0 * 28.5), "in the first week, the recent pace for the days left");
        let first_day = Month { per_day: vec![10.0], recent_per_day: None, ..early };
        assert_eq!(first_day.projected(0.5), None, "without a recent pace, not before a full day");
    }

    #[test]
    fn cards_share_a_line_while_each_keeps_its_least_width() {
        assert_eq!(arrange(1000.0, 10.0, &[1.0, 1.0, 1.0], 300.0), vec![vec![0, 1, 2]]);
        assert_eq!(arrange(720.0, 10.0, &[1.0; 4], 168.0), vec![vec![0, 1, 2, 3]]);
        assert_eq!(arrange(600.0, 10.0, &[1.0; 4], 168.0), vec![vec![0, 1], vec![2, 3]], "four become two and two");
        assert_eq!(arrange(300.0, 10.0, &[1.0; 4], 168.0), vec![vec![0], vec![1], vec![2], vec![3]]);
        assert_eq!(arrange(700.0, 10.0, &[2.0, 1.0], 340.0), vec![vec![0], vec![1]], "the narrow one would get less than its least");
    }

    #[test]
    fn a_column_of_figures_gets_one_number_of_decimals() {
        let column = ["384", "173.5", "1,204", "—", "12.25"];
        let decimals = column.iter().map(|cell| decimals_of(cell)).max().unwrap_or(0);
        let shown: Vec<String> = column.iter().map(|cell| with_decimals(cell, decimals)).collect();
        assert_eq!(shown, ["384.00", "173.50", "1,204.00", "—", "12.25"]);
        let points: Vec<Option<usize>> =
            shown.iter().filter(|cell| cell.as_str() != "—").map(|cell| cell.len().checked_sub(cell.find('.')?)).collect();
        assert!(points.windows(2).all(|pair| pair[0] == pair[1]), "right-aligned, the decimal points line up: {points:?}");
        assert_eq!(with_decimals("$0.13", 3), "$0.13", "money keeps its own format");
        assert_eq!(with_decimals("77 %", 1), "77 %");
    }

    #[test]
    fn lines_of_cards_share_their_column_edges() {
        let (width, gap) = (1500.0, 12.0);
        let third = 2.0 * (span_width(width, gap, 3.0, 1.0) + gap);
        let beside_wide = span_width(width, gap, 3.0, 2.0) + gap;
        assert!((third - beside_wide).abs() < 1e-3, "the card beside a double one starts where the third of three does");
        let line = span_width(width, gap, 3.0, 2.0) + gap + span_width(width, gap, 3.0, 1.0);
        assert!((line - width).abs() < 1e-3, "a line of cards still fills the width");
        let halves = 2.0 * span_width(width, gap, 2.0, 1.0) + gap;
        assert!((halves - width).abs() < 1e-3);
    }

    #[test]
    fn weekly_buckets_are_cut_back_from_today_and_hold_every_day() {
        let report = UsageReport {
            by_day_model: vec![
                superimage_core::library::DayModelRow {
                    day: "2026-11-01".into(),
                    model: "A".into(),
                    credits: 4.0,
                    images: 1,
                    jobs: 1,
                    ..Default::default()
                },
                superimage_core::library::DayModelRow {
                    day: "2026-12-02".into(),
                    model: "B".into(),
                    credits: 6.0,
                    images: 2,
                    jobs: 1,
                    ..Default::default()
                },
            ],
            by_model: vec![
                UsageRow { key: "B".into(), credits: 6.0, ..Default::default() },
                UsageRow { key: "A".into(), credits: 4.0, ..Default::default() },
            ],
            ..Default::default()
        };
        let (series, index) = series(&report);
        let today = date(2026, 12, 2);
        let buckets = buckets(&report, &index, series.len(), 365, today);
        assert_eq!(buckets.last().map(|bucket| (bucket.start, bucket.end)), Some((date(2026, 11, 26), today)));
        assert!(buckets.iter().skip(1).all(|bucket| bucket.days() == 7.0), "only the oldest week may be partial");
        let days: f64 = buckets.iter().map(Bucket::days).sum();
        assert_eq!(days, 365.0);
        let credits: f64 = buckets.iter().map(|bucket| bucket.total(Unit::Credits)).sum();
        assert_eq!(credits, 10.0, "every spend lands in a bucket");
        assert_eq!(buckets.last().map(|bucket| bucket.credits.clone()), Some(vec![6.0, 0.0]), "B is the first series: it spent most");
    }

    #[test]
    fn models_past_the_palette_share_the_last_colour() {
        let by_model: Vec<UsageRow> =
            (0..11).map(|i| UsageRow { key: format!("M{i}"), credits: 100.0 - f64::from(i), ..Default::default() }).collect();
        let (series, index) = series(&UsageReport { by_model, ..Default::default() });
        assert_eq!(series.len(), MAX_SERIES);
        assert_eq!(series.last().map(|series| series.label.as_str()), Some("Other models"));
        assert_eq!(index.get("M6"), Some(&6));
        assert_eq!(index.get("M7"), Some(&(MAX_SERIES - 1)));
        assert_eq!(index.get("M10"), Some(&(MAX_SERIES - 1)));
    }
}
