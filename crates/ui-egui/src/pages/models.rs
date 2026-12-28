//! The Models page: the catalog as cards with filters, the selected model's details in a panel
//! on the right, a showcase that makes one picture per chosen model, and Claude's advice on
//! which model to use.
//!
//! - **Newest** sorts by when the app first saw a model listed (`superimage_core::first_seen`:
//!   the API gives models no date); models first seen in the last 14 days carry a NEW badge.
//! - **The details** are grouped in accordions (overview, what it can do, sizes and prices or
//!   inputs, styles, characters, my notes) that remember, for every model alike, whether they are
//!   open.
//! - **Long values** (descriptions, trigger words, option lists, the full list of styles or
//!   characters) are cut; hovering shows them, a click opens them in a floating in-app panel.
//!   Several panels can be open side by side; each moves, closes, has selectable text and Copy.
//! - **The filter bar** never wraps into steps or scrolls: one row when everything fits, else two
//!   rows, else its controls wrap (each with its "i") into straight rows of equal height.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::RangeInclusive;

use egui::{
    Align, Color32, CornerRadius, FontFamily, FontId, Frame, Id, Layout, Margin, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui,
    Vec2, pos2, vec2,
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use superimage_core::first_seen::Seen;
use superimage_core::library::ModelNote;
use superimage_core::remote::{Capabilities, Character, FieldKind, Lora, Model, ModelKind, SchemaField};
use superimage_core::{ClaudeTask, RemoteId, now_millis};
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskKind};

use crate::app::{App, Dialog, Page};
use crate::fx::depth::{lerp_shadows, paint_shadows};
use crate::fx::foundations::{ease_standard, fade};
use crate::fx::tiles::{arrival, cover_uv, paint_check_badge, rounded_image};
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// Narrowest a model card is laid out; the grid fits as many columns as this allows.
const CARD_MIN_WIDTH: f32 = 210.0;
/// Height of a card's picture as a share of its width.
const CARD_IMAGE_ASPECT: f32 = 0.6;
/// Height of a card's text part.
const CARD_INFO: f32 = 92.0;
/// Gap between cards.
const CARD_GAP: f32 = 12.0;
/// Padding inside a card's text part.
const CARD_PAD: f32 = 10.0;
/// Distance of the star, the check box and the NEW pill from the picture's corner.
const CARD_INSET: f32 = 8.0;
/// How far a hovered card rises.
const CARD_LIFT: f32 = 2.0;
/// Distance of the selection and focus rings outside a card.
const RING_GAP: f32 = 3.0;
/// Side of the star button on a card.
const STAR_SIDE: f32 = 26.0;
/// Side of the showcase check box on a card.
const CHECKBOX_SIDE: f32 = 22.0;
/// Radius of a rating dot, and the distance between dots.
const DOT_RADIUS: f32 = 2.6;
const DOT_STEP: f32 = 8.0;
/// Side of the icon on a picture that has not loaded (or has none).
const PLACEHOLDER_ICON: f32 = 24.0;
/// Height of the detail panel's picture as a share of its width.
const DETAIL_IMAGE_ASPECT: f32 = 0.62;
/// How narrow and wide the detail panel can be dragged.
const DETAIL_RANGE: RangeInclusive<f32> = 300.0..=560.0;
/// Side of a style or character thumbnail.
const EXTRA_THUMB: f32 = 44.0;
/// Styles or characters listed before "Show N more".
const EXTRAS_SHOWN: usize = 6;
/// Width of the search field.
const SEARCH_WIDTH: f32 = 200.0;
/// Width of a filter dropdown.
const FILTER_WIDTH: f32 = 150.0;
/// Width of the showcase prompt and the advisor's goal field.
const WIDE_FIELD: f32 = 340.0;
/// Width of an indeterminate progress bar.
const BUSY_BAR: f32 = 60.0;
/// Width of the focus ring of the card controls.
const FOCUS: f32 = 2.0;
/// Image tint that keeps the texture's own colours.
const NO_TINT: Color32 = Color32::WHITE;
/// Lines of a model's description before it is cut.
const DESCRIPTION_ROWS: usize = 4;
/// Lines of a character's description or a field's options before they are cut.
const SHORT_ROWS: usize = 2;
/// Width of a floating info panel, and the tallest its text gets before it scrolls.
const INFO_WIDTH: f32 = 340.0;
const INFO_MAX_TEXT: f32 = 360.0;
/// How much covering the selected card, or another info panel, counts against a place for a new
/// info panel, compared with covering another card.
const SELECTED_CARD_WEIGHT: f32 = 3.0;
const PANEL_WEIGHT: f32 = 2.0;
/// Frames a new info panel is held at its place while its size settles.
const INFO_HOLD_FRAMES: u8 = 3;
/// Characters of a long value its tooltip shows; the panel has all of it.
const TOOLTIP_CHARS: usize = 900;
/// Widest a tooltip of a long value gets.
const TOOLTIP_WIDTH: f32 = 360.0;
/// Letter spacing of the NEW pill, as a share of its font size; room around its text.
const PILL_TRACKING: f32 = 0.12;
const PILL_PAD: Vec2 = vec2(7.0, 3.0);
/// Half the height of an accordion's chevron, and its line width.
const CHEVRON: f32 = 4.0;
const CHEVRON_STROKE: f32 = 1.5;
/// A control of the filter bar narrower than this was not measured yet.
const UNMEASURED: f32 = 1.0;
/// Narrowest an info panel's text gets so that two still sit side by side.
const INFO_MIN_WIDTH: f32 = 220.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Sort {
    /// When the app first saw the model listed; the start order for the first catalog.
    #[default]
    Newest,
    Name,
    Price,
    MostUsed,
    MyRating,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Capability {
    Img2img,
    Lora,
    Character,
    ControlNet,
}

impl Capability {
    const ALL: [Capability; 4] = [Capability::Img2img, Capability::Lora, Capability::Character, Capability::ControlNet];

    /// The capabilities the app can use: the API refuses ControlNet requests at the moment, so a
    /// model that lists it is not shown as offering it.
    fn offered() -> impl Iterator<Item = Capability> {
        Self::ALL.into_iter().filter(|capability| *capability != Capability::ControlNet || superimage_core::request::CONTROLNET_AVAILABLE)
    }

    fn label(self) -> &'static str {
        match self {
            Capability::Img2img => "img2img",
            Capability::Lora => "LoRA",
            Capability::Character => "Character",
            Capability::ControlNet => "ControlNet",
        }
    }

    fn explain(self) -> &'static str {
        match self {
            Capability::Img2img => "Image to image: starts from a picture of yours instead of noise.",
            Capability::Lora => "LoRA styles: add a trained look or concept; their trigger words go into the prompt.",
            Capability::Character => "Characters: the same person in every picture, from an embed code.",
            Capability::ControlNet => "ControlNet: keeps the edges, the pose or the depth of a guide image.",
        }
    }

    fn of(self, capabilities: &Capabilities) -> bool {
        match self {
            Capability::Img2img => capabilities.img2img,
            Capability::Lora => capabilities.lora,
            Capability::Character => capabilities.character,
            Capability::ControlNet => capabilities.controlnet,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Filters {
    text: String,
    kind: Option<ModelKind>,
    category: Option<String>,
    capabilities: Vec<Capability>,
    starred: bool,
    sort: Sort,
}

impl Filters {
    fn is_filtered(&self) -> bool {
        *self != Filters { sort: self.sort, ..Filters::default() }
    }
}

/// What the card list was computed from.
#[derive(Clone, Debug, PartialEq)]
struct ListKey {
    filters: Filters,
    fetched_at: i64,
    models: usize,
    settings: u64,
    library: u64,
}

/// LoRA styles or characters of a model.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Extra {
    Styles,
    Characters,
}

/// Chosen models, prompt, form revision, catalog time.
type ShowcaseKey = (Vec<RemoteId>, String, u64, i64);

/// A long value opened in a floating panel inside the window.
struct InfoPanel {
    id: u64,
    title: String,
    text: String,
    open: bool,
    /// Asked for again while open: comes to the front.
    raise: bool,
    /// Where it was drawn last; `None` until it was shown.
    rect: Option<Rect>,
    /// Where it opens, and the frames it was held there while its size settled (the first,
    /// measuring frame is taller than the panel, and keeping that inside the page would move it).
    spot: Option<egui::Pos2>,
    held: u8,
}

#[derive(Default)]
pub struct ModelsPage {
    filters: Filters,
    /// The remembered sort was read.
    sort_loaded: bool,
    listed: Option<(ListKey, Vec<RemoteId>)>,
    notes: Option<(u64, HashMap<RemoteId, ModelNote>)>,
    /// When each model was first listed, and what that was read for (catalog time, library
    /// revision).
    seen: Option<((i64, u64), HashMap<RemoteId, Seen>)>,
    /// Picking models for a showcase.
    showcase: bool,
    chosen: Vec<RemoteId>,
    showcase_prompt: String,
    /// The showcase's price and what it was computed from (models, prompt, form, catalog).
    showcase_price: Option<(ShowcaseKey, Option<Result<String, String>>)>,
    /// The "which model?" box is open.
    advisor: bool,
    goal: String,
    /// The detail panel was closed (until the next card is clicked).
    detail_closed: bool,
    /// The notes being typed for a model.
    note_draft: Option<(RemoteId, String)>,
    /// Styles and characters asked for once per model (a failure offers "Try again").
    requested: HashSet<(RemoteId, Extra)>,
    /// Styles or characters shown in full instead of the first few.
    expanded: HashSet<(RemoteId, Extra)>,
    /// The category the styles and the characters are narrowed to; `None`: all.
    style_category: Option<String>,
    character_category: Option<String>,
    /// Floating info panels, in the order they were opened.
    panels: Vec<InfoPanel>,
    next_panel: u64,
    /// Widths of the filter bar's controls (by [`BarItem`]) as last drawn; 0: not drawn yet.
    bar: [f32; BarItem::COUNT],
    /// The page's area (info panels stay inside it), the view of the cards, and the cards drawn
    /// in it this frame with whether each is the selected one: where a new info panel opens.
    area: Option<Rect>,
    grid: Option<Rect>,
    card_rects: Vec<(Rect, bool)>,
}

impl ModelsPage {
    /// Opens `text` in a floating panel titled `title`; a panel showing it already comes to the
    /// front instead.
    pub fn open_info(&mut self, title: &str, text: &str) {
        if let Some(panel) = self.panels.iter_mut().find(|panel| panel.title == title && panel.text == text) {
            panel.raise = true;
            return;
        }
        self.next_panel += 1;
        self.panels.push(InfoPanel {
            id: self.next_panel,
            title: title.to_owned(),
            text: text.to_owned(),
            open: true,
            raise: false,
            rect: None,
            spot: None,
            held: 0,
        });
    }

    /// The titles of the open info panels, oldest first.
    pub fn info_titles(&self) -> Vec<String> {
        self.panels.iter().map(|panel| panel.title.clone()).collect()
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    // The page's own state is taken out for the frame, so it can be changed next to `app`.
    let mut page = std::mem::take(&mut app.models);
    page.area = Some(ui.max_rect());
    page.grid = None;
    page.card_rects.clear();
    load_sort(&mut page, ui);
    refresh_notes(app, &mut page);
    refresh_seen(app, &mut page);
    let selected = app.session.selection().model.clone().filter(|id| app.session.catalog().model(id).is_some());
    if let Some(id) = selected.filter(|_| !page.detail_closed) {
        egui::Panel::right("models-detail")
            .default_size(t.size.inspector)
            .size_range(DETAIL_RANGE)
            .resizable(true)
            .frame(Frame::NONE.fill(t.surface.panel))
            .show(ui, |ui| detail(app, &mut page, ui, &t, &id));
    }
    egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
        let margin = Margin { left: t.space.pad_panel as i8, right: t.space.pad_panel as i8, top: t.space.stack as i8, bottom: 0 };
        Frame::NONE.inner_margin(margin).show(ui, |ui| {
            filter_bar(app, &mut page, ui, &t);
            if page.showcase {
                ui.add_space(t.space.stack);
                showcase_bar(app, &mut page, ui, &t);
            }
            if page.advisor {
                ui.add_space(t.space.stack);
                advisor(app, &mut page, ui, &t);
            }
            ui.add_space(t.space.stack);
            cards(app, &mut page, ui, &t);
        });
    });
    info_panels(app, &mut page, ui, &t);
    app.models = page;
}

