//! The picture tile every grid draws, and the keyboard of a grid.
//!
//! A tile is a rounded picture that lifts on hover. Hovering also shows the name on a scrim, a
//! check badge (click it to add to the selection) and quick actions (view large, save, copy).
//! Library pictures show their favourite mark and stars; cloud pictures show whether they are
//! in the library already and whether they are still being made.

use std::sync::Arc;

use egui::{Align2, Color32, CornerRadius, Event, FontId, Galley, Id, Key as EguiKey, Rect, Response, Sense, Stroke, Ui, Vec2, pos2, vec2};
use serde_json::json;
use superimage_core::remote::RemoteStatus;
use superimage_engine::commands as c;

use super::actions::{self, Action};
use super::{Item, Key, Picks, Source, click, local_id, moved, picks, set_picks};
use crate::app::App;
use crate::fx::foundations::{ease_standard, fade};
use crate::fx::tiles::{SkeletonStyle, TileLook, paint_skeleton, paint_tile, skeleton_phase};
use crate::fx::typography::{TypeScale, layout};
use crate::icons::{self, Icon};
use crate::theme::Tokens;
use crate::widgets::pointer_over;

/// Side of a quick-action button on a hovered tile.
const QUICK: f32 = 26.0;
/// Gap between quick-action buttons and from the tile's edge.
const QUICK_GAP: f32 = 6.0;
/// Below this side a tile is too small for quick actions (they stay in the menu).
const QUICK_MIN_SIDE: f32 = 120.0;
/// Width of the selection (or keyboard focus) ring.
const RING: f32 = 2.0;
/// How far a selected picture draws in from its tile's edge. The ring sits on the tile's own
/// edge, with a gap to the picture: the grid's clip never cuts it, neighbouring rings keep the
/// grid's gap between them, and it reads on any picture.
const RING_INSET: f32 = 4.0;
/// How far a hovered tile rises (as [`paint_tile`] lifts it).
const LIFT: f32 = 2.0;
/// Distance of the check badge's centre from the picture's top-left corner (as
/// `fx::tiles::paint_tile` draws it).
const BADGE_OFFSET: f32 = 16.0;
/// Side of the check badge's click target.
const BADGE_TARGET: f32 = 22.0;

/// What one grid knows while it draws: where its pictures come from, their order (ranges,
/// arrows, the large view), the picks, and how many columns it has (up and down arrows).
pub struct Grid {
    pub source: Source,
    pub order: Vec<Key>,
    pub picks: Picks,
    pub columns: usize,
}

impl Grid {
    /// The grid on screen; its order becomes the one the large view steps through.
    pub fn new(app: &mut App, source: Source, order: Vec<Key>, columns: usize) -> Self {
        app.gallery.order.clone_from(&order);
        app.gallery.more = false;
        app.gallery.shown = Some(super::Shown::Pictures(source));
        Self { picks: picks(app, source), source, order, columns: columns.max(1) }
    }

    fn selected(&self, key: &Key) -> bool {
        self.picks.selected.contains(key)
    }
}

