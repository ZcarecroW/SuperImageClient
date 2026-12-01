//! The Library page: every picture on this computer (search, filters, a virtualised grid,
//! actions on a selection, side-by-side comparison, comparison grids) and the Supermachine cloud
//! gallery (folders, importing, moving).
//!
//! Reading the library is direct (`library().search`, cached per query and library revision);
//! every change goes through a command.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use egui::{Align, Color32, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use serde_json::{Value, json};
use superimage_core::library::{GridRef, SortOrder};
use superimage_core::remote::{FolderSort, RemoteImage, RemoteStatus, RemoteVideo};
use superimage_core::{ImageId, LibraryImage, LibraryQuery, MediaKind, RemoteId};
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskId, TaskKind};

use crate::app::{App, Dialog, Page};
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// Pictures fetched at a time; "Load more" fetches the next batch.
const PAGE_SIZE: u32 = 300;
/// Gap between grid tiles.
const GAP: f32 = 6.0;
/// Smallest thumbnail the size slider allows.
const THUMB_MIN: f32 = 96.0;
/// Largest thumbnail the size slider allows.
const THUMB_MAX: f32 = 360.0;
/// How much one arrow key press changes the thumbnail size.
const THUMB_STEP: f32 = 4.0;
/// Width of the search field.
const SEARCH_WIDTH: f32 = 260.0;
/// Width of a filter dropdown.
const FILTER_WIDTH: f32 = 128.0;
/// Width of the thumbnail-size slider.
const SIZE_SLIDER: f32 = 110.0;
/// Width of the "tag the selection" field.
const TAG_FIELD: f32 = 170.0;
/// Fewest and most pictures the comparison takes.
const COMPARE_RANGE: std::ops::RangeInclusive<usize> = 2..=4;
/// How far one arrow key press moves the before/after divider (share of the width).
const DIVIDER_STEP: f32 = 0.02;
/// Thickness of the before/after divider line.
const DIVIDER_LINE: f32 = 2.0;
/// Radius of the before/after divider's grip.
const GRIP: f32 = 14.0;
/// Width of the focus ring around the grip.
const GRIP_FOCUS: f32 = 2.0;
/// Height of the caption under a compared picture.
const COMPARE_CAPTION: f32 = 62.0;
/// Inset of the name labels drawn over the slider comparison.
const OVERLAY_INSET: f32 = 8.0;
/// Padding inside a name label drawn over a picture.
const OVERLAY_PAD: f32 = 6.0;
/// Width of the row labels of a comparison grid.
const SHEET_ROW_HEADER: f32 = 120.0;
/// Height of the column labels of a comparison grid.
const SHEET_COLUMN_HEADER: f32 = 26.0;
/// Most pictures of one comparison grid read at once.
const SHEET_LIMIT: u32 = 1000;
/// Default width of the cloud folder column.
const FOLDER_COLUMN: f32 = 240.0;
/// Narrowest and widest the cloud folder column can be dragged.
const FOLDER_COLUMN_RANGE: std::ops::RangeInclusive<f32> = 200.0..=380.0;
/// Side of the corner badges on a cloud tile.
const TILE_BADGE: f32 = 22.0;
/// Distance of a tile badge from the tile's edge.
const TILE_BADGE_INSET: f32 = 6.0;
/// Inner padding of one segment of the tab switch.
const SEGMENT_PAD: f32 = 14.0;
/// Gap between the tab switch's frame and its segments.
const SEGMENT_INSET: f32 = 3.0;
/// Width of the focus ring of a segment.
const SEGMENT_FOCUS: f32 = 2.0;
/// Width of the "loading" bar in an empty area.
const LOADING_BAR: f32 = 120.0;
/// Image tint that keeps the texture's own colours.
const NO_TINT: Color32 = Color32::WHITE;
/// The whole texture.
const FULL_UV: Rect = Rect { min: egui::Pos2 { x: 0.0, y: 0.0 }, max: egui::Pos2 { x: 1.0, y: 1.0 } };

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Local,
    Cloud,
}

/// What fills the middle of the local tab.
#[derive(Default)]
enum View {
    #[default]
    Grid,
    Compare(CompareView),
    Sheet(SheetView),
}

/// 2-4 pictures side by side, or two with a before/after divider.
struct CompareView {
    images: Vec<LibraryImage>,
    slider: bool,
    /// Where the divider is, 0 (left) to 1 (right).
    divider: f32,
}

/// Every picture of one comparison grid, laid out by its cell.
struct SheetView {
    grid: String,
    revision: Option<u64>,
    images: Vec<LibraryImage>,
}

/// The local grid's pictures for one query and library revision.
struct Results {
    filters: LibraryQuery,
    revision: u64,
    images: Vec<LibraryImage>,
    total: u64,
    error: Option<String>,
}

/// The models and tags offered by the filter dropdowns.
struct Facets {
    revision: u64,
    models: Vec<(RemoteId, String, u64)>,
    tags: Vec<(String, u64)>,
}

/// A background task whose end deserves a word to the user.
struct Pending {
    task: TaskId,
    what: PendingKind,
}

enum PendingKind {
    Saved(PathBuf),
    CloudImport,
    CloudMove { folder: Option<RemoteId> },
}

#[derive(Default)]
struct CloudPage {
    /// The account this state belongs to ([`superimage_engine::Session::cloud_epoch`]).
    epoch: u64,
    /// The folder list and the first page were requested.
    started: bool,
    /// The folder being browsed (`None`: all images).
    folder: Option<RemoteId>,
    selected: Vec<RemoteId>,
    anchor: Option<RemoteId>,
    /// Which listed cloud images are already in the library, per (library revision, listing).
    in_library: Option<(u64, Vec<RemoteId>, HashSet<RemoteId>)>,
    /// A folder waiting for the delete confirmation: id, name, also delete its pictures.
    delete_folder: Option<(RemoteId, String, bool)>,
    /// The gallery's videos are shown instead of a folder's pictures.
    videos: bool,
}

#[derive(Default)]
pub struct LibraryPage {
    tab: Tab,
    /// The filters (its `limit` and `offset` are ignored: the page fetches in batches).
    query: LibraryQuery,
    results: Option<Results>,
    facets: Option<Facets>,
    tag_text: String,
    view: View,
    pending: Vec<Pending>,
    cloud: CloudPage,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    // The page's own state is taken out for the frame, so it can be changed next to `app`.
    let mut page = std::mem::take(&mut app.library);
    report_finished(app, &mut page);
    header(app, &mut page, ui, &t);
    match page.tab {
        Tab::Local => local(app, &mut page, ui, &t),
        Tab::Cloud => cloud(app, &mut page, ui, &t),
    }
    delete_folder_dialog(app, &mut page, ui.ctx(), &t);
    app.library = page;
}

// --- Header ----------------------------------------------------------------------------------------

fn header(app: &mut App, page: &mut LibraryPage, ui: &mut Ui, t: &Tokens) {
    egui::Panel::top("library-header")
        .exact_size(t.size.control_md + 2.0 * t.space.stack)
        .resizable(false)
        .frame(Frame::NONE.fill(t.surface.panel).inner_margin(Margin::symmetric(t.space.pad_panel as i8, 0)))
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                let tabs = [(Tab::Local, "On this computer"), (Tab::Cloud, "Supermachine cloud")];
                if let Some(tab) = segmented(ui, t, page.tab, &tabs) {
                    page.tab = tab;
                }
                widgets::info(
                    ui,
                    "On this computer: every picture you made or imported, with the settings that made it. Supermachine cloud: the gallery in your Supermachine account, to import pictures from.",
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| match page.tab {
                    Tab::Local => {
                        widgets::slider(ui, &mut app.ui.thumb_size, THUMB_MIN..=THUMB_MAX, THUMB_STEP, SIZE_SLIDER, "Thumbnail size");
                        widgets::faint(ui, "Size");
                        ui.add_space(t.space.section);
                        if let Some(results) = &page.results {
                            widgets::faint(ui, count_line(results.images.len() as u64, results.total, "image"));
                        }
                    }
                    Tab::Cloud => {
                        let cloud = app.session.cloud();
                        if cloud.page > 0 {
                            widgets::faint(ui, count_line(cloud.images.len() as u64, cloud.total, "image"));
                        }
                        if app.session.busy(&TaskKind::Cloud) {
                            widgets::progress(ui, None, LOADING_BAR / 2.0);
                        }
                    }
                });
            });
        });
}

/// "12 pictures", "300 of 1234 pictures".
fn count_line(shown: u64, total: u64, noun: &str) -> String {
    let plural = if total == 1 { "" } else { "s" };
    if shown < total { format!("{shown} of {total} {noun}{plural}") } else { format!("{total} {noun}{plural}") }
}

