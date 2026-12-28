//! One image picker for every input image (docs/ux-overhaul.md, "Tools"): a dialog with tabs for
//! recent pictures, the library (search), the Supermachine cloud (the current listing, its
//! folders, "Load more") and this computer (the file dialog, a path, drop and paste).
//!
//! It hands back an image reference the tools and the Create form accept ([`ImageRef`]): a
//! library id, a cloud picture's URL or a file path. Where it goes is the picker's [`Target`]:
//! one of the Tools page's slots, or a Create form image slot (`draft.setImage`).
//!
//! - Click picks a tile, double-click or Enter uses it, arrows move between tiles, Esc closes.
//! - A file dropped on the window or an image pasted (Ctrl+V) while it is open is used at once
//!   (the app routes drops and pastes here first: [`take_drop`], [`take_paste`]).
//! - The dialog is drawn before the page, so the keys it uses never reach the page's grid.

use egui::{
    Align, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Key as EguiKey, Layout, Margin, Rect, Response, RichText, Sense, Stroke, Ui,
    Vec2, pos2, vec2,
};
use serde_json::{Value, json};
use superimage_core::library::MediaKind;
use superimage_core::{ImageId, ImageRef, LibraryImage, LibraryQuery, RemoteId};
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskKind};

use super::Item;
use crate::app::App;
use crate::fx::foundations::ease_standard;
use crate::fx::tiles::{TileLook, skeleton_phase};
use crate::fx::typography::{TypeScale, layout};
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// Largest the dialog gets (it shrinks with the window).
const MAX_SIZE: Vec2 = vec2(1040.0, 740.0);
/// Room kept between the dialog and the window's edges.
const EDGE: f32 = 24.0;
/// Side a tile aims for; the columns stretch it to fill the row.
const TILE: f32 = 132.0;
/// Gap between tiles.
const GAP: f32 = 10.0;
/// Pictures on the Recent tab.
const RECENT: u32 = 60;
/// Pictures the Library tab shows at first and adds per "Show more".
const PAGE: u32 = 120;
/// Width of the cloud folder column.
const FOLDERS: f32 = 200.0;
/// Width of the search field.
const SEARCH: f32 = 260.0;
/// Height of the drop zone on the "This computer" tab.
const DROP_ZONE: f32 = 220.0;
/// Width of the path field on the "This computer" tab.
const PATH_FIELD: f32 = 420.0;
/// Side of the chosen picture's preview in the footer.
const CHOSEN: f32 = 36.0;
/// Gap between a tab's icon and its label.
const ICON_GAP: f32 = 7.0;
/// Width of the line under the open tab.
const TAB_LINE: f32 = 2.0;
/// Width of the keyboard focus ring.
const FOCUS: f32 = 2.0;
/// Smallest the dialog gets on a tiny window.
const MIN_SIZE: f32 = 240.0;
/// Width of the loading bar of the cloud tab.
const LOADING_BAR: f32 = 240.0;
/// Side of the icon in the drop zone, and how far it sits above the zone's centre.
const DROP_ICON: f32 = 24.0;
const DROP_ICON_RISE: f32 = 28.0;
/// How far the drop zone's title and hint sit below its centre.
const DROP_TITLE_DROP: f32 = 4.0;
const DROP_HINT_DROP: f32 = 26.0;
/// Room a tile's caption keeps from the tile's sides.
const CAPTION_INSET: f32 = 20.0;

/// Library pictures the picker offers: every kind but videos.
const PICTURE_KINDS: [MediaKind; 7] = [
    MediaKind::Generated,
    MediaKind::Upscaled,
    MediaKind::BackgroundRemoved,
    MediaKind::FaceSwapped,
    MediaKind::Edited,
    MediaKind::Reimagined,
    MediaKind::Imported,
];

/// Where the picked image goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// The Tools page's input (`face`: the face of a face swap).
    Tools { face: bool },
    /// A Create form image slot (`img2img`, `controlnet` or a premium model's field); `append`
    /// adds to a field that takes several pictures.
    Draft { slot: String, append: bool },
}

/// The picker's tabs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    Recent,
    Library,
    Cloud,
    Computer,
}

impl Tab {
    const ALL: [Tab; 4] = [Tab::Recent, Tab::Library, Tab::Cloud, Tab::Computer];

    fn label(self) -> &'static str {
        match self {
            Tab::Recent => "Recent",
            Tab::Library => "Library",
            Tab::Cloud => "Supermachine cloud",
            Tab::Computer => "This computer",
        }
    }

    /// Distinct from the rail's page buttons for screen readers.
    fn spoken(self) -> &'static str {
        match self {
            Tab::Recent => "Recent pictures",
            Tab::Library => "Search the library",
            Tab::Cloud => "Pictures in the Supermachine cloud",
            Tab::Computer => "A picture on this computer",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Tab::Recent => Icon::Create,
            Tab::Library => Icon::Library,
            Tab::Cloud => Icon::Cloud,
            Tab::Computer => Icon::Folder,
        }
    }
}