/// Draws one picture tile of `side` points and handles its clicks, menu and quick actions.
pub fn tile(app: &mut App, ui: &mut Ui, item: &Item, side: f32, grid: &Grid) -> Response {
    let t = Tokens::get(ui.ctx());
    let fx = &t.fx;
    let key = item.key();
    let sense = if superimage_platform::DRAG_SUPPORTED && item.source() == Source::Local { Sense::click_and_drag() } else { Sense::click() };
    // Known by its picture, not by its place: a new picture moves the others along, and an open
    // menu, a drag or the keyboard focus must not end up on a neighbour.
    let (_, rect) = ui.allocate_space(Vec2::splat(side));
    let response = ui.interact(rect, Id::unique(("picture-tile", &key)), sense);
    if app.gallery.reveal.as_ref() == Some(&key) {
        app.gallery.reveal = None;
        ui.scroll_to_rect(rect, None);
    }
    let selected = grid.selected(&key);
    let mut shown = rect;
    if ui.is_rect_visible(rect) {
        let m = &fx.motion;
        let hover_on = pointer_over(ui, &response) || response.has_focus();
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
        // One that failed does not shimmer: nothing is on its way.
        let failed = image.is_none() && item.failed(app);
        let phase = if loaded < 1.0 && item.ready() && !failed { skeleton_phase(ui, fx) } else { 0.0 };
        let caption = (hover > 0.01 && side >= QUICK_MIN_SIDE)
            .then(|| layout(ui.painter(), &item.name(), TypeScale::COMPACT.caption, fade(fx.ink_on_color, hover), side - 20.0));
        let several = grid.picks.selected.len() > 1;
        let check = (several || hover > 0.5).then_some(selected);
        // The quick buttons take the bottom edge: the name goes on the line above them.
        let caption_lift = if side >= QUICK_MIN_SIDE && item.ready() { QUICK + QUICK_GAP } else { 0.0 };
        let look = TileLook { hover, selected, check, focus: response.has_focus(), loaded, phase, caption_lift };
        shown = paint_ringed(ui, rect, response.id, image, caption, look);
        ui.ctx().data_mut(|data| data.insert_temp(response.id.with("picture"), shown));
        marks(ui, &t, item, shown);
        if failed {
            icons::paint(ui, shown, Icon::Warning, 24.0, t.text.faint);
        }
    }
    let name = item.spoken();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, &name));
    // Quick actions over a hovered tile (they win over the tile's own click).
    let mut acted = false;
    if pointer_over(ui, &response) && side >= QUICK_MIN_SIDE && item.ready() {
        acted = quick_actions(app, ui, item, shown, grid, response.id);
    }
    // The check badge toggles, like Ctrl+click.
    let badge = Rect::from_center_size(shown.left_top() + Vec2::splat(BADGE_OFFSET), Vec2::splat(BADGE_TARGET));
    let on_badge = response.clicked() && ui.input(|input| input.pointer.interact_pos()).is_some_and(|pos| badge.contains(pos));
    if !acted && response.clicked() {
        if on_badge {
            let next = super::clicked(grid.picks.clone(), &key, &grid.order, true, false);
            set_picks(app, grid.source, next);
        } else {
            click(app, ui, grid.source, &key, &grid.order);
        }
        app.ui.show_inspector = true;
    }
    if response.double_clicked() {
        actions::run(app, ui, Action::ViewLarge, std::slice::from_ref(item), &grid.order);
    }
    // Right-click acts on the selection when the picture is part of it, else on the picture.
    if response.secondary_clicked() && !selected {
        set_picks(app, grid.source, Picks { selected: vec![key.clone()], focus: Some(key.clone()), anchor: Some(key.clone()) });
    }
    super::drag::source(app, &response, item, &grid.picks);
    response.context_menu(|ui| {
        let keys = if selected { grid.picks.selected.clone() } else { vec![key.clone()] };
        let items = super::resolve(app, &keys);
        actions::menu(app, ui, &items, &grid.order);
    });
    response
}

/// Scrolls a grid of rows to the picture the arrow keys moved to, if it is off the screen (its
/// tile is not drawn then). Call at the start of `show_rows`, with the first row it draws.
pub fn reveal_row(app: &mut App, ui: &Ui, grid: &Grid, first_row: usize, row_height: f32) {
    let Some(index) = app.gallery.reveal.as_ref().and_then(|key| grid.order.iter().position(|other| other == key)) else { return };
    app.gallery.reveal = None;
    let top = ui.max_rect().top() + ((index / grid.columns) as f32 - first_row as f32) * row_height;
    ui.scroll_to_rect(Rect::from_min_size(pos2(ui.max_rect().left(), top), vec2(1.0, row_height)), None);
}

/// Paints a picture tile like [`paint_tile`], but with the selection (or keyboard focus) ring
/// inside `rect`: the picture draws in from the edge while the ring is on, so the grid's clip
/// never cuts the ring and neighbouring rings keep the grid's gap between them. A hovered tile
/// rises only as far as the clip leaves room above it (the first row has none). `id` keys the
/// ring's animation (the tile's response id). Returns where the picture was drawn.
pub fn paint_ringed(ui: &Ui, rect: Rect, id: Id, image: Option<(egui::TextureId, Vec2)>, caption: Option<Arc<Galley>>, look: TileLook) -> Rect {
    let t = Tokens::get(ui.ctx());
    let fx = &t.fx;
    let m = &fx.motion;
    let ringed = look.selected || look.focus;
    let ring = ui.ctx().animate_bool_with_time_and_easing(id.with("ring"), ringed, if ringed { m.hover_in } else { m.hover_out }, ease_standard);
    let picture = rect.shrink(RING_INSET * ring);
    // `paint_tile` lifts by the full amount: the part without room above is given back here.
    let room = ((rect.top() - ui.clip_rect().top()) / LIFT).clamp(0.0, 1.0);
    let held_down = vec2(0.0, LIFT * look.hover * (1.0 - room));
    let lift = vec2(0.0, -LIFT * look.hover * room);
    paint_tile(ui.painter(), picture.translate(held_down), image, caption, TileLook { selected: false, focus: false, ..look }, fx);
    if ring > 0.0 {
        let color = if look.selected { fx.accent } else { fx.focus };
        let radius = CornerRadius::same(fx.radius.card.saturating_add(RING_INSET as u8));
        ui.painter().rect_stroke(rect.translate(lift), radius, Stroke::new(RING, fade(color, ring)), egui::StrokeKind::Inside);
    }
    picture.translate(lift)
}