/// A row of mutually exclusive segments (the tab switch). Returns the one clicked.
fn segmented<T: Copy + PartialEq>(ui: &mut Ui, t: &Tokens, current: T, options: &[(T, &str)]) -> Option<T> {
    let font = FontId::new(t.font.label, theme::semibold());
    let galleys: Vec<_> = options.iter().map(|(_, label)| ui.painter().layout_no_wrap((*label).to_owned(), font.clone(), t.text.normal)).collect();
    let inner: f32 = galleys.iter().map(|galley| galley.size().x + 2.0 * SEGMENT_PAD).sum();
    let (outer, _) = ui.allocate_exact_size(vec2(inner + 2.0 * SEGMENT_INSET, t.size.control_md), Sense::hover());
    let radius = CornerRadius::same(t.radius.control);
    ui.painter().rect(outer, radius, t.surface.sunken, Stroke::new(1.0, t.line.control_edge), egui::StrokeKind::Inside);
    let mut picked = None;
    let mut x = outer.left() + SEGMENT_INSET;
    for ((value, label), galley) in options.iter().zip(galleys) {
        let width = galley.size().x + 2.0 * SEGMENT_PAD;
        let rect = Rect::from_min_size(pos2(x, outer.top() + SEGMENT_INSET), vec2(width, outer.height() - 2.0 * SEGMENT_INSET));
        let response = ui.interact(rect, ui.make_persistent_id(("segment", *label)), Sense::click());
        let on = *value == current;
        let fill = if on {
            t.surface.raised
        } else if response.hovered() {
            t.state.hover
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect_filled(rect, radius, fill);
        let ink = if on || response.hovered() { t.text.normal } else { t.text.muted };
        ui.painter().galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, ink);
        if response.has_focus() {
            ui.painter().rect_stroke(rect, radius, Stroke::new(SEGMENT_FOCUS, t.line.focus), egui::StrokeKind::Inside);
        }
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, on, *label));
        if response.clicked() && !on {
            picked = Some(*value);
        }
        x += width;
    }
    picked
}

// --- Local: data -----------------------------------------------------------------------------------

/// Reads the grid's pictures again when the filters or the library changed. A change of the
/// library keeps as many pictures loaded as before, so the grid does not jump.
fn refresh_results(app: &App, page: &mut LibraryPage) {
    let revision = app.session.library_revision();
    let filters = page.query.clone();
    if page.results.as_ref().is_some_and(|results| results.filters == filters && results.revision == revision) {
        return;
    }
    let loaded = page.results.as_ref().filter(|results| results.filters == filters).map_or(0, |results| results.images.len() as u32);
    let query = LibraryQuery { limit: loaded.max(PAGE_SIZE), offset: 0, ..filters.clone() };
    page.results = Some(match app.session.library().search(&query) {
        Ok(found) => Results { filters, revision, images: found.images, total: found.total, error: None },
        Err(error) => Results { filters, revision, images: Vec::new(), total: 0, error: Some(error.to_string()) },
    });
}

fn load_more(app: &App, page: &mut LibraryPage) {
    let Some(results) = page.results.as_mut() else { return };
    let query = LibraryQuery { limit: PAGE_SIZE, offset: results.images.len() as u32, ..results.filters.clone() };
    match app.session.library().search(&query) {
        Ok(found) => {
            results.images.extend(found.images);
            results.total = found.total;
        }
        Err(error) => results.error = Some(error.to_string()),
    }
}

fn refresh_facets(app: &App, page: &mut LibraryPage) {
    let revision = app.session.library_revision();
    if page.facets.as_ref().is_some_and(|facets| facets.revision == revision) {
        return;
    }
    let library = app.session.library();
    page.facets = Some(Facets { revision, models: library.models_used().unwrap_or_default(), tags: library.all_tags().unwrap_or_default() });
}

/// The query without its filters (the sort stays).
fn cleared(query: &LibraryQuery) -> LibraryQuery {
    LibraryQuery { sort: query.sort, ..LibraryQuery::default() }
}

// --- Local: layout ---------------------------------------------------------------------------------

fn local(app: &mut App, page: &mut LibraryPage, ui: &mut Ui, t: &Tokens) {
    refresh_results(app, page);
    refresh_facets(app, page);
    let comparing = matches!(page.view, View::Compare(_));
    if !comparing && app.ui.show_inspector && app.session.focused_image().is_some() {
        egui::Panel::right("library-inspector")
            .default_size(t.size.inspector)
            .size_range(280.0..=560.0)
            .resizable(true)
            .frame(Frame::NONE.fill(t.surface.panel))
            .show(ui, |ui| super::inspector::show(app, ui));
    }
    egui::CentralPanel::default().frame(Frame::NONE.fill(t.surface.background)).show(ui, |ui| {
        let mut view = std::mem::take(&mut page.view);
        let next = match &mut view {
            View::Grid => browse(app, page, ui, t),
            View::Compare(compare) => (!compare_view(app, compare, ui, t)).then_some(View::Grid),
            View::Sheet(sheet) => (!sheet_view(app, &mut page.pending, sheet, ui, t)).then_some(View::Grid),
        };
        page.view = next.unwrap_or(view);
    });
}

/// Filters, the selection bar and the grid. Returns the view to switch to, if one was asked for.
fn browse(app: &mut App, page: &mut LibraryPage, ui: &mut Ui, t: &Tokens) -> Option<View> {
    let mut next = None;
    Frame::NONE.inner_margin(Margin { left: t.space.pad_panel as i8, right: t.space.pad_panel as i8, top: t.space.stack as i8, bottom: 0 }).show(
        ui,
        |ui| {
            filter_bar(page, ui, t);
            if app.session.selection().images.len() >= 2 {
                ui.add_space(t.space.stack);
                next = selection_bar(app, page, ui, t);
            }
            if let Some(view) = grid_hint(app, page, ui, t) {
                next = Some(view);
            }
            ui.add_space(t.space.stack);
            grid(app, page, ui, t);
        },
    );
    next
}

fn filter_bar(page: &mut LibraryPage, ui: &mut Ui, t: &Tokens) {
    let query = &mut page.query;
    let facets = page.facets.as_ref();
    ui.horizontal_wrapped(|ui| {
        widgets::text_field(ui, &mut query.text, "Search prompts, titles, tags, notes", SEARCH_WIDTH);
        if widgets::chip(ui, "Favourites", query.favorites_only).on_hover_text("Only pictures marked with the heart").clicked() {
            query.favorites_only = !query.favorites_only;
        }
        ui.add_space(t.space.inline);
        for (rating, label) in [(0u8, "Any rating"), (3, "3+ stars"), (4, "4+ stars"), (5, "5 stars")] {
            if widgets::chip(ui, label, query.min_rating == rating).clicked() {
                query.min_rating = rating;
            }
        }
        ui.add_space(t.space.inline);
        let kinds: Vec<(Option<MediaKind>, String)> =
            std::iter::once((None, "All kinds".to_owned())).chain(MediaKind::ALL.iter().map(|kind| (Some(*kind), kind.label().to_owned()))).collect();
        if let Some(kind) = widgets::dropdown(ui, "library-kind", "Kind", &query.kinds.first().copied(), &kinds, FILTER_WIDTH) {
            query.kinds = kind.into_iter().collect();
        }
        let models: Vec<(Option<RemoteId>, String)> = std::iter::once((None, "All models".to_owned()))
            .chain(facets.into_iter().flat_map(|facets| facets.models.iter()).map(|(id, title, count)| (Some(id.clone()), format!("{title} ({count})"))))
            .collect();
        if let Some(model) = widgets::dropdown(ui, "library-model", "Model", &query.model_id, &models, FILTER_WIDTH) {
            query.model_id = model;
        }
        let tags: Vec<(Option<String>, String)> = std::iter::once((None, "All tags".to_owned()))
            .chain(facets.into_iter().flat_map(|facets| facets.tags.iter()).map(|(tag, count)| (Some(tag.clone()), format!("{tag} ({count})"))))
            .collect();
        if let Some(tag) = widgets::dropdown(ui, "library-tag", "Tag", &query.tag, &tags, FILTER_WIDTH) {
            query.tag = tag;
        }
        let sorts = [
            (SortOrder::Newest, "Newest first".to_owned()),
            (SortOrder::Oldest, "Oldest first".to_owned()),
            (SortOrder::Rating, "Best rated".to_owned()),
            (SortOrder::Relevance, "Best match".to_owned()),
        ];
        if let Some(sort) = widgets::dropdown(ui, "library-sort", "Sort", &query.sort, &sorts, FILTER_WIDTH) {
            query.sort = sort;
        }
        widgets::info(ui, "Search finds words in prompts, titles, tags and notes (the start of a word is enough). \"Best match\" sorts by how well a picture matches the search.");
        if query.is_filtered() && widgets::button(ui, "Clear filters", Variant::Ghost).clicked() {
            *query = cleared(query);
        }
    });
}