/// The picture picked so far, shown in the footer.
#[derive(Clone, Debug, PartialEq)]
struct Chosen {
    image: ImageRef,
    item: Option<Item>,
    name: String,
}

/// An open picker.
pub struct Picker {
    pub target: Target,
    /// What it is for, in the title ("the reference image").
    purpose: String,
    tab: Tab,
    search: String,
    limit: u32,
    /// Library results: (search, limit, library revision) and what they found (pictures, total).
    found: Option<(String, u32, u64, Vec<LibraryImage>, u64)>,
    recent: Option<(u64, Vec<LibraryImage>)>,
    chosen: Option<Chosen>,
    typed: String,
    cloud_started: bool,
}

impl Picker {
    pub fn new(target: Target, purpose: &str) -> Self {
        Self {
            target,
            purpose: purpose.to_owned(),
            tab: Tab::Recent,
            search: String::new(),
            limit: PAGE,
            found: None,
            recent: None,
            chosen: None,
            typed: String::new(),
            cloud_started: false,
        }
    }

    /// Opens on another tab (tests, snapshots).
    pub fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
    }

    /// Picks `image` as a click would (tests, snapshots); `name` is shown in the footer.
    pub fn choose(&mut self, image: ImageRef, name: &str) {
        self.chosen = Some(Chosen { image, item: None, name: name.to_owned() });
    }

    pub fn tab(&self) -> Tab {
        self.tab
    }
}

/// Opens the picker for `target`; `purpose` names what the image is for ("the reference image").
pub fn open(app: &mut App, target: Target, purpose: &str) {
    let mut picker = Picker::new(target, purpose);
    // Nothing made yet: start where pictures are.
    if app
        .session
        .library()
        .search(&LibraryQuery { limit: 1, kinds: PICTURE_KINDS.to_vec(), ..LibraryQuery::default() })
        .is_ok_and(|found| found.total == 0)
    {
        picker.tab = Tab::Computer;
    }
    app.picker = Some(picker);
}

/// The value a command takes for `image`: a library id number, a URL or a path.
pub fn param(image: &ImageRef) -> Value {
    match image {
        ImageRef::Library(id) => json!(id.0),
        ImageRef::File(path) => json!(path),
        ImageRef::Url(url) => json!(url),
    }
}

/// Hands `image` to the picker's target and closes it.
fn deliver(app: &mut App, image: ImageRef) {
    let Some(picker) = app.picker.take() else { return };
    match picker.target {
        Target::Tools { face } => app.tools.picked(face, image),
        Target::Draft { slot, append } => {
            app.run(c::DRAFT_SET_IMAGE, json!({"slot": slot, "image": param(&image), "append": append}));
        }
    }
}

/// A file dropped on the window while the picker is open: it is the pick. Returns whether the
/// picker took it.
pub fn take_drop(app: &mut App, paths: &[std::path::PathBuf]) -> bool {
    let Some(first) = paths.first() else { return false };
    if app.picker.is_none() {
        return false;
    }
    deliver(app, ImageRef::File(first.to_string_lossy().into_owned()));
    true
}

/// An image pasted (PNG bytes) while the picker is open: stored as a file, then picked.
pub fn take_paste(app: &mut App, png: &[u8]) -> bool {
    if app.picker.is_none() {
        return false;
    }
    let path = app.session.services().data_dir.join("pasted").join(format!("pasted-{}.png", superimage_core::now_millis()));
    match superimage_platform::write_atomic(&path, png) {
        Ok(()) => deliver(app, ImageRef::File(path.to_string_lossy().into_owned())),
        Err(error) => app.toast(NoticeKind::Error, "Couldn't paste the image", error.to_string()),
    }
    true
}