// --- Data ------------------------------------------------------------------------------------------

/// Where the chosen sort is remembered (with egui's memory, across starts).
fn sort_memory() -> Id {
    Id::unique("models-sort-order")
}

fn load_sort(page: &mut ModelsPage, ui: &Ui) {
    if !page.sort_loaded {
        page.sort_loaded = true;
        if let Some(sort) = ui.data_mut(|data| data.get_persisted::<Sort>(sort_memory())) {
            page.filters.sort = sort;
        }
    }
}

fn refresh_notes(app: &App, page: &mut ModelsPage) {
    let revision = app.session.library_revision();
    if page.notes.as_ref().is_some_and(|(seen, _)| *seen == revision) {
        return;
    }
    let notes = app.session.library().model_notes().unwrap_or_default().into_iter().map(|note| (note.model_id.clone(), note)).collect();
    page.notes = Some((revision, notes));
}

/// Reads when each model was first listed again after a refresh or a library change.
fn refresh_seen(app: &App, page: &mut ModelsPage) {
    let key = (app.session.catalog().fetched_at, app.session.library_revision());
    if page.seen.as_ref().is_some_and(|(read, _)| *read == key) {
        return;
    }
    page.seen = Some((key, c::first_seen_of(&app.session)));
}

fn seen_of(page: &ModelsPage, model: &Model) -> Seen {
    page.seen.as_ref().and_then(|(_, seen)| seen.get(&model.id).copied()).unwrap_or_else(|| Seen::assumed(&model.title))
}

fn note_of(page: &ModelsPage, id: &RemoteId) -> ModelNote {
    page.notes.as_ref().and_then(|(_, notes)| notes.get(id).cloned()).unwrap_or_else(|| ModelNote { model_id: id.clone(), ..ModelNote::default() })
}

/// The ids of the models to show, filtered and sorted (starred first), cached until something they depend on changes.
fn listed(app: &App, page: &mut ModelsPage) -> Vec<RemoteId> {
    let catalog = app.session.catalog();
    let key = ListKey {
        filters: page.filters.clone(),
        fetched_at: catalog.fetched_at,
        models: catalog.models.len(),
        settings: app.session.settings_revision(),
        library: app.session.library_revision(),
    };
    if let Some((seen, ids)) = &page.listed
        && *seen == key
    {
        return ids.clone();
    }
    let filters = &page.filters;
    let text = filters.text.trim().to_lowercase();
    let starred = &app.session.settings().favorite_models;
    let mut models: Vec<&Model> = catalog
        .models
        .iter()
        .filter(|model| filters.kind.is_none_or(|kind| model.kind() == kind))
        .filter(|model| filters.category.as_ref().is_none_or(|category| model.has_category(category)))
        .filter(|model| filters.capabilities.iter().all(|capability| capability.of(&model.capabilities)))
        .filter(|model| !filters.starred || starred.contains(&model.id.0))
        .filter(|model| {
            text.is_empty()
                || model.title.to_lowercase().contains(&text)
                || model.slug.to_lowercase().contains(&text)
                || model.description.to_lowercase().contains(&text)
                || model.categories.iter().any(|category| category.name.to_lowercase().contains(&text))
        })
        .collect();
    let notes = page.notes.as_ref().map(|(_, notes)| notes);
    let note = |model: &Model| notes.and_then(|notes| notes.get(&model.id));
    let low_price = |model: &Model| model.price_range().map_or(f64::INFINITY, |(low, _)| low);
    let first_seen: HashMap<&RemoteId, i64> = models.iter().map(|model| (&model.id, seen_of(page, model).first_seen)).collect();
    let time = |model: &Model| first_seen.get(&model.id).copied().unwrap_or(i64::MIN);
    models.sort_by(|a, b| {
        let by_star = starred.contains(&b.id.0).cmp(&starred.contains(&a.id.0));
        let by_sort = match filters.sort {
            Sort::Newest => time(b).cmp(&time(a)),
            Sort::Name => std::cmp::Ordering::Equal,
            Sort::Price => a.kind().uses_gems().cmp(&b.kind().uses_gems()).then(low_price(a).total_cmp(&low_price(b))),
            Sort::MostUsed => note(b).map_or(0, |note| note.uses).cmp(&note(a).map_or(0, |note| note.uses)),
            Sort::MyRating => note(b).map_or(0, |note| note.rating).cmp(&note(a).map_or(0, |note| note.rating)),
        };
        by_star.then(by_sort).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
    });
    let ids: Vec<RemoteId> = models.into_iter().map(|model| model.id.clone()).collect();
    page.listed = Some((key, ids.clone()));
    ids
}

/// Category names offered by the filter (names repeat across the API's lists: shown once).
fn category_names(app: &App) -> Vec<String> {
    let catalog = app.session.catalog();
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let all = catalog
        .categories
        .iter()
        .map(|category| &category.name)
        .chain(catalog.models.iter().flat_map(|model| model.categories.iter().map(|category| &category.name)));
    for name in all.filter(|name| !name.trim().is_empty()) {
        names.entry(name.trim().to_lowercase()).or_insert_with(|| name.trim().to_owned());
    }
    names.into_values().collect()
}

/// "1-1.5 credits", "60 gems".
fn price_text(model: &Model) -> Option<String> {
    let (low, high) = model.price_range()?;
    let unit = if model.kind().uses_gems() { "gems" } else { "credits" };
    let amount = superimage_core::cost::amount;
    Some(if (low - high).abs() < 1e-9 { format!("{} {unit}", amount(low)) } else { format!("{}-{} {unit}", amount(low), amount(high)) })
}

fn kind_color(t: &Tokens, model: &Model) -> Color32 {
    if model.kind().uses_gems() { t.status.badge } else { t.text.muted }
}

/// "First seen 3 days ago, new for 11 more days" or, for the first catalog, where its order
/// comes from.
fn first_seen_text(seen: &Seen, now: i64) -> String {
    if seen.initial {
        "Listed before the app started keeping track".to_owned()
    } else if seen.is_new(now) {
        let days = seen.days_left(now);
        format!("First seen {}, new for {days} more day{}", super::when(seen.first_seen), if days == 1 { "" } else { "s" })
    } else {
        format!("First seen {}", super::when(seen.first_seen))
    }
}

/// The "i" beside "first seen": where the date comes from.
const FIRST_SEEN_HELP: &str = "Supermachine's model list has no dates. The app notes when a model first shows up in it and marks it NEW for 14 days. \
Models that were already listed the first time keep the order of the \"New\" tab on supermachine.art.";

// --- Filter bar ------------------------------------------------------------------------------------

/// One control of the filter bar with its "i": the unit the bar wraps by.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BarItem {
    Search,
    Kinds,
    Category,
    Capabilities,
    Starred,
    Sort,
    Clear,
    Showcase,
    Advisor,
    Refresh,
}

impl BarItem {
    const COUNT: usize = 10;
    /// What to look for.
    const FIND: [BarItem; 2] = [BarItem::Search, BarItem::Kinds];
    /// What narrows and orders the cards.
    const REFINE: [BarItem; 5] = [BarItem::Category, BarItem::Capabilities, BarItem::Starred, BarItem::Sort, BarItem::Clear];
    /// What acts on the catalog.
    const ACTIONS: [BarItem; 3] = [BarItem::Showcase, BarItem::Advisor, BarItem::Refresh];
}

/// One row of the filter bar: groups from the left (a section gap apart), and a group pushed to
/// the right end.
#[derive(Debug, Default)]
struct BarRow {
    left: Vec<Vec<BarItem>>,
    right: Vec<BarItem>,
}

/// The filter bar in three groups: find (search, kind), refine (category, capabilities, starred,
/// sort) and actions (showcase, Claude, refresh).
/// - One row when all fit, the actions at its right end.
/// - Else find and actions on the first row, refine on the second.
/// - Else the controls wrap, a control (with its "i") at a time, into as few rows as fit.
///
/// Every row is as tall as a control and centres its controls on one line, and nothing scrolls or
/// is cut off. Rows are planned from the widths the controls had when last drawn (each measured at
/// its natural width); a control not measured yet is measured in a pass that is not shown.
fn filter_bar(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens) {
    let categories = category_names(app);
    let filtered = page.filters.is_filtered();
    let shown = |items: &[BarItem]| -> Vec<BarItem> { items.iter().copied().filter(|item| *item != BarItem::Clear || filtered).collect() };
    let (find, refine, actions) = (shown(&BarItem::FIND), shown(&BarItem::REFINE), shown(&BarItem::ACTIONS));
    let width = ui.available_width();
    let gap = t.space.section;
    // Between two controls of a group: the row's spacing and an inline gap.
    let apart = ui.spacing().item_spacing.x + t.space.inline;
    let widths = page.bar;
    let span = |items: &[BarItem]| items.iter().map(|item| widths[*item as usize]).sum::<f32>() + apart * items.len().saturating_sub(1) as f32;
    let measured = find.iter().chain(&refine).chain(&actions).all(|item| widths[*item as usize] >= UNMEASURED);
    let rows: Vec<BarRow> = if !measured {
        // Every control alone on a row, at its natural width; this pass is not shown.
        ui.ctx().request_discard("measuring the models filter bar");
        find.iter().chain(&refine).chain(&actions).map(|item| BarRow { left: vec![vec![*item]], right: Vec::new() }).collect()
    } else if span(&find) + gap + span(&refine) + gap + span(&actions) <= width {
        vec![BarRow { left: vec![find, refine], right: actions }]
    } else if span(&find) + gap + span(&actions) <= width && span(&refine) <= width {
        vec![BarRow { left: vec![find], right: actions }, BarRow { left: vec![refine], right: Vec::new() }]
    } else {
        // The reading order first; the actions before the refinements only if that saves a row.
        let in_order: Vec<BarItem> = find.iter().chain(&refine).chain(&actions).copied().collect();
        let actions_first: Vec<BarItem> = find.iter().chain(&actions).chain(&refine).copied().collect();
        let (a, b) = (wrap_bar(&in_order, &widths, apart, width), wrap_bar(&actions_first, &widths, apart, width));
        let packed = if b.len() < a.len() { b } else { a };
        packed.into_iter().map(|items| BarRow { left: vec![items], right: Vec::new() }).collect()
    };
    let mut drawn = page.bar;
    for (index, row) in rows.iter().enumerate() {
        if index > 0 {
            ui.add_space(t.space.stack);
        }
        ui.horizontal(|ui| {
            ui.set_min_height(t.size.control_md);
            for (group, items) in row.left.iter().enumerate() {
                if group > 0 {
                    ui.add_space(gap - ui.spacing().item_spacing.x);
                }
                bar_items(app, page, ui, t, items, &categories, &mut drawn);
            }
            if !row.right.is_empty() {
                // At least a section gap after the left groups (their last control's spacing and the
                // rest), as the plan above counted it.
                let room = ui.available_width() - span(&row.right);
                ui.add_space(room.max(gap - ui.spacing().item_spacing.x));
                bar_items(app, page, ui, t, &row.right, &categories, &mut drawn);
            }
        });
    }
    // A control that changed its width (a filter appeared, "updated …" grew) plans the rows again.
    if drawn.iter().zip(page.bar).any(|(now, before)| (now - before).abs() > 0.5) {
        ui.ctx().request_repaint();
    }
    page.bar = drawn;
}