/// Actions on two or more selected pictures.
fn selection_bar(app: &mut App, page: &mut LibraryPage, ui: &mut Ui, t: &Tokens) -> Option<View> {
    let ids = app.session.selection().images.clone();
    let raw: Vec<i64> = ids.iter().map(|id| id.0).collect();
    let loaded: Vec<&LibraryImage> = page.results.iter().flat_map(|results| results.images.iter()).filter(|image| ids.contains(&image.id)).collect();
    let all_favourite = !loaded.is_empty() && loaded.iter().all(|image| image.favorite);
    let common_rating = loaded.first().map(|first| first.rating).filter(|rating| loaded.iter().all(|image| image.rating == *rating)).unwrap_or(0);
    let mut next = None;
    Frame::NONE.fill(t.state.wash).stroke(t.hairline()).inner_margin(Margin::symmetric(t.space.item as i8, t.space.inline as i8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{} selected", ids.len())).family(theme::semibold()).size(t.font.label));
            ui.add_space(t.space.inline);
            let heart_label = if all_favourite { "Unmark the selected as favourites" } else { "Mark the selected as favourites" };
            if widgets::icon_button(ui, Icon::Heart, heart_label, t.size.control_md, all_favourite).clicked() {
                app.run(c::LIBRARY_FAVORITE, json!({"ids": raw, "favorite": !all_favourite}));
            }
            if let Some(rating) = widgets::rating(ui, common_rating, "Rate the selected") {
                app.run(c::LIBRARY_RATE, json!({"ids": raw, "rating": rating}));
            }
            let field = widgets::text_field(ui, &mut page.tag_text, "Tag the selected (Enter)", TAG_FIELD);
            if field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) && !page.tag_text.trim().is_empty() {
                if app.run(c::LIBRARY_ADD_TAGS, json!({"ids": raw, "tags": [page.tag_text.trim()]})).is_some() {
                    app.toast(NoticeKind::Success, "Tagged", format!("\"{}\" on {} picture(s)", page.tag_text.trim(), ids.len()));
                }
                page.tag_text.clear();
                field.request_focus();
            }
            let comparable = COMPARE_RANGE.contains(&ids.len());
            let compare = ui.add_enabled(comparable, |ui: &mut Ui| widgets::icon_text_button(ui, Icon::Compare, "Compare", Variant::Secondary));
            let compare = if comparable {
                compare.on_hover_text("Side by side, or two with a before/after slider")
            } else {
                compare.on_disabled_hover_text("Compare takes 2 to 4 pictures.")
            };
            if compare.clicked() {
                next = Some(View::Compare(CompareView { images: in_order(app, &ids), slider: false, divider: 0.5 }));
            }
            if widgets::icon_text_button(ui, Icon::Download, "Export ZIP…", Variant::Secondary)
                .on_hover_text("The pictures with a JSON file of their settings each, in one ZIP file")
                .clicked()
            {
                super::export_selection(app);
            }
            if widgets::icon_text_button(ui, Icon::Grid, "Contact sheet…", Variant::Secondary)
                .on_hover_text("All selected pictures in one PNG grid")
                .clicked()
            {
                contact_sheet(app, &mut page.pending, raw.clone(), None, "contact-sheet.png");
            }
            claude_tag_button(app, ui, &raw);
            if widgets::icon_text_button(ui, Icon::Trash, "Delete…", Variant::Danger).clicked() {
                app.dialog = Some(Dialog::ConfirmDelete { ids: ids.clone(), cloud: false });
            }
            if widgets::button(ui, "Clear selection", Variant::Ghost).clicked() {
                app.run(c::LIBRARY_SELECT, json!({"ids": []}));
            }
        });
    });
    next
}

fn claude_tag_button(app: &mut App, ui: &mut Ui, raw: &[i64]) {
    if !app.session.settings().claude.enabled {
        return;
    }
    let busy = app.session.busy(&TaskKind::Claude(superimage_core::ClaudeTask::Tagging));
    let enabled = app.session.enabled(c::CLAUDE_TAG);
    let label = if busy { "Claude is tagging…" } else { "Auto-tag with Claude" };
    let response = ui.add_enabled(enabled, |ui: &mut Ui| widgets::icon_text_button(ui, Icon::Claude, label, Variant::Secondary));
    let response = match app.session.disabled_reason(c::CLAUDE_TAG) {
        Some(why) => response.on_disabled_hover_text(why),
        None => response.on_hover_text("Claude looks at each picture and gives it a title and tags for search (sends the pictures, downscaled)."),
    };
    if response.clicked() && app.run(c::CLAUDE_TAG, json!({"ids": raw})).is_some() {
        app.toast(NoticeKind::Info, "Claude is tagging", format!("{} picture(s). Titles and tags appear as they arrive.", raw.len()));
    }
}

/// The pictures with these ids, in this order.
fn in_order(app: &App, ids: &[ImageId]) -> Vec<LibraryImage> {
    let mut found: HashMap<ImageId, LibraryImage> =
        app.session.library().get_many(ids).unwrap_or_default().into_iter().map(|image| (image.id, image)).collect();
    ids.iter().filter_map(|id| found.remove(id)).collect()
}

/// Asks where to save, then writes the pictures as one PNG grid in the background.
fn contact_sheet(app: &mut App, pending: &mut Vec<Pending>, ids: Vec<i64>, columns: Option<usize>, suggested: &str) {
    let count = ids.len();
    let mut params = json!({"ids": ids});
    if let Some(columns) = columns {
        params["columns"] = json!(columns);
    }
    save_sheet(app, pending, params, count, suggested);
}

/// Asks where to save, then makes the sheet on a worker; `params` has `ids` or `cells`.
fn save_sheet(app: &mut App, pending: &mut Vec<Pending>, mut params: Value, pictures: usize, suggested: &str) {
    let Some(path) = app.platform.pick_save.as_ref().and_then(|pick| pick(suggested, "png")) else { return };
    params["path"] = json!(path);
    if let Some(task) = app.run_task(c::LIBRARY_CONTACT_SHEET, params) {
        app.toast(NoticeKind::Info, "Making the contact sheet", format!("{pictures} picture(s)"));
        pending.push(Pending { task, what: PendingKind::Saved(path) });
    }
}

/// When the focused picture belongs to a comparison grid, offers to show the whole grid.
fn grid_hint(app: &mut App, page: &LibraryPage, ui: &mut Ui, t: &Tokens) -> Option<View> {
    let focused = app.session.focused_image()?;
    let grid: GridRef = page.results.as_ref()?.images.iter().find(|image| image.id == focused)?.grid.clone()?;
    let mut next = None;
    ui.add_space(t.space.stack);
    Frame::NONE.fill(t.state.wash).inner_margin(Margin::symmetric(t.space.item as i8, t.space.inline as i8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            icons::show(ui, Icon::Grid, t.size.icon_sm, t.text.muted);
            let axes = if grid.y_axis.is_empty() { grid.x_axis.clone() } else { format!("{} × {}", grid.x_axis, grid.y_axis) };
            widgets::muted(ui, format!("This picture is part of a comparison grid ({axes})."));
            if widgets::button(ui, "Show the whole grid", Variant::Secondary).clicked() {
                next = Some(View::Sheet(SheetView { grid: grid.id.clone(), revision: None, images: Vec::new() }));
            }
        });
    });
    next
}

/// The virtualised grid of library pictures.
fn grid(app: &mut App, page: &mut LibraryPage, ui: &mut Ui, t: &Tokens) {
    let Some(results) = page.results.take() else { return };
    if let Some(error) = &results.error {
        ui.label(RichText::new(format!("The library could not be read: {error}")).color(t.status.bad.fg));
    }
    if results.images.is_empty() {
        if results.filters.is_filtered() {
            if widgets::empty_state(
                ui,
                Icon::Search,
                "Nothing matches",
                "No picture matches these filters. Try other words or fewer filters.",
                Some("Clear filters"),
            ) {
                page.query = cleared(&page.query);
            }
        } else if widgets::empty_state(
            ui,
            Icon::Library,
            "Your library is empty",
            "Everything you generate is saved here with its settings. You can also import image files or drop them on the window.",
            Some("Import images…"),
        ) {
            super::import_files(app);
        }
        page.results = Some(results);
        return;
    }
    let width = ui.available_width();
    let wish = app.ui.thumb_size.clamp(THUMB_MIN, THUMB_MAX);
    let columns = ((width + GAP) / (wish + GAP)).floor().max(1.0) as usize;
    let side = ((width - GAP * (columns as f32 - 1.0)) / columns as f32).floor().max(1.0);
    let more = (results.images.len() as u64) < results.total;
    let rows = results.images.len().div_ceil(columns) + usize::from(more);
    let order: Vec<ImageId> = results.images.iter().map(|image| image.id).collect();
    let selection: HashSet<ImageId> = app.session.selection().images.iter().copied().collect();
    let mut wants_more = false;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = GAP;
        egui::ScrollArea::vertical().id_salt("library-grid").auto_shrink([false, false]).show_rows(ui, side, rows, |ui, range| {
            for row in range {
                let start = row * columns;
                if start >= results.images.len() {
                    let size = vec2(ui.available_width(), side);
                    ui.allocate_ui_with_layout(size, Layout::top_down(Align::Center), |ui| {
                        ui.add_space(t.space.section);
                        widgets::faint(ui, count_line(results.images.len() as u64, results.total, "image"));
                        if widgets::button(ui, "Load more", Variant::Secondary).clicked() {
                            wants_more = true;
                        }
                    });
                    continue;
                }
                let end = (start + columns).min(results.images.len());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for image in &results.images[start..end] {
                        let response = super::image_tile(app, ui, image, side, selection.contains(&image.id));
                        if response.clicked() {
                            super::select_click(app, ui, image.id, &order);
                            app.ui.show_inspector = true;
                        }
                        if response.double_clicked() && app.run(c::DRAFT_FROM_IMAGE, json!({"id": image.id.0})).is_some() {
                            app.go(Page::Create);
                        }
                        super::create::tile_menu(app, &response, image);
                    }
                });
            }
        });
    });
    page.results = Some(results);
    if wants_more {
        load_more(app, page);
    }
}