/// Draws the open picker. Call once per frame before the page, so its keys stay its own.
pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(mut picker) = app.picker.take() else { return };
    let t = Tokens::get(ctx);
    // The work area: below the title bar (its text and window buttons stay clear) and above the
    // status bar. The dialog is centred in it and keeps `EDGE` from its sides.
    let screen = ctx.content_rect();
    let work = Rect::from_min_max(pos2(screen.left(), screen.top() + t.size.bar_title), pos2(screen.right(), screen.bottom() - t.size.bar_status));
    let size = vec2((work.width() - 2.0 * EDGE).min(MAX_SIZE.x), (work.height() - 2.0 * EDGE).min(MAX_SIZE.y)).max(Vec2::splat(MIN_SIZE));
    let frame = Frame::new()
        .fill(t.surface.raised)
        .stroke(t.hairline())
        .corner_radius(CornerRadius::same(t.radius.window))
        .shadow(ctx.global_style().visuals.window_shadow)
        .inner_margin(Margin::same(t.space.pad_dialog as i8));
    let inner = size - Vec2::splat(2.0 * t.space.pad_dialog);
    let mut outcome = Outcome::Open;
    let id = egui::Id::unique("image-picker");
    let area = egui::Modal::default_area(id).anchor(Align2::CENTER_CENTER, work.center() - screen.center());
    let modal = egui::Modal::new(id).area(area).frame(frame).backdrop_color(t.surface.scrim).show(ctx, |ui| {
        ui.set_min_size(inner);
        ui.set_max_size(inner);
        outcome = body(app, &mut picker, ui, &t, inner);
    });
    if outcome == Outcome::Open && modal.should_close() {
        outcome = Outcome::Close;
    }
    // Enter uses the picked picture unless a button has the keyboard (it is pressed instead).
    let typing = ctx.egui_wants_keyboard_input() || ctx.memory(|memory| memory.focused().is_some());
    if outcome == Outcome::Open && !typing && ctx.input(|input| input.key_pressed(EguiKey::Enter)) {
        outcome = picker.chosen.as_ref().map_or(Outcome::Open, |chosen| Outcome::Use(chosen.image.clone()));
    }
    // The keys the picker handles never reach the page underneath (its grid would act on them).
    if !ctx.egui_wants_keyboard_input() {
        ctx.input_mut(|input| {
            for key in
                [EguiKey::ArrowLeft, EguiKey::ArrowRight, EguiKey::ArrowUp, EguiKey::ArrowDown, EguiKey::Enter, EguiKey::Space, EguiKey::Delete]
            {
                let _ = input.consume_key(egui::Modifiers::NONE, key);
            }
            let _ = input.consume_key(egui::Modifiers::COMMAND, EguiKey::A);
            for digit in [EguiKey::Num0, EguiKey::Num1, EguiKey::Num2, EguiKey::Num3, EguiKey::Num4, EguiKey::Num5] {
                let _ = input.consume_key(egui::Modifiers::NONE, digit);
            }
            input.events.retain(|event| !matches!(event, egui::Event::Copy));
        });
    }
    match outcome {
        Outcome::Open => app.picker = Some(picker),
        Outcome::Close => {}
        Outcome::Use(image) => {
            app.picker = Some(picker);
            deliver(app, image);
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Outcome {
    Open,
    Close,
    Use(ImageRef),
}

fn body(app: &mut App, picker: &mut Picker, ui: &mut Ui, t: &Tokens, size: Vec2) -> Outcome {
    let mut outcome = Outcome::Open;
    // Title row: what it is for, and a close button.
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("Choose {}", picker.purpose)).family(theme::semibold()).size(t.font.title).color(t.text.normal));
        widgets::info(
            ui,
            "Pick a picture from what you made lately, the library, your Supermachine cloud gallery or this computer. You can also drop a file on the window or paste a picture (Ctrl+V) while this is open.",
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::icon_button(ui, Icon::Close, "Close the image picker", t.size.control_md, false).clicked() {
                outcome = Outcome::Close;
            }
        });
    });
    ui.add_space(t.space.stack);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = t.space.tight;
        for tab in Tab::ALL {
            if tab_button(ui, t, tab, picker.tab == tab).clicked() {
                picker.tab = tab;
            }
        }
    });
    let rect = ui.cursor();
    ui.painter().hline(rect.x_range(), rect.top() - 0.5, t.hairline());
    ui.add_space(t.space.item);
    // The tab's content fills what the footer leaves.
    let footer = t.size.control_md + 2.0 * t.space.item + 1.0;
    let height = (size.y - (ui.cursor().top() - ui.min_rect().top()) - footer).max(t.size.control_md * 3.0);
    let content = ui.allocate_ui_with_layout(vec2(size.x, height), Layout::top_down(Align::Min), |ui| {
        ui.set_min_size(vec2(size.x, height));
        match picker.tab {
            Tab::Recent => recent_tab(app, picker, ui, t),
            Tab::Library => library_tab(app, picker, ui, t),
            Tab::Cloud => cloud_tab(app, picker, ui, t),
            Tab::Computer => computer_tab(app, picker, ui, t),
        }
    });
    if let Some(used) = content.inner {
        outcome = Outcome::Use(used);
    }
    let rect = ui.cursor();
    ui.painter().hline(rect.x_range(), rect.top() + t.space.item / 2.0, t.hairline());
    ui.add_space(t.space.item);
    if let Some(used) = footer_row(app, picker, ui, t, &mut outcome) {
        outcome = Outcome::Use(used);
    }
    outcome
}

