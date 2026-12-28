//! The large view: one picture over the page (below the title bar, so the window can still be
//! moved and closed), on a blurred copy of itself. The wheel zooms around the middle of the view
//! (the picture never slides towards the pointer), dragging pans, a double-click toggles fit and
//! 100 %, arrows step through the grid it was opened from (loading that grid's next batch near
//! the end, so a whole folder can be browsed), a filmstrip shows the neighbours, and a panel on
//! the right holds the details and actions. Compare mode shows two pictures side by side or over
//! each other with a slider.
//!
//! Adapted from the `egui-visual-effects` skill's lightbox recipe (`fx::lightbox`): pictures load
//! as they are shown instead of being handed over ready.

use std::collections::HashMap;

use egui::{
    Area, Color32, Context, CornerRadius, Id, Key as EguiKey, Order, Pos2, Rangef, Rect, Sense, Stroke, StrokeKind, Ui, UiBuilder, Vec2, pos2, vec2,
};
use superimage_engine::NoticeKind;

use super::actions::{self, Action};
use super::{Item, Key, Picks, set_picks};
use crate::app::App;
use crate::fx::depth::bevel_button;
use crate::fx::foundations::{FxTokens, ease_out_strong, fade};
use crate::fx::tiles::{SkeletonStyle, cover_uv, paint_skeleton, rounded_image, skeleton_phase};
use crate::theme::Tokens;

/// Width of the details panel on the right.
const PANEL_WIDTH: f32 = 300.0;
/// Height of the filmstrip along the bottom.
const STRIP_HEIGHT: f32 = 76.0;
/// Height of the bar along the top.
const BAR_HEIGHT: f32 = 48.0;
/// Side of a filmstrip thumbnail.
const THUMB: f32 = 52.0;
/// Gap between filmstrip thumbnails.
const THUMB_GAP: f32 = 8.0;
/// How far the view zooms out and in: points on screen per picture pixel.
const ZOOM: Rangef = Rangef { min: 0.02, max: 32.0 };
/// Corner radius of the picture, in picture pixels (it scales with the zoom, like the picture).
const PICTURE_RADIUS: f32 = 4.0;
/// When the view is this close to the end of what the grid has loaded, the grid loads more.
const PRELOAD: usize = 6;

/// How two pictures are compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompareMode {
    SideBySide,
    Slider,
}

/// The open large view.
pub struct Open {
    /// The grid it was opened from, in order; arrows step through it.
    pub order: Vec<Key>,
    pub index: usize,
    /// The second picture and how it is compared, in compare mode.
    pub compare: Option<(Key, CompareMode)>,
    /// Where the slider divides the two pictures, 0 (left) to 1 (right).
    divider: f32,
    /// The part of the picture (in its pixels) the viewer shows.
    scene_rect: Rect,
    /// Showing the whole picture (as opposed to zoomed in).
    fit: bool,
    /// A running zoom: from, to, start time.
    zoom: Option<(Rect, Rect, f64)>,
    /// Pictures looked up so far (the library and the cloud listing are not read every frame), and
    /// what the library and the listing were then.
    items: HashMap<Key, Item>,
    seen: (u64, usize),
    /// Opened on the grid on screen: the order grows with it as the grid loads more.
    follows_grid: bool,
    /// The right arrow was pressed on the last loaded picture while more were coming.
    next_when_loaded: bool,
}

impl Open {
    fn new(order: Vec<Key>, index: usize) -> Self {
        Self {
            order,
            index,
            compare: None,
            divider: 0.5,
            scene_rect: Rect::NOTHING,
            fit: true,
            zoom: None,
            items: HashMap::new(),
            seen: (0, 0),
            follows_grid: false,
            next_when_loaded: false,
        }
    }

    /// The part of the picture on screen, in its pixels (its centre is the middle of the view).
    pub fn shown_part(&self) -> Rect {
        self.scene_rect
    }

    fn current(&self) -> Option<&Key> {
        self.order.get(self.index)
    }