// --- Local: comparison -----------------------------------------------------------------------------

/// Draws the comparison over the central area. Returns whether it stays open.
fn compare_view(app: &mut App, view: &mut CompareView, ui: &mut Ui, t: &Tokens) -> bool {
    let mut open = true;
    Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| {
        ui.horizontal(|ui| {
            widgets::hud(ui, "Compare");
            widgets::info(ui, "The selected pictures side by side, with their settings below. Esc closes.");
            if view.images.len() == 2 {
                ui.add_space(t.space.section);
                if widgets::chip(ui, "Side by side", !view.slider).clicked() {
                    view.slider = false;
                }
                if widgets::chip(ui, "Slider", view.slider).clicked() {
                    view.slider = true;
                }
                widgets::info(
                    ui,
                    "Slider: the first picture lies over the second. Drag the line, or focus it (Tab) and use the arrow keys, to wipe between them.",
                );
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::icon_text_button(ui, Icon::Close, "Close comparison", Variant::Secondary).on_hover_text("Esc").clicked() {
                    open = false;
                }
            });
        });
        ui.add_space(t.space.item);
        let area = ui.available_rect_before_wrap();
        if view.slider && view.images.len() == 2 {
            slider_compare(app, view, ui, t, area);
        } else {
            side_by_side(app, &view.images, ui, t, area);
        }
        ui.advance_cursor_after_rect(area);
    });
    if app.dialog.is_none() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        open = false;
    }
    open
}

fn side_by_side(app: &mut App, images: &[LibraryImage], ui: &mut Ui, t: &Tokens, area: Rect) {
    let count = images.len().max(1) as f32;
    let width = (area.width() - GAP * (count - 1.0)) / count;
    for (index, image) in images.iter().enumerate() {
        let column = Rect::from_min_size(pos2(area.left() + index as f32 * (width + GAP), area.top()), vec2(width, area.height()));
        let picture = Rect::from_min_max(column.min, pos2(column.max.x, column.max.y - COMPARE_CAPTION));
        paint_picture(app, ui, t, image, picture, None);
        let response = ui.interact(picture, ui.make_persistent_id(("compare-picture", index)), Sense::hover());
        let name = format!("Picture {}: {}", index + 1, image.display_name());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &name));
        caption(ui, t, image, Rect::from_min_max(pos2(column.left(), picture.bottom()), column.max));
    }
}

/// One picture letterboxed into `area`, clipped to `clip` if given.
fn paint_picture(app: &mut App, ui: &Ui, t: &Tokens, image: &LibraryImage, area: Rect, clip: Option<Rect>) {
    let painter = ui.painter().with_clip_rect(clip.unwrap_or(area).intersect(ui.clip_rect()));
    painter.rect_filled(area, CornerRadius::ZERO, t.surface.sunken);
    match app.images.full(image.id) {
        Some(texture) => {
            let [w, h] = texture.size().map(|v| v as f32);
            painter.image(texture.id(), super::fit(area, w, h), FULL_UV, NO_TINT);
        }
        None => icons::paint(ui, area, Icon::Library, 24.0, t.text.faint),
    }
}

/// Name and key settings under a compared picture.
fn caption(ui: &Ui, t: &Tokens, image: &LibraryImage, rect: Rect) {
    let width = rect.width() - 2.0 * t.space.tight;
    let mut details = vec![format!(
        "{} · {} × {}",
        if image.model_title.is_empty() { image.kind.label() } else { image.model_title.as_str() },
        image.width,
        image.height
    )];
    let mut settings = Vec::new();
    if let Some(seed) = image.seed {
        settings.push(format!("seed {seed}"));
    }
    for (key, label) in [("steps", "steps"), ("guidance", "guidance"), ("sampler", "")] {
        if let Some(value) = image.params.get(key).filter(|value| !value.is_null()) {
            let value = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
            settings.push(if label.is_empty() { value } else { format!("{label} {value}") });
        }
    }
    if !settings.is_empty() {
        details.push(settings.join(" · "));
    }
    let mut y = rect.top() + t.space.stack;
    let name = widgets::elided(ui, &image.display_name(), FontId::new(t.font.label, theme::semibold()), t.text.normal, width);
    let height = name.size().y;
    ui.painter().galley(pos2(rect.left(), y), name, t.text.normal);
    y += height + t.space.tight;
    for line in details {
        let galley = widgets::elided(ui, &line, FontId::new(t.font.caption, FontFamily::Proportional), t.text.muted, width);
        let height = galley.size().y;
        ui.painter().galley(pos2(rect.left(), y), galley, t.text.muted);
        y += height + t.space.tight;
    }
}

/// Two pictures over each other, the first clipped at a draggable divider.
fn slider_compare(app: &mut App, view: &mut CompareView, ui: &mut Ui, t: &Tokens, area: Rect) {
    let (Some(first), Some(second)) = (view.images.first(), view.images.get(1)) else { return };
    let picture = Rect::from_min_max(area.min, pos2(area.max.x, area.max.y - COMPARE_CAPTION));
    let response = ui.interact(picture, ui.make_persistent_id("compare-divider"), Sense::click_and_drag());
    if let Some(pointer) = response.interact_pointer_pos()
        && picture.width() > 0.0
    {
        view.divider = ((pointer.x - picture.left()) / picture.width()).clamp(0.0, 1.0);
    }
    if response.has_focus() {
        ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        let presses = ui.input(|input| input.num_presses(egui::Key::ArrowRight) as f32 - input.num_presses(egui::Key::ArrowLeft) as f32);
        view.divider = (view.divider + presses * DIVIDER_STEP).clamp(0.0, 1.0);
    }
    let x = picture.left() + view.divider * picture.width();
    paint_picture(app, ui, t, second, picture, None);
    paint_picture(app, ui, t, first, picture, Some(Rect::from_min_max(picture.min, pos2(x, picture.max.y))));
    let painter = ui.painter();
    painter.vline(x, picture.y_range(), Stroke::new(DIVIDER_LINE, t.surface.knob));
    let grip = pos2(x, picture.center().y);
    painter.circle(grip, GRIP, t.surface.knob, Stroke::new(1.0, t.line.control_edge));
    icons::paint(ui, Rect::from_center_size(grip, vec2(GRIP, GRIP) * 2.0), Icon::Swap, t.size.icon_sm, t.text.on_inverted);
    if response.has_focus() {
        painter.circle_stroke(grip, GRIP + GRIP_FOCUS, Stroke::new(GRIP_FOCUS, t.line.focus));
    }
    name_tag(ui, t, &format!("1 · {}", first.display_name()), picture, false);
    name_tag(ui, t, &format!("2 · {}", second.display_name()), picture, true);
    response.widget_info(|| egui::WidgetInfo::slider(true, f64::from(view.divider), "Before and after divider"));
    let half = picture.width() / 2.0;
    caption(ui, t, first, Rect::from_min_max(pos2(picture.left(), picture.bottom()), pos2(picture.left() + half - GAP, area.bottom())));
    caption(ui, t, second, Rect::from_min_max(pos2(picture.left() + half + GAP, picture.bottom()), area.max));
}

/// A picture's name on a dark tag in a top corner of `area`.
fn name_tag(ui: &Ui, t: &Tokens, text: &str, area: Rect, right: bool) {
    let galley =
        widgets::elided(ui, text, FontId::new(t.font.caption, FontFamily::Proportional), t.text.on_accent, area.width() / 2.0 - 2.0 * OVERLAY_INSET);
    let size = galley.size() + vec2(2.0 * OVERLAY_PAD, OVERLAY_PAD);
    let min =
        if right { pos2(area.right() - OVERLAY_INSET - size.x, area.top() + OVERLAY_INSET) } else { area.min + vec2(OVERLAY_INSET, OVERLAY_INSET) };
    let rect = Rect::from_min_size(min, size);
    ui.painter().rect_filled(rect, CornerRadius::same(t.radius.control), t.surface.scrim);
    ui.painter().galley(rect.min + vec2(OVERLAY_PAD, OVERLAY_PAD / 2.0), galley, t.text.on_accent);
}

// --- Local: comparison grids -----------------------------------------------------------------------