/// A tab: icon and label, a quiet fill and an accent line when open.
fn tab_button(ui: &mut Ui, t: &Tokens, tab: Tab, selected: bool) -> Response {
    let font = FontId::new(t.font.label, theme::semibold());
    let galley = ui.painter().layout_no_wrap(tab.label().to_owned(), font, t.text.normal);
    let width = 2.0 * t.space.pad_control + t.size.icon_sm + ICON_GAP + galley.size().x;
    let (rect, response) = ui.allocate_exact_size(vec2(width, t.size.control_md), Sense::click());
    let hover = ui.ctx().animate_bool_with_time_and_easing(response.id.with("hover"), response.hovered(), t.fx.motion.hover_in, ease_standard);
    let radius = CornerRadius::same(t.radius.control);
    let fill = if selected { t.state.selected } else { crate::fx::foundations::fade(t.state.hover, hover) };
    ui.painter().rect_filled(rect, radius, fill);
    let ink = if selected || response.hovered() { t.text.normal } else { t.text.muted };
    let icon = Rect::from_center_size(pos2(rect.left() + t.space.pad_control + t.size.icon_sm / 2.0, rect.center().y), Vec2::splat(t.size.icon_sm));
    icons::paint(ui, icon, tab.icon(), t.size.icon_sm, ink);
    ui.painter().galley_with_override_text_color(pos2(icon.right() + ICON_GAP, rect.center().y - galley.size().y / 2.0), galley, ink);
    if selected {
        let line =
            Rect::from_min_max(pos2(rect.left() + t.space.inline, rect.bottom() - TAB_LINE), pos2(rect.right() - t.space.inline, rect.bottom()));
        ui.painter().rect_filled(line, CornerRadius::same(1), t.accent.solid);
    }
    if response.has_focus() {
        ui.painter().rect_stroke(rect, radius, Stroke::new(FOCUS, t.line.focus), egui::StrokeKind::Inside);
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, tab.spoken()));
    response
}

/// The chosen picture, the hint and the two buttons.
fn footer_row(app: &mut App, picker: &mut Picker, ui: &mut Ui, t: &Tokens, outcome: &mut Outcome) -> Option<ImageRef> {
    let mut used = None;
    ui.horizontal(|ui| {
        ui.set_min_height(t.size.control_md);
        let chosen = picker.chosen.clone();
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let ready = chosen.is_some();
            let response = ui
                .add_enabled_ui(ready, |ui| widgets::button_full(ui, Some(Icon::Check), "Use this image", Variant::Primary, t.size.dialog_button))
                .inner;
            let response = if ready {
                response.on_hover_text("Double-click a picture or press Enter to use it at once.")
            } else {
                response.on_disabled_hover_text("Click a picture first.")
            };
            if response.clicked()
                && let Some(chosen) = &chosen
            {
                used = Some(chosen.image.clone());
            }
            let cancel = widgets::button(ui, "Cancel", Variant::Ghost);
            if widgets::named(cancel, "Cancel choosing an image").clicked() {
                *outcome = Outcome::Close;
            }
            ui.add_space(t.space.item);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| match &chosen {
                Some(chosen) => {
                    let (rect, response) = ui.allocate_exact_size(Vec2::splat(CHOSEN), Sense::hover());
                    ui.painter().rect_filled(rect, CornerRadius::same(t.radius.control), t.surface.sunken);
                    let texture = match (&chosen.item, &chosen.image) {
                        (Some(item), _) => item.thumb(app),
                        (None, ImageRef::Library(id)) => app.images.thumb(*id),
                        _ => None,
                    };
                    match texture {
                        Some(texture) => {
                            let uv = crate::fx::tiles::cover_uv(texture.resolution_vec2(), rect.size());
                            ui.painter().add(crate::fx::tiles::rounded_image(
                                rect,
                                CornerRadius::same(t.radius.control),
                                texture.id(),
                                uv,
                                Color32::WHITE,
                            ));
                        }
                        None => icons::paint(ui, rect, Icon::Library, t.size.icon_sm, t.text.faint),
                    }
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, format!("Chosen: {}", chosen.name)));
                    ui.add_space(t.space.item);
                    let detail = chosen.item.as_ref().map(|item| item.size()).filter(|(w, h)| *w > 0 && *h > 0).map(|(w, h)| format!("  {w} × {h}"));
                    let text = format!("{}{}", chosen.name, detail.unwrap_or_default());
                    widgets::fitted(ui, &text, FontId::new(t.font.body, FontFamily::Proportional), t.text.normal);
                }
                None => {
                    widgets::fitted(
                        ui,
                        "Click a picture to choose it; double-click uses it at once.",
                        FontId::new(t.font.label, FontFamily::Proportional),
                        t.text.faint,
                    );
                }
            });
        });
    });
    used
}

