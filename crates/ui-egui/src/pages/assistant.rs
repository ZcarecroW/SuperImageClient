//! The Claude page: the Claude features that need room of their own, one tab each (ideas,
//! storyboard, model advisor, creative director, auto-tagging).
//!
//! The page opens on a start page with one card per feature: what it is good for, a small
//! painted example of its result, what it costs, and "Try it", which opens the feature with
//! example input filled in (nothing runs until its own button is pressed). Inside a feature,
//! "What is this?" leads back to its card.
//!
//! Every tab runs an engine command (`claude.*`); the answers land in the session's Claude state
//! and are drawn from there, so a result stays when the page is left and opened again. A tab whose
//! feature is switched off says why and links to Settings → Claude.

use egui::emath::TSTransform;
use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Mesh, Painter, Rect, RichText, Sense, Stroke, StrokeKind, Ui, UiBuilder,
    pos2, vec2,
};
use serde_json::{Value, json};
use superimage_claude::StreamEvent;
use superimage_claude::tasks::PromptIdea;
use superimage_core::{ClaudeTask, Estimate, ImageId, LibraryQuery, Model};
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskKind};

use super::settings::{Section, banner};
use crate::app::{App, Page};
use crate::fx::depth::{lerp_shadows, paint_shadows};
use crate::fx::foundations::{fade, mix_oklab};
use crate::fx::gradients::animate_state;
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// The widest the page content grows.
const CONTENT_MAX: f32 = 860.0;
/// Width of the value column of a feature's form: its text fields and sliders line up on one
/// left edge (the row's label column) and end on one right edge.
const FORM_VALUE: f32 = 560.0;
/// Room a slider of the form leaves on the right for its number.
const NUMBER_ROOM: f32 = 40.0;
/// Width of a number field.
const NUMBER_FIELD: f32 = 96.0;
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

/// Narrowest a feature card on the start page gets before the grid drops a column.
const CARD_MIN: f32 = 320.0;
/// Gap between the feature cards.
const CARD_GAP: f32 = 12.0;
/// Inner padding of a feature card.
const CARD_PAD: f32 = 14.0;
/// How far a hovered card rises.
const CARD_LIFT: f32 = 2.0;
/// Side of the tinted square behind a card's icon.
const ICON_TILE: f32 = 28.0;
/// Height of a card's example picture.
const PREVIEW_HEIGHT: f32 = 128.0;
/// Inner padding of an example picture.
const PREVIEW_PAD: f32 = 10.0;
/// Gap between the parts of an example (rows, frames, thumbnails).
const EXAMPLE_GAP: f32 = 6.0;
/// Tallest row in an example list.
const EXAMPLE_ROW: f32 = 24.0;
/// Height of a step or tag pill in an example.
const PILL: f32 = 20.0;
/// Side padding of a pill's text.
const PILL_PAD: f32 = 7.0;
/// Width of a fit bar in the advisor's example.
const FIT_BAR: f32 = 4.0;
/// How wide the price column of the advisor's example is.
const PRICE_COLUMN: f32 = 34.0;

/// What "Try it" fills in, per feature: the same examples the cards draw.
const EXAMPLE_IDEA: &str = "a fox in the snow, watercolour";
const EXAMPLE_STORY: &str = "A lighthouse keeper's day, from the first light to a stormy night";
const EXAMPLE_STYLE: &str = "warm 1970s film photo";
const EXAMPLE_SHOTS: u32 = 6;
const EXAMPLE_GOAL: &str = "Product photos of sneakers on a white background, cheap and sharp";
const EXAMPLE_DIRECTOR: &str = "A poster for a jazz night: three strong options to choose from";
const EXAMPLE_BUDGET: &str = "20";
const EXAMPLE_PICTURES: u32 = 6;
const EXAMPLE_TAGGED: u32 = 5;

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

    fn icon(self) -> Icon {
        match self {
            Tab::Ideas => Icon::Pen,
            Tab::Storyboard => Icon::Grid,
            Tab::Advisor => Icon::Compare,
            Tab::Director => Icon::Claude,
            Tab::Tagging => Icon::Tag,
        }
    }

    /// The card's quiet colour: one of the chart series, so the five cards tell apart.
    fn accent(self) -> Color32 {
        let [blue, violet, green, amber, _, cyan, ..] = theme::DATA_SERIES;
        match self {
            Tab::Ideas => blue,
            Tab::Storyboard => violet,
            Tab::Advisor => green,
            Tab::Director => amber,
            Tab::Tagging => cyan,
        }
    }

    /// What the feature is good for, in plain words.
    fn good_for(self) -> &'static str {
        match self {
            Tab::Ideas => {
                "Stuck for words? Type a few words in any language and Claude writes several ready prompts in the style your model understands best."
            }
            Tab::Storyboard => {
                "For pictures that belong together: a story, a comic, a product set. Claude plans every shot with the same characters, look and light, so the series matches."
            }
            Tab::Advisor => {
                "Not sure which model to pick? Say what you want to make, and Claude recommends up to four models from their prices, abilities and your own ratings, with tips."
            }
            Tab::Director => {
                "Hand over a goal and a budget. Claude plans, generates, judges the results and tries again on its own until the goal is met or the budget is used."
            }
            Tab::Tagging => {
                "Makes a big library searchable: Claude looks at each picture and gives it a short title and a few tags. Tags you set yourself are kept."
            }
        }
    }

    /// What Claude's part costs (it runs through Claude Code, on the user's plan).
    fn claude_cost(self) -> &'static str {
        match self {
            Tab::Ideas => "Claude writes on your Claude plan",
            Tab::Storyboard => "Claude plans on your Claude plan",
            Tab::Advisor => "Claude compares on your Claude plan",
            Tab::Director => "Claude works on your Claude plan, more than the others",
            Tab::Tagging => "Claude looks at each picture: more of your plan",
        }
    }

    /// What it costs in Supermachine credits (only pictures cost credits).
    fn credit_cost(self) -> &'static str {
        match self {
            Tab::Ideas => "No credits, until you generate a prompt",
            Tab::Storyboard => "Credits per shot, only when you generate the series",
            Tab::Advisor => "No credits: nothing is generated",
            Tab::Director => "Spends credits: at most the budget you set",
            Tab::Tagging => "No credits",
        }
    }

    /// What the input of the drawn example is.
    fn example_input(self) -> &'static str {
        match self {
            Tab::Ideas => EXAMPLE_IDEA,
            Tab::Storyboard => "a lighthouse keeper's day, 6 shots",
            Tab::Advisor => "sneakers on white, cheap and sharp",
            Tab::Director => "a jazz night poster, 20 credits",
            Tab::Tagging => "one picture of your library",
        }
    }

    /// The drawn example in words, for screen readers.
    fn example_described(self) -> &'static str {
        match self {
            Tab::Ideas => "Example result: three ready prompts written from the words a fox in the snow, watercolour.",
            Tab::Storyboard => "Example result: six connected scenes of one story in one style: dawn, the climb, the lamp, a storm, a ship, night.",
            Tab::Advisor => "Example result: three models ranked for sneakers on white, with how well each fits and its price.",
            Tab::Director => "Example result: the loop plan, generate, judge, refine, and three posters with the best one marked.",
            Tab::Tagging => "Example result: a picture with the title Hills at golden hour and five tags.",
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
    /// The start page with one card per feature is shown instead of a feature.
    overview: bool,
    /// The card "What is this?" came back to: marked, and scrolled to once.
    marked: Option<Tab>,
    scroll_to: Option<Tab>,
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
    /// What the planned series costs: (form revision, catalog, shots), and the price.
    series_price: Option<((u64, i64, usize), Option<String>)>,
    /// Untagged pictures by (library revision, how many).
    untagged: Option<(u64, u32, Vec<ImageId>)>,
}