/// Every picture of one comparison grid, with the axis values as headers. Returns whether it stays open.
fn sheet_view(app: &mut App, pending: &mut Vec<Pending>, sheet: &mut SheetView, ui: &mut Ui, t: &Tokens) -> bool {
    let revision = app.session.library_revision();
    if sheet.revision != Some(revision) {
        let query = LibraryQuery { grid_id: Some(sheet.grid.clone()), sort: SortOrder::Oldest, limit: SHEET_LIMIT, ..LibraryQuery::default() };
        sheet.images = app.session.library().search(&query).map(|found| found.images).unwrap_or_default();
        sheet.revision = Some(revision);
    }
    let cells: Vec<(GridRef, &LibraryImage)> = sheet.images.iter().filter_map(|image| image.grid.clone().map(|grid| (grid, image))).collect();
    let mut columns: BTreeMap<u32, String> = BTreeMap::new();
    let mut rows: BTreeMap<u32, String> = BTreeMap::new();
    for (grid, _) in &cells {
        columns.entry(grid.x).or_insert_with(|| grid.x_label.clone());
        rows.entry(grid.y).or_insert_with(|| grid.y_label.clone());
    }
    // A request with "Images" 2-4 puts that many pictures in one cell: every cell gets as many
    // slots as the fullest one, so the columns stay aligned.
    let mut at: HashMap<(u32, u32), Vec<&LibraryImage>> = HashMap::new();
    for (grid, image) in &cells {
        at.entry((grid.x, grid.y)).or_default().push(*image);
    }
    let per_cell = at.values().map(Vec::len).max().unwrap_or(1).max(1);
    let (x_axis, y_axis) = cells.first().map(|(grid, _)| (grid.x_axis.clone(), grid.y_axis.clone())).unwrap_or_default();
    let with_rows = !(rows.len() == 1 && y_axis.is_empty());
    // Row by row, as the contact sheet lays them out; an empty slot (a failed or deleted
    // picture) stays empty there too.
    let mut slots: Vec<Option<ImageId>> = Vec::new();
    for y in rows.keys() {
        for x in columns.keys() {
            for slot in 0..per_cell {
                slots.push(at.get(&(*x, *y)).and_then(|images| images.get(slot)).map(|image| image.id));
            }
        }
    }
    let ordered: Vec<ImageId> = slots.iter().flatten().copied().collect();
    let mut open = true;
    let mut export = false;
    Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| {
        ui.horizontal(|ui| {
            widgets::hud(ui, "Comparison grid");
            let axes = if with_rows { format!("Columns: {x_axis} · Rows: {y_axis}") } else { format!("Columns: {x_axis}") };
            widgets::faint(ui, axes);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::icon_text_button(ui, Icon::Close, "Close grid", Variant::Secondary).on_hover_text("Esc").clicked() {
                    open = false;
                }
                let can_export = !ordered.is_empty();
                if ui
                    .add_enabled(can_export, |ui: &mut Ui| {
                        widgets::icon_text_button(ui, Icon::Download, "Export as contact sheet…", Variant::Secondary)
                    })
                    .clicked()
                {
                    export = true;
                }
            });
        });
        ui.add_space(t.space.item);
        if cells.is_empty() {
            widgets::empty_state(ui, Icon::Grid, "This grid is empty", "Its pictures were deleted or are still being made.", None);
            return;
        }
        let header = if with_rows { SHEET_ROW_HEADER } else { 0.0 };
        let count = (columns.len() * per_cell).max(1) as f32;
        let fitted = (ui.available_width() - header - GAP * count) / count;
        let side = fitted.clamp(THUMB_MIN, app.ui.thumb_size.max(THUMB_MIN));
        let column_width = side * per_cell as f32 + GAP * (per_cell - 1) as f32;
        let selection: HashSet<ImageId> = app.session.selection().images.iter().copied().collect();
        egui::ScrollArea::both().id_salt("library-sheet").auto_shrink([false, false]).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(GAP, GAP);
            ui.horizontal(|ui| {
                if with_rows {
                    ui.allocate_exact_size(vec2(header, SHEET_COLUMN_HEADER), Sense::hover());
                }
                for label in columns.values() {
                    let (rect, response) = ui.allocate_exact_size(vec2(column_width, SHEET_COLUMN_HEADER), Sense::hover());
                    header_text(ui, t, label, rect, Align::Center);
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ColumnHeader, true, label));
                }
            });
            for (y, label) in &rows {
                ui.horizontal(|ui| {
                    if with_rows {
                        let (rect, response) = ui.allocate_exact_size(vec2(header, side), Sense::hover());
                        header_text(ui, t, label, rect, Align::Min);
                        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::RowHeader, true, label));
                    }
                    for x in columns.keys() {
                        for slot in 0..per_cell {
                            match at.get(&(*x, *y)).and_then(|images| images.get(slot)) {
                                Some(image) => {
                                    let response = super::image_tile(app, ui, image, side, selection.contains(&image.id));
                                    if response.clicked() {
                                        super::select_click(app, ui, image.id, &ordered);
                                        app.ui.show_inspector = true;
                                    }
                                    if response.double_clicked() && app.run(c::DRAFT_FROM_IMAGE, json!({"id": image.id.0})).is_some() {
                                        app.go(Page::Create);
                                    }
                                    super::create::tile_menu(app, &response, image);
                                }
                                None => {
                                    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
                                    ui.painter().rect_stroke(
                                        rect.shrink(0.5),
                                        CornerRadius::ZERO,
                                        Stroke::new(1.0, t.line.dashed),
                                        egui::StrokeKind::Inside,
                                    );
                                }
                            }
                        }
                    }
                });
            }
        });
    });
    if export {
        let cells: Vec<Option<i64>> = slots.iter().map(|slot| slot.map(|id| id.0)).collect();
        let params = json!({"cells": cells, "columns": columns.len() * per_cell});
        save_sheet(app, pending, params, ordered.len(), "comparison-grid.png");
    }
    if app.dialog.is_none() && ui.input(|input| input.key_pressed(egui::Key::Escape)) {
        open = false;
    }
    open
}

/// An axis value as a column or row header.
fn header_text(ui: &Ui, t: &Tokens, text: &str, rect: Rect, align: Align) {
    let galley = widgets::elided(ui, text, FontId::new(t.font.label, theme::semibold()), t.text.muted, rect.width() - t.space.item);
    let x = match align {
        Align::Center => rect.center().x - galley.size().x / 2.0,
        _ => rect.left(),
    };
    // Column labels and row labels alike sit in the middle of their band.
    let y = rect.center().y - galley.size().y / 2.0;
    ui.painter().galley(pos2(x, y), galley, t.text.muted);
}

// --- Cloud -----------------------------------------------------------------------------------------

fn cloud(app: &mut App, page: &mut LibraryPage, ui: &mut Ui, t: &Tokens) {
    if !app.session.has_key() {
        egui::CentralPanel::default().frame(Frame::NONE.fill(t.surface.background)).show(ui, |ui| {
            if widgets::empty_state(
                ui,
                Icon::Cloud,
                "Connect your Supermachine account",
                "The cloud gallery shows the pictures stored in your Supermachine account. Add your API key to see them.",
                Some("Add API key"),
            ) {
                app.dialog = Some(Dialog::AddProfile { name: "My account".into(), key: String::new() });
            }
        });
        return;
    }
    // Another account: its gallery starts fresh (folder, selection, listing).
    if page.cloud.epoch != app.session.cloud_epoch() {
        page.cloud = CloudPage { epoch: app.session.cloud_epoch(), ..CloudPage::default() };
    }
    if !page.cloud.started {
        page.cloud.started = true;
        page.cloud.folder = app.session.cloud().folder.clone();
        app.run(c::CLOUD_FOLDERS, json!({}));
        app.run(c::CLOUD_IMAGES, json!({"folderId": page.cloud.folder, "page": 1}));
    }
    egui::Panel::left("cloud-folders")
        .default_size(FOLDER_COLUMN)
        .size_range(FOLDER_COLUMN_RANGE)
        .resizable(true)
        .frame(Frame::NONE.fill(t.surface.panel).inner_margin(Margin::same(t.space.pad_panel as i8)))
        .show(ui, |ui| folders(app, page, ui, t));
    egui::CentralPanel::default().frame(Frame::NONE.fill(t.surface.background)).show(ui, |ui| {
        Frame::NONE.inner_margin(Margin { left: t.space.pad_panel as i8, right: t.space.pad_panel as i8, top: t.space.stack as i8, bottom: 0 }).show(
            ui,
            |ui| {
                cloud_toolbar(app, page, ui, t);
                if let Some(error) = app.session.cloud().error.clone() {
                    ui.add_space(t.space.stack);
                    cloud_error(app, page, ui, t, &error);
                }
                ui.add_space(t.space.stack);
                cloud_grid(app, page, ui, t);
            },
        );
    });
}

fn browse_folder(app: &mut App, page: &mut LibraryPage, folder: Option<RemoteId>) {
    page.cloud.folder = folder;
    page.cloud.videos = false;
    page.cloud.selected.clear();
    page.cloud.anchor = None;
    app.run(c::CLOUD_IMAGES, json!({"folderId": page.cloud.folder, "page": 1}));
}

fn browse_videos(app: &mut App, page: &mut LibraryPage) {
    page.cloud.videos = true;
    page.cloud.selected.clear();
    page.cloud.anchor = None;
    app.run(c::CLOUD_VIDEOS, json!({"page": 1}));
}