// --- Grids ---------------------------------------------------------------------------------------

/// A grid of pictures that fills the room left; returns the picture to use (double-click).
fn grid(app: &mut App, picker: &mut Picker, ui: &mut Ui, t: &Tokens, id: &str, items: &[Item], more: Option<&str>) -> (Option<ImageRef>, bool) {
    let width = ui.available_width();
    let columns = ((width + GAP) / (TILE + GAP)).floor().max(1.0) as usize;
    let side = ((width - GAP * (columns as f32 - 1.0)) / columns as f32).floor().max(1.0);
    let rows = items.len().div_ceil(columns) + usize::from(more.is_some());
    let mut used = None;
    let mut wants_more = false;
    keyboard(app, picker, ui, items, columns);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing = vec2(GAP, GAP);
        egui::ScrollArea::vertical().id_salt(("picker-grid", id)).auto_shrink([false, false]).show_rows(ui, side, rows, |ui, range| {
            for row in range {
                let start = row * columns;
                if start >= items.len() {
                    if let Some(more) = more {
                        ui.allocate_ui_with_layout(vec2(ui.available_width(), side), Layout::top_down(Align::Center), |ui| {
                            ui.add_space(t.space.section);
                            if widgets::button(ui, more, Variant::Secondary).clicked() {
                                wants_more = true;
                            }
                        });
                    }
                    continue;
                }
                let end = (start + columns).min(items.len());
                ui.horizontal(|ui| {
                    for item in &items[start..end] {
                        let image = reference(item);
                        let selected = image.is_some() && picker.chosen.as_ref().map(|chosen| &chosen.image) == image.as_ref();
                        let response = tile(app, ui, t, item, side, selected);
                        if response.clicked()
                            && let Some(image) = image.clone()
                        {
                            picker.chosen = Some(Chosen { image, item: Some(item.clone()), name: item.name() });
                        }
                        // Double-click, or Enter on a tile that has the keyboard, uses it.
                        let entered = response.has_focus() && ui.input(|input| input.key_pressed(EguiKey::Enter));
                        if response.double_clicked() || entered {
                            used = image;
                        }
                    }
                });
            }
        });
    });
    (used, wants_more)
}

/// The reference a picture is used by (none for a cloud picture still being made).
fn reference(item: &Item) -> Option<ImageRef> {
    match item {
        Item::Local(image) => Some(ImageRef::Library(image.id)),
        Item::Cloud(_) => item.url().map(|url| ImageRef::Url(url.to_owned())),
    }
}

/// One picture: the gallery tile's look (rounded, lifts on hover, the name on a scrim, a ring
/// when chosen), without its selection badge: the picker picks one.
fn tile(app: &mut App, ui: &mut Ui, t: &Tokens, item: &Item, side: f32, selected: bool) -> Response {
    let fx = &t.fx;
    let sense = if item.ready() { Sense::click() } else { Sense::hover() };
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), sense);
    if ui.is_rect_visible(rect) {
        let m = &fx.motion;
        let hover_on = response.hovered() || response.has_focus();
        let hover = ui.ctx().animate_bool_with_time_and_easing(
            response.id.with("hover"),
            hover_on,
            if hover_on { m.hover_in } else { m.hover_out },
            ease_standard,
        );
        app.images.show_thumbs_at(side * ui.ctx().pixels_per_point());
        let texture = item.thumb(app);
        let image = texture.as_ref().map(|texture| (texture.id(), texture.resolution_vec2()));
        let loaded = ui.ctx().animate_bool_with_time(response.id.with("loaded"), image.is_some(), m.crossfade);
        let failed = image.is_none() && item.failed(app);
        let phase = if loaded < 1.0 && item.ready() && !failed { skeleton_phase(ui, fx) } else { 0.0 };
        let caption = (hover > 0.01 || selected).then(|| {
            layout(
                ui.painter(),
                &item.name(),
                TypeScale::COMPACT.caption,
                crate::fx::foundations::fade(fx.ink_on_color, hover.max(f32::from(u8::from(selected)))),
                side - CAPTION_INSET,
            )
        });
        let look = TileLook { hover, selected, check: None, focus: response.has_focus(), loaded, phase, caption_lift: 0.0 };
        // Inside the tile, so the grid's clip keeps the whole ring (see `tile::paint_ringed`).
        crate::gallery::tile::paint_ringed(ui, rect, response.id, image, caption, look);
        if failed {
            icons::paint(ui, rect, Icon::Warning, 24.0, t.text.faint);
        }
        if !item.ready() {
            ui.painter().text(rect.center(), Align2::CENTER_CENTER, "Being made", FontId::new(t.font.caption, theme::medium()), t.text.muted);
        }
    }
    // Apart from the same picture's tile on the page underneath.
    let name = format!("Choose {}", item.spoken());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, &name));
    if item.ready() { response.on_hover_text(item.name()) } else { response.on_hover_text("Still being made: it can be used once it is ready.") }
}