    fn item(&mut self, app: &App, key: &Key) -> Option<Item> {
        if let Some(item) = self.items.get(key) {
            return Some(item.clone());
        }
        let item = super::resolve(app, std::slice::from_ref(key)).into_iter().next()?;
        self.items.insert(key.clone(), item.clone());
        Some(item)
    }

    /// Takes `keys` out of the view (they were deleted); the next picture takes the place of the one
    /// shown. Returns whether anything is left.
    fn drop_keys(&mut self, keys: &[Key]) -> bool {
        let before = self.order.iter().take(self.index).filter(|key| keys.contains(key)).count();
        let current_gone = self.current().is_some_and(|key| keys.contains(key));
        self.order.retain(|key| !keys.contains(key));
        self.items.retain(|key, _| !keys.contains(key));
        if self.compare.as_ref().is_some_and(|(other, _)| keys.contains(other)) || (current_gone && self.compare.is_some()) {
            return false;
        }
        let index = self.index.saturating_sub(before).min(self.order.len().saturating_sub(1));
        if current_gone {
            self.go(index);
        } else {
            self.index = index;
        }
        !self.order.is_empty()
    }

    fn go(&mut self, index: usize) {
        self.index = index;
        self.scene_rect = Rect::NOTHING;
        self.fit = true;
        self.zoom = None;
    }

    fn fit_rect(size: Vec2) -> Rect {
        Rect::from_min_size(Pos2::ZERO, size).expand(size.max_elem() * 0.03)
    }

    fn zoom_to(&mut self, ctx: &Context, target: Rect, fx: &FxTokens) {
        if fx.motion.reveal <= 0.0 || !self.scene_rect.is_positive() {
            self.scene_rect = target;
            self.zoom = None;
        } else {
            self.zoom = Some((self.scene_rect, target, ctx.input(|input| input.time)));
        }
    }
}

/// Opens the large view on `start`, stepping through `order`.
pub fn open(app: &mut App, order: Vec<Key>, start: Key) {
    let index = order.iter().position(|key| *key == start).unwrap_or(0);
    let follows_grid = !order.is_empty() && order == app.gallery.order;
    let order = if order.is_empty() { vec![start] } else { order };
    let mut open = Open::new(order, index);
    open.follows_grid = follows_grid;
    app.gallery.lightbox = Some(open);
}

/// Pictures were deleted: the large view goes on with the next one, or closes after the last.
pub fn forget(app: &mut App, keys: &[Key]) {
    if let Some(mut open) = app.gallery.lightbox.take()
        && open.drop_keys(keys)
    {
        app.gallery.lightbox = Some(open);
    }
}

/// Keeps a large view opened on the grid in step with it: takes what the grid loaded since, and
/// asks the grid for its next batch near the end.
fn follow_grid(app: &mut App, open: &mut Open) {
    if !open.follows_grid || open.compare.is_some() {
        return;
    }
    let grid = &app.gallery.order;
    if grid.len() > open.order.len() && grid.starts_with(&open.order) {
        open.order.clone_from(grid);
        if std::mem::take(&mut open.next_when_loaded) {
            open.go(open.index + 1);
        }
    }
    if app.gallery.more && open.index + PRELOAD >= open.order.len() {
        app.gallery.wants_more = true;
    }
}

/// Opens the large view comparing `a` and `b` (slider first: it shows small differences best).
pub fn compare(app: &mut App, a: Key, b: Key) {
    let mut open = Open::new(vec![a, b.clone()], 0);
    open.compare = Some((b, CompareMode::Slider));
    app.gallery.lightbox = Some(open);
}