fn refresh_cloud(app: &mut App, page: &LibraryPage) {
    app.run(c::CLOUD_FOLDERS, json!({}));
    if page.cloud.videos {
        app.run(c::CLOUD_VIDEOS, json!({"page": 1}));
    } else {
        app.run(c::CLOUD_IMAGES, json!({"folderId": page.cloud.folder, "page": 1}));
    }
}

/// The listing of pictures outside folders holds only the newest few: Supermachine's API lists
/// no older ones (see the `supermachine-api` skill).
const OUTSIDE_FOLDERS: &str = "Newest outside folders";
const OUTSIDE_FOLDERS_HINT: &str = "Supermachine lists only the 10 newest pictures that are in no folder. Older ones stay in your gallery on supermachine.art; move new pictures into folders to keep them reachable here.";

fn folders(app: &mut App, page: &mut LibraryPage, ui: &mut Ui, t: &Tokens) {
    let cloud = app.session.cloud().clone();
    ui.horizontal(|ui| {
        widgets::hud(ui, "Folders");
        widgets::info(
            ui,
            "The folders of your Supermachine gallery. Click one to see its pictures; select pictures to move them into another folder, import them or delete them.",
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::icon_button(ui, Icon::Refresh, "Refresh the cloud gallery", t.size.control_sm, false).clicked() {
                refresh_cloud(app, page);
            }
        });
    });
    ui.add_space(t.space.stack);
    ui.horizontal(|ui| {
        if widgets::icon_text_button(ui, Icon::Add, "New folder…", Variant::Secondary).clicked() {
            app.dialog = Some(Dialog::Text {
                title: "New cloud folder".into(),
                label: "Folder name".into(),
                value: String::new(),
                command: c::CLOUD_CREATE_FOLDER.into(),
                param: "name".into(),
                extra: json!({}),
            });
        }
        let current = page.cloud.folder.as_ref().and_then(|id| cloud.folders.iter().find(|folder| &folder.id == id));
        if let Some(folder) = current {
            if widgets::icon_button(ui, Icon::Pen, "Rename this folder…", t.size.control_md, false).clicked() {
                app.dialog = Some(Dialog::Text {
                    title: "Rename folder".into(),
                    label: "New folder name".into(),
                    value: folder.name.clone(),
                    command: c::CLOUD_RENAME_FOLDER.into(),
                    param: "name".into(),
                    extra: json!({"id": folder.id}),
                });
            }
            if widgets::icon_button(ui, Icon::Trash, "Delete this folder…", t.size.control_md, false).clicked() {
                page.cloud.delete_folder = Some((folder.id.clone(), folder.name.clone(), false));
            }
        }
    });
    ui.add_space(t.space.stack);
    let sort = app.session.settings().library.cloud_folder_sort;
    let options: Vec<(FolderSort, String)> = FolderSort::ALL.iter().map(|sort| (*sort, sort.label().to_owned())).collect();
    if let Some(chosen) = widgets::dropdown(ui, "cloud-folder-sort", "Folder order", &sort, &options, ui.available_width()) {
        app.run(c::CLOUD_FOLDERS, json!({"sort": chosen}));
    }
    ui.add_space(t.space.stack);
    egui::ScrollArea::vertical().id_salt("cloud-folder-list").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = t.space.tight;
        let total = if cloud.folder.is_none() && cloud.page > 0 { cloud.total.to_string() } else { String::new() };
        let outside = page.cloud.folder.is_none() && !page.cloud.videos;
        if widgets::list_row(ui, Some(Icon::Cloud), "Outside folders", &total, outside).on_hover_text(OUTSIDE_FOLDERS_HINT).clicked() && !outside {
            browse_folder(app, page, None);
        }
        let videos = if cloud.videos_page > 0 { cloud.videos_total.to_string() } else { String::new() };
        if widgets::list_row(ui, Some(Icon::Video), "Videos", &videos, page.cloud.videos)
            .on_hover_text("Every video in your Supermachine gallery (videos are not kept in folders).")
            .clicked()
            && !page.cloud.videos
        {
            browse_videos(app, page);
        }
        for folder in &cloud.folders {
            let selected = !page.cloud.videos && page.cloud.folder.as_ref() == Some(&folder.id);
            if widgets::list_row(ui, Some(Icon::Folder), &folder.name, &folder.image_count.to_string(), selected).clicked() && !selected {
                browse_folder(app, page, Some(folder.id.clone()));
            }
        }
        ui.add_space(t.space.stack);
        if !cloud.folders_loaded && app.session.busy(&TaskKind::Cloud) {
            widgets::faint(ui, "Loading folders…");
        } else if cloud.folders_loaded && cloud.folders.is_empty() {
            widgets::faint(ui, "No folders yet. Folders keep the gallery tidy; pictures can be moved between them.");
        }
    });
}

fn cloud_toolbar(app: &mut App, page: &mut LibraryPage, ui: &mut Ui, t: &Tokens) {
    let cloud = app.session.cloud();
    let title = match (&page.cloud.folder, page.cloud.videos) {
        (_, true) => "Videos".to_owned(),
        (None, false) => OUTSIDE_FOLDERS.to_owned(),
        (Some(id), false) => cloud.folders.iter().find(|folder| &folder.id == id).map_or_else(|| "Folder".to_owned(), |folder| folder.name.clone()),
    };
    let videos = page.cloud.videos;
    let order: Vec<RemoteId> = if videos {
        cloud.videos.iter().map(|video| video.id.clone()).collect()
    } else {
        cloud.images.iter().map(|image| image.id.clone()).collect()
    };
    // Deleted or moved items leave the listing: they are not selected any more either.
    page.cloud.selected.retain(|id| order.contains(id));
    let folders: Vec<(RemoteId, String)> = cloud.folders.iter().map(|folder| (folder.id.clone(), folder.name.clone())).collect();
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(title).family(theme::semibold()).size(t.font.title));
        if page.cloud.folder.is_none() && !videos {
            widgets::info(ui, OUTSIDE_FOLDERS_HINT);
        }
        ui.add_space(t.space.item);
        let selected = page.cloud.selected.clone();
        if !selected.is_empty() {
            widgets::faint(ui, format!("{} selected", selected.len()));
        }
        let import =
            ui.add_enabled(!selected.is_empty(), |ui: &mut Ui| widgets::icon_text_button(ui, Icon::Download, "Import to library", Variant::Primary));
        let import = if selected.is_empty() {
            import.on_disabled_hover_text("Select pictures first: click, Ctrl+click or Shift+click.")
        } else {
            import.on_hover_text("Downloads the selected pictures into the library on this computer. Pictures already there are skipped.")
        };
        if import.clicked()
            && let Some(task) = app.run_task(c::CLOUD_IMPORT, json!({"ids": selected}))
        {
            app.toast(NoticeKind::Info, "Importing", format!("{} picture(s) go into the library.", selected.len()));
            page.pending.push(Pending { task, what: PendingKind::CloudImport });
        }
        let delete = ui.add_enabled(!selected.is_empty(), |ui: &mut Ui| widgets::icon_text_button(ui, Icon::Trash, "Delete…", Variant::Secondary));
        let delete = if selected.is_empty() {
            delete.on_disabled_hover_text("Select pictures first.")
        } else {
            delete.on_hover_text("Deletes the selected items from your Supermachine gallery (asks first).")
        };
        if delete.clicked() {
            app.dialog = Some(Dialog::ConfirmCloudDelete { ids: selected.clone(), videos });
        }
        if videos {
            // Videos have no folders.
            if selected.is_empty() {
                if !order.is_empty() && widgets::button(ui, "Select all", Variant::Ghost).clicked() {
                    page.cloud.selected = order.clone();
                }
            } else if widgets::button(ui, "Clear selection", Variant::Ghost).clicked() {
                page.cloud.selected.clear();
            }
            return;
        }
        let move_button =
            ui.add_enabled(!selected.is_empty(), |ui: &mut Ui| widgets::icon_text_button(ui, Icon::Folder, "Move to folder…", Variant::Secondary));
        let move_button = if selected.is_empty() { move_button.on_disabled_hover_text("Select pictures first.") } else { move_button };
        let mut target: Option<Option<RemoteId>> = None;
        egui::Popup::menu(&move_button).show(|ui| {
            ui.set_min_width(FOLDER_COLUMN);
            if ui.button("Outside folders").clicked() {
                target = Some(None);
                ui.close();
            }
            for (id, name) in &folders {
                if page.cloud.folder.as_ref() != Some(id) && ui.button(name).clicked() {
                    target = Some(Some(id.clone()));
                    ui.close();
                }
            }
        });
        if let Some(folder) = target
            && let Some(task) = app.run_task(c::CLOUD_MOVE, json!({"remoteIds": selected, "folderId": folder}))
        {
            page.pending.push(Pending { task, what: PendingKind::CloudMove { folder: page.cloud.folder.clone() } });
            page.cloud.selected.clear();
        }
        if selected.is_empty() {
            if !order.is_empty() && widgets::button(ui, "Select all", Variant::Ghost).clicked() {
                page.cloud.selected = order.clone();
            }
        } else if widgets::button(ui, "Clear selection", Variant::Ghost).clicked() {
            page.cloud.selected.clear();
        }
    });
}