/// `items` in order into rows no wider than `width`; a control never breaks.
fn wrap_bar(items: &[BarItem], widths: &[f32; BarItem::COUNT], apart: f32, width: f32) -> Vec<Vec<BarItem>> {
    let mut rows: Vec<Vec<BarItem>> = Vec::new();
    let mut used = 0.0;
    for item in items {
        let item_width = widths[*item as usize];
        match rows.last_mut() {
            Some(row) if used + apart + item_width <= width => {
                row.push(*item);
                used += apart + item_width;
            }
            _ => {
                rows.push(vec![*item]);
                used = item_width;
            }
        }
    }
    rows
}

/// Draws `items` side by side, each at its natural width (a dropdown would shrink to a narrow
/// rest of the row and look as if it fitted), and notes their widths in `drawn`.
#[allow(clippy::too_many_arguments)]
fn bar_items(
    app: &mut App,
    page: &mut ModelsPage,
    ui: &mut Ui,
    t: &Tokens,
    items: &[BarItem],
    categories: &[String],
    drawn: &mut [f32; BarItem::COUNT],
) {
    let wide = ui.ctx().content_rect().width().max(ui.available_width());
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            ui.add_space(t.space.inline);
        }
        let rect = Rect::from_min_size(ui.cursor().min, vec2(wide, t.size.control_md));
        let builder = egui::UiBuilder::new().max_rect(rect).layout(Layout::left_to_right(Align::Center));
        let placed = ui.scope_builder(builder, |ui| bar_item(app, page, ui, *item, categories));
        drawn[*item as usize] = placed.response.rect.width();
    }
}

fn bar_item(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, item: BarItem, categories: &[String]) {
    let filters = &mut page.filters;
    match item {
        BarItem::Search => {
            widgets::text_field(ui, &mut filters.text, "Search models", SEARCH_WIDTH);
        }
        BarItem::Kinds => {
            for (kind, label) in
                [(None, "All"), (Some(ModelKind::Classic), "Classic"), (Some(ModelKind::GemImage), "Premium"), (Some(ModelKind::Video), "Video")]
            {
                if widgets::chip(ui, label, filters.kind == kind).clicked() {
                    filters.kind = kind;
                }
            }
            widgets::info(
                ui,
                "Classic models cost credits (1-3 per picture) and share one form. Premium image and video models cost gems and bring their own settings.",
            );
        }
        BarItem::Category => {
            let options: Vec<(Option<String>, String)> = std::iter::once((None, "All categories".to_owned()))
                .chain(categories.iter().map(|name| (Some(name.clone()), name.clone())))
                .collect();
            if let Some(category) = widgets::dropdown(ui, "models-category", "Category", &filters.category, &options, FILTER_WIDTH) {
                filters.category = category;
            }
        }
        BarItem::Capabilities => {
            for capability in Capability::offered() {
                let on = filters.capabilities.contains(&capability);
                if widgets::chip(ui, capability.label(), on).on_hover_text(capability.explain()).clicked() {
                    if on {
                        filters.capabilities.retain(|other| *other != capability);
                    } else {
                        filters.capabilities.push(capability);
                    }
                }
            }
            widgets::info(
                ui,
                "Show only models that can do all the ticked things: start from your picture (img2img), LoRA styles, consistent characters.",
            );
        }
        BarItem::Starred => {
            if widgets::chip(ui, "Starred", filters.starred).on_hover_text("Only the models you starred").clicked() {
                filters.starred = !filters.starred;
            }
        }
        BarItem::Sort => {
            let sorts = [
                (Sort::Newest, "Newest".to_owned()),
                (Sort::Name, "By name".to_owned()),
                (Sort::Price, "Cheapest first".to_owned()),
                (Sort::MostUsed, "Most used".to_owned()),
                (Sort::MyRating, "My rating".to_owned()),
            ];
            if let Some(sort) = widgets::dropdown(ui, "models-sort", "Sort models", &filters.sort, &sorts, FILTER_WIDTH) {
                filters.sort = sort;
                ui.data_mut(|data| data.insert_persisted(sort_memory(), sort));
            }
            widgets::info(ui, FIRST_SEEN_HELP);
        }
        BarItem::Clear => {
            if widgets::button(ui, "Clear filters", Variant::Ghost).clicked() {
                *filters = Filters { sort: filters.sort, ..Filters::default() };
            }
        }
        BarItem::Showcase => {
            if widgets::chip(ui, "Showcase", page.showcase).clicked() {
                page.showcase = !page.showcase;
            }
            widgets::info(ui, "Showcase: tick several models and make one picture with each, from the same prompt and seed, to compare them.");
        }
        BarItem::Advisor => {
            if widgets::chip(ui, "Ask Claude", page.advisor)
                .on_hover_text("Not sure which model? Claude recommends one for what you want to make.")
                .clicked()
            {
                page.advisor = !page.advisor;
            }
        }
        BarItem::Refresh => refresh_button(app, ui),
    }
}

fn refresh_button(app: &mut App, ui: &mut Ui) {
    let busy = app.session.busy(&TaskKind::Catalog);
    let enabled = !busy && app.session.enabled(c::MODELS_REFRESH);
    let response = ui.add_enabled(enabled, |ui: &mut Ui| {
        widgets::named(widgets::icon_text_button(ui, Icon::Refresh, "Refresh", Variant::Ghost), "Refresh models")
    });
    let response = match app.session.disabled_reason(c::MODELS_REFRESH) {
        Some(why) => response.on_disabled_hover_text(why),
        None => response
            .on_hover_text("Loads the model list from Supermachine again (it is refreshed by itself twice a day). New models get a NEW badge."),
    };
    if response.clicked() {
        app.run(c::MODELS_REFRESH, json!({}));
    }
    if busy {
        widgets::progress(ui, None, BUSY_BAR);
    } else {
        let fetched = app.session.catalog().fetched_at;
        widgets::faint(ui, if fetched > 0 { format!("updated {}", super::when(fetched)) } else { "never loaded".to_owned() });
    }
}

// --- Showcase and advisor --------------------------------------------------------------------------

fn block(t: &Tokens) -> Frame {
    Frame::NONE
        .fill(t.state.wash)
        .stroke(t.hairline())
        .corner_radius(CornerRadius::same(t.radius.surface))
        .inner_margin(Margin::symmetric(t.space.item as i8, t.space.stack as i8))
}

/// The price of the showcase as the engine would queue it (the form's size where a model offers
/// it), or why it has none, cached per choice, prompt and form revision. `None`: nothing to price
/// yet.
fn showcase_cost(app: &mut App, page: &mut ModelsPage, prompt: &str) -> Option<Result<String, String>> {
    let key = (page.chosen.clone(), prompt.to_owned(), app.session.revision(), app.session.catalog().fetched_at);
    if page.showcase_price.as_ref().is_none_or(|(computed, _)| *computed != key) {
        let price = (!page.chosen.is_empty() && !prompt.is_empty()).then(|| {
            let plan = app.session.execute(c::GENERATE_SHOWCASE, &json!({"models": page.chosen, "prompt": prompt, "estimate": true}));
            let plan = plan.map_err(|error| error.to_string())?;
            let estimate = serde_json::from_value::<superimage_core::Estimate>(plan["estimate"].clone()).map_err(|error| error.to_string())?;
            Ok(estimate.describe())
        });
        page.showcase_price = Some((key, price));
    }
    page.showcase_price.as_ref().and_then(|(_, price)| price.clone())
}

fn showcase_bar(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens) {
    page.chosen.retain(|id| app.session.catalog().model(id).is_some());
    let form_prompt = app.session.draft().prompt.trim().to_owned();
    block(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            widgets::hud(ui, "Showcase");
            widgets::info(ui, "Every ticked model makes one picture from the same prompt and seed, at the Create form's size where the model offers it (else its default). The pictures land in the Library, so you can compare them there.");
            widgets::faint(ui, "Tick the models to compare on their cards.");
        });
        ui.add_space(t.space.stack);
        ui.horizontal_wrapped(|ui| {
            widgets::text_field(ui, &mut page.showcase_prompt, "Showcase prompt", WIDE_FIELD);
            widgets::info(ui, "The prompt every model gets. Empty: the prompt of the Create form.");
            let prompt = if page.showcase_prompt.trim().is_empty() { form_prompt.clone() } else { page.showcase_prompt.trim().to_owned() };
            let count = page.chosen.len();
            let (price, problem) = match showcase_cost(app, page, &prompt) {
                Some(Ok(cost)) => (cost, None),
                Some(Err(problem)) => ("cannot be made".to_owned(), Some(problem)),
                None => ("price after a prompt".to_owned(), None),
            };
            widgets::mono(ui, format!("{count} model{} · {price}", if count == 1 { "" } else { "s" }))
                .on_hover_text(problem.as_deref().unwrap_or("The price of exactly these pictures. The app asks before spending above your limit."));
            let why = if count == 0 {
                Some("Tick at least one model.")
            } else if prompt.is_empty() {
                Some("Write a prompt for the showcase.")
            } else {
                app.session.disabled_reason(c::GENERATE_SHOWCASE)
            };
            let response = ui.add_enabled(why.is_none(), |ui: &mut Ui| widgets::icon_text_button(ui, Icon::Create, "Generate showcase", Variant::Primary));
            let response = match why {
                Some(why) => response.on_disabled_hover_text(why),
                None => response,
            };
            if response.clicked()
                && let Some(answer) = app.run(c::GENERATE_SHOWCASE, json!({"models": page.chosen, "prompt": prompt}))
            {
                let images = answer["images"].as_u64().unwrap_or(count as u64);
                app.toast(NoticeKind::Success, "Showcase queued", format!("{} from {}. They appear in the Library.", crate::widgets::count(images, "picture", "pictures"), crate::widgets::count(count, "model", "models")));
            }
            if count > 0 && widgets::button(ui, "Untick all", Variant::Ghost).clicked() {
                page.chosen.clear();
            }
        });
    });
}

