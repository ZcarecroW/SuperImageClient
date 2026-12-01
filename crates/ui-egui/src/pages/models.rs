//! The Models page: the catalog as cards with filters, the selected model's details in a panel
//! on the right (sizes and prices, inputs, LoRA styles, characters, my notes and rating), a
//! showcase that makes one picture per chosen model, and Claude's advice on which model to use.

use std::collections::{BTreeMap, HashMap, HashSet};

use egui::{Align, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, Rect, Response, RichText, Sense, Stroke, Ui, Vec2, pos2, vec2};
use serde_json::json;
use superimage_core::library::ModelNote;
use superimage_core::remote::{Capabilities, FieldKind, Model, ModelKind, SchemaField};
use superimage_core::{ClaudeTask, Cost, RemoteId};
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskKind};

use crate::app::{App, Dialog, Page};
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// Narrowest a model card is laid out; the grid fits as many columns as this allows.
/// Characters of a character's description shown under it (some run to pages; the rest is on
/// hover).
const DESCRIPTION_CHARS: usize = 160;
const CARD_MIN_WIDTH: f32 = 210.0;
/// Height of a card's picture as a share of its width.
const CARD_IMAGE_ASPECT: f32 = 0.56;
/// Height of a card's text part.
const CARD_INFO: f32 = 92.0;
/// Gap between cards.
const CARD_GAP: f32 = 10.0;
/// Padding inside a card's text part.
const CARD_PAD: f32 = 10.0;
/// Distance of the star and the check box from the picture's corner.
const CARD_INSET: f32 = 6.0;
/// Side of the star button on a card.
const STAR_SIDE: f32 = 26.0;
/// Side of the showcase check box on a card.
const CHECKBOX_SIDE: f32 = 22.0;
/// Radius of a rating dot, and the distance between dots.
const DOT_RADIUS: f32 = 2.6;
const DOT_STEP: f32 = 8.0;
/// Height of the detail panel's picture as a share of its width.
const DETAIL_IMAGE_ASPECT: f32 = 0.62;
/// How narrow and wide the detail panel can be dragged.
const DETAIL_RANGE: std::ops::RangeInclusive<f32> = 300.0..=560.0;
/// Side of a style or character thumbnail.
const EXTRA_THUMB: f32 = 44.0;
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

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Sort {
    #[default]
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

#[derive(Default)]
pub struct ModelsPage {
    filters: Filters,
    listed: Option<(ListKey, Vec<RemoteId>)>,
    notes: Option<(u64, HashMap<RemoteId, ModelNote>)>,
    /// Picking models for a showcase.
    showcase: bool,
    chosen: Vec<RemoteId>,
    showcase_prompt: String,
    /// The showcase's price and what it was computed from (models, prompt, form, catalog).
    showcase_price: Option<(ShowcaseKey, Option<Cost>)>,
    /// The "which model?" box is open.
    advisor: bool,
    goal: String,
    /// The detail panel was closed (until the next card is clicked).
    detail_closed: bool,
    /// The notes being typed for a model.
    note_draft: Option<(RemoteId, String)>,
    /// Styles and characters asked for once per model (a failure offers "Try again").
    requested: HashSet<(RemoteId, Extra)>,
    /// The category the styles and the characters are narrowed to; `None`: all.
    style_category: Option<String>,
    character_category: Option<String>,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    // The page's own state is taken out for the frame, so it can be changed next to `app`.
    let mut page = std::mem::take(&mut app.models);
    refresh_notes(app, &mut page);
    let selected = app.session.selection().model.clone().filter(|id| app.session.catalog().model(id).is_some());
    if let Some(id) = selected.filter(|_| !page.detail_closed) {
        egui::Panel::right("models-detail")
            .default_size(t.size.inspector)
            .size_range(DETAIL_RANGE)
            .resizable(true)
            .frame(Frame::NONE.fill(t.surface.panel))
            .show(ui, |ui| detail(app, &mut page, ui, &t, &id));
    }
    egui::CentralPanel::default().frame(Frame::NONE.fill(t.surface.background)).show(ui, |ui| {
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
    app.models = page;
}

// --- Data ------------------------------------------------------------------------------------------

fn refresh_notes(app: &App, page: &mut ModelsPage) {
    let revision = app.session.library_revision();
    if page.notes.as_ref().is_some_and(|(seen, _)| *seen == revision) {
        return;
    }
    let notes = app.session.library().model_notes().unwrap_or_default().into_iter().map(|note| (note.model_id.clone(), note)).collect();
    page.notes = Some((revision, notes));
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
    models.sort_by(|a, b| {
        let by_star = starred.contains(&b.id.0).cmp(&starred.contains(&a.id.0));
        let by_sort = match filters.sort {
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

// --- Filter bar ------------------------------------------------------------------------------------

fn filter_bar(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens) {
    let categories = category_names(app);
    let filters = &mut page.filters;
    ui.horizontal_wrapped(|ui| {
        widgets::text_field(ui, &mut filters.text, "Search models", SEARCH_WIDTH);
        for (kind, label) in [(None, "All"), (Some(ModelKind::Classic), "Classic"), (Some(ModelKind::GemImage), "Premium"), (Some(ModelKind::Video), "Video")] {
            if widgets::chip(ui, label, filters.kind == kind).clicked() {
                filters.kind = kind;
            }
        }
        widgets::info(ui, "Classic models cost credits (1-3 per picture) and share one form. Premium image and video models cost gems and bring their own settings.");
        ui.add_space(t.space.inline);
        let options: Vec<(Option<String>, String)> = std::iter::once((None, "All categories".to_owned())).chain(categories.into_iter().map(|name| (Some(name.clone()), name))).collect();
        if let Some(category) = widgets::dropdown(ui, "models-category", "Category", &filters.category, &options, FILTER_WIDTH) {
            filters.category = category;
        }
        ui.add_space(t.space.inline);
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
        widgets::info(ui, "Show only models that can do all the ticked things: start from your picture (img2img), LoRA styles, consistent characters.");
        ui.add_space(t.space.inline);
        if widgets::chip(ui, "Starred", filters.starred).on_hover_text("Only the models you starred").clicked() {
            filters.starred = !filters.starred;
        }
        let sorts = [(Sort::Name, "By name".to_owned()), (Sort::Price, "Cheapest first".to_owned()), (Sort::MostUsed, "Most used".to_owned()), (Sort::MyRating, "My rating".to_owned())];
        if let Some(sort) = widgets::dropdown(ui, "models-sort", "Sort models", &filters.sort, &sorts, FILTER_WIDTH) {
            filters.sort = sort;
        }
        if filters.is_filtered() && widgets::button(ui, "Clear filters", Variant::Ghost).clicked() {
            *filters = Filters { sort: filters.sort, ..Filters::default() };
        }
        ui.add_space(t.space.section);
        if widgets::chip(ui, "Showcase", page.showcase).clicked() {
            page.showcase = !page.showcase;
        }
        widgets::info(ui, "Showcase: tick several models and make one picture with each, from the same prompt and seed, to compare them.");
        if widgets::chip(ui, "Ask Claude", page.advisor).on_hover_text("Not sure which model? Claude recommends one for what you want to make.").clicked() {
            page.advisor = !page.advisor;
        }
        ui.add_space(t.space.section);
        refresh_button(app, ui);
    });
}

fn refresh_button(app: &mut App, ui: &mut Ui) {
    let busy = app.session.busy(&TaskKind::Catalog);
    let enabled = !busy && app.session.enabled(c::MODELS_REFRESH);
    let response = ui.add_enabled(enabled, |ui: &mut Ui| widgets::icon_text_button(ui, Icon::Refresh, "Refresh models", Variant::Ghost));
    let response = match app.session.disabled_reason(c::MODELS_REFRESH) {
        Some(why) => response.on_disabled_hover_text(why),
        None => response.on_hover_text("Loads the model list from Supermachine again (it is refreshed by itself twice a day)."),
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
    Frame::NONE.fill(t.state.wash).stroke(t.hairline()).inner_margin(Margin::symmetric(t.space.item as i8, t.space.stack as i8))
}

/// The price of the showcase as the engine would queue it (the form's size where a model offers
/// it), cached per choice, prompt and form revision. `None`: nothing to price yet.
fn showcase_cost(app: &mut App, page: &mut ModelsPage, prompt: &str) -> Option<Cost> {
    let key = (page.chosen.clone(), prompt.to_owned(), app.session.revision(), app.session.catalog().fetched_at);
    if page.showcase_price.as_ref().is_none_or(|(computed, _)| *computed != key) {
        let price = (!page.chosen.is_empty() && !prompt.is_empty())
            .then(|| app.session.execute(c::GENERATE_SHOWCASE, &json!({"models": page.chosen, "prompt": prompt, "estimate": true})).ok())
            .flatten()
            .and_then(|plan| serde_json::from_value::<superimage_core::Estimate>(plan["estimate"].clone()).ok())
            .map(|estimate| estimate.cost);
        page.showcase_price = Some((key, price));
    }
    page.showcase_price.as_ref().and_then(|(_, price)| *price)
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
            let price = showcase_cost(app, page, &prompt).map_or_else(|| "price after a prompt".to_owned(), |cost| cost.describe());
            widgets::mono(ui, format!("{count} model{} · {price}", if count == 1 { "" } else { "s" }))
                .on_hover_text("The price of exactly these pictures. The app asks before spending above your limit.");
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
                app.toast(NoticeKind::Success, "Showcase queued", format!("{images} picture(s) from {count} model(s). They appear in the Library."));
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
    let width = ui.available_width();
    let columns = ((width + CARD_GAP) / (CARD_MIN_WIDTH + CARD_GAP)).floor().max(1.0) as usize;
    let card_width = ((width - CARD_GAP * (columns as f32 - 1.0)) / columns as f32).floor().max(1.0);
    let size = vec2(card_width, (card_width * CARD_IMAGE_ASPECT).round() + CARD_INFO);
    let rows = ids.len().div_ceil(columns);
    let selected = app.session.selection().model.clone();
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = CARD_GAP;
        egui::ScrollArea::vertical().id_salt("models-grid").auto_shrink([false, false]).show_rows(ui, size.y, rows, |ui, range| {
            for row in range {
                let start = row * columns;
                let end = (start + columns).min(ids.len());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = CARD_GAP;
                    for id in &ids[start..end] {
                        let Some(model) = app.session.catalog().model(id).cloned() else { continue };
                        card(app, page, ui, t, &model, size, selected.as_ref() == Some(id));
                    }
                });
            }
        });
    });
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
    } else if widgets::empty_state(ui, Icon::Models, "No models loaded", "The model list could not be loaded yet.", Some("Refresh models")) {
        app.run(c::MODELS_REFRESH, json!({}));
    }
}

/// One model as a card: picture, title, kind, price, capabilities, star, my rating, and in
/// showcase mode a check box.
fn card(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model, size: Vec2, selected: bool) {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let picture = Rect::from_min_size(rect.min, vec2(size.x, (size.x * CARD_IMAGE_ASPECT).round()));
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::ZERO, t.surface.panel);
    painter.rect_filled(picture, CornerRadius::ZERO, t.surface.sunken);
    match model.featured_image.as_deref().and_then(|url| app.images.web(url)) {
        Some(texture) => {
            let [w, h] = texture.size().map(|v| v as f32);
            painter.image(texture.id(), picture, cover(picture, w, h), NO_TINT);
        }
        None => icons::paint(ui, picture, if model.kind() == ModelKind::Video { Icon::Video } else { Icon::Models }, 24.0, t.text.faint),
    }
    let (edge, width) = if selected {
        (t.accent.solid, 2.0)
    } else if response.hovered() {
        (t.line.dashed, 1.0)
    } else {
        (t.line.divider, 1.0)
    };
    painter.rect_stroke(rect.shrink(width / 2.0), CornerRadius::ZERO, Stroke::new(width, edge), egui::StrokeKind::Inside);
    if response.has_focus() {
        painter.rect_stroke(rect, CornerRadius::ZERO, Stroke::new(FOCUS, t.line.focus), egui::StrokeKind::Inside);
    }
    // Text part: title with my rating as dots at its right, then kind and price, then the
    // capabilities that fit (the rest behind "+N").
    let info = Rect::from_min_max(pos2(rect.left(), picture.bottom()), rect.max).shrink(CARD_PAD);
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
    let star_rect = Rect::from_min_size(pos2(picture.right() - CARD_INSET - STAR_SIDE, picture.top() + CARD_INSET), vec2(STAR_SIDE, STAR_SIDE));
    let star_label = if starred { format!("Unstar {}", model.title) } else { format!("Star {}", model.title) };
    if star_toggle(ui, t, star_rect, starred, &star_label, &model.id).clicked() {
        app.run(c::MODELS_TOGGLE_FAVORITE, json!({"model": model.id}));
    }
    if page.showcase {
        let chosen = page.chosen.contains(&model.id);
        let box_rect = Rect::from_min_size(picture.min + vec2(CARD_INSET, CARD_INSET), vec2(CHECKBOX_SIDE, CHECKBOX_SIDE));
        if checkbox(ui, t, box_rect, chosen, &format!("Include {} in the showcase", model.title), &model.id).clicked() {
            if chosen {
                page.chosen.retain(|id| id != &model.id);
            } else {
                page.chosen.push(model.id.clone());
            }
        }
    }
    let name = model.title.clone();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, &name));
    let response =
        response.on_hover_text(if model.description.is_empty() { model.title.clone() } else { model.description.chars().take(240).collect() });
    if response.clicked() {
        app.run(c::MODELS_SELECT, json!({"model": model.id}));
        page.detail_closed = false;
    }
}