/// Draws the large view if it is open. Call after the page, before dialogs.
pub fn show(app: &mut App, ctx: &Context) {
    let Some(mut open) = app.gallery.lightbox.take() else { return };
    let t = Tokens::get(ctx);
    // The stage is dark in both modes, like every photo viewer: pictures are judged on grey.
    let stage = FxTokens { motion: t.fx.motion, ..FxTokens::dark() };
    let (escape, left, right) =
        ctx.input(|input| (input.key_pressed(EguiKey::Escape), input.key_pressed(EguiKey::ArrowLeft), input.key_pressed(EguiKey::ArrowRight)));
    let typing = ctx.egui_wants_keyboard_input();
    // A dialog, the command palette or a menu over the view has the keys.
    let covered = app.dialog.is_some() || app.palette.open || app.menu_open;
    if escape && !covered {
        return; // closed
    }
    if !typing && !covered && open.compare.is_none() && (left || right) {
        let last = open.order.len().saturating_sub(1);
        if right && open.index == last && open.follows_grid && app.gallery.more {
            // More are coming: step on once they are loaded instead of wrapping to the first.
            open.next_when_loaded = true;
            app.gallery.wants_more = true;
        } else if open.order.len() > 1 {
            let count = open.order.len() as isize;
            let next = (open.index as isize + if left { -1 } else { 1 }).rem_euclid(count) as usize;
            open.next_when_loaded = false;
            open.go(next);
        }
    }
    follow_grid(app, &mut open);
    // Something changed (a rating, a title, a deletion): look the pictures up again.
    let now = (app.session.library_revision(), app.session.cloud().images.len());
    if open.seen != now {
        open.seen = now;
        open.items.clear();
    }
    let (key, item) = loop {
        let Some(key) = open.current().cloned() else {
            app.toast(NoticeKind::Info, "Gone", "That picture is no longer there.");
            return;
        };
        if let Some(item) = open.item(app, &key) {
            break (key, item);
        }
        if !open.drop_keys(std::slice::from_ref(&key)) {
            app.toast(NoticeKind::Info, "Gone", "That picture is no longer there.");
            return;
        }
    };
    app.gallery.shown = Some(super::Shown::Pictures(item.source()));
    // The selection follows the large view, so F, Delete and the menus act on what is shown.
    let picks = super::picks(app, item.source());
    if picks.focus.as_ref() != Some(&key) || picks.selected.len() != 1 {
        set_picks(app, item.source(), Picks { selected: vec![key.clone()], focus: Some(key.clone()), anchor: Some(key.clone()) });
    }
    let opened = ctx.animate_bool_with_time_and_easing(Id::unique("gallery-lightbox-open"), true, stage.motion.reveal, ease_out_strong);
    let window = ctx.content_rect();
    let screen = Rect::from_min_max(pos2(window.left(), window.top() + t.size.bar_title), window.max);
    let mut keep = true;
    Area::new(Id::unique("gallery-lightbox"))
        .order(Order::Foreground)
        .fixed_pos(screen.min)
        .fade_in(false)
        .accessible_name("Large view")
        .role(egui::Role::Dialog)
        .show(ctx, |ui| {
            ui.set_min_size(screen.size());
            ui.multiply_opacity(opened);
            // Swallow clicks on the stage so they do not reach the page below.
            ui.interact(screen, Id::unique("gallery-lightbox-stage"), Sense::click());
            match item.backdrop(app) {
                Some(backdrop) => {
                    let uv = cover_uv(backdrop.resolution_vec2(), screen.size());
                    ui.painter().image(backdrop.id(), screen, uv, Color32::WHITE);
                    ui.painter().rect_filled(screen, CornerRadius::ZERO, stage.backdrop);
                }
                None => {
                    ui.painter().rect_filled(screen, CornerRadius::ZERO, stage.page);
                }
            }
            let panel = Rect::from_min_max(pos2(screen.right() - PANEL_WIDTH, screen.top()), screen.max);
            let bar = Rect::from_min_max(screen.min, pos2(panel.left(), screen.top() + BAR_HEIGHT));
            let strip = Rect::from_min_max(pos2(screen.left(), screen.bottom() - STRIP_HEIGHT), pos2(panel.left(), screen.bottom()));
            let viewer = Rect::from_min_max(pos2(screen.left(), bar.bottom()), pos2(panel.left(), strip.top()));
            match open.compare.clone() {
                Some((other, mode)) => match open.item(app, &other) {
                    Some(second) => compare_view(app, ui, &mut open, viewer, &item, &second, mode, &stage),
                    None => open.compare = None,
                },
                None => viewer_view(app, ui, &mut open, viewer, &item, &stage),
            }
            keep &= top_bar(ui, &mut open, bar, viewer, &item, &stage);
            if open.compare.is_none() && open.order.len() > 1 {
                filmstrip(app, ui, &mut open, strip);
            }
            side_panel(app, ui, &mut open, panel, &item, &t);
        });
    if keep {
        app.gallery.lightbox = Some(open);
    }
}