fn advisor(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens) {
    let busy = app.session.busy(&TaskKind::Claude(ClaudeTask::Advisor));
    let why = app.session.disabled_reason(c::CLAUDE_ADVISE);
    block(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            icons::show(ui, Icon::Claude, t.size.icon_sm, t.text.muted);
            ui.label(RichText::new("Not sure which model? Ask Claude").family(theme::semibold()).size(t.font.label));
            widgets::info(ui, ClaudeTask::Advisor.help());
        });
        ui.add_space(t.space.stack);
        ui.horizontal_wrapped(|ui| {
            let field = widgets::text_field(ui, &mut page.goal, "What do you want to make?", WIDE_FIELD);
            let enter = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let ready = why.is_none() && !page.goal.trim().is_empty();
            let response = ui.add_enabled(ready, |ui: &mut Ui| widgets::icon_text_button(ui, Icon::Send, "Ask Claude for a model", Variant::Accent));
            let response = match why {
                Some(why) => response.on_disabled_hover_text(why),
                None if page.goal.trim().is_empty() => response.on_disabled_hover_text("Describe what you want to make first."),
                None => response,
            };
            if (response.clicked() || enter) && ready {
                app.run(c::CLAUDE_ADVISE, json!({"goal": page.goal.trim()}));
            }
            if busy {
                widgets::progress(ui, None, BUSY_BAR);
                widgets::muted(ui, "Claude is comparing the models…");
            }
        });
        if let Some(why) = why.filter(|_| !busy) {
            ui.horizontal(|ui| {
                icons::show(ui, Icon::Info, t.size.icon_sm, t.text.faint);
                widgets::faint(ui, why);
            });
        }
        if let Some(error) = app.session.claude().error(ClaudeTask::Advisor) {
            ui.label(RichText::new(error).size(t.font.caption).color(t.status.bad.fg));
        }
        let advice = app.session.claude().advice.clone();
        let goal = app.session.claude().advice_goal.clone();
        if let Some(advice) = advice {
            ui.add_space(t.space.stack);
            if !goal.is_empty() {
                widgets::faint(ui, format!("For \"{goal}\""));
            }
            if !advice.summary.is_empty() {
                widgets::muted(ui, &advice.summary);
            }
            for recommendation in &advice.recommendations {
                ui.add_space(t.space.stack);
                let model =
                    app.session.catalog().find(&recommendation.model_id).or_else(|| app.session.catalog().find(&recommendation.title)).cloned();
                let title = model.as_ref().map_or_else(|| recommendation.title.clone(), |model| model.title.clone());
                ui.label(RichText::new(&title).family(theme::semibold()).size(t.font.label));
                if !recommendation.why.is_empty() {
                    ui.label(RichText::new(&recommendation.why).size(t.font.label).color(t.text.normal));
                }
                if !recommendation.tips.is_empty() {
                    widgets::faint(ui, &recommendation.tips);
                }
                ui.horizontal(|ui| match &model {
                    Some(model) => {
                        if widgets::button(ui, &format!("Use {title}"), Variant::Secondary)
                            .on_hover_text("Switch the Create form to this model")
                            .clicked()
                        {
                            use_in_create(app, model);
                        }
                        if widgets::button(ui, &format!("Show {title}"), Variant::Ghost).on_hover_text("Show its details here").clicked() {
                            app.run(c::MODELS_SELECT, json!({"model": model.id}));
                            page.detail_closed = false;
                        }
                    }
                    None => {
                        widgets::faint(ui, "This model is not in the catalog (refresh the models).");
                    }
                });
            }
        }
    });
}

fn use_in_create(app: &mut App, model: &Model) -> bool {
    if app.run(c::DRAFT_SET_MODEL, json!({"model": model.id})).is_some() {
        app.go(Page::Create);
        true
    } else {
        false
    }
}

// --- Cards -----------------------------------------------------------------------------------------

fn cards(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens) {
    if app.session.catalog().is_empty() {
        catalog_empty(app, ui);
        return;
    }
    let ids = listed(app, page);
    if ids.is_empty() {
        if widgets::empty_state(ui, Icon::Search, "No model matches", "Try other words or fewer filters.", Some("Clear filters")) {
            page.filters = Filters { sort: page.filters.sort, ..Filters::default() };
        }
        return;
    }
    // Room around the grid for a card's selection ring, also while the card is lifted (the top
    // row's ring was cut off), plus a pixel for the ring's soft edge.
    let ring = RING_GAP + FOCUS + CARD_LIFT + 1.0;
    let width = ui.available_width() - 2.0 * ring;
    let columns = ((width + CARD_GAP) / (CARD_MIN_WIDTH + CARD_GAP)).floor().max(1.0) as usize;
    let card_width = ((width - CARD_GAP * (columns as f32 - 1.0)) / columns as f32).floor().max(1.0);
    let size = vec2(card_width, (card_width * CARD_IMAGE_ASPECT).round() + CARD_INFO);
    let rows = ids.len().div_ceil(columns);
    let selected = app.session.selection().model.clone();
    let now = now_millis();
    let shown = ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = CARD_GAP;
        egui::ScrollArea::vertical().id_salt("models-grid").auto_shrink([false, false]).content_margin(Margin::same(ring as i8)).show_rows(
            ui,
            size.y,
            rows,
            |ui, range| {
                for row in range {
                    let start = row * columns;
                    let end = (start + columns).min(ids.len());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = CARD_GAP;
                        for id in &ids[start..end] {
                            let Some(model) = app.session.catalog().model(id).cloned() else { continue };
                            let seen = seen_of(page, &model);
                            card(app, page, ui, t, &model, size, selected.as_ref() == Some(id), seen.is_new(now));
                        }
                    });
                }
            },
        )
    });
    page.grid = Some(shown.inner.inner_rect);
}

fn catalog_empty(app: &mut App, ui: &mut Ui) {
    if !app.session.has_key() {
        if widgets::empty_state(
            ui,
            Icon::Models,
            "Add your API key to see the models",
            "The model list comes from your Supermachine account.",
            Some("Add API key"),
        ) {
            app.dialog = Some(Dialog::AddProfile { name: "My account".into(), key: String::new() });
        }
    } else if app.session.busy(&TaskKind::Catalog) {
        widgets::empty_state(ui, Icon::Models, "Loading the models…", "This takes a few seconds.", None);
    } else if widgets::empty_state(ui, Icon::Models, "No models loaded", "The model list could not be loaded yet.", Some("Load models")) {
        app.run(c::MODELS_REFRESH, json!({}));
    }
}

/// A model's picture in `rect` with rounded `corners`, cross-fading in when it arrives; a quiet
/// placeholder until then (or when there is none).
fn picture(app: &mut App, ui: &Ui, t: &Tokens, rect: Rect, corners: CornerRadius, model: &Model, id: Id) {
    let painter = ui.painter();
    // The well with a wash over it: sunken alone is white in the light theme, like the card.
    painter.rect_filled(rect, corners, t.surface.sunken);
    painter.rect_filled(rect, corners, t.state.wash);
    let texture = model.featured_image.as_deref().and_then(|url| app.images.web(url));
    let shown = arrival(ui, id, texture.is_some(), &t.fx);
    if shown < 1.0 {
        let icon = if model.kind() == ModelKind::Video { Icon::Video } else { Icon::Models };
        icons::paint(ui, rect, icon, PLACEHOLDER_ICON, fade(t.text.faint, 1.0 - shown));
    }
    if let Some(texture) = texture {
        let uv = cover_uv(texture.resolution_vec2(), rect.size());
        painter.add(rounded_image(rect, corners, texture.id(), uv, fade(NO_TINT, shown)));
    }
}

/// The NEW pill: filled, in capitals, at `min` (its top left). Returns where it went.
fn new_pill(ui: &Ui, t: &Tokens, min: egui::Pos2) -> Rect {
    let format = egui::TextFormat {
        font_id: FontId::new(t.font.hud, theme::hud()),
        color: t.text.on_accent,
        extra_letter_spacing: t.font.hud * PILL_TRACKING,
        ..Default::default()
    };
    let galley = ui.painter().layout_job(egui::text::LayoutJob::single_section("NEW".to_owned(), format));
    let rect = Rect::from_min_size(min, galley.size() + 2.0 * PILL_PAD);
    ui.painter().rect_filled(rect, CornerRadius::same(t.radius.control), t.accent.strong);
    ui.painter().galley(rect.min + PILL_PAD, galley, t.text.on_accent);
    rect
}