/// Arrows move the chosen picture over `items` (`columns` per row).
fn keyboard(app: &App, picker: &mut Picker, ui: &Ui, items: &[Item], columns: usize) {
    if items.is_empty() || ui.ctx().egui_wants_keyboard_input() || app.dialog.is_some() {
        return;
    }
    let step = ui.input(|input| {
        if input.key_pressed(EguiKey::ArrowLeft) {
            Some(-1)
        } else if input.key_pressed(EguiKey::ArrowRight) {
            Some(1)
        } else if input.key_pressed(EguiKey::ArrowUp) {
            Some(-(columns as isize))
        } else if input.key_pressed(EguiKey::ArrowDown) {
            Some(columns as isize)
        } else {
            None
        }
    });
    let Some(step) = step else { return };
    let current = picker.chosen.as_ref().and_then(|chosen| items.iter().position(|item| reference(item).as_ref() == Some(&chosen.image)));
    let next = match current {
        Some(index) => (index as isize + step).clamp(0, items.len() as isize - 1) as usize,
        None => 0,
    };
    let item = &items[next];
    if let Some(image) = reference(item) {
        picker.chosen = Some(Chosen { image, item: Some(item.clone()), name: item.name() });
    }
}

// --- Tabs ----------------------------------------------------------------------------------------

fn recent_tab(app: &mut App, picker: &mut Picker, ui: &mut Ui, t: &Tokens) -> Option<ImageRef> {
    let revision = app.session.library_revision();
    if picker.recent.as_ref().is_none_or(|(seen, _)| *seen != revision) {
        let query = LibraryQuery { limit: RECENT, kinds: PICTURE_KINDS.to_vec(), ..LibraryQuery::default() };
        let images = app.session.library().search(&query).map(|found| found.images).unwrap_or_default();
        picker.recent = Some((revision, images));
    }
    let items: Vec<Item> = picker.recent.as_ref().map(|(_, images)| images.iter().map(Item::local).collect()).unwrap_or_default();
    if items.is_empty() {
        if widgets::empty_state(
            ui,
            Icon::Create,
            "No pictures yet",
            "What you make on the Create page and with the tools shows up here. Choose a picture on this computer meanwhile.",
            Some("Choose from this computer"),
        ) {
            picker.tab = Tab::Computer;
        }
        return None;
    }
    widgets::faint(ui, "Your newest pictures and tool results, newest first.");
    ui.add_space(t.space.stack);
    grid(app, picker, ui, t, "recent", &items, None).0
}

fn library_tab(app: &mut App, picker: &mut Picker, ui: &mut Ui, t: &Tokens) -> Option<ImageRef> {
    ui.horizontal(|ui| {
        icons::show(ui, Icon::Search, t.size.icon_sm, t.text.faint);
        let response = widgets::text_field(ui, &mut picker.search, "Search prompts, titles, tags and notes", SEARCH);
        if response.changed() {
            picker.limit = PAGE;
        }
        if !picker.search.is_empty() && widgets::icon_button(ui, Icon::Close, "Clear the search", t.size.control_sm, false).clicked() {
            picker.search.clear();
            picker.limit = PAGE;
        }
    });
    ui.add_space(t.space.stack);
    let revision = app.session.library_revision();
    let text = picker.search.trim().to_owned();
    if picker.found.as_ref().is_none_or(|(seen, limit, at, _, _)| *seen != text || *limit != picker.limit || *at != revision) {
        let query = LibraryQuery { text: text.clone(), limit: picker.limit, kinds: PICTURE_KINDS.to_vec(), ..LibraryQuery::default() };
        let (images, total) = app.session.library().search(&query).map(|found| (found.images, found.total)).unwrap_or_default();
        picker.found = Some((text.clone(), picker.limit, revision, images, total));
    }
    let (items, total): (Vec<Item>, u64) =
        picker.found.as_ref().map(|(_, _, _, images, total)| (images.iter().map(Item::local).collect(), *total)).unwrap_or_default();
    if items.is_empty() {
        let body = if text.is_empty() {
            "The library is empty. Make pictures on the Create page or import some."
        } else {
            "Nothing matches. Try other words."
        };
        widgets::empty_state(ui, Icon::Search, "No pictures", body, None);
        return None;
    }
    let more = (total > items.len() as u64).then(|| format!("Show more ({} of {total})", items.len()));
    let (used, wants_more) = grid(app, picker, ui, t, "library", &items, more.as_deref());
    if wants_more {
        picker.limit += PAGE;
    }
    used
}