/// Where [`tile`] drew the picture of the tile behind `response` (drawn in while selected,
/// raised while hovered), for marks a page adds over it.
pub fn picture_rect(ui: &Ui, response: &Response) -> Rect {
    ui.ctx().data(|data| data.get_temp(response.id.with("picture"))).unwrap_or(response.rect)
}

/// The small marks over a tile: video, favourite, stars, "in the library", still being made.
fn marks(ui: &Ui, t: &Tokens, item: &Item, rect: Rect) {
    let painter = ui.painter_at(rect);
    let chip = |corner: egui::Pos2, icon: Icon, color: Color32| {
        let r = Rect::from_min_size(corner, Vec2::splat(22.0));
        painter.rect_filled(r, CornerRadius::same(t.radius.control), t.surface.scrim);
        icons::paint(ui, r, icon, 14.0, color);
    };
    match item {
        Item::Local(image) => {
            if image.is_video() {
                chip(rect.right_top() + vec2(-28.0, 6.0), Icon::Video, Color32::WHITE);
            } else if image.favorite {
                chip(rect.right_top() + vec2(-28.0, 6.0), Icon::Heart, t.status.bad.fg);
            }
            for star in 0..image.rating {
                let center = rect.left_bottom() + vec2(12.0 + f32::from(star) * 9.0, -10.0);
                painter.circle(center, 3.0, t.status.badge, Stroke::new(1.0, fade(Color32::BLACK, 0.4)));
            }
        }
        Item::Cloud(image) => match image.status {
            RemoteStatus::Completed => {}
            RemoteStatus::Generating => {
                paint_skeleton(&painter, rect, CornerRadius::same(t.radius.surface), SkeletonStyle::Pulse, skeleton_phase(ui, &t.fx), &t.fx);
                painter.text(rect.center(), Align2::CENTER_CENTER, "Being made", FontId::new(t.font.caption, crate::theme::medium()), t.text.muted);
            }
            RemoteStatus::Failed | RemoteStatus::Unknown => icons::paint(ui, rect, Icon::Warning, 24.0, t.status.bad.fg),
        },
    }
}

/// View large, save and copy, as small buttons in the tile's bottom-right corner. Returns
/// whether one was clicked.
fn quick_actions(app: &mut App, ui: &mut Ui, item: &Item, rect: Rect, grid: &Grid, base: Id) -> bool {
    let t = Tokens::get(ui.ctx());
    let quick = [(Action::ViewLarge, Icon::Expand), (Action::SaveTo, Icon::Download), (Action::Copy, Icon::Copy)];
    let mut x = rect.right() - QUICK_GAP - QUICK;
    let y = rect.bottom() - QUICK_GAP - QUICK - 2.0;
    let mut clicked = false;
    for (action, icon) in quick.iter().rev() {
        let button = Rect::from_min_size(pos2(x, y), Vec2::splat(QUICK));
        let id = base.with(("quick", *action as u8));
        let response = ui.interact(button, id, Sense::click());
        let fill = if response.hovered() { fade(Color32::BLACK, 0.85) } else { fade(Color32::BLACK, 0.6) };
        ui.painter().rect(button, CornerRadius::same(t.radius.control), fill, Stroke::new(1.0, fade(Color32::WHITE, 0.16)), egui::StrokeKind::Inside);
        icons::paint(ui, button, *icon, 14.0, Color32::WHITE);
        let label = format!("{} {}", action.label().trim_end_matches('…'), item.spoken());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
        if response.on_hover_text(action.help()).clicked() {
            // Saving or copying the hovered picture acts on the whole selection when it is in it.
            let keys = if grid.selected(&item.key()) && *action != Action::ViewLarge { grid.picks.selected.clone() } else { vec![item.key()] };
            let items = super::resolve(app, &keys);
            actions::run(app, ui, *action, &items, &grid.order);
            clicked = true;
        }
        x -= QUICK + QUICK_GAP;
    }
    clicked
}