/// One model as a card: picture, title, kind, price, capabilities, star, my rating, NEW, and in
/// showcase mode a check box.
#[allow(clippy::too_many_arguments)]
fn card(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model, size: Vec2, selected: bool, new: bool) {
    let (slot, response) = ui.allocate_exact_size(size, Sense::click());
    let name = model.title.clone();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, &name));
    if !ui.is_rect_visible(slot.expand(RING_GAP + FOCUS)) {
        return;
    }
    page.card_rects.push((slot, selected));
    let fx = &t.fx;
    // Also while the pointer rests on the star or the check box over the picture.
    let hovered = widgets::pointer_over(ui, &response) || response.has_focus();
    let hover = ui.ctx().animate_bool_with_time_and_easing(
        response.id.with("hover"),
        hovered,
        if hovered { fx.motion.hover_in } else { fx.motion.hover_out },
        ease_standard,
    );
    let rect = slot.translate(vec2(0.0, -CARD_LIFT * hover));
    let radius = CornerRadius::same(t.radius.surface);
    let painter = ui.painter();
    paint_shadows(painter, rect, radius, &lerp_shadows(&fx.elevation.card, &fx.elevation.card_hover, hover));
    painter.rect_filled(rect, radius, t.surface.raised);
    let image = Rect::from_min_size(rect.min, vec2(size.x, (size.x * CARD_IMAGE_ASPECT).round()));
    let top = CornerRadius { nw: t.radius.surface, ne: t.radius.surface, sw: 0, se: 0 };
    picture(app, ui, t, image, top, model, response.id);
    let painter = ui.painter();
    painter.rect_stroke(rect, radius, t.hairline(), StrokeKind::Inside);
    let ring = CornerRadius::same(t.radius.surface + RING_GAP as u8);
    if selected {
        painter.rect_stroke(rect.expand(RING_GAP), ring, Stroke::new(FOCUS, t.accent.solid), StrokeKind::Outside);
    } else if response.has_focus() {
        painter.rect_stroke(rect.expand(RING_GAP), ring, Stroke::new(FOCUS, t.line.focus), StrokeKind::Outside);
    }
    // Text part: title with my rating as dots at its right, then kind and price, then the
    // capabilities that fit (the rest behind "+N").
    let info = Rect::from_min_max(pos2(rect.left(), image.bottom()), rect.max).shrink(CARD_PAD);
    let rating = note_of(page, &model.id).rating;
    let dots = if rating == 0 { 0.0 } else { f32::from(rating) * DOT_STEP + t.space.inline };
    let title = widgets::elided(ui, &model.title, FontId::new(t.font.title, theme::semibold()), t.text.normal, info.width() - dots);
    let title_height = title.size().y;
    ui.painter().galley(info.min, title, t.text.normal);
    for star in 0..rating {
        let center = pos2(info.right() - f32::from(rating - 1 - star) * DOT_STEP - DOT_RADIUS, info.top() + title_height / 2.0);
        ui.painter().circle_filled(center, DOT_RADIUS, t.status.badge);
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(Rect::from_min_max(pos2(info.left(), info.top() + title_height + t.space.inline), info.max))
            .layout(Layout::top_down(Align::Min)),
    );
    // Rows as tall as their badges, not as a control.
    child.spacing_mut().interact_size.y = 0.0;
    child.spacing_mut().item_spacing = vec2(t.space.inline, t.space.inline);
    child.horizontal(|ui| {
        widgets::badge(ui, model.kind().label(), kind_color(t, model));
        if let Some(price) = price_text(model) {
            icons::show(ui, if model.kind().uses_gems() { Icon::Gems } else { Icon::Credits }, t.size.icon_sm, kind_color(t, model));
            // The mono face has fixed-width digits: prices line up from card to card.
            widgets::mono(ui, price);
        }
    });
    child.horizontal(|ui| {
        let all: Vec<Capability> = Capability::offered().filter(|capability| capability.of(&model.capabilities)).collect();
        let gap = ui.spacing().item_spacing.x;
        let mut used = 0.0;
        let mut shown = 0;
        for (index, capability) in all.iter().enumerate() {
            let width = widgets::badge_width(ui, capability.label());
            let rest = all.len() - index - 1;
            let reserve = if rest > 0 { gap + widgets::badge_width(ui, &format!("+{rest}")) } else { 0.0 };
            if used + width + reserve > info.width() {
                break;
            }
            widgets::badge(ui, capability.label(), t.text.faint).on_hover_text(capability.explain());
            used += width + gap;
            shown += 1;
        }
        if shown < all.len() {
            let hidden: Vec<&str> = all[shown..].iter().map(|capability| capability.explain()).collect();
            widgets::badge(ui, &format!("+{}", all.len() - shown), t.text.faint).on_hover_text(hidden.join("\n"));
        }
    });
    // Controls over the picture.
    let starred = app.session.settings().favorite_models.contains(&model.id.0);
    let star_rect = Rect::from_min_size(pos2(image.right() - CARD_INSET - STAR_SIDE, image.top() + CARD_INSET), vec2(STAR_SIDE, STAR_SIDE));
    let star_label = if starred { format!("Unstar {}", model.title) } else { format!("Star {}", model.title) };
    if star_toggle(ui, t, star_rect, starred, &star_label, &model.id).clicked() {
        app.run(c::MODELS_TOGGLE_FAVORITE, json!({"model": model.id}));
    }
    let mut corner = image.min + vec2(CARD_INSET, CARD_INSET);
    if page.showcase {
        let chosen = page.chosen.contains(&model.id);
        let box_rect = Rect::from_min_size(corner, vec2(CHECKBOX_SIDE, CHECKBOX_SIDE));
        if checkbox(ui, t, box_rect, chosen, &format!("Include {} in the showcase", model.title), &model.id).clicked() {
            if chosen {
                page.chosen.retain(|id| id != &model.id);
            } else {
                page.chosen.push(model.id.clone());
            }
        }
        corner.x = box_rect.right() + t.space.inline;
    }
    if new {
        let pill = new_pill(ui, t, pos2(corner.x, corner.y + (CHECKBOX_SIDE - t.font.hud) / 2.0 - PILL_PAD.y));
        let badge = ui.interact(pill, ui.make_persistent_id(("new", &model.id)), Sense::hover());
        badge.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, "New"));
        badge.on_hover_text("New on Supermachine: first seen in the last 14 days.");
    }
    let response =
        response.on_hover_text(if model.description.is_empty() { model.title.clone() } else { model.description.chars().take(240).collect() });
    if response.clicked() {
        app.run(c::MODELS_SELECT, json!({"model": model.id}));
        page.detail_closed = false;
    }
}

/// The star on a card: a toggle drawn over the picture.
/// `key` keeps the id stable while the label changes with the state (focus survives a toggle).
fn star_toggle(ui: &mut Ui, t: &Tokens, rect: Rect, on: bool, label: &str, key: &RemoteId) -> Response {
    let response = ui.interact(rect, ui.make_persistent_id(("star", key)), Sense::click());
    let radius = CornerRadius::same(t.radius.control);
    ui.painter().rect_filled(rect, radius, if response.hovered() { t.surface.raised } else { t.surface.scrim });
    let ink = if on { t.status.badge } else { t.text.on_accent };
    if on {
        ui.painter().circle_filled(rect.center(), DOT_RADIUS + 0.4, ink);
    }
    icons::paint(ui, rect, Icon::Star, t.size.icon_sm, ink);
    if response.has_focus() {
        ui.painter().rect_stroke(rect.expand(FOCUS), radius, Stroke::new(FOCUS, t.line.focus), StrokeKind::Outside);
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, label));
    response.on_hover_text(label)
}

/// The showcase check box over a card's picture: the gallery's round check badge.
fn checkbox(ui: &mut Ui, t: &Tokens, rect: Rect, on: bool, label: &str, key: &RemoteId) -> Response {
    let response = ui.interact(rect, ui.make_persistent_id(("pick", key)), Sense::click());
    paint_check_badge(ui.painter(), rect.center(), on, &t.fx);
    if response.has_focus() {
        ui.painter().circle_stroke(rect.center(), rect.width() / 2.0 + FOCUS, Stroke::new(FOCUS, t.line.focus));
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, label));
    response.on_hover_text(label)
}

// --- Detail ----------------------------------------------------------------------------------------

fn detail(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, id: &RemoteId) {
    let Some(model) = app.session.catalog().model(id).cloned() else { return };
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), t.size.panel_header), Sense::hover());
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
    let mut header =
        ui.new_child(egui::UiBuilder::new().max_rect(rect.shrink2(vec2(t.space.pad_panel, 0.0))).layout(Layout::left_to_right(Align::Center)));
    header.label(RichText::new("Model details").family(theme::semibold()).size(t.font.title));
    header.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if widgets::icon_button(ui, Icon::Close, "Close the model details", t.size.control_sm, false).clicked() {
            page.detail_closed = true;
        }
    });
    egui::ScrollArea::vertical().id_salt("models-detail-scroll").auto_shrink([false, false]).show(ui, |ui| {
        Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| detail_body(app, page, ui, t, &model));
    });
}

fn detail_body(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model) {
    let now = now_millis();
    let seen = seen_of(page, model);
    // Picture.
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, (width * DETAIL_IMAGE_ASPECT).round()), Sense::hover());
    picture(app, ui, t, rect, CornerRadius::same(t.radius.surface), model, response.id);
    ui.painter().rect_stroke(rect, CornerRadius::same(t.radius.surface), t.hairline(), StrokeKind::Inside);
    let picture_name = format!("Example picture of {}", model.title);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &picture_name));
    ui.add_space(t.space.item);
    // Title, badges, price.
    ui.label(RichText::new(&model.title).family(theme::display()).size(t.font.heading));
    ui.horizontal(|ui| {
        widgets::badge(ui, model.kind().label(), kind_color(t, model));
        if seen.is_new(now) {
            widgets::badge(ui, "New", t.accent.text);
        }
        if app.session.catalog().is_unavailable(model) {
            widgets::badge(ui, "Unavailable", t.status.warn.fg).on_hover_text(
                "Supermachine answered \"model not found\" when this model was used through its API, although it is listed. Refresh the models to try it again.",
            );
        }
    });
    if let Some(price) = price_text(model) {
        ui.horizontal(|ui| {
            icons::show(ui, if model.kind().uses_gems() { Icon::Gems } else { Icon::Credits }, t.size.icon_sm, kind_color(t, model));
            widgets::mono(ui, format!("{price} per picture"));
        });
    }
    ui.add_space(t.space.item);
    // Actions.
    ui.horizontal(|ui| {
        if widgets::icon_text_button(ui, Icon::Create, "Use in Create", Variant::Primary)
            .on_hover_text("Switch the Create form to this model")
            .clicked()
        {
            use_in_create(app, model);
        }
        let starred = app.session.settings().favorite_models.contains(&model.id.0);
        if widgets::icon_button(ui, Icon::Star, if starred { "Unstar this model" } else { "Star this model" }, t.size.control_md, starred).clicked() {
            app.run(c::MODELS_TOGGLE_FAVORITE, json!({"model": model.id}));
        }
        // A premium model can be asked for on its own: its inputs and price as they are now.
        if model.kind() == ModelKind::GemImage {
            let busy = app.session.busy(&TaskKind::Model(model.id.clone()));
            let reload = ui.add_enabled(!busy, |ui: &mut Ui| widgets::icon_button(ui, Icon::Refresh, "Reload this model", t.size.control_md, false));
            if reload.on_hover_text("Ask Supermachine for this model's current settings and price").clicked() {
                app.run(c::MODELS_RELOAD, json!({"model": model.id}));
            }
        }
    });
    ui.horizontal(|ui| {
        if widgets::icon_text_button(ui, Icon::Copy, "Copy id", Variant::Secondary).clicked() {
            ui.ctx().copy_text(model.id.0.clone());
            app.toast(NoticeKind::Success, "Copied", format!("The model id {} is on the clipboard.", model.id));
        }
        widgets::info(
            ui,
            "The id names this model exactly, even when titles change or look alike. Use it in scripts and the command line \
(superimage-cli), for MCP agents and Claude, in grid axes, and when you write to Supermachine support.",
        );
        widgets::fitted(ui, model.id.as_str(), FontId::new(t.font.mono, FontFamily::Monospace), t.text.faint);
    });
    ui.add_space(t.space.item);
    overview(page, ui, t, model, &seen, now);
    capabilities(ui, t, model);
    match model.kind() {
        ModelKind::Classic => classic_details(ui, t, model),
        ModelKind::GemImage | ModelKind::Video => schema_details(page, ui, t, model),
    }
    if model.capabilities.lora {
        styles(app, page, ui, t, model);
    }
    if model.capabilities.character {
        characters(app, page, ui, t, model);
    }
    my_notes(app, page, ui, t, model);
}