/// UV rectangle that crops a `w`×`h` texture to fill `area`.
fn cover(area: Rect, w: f32, h: f32) -> Rect {
    if w <= 0.0 || h <= 0.0 || area.width() <= 0.0 || area.height() <= 0.0 {
        return Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    }
    let (texture, target) = (w / h, area.width() / area.height());
    if texture > target {
        let share = target / texture;
        Rect::from_min_max(pos2((1.0 - share) / 2.0, 0.0), pos2((1.0 + share) / 2.0, 1.0))
    } else {
        let share = texture / target;
        Rect::from_min_max(pos2(0.0, (1.0 - share) / 2.0), pos2(1.0, (1.0 + share) / 2.0))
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
        ui.painter().rect_stroke(rect.expand(FOCUS), radius, Stroke::new(FOCUS, t.line.focus), egui::StrokeKind::Outside);
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, label));
    response.on_hover_text(label)
}

/// A check box drawn over a card's picture.
fn checkbox(ui: &mut Ui, t: &Tokens, rect: Rect, on: bool, label: &str, key: &RemoteId) -> Response {
    let response = ui.interact(rect, ui.make_persistent_id(("pick", key)), Sense::click());
    let radius = CornerRadius::same(t.radius.control);
    let (fill, edge) = if on { (t.accent.strong, t.accent.strong) } else { (t.surface.scrim, t.text.on_accent) };
    ui.painter().rect(rect, radius, fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    if on {
        icons::paint(ui, rect, Icon::Check, t.size.icon_sm, t.text.on_accent);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect.expand(FOCUS), radius, Stroke::new(FOCUS, t.line.focus), egui::StrokeKind::Outside);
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
    // Picture.
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, (width * DETAIL_IMAGE_ASPECT).round()), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, t.surface.sunken);
    match model.featured_image.as_deref().and_then(|url| app.images.web(url)) {
        Some(texture) => {
            let [w, h] = texture.size().map(|v| v as f32);
            ui.painter().image(texture.id(), super::fit(rect, w, h), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), NO_TINT);
        }
        None => icons::paint(ui, rect, Icon::Models, 24.0, t.text.faint),
    }
    let picture_name = format!("Example picture of {}", model.title);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &picture_name));
    ui.add_space(t.space.item);
    // Title, kind, price.
    ui.label(RichText::new(&model.title).family(theme::display()).size(t.font.heading));
    ui.horizontal(|ui| {
        widgets::badge(ui, model.kind().label(), kind_color(t, model));
        if app.session.catalog().is_unavailable(model) {
            widgets::badge(ui, "Unavailable", t.status.warn.fg).on_hover_text(
                "Supermachine answered \"model not found\" when this model was used through its API, although it is listed. Refresh the models to try it again.",
            );
        }
        if let Some(price) = price_text(model) {
            icons::show(ui, if model.kind().uses_gems() { Icon::Gems } else { Icon::Credits }, t.size.icon_sm, kind_color(t, model));
            widgets::mono(ui, format!("{price} per picture"));
        }
    });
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
        if widgets::icon_text_button(ui, Icon::Copy, "Copy id", Variant::Ghost).on_hover_text("For scripts, the CLI and grid axes").clicked() {
            ui.ctx().copy_text(model.id.0.clone());
            app.toast(NoticeKind::Success, "Copied", format!("The model id {} is on the clipboard.", model.id));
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
    if !model.description.trim().is_empty() {
        ui.add_space(t.space.item);
        ui.label(RichText::new(model.description.trim()).size(t.font.label).color(t.text.muted));
    }
    categories(page, ui, t, model);
    capabilities(ui, t, model);
    match model.kind() {
        ModelKind::Classic => classic_details(ui, t, model),
        ModelKind::GemImage | ModelKind::Video => schema_details(ui, t, model),
    }
    if model.capabilities.lora {
        styles(app, page, ui, t, model);
    }
    if model.capabilities.character {
        characters(app, page, ui, t, model);
    }
    my_notes(app, page, ui, t, model);
}