impl Default for AssistantPage {
    fn default() -> Self {
        Self {
            tab: Tab::Ideas,
            overview: true,
            marked: None,
            scroll_to: None,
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
            series_price: None,
            untagged: None,
        }
    }
}

impl AssistantPage {
    /// "Generate all" was queued (also by the answer to a question about its price).
    pub fn all_queued(&mut self) {
        self.generate_all = None;
    }

    /// Shows `tab` the next time the page is drawn.
    pub fn open(&mut self, tab: Tab) {
        self.tab = tab;
        self.overview = false;
        self.marked = None;
    }

    /// "Try it": opens `tab` with the example of its card filled in. Nothing runs yet.
    pub fn try_example(&mut self, tab: Tab) {
        match tab {
            // What the user typed stays: the example is for an empty field.
            Tab::Ideas if self.idea.trim().is_empty() => self.idea = EXAMPLE_IDEA.to_owned(),
            Tab::Storyboard if self.story.trim().is_empty() => {
                self.story = EXAMPLE_STORY.to_owned();
                self.style = EXAMPLE_STYLE.to_owned();
                self.shots = EXAMPLE_SHOTS;
            }
            Tab::Advisor if self.goal.trim().is_empty() => self.goal = EXAMPLE_GOAL.to_owned(),
            Tab::Director if self.director_goal.trim().is_empty() => {
                self.director_goal = EXAMPLE_DIRECTOR.to_owned();
                self.budget = EXAMPLE_BUDGET.to_owned();
                self.max_images = EXAMPLE_PICTURES;
            }
            Tab::Tagging => {
                self.tag_recent = true;
                self.tag_count = EXAMPLE_TAGGED;
            }
            Tab::Ideas | Tab::Storyboard | Tab::Advisor | Tab::Director => {}
        }
        self.open(tab);
    }

    /// Back to the start page; `from` gets its card marked and scrolled into view.
    pub fn show_overview(&mut self, from: Option<Tab>) {
        self.overview = true;
        self.marked = from;
        self.scroll_to = from;
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }

    /// Whether the start page is shown (instead of a feature).
    pub fn on_overview(&self) -> bool {
        self.overview
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    egui::ScrollArea::vertical().id_salt("assistant-page").auto_shrink([false, false]).show(ui, |ui| {
        Frame::NONE.inner_margin(Margin::same(t.space.pad_dialog as i8)).show(ui, |ui| {
            let overview = app.assistant.overview;
            // The start page lays its cards out over the whole width; a feature reads best narrow.
            let width = if overview { ui.available_width() } else { ui.available_width().min(CONTENT_MAX) };
            ui.set_max_width(width);
            header(app, ui, &t);
            ui.add_space(t.space.section);
            ui.horizontal_wrapped(|ui| {
                let response = widgets::chip(ui, "Overview", overview).on_hover_text("What each Claude feature is good for, with examples.");
                if response.clicked() {
                    app.assistant.show_overview(None);
                }
                for tab in Tab::ALL {
                    if widgets::chip(ui, tab.label(), !overview && app.assistant.tab == tab).on_hover_text(tab.task().help()).clicked() {
                        app.assistant.open(tab);
                    }
                }
            });
            ui.add_space(t.space.stack);
            if overview {
                start_page(app, ui, &t);
                return;
            }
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

// --- Start page ------------------------------------------------------------------------------------

/// What a card was asked to do.
enum CardAction {
    Open(Tab),
    Try(Tab),
}

fn start_page(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let width = ui.available_width();
    ui.scope(|ui| {
        ui.set_max_width(width.min(CONTENT_MAX));
        widgets::muted(
            ui,
            "What each Claude feature is good for, with an example of its result. \"Try it\" fills in an example; nothing runs until you start it.",
        );
        ui.add_space(t.space.stack);
        cost_strip(ui, t);
    });
    ui.add_space(t.space.section);
    // Five, three or two cards a row: never a row of four over a lonely fifth.
    let fits = |columns: usize| columns as f32 * CARD_MIN + (columns - 1) as f32 * CARD_GAP <= width;
    let columns = [5, 3, 2].into_iter().find(|columns| fits(*columns)).unwrap_or(1);
    let card_width = ((width - (columns - 1) as f32 * CARD_GAP) / columns as f32).floor();
    let claude = app.session.settings().claude.clone();
    let scroll_to = app.assistant.scroll_to.take();
    let mut action = None;
    for row in Tab::ALL.chunks(columns) {
        let height = row.iter().map(|tab| card_height(ui, t, *tab, card_width)).fold(0.0, f32::max);
        let (_, row_rect) = ui.allocate_space(vec2(width, height));
        for (index, tab) in row.iter().enumerate() {
            let rect = Rect::from_min_size(row_rect.min + vec2(index as f32 * (card_width + CARD_GAP), 0.0), vec2(card_width, height));
            if scroll_to == Some(*tab) {
                ui.scroll_to_rect(rect, Some(Align::Center));
            }
            let on = claude.is_enabled(tab.task());
            if let Some(chosen) = card(ui, t, *tab, rect, on, app.assistant.marked == Some(*tab)) {
                action = Some(chosen);
            }
        }
        ui.add_space(CARD_GAP);
    }
    match action {
        Some(CardAction::Open(tab)) => app.assistant.open(tab),
        Some(CardAction::Try(tab)) => app.assistant.try_example(tab),
        None => {}
    }
}

/// The one thing to know about the price of every feature, in a quiet tinted strip.
fn cost_strip(ui: &mut Ui, t: &Tokens) {
    Frame::new()
        .fill(t.accent.soft)
        .corner_radius(CornerRadius::same(t.radius.surface))
        .inner_margin(Margin::symmetric(t.space.pad_control as i8, t.space.stack as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icons::show(ui, Icon::Credits, t.size.icon_sm, t.accent.text);
                ui.add(
                    egui::Label::new(
                        RichText::new(
                            "Claude runs on this computer through Claude Code, on your Claude plan: it costs no Supermachine credits. Credits are spent only when pictures are generated, and you see the price first.",
                        )
                        .size(t.font.label)
                        .color(t.text.normal),
                    )
                    .wrap(),
                );
            });
        });
}

/// The two price lines of a card: Claude's part and the credits.
fn cost_lines(tab: Tab) -> [(Icon, &'static str); 2] {
    [(Icon::Claude, tab.claude_cost()), (Icon::Credits, tab.credit_cost())]
}

/// Width left for a price line's text beside its icon.
fn cost_text_width(t: &Tokens, text_width: f32) -> f32 {
    text_width - t.size.icon_sm - t.space.inline
}

/// How tall `tab`'s card is at `width`: every part is measured, so a row's cards share a height
/// and their "Try it" buttons line up.
fn card_height(ui: &Ui, t: &Tokens, tab: Tab, width: f32) -> f32 {
    let text_width = width - 2.0 * CARD_PAD;
    let body = ui.painter().layout(tab.good_for().to_owned(), FontId::proportional(t.font.body), t.text.normal, text_width).size().y;
    let cost: f32 = cost_lines(tab)
        .iter()
        .map(|(_, line)| {
            let text =
                ui.painter().layout((*line).to_owned(), FontId::proportional(t.font.caption), t.text.muted, cost_text_width(t, text_width)).size().y;
            text.max(t.size.icon_sm) + t.space.tight
        })
        .sum();
    2.0 * CARD_PAD + ICON_TILE + PREVIEW_HEIGHT + body + cost + t.size.control_md + 3.0 * t.space.item + t.space.section
}

/// One feature card: icon and name, the example, what it is good for, the price and "Try it".
/// The card itself opens the feature as it is; "Try it" fills in the example first.
fn card(ui: &mut Ui, t: &Tokens, tab: Tab, rect: Rect, on: bool, marked: bool) -> Option<CardAction> {
    let id = ui.scope_id().with(("feature-card", tab.label()));
    let response = ui.interact(rect, id, Sense::click());
    let open_name = format!("Open {}", tab.label());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &open_name));
    let motion = &t.fx.motion;
    let hover = animate_state(ui.ctx(), id.with("hover"), ui.rect_contains_pointer(rect) || response.has_focus(), motion.hover_in, motion.hover_out);
    let mut action = response.clicked().then_some(CardAction::Open(tab));
    let accent = tab.accent();
    let mut card_ui = ui.new_child(UiBuilder::new().max_rect(rect).id_salt(id).layout(Layout::top_down(Align::Min)));
    card_ui.with_visual_transform(TSTransform::from_translation(vec2(0.0, -CARD_LIFT * hover)), |ui| {
        let radius = CornerRadius::same(t.radius.window);
        // Flat at rest; the shadow comes in as the card rises under the pointer.
        let rest = t.fx.elevation.card_hover.map(|shadow| egui::Shadow { color: Color32::TRANSPARENT, ..shadow });
        paint_shadows(ui.painter(), rect, radius, &lerp_shadows(&rest, &t.fx.elevation.card_hover, hover));
        let edge =
            if marked { Stroke::new(1.5, fade(accent, 0.85)) } else { Stroke::new(1.0, t.line.divider.lerp_to_gamma(fade(accent, 0.55), hover)) };
        ui.painter().rect(rect, radius, t.surface.raised, edge, StrokeKind::Inside);
        if response.has_focus() {
            ui.painter().rect_stroke(rect.expand(2.0), radius, Stroke::new(2.0, t.line.focus), StrokeKind::Outside);
        }
        let inner = rect.shrink(CARD_PAD);
        let header = Rect::from_min_size(inner.min, vec2(inner.width(), ICON_TILE));
        card_header(ui, t, tab, header, accent, on, hover);
        let preview = Rect::from_min_size(pos2(inner.left(), header.bottom() + t.space.item), vec2(inner.width(), PREVIEW_HEIGHT));
        example(ui, t, tab, preview, accent);
        let mut top = preview.bottom() + t.space.item;
        let body = ui.painter().layout(tab.good_for().to_owned(), FontId::proportional(t.font.body), t.text.normal, inner.width()).size().y;
        text_block(ui, Rect::from_min_size(pos2(inner.left(), top), vec2(inner.width(), body)), tab.good_for(), t.font.body, t.text.normal);
        top += body + t.space.item;
        for (icon, line) in cost_lines(tab) {
            let width = cost_text_width(t, inner.width());
            let height = ui.painter().layout(line.to_owned(), FontId::proportional(t.font.caption), t.text.muted, width).size().y.max(t.size.icon_sm);
            icons::paint(ui, Rect::from_min_size(pos2(inner.left(), top), vec2(t.size.icon_sm, t.size.icon_sm)), icon, t.size.icon_sm, t.text.faint);
            let text = Rect::from_min_size(pos2(inner.left() + t.size.icon_sm + t.space.inline, top), vec2(width, height));
            text_block(ui, text, line, t.font.caption, t.text.muted);
            top += height + t.space.tight;
        }
        let button = Rect::from_min_size(pos2(inner.left(), inner.bottom() - t.size.control_md), vec2(inner.width(), t.size.control_md));
        let tried = ui
            .scope_builder(UiBuilder::new().max_rect(button).layout(Layout::left_to_right(Align::Center)), |ui| {
                let label = format!("Try {}", tab.label());
                widgets::named(widgets::icon_text_button(ui, Icon::Play, "Try it", Variant::Secondary), &label)
                    .on_hover_text("Opens it with this example filled in. Nothing runs and nothing is spent until you start it.")
                    .clicked()
            })
            .inner;
        if tried {
            action = Some(CardAction::Try(tab));
        }
    });
    action
}

/// Wrapped text placed in `rect` (measured before), not selectable so the card stays clickable.
fn text_block(ui: &mut Ui, rect: Rect, text: &str, size: f32, color: Color32) {
    ui.scope_builder(UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min)), |ui| {
        ui.add(egui::Label::new(RichText::new(text).size(size).color(color)).wrap().selectable(false));
    });
}

/// A card's top row: the tinted icon, the name, "Off" when switched off, and a chevron.
fn card_header(ui: &mut Ui, t: &Tokens, tab: Tab, rect: Rect, accent: Color32, on: bool, hover: f32) {
    let painter = ui.painter();
    let tile = Rect::from_min_size(rect.min, vec2(ICON_TILE, ICON_TILE));
    painter.rect_filled(tile, CornerRadius::same(t.radius.control), fade(accent, 0.16 + 0.08 * hover));
    icons::paint(ui, tile, tab.icon(), t.size.icon_md, accent);
    let chevron =
        Rect::from_min_size(pos2(rect.right() - t.size.icon_sm, rect.center().y - t.size.icon_sm / 2.0), vec2(t.size.icon_sm, t.size.icon_sm));
    icons::paint(ui, chevron, Icon::ChevronRight, t.size.icon_sm, t.text.faint.lerp_to_gamma(t.text.normal, hover));
    let mut right = chevron.left() - t.space.item;
    if !on {
        let badge = "Off";
        let width = widgets::badge_width(ui, badge);
        let badge_rect = Rect::from_min_size(pos2(right - width, rect.top()), vec2(width, rect.height()));
        ui.scope_builder(UiBuilder::new().max_rect(badge_rect).layout(Layout::left_to_right(Align::Center)), |ui| {
            widgets::badge(ui, badge, t.text.muted).on_hover_text("Switched off in Settings → Claude. Open the feature to see how to switch it on.");
        });
        right -= width + t.space.item;
    }
    let left = tile.right() + t.space.pad_control;
    let font = FontId::new(t.font.title, theme::semibold());
    let title = widgets::elided(ui, tab.label(), font, t.text.normal, right - left);
    let title_rect = Rect::from_min_size(pos2(left, rect.center().y - title.size().y / 2.0), title.size());
    ui.painter().galley(title_rect.min, title, t.text.normal);
    let response = ui.interact(title_rect, ui.scope_id().with("title"), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, tab.label()));
}