/// One group of the details: a header that opens and closes it (animated, and remembered for
/// every model alike, so "Characters" stays open from model to model) with a short summary at
/// its right, then the body while open.
#[allow(clippy::too_many_arguments)]
fn section<R>(ui: &mut Ui, t: &Tokens, key: &str, title: &str, summary: &str, default_open: bool, add: impl FnOnce(&mut Ui) -> R) -> Option<R> {
    let id = Id::unique(("models-section", key));
    let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(ui.ctx(), id, default_open);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), t.size.control_md), Sense::click());
    if response.clicked() {
        state.toggle(ui);
    }
    let openness = state.openness(ui.ctx());
    let hover = ui.ctx().animate_bool_with_time(response.id.with("hover"), response.hovered(), t.fx.motion.hover_in);
    let radius = CornerRadius::same(t.radius.control);
    let painter = ui.painter();
    painter.hline(rect.x_range(), rect.top() - t.space.stack / 2.0, t.hairline());
    painter.rect_filled(rect, radius, fade(t.state.hover, hover));
    // The chevron points right while closed and turns down as the body opens.
    let center = pos2(rect.left() + t.space.pad_control + CHEVRON / 2.0, rect.center().y);
    let turn = egui::emath::Rot2::from_angle(openness * std::f32::consts::FRAC_PI_2);
    let points = [vec2(-CHEVRON / 2.0, -CHEVRON), vec2(CHEVRON / 2.0, 0.0), vec2(-CHEVRON / 2.0, CHEVRON)].map(|point| center + turn * point);
    painter.add(Shape::line(points.to_vec(), Stroke::new(CHEVRON_STROKE, if response.hovered() { t.text.normal } else { t.text.muted })));
    let text_left = center.x + CHEVRON + t.space.item;
    let font = FontId::new(t.font.label, theme::semibold());
    let title_galley = painter.layout_no_wrap(title.to_owned(), font, t.text.normal);
    let title_width = title_galley.size().x;
    painter.galley(pos2(text_left, rect.center().y - title_galley.size().y / 2.0), title_galley, t.text.normal);
    if !summary.is_empty() {
        let room = rect.right() - t.space.pad_control - (text_left + title_width + t.space.section);
        let galley = widgets::elided(ui, summary, FontId::new(t.font.caption, FontFamily::Proportional), t.text.faint, room);
        ui.painter().galley(
            pos2(rect.right() - t.space.pad_control - galley.size().x, rect.center().y - galley.size().y / 2.0),
            galley,
            t.text.faint,
        );
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect, radius, Stroke::new(FOCUS, t.line.focus), StrokeKind::Inside);
    }
    let open = state.is_open();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, title));
    let body = state.show_body_unindented(ui, |ui| {
        ui.add_space(t.space.tight);
        let inner = add(ui);
        ui.add_space(t.space.item);
        inner
    });
    ui.add_space(t.space.stack);
    body.map(|body| body.inner)
}

/// `text` in at most `rows` lines. When it is cut it ends in "…" with an expand mark; hovering
/// shows the whole of it, and a click opens it in a floating panel named `title`.
#[allow(clippy::too_many_arguments)]
fn long_text(page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, text: &str, rows: usize, font: FontId, ink: Color32, title: &str) -> Response {
    let layout = |ui: &Ui, width: f32| {
        let mut job = egui::text::LayoutJob::single_section(text.to_owned(), egui::TextFormat::simple(font.clone(), ink));
        job.wrap = egui::text::TextWrapping { max_width: width.max(1.0), max_rows: rows, overflow_character: Some('…'), ..Default::default() };
        ui.painter().layout_job(job)
    };
    let width = ui.available_width();
    let galley = layout(ui, width);
    if !galley.elided {
        let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
        ui.painter().galley(rect.min, galley, ink);
        let shown = text.to_owned();
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &shown));
        return response;
    }
    let mark = t.size.icon_sm;
    let galley = layout(ui, width - mark - t.space.inline);
    let size = vec2(width, galley.size().y.max(mark));
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let lit = response.hovered() || response.has_focus();
    if lit {
        ui.painter().rect_filled(rect.expand(t.space.tight), CornerRadius::same(t.radius.control), t.state.hover);
    }
    ui.painter().galley_with_override_text_color(rect.min, galley, if lit { t.text.normal } else { ink });
    let mark_rect = Rect::from_min_size(pos2(rect.right() - mark, rect.top()), vec2(mark, mark));
    icons::paint(ui, mark_rect, Icon::Expand, t.size.icon_sm, if lit { t.text.normal } else { t.text.faint });
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(t.space.tight),
            CornerRadius::same(t.radius.control),
            Stroke::new(FOCUS, t.line.focus),
            StrokeKind::Outside,
        );
    }
    let name = format!("Show all: {title}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    let preview: String = text.chars().take(TOOLTIP_CHARS).collect();
    let more = preview.len() < text.len();
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_ui(|ui| {
        ui.set_max_width(TOOLTIP_WIDTH);
        ui.label(RichText::new(if more { format!("{}…", preview.trim_end()) } else { preview.clone() }).size(t.font.label));
        ui.label(RichText::new("Click to open it in a panel you can move, select and copy.").size(t.font.caption).color(t.text.faint));
    });
    if response.clicked() {
        page.open_info(title, text);
    }
    response
}

fn overview(page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model, seen: &Seen, now: i64) {
    let summary = if seen.is_new(now) { "new".to_owned() } else { String::new() };
    section(ui, t, "overview", "Overview", &summary, true, |ui| {
        let description = model.description.trim();
        if description.is_empty() {
            widgets::faint(ui, "Supermachine gives no description for this model.");
        } else {
            let font = FontId::new(t.font.label, FontFamily::Proportional);
            long_text(page, ui, t, description, DESCRIPTION_ROWS, font, t.text.muted, &format!("{} · description", model.title));
        }
        categories(page, ui, t, model);
        ui.add_space(t.space.stack);
        ui.horizontal(|ui| {
            widgets::faint(ui, first_seen_text(seen, now));
            widgets::info(ui, FIRST_SEEN_HELP);
        });
        let note = note_of(page, &model.id);
        let usage = if note.uses > 0 {
            let last = if note.last_used > 0 { format!(" · last {}", super::when(note.last_used)) } else { String::new() };
            format!("Used {} time{}{last}", note.uses, if note.uses == 1 { "" } else { "s" })
        } else {
            "Not used yet".to_owned()
        };
        widgets::faint(ui, usage);
    });
}

fn categories(page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model) {
    let mut seen = HashSet::new();
    let names: Vec<&str> =
        model.categories.iter().map(|category| category.name.trim()).filter(|name| !name.is_empty() && seen.insert(name.to_lowercase())).collect();
    if names.is_empty() {
        return;
    }
    ui.add_space(t.space.stack);
    ui.horizontal(|ui| {
        widgets::hud(ui, "Categories");
        widgets::info(ui, "Click one to show only models of that category.");
    });
    ui.horizontal_wrapped(|ui| {
        for name in names {
            let on = page.filters.category.as_deref().is_some_and(|category| category.eq_ignore_ascii_case(name));
            if widgets::chip(ui, name, on).clicked() {
                page.filters.category = if on { None } else { Some(name.to_owned()) };
            }
        }
    });
}

fn capabilities(ui: &mut Ui, t: &Tokens, model: &Model) {
    let (yes, no): (Vec<Capability>, Vec<Capability>) = Capability::offered().partition(|capability| capability.of(&model.capabilities));
    let summary =
        if yes.is_empty() { "text only".to_owned() } else { yes.iter().map(|capability| capability.label()).collect::<Vec<_>>().join(" · ") };
    section(ui, t, "capabilities", "What it can do", &summary, true, |ui| {
        widgets::faint(ui, "Ways to steer the picture besides the prompt. They show up in the Create form when the model supports them.");
        for capability in &yes {
            ui.horizontal(|ui| {
                icons::show(ui, Icon::Check, t.size.icon_sm, t.status.good.fg);
                ui.add(egui::Label::new(RichText::new(capability.explain()).size(t.font.label)).wrap());
            });
        }
        if yes.is_empty() {
            widgets::faint(ui, "Text to picture only.");
        }
        if !no.is_empty() && !yes.is_empty() {
            widgets::faint(ui, format!("Not available: {}", no.iter().map(|capability| capability.label()).collect::<Vec<_>>().join(", ")));
        }
    });
}

fn classic_details(ui: &mut Ui, t: &Tokens, model: &Model) {
    let sizes = model.config.resolutions.len();
    let summary = match sizes {
        0 => String::new(),
        1 => "1 size".to_owned(),
        n => format!("{n} sizes"),
    };
    section(ui, t, "sizes", "Sizes and prices", &summary, true, |ui| {
        if sizes == 0 {
            widgets::faint(ui, "Supermachine lists no sizes for this model; it uses its default.");
        } else {
            ui.horizontal(|ui| {
                widgets::faint(ui, "What one picture costs in credits, per size.");
                widgets::info(ui, "Every size this model makes, and what one picture costs in credits. XL sizes use the larger XL base model.");
            });
            // The base model only says something when the list has XL sizes.
            let any_xl = model.config.resolutions.iter().any(|resolution| resolution.is_xl);
            let headings: &[&str] = if any_xl { &["Size", "Shape", "Base", "Credits"] } else { &["Size", "Shape", "Credits"] };
            egui::Grid::new(("model-sizes", &model.id)).num_columns(headings.len()).spacing(vec2(t.space.section, t.space.inline)).show(ui, |ui| {
                for heading in headings {
                    ui.label(RichText::new(*heading).size(t.font.caption).color(t.text.faint));
                }
                ui.end_row();
                for resolution in &model.config.resolutions {
                    widgets::mono(ui, resolution.size_label());
                    // Without a named shape the ratio says it ("1:1"), not the size's long name.
                    let shape = if resolution.aspect_ratio.is_empty() {
                        super::create::aspect_label(resolution.width, resolution.height)
                    } else {
                        resolution.aspect_ratio.clone()
                    };
                    ui.label(RichText::new(shape).size(t.font.label));
                    if any_xl {
                        let (base, ink) = if resolution.is_xl { ("XL", t.text.normal) } else { ("Standard", t.text.muted) };
                        ui.label(RichText::new(base).size(t.font.label).color(ink));
                    }
                    widgets::mono(ui, superimage_core::cost::amount(resolution.credit_cost));
                    ui.end_row();
                }
            });
        }
        let ranges = [
            ("Steps", model.config.steps, "Denoising steps: more can add detail but takes longer."),
            ("Guidance", model.config.guidance, "How strictly the picture follows the prompt."),
        ];
        if ranges.iter().any(|(_, range, _)| range.max > 0.0) {
            ui.add_space(t.space.stack);
            for (label, range, help) in ranges {
                if range.max <= 0.0 {
                    continue;
                }
                let amount = superimage_core::cost::amount;
                let text = if range.is_adjustable() {
                    format!("{}-{} (default {})", amount(range.min), amount(range.max), amount(range.default))
                } else {
                    format!("fixed at {}", amount(range.default.max(range.min)))
                };
                widgets::row(ui, label, Some(help), |ui, _| {
                    widgets::mono(ui, text);
                });
            }
        }
    });
}