fn cloud_tab(app: &mut App, picker: &mut Picker, ui: &mut Ui, t: &Tokens) -> Option<ImageRef> {
    if !app.session.has_key() {
        widgets::empty_state(
            ui,
            Icon::Cloud,
            "Connect your Supermachine account",
            "Your cloud gallery appears here once an API key is added (Settings → Accounts).",
            None,
        );
        return None;
    }
    if !picker.cloud_started {
        picker.cloud_started = true;
        let cloud = app.session.cloud();
        let (folders_loaded, listed, folder) = (cloud.folders_loaded, cloud.page > 0, cloud.folder.clone());
        if !folders_loaded {
            app.run(c::CLOUD_FOLDERS, json!({}));
        }
        if !listed {
            app.run(c::CLOUD_IMAGES, json!({"folderId": folder, "page": 1}));
        }
    }
    let cloud = app.session.cloud().clone();
    let busy = app.session.busy(&TaskKind::Cloud);
    let mut used = None;
    ui.horizontal_top(|ui| {
        let height = ui.available_height();
        ui.allocate_ui_with_layout(vec2(FOLDERS, height), Layout::top_down(Align::Min), |ui| {
            ui.set_min_size(vec2(FOLDERS, height));
            egui::ScrollArea::vertical().id_salt("picker-cloud-folders").auto_shrink([false, false]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = t.space.tight;
                if widgets::list_row(ui, Some(Icon::Cloud), "Newest outside folders", "", cloud.folder.is_none())
                    .on_hover_text("Supermachine lists only the 10 newest pictures that are in no folder.")
                    .clicked()
                    && cloud.folder.is_some()
                {
                    browse(app, picker, None);
                }
                for folder in &cloud.folders {
                    let count = folder.image_count.to_string();
                    let open = cloud.folder.as_ref() == Some(&folder.id);
                    if widgets::list_row(ui, Some(Icon::Folder), &folder.name, &count, open).clicked() && !open {
                        browse(app, picker, Some(folder.id.clone()));
                    }
                }
            });
        });
        ui.add_space(t.space.item);
        ui.vertical(|ui| {
            if let Some(error) = &cloud.error {
                ui.label(RichText::new(error).size(t.font.label).color(t.status.bad.fg));
                ui.add_space(t.space.stack);
            }
            if cloud.page == 0 {
                if busy {
                    ui.add_space(t.space.section);
                    widgets::muted(ui, "Loading the gallery…");
                    widgets::progress(ui, None, ui.available_width().min(LOADING_BAR));
                } else if widgets::empty_state(ui, Icon::Cloud, "Not loaded", "This listing has not been loaded yet.", Some("Load the gallery")) {
                    app.run(c::CLOUD_IMAGES, json!({"folderId": cloud.folder, "page": 1}));
                }
                return;
            }
            let items: Vec<Item> = cloud.images.iter().map(Item::cloud).collect();
            if items.is_empty() {
                let body = if cloud.folder.is_some() { "This folder is empty." } else { "Pictures you make with Supermachine appear here." };
                widgets::empty_state(ui, Icon::Cloud, "No pictures here", body, None);
                return;
            }
            let more = (cloud.has_next && !busy).then(|| format!("Load more ({} of {})", items.len(), cloud.total));
            let (picked, wants_more) = grid(app, picker, ui, t, "cloud", &items, more.as_deref());
            used = picked;
            if wants_more {
                app.run(c::CLOUD_IMAGES, json!({"folderId": cloud.folder, "page": cloud.page + 1}));
            }
        });
    });
    used
}

/// Lists another cloud folder (the Library page's cloud tab shows the same listing).
fn browse(app: &mut App, picker: &mut Picker, folder: Option<RemoteId>) {
    if picker.chosen.as_ref().is_some_and(|chosen| matches!(chosen.image, ImageRef::Url(_))) {
        picker.chosen = None;
    }
    app.run(c::CLOUD_IMAGES, json!({"folderId": folder, "page": 1}));
}