// --- The drawn examples ----------------------------------------------------------------------------

/// A card's example result, drawn small in a well: the input on top, what comes out below.
fn example(ui: &mut Ui, t: &Tokens, tab: Tab, rect: Rect, accent: Color32) {
    let response = ui.interact(rect, ui.scope_id().with("example"), Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, tab.example_described()));
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    let well = t.surface.background;
    painter.rect(rect, CornerRadius::same(t.radius.surface), well, Stroke::new(1.0, t.line.divider), StrokeKind::Inside);
    let inner = rect.shrink(PREVIEW_PAD);
    // "Example · <the input>" on one line, cut to the width.
    let mut job = egui::text::LayoutJob::default();
    let format = |family, color| egui::TextFormat { font_id: FontId::new(t.font.caption, family), color, ..Default::default() };
    job.append("Example", 0.0, format(theme::semibold(), t.text.faint));
    job.append(&format!(" · {}", tab.example_input()), 0.0, format(egui::FontFamily::Proportional, t.text.muted));
    job.wrap = egui::text::TextWrapping::truncate_at_width(inner.width());
    let line = painter.layout_job(job);
    let line_height = line.size().y;
    painter.galley(inner.min, line, t.text.muted);
    let area = Rect::from_min_max(pos2(inner.left(), inner.top() + line_height + EXAMPLE_GAP), inner.max);
    let scenes = Scenes::new(t);
    match tab {
        Tab::Ideas => ideas_example(&painter, t, area, accent),
        Tab::Storyboard => storyboard_example(&painter, t, area, accent, &scenes, well),
        Tab::Advisor => advisor_example(&painter, t, area, accent),
        Tab::Director => director_example(ui, &painter, t, area, accent, &scenes, well),
        Tab::Tagging => tagging_example(&painter, t, area, accent, &scenes, well),
    }
}

/// `count` rows as tall as fit `area` (at most [`EXAMPLE_ROW`]), centred vertically.
fn example_rows(area: Rect, count: usize) -> Vec<Rect> {
    let gaps = EXAMPLE_GAP * (count.saturating_sub(1)) as f32;
    let height = ((area.height() - gaps) / count as f32).min(EXAMPLE_ROW);
    let top = area.center().y - (height * count as f32 + gaps) / 2.0;
    (0..count).map(|index| Rect::from_min_size(pos2(area.left(), top + index as f32 * (height + EXAMPLE_GAP)), vec2(area.width(), height))).collect()
}

/// One line of text cut to `width`, vertically centred on `center_y`, from `left`.
fn example_text(painter: &Painter, left: f32, center_y: f32, text: &str, font: FontId, color: Color32, width: f32) -> Rect {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    let galley = painter.layout_job(job);
    let rect = Rect::from_min_size(pos2(left, center_y - galley.size().y / 2.0), galley.size());
    painter.galley(rect.min, galley, color);
    rect
}