fn field_type(field: &SchemaField) -> &'static str {
    match field.kind {
        FieldKind::Text => "text",
        FieldKind::Textarea => "long text",
        FieldKind::Number => "number",
        FieldKind::Slider => "slider",
        FieldKind::Boolean => "on/off",
        FieldKind::Dropdown => "one choice",
        FieldKind::MultiSelect => "several choices",
        FieldKind::Dropzone => {
            if field.takes_several() {
                "images"
            } else {
                "image"
            }
        }
        FieldKind::ColorPalette => "colours",
        FieldKind::Unknown => "other",
    }
}

/// What a field accepts, in one line: range, files, options (with their price factors), default.
fn field_facts(field: &SchemaField) -> String {
    let amount = superimage_core::cost::amount;
    let mut facts = Vec::new();
    match (field.min, field.max) {
        (Some(min), Some(max)) => facts.push(format!("{}-{}", amount(min), amount(max))),
        (Some(min), None) => facts.push(format!("at least {}", amount(min))),
        (None, Some(max)) => facts.push(format!("at most {}", amount(max))),
        (None, None) => {}
    }
    if let Some(max) = field.max_files.filter(|max| *max > 1) {
        facts.push(format!("up to {max} files"));
    }
    if !field.options.is_empty() {
        let options: Vec<String> = field
            .options
            .iter()
            .map(|option| match option.gem_multiplier.filter(|multiplier| (*multiplier - 1.0).abs() > 1e-9) {
                Some(multiplier) => format!("{} ×{}", option.label, amount(multiplier)),
                None => option.label.clone(),
            })
            .collect();
        facts.push(options.join(", "));
    }
    if !field.default.is_null() {
        let default = field.default.as_str().map_or_else(|| field.default.to_string(), str::to_owned);
        facts.push(format!("default {default}"));
    }
    facts.join(" · ")
}

fn schema_details(page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model) {
    let Some(schema) = model.schema() else { return };
    let fields = schema.ordered();
    let summary = match fields.len() {
        1 => "1 input".to_owned(),
        n => format!("{n} inputs"),
    };
    section(ui, t, "inputs", "Inputs and prices", &summary, true, |ui| {
        ui.horizontal(|ui| {
            widgets::faint(ui, "The settings this model asks for in the Create form.");
            widgets::info(ui, "Options marked ×N multiply the gem price. Long option lists are cut: click one to read it all.");
        });
        let amount = superimage_core::cost::amount;
        if let (Some(low), Some(high)) = (schema.min_cost, schema.max_cost) {
            widgets::mono(ui, format!("{}-{} gems per request, depending on the options", amount(low), amount(high)));
        }
        for field in fields {
            ui.add_space(t.space.inline);
            ui.horizontal(|ui| {
                ui.label(RichText::new(field.label()).family(theme::semibold()).size(t.font.label));
                widgets::faint(ui, field_type(field));
                if field.required {
                    widgets::badge(ui, "Required", t.text.faint);
                }
                if !field.description.is_empty() {
                    widgets::info(ui, &field.description);
                }
            });
            let facts = field_facts(field);
            if !facts.is_empty() {
                let font = FontId::new(t.font.caption, FontFamily::Proportional);
                long_text(page, ui, t, &facts, SHORT_ROWS, font, t.text.muted, &format!("{} · {}", model.title, field.label()));
            }
        }
    });
}

/// Loads the model's styles or characters once; afterwards offers "Try again" if that failed.
/// Returns whether they are loaded.
fn ensure_extra(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, model: &Model, extra: Extra) -> bool {
    let (loaded, busy, command, noun) = match extra {
        Extra::Styles => {
            (app.session.catalog().loras.contains_key(&model.id), app.session.busy(&TaskKind::Loras(model.id.clone())), c::MODELS_LORAS, "styles")
        }
        Extra::Characters => (
            app.session.catalog().characters.contains_key(&model.id),
            app.session.busy(&TaskKind::Characters(model.id.clone())),
            c::MODELS_CHARACTERS,
            "characters",
        ),
    };
    if loaded {
        return true;
    }
    if !app.session.has_key() {
        widgets::faint(ui, format!("Add an API key to see its {noun}."));
        return false;
    }
    let key = (model.id.clone(), extra);
    if busy {
        ui.horizontal(|ui| {
            widgets::progress(ui, None, BUSY_BAR);
            widgets::faint(ui, format!("Loading {noun}…"));
        });
    } else if !page.requested.contains(&key) {
        page.requested.insert(key);
        app.run(command, json!({"model": model.id}));
    } else {
        ui.horizontal(|ui| {
            widgets::faint(ui, format!("The {noun} could not be loaded."));
            if widgets::button(ui, &format!("Load {noun} again"), Variant::Ghost).clicked() {
                page.requested.remove(&key);
            }
        });
    }
    false
}

fn thumb(app: &mut App, ui: &mut Ui, t: &Tokens, url: Option<&str>) {
    let (rect, _) = ui.allocate_exact_size(vec2(EXTRA_THUMB, EXTRA_THUMB), Sense::hover());
    let radius = CornerRadius::same(t.radius.control);
    ui.painter().rect_filled(rect, radius, t.surface.sunken);
    match url.and_then(|url| app.images.web(url)) {
        Some(texture) => {
            ui.painter().add(rounded_image(rect, radius, texture.id(), cover_uv(texture.resolution_vec2(), rect.size()), NO_TINT));
        }
        None => icons::paint(ui, rect, Icon::Library, t.size.icon_sm, t.text.faint),
    }
}

/// The count of styles or characters for a section's header, once they are loaded.
fn extra_summary(count: Option<usize>, one: &str, many: &str) -> String {
    match count {
        None => String::new(),
        Some(1) => format!("1 {one}"),
        Some(n) => format!("{n} {many}"),
    }
}

/// "Open as a list" (all of them in a floating panel) and, under a long list, "Show N more".
/// Returns how many to show.
fn list_controls(page: &mut ModelsPage, ui: &mut Ui, model: &Model, extra: Extra, total: usize, list_title: &str, list_text: &str) -> usize {
    let noun = if extra == Extra::Styles { "styles" } else { "characters" };
    let open = widgets::named(
        // Outlined, so its edge lines up with the chips and the text above (a ghost button's
        // padding would set its icon further in).
        widgets::icon_text_button(ui, Icon::Expand, "Open as a list", Variant::Secondary),
        &format!("Open the {noun} of {} as a list", model.title),
    );
    if open.on_hover_text("All of them as text in a panel you can move, select and copy; open several to compare.").clicked() {
        page.open_info(list_title, list_text);
    }
    if page.expanded.contains(&(model.id.clone(), extra)) { total } else { total.min(EXTRAS_SHOWN) }
}

/// Under a cut list: "Show N more" or "Show fewer".
fn more_button(page: &mut ModelsPage, ui: &mut Ui, model: &Model, extra: Extra, total: usize) {
    if total <= EXTRAS_SHOWN {
        return;
    }
    let noun = if extra == Extra::Styles { "styles" } else { "characters" };
    let key = (model.id.clone(), extra);
    let expanded = page.expanded.contains(&key);
    let label = if expanded { format!("Show fewer {noun}") } else { format!("Show {} more {noun}", total - EXTRAS_SHOWN) };
    if widgets::button(ui, &label, Variant::Secondary).clicked() {
        if expanded {
            page.expanded.remove(&key);
        } else {
            page.expanded.insert(key);
        }
    }
}

fn styles_text(loras: &[Lora]) -> String {
    let entries: Vec<String> = loras
        .iter()
        .map(|lora| {
            let mut lines = vec![lora.name.clone()];
            if !lora.trigger_words.is_empty() {
                lines.push(format!("Trigger words: {}", lora.trigger_words.join(", ")));
            }
            if !lora.categories.is_empty() {
                lines.push(format!("Categories: {}", lora.categories.join(", ")));
            }
            lines.join("\n")
        })
        .collect();
    entries.join("\n\n")
}

fn characters_text(characters: &[Character]) -> String {
    let entries: Vec<String> = characters
        .iter()
        .map(|character| {
            let mut lines = vec![character.name.clone(), format!("Embed code: {}", character.embed_code)];
            if !character.categories.is_empty() {
                lines.push(format!("Categories: {}", character.categories.join(", ")));
            }
            if !character.description.trim().is_empty() {
                lines.push(character.description.trim().to_owned());
            }
            lines.join("\n")
        })
        .collect();
    entries.join("\n\n")
}

fn styles(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model) {
    let summary = extra_summary(app.session.catalog().loras.get(&model.id).map(Vec::len), "style", "styles");
    section(ui, t, "styles", "Styles (LoRA)", &summary, false, |ui| {
        ui.horizontal(|ui| {
            widgets::faint(ui, "A trained look or concept.");
            widgets::info(ui, "A style adds a trained look or concept. Its trigger words are added to the prompt for you.");
        });
        if !ensure_extra(app, page, ui, model, Extra::Styles) {
            return;
        }
        let loras = app.session.catalog().loras.get(&model.id).cloned().unwrap_or_default();
        if loras.is_empty() {
            widgets::faint(ui, "This model has no styles.");
            return;
        }
        let names: Vec<Vec<String>> = loras.iter().map(|lora| lora.categories.clone()).collect();
        category_chips(ui, t, "styles", &names, &mut page.style_category);
        let chosen: Vec<&Lora> =
            loras.iter().filter(|lora| page.style_category.as_ref().is_none_or(|category| lora.categories.contains(category))).collect();
        ui.add_space(t.space.inline);
        let shown = list_controls(page, ui, model, Extra::Styles, chosen.len(), &format!("Styles of {}", model.title), &styles_text(&loras));
        for lora in chosen.iter().take(shown) {
            ui.add_space(t.space.inline);
            ui.horizontal(|ui| {
                thumb(app, ui, t, lora.featured_image.as_deref());
                ui.vertical(|ui| {
                    ui.label(RichText::new(&lora.name).family(theme::semibold()).size(t.font.label));
                    if !lora.trigger_words.is_empty() {
                        let words = format!("Trigger words: {}", lora.trigger_words.join(", "));
                        let font = FontId::new(t.font.caption, FontFamily::Proportional);
                        long_text(page, ui, t, &words, 1, font, t.text.faint, &format!("{} · trigger words", lora.name));
                    }
                    if widgets::button(ui, &format!("Use style {}", lora.name), Variant::Secondary)
                        .on_hover_text("Switch the Create form to this model with this style")
                        .clicked()
                        && use_in_create(app, model)
                    {
                        app.run(c::DRAFT_SET, json!({"style": c::style_from_lora(lora)}));
                    }
                });
            });
        }
        more_button(page, ui, model, Extra::Styles, chosen.len());
    });
}