fn cloud_error(app: &mut App, page: &LibraryPage, ui: &mut Ui, t: &Tokens, error: &str) {
    Frame::NONE
        .fill(t.status.bad.bg)
        .stroke(Stroke::new(1.0, t.status.bad.border))
        .inner_margin(Margin::symmetric(t.space.item as i8, t.space.inline as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icons::show(ui, Icon::Warning, t.size.icon_sm, t.status.bad.fg);
                ui.label(RichText::new(format!("The cloud gallery could not be reached: {error}")).size(t.font.label).color(t.status.bad.fg));
                if widgets::button(ui, "Try again", Variant::Secondary).clicked() {
                    refresh_cloud(app, page);
                }
            });
        });
}

/// Which listed cloud pictures (or videos) are already in the library, asked again only when the
/// listing or the library changes.
fn in_library(app: &App, page: &mut LibraryPage) -> HashSet<RemoteId> {
    let revision = app.session.library_revision();
    let cloud = app.session.cloud();
    let listed: Vec<RemoteId> = if page.cloud.videos {
        cloud.videos.iter().map(|video| video.id.clone()).collect()
    } else {
        cloud.images.iter().map(|image| image.id.clone()).collect()
    };
    if let Some((seen, ids, set)) = &page.cloud.in_library
        && *seen == revision
        && *ids == listed
    {
        return set.clone();
    }
    let library = app.session.library();
    let set: HashSet<RemoteId> = listed.iter().filter(|id| library.by_remote_id(id).ok().flatten().is_some()).cloned().collect();
    page.cloud.in_library = Some((revision, listed, set.clone()));
    set
}

fn cloud_grid(app: &mut App, page: &mut LibraryPage, ui: &mut Ui, t: &Tokens) {
    if page.cloud.videos {
        video_grid(app, page, ui, t);
        return;
    }
    let busy = app.session.busy(&TaskKind::Cloud);
    let cloud = app.session.cloud().clone();
    let current = cloud.page > 0 && cloud.folder == page.cloud.folder;
    if !current {
        if busy {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.3);
                widgets::muted(ui, "Loading the gallery…");
                widgets::progress(ui, None, LOADING_BAR);
            });
        } else if cloud.error.is_none() && widgets::empty_state(ui, Icon::Cloud, "Not loaded", "This listing has not been loaded yet.", Some("Load"))
        {
            refresh_cloud(app, page);
        }
        return;
    }
    if cloud.images.is_empty() {
        let body = if page.cloud.folder.is_some() {
            "This folder is empty. Select pictures in another folder and move them here."
        } else {
            "Pictures you generate with Supermachine appear here (the 10 newest outside folders)."
        };
        if widgets::empty_state(ui, Icon::Cloud, "No pictures here", body, Some("Refresh")) {
            refresh_cloud(app, page);
        }
        return;
    }
    let known = in_library(app, page);
    let width = ui.available_width();
    let wish = app.ui.thumb_size.clamp(THUMB_MIN, THUMB_MAX);
    let columns = ((width + GAP) / (wish + GAP)).floor().max(1.0) as usize;
    let side = ((width - GAP * (columns as f32 - 1.0)) / columns as f32).floor().max(1.0);
    let rows = cloud.images.len().div_ceil(columns) + usize::from(cloud.has_next);
    let order: Vec<RemoteId> = cloud.images.iter().map(|image| image.id.clone()).collect();
    let mut wants_more = false;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = GAP;
        egui::ScrollArea::vertical().id_salt("cloud-grid").auto_shrink([false, false]).show_rows(ui, side, rows, |ui, range| {
            for row in range {
                let start = row * columns;
                if start >= cloud.images.len() {
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), side), Layout::top_down(Align::Center), |ui| {
                        ui.add_space(t.space.section);
                        widgets::faint(ui, count_line(cloud.images.len() as u64, cloud.total, "image"));
                        if ui.add_enabled(!busy, |ui: &mut Ui| widgets::button(ui, "Load more", Variant::Secondary)).clicked() {
                            wants_more = true;
                        }
                    });
                    continue;
                }
                let end = (start + columns).min(cloud.images.len());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for image in &cloud.images[start..end] {
                        let selected = page.cloud.selected.contains(&image.id);
                        let response = remote_tile(app, ui, t, image, side, selected, known.contains(&image.id));
                        if response.clicked() {
                            cloud_click(page, ui, &image.id, &order);
                        }
                    }
                });
            }
        });
    });
    if wants_more {
        app.run(c::CLOUD_IMAGES, json!({"folderId": cloud.folder, "page": cloud.page + 1}));
    }
}

/// The gallery's videos: their stills, newest first, selectable for import and delete.
fn video_grid(app: &mut App, page: &mut LibraryPage, ui: &mut Ui, t: &Tokens) {
    let busy = app.session.busy(&TaskKind::Cloud);
    let cloud = app.session.cloud().clone();
    if cloud.videos_page == 0 {
        if busy {
            ui.vertical_centered(|ui| {
                ui.add_space(ui.available_height() * 0.3);
                widgets::muted(ui, "Loading the videos…");
                widgets::progress(ui, None, LOADING_BAR);
            });
        } else if cloud.error.is_none()
            && widgets::empty_state(ui, Icon::Video, "Not loaded", "The video list has not been loaded yet.", Some("Load"))
        {
            browse_videos(app, page);
        }
        return;
    }
    if cloud.videos.is_empty() {
        if widgets::empty_state(ui, Icon::Video, "No videos yet", "Videos you make with a video model appear here.", Some("Refresh")) {
            browse_videos(app, page);
        }
        return;
    }
    let known = in_library(app, page);
    let width = ui.available_width();
    let wish = app.ui.thumb_size.clamp(THUMB_MIN, THUMB_MAX);
    let columns = ((width + GAP) / (wish + GAP)).floor().max(1.0) as usize;
    let side = ((width - GAP * (columns as f32 - 1.0)) / columns as f32).floor().max(1.0);
    let rows = cloud.videos.len().div_ceil(columns) + usize::from(cloud.videos_has_next);
    let order: Vec<RemoteId> = cloud.videos.iter().map(|video| video.id.clone()).collect();
    let mut wants_more = false;
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = GAP;
        egui::ScrollArea::vertical().id_salt("cloud-videos").auto_shrink([false, false]).show_rows(ui, side, rows, |ui, range| {
            for row in range {
                let start = row * columns;
                if start >= cloud.videos.len() {
                    ui.allocate_ui_with_layout(vec2(ui.available_width(), side), Layout::top_down(Align::Center), |ui| {
                        ui.add_space(t.space.section);
                        widgets::faint(ui, count_line(cloud.videos.len() as u64, cloud.videos_total, "video"));
                        if ui.add_enabled(!busy, |ui: &mut Ui| widgets::button(ui, "Load more", Variant::Secondary)).clicked() {
                            wants_more = true;
                        }
                    });
                    continue;
                }
                let end = (start + columns).min(cloud.videos.len());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = GAP;
                    for video in &cloud.videos[start..end] {
                        let selected = page.cloud.selected.contains(&video.id);
                        let response = video_tile(app, ui, t, video, side, selected, known.contains(&video.id));
                        if response.clicked() {
                            cloud_click(page, ui, &video.id, &order);
                        }
                    }
                });
            }
        });
    });
    if wants_more {
        app.run(c::CLOUD_VIDEOS, json!({"page": cloud.videos_page + 1}));
    }
}