/// A round number badge: filled with the accent for the first, a tint otherwise.
fn number_dot(painter: &Painter, t: &Tokens, center: egui::Pos2, radius: f32, number: usize, accent: Color32, strong: bool) {
    let (fill, ink) = if strong { (accent, t.text.on_accent) } else { (fade(accent, 0.2), accent) };
    painter.circle_filled(center, radius, fill);
    painter.text(center, Align2::CENTER_CENTER, number.to_string(), FontId::new(t.font.caption, theme::semibold()), ink);
}

fn ideas_example(painter: &Painter, t: &Tokens, area: Rect, accent: Color32) {
    let prompts = [
        "A red fox in fresh snow, loose watercolour, soft morning light",
        "A fox under the northern lights, watercolour wash, deep blues",
        "Fox tracks across a snowy field at dawn, ink and watercolour",
    ];
    for (index, (row, prompt)) in example_rows(area, prompts.len()).into_iter().zip(prompts).enumerate() {
        painter.rect(row, CornerRadius::same(t.radius.control), t.surface.raised, Stroke::new(1.0, t.line.divider), StrokeKind::Inside);
        let dot = pos2(row.left() + row.height() / 2.0, row.center().y);
        number_dot(painter, t, dot, row.height() * 0.32, index + 1, accent, false);
        let left = row.left() + row.height();
        example_text(painter, left, row.center().y, prompt, FontId::proportional(t.font.caption), t.text.normal, row.right() - left - PILL_PAD);
    }
}

fn storyboard_example(painter: &Painter, t: &Tokens, area: Rect, accent: Color32, scenes: &Scenes, well: Color32) {
    let shots = [
        ("1 Dawn", scenes.dawn),
        ("2 Climb", scenes.day),
        ("3 Lamp", scenes.afternoon),
        ("4 Storm", scenes.storm),
        ("5 Ship", scenes.dusk),
        ("6 Night", scenes.night),
    ];
    let caption = t.font.caption + EXAMPLE_GAP;
    let width = ((area.width() - EXAMPLE_GAP * 5.0) / 6.0).floor();
    // As tall as wide (square on a narrow card), at most what the well leaves under the captions.
    let height = width.min(area.height() - caption).floor();
    let top = area.center().y - (height + caption) / 2.0;
    // The thread that ties the scenes into one story.
    let thread = top + height / 2.0;
    painter
        .line_segment([pos2(area.left(), thread), pos2(area.left() + 6.0 * width + 5.0 * EXAMPLE_GAP, thread)], Stroke::new(1.0, fade(accent, 0.7)));
    for (index, (label, scene)) in shots.iter().enumerate() {
        let frame = Rect::from_min_size(pos2(area.left() + index as f32 * (width + EXAMPLE_GAP), top), vec2(width, height));
        paint_scene(painter, t, frame, scene, well);
        let galley = painter.layout_job({
            let mut job = egui::text::LayoutJob::simple_singleline((*label).to_owned(), FontId::proportional(t.font.caption), t.text.muted);
            job.wrap = egui::text::TextWrapping::truncate_at_width(width);
            job
        });
        painter.galley(pos2(frame.center().x - galley.size().x / 2.0, frame.bottom() + t.space.tight), galley, t.text.muted);
    }
}

fn advisor_example(painter: &Painter, t: &Tokens, area: Rect, accent: Color32) {
    let models = [("Product photo model", 0.92, "1 cr"), ("Fast all-rounder", 0.74, "1 cr"), ("High-detail model", 0.58, "3 cr")];
    let name_width = (area.width() * 0.44).floor();
    for (index, (row, (name, fit, price))) in example_rows(area, models.len()).into_iter().zip(models).enumerate() {
        let dot = pos2(row.left() + row.height() / 2.0, row.center().y);
        number_dot(painter, t, dot, row.height() * 0.36, index + 1, accent, index == 0);
        let left = row.left() + row.height() + t.space.inline;
        let ink = if index == 0 { t.text.normal } else { t.text.muted };
        example_text(painter, left, row.center().y, name, FontId::proportional(t.font.caption), ink, name_width - row.height());
        let bar_left = row.left() + name_width + t.space.item;
        let bar_right = row.right() - PRICE_COLUMN;
        if bar_right > bar_left {
            let track = Rect::from_min_max(pos2(bar_left, row.center().y - FIT_BAR / 2.0), pos2(bar_right, row.center().y + FIT_BAR / 2.0));
            painter.rect_filled(track, FIT_BAR / 2.0, t.line.control_edge);
            let filled = Rect::from_min_max(track.min, pos2(track.left() + track.width() * fit, track.bottom()));
            painter.rect_filled(filled, FIT_BAR / 2.0, if index == 0 { accent } else { fade(accent, 0.55) });
        }
        let galley = painter.layout_no_wrap(price.to_owned(), FontId::monospace(t.font.caption), t.text.faint);
        painter.galley(pos2(row.right() - galley.size().x, row.center().y - galley.size().y / 2.0), galley, t.text.faint);
    }
}