fn characters(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model) {
    let summary = extra_summary(app.session.catalog().characters.get(&model.id).map(Vec::len), "character", "characters");
    section(ui, t, "characters", "Characters", &summary, false, |ui| {
        ui.horizontal(|ui| {
            widgets::faint(ui, "The same person in every picture.");
            widgets::info(ui, "A character looks the same in every picture. Its embed code is put in front of the prompt.");
        });
        if !ensure_extra(app, page, ui, model, Extra::Characters) {
            return;
        }
        let characters = app.session.catalog().characters.get(&model.id).cloned().unwrap_or_default();
        if characters.is_empty() {
            widgets::faint(ui, "This model has no characters.");
            return;
        }
        let names: Vec<Vec<String>> = characters.iter().map(|character| character.categories.clone()).collect();
        category_chips(ui, t, "characters", &names, &mut page.character_category);
        let chosen: Vec<&Character> = characters
            .iter()
            .filter(|character| page.character_category.as_ref().is_none_or(|category| character.categories.contains(category)))
            .collect();
        ui.add_space(t.space.inline);
        let shown =
            list_controls(page, ui, model, Extra::Characters, chosen.len(), &format!("Characters of {}", model.title), &characters_text(&characters));
        for character in chosen.iter().take(shown) {
            ui.add_space(t.space.inline);
            ui.horizontal(|ui| {
                thumb(app, ui, t, character.featured_image.as_deref());
                ui.vertical(|ui| {
                    ui.label(RichText::new(&character.name).family(theme::semibold()).size(t.font.label));
                    let mono = FontId::new(t.font.mono, FontFamily::Monospace);
                    long_text(page, ui, t, &character.embed_code, 1, mono, t.text.muted, &format!("{} · embed code", character.name));
                    // Some descriptions run to several paragraphs: the first lines here, all of
                    // it on hover and in a panel.
                    let description = character.description.trim();
                    if !description.is_empty() {
                        let font = FontId::new(t.font.caption, FontFamily::Proportional);
                        long_text(page, ui, t, description, SHORT_ROWS, font, t.text.faint, &format!("{} · description", character.name));
                    }
                    if widgets::button(ui, &format!("Use character {}", character.name), Variant::Secondary)
                        .on_hover_text("Switch the Create form to this model with this character")
                        .clicked()
                        && use_in_create(app, model)
                    {
                        app.run(c::DRAFT_SET, json!({"character": {"name": character.name, "embedCode": character.embed_code}}));
                    }
                });
            });
        }
        more_button(page, ui, model, Extra::Characters, chosen.len());
    });
}

/// "All · Female · Male …" over a list of styles or characters: Supermachine's categories, in
/// the order they first appear, each with how many items it holds. Hidden when no item has one.
fn category_chips(ui: &mut Ui, t: &Tokens, what: &str, items: &[Vec<String>], chosen: &mut Option<String>) {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for name in items.iter().flatten() {
        match counts.iter_mut().find(|(seen, _)| seen == name) {
            Some((_, count)) => *count += 1,
            None => counts.push((name.clone(), 1)),
        }
    }
    if counts.is_empty() {
        *chosen = None;
        return;
    }
    if chosen.as_ref().is_some_and(|name| !counts.iter().any(|(seen, _)| seen == name)) {
        *chosen = None;
    }
    ui.add_space(t.space.inline);
    ui.horizontal_wrapped(|ui| {
        let all = widgets::chip(ui, &format!("All {what} ({})", items.len()), chosen.is_none());
        if all.clicked() {
            *chosen = None;
        }
        for (name, count) in &counts {
            if widgets::chip(ui, &format!("{name} ({count})"), chosen.as_deref() == Some(name.as_str())).clicked() {
                *chosen = Some(name.clone());
            }
        }
    });
}

fn my_notes(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model) {
    let note = note_of(page, &model.id);
    let summary = if note.rating > 0 { format!("rated {} of 5", note.rating) } else { String::new() };
    section(ui, t, "notes", "My notes", &summary, true, |ui| {
        ui.horizontal(|ui| {
            widgets::faint(ui, "Only for you.");
            widgets::info(ui, "Only for you. Claude's model advisor reads your notes and ratings too.");
        });
        let id = Id::unique(("model-notes", &model.id));
        let typing = ui.memory(|memory| memory.has_focus(id));
        if !typing || page.note_draft.as_ref().is_none_or(|(draft_for, _)| draft_for != &model.id) {
            page.note_draft = Some((model.id.clone(), note.notes.clone()));
        }
        if let Some((_, text)) = page.note_draft.as_mut() {
            let response = widgets::text_area(ui, text, "Your notes on this model", 3, id);
            // Saved as typed: leaving by the rail or another card draws no "lost focus" frame.
            if response.changed() && *text != note.notes {
                app.run(c::MODELS_SET_NOTE, json!({"model": model.id, "notes": text}));
            }
        }
        ui.horizontal(|ui| {
            widgets::faint(ui, "My rating");
            if let Some(rating) = widgets::rating(ui, note.rating, "My rating") {
                app.run(c::MODELS_SET_NOTE, json!({"model": model.id, "rating": rating}));
            }
        });
    });
}

// --- Info panels -----------------------------------------------------------------------------------

/// The open info panels: floating inside the page (never OS windows), each movable, with
/// selectable text, Copy and Close. A new one opens in the view of the cards, in a column from
/// the details panel leftwards so several can be compared, where it covers the fewest cards
/// (see [`panel_spot`]).
fn info_panels(app: &mut App, page: &mut ModelsPage, ui: &Ui, t: &Tokens) {
    if page.panels.is_empty() {
        return;
    }
    let ctx = ui.ctx();
    let area = page.area.unwrap_or_else(|| ctx.content_rect());
    let view = page.grid.unwrap_or(area).intersect(area);
    let (gap, margins) = (t.space.section, 2.0 * t.space.pad_panel);
    // As many side by side as fit at full width, else two narrower ones, else one as wide as
    // the view allows.
    let full = INFO_WIDTH + margins;
    let span = view.width() - 2.0 * gap;
    let outer = if span + gap >= 2.0 * (full + gap) { full } else { ((span - gap) / 2.0).clamp(INFO_MIN_WIDTH + margins, full) }.min(span.max(1.0));
    let width = outer - margins;
    let step = outer + gap;
    let across = ((span + gap) / step).floor().max(1.0) as usize;
    // What a new panel should not cover: the cards (the selected one most of all), and the
    // panels already open.
    let mut obstacles: Vec<(Rect, f32)> =
        page.card_rects.iter().map(|(rect, selected)| (*rect, if *selected { SELECTED_CARD_WEIGHT } else { 1.0 })).collect();
    obstacles.extend(page.panels.iter().filter_map(|panel| panel.rect).map(|rect| (rect, PANEL_WEIGHT)));
    let mut copied = None;
    for (index, panel) in page.panels.iter_mut().enumerate() {
        if panel.spot.is_none() {
            let x = view.right() - gap - outer - (index % across) as f32 * step;
            let size = vec2(outer, info_height(ui, t, &panel.text, width));
            let spot = panel_spot(view.shrink(gap), x, size, &obstacles);
            obstacles.push((Rect::from_min_size(spot, size), PANEL_WEIGHT));
            panel.spot = Some(spot);
        }
        let mut window = egui::Window::new(panel.title.as_str())
            .id(Id::unique(("models-info", panel.id)))
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .constrain_to(area)
            .frame(Frame::NONE);
        if let Some(spot) = panel.spot {
            window = window.default_pos(spot);
            if panel.held < INFO_HOLD_FRAMES {
                window = window.current_pos(spot);
                panel.held += 1;
            }
        }
        let mut close = false;
        let shown = window.show(ctx, |ui| {
            crate::fx::motion::elevated_frame(ui, &t.fx.elevation.popover, t.space.pad_panel as i8, &t.fx, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    let buttons = 2.0 * t.size.control_sm + 2.0 * ui.spacing().item_spacing.x;
                    let title = widgets::elided(ui, &panel.title, FontId::new(t.font.title, theme::semibold()), t.text.normal, width - buttons);
                    let (rect, _) = ui.allocate_exact_size(vec2(width - buttons, t.size.control_sm), Sense::hover());
                    ui.painter().galley(pos2(rect.left(), rect.center().y - title.size().y / 2.0), title, t.text.normal);
                    if widgets::icon_button(ui, Icon::Copy, &format!("Copy {}", panel.title), t.size.control_sm, false).clicked() {
                        ui.ctx().copy_text(panel.text.clone());
                        copied = Some(panel.title.clone());
                    }
                    if widgets::icon_button(ui, Icon::Close, &format!("Close {}", panel.title), t.size.control_sm, false).clicked() {
                        close = true;
                    }
                });
                let (line, _) = ui.allocate_exact_size(vec2(width, 1.0), Sense::hover());
                ui.painter().hline(line.x_range(), line.center().y, t.hairline());
                egui::ScrollArea::vertical().id_salt(("models-info-text", panel.id)).max_height(INFO_MAX_TEXT).auto_shrink([false, true]).show(
                    ui,
                    |ui| {
                        ui.add(egui::Label::new(RichText::new(&panel.text).size(t.font.body).color(t.text.normal)).selectable(true).wrap());
                    },
                );
            });
        });
        if let Some(shown) = shown {
            panel.rect = Some(shown.response.rect);
            if panel.raise {
                ctx.move_to_top(shown.response.layer_id);
                panel.raise = false;
            }
        }
        if close {
            panel.open = false;
        }
    }
    page.panels.retain(|panel| panel.open);
    if let Some(title) = copied {
        app.toast(NoticeKind::Success, "Copied", format!("{title} is on the clipboard."));
    }
}

/// How tall an info panel showing `text` at `width` will be: its title row, the hairline, the
/// text (scrolling beyond [`INFO_MAX_TEXT`]) and its margins.
fn info_height(ui: &Ui, t: &Tokens, text: &str, width: f32) -> f32 {
    let body = ui.painter().layout(text.to_owned(), FontId::new(t.font.body, FontFamily::Proportional), t.text.normal, width).size().y;
    t.size.control_sm + 1.0 + body.min(INFO_MAX_TEXT) + 2.0 * ui.spacing().item_spacing.y + 2.0 * t.space.pad_panel
}

/// The top left for a panel of `size` at `x`, inside `view`: the highest place where it covers
/// nothing of `obstacles` (rectangles with a weight: how much covering them counts), else the
/// highest place where it covers the least.
fn panel_spot(view: Rect, x: f32, size: Vec2, obstacles: &[(Rect, f32)]) -> egui::Pos2 {
    let (top, lowest) = (view.top(), (view.bottom() - size.y).max(view.top()));
    let cover = |y: f32| -> f32 {
        let rect = Rect::from_min_size(pos2(x, y), size);
        obstacles
            .iter()
            .map(|(obstacle, weight)| {
                let overlap = obstacle.intersect(rect).intersect(view);
                if overlap.is_positive() { overlap.area() * weight } else { 0.0 }
            })
            .sum()
    };
    // The candidates: the top, just below each obstacle, and the bottom.
    let mut heights: Vec<f32> = std::iter::once(top)
        .chain(obstacles.iter().map(|(obstacle, _)| obstacle.bottom() + CARD_GAP))
        .chain(std::iter::once(lowest))
        .map(|y| y.clamp(top, lowest))
        .collect();
    heights.sort_by(f32::total_cmp);
    if let Some(free) = heights.iter().copied().find(|y| cover(*y) <= 0.0) {
        return pos2(x, free);
    }
    let least = heights.iter().copied().min_by(|a, b| cover(*a).total_cmp(&cover(*b))).unwrap_or(top);
    pos2(x, least)
}