/// Points on screen per picture pixel while `scene` (a part of the picture, in its pixels) is
/// fitted into `viewer`, and where the picture's origin lands. The part is centred in the view.
fn placement(scene: Rect, viewer: Rect) -> (f32, Pos2) {
    let scale = ZOOM.clamp((viewer.size() / scene.size()).min_elem());
    (scale, viewer.center() - scene.center().to_vec2() * scale)
}

/// Mouse-wheel, Ctrl+wheel and pinch zoom, always around the middle of the view: the part shown
/// keeps its centre and only its size changes. Returns whether it zoomed.
fn wheel_zoom(ui: &Ui, open: &mut Open, viewer: Rect) -> bool {
    if !ui.rect_contains_pointer(viewer) || !open.scene_rect.is_positive() {
        return false;
    }
    let speed = ui.ctx().options(|options| options.input_options.scroll_zoom_speed);
    let (pinch, scroll) = ui.input(|input| (input.zoom_delta(), input.smooth_scroll_delta.x + input.smooth_scroll_delta.y));
    let wanted = pinch + scroll * speed;
    if wanted == 1.0 || wanted <= 0.0 {
        return false;
    }
    let (scale, _) = placement(open.scene_rect, viewer);
    let factor = wanted.clamp(ZOOM.min / scale, ZOOM.max / scale);
    open.scene_rect = Rect::from_center_size(open.scene_rect.center(), open.scene_rect.size() / factor);
    true
}

fn viewer_view(app: &mut App, ui: &mut Ui, open: &mut Open, viewer: Rect, item: &Item, stage: &FxTokens) {
    let ctx = ui.ctx().clone();
    let (w, h) = item.size();
    let size = vec2(w.max(1) as f32, h.max(1) as f32);
    if !open.scene_rect.is_positive() {
        open.scene_rect = Open::fit_rect(size);
    }
    if let Some((from, to, start)) = open.zoom {
        let t = ((ctx.input(|input| input.time) - start) as f32 / stage.motion.reveal.max(1e-3)).clamp(0.0, 1.0);
        open.scene_rect = from.lerp_towards(&to, ease_out_strong(t));
        if t >= 1.0 {
            open.zoom = None;
        } else {
            ctx.request_repaint();
        }
    }
    let response = ui.interact(viewer, Id::unique("gallery-lightbox-viewer"), Sense::click_and_drag());
    if response.dragged() {
        let (scale, _) = placement(open.scene_rect, viewer);
        open.scene_rect = open.scene_rect.translate(-response.drag_delta() / scale);
    }
    if response.dragged() || wheel_zoom(ui, open, viewer) {
        open.fit = false;
        open.zoom = None;
    }
    if response.double_clicked() {
        let target =
            if open.fit { Rect::from_center_size(open.scene_rect.center(), viewer.size() * ctx.pixels_per_point()) } else { Open::fit_rect(size) };
        open.fit = !open.fit;
        open.zoom_to(&ctx, target, stage);
    }
    let (scale, origin) = placement(open.scene_rect, viewer);
    let shown = Rect::from_min_size(origin, size * scale);
    let painter = ui.painter_at(viewer);
    let radius = CornerRadius::same((PICTURE_RADIUS * scale).round().clamp(0.0, f32::from(u8::MAX)) as u8);
    match item.full(app) {
        Some(texture) => {
            let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
            painter.add(rounded_image(shown, radius, texture.id(), uv, Color32::WHITE));
        }
        None if item.failed(app) => crate::icons::paint(ui, viewer, crate::icons::Icon::Warning, 40.0, stage.ink_muted),
        None => paint_skeleton(&painter, shown, radius, SkeletonStyle::Pulse, skeleton_phase(ui, stage), stage),
    }
    let name = item.spoken();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &name));
}