fn director_example(ui: &Ui, painter: &Painter, t: &Tokens, area: Rect, accent: Color32, scenes: &Scenes, well: Color32) {
    // Plan → Generate → Judge → Refine, with the loop back to Generate.
    let steps = ["Plan", "Generate", "Judge", "Refine"];
    let font = FontId::proportional(t.font.caption);
    let galleys: Vec<_> = steps.iter().map(|step| painter.layout_no_wrap((*step).to_owned(), font.clone(), t.text.normal)).collect();
    let arrow = t.size.icon_sm;
    let mut x = area.left();
    let mut pills = Vec::new();
    for (index, galley) in galleys.into_iter().enumerate() {
        let pill = Rect::from_min_size(pos2(x, area.top()), vec2(galley.size().x + 2.0 * PILL_PAD, PILL));
        painter.rect(pill, CornerRadius::same(t.radius.control), fade(accent, 0.14), Stroke::new(1.0, fade(accent, 0.45)), StrokeKind::Inside);
        painter.galley(pill.center() - galley.size() / 2.0, galley, t.text.normal);
        pills.push(pill);
        x = pill.right();
        if index + 1 < steps.len() {
            let slot = Rect::from_min_size(pos2(x, pill.top()), vec2(arrow, PILL));
            icons::paint(ui, slot, Icon::ChevronRight, arrow, t.text.faint);
            x += arrow;
        }
    }
    let loop_stroke = Stroke::new(1.0, fade(accent, 0.75));
    if let (Some(generate), Some(refine)) = (pills.get(1), pills.get(3)) {
        let low = generate.bottom() + EXAMPLE_GAP;
        let from = pos2(refine.center().x, refine.bottom());
        let to = pos2(generate.center().x, generate.bottom());
        painter.add(egui::Shape::line(vec![from, pos2(from.x, low), pos2(to.x, low), to], loop_stroke));
        let head = EXAMPLE_GAP / 2.0;
        painter.add(egui::Shape::line(vec![pos2(to.x - head, to.y + head), to, pos2(to.x + head, to.y + head)], loop_stroke));
    }
    // Three posters; the best one is marked.
    let top = area.top() + PILL + 2.0 * EXAMPLE_GAP + t.space.item;
    let height = (area.bottom() - top).max(0.0);
    let width = (height * 0.8).floor();
    let posters = [scenes.dusk, scenes.night, scenes.dawn].map(|scene| Scene { tower: false, ..scene });
    for (index, scene) in posters.iter().enumerate() {
        let frame = Rect::from_min_size(pos2(area.left() + index as f32 * (width + EXAMPLE_GAP), top), vec2(width, height));
        paint_scene(painter, t, frame, scene, well);
        if index == 1 {
            painter.rect_stroke(frame.expand(1.5), CornerRadius::same(t.radius.control), Stroke::new(1.5, accent), StrokeKind::Outside);
            let side = t.size.icon_sm + t.space.tight;
            let badge = Rect::from_center_size(frame.right_top() + vec2(-EXAMPLE_GAP, EXAMPLE_GAP), vec2(side, side));
            painter.circle_filled(badge.center(), side / 2.0, accent);
            icons::paint(ui, badge, Icon::Check, t.size.icon_sm, t.text.on_accent);
        }
    }
    // What the loop means, beside the posters.
    let left = area.left() + 3.0 * width + 3.0 * EXAMPLE_GAP + t.space.item;
    let room = area.right() - left;
    let lines =
        [("Tries again until it is good", t.text.normal), ("3 options, the best marked", t.text.muted), ("Stops at your budget", t.text.faint)];
    let step = t.font.caption + t.space.inline;
    let first = top + height / 2.0 - step;
    for (index, (line, color)) in lines.into_iter().enumerate() {
        example_text(painter, left, first + index as f32 * step, line, FontId::proportional(t.font.caption), color, room);
    }
}

fn tagging_example(painter: &Painter, t: &Tokens, area: Rect, accent: Color32, scenes: &Scenes, well: Color32) {
    let height = area.height();
    let width = (height * 1.25).min(area.width() * 0.4).floor();
    let picture = Rect::from_min_size(area.min, vec2(width, height));
    paint_scene(painter, t, picture, &scenes.golden, well);
    let left = picture.right() + t.space.pad_control;
    let title = example_text(
        painter,
        left,
        area.top() + PILL / 2.0,
        "Hills at golden hour",
        FontId::new(t.font.caption, theme::semibold()),
        t.text.normal,
        area.right() - left,
    );
    // The tags, flowing like chips; what does not fit is left out.
    let mut x = left;
    let mut y = title.bottom() + EXAMPLE_GAP;
    for tag in ["landscape", "golden hour", "hills", "warm light", "calm"] {
        let galley = painter.layout_no_wrap(tag.to_owned(), FontId::proportional(t.font.caption), t.text.normal);
        let chip_width = galley.size().x + 2.0 * PILL_PAD;
        if x + chip_width > area.right() && x > left {
            x = left;
            y += PILL + t.space.inline;
        }
        if y + PILL > area.bottom() || chip_width > area.right() - left {
            break;
        }
        let chip = Rect::from_min_size(pos2(x, y), vec2(chip_width, PILL));
        painter.rect(chip, CornerRadius::same(t.radius.control), fade(accent, 0.14), Stroke::new(1.0, fade(accent, 0.4)), StrokeKind::Inside);
        painter.galley(chip.center() - galley.size() / 2.0, galley, t.text.normal);
        x = chip.right() + t.space.inline;
    }
}

// --- Tiny painted pictures -------------------------------------------------------------------------

/// A tiny landscape for the examples: a sky, a sun or moon, two hills, and the lighthouse of the
/// storyboard's story. Pictures look the same in light and dark mode, like real ones.
#[derive(Clone, Copy)]
struct Scene {
    top: Color32,
    bottom: Color32,
    hills: Color32,
    /// Sun or moon, and where it stands (share of width, height).
    sun: Option<(Color32, [f32; 2])>,
    tower: bool,
    /// The lighthouse's lamp is lit.
    lamp: Option<Color32>,
    rain: bool,
}

/// The example pictures, from the chart colours and the brand gradient (no literals).
struct Scenes {
    dawn: Scene,
    day: Scene,
    afternoon: Scene,
    storm: Scene,
    dusk: Scene,
    night: Scene,
    golden: Scene,
}