fn categories(page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model) {
    let mut seen = HashSet::new();
    let names: Vec<&str> =
        model.categories.iter().map(|category| category.name.trim()).filter(|name| !name.is_empty() && seen.insert(name.to_lowercase())).collect();
    if names.is_empty() {
        return;
    }
    ui.add_space(t.space.item);
    widgets::section(ui, "Categories", Some("Click one to show only models of that category."));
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
    ui.add_space(t.space.item);
    widgets::section(
        ui,
        "What it can do",
        Some("Extra ways to steer the picture besides the prompt. They show up in the Create form when the model supports them."),
    );
    let (yes, no): (Vec<Capability>, Vec<Capability>) = Capability::offered().partition(|capability| capability.of(&model.capabilities));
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
}

fn classic_details(ui: &mut Ui, t: &Tokens, model: &Model) {
    if !model.config.resolutions.is_empty() {
        ui.add_space(t.space.item);
        widgets::section(
            ui,
            "Sizes and prices",
            Some("Every size this model makes, and what one picture costs in credits. XL sizes use the larger base model."),
        );
        egui::Grid::new(("model-sizes", &model.id)).num_columns(4).spacing(vec2(t.space.section, t.space.inline)).show(ui, |ui| {
            for heading in ["Size", "Shape", "XL", "Credits"] {
                ui.label(RichText::new(heading).size(t.font.caption).color(t.text.faint));
            }
            ui.end_row();
            for resolution in &model.config.resolutions {
                widgets::mono(ui, resolution.size_label());
                ui.label(
                    RichText::new(if resolution.aspect_ratio.is_empty() { &resolution.name } else { &resolution.aspect_ratio }).size(t.font.label),
                );
                ui.label(RichText::new(if resolution.is_xl { "XL" } else { "" }).size(t.font.label).color(t.text.muted));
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
        ui.add_space(t.space.item);
        widgets::section(ui, "Settings", None);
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
            if field.multiple || field.max_files.is_some_and(|max| max > 1) {
                "images"
            } else {
                "image"
            }
        }
        FieldKind::ColorPalette => "colours",
        FieldKind::Unknown => "other",
    }
}

fn schema_details(ui: &mut Ui, t: &Tokens, model: &Model) {
    let Some(schema) = model.schema() else { return };
    ui.add_space(t.space.item);
    widgets::section(ui, "Inputs", Some("The settings this model asks for in the Create form. Options marked ×N multiply the gem price."));
    let amount = superimage_core::cost::amount;
    if let (Some(low), Some(high)) = (schema.min_cost, schema.max_cost) {
        widgets::faint(ui, format!("{}-{} gems per request, depending on the options", amount(low), amount(high)));
    }
    for field in schema.ordered() {
        ui.add_space(t.space.inline);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(field.label()).family(theme::semibold()).size(t.font.label));
            widgets::faint(ui, field_type(field));
            if field.required {
                widgets::badge(ui, "Required", t.text.faint);
            }
            if !field.description.is_empty() {
                widgets::info(ui, &field.description);
            }
        });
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
        if !facts.is_empty() {
            ui.label(RichText::new(facts.join(" · ")).size(t.font.caption).color(t.text.muted));
        }
    }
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
    ui.painter().rect_filled(rect, CornerRadius::ZERO, t.surface.sunken);
    match url.and_then(|url| app.images.web(url)) {
        Some(texture) => {
            let [w, h] = texture.size().map(|v| v as f32);
            ui.painter().image(texture.id(), rect, super::cover_uv(w, h), NO_TINT);
        }
        None => icons::paint(ui, rect, Icon::Library, t.size.icon_sm, t.text.faint),
    }
}