/// Two pictures: side by side, or over each other with a divider to drag.
#[allow(clippy::too_many_arguments)]
fn compare_view(app: &mut App, ui: &mut Ui, open: &mut Open, viewer: Rect, a: &Item, b: &Item, mode: CompareMode, stage: &FxTokens) {
    let inner = viewer.shrink(16.0);
    let fitted = |item: &Item, area: Rect| {
        let (w, h) = item.size();
        crate::pages::fit(area, w.max(1) as f32, h.max(1) as f32)
    };
    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    let (ta, tb) = (a.full(app), b.full(app));
    match mode {
        CompareMode::SideBySide => {
            let half = (inner.width() - 12.0) / 2.0;
            let left = Rect::from_min_size(inner.min, vec2(half, inner.height()));
            let right = Rect::from_min_size(pos2(inner.left() + half + 12.0, inner.top()), vec2(half, inner.height()));
            for (texture, item, area) in [(&ta, a, left), (&tb, b, right)] {
                let rect = fitted(item, area);
                match texture {
                    Some(texture) => {
                        ui.painter().add(rounded_image(rect, CornerRadius::same(4), texture.id(), uv, Color32::WHITE));
                    }
                    None => paint_skeleton(ui.painter(), rect, CornerRadius::same(4), SkeletonStyle::Pulse, skeleton_phase(ui, stage), stage),
                }
            }
        }
        CompareMode::Slider => {
            // Each keeps its own shape, both centred: a wide and a tall one lie across each other.
            let (over, under) = (fitted(a, inner), fitted(b, inner));
            let rect = over.union(under);
            let split = rect.left() + rect.width() * open.divider;
            let left = Rect::from_min_max(rect.min, pos2(split, rect.bottom()));
            let right = Rect::from_min_max(pos2(split, rect.top()), rect.max);
            for (texture, place, side) in [(&tb, under, right), (&ta, over, left)] {
                let painter = ui.painter().with_clip_rect(side.intersect(ui.clip_rect()));
                match texture {
                    Some(texture) => {
                        painter.add(rounded_image(place, CornerRadius::same(4), texture.id(), uv, Color32::WHITE));
                    }
                    None => paint_skeleton(&painter, place, CornerRadius::same(4), SkeletonStyle::Pulse, skeleton_phase(ui, stage), stage),
                }
            }
            let handle = Rect::from_center_size(pos2(split, rect.center().y), vec2(24.0, rect.height()));
            let response = ui.interact(handle, Id::unique("gallery-compare-divider"), Sense::drag());
            if response.dragged()
                && let Some(pointer) = response.interact_pointer_pos()
            {
                open.divider = ((pointer.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0);
            }
            ui.painter().vline(split, rect.y_range(), Stroke::new(2.0, Color32::WHITE));
            ui.painter().circle(pos2(split, rect.center().y), 12.0, fade(Color32::BLACK, 0.6), Stroke::new(2.0, Color32::WHITE));
            let value = (open.divider * 100.0).round();
            response.widget_info(|| egui::WidgetInfo::slider(true, f64::from(value), "Compare divider"));
            if response.has_focus() {
                let step = ui.input(|input| {
                    f32::from(u8::from(input.key_pressed(EguiKey::ArrowRight))) - f32::from(u8::from(input.key_pressed(EguiKey::ArrowLeft)))
                });
                open.divider = (open.divider + 0.05 * step).clamp(0.0, 1.0);
            }
        }
    }
}

/// The bar along the top: previous and next, the counter and name, fit and 100 %, compare mode,
/// close. Returns false when the view was closed.
fn top_bar(ui: &mut Ui, open: &mut Open, bar: Rect, viewer: Rect, item: &Item, stage: &FxTokens) -> bool {
    let ctx = ui.ctx().clone();
    let mut keep = true;
    let mut row = ui.new_child(UiBuilder::new().max_rect(bar.shrink2(vec2(16.0, 9.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
    if open.compare.is_none() && open.order.len() > 1 {
        let count = open.order.len();
        if bevel_button(&mut row, "‹", stage).on_hover_text("Previous picture (←)").clicked() {
            open.go((open.index + count - 1) % count);
        }
        if bevel_button(&mut row, "›", stage).on_hover_text("Next picture (→)").clicked() {
            open.go((open.index + 1) % count);
        }
        let counter = format!("{} / {}", open.index + 1, count);
        let font = egui::FontId::new(12.0, crate::theme::medium());
        let (slot, _) = row.allocate_exact_size(vec2(64.0, 20.0), Sense::hover());
        crate::fx::typography::paint_tabular(
            row.painter(),
            pos2(slot.center().x, slot.bottom()),
            egui::Align::Center,
            &counter,
            &font,
            stage.ink_muted,
        );
    }
    let name_width = (row.available_width() - 320.0).max(0.0);
    if name_width > 40.0 {
        let galley = crate::widgets::elided(&row, &item.name(), egui::FontId::new(13.0, crate::theme::medium()), stage.ink, name_width);
        let (rect, _) = row.allocate_exact_size(vec2(name_width, 20.0), Sense::hover());
        row.painter().galley(pos2(rect.left(), rect.center().y - galley.size().y / 2.0), galley, stage.ink);
    }
    row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |row| {
        if bevel_button(row, "Close", stage).on_hover_text("Back to the grid (Esc)").clicked() {
            keep = false;
        }
        match open.compare.clone() {
            Some((other, mode)) => {
                let (label, next) = match mode {
                    CompareMode::Slider => ("Side by side", CompareMode::SideBySide),
                    CompareMode::SideBySide => ("Slider", CompareMode::Slider),
                };
                if bevel_button(row, label, stage).clicked() {
                    open.compare = Some((other, next));
                }
            }
            None => {
                if bevel_button(row, "100 %", stage).on_hover_text("Actual pixels (double-click)").clicked() {
                    let center = open.scene_rect.center();
                    open.fit = false;
                    open.zoom_to(&ctx, Rect::from_center_size(center, viewer.size() * ctx.pixels_per_point()), stage);
                }
                if bevel_button(row, "Fit", stage).on_hover_text("The whole picture (double-click)").clicked() {
                    let (w, h) = item.size();
                    open.fit = true;
                    open.zoom_to(&ctx, Open::fit_rect(vec2(w.max(1) as f32, h.max(1) as f32)), stage);
                }
            }
        }
    });
    keep
}

/// Thumbnails of the grid around the current picture; a click shows it.
fn filmstrip(app: &mut App, ui: &mut Ui, open: &mut Open, strip: Rect) {
    let t = Tokens::get(ui.ctx());
    let count = open.order.len();
    let total = count as f32 * (THUMB + THUMB_GAP) - THUMB_GAP;
    let x0 = if total <= strip.width() - 32.0 {
        strip.center().x - total / 2.0
    } else {
        let centred = strip.center().x - (open.index as f32 + 0.5) * (THUMB + THUMB_GAP) + THUMB_GAP / 2.0;
        centred.clamp(strip.right() - 16.0 - total, strip.left() + 16.0)
    };
    // Only what fits on screen is looked up and loaded.
    let first = (((strip.left() - x0) / (THUMB + THUMB_GAP)).floor().max(0.0)) as usize;
    let last = ((((strip.right() - x0) / (THUMB + THUMB_GAP)).ceil()) as usize).min(count);
    let painter = ui.painter().with_clip_rect(strip);
    let mut go = None;
    for index in first..last {
        let key = open.order[index].clone();
        let Some(item) = open.item(app, &key) else { continue };
        let rect = Rect::from_min_size(pos2(x0 + index as f32 * (THUMB + THUMB_GAP), strip.center().y - THUMB / 2.0), Vec2::splat(THUMB));
        let response = ui.interact(rect, Id::unique("gallery-lightbox-thumb").with(index), Sense::click());
        let current = index == open.index;
        let radius = CornerRadius::same(t.radius.control);
        match item.thumb(app) {
            Some(texture) => {
                let tint = fade(Color32::WHITE, if current || response.hovered() { 1.0 } else { 0.55 });
                painter.add(rounded_image(rect, radius, texture.id(), cover_uv(texture.resolution_vec2(), rect.size()), tint));
            }
            None => {
                painter.rect_filled(rect, radius, fade(Color32::WHITE, 0.06));
            }
        }
        if current {
            painter.rect_stroke(rect.expand(2.0), CornerRadius::same(t.radius.control + 2), Stroke::new(2.0, Color32::WHITE), StrokeKind::Outside);
        }
        let name = format!("Picture {} of {count}: {}", index + 1, item.name());
        response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, current, &name));
        if response.clicked() && !current {
            go = Some(index);
        }
    }
    if let Some(index) = go {
        open.go(index);
    }
}

/// The details and actions of the picture shown, in the theme's colours.
fn side_panel(app: &mut App, ui: &mut Ui, open: &mut Open, panel: Rect, item: &Item, t: &Tokens) {
    ui.painter().rect_filled(panel, CornerRadius::ZERO, t.surface.panel);
    ui.painter().vline(panel.left() + 0.5, panel.y_range(), Stroke::new(1.0, t.line.divider));
    let mut col = ui.new_child(UiBuilder::new().max_rect(panel.shrink(t.space.pad_panel)).layout(egui::Layout::top_down(egui::Align::Min)));
    egui::ScrollArea::vertical().id_salt("gallery-lightbox-panel").auto_shrink([false, false]).show(&mut col, |ui| {
        ui.label(egui::RichText::new(item.name()).family(crate::theme::semibold()).size(t.font.title));
        ui.add_space(t.space.item);
        if let Item::Local(image) = item {
            ui.horizontal(|ui| {
                if let Some(rating) = crate::widgets::rating(ui, image.rating, "Rating") {
                    app.run(superimage_engine::commands::LIBRARY_RATE, serde_json::json!({"ids": [image.id.0], "rating": rating}));
                    open.items.remove(&item.key());
                }
            });
            ui.add_space(t.space.item);
        }
        let order = open.order.clone();
        let shown: &[Action] = if open.compare.is_some() {
            &[Action::SaveTo, Action::Copy]
        } else {
            &[Action::SaveTo, Action::Copy, Action::OpenWith, Action::UseValues, Action::UseAsReference, Action::Delete]
        };
        super::details::action_grid(app, ui, t, shown, std::slice::from_ref(item), &order);
        if open.compare.is_none() {
            ui.horizontal(|ui| {
                let more = crate::widgets::icon_text_button(ui, crate::icons::Icon::ChevronDown, "More actions", crate::widgets::Variant::Ghost);
                egui::Popup::menu(&more).show(|ui| actions::menu(app, ui, std::slice::from_ref(item), &order));
            });
        }
        super::details::prompt(app, ui, t, item);
        let (w, h) = item.size();
        let mut rows: Vec<(&str, String)> = vec![("Model", item.model().to_owned()), ("Size", format!("{w} × {h}"))];
        if let Some(seed) = item.seed() {
            rows.push(("Seed", seed.to_string()));
        }
        crate::widgets::section(ui, "Details", None);
        super::details::facts(ui, t, &rows, "lightbox");
    });
}