/// `color` darker by `factor` (0 black, 1 unchanged), opaque.
fn shade(color: Color32, factor: f32) -> Color32 {
    let [r, g, b, _] = color.to_array();
    let scale = |channel: u8| (f32::from(channel) * factor.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgb(scale(r), scale(g), scale(b))
}

impl Scenes {
    fn new(t: &Tokens) -> Self {
        let [blue, violet, green, amber, coral, cyan, pink, _] = theme::DATA_SERIES;
        let white = t.text.on_accent;
        let indigo = t.fx.brand[1];
        let lit = Some(amber);
        let plain = Scene { top: blue, bottom: blue, hills: blue, sun: None, tower: true, lamp: None, rain: false };
        Self {
            dawn: Scene { top: shade(violet, 0.5), bottom: coral, hills: shade(violet, 0.3), sun: Some((amber, [0.3, 0.62])), ..plain },
            day: Scene {
                top: blue,
                bottom: mix_oklab(blue, white, 0.6),
                hills: shade(green, 0.5),
                sun: Some((mix_oklab(amber, white, 0.5), [0.22, 0.28])),
                ..plain
            },
            afternoon: Scene {
                top: shade(blue, 0.85),
                bottom: mix_oklab(amber, white, 0.35),
                hills: shade(green, 0.38),
                sun: Some((amber, [0.2, 0.5])),
                lamp: lit,
                ..plain
            },
            storm: Scene { top: shade(violet, 0.3), bottom: shade(blue, 0.5), hills: shade(blue, 0.22), lamp: lit, rain: true, ..plain },
            dusk: Scene { top: shade(indigo, 0.45), bottom: pink, hills: shade(violet, 0.24), sun: Some((amber, [0.25, 0.7])), lamp: lit, ..plain },
            night: Scene {
                top: shade(blue, 0.16),
                bottom: shade(violet, 0.42),
                hills: shade(blue, 0.1),
                sun: Some((mix_oklab(white, cyan, 0.25), [0.22, 0.3])),
                lamp: lit,
                ..plain
            },
            golden: Scene {
                top: shade(blue, 0.7),
                bottom: amber,
                hills: shade(violet, 0.35),
                sun: Some((mix_oklab(amber, white, 0.4), [0.62, 0.55])),
                tower: false,
                ..plain
            },
        }
    }
}

/// Paints `scene` into `rect` with rounded corners (masked in `well`, the colour behind it).
fn paint_scene(painter: &Painter, t: &Tokens, rect: Rect, scene: &Scene, well: Color32) {
    if rect.width() < 1.0 || rect.height() < 1.0 {
        return;
    }
    let painter = painter.with_clip_rect(rect.intersect(painter.clip_rect()));
    let (w, h) = (rect.width(), rect.height());
    let at = |x: f32, y: f32| pos2(rect.left() + x * w, rect.top() + y * h);
    // Sky: a vertical gradient.
    let mut sky = Mesh::default();
    sky.colored_vertex(rect.left_top(), scene.top);
    sky.colored_vertex(rect.right_top(), scene.top);
    sky.colored_vertex(rect.right_bottom(), scene.bottom);
    sky.colored_vertex(rect.left_bottom(), scene.bottom);
    sky.add_triangle(0, 1, 2);
    sky.add_triangle(0, 2, 3);
    painter.add(sky);
    if let Some((color, [x, y])) = scene.sun {
        let radius = h * 0.12;
        painter.circle_filled(at(x, y), radius * 2.0, fade(color, 0.18));
        painter.circle_filled(at(x, y), radius, color);
    }
    if scene.rain {
        let drop = fade(t.text.on_accent, 0.3);
        for index in 0..7 {
            let x = 0.08 + index as f32 * 0.14;
            painter.line_segment([at(x, 0.15), at(x - 0.06, 0.55)], Stroke::new(1.0, drop));
        }
    }
    // Two hills: a far one in the sky's colour, a near one in the scene's ground colour.
    let far = mix_oklab(scene.hills, scene.bottom, 0.4);
    painter.circle_filled(at(0.22, 0.62 + 0.75 * w / h), 0.75 * w, far);
    if scene.tower {
        // The lighthouse on the near hill, and its beam when lit.
        let base = at(0.72, 0.66);
        let tower = Rect::from_min_max(pos2(base.x - 0.035 * w, rect.top() + 0.36 * h), pos2(base.x + 0.035 * w, base.y + 0.14 * h));
        if let Some(lamp) = scene.lamp {
            let lamp_at = pos2(base.x, tower.top());
            painter.add(egui::Shape::convex_polygon(vec![lamp_at, at(0.05, 0.22), at(0.05, 0.42)], fade(lamp, 0.28), Stroke::NONE));
            painter.circle_filled(lamp_at, 0.045 * w, lamp);
        }
        painter.rect_filled(tower, 0.0, mix_oklab(t.text.on_accent, scene.bottom, 0.2));
    }
    painter.circle_filled(at(0.8, 0.72 + 0.7 * w / h), 0.7 * w, scene.hills);
    mask_corners(&painter, rect, f32::from(t.radius.control).min(h / 4.0), well);
    painter.rect_stroke(rect, CornerRadius::same(t.radius.control), Stroke::new(1.0, t.line.divider), StrokeKind::Inside);
}

/// Covers the four corners of `rect` outside a rounded outline of `radius` in `color`, so what
/// was painted square looks rounded on that background.
fn mask_corners(painter: &Painter, rect: Rect, radius: f32, color: Color32) {
    const STEPS: u32 = 6;
    if radius <= 0.0 {
        return;
    }
    use std::f32::consts::{FRAC_PI_2, PI};
    let corners = [
        (rect.left_top(), rect.left_top() + vec2(radius, radius), PI),
        (rect.right_top(), rect.right_top() + vec2(-radius, radius), 1.5 * PI),
        (rect.right_bottom(), rect.right_bottom() + vec2(-radius, -radius), 0.0),
        (rect.left_bottom(), rect.left_bottom() + vec2(radius, -radius), FRAC_PI_2),
    ];
    let mut mesh = Mesh::default();
    for (corner, center, start) in corners {
        let first = mesh.vertices.len() as u32;
        mesh.colored_vertex(corner, color);
        for step in 0..=STEPS {
            let angle = start + FRAC_PI_2 * step as f32 / STEPS as f32;
            mesh.colored_vertex(center + radius * vec2(angle.cos(), angle.sin()), color);
        }
        for step in 0..STEPS {
            mesh.add_triangle(first, first + 1 + step, first + 2 + step);
        }
    }
    painter.add(mesh);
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
    ui.horizontal_wrapped(|ui| {
        widgets::muted(ui, task.help());
        let link = ui.add(egui::Link::new(RichText::new("What is this?").size(t.font.label).color(t.accent.text)));
        if link.on_hover_text("Back to the overview: what it is good for, an example result and what it costs.").clicked() {
            app.assistant.show_overview(Some(tab));
        }
    });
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

/// The width of a form row's value: [`FORM_VALUE`], or what is left of a narrow row.
fn form_width(ui: &Ui) -> f32 {
    ui.available_width().min(FORM_VALUE).floor()
}

/// A slider row over whole numbers: the groove starts on the value column and the number ends
/// near its right edge, like the text fields of the form.
fn count_row(ui: &mut Ui, label: &str, help: &str, value: &mut u32, range: std::ops::RangeInclusive<u32>) {
    widgets::row(ui, label, Some(help), |ui, _| {
        let mut number = *value as f32;
        let width = form_width(ui) - NUMBER_ROOM;
        if widgets::slider_flush(ui, &mut number, *range.start() as f32..=*range.end() as f32, 1.0, width, label).changed() {
            *value = number.round() as u32;
        }
        widgets::mono(ui, value.to_string());
    });
}

/// A form row whose value is a text field of several lines, as wide as the form's value column;
/// its label sits beside the first line.
fn text_area_row(ui: &mut Ui, label: &str, help: &str, text: &mut String, hint: &str, rows: usize, id: egui::Id) {
    widgets::row(ui, label, Some(help), |ui, _| {
        let width = form_width(ui);
        // As tall as the label's cell at first, so the row keeps the field's top on the label's
        // (a zero height would be centred in the row and start the field lower).
        let row = ui.spacing().interact_size.y;
        ui.allocate_ui_with_layout(vec2(width, row), Layout::top_down(Align::Min), |ui| {
            ui.set_width(width);
            widgets::text_area(ui, text, hint, rows, id);
        });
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
    ui.add_space(t.space.stack);
    text_area_row(
        ui,
        "Your idea",
        "A few words in any language. Claude writes ready English prompts for the model chosen on the Create page, in that model's prompt style.",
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
    if !idea.negative_prompt.is_empty() {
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
            // All or none, with one question at most; the card stays until they are queued.
            if widgets::button(ui, "Queue them", Variant::Accent).clicked()
                && app.run(c::GENERATE_REQUESTS, json!({"requests": requests, "confirm": true})).is_some()
            {
                app.assistant.generate_all = None;
                app.toast(
                    NoticeKind::Success,
                    "Queued",
                    format!(
                        "{}. Results appear on the Create page and in the Library.",
                        crate::widgets::count(requests.len(), "request", "requests")
                    ),
                );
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
    let mut requests = Vec::new();
    let mut estimate = Estimate::exact(superimage_core::Cost::ZERO);
    let mut images = 0;
    let mut problem = None;
    for params in found.iter().map(|idea| request_for(model, &draft, idea)) {
        match app.session.execute(c::GENERATE_QUOTE, &params) {
            Ok(plan) => {
                let one: Estimate = serde_json::from_value(plan["estimate"].clone()).unwrap_or_default();
                estimate = estimate + one;
                images += plan["images"].as_u64().unwrap_or(0);
                requests.push(params);
            }
            // They are queued all or none: one that cannot be made is left out, and said so.
            Err(error) => problem = Some(error.to_string()),
        }
    }
    GenerateAll { prompts, model: model.title.clone(), requests, estimate, images, problem }
}

fn plan_line(plan: &GenerateAll) -> String {
    format!(
        "{} with {}: {} for {}.",
        crate::widgets::count(plan.requests.len(), "request", "requests"),
        plan.model,
        crate::widgets::count(plan.images, "picture", "pictures"),
        plan.estimate.describe()
    )
}

// --- Storyboard ------------------------------------------------------------------------------------

fn storyboard(app: &mut App, ui: &mut Ui, t: &Tokens) {
    // One label column, one value width: the story, the shots and the style line up.
    ui.add_space(t.space.stack);
    text_area_row(
        ui,
        "Story",
        "What the series is about: a story, a comic, a product set. Claude plans shots that belong together (same characters, look and light), one complete prompt each.",
        &mut app.assistant.story,
        "The story or brief, e.g. a lighthouse keeper's day from dawn to night",
        4,
        egui::Id::unique("assistant-story"),
    );
    count_row(ui, "Shots", "How many pictures the series has (2-24).", &mut app.assistant.shots, 2..=24);
    widgets::row(ui, "Style", Some("Optional wishes for the look; Claude writes a style guide from them that every shot follows."), |ui, _| {
        let width = form_width(ui);
        widgets::text_field(ui, &mut app.assistant.style, "Style wishes (optional), e.g. 1970s film photo", width);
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
    let price = model.as_ref().and_then(|_| series_price(app, board.shots.len()));
    let label = match price {
        Some(price) => format!("Generate the series ({} shots · {price})", board.shots.len()),
        None => format!("Generate the series ({} shots)", board.shots.len()),
    };
    let response = ui.add_enabled_ui(model.is_some(), |ui| widgets::icon_text_button(ui, Icon::Create, &label, Variant::Accent)).inner;
    if response.clicked()
        && let Some(answer) = app.run(c::CLAUDE_STORYBOARD_QUEUE, json!({}))
    {
        let jobs = answer["jobs"].as_array().map_or(0, Vec::len);
        app.toast(NoticeKind::Success, "Series queued", format!("{} for \"{}\".", crate::widgets::count(jobs, "job", "jobs"), board.title));
    }
}

/// What the planned series costs with the form's model and settings, computed when those change.
fn series_price(app: &mut App, shots: usize) -> Option<String> {
    let key = (app.session.revision(), app.session.catalog().fetched_at, shots);
    if let Some((seen, price)) = &app.assistant.series_price
        && *seen == key
    {
        return price.clone();
    }
    let plan = app.session.execute(c::CLAUDE_STORYBOARD_QUEUE, &json!({"estimate": true})).ok();
    let price = plan.and_then(|plan| serde_json::from_value::<Estimate>(plan["estimate"].clone()).ok()).map(|estimate| estimate.describe());
    app.assistant.series_price = Some((key, price.clone()));
    price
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
    ui.add_space(t.space.stack);
    text_area_row(
        ui,
        "Goal",
        "Describe the result you want. The director plans, generates through SuperImage Studio's tools, judges the results and tries again until the goal is met or the budget is used.",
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
            app.library.show_local();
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
        widgets::faint(ui, format!("{} to tag.", crate::widgets::count(ids.len(), "picture", "pictures")));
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
        banner(
            ui,
            &t.status.good,
            Icon::Check,
            &format!("Tagged {}. Search the Library for the new tags.", crate::widgets::count(tagged, "picture", "pictures")),
        );
    }
}