/// A cloud video: its still with a play mark, status, the "in library" mark and selection.
fn video_tile(app: &mut App, ui: &mut Ui, t: &Tokens, video: &RemoteVideo, side: f32, selected: bool, in_library: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::ZERO, t.surface.sunken);
    match video.thumbnail.as_deref().and_then(|url| app.images.web(url)) {
        Some(texture) => {
            let [w, h] = texture.size().map(|v| v as f32);
            painter.image(texture.id(), rect, super::cover_uv(w, h), NO_TINT);
        }
        None => icons::paint(ui, rect, Icon::Video, 24.0, t.text.faint),
    }
    let mark = Rect::from_min_size(rect.left_top() + vec2(TILE_BADGE_INSET, TILE_BADGE_INSET), vec2(TILE_BADGE, TILE_BADGE));
    painter.rect_filled(mark, CornerRadius::same(t.radius.control), t.surface.scrim);
    let status = match video.status {
        RemoteStatus::Completed => Icon::Play,
        RemoteStatus::Generating => Icon::Create,
        RemoteStatus::Failed | RemoteStatus::Unknown => Icon::Warning,
    };
    icons::paint(ui, mark, status, t.size.icon_sm, t.text.on_accent);
    if in_library {
        let badge = Rect::from_min_size(rect.left_bottom() + vec2(TILE_BADGE_INSET, -TILE_BADGE_INSET - TILE_BADGE), vec2(TILE_BADGE, TILE_BADGE));
        painter.rect_filled(badge, CornerRadius::same(t.radius.control), t.surface.scrim);
        icons::paint(ui, badge, Icon::Check, t.size.icon_sm, t.status.good.fg);
    }
    if selected || response.hovered() {
        let color = if selected { t.accent.solid } else { t.line.dashed };
        painter.rect_stroke(rect.shrink(1.0), CornerRadius::ZERO, Stroke::new(if selected { 2.0 } else { 1.0 }, color), egui::StrokeKind::Inside);
    }
    let prompt = video.prompt.trim();
    let short: String = prompt.chars().take(60).collect();
    let name = if short.is_empty() { format!("Cloud video {}", video.id) } else { format!("Video: {short} ({})", video.id) };
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, &name));
    let mut hover = format!("{}\n{}", if prompt.is_empty() { "No prompt" } else { prompt }, video.model);
    if in_library {
        hover.push_str("\nAlready in your library");
    }
    match video.status {
        RemoteStatus::Generating => hover.push_str("\nStill being made"),
        RemoteStatus::Failed | RemoteStatus::Unknown => hover.push_str(&format!("\nFailed: {}", video.error.as_deref().unwrap_or("unknown reason"))),
        RemoteStatus::Completed => hover.push_str("\nImport it to play it from the library"),
    }
    response.on_hover_text(hover)
}

/// Click, Ctrl+click (toggle) and Shift+click (range) on a cloud picture.
fn cloud_click(page: &mut LibraryPage, ui: &Ui, id: &RemoteId, order: &[RemoteId]) {
    let (ctrl, shift) = ui.input(|input| (input.modifiers.command, input.modifiers.shift));
    let selected = &mut page.cloud.selected;
    if ctrl {
        if let Some(position) = selected.iter().position(|chosen| chosen == id) {
            selected.remove(position);
        } else {
            selected.push(id.clone());
        }
    } else if shift
        && let Some(anchor) = &page.cloud.anchor
        && let (Some(from), Some(to)) = (order.iter().position(|x| x == anchor), order.iter().position(|x| x == id))
    {
        *selected = order[from.min(to)..=from.max(to)].to_vec();
        return;
    } else {
        *selected = vec![id.clone()];
    }
    page.cloud.anchor = Some(id.clone());
}

/// A cloud picture: thumbnail, status, the "already in library" mark and the selection ring.
fn remote_tile(app: &mut App, ui: &mut Ui, t: &Tokens, image: &RemoteImage, side: f32, selected: bool, in_library: bool) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::ZERO, t.surface.sunken);
    match image.status {
        RemoteStatus::Completed => match image.url.as_deref().and_then(|url| app.images.web(url)) {
            Some(texture) => {
                let [w, h] = texture.size().map(|v| v as f32);
                painter.image(texture.id(), rect, super::cover_uv(w, h), NO_TINT);
            }
            None => icons::paint(ui, rect, Icon::Cloud, 24.0, t.text.faint),
        },
        RemoteStatus::Generating => icons::paint(ui, rect, Icon::Create, 24.0, t.text.faint),
        RemoteStatus::Failed | RemoteStatus::Unknown => icons::paint(ui, rect, Icon::Warning, 24.0, t.status.bad.fg),
    }
    if in_library {
        let badge = Rect::from_min_size(rect.left_bottom() + vec2(TILE_BADGE_INSET, -TILE_BADGE_INSET - TILE_BADGE), vec2(TILE_BADGE, TILE_BADGE));
        painter.rect_filled(badge, CornerRadius::same(t.radius.control), t.surface.scrim);
        icons::paint(ui, badge, Icon::Check, t.size.icon_sm, t.status.good.fg);
    }
    if selected || response.hovered() {
        let color = if selected { t.accent.solid } else { t.line.dashed };
        painter.rect_stroke(rect.shrink(1.0), CornerRadius::ZERO, Stroke::new(if selected { 2.0 } else { 1.0 }, color), egui::StrokeKind::Inside);
    }
    let prompt = image.prompt.trim();
    let short: String = prompt.chars().take(60).collect();
    let name = if short.is_empty() { format!("Cloud picture {}", image.id) } else { format!("{short} ({})", image.id) };
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, &name));
    let mut hover = format!("{}\n{} · {}×{}", if prompt.is_empty() { "No prompt" } else { prompt }, image.model, image.width, image.height);
    if in_library {
        hover.push_str("\nAlready in your library");
    }
    match image.status {
        RemoteStatus::Generating => hover.push_str("\nStill being made"),
        RemoteStatus::Failed | RemoteStatus::Unknown => hover.push_str(&format!("\nFailed: {}", image.error.as_deref().unwrap_or("unknown reason"))),
        RemoteStatus::Completed => {}
    }
    response.on_hover_text(hover)
}

/// Asks before deleting a cloud folder.
fn delete_folder_dialog(app: &mut App, page: &mut LibraryPage, ctx: &egui::Context, t: &Tokens) {
    let Some((id, name, mut delete_images)) = page.cloud.delete_folder.take() else { return };
    if app.dialog.is_some() {
        page.cloud.delete_folder = Some((id, name, delete_images));
        return;
    }
    let frame = Frame::new()
        .fill(t.surface.raised)
        .stroke(Stroke::new(1.0, t.line.divider))
        .corner_radius(CornerRadius::same(t.radius.window))
        .shadow(ctx.global_style().visuals.window_shadow)
        .inner_margin(Margin::same(t.space.pad_dialog as i8));
    let (mut confirm, mut cancel) = (false, false);
    let modal = egui::Modal::new(egui::Id::unique("cloud-delete-folder")).frame(frame).backdrop_color(t.surface.scrim).show(ctx, |ui| {
        ui.set_width(t.size.dialog_width);
        ui.label(RichText::new(format!("Delete the folder \"{name}\"?")).family(theme::semibold()).size(t.font.heading));
        ui.add_space(t.space.item);
        widgets::muted(ui, "The folder is removed from your Supermachine gallery. Its pictures stay in the gallery, outside any folder, unless you delete them too. Your library on this computer is not touched.");
        ui.add_space(t.space.item);
        widgets::toggle(ui, &mut delete_images, "Also delete its pictures from the gallery");
        ui.add_space(t.space.section);
        ui.allocate_ui_with_layout(vec2(ui.available_width(), t.size.control_md), Layout::right_to_left(Align::Center), |ui| {
            confirm = widgets::button_full(ui, None, "Delete folder", Variant::Danger, t.size.dialog_button).clicked();
            cancel = widgets::button_full(ui, None, "Cancel", Variant::Ghost, t.size.dialog_button).clicked();
        });
    });
    if confirm {
        app.run(c::CLOUD_DELETE_FOLDER, json!({"id": id, "deleteImages": delete_images}));
        if page.cloud.folder.as_ref() == Some(&id) {
            browse_folder(app, page, None);
        }
    } else if !cancel && !modal.should_close() {
        page.cloud.delete_folder = Some((id, name, delete_images));
    }
}

// --- Background work -------------------------------------------------------------------------------

/// Tells the user when an export, import or move started here has finished.
fn report_finished(app: &mut App, page: &mut LibraryPage) {
    let mut waiting = Vec::new();
    for pending in std::mem::take(&mut page.pending) {
        let outcome = app.session.task(pending.task).map(|task| task.outcome.clone());
        match outcome {
            Some(None) => waiting.push(pending),
            Some(Some(Ok(answer))) => finished(app, page, pending.what, &answer),
            // Failures are reported by the engine (a toast, or the cloud error strip).
            Some(Some(Err(_))) | None => {}
        }
    }
    page.pending.extend(waiting);
}

fn finished(app: &mut App, page: &mut LibraryPage, what: PendingKind, answer: &Value) {
    match what {
        PendingKind::Saved(path) => app.toast(NoticeKind::Success, "Saved", path.display().to_string()),
        PendingKind::CloudImport => {
            let imported = answer["imported"].as_array().map_or(0, Vec::len);
            let skipped = answer["skipped"].as_u64().unwrap_or(0);
            let errors: Vec<String> =
                answer["errors"].as_array().map(|errors| errors.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
            let mut body = format!("{imported} picture(s) are now in the library.");
            if skipped > 0 {
                body.push_str(&format!(" {skipped} were there already."));
            }
            if errors.is_empty() {
                app.toast(NoticeKind::Success, "Imported", body);
            } else {
                body.push_str(&format!(" {} failed: {}", errors.len(), errors.join("; ")));
                app.toast(NoticeKind::Error, "Imported with problems", body);
            }
        }
        PendingKind::CloudMove { folder } => {
            let moved = answer["moved"].as_u64().unwrap_or(0);
            app.toast(NoticeKind::Success, "Moved", format!("{moved} picture(s)"));
            // The folders' counts came with the answer; the listing shown changed.
            if !page.cloud.videos && page.cloud.folder == folder {
                app.run(c::CLOUD_IMAGES, json!({"folderId": folder, "page": 1}));
            }
        }
    }
}