/// Smallest and largest side of a grid picture, in points (the Library's "Size" slider).
pub const THUMB_MIN: f32 = 96.0;
pub const THUMB_MAX: f32 = 360.0;

/// The grid's keyboard: arrows move, Space or Enter opens the large view, Ctrl+A selects all,
/// Esc clears, Ctrl+C copies, 0-5 rate library pictures. Call once per frame after the tiles,
/// when this grid is on screen. Nothing happens while a text field has the keyboard or a
/// window (the large view, a dialog) is over the page.
pub fn keyboard(app: &mut App, ui: &Ui, grid: &Grid) {
    app.gallery.reveal = None;
    // An open menu, the command palette and everything over the page have the keys to themselves.
    if app.gallery.lightbox.is_some() || app.dialog.is_some() || app.palette.open || app.menu_open {
        return;
    }
    // Ctrl + mouse wheel over a grid makes its pictures larger or smaller (every grid shares the
    // size, as the Library's slider does).
    let zoom = ui.input(|input| input.zoom_delta());
    // The grid's whole visible area counts, also the empty space below a short grid
    // (`ui_contains_pointer` would only count the rows drawn so far).
    if (zoom - 1.0).abs() > f32::EPSILON && ui.rect_contains_pointer(ui.max_rect().intersect(ui.clip_rect())) {
        app.ui.thumb_size = (app.ui.thumb_size * zoom).clamp(THUMB_MIN, THUMB_MAX);
    }
    if ui.ctx().egui_wants_keyboard_input() {
        return;
    }
    let (left, right, up, down, open, select_all, escape, copy, digit) = ui.input(|input| {
        let digit = (0..=5u8).find(|n| {
            let key = EguiKey::from_name(&n.to_string());
            key.is_some_and(|key| input.key_pressed(key)) && input.modifiers.is_none()
        });
        (
            input.key_pressed(EguiKey::ArrowLeft),
            input.key_pressed(EguiKey::ArrowRight),
            input.key_pressed(EguiKey::ArrowUp),
            input.key_pressed(EguiKey::ArrowDown),
            input.key_pressed(EguiKey::Space) || input.key_pressed(EguiKey::Enter),
            input.modifiers.command && input.key_pressed(EguiKey::A),
            input.key_pressed(EguiKey::Escape),
            input.events.iter().any(|event| matches!(event, Event::Copy)),
            digit,
        )
    });
    // Text marked in the details (the prompt) is what Ctrl+C means then.
    let copy = copy && !ui.ctx().plugin::<egui::text_selection::LabelSelectionState>().lock().has_selection();
    let columns = grid.columns as isize;
    let step = match (left, right, up, down) {
        (true, ..) => Some(-1),
        (_, true, ..) => Some(1),
        (_, _, true, _) => Some(-columns),
        (.., true) => Some(columns),
        _ => None,
    };
    if let Some(step) = step
        && let Some(next) = moved(&grid.picks, &grid.order, step)
    {
        app.gallery.reveal.clone_from(&next.focus);
        ui.ctx().request_repaint();
        set_picks(app, grid.source, next);
        app.ui.show_inspector = true;
    }
    if select_all && !grid.order.is_empty() {
        let focus = grid.picks.focus.clone().or_else(|| grid.order.first().cloned());
        set_picks(app, grid.source, Picks { selected: grid.order.clone(), focus: focus.clone(), anchor: focus });
    }
    if escape && !grid.picks.selected.is_empty() {
        set_picks(app, grid.source, Picks::default());
    }
    if open && let Some(focus) = grid.picks.focus.clone() {
        let items = super::resolve(app, &[focus]);
        actions::run(app, ui, Action::ViewLarge, &items, &grid.order);
    }
    if copy && !grid.picks.selected.is_empty() {
        let items = super::resolve(app, &grid.picks.selected);
        actions::run(app, ui, Action::Copy, &items, &grid.order);
    }
    if let Some(rating) = digit {
        let ids: Vec<i64> = grid.picks.selected.iter().filter_map(local_id).map(|id| id.0).collect();
        if !ids.is_empty() {
            app.run(c::LIBRARY_RATE, json!({"ids": ids, "rating": rating}));
        }
    }
}