fn styles(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model) {
    ui.add_space(t.space.item);
    widgets::section(ui, "Styles (LoRA)", Some("A style adds a trained look or concept. Its trigger words are added to the prompt for you."));
    if !ensure_extra(app, page, ui, model, Extra::Styles) {
        return;
    }
    let loras = app.session.catalog().loras.get(&model.id).cloned().unwrap_or_default();
    if loras.is_empty() {
        widgets::faint(ui, "This model has no styles.");
    }
    let names: Vec<Vec<String>> = loras.iter().map(|lora| lora.categories.clone()).collect();
    category_chips(ui, t, "styles", &names, &mut page.style_category);
    for lora in loras.iter().filter(|lora| page.style_category.as_ref().is_none_or(|category| lora.categories.contains(category))) {
        ui.add_space(t.space.inline);
        ui.horizontal(|ui| {
            thumb(app, ui, t, lora.featured_image.as_deref());
            ui.vertical(|ui| {
                ui.label(RichText::new(&lora.name).family(theme::semibold()).size(t.font.label));
                if !lora.trigger_words.is_empty() {
                    widgets::faint(ui, format!("Trigger words: {}", lora.trigger_words.join(", ")));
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
}

fn characters(app: &mut App, page: &mut ModelsPage, ui: &mut Ui, t: &Tokens, model: &Model) {
    ui.add_space(t.space.item);
    widgets::section(ui, "Characters", Some("A character looks the same in every picture. Its embed code is put in front of the prompt."));
    if !ensure_extra(app, page, ui, model, Extra::Characters) {
        return;
    }
    let characters = app.session.catalog().characters.get(&model.id).cloned().unwrap_or_default();
    if characters.is_empty() {
        widgets::faint(ui, "This model has no characters.");
    }
    let names: Vec<Vec<String>> = characters.iter().map(|character| character.categories.clone()).collect();
    category_chips(ui, t, "characters", &names, &mut page.character_category);
    for character in
        characters.iter().filter(|character| page.character_category.as_ref().is_none_or(|category| character.categories.contains(category)))
    {
        ui.add_space(t.space.inline);
        ui.horizontal(|ui| {
            thumb(app, ui, t, character.featured_image.as_deref());
            ui.vertical(|ui| {
                ui.label(RichText::new(&character.name).family(theme::semibold()).size(t.font.label));
                ui.label(RichText::new(&character.embed_code).family(FontFamily::Monospace).size(t.font.mono).color(t.text.muted));
                // Some descriptions run to several paragraphs: the first lines, the rest on hover.
                let description = character.description.trim();
                if !description.is_empty() {
                    let short: String = description.lines().next().unwrap_or_default().chars().take(DESCRIPTION_CHARS).collect();
                    let cut = short.len() < description.len();
                    let shown = if cut { format!("{}…", short.trim_end()) } else { short };
                    let response = widgets::faint(ui, shown);
                    if cut {
                        response.on_hover_text(description);
                    }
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
    ui.add_space(t.space.item);
    widgets::section(ui, "My notes", Some("Only for you. Claude's model advisor reads your notes and ratings too."));
    let id = egui::Id::unique(("model-notes", &model.id));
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
    let usage = if note.uses > 0 {
        let last = if note.last_used > 0 { format!(" · last {}", super::when(note.last_used)) } else { String::new() };
        format!("Used {} time{}{last}", note.uses, if note.uses == 1 { "" } else { "s" })
    } else {
        "Not used yet".to_owned()
    };
    widgets::faint(ui, usage);
}