fn computer_tab(app: &mut App, picker: &mut Picker, ui: &mut Ui, t: &Tokens) -> Option<ImageRef> {
    let mut used = None;
    // The drop zone: dropping anywhere on the window works while the picker is open.
    let width = ui.available_width();
    let (rect, response) = ui.allocate_exact_size(vec2(width, DROP_ZONE.min(ui.available_height() * 0.6)), Sense::click());
    let hovering = ui.ctx().input(|input| !input.raw.hovered_files.is_empty());
    let radius = CornerRadius::same(t.radius.surface);
    ui.painter().rect_filled(rect, radius, if hovering { t.accent.soft } else { t.surface.sunken });
    ui.painter().rect_stroke(
        rect,
        radius,
        Stroke::new(t.hairline().width, if hovering { t.accent.solid } else { t.line.dashed }),
        egui::StrokeKind::Inside,
    );
    let center = rect.center();
    icons::paint(ui, Rect::from_center_size(center - vec2(0.0, DROP_ICON_RISE), Vec2::splat(DROP_ICON)), Icon::Upload, DROP_ICON, t.text.muted);
    ui.painter().text(
        center + vec2(0.0, DROP_TITLE_DROP),
        Align2::CENTER_CENTER,
        "Drop a picture here",
        FontId::new(t.font.title, theme::semibold()),
        t.text.normal,
    );
    ui.painter().text(
        center + vec2(0.0, DROP_HINT_DROP),
        Align2::CENTER_CENTER,
        "or paste one with Ctrl+V, or click to choose a file",
        FontId::new(t.font.label, FontFamily::Proportional),
        t.text.muted,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Choose a picture file"));
    let choose_clicked = response.clicked();
    ui.add_space(t.space.section);
    let available = app.platform.pick_images.is_some();
    let mut choose = false;
    ui.horizontal(|ui| {
        let button = ui.add_enabled_ui(available, |ui| widgets::icon_text_button(ui, Icon::Folder, "Choose a file…", Variant::Secondary)).inner;
        let button =
            button.on_hover_text("Opens the file dialog: PNG, JPEG or WebP.").on_disabled_hover_text("Choosing files is not available here.");
        choose = button.clicked();
        ui.add_space(t.space.item);
        widgets::faint(ui, "PNG, JPEG or WebP.");
    });
    if (choose || choose_clicked) && available {
        let picked = app.platform.pick_images.as_ref().map(|pick| pick(false)).unwrap_or_default();
        if let Some(path) = picked.first() {
            used = Some(ImageRef::File(path.to_string_lossy().into_owned()));
        }
    }
    ui.add_space(t.space.section);
    ui.horizontal(|ui| {
        let response = widgets::text_field(
            ui,
            &mut picker.typed,
            "Or type a file path, or # and a library number, then Enter",
            PATH_FIELD.min(ui.available_width()),
        );
        widgets::info(ui, "A full path such as C:\\Pictures\\photo.png, or #12 for library picture 12 (the number is in its details).");
        if response.lost_focus() && ui.input(|input| input.key_pressed(EguiKey::Enter)) {
            match parse_typed(&picker.typed) {
                Some(image) => {
                    picker.typed.clear();
                    used = Some(image);
                }
                None => app.toast(NoticeKind::Error, "Not a picture", "Type the full path of a picture file, or # and a library number (#12)."),
            }
        }
    });
    used
}

/// `#12` is library picture 12, an https address a web picture, anything else a file path.
pub fn parse_typed(text: &str) -> Option<ImageRef> {
    let text = text.trim().trim_matches('"').trim();
    if text.is_empty() {
        return None;
    }
    if let Some(id) = text.strip_prefix('#') {
        return id.trim().parse().ok().map(|id| ImageRef::Library(ImageId(id)));
    }
    if text.starts_with("https://") {
        return Some(ImageRef::Url(text.to_owned()));
    }
    Some(ImageRef::File(text.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_text_becomes_the_right_reference() {
        assert_eq!(parse_typed(" #12 "), Some(ImageRef::Library(ImageId(12))));
        assert_eq!(parse_typed("\"C:\\in\\a b.png\""), Some(ImageRef::File("C:\\in\\a b.png".into())));
        assert_eq!(parse_typed("https://x.test/a.png"), Some(ImageRef::Url("https://x.test/a.png".into())));
        assert_eq!(parse_typed("#twelve"), None, "a # that is no number is not a path either");
        assert_eq!(parse_typed("   "), None);
    }

    #[test]
    fn commands_get_plain_values() {
        assert_eq!(param(&ImageRef::Library(ImageId(7))), json!(7));
        assert_eq!(param(&ImageRef::File("/a.png".into())), json!("/a.png"));
    }
}
