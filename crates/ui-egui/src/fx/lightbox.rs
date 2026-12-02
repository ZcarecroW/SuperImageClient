// region: backdrop
//! A full-window lightbox: blurred-image backdrop, `Scene` zoom and pan, keyboard navigation,
//! a filmstrip and a metadata panel.

use egui::{
    Align2, Area, Color32, ColorImage, Context, CornerRadius, Id, Key, Order, Pos2, Rect, Scene, Sense, Stroke, StrokeKind, TextureHandle, Ui,
    UiBuilder, Vec2, WidgetInfo, pos2, vec2,
};

use super::depth::bevel_button;
use super::foundations::{FxTokens, ease_out_strong, fade};
use super::tiles::{cover_uv, rounded_image};
use super::typography::{TypeScale, label, paint_tabular};

/// A tiny, heavily blurred copy of an image to stretch behind the lightbox (no backdrop blur
/// exists in egui). 64 px wide is plenty: it is blurred and scaled with linear filtering.
/// Do it once per image, off the UI thread.
pub fn backdrop_image(image: &image::RgbaImage) -> ColorImage {
    let (w, h) = image.dimensions();
    let width = 64u32.min(w.max(1));
    let height = ((h as f32 / w.max(1) as f32) * width as f32).round().max(1.0) as u32;
    let small = image::imageops::resize(image, width, height, image::imageops::FilterType::Triangle);
    let blurred = image::imageops::fast_blur(&small, 5.0);
    ColorImage::from_rgba_unmultiplied([width as usize, height as usize], blurred.as_raw())
}

/// One image in the lightbox.
pub struct LightboxImage {
    pub texture: TextureHandle,
    /// Size in pixels.
    pub size: Vec2,
    /// The blurred copy from [`backdrop_image`].
    pub backdrop: TextureHandle,
    pub title: String,
    /// Metadata rows shown in the side panel.
    pub meta: Vec<(String, String)>,
}
// endregion: backdrop

// region: state
/// Lightbox state, kept by the page that opens it.
#[derive(Clone, Debug)]
pub struct Lightbox {
    /// The image shown; `None` = closed.
    pub index: Option<usize>,
    /// The part of the image (in image pixels) that `Scene` shows.
    scene_rect: Rect,
    /// `true` while showing the whole image ("fit"), `false` once zoomed or at 100 %.
    fit: bool,
    /// Zoom animation: from, to, start time.
    zoom_anim: Option<(Rect, Rect, f64)>,
    /// Size of the current image in pixels.
    image_size: Vec2,
}

impl Default for Lightbox {
    fn default() -> Self {
        Self { index: None, scene_rect: Rect::NOTHING, fit: true, zoom_anim: None, image_size: Vec2::ZERO }
    }
}

/// Where a point of the viewer is in scene (image pixel) coordinates. Mirrors how `Scene`
/// letterboxes `scene_rect` into the viewer: the smaller scale wins, centred.
fn scene_pos(viewer: Rect, scene_rect: Rect, screen: Pos2) -> Pos2 {
    let scale = (viewer.size() / scene_rect.size()).min_elem();
    scene_rect.center() + (screen - viewer.center()) / scale
}

impl Lightbox {
    pub fn open(&mut self, index: usize) {
        self.index = Some(index);
        self.fit = true;
        self.scene_rect = Rect::NOTHING; // set to "fit" on the next frame
        self.zoom_anim = None;
    }

    pub fn close(&mut self) {
        self.index = None;
    }

    fn fit_rect(size: Vec2) -> Rect {
        Rect::from_min_size(Pos2::ZERO, size).expand(size.max_elem() * 0.03)
    }

    /// 100 %: one image pixel per screen pixel, centred on `center` (scene coordinates).
    fn actual_rect(viewer: Rect, center: Pos2, pixels_per_point: f32) -> Rect {
        Rect::from_center_size(center, viewer.size() * pixels_per_point)
    }

    fn zoom_to(&mut self, ctx: &Context, target: Rect, fx: &FxTokens) {
        if fx.motion.reveal <= 0.0 || !self.scene_rect.is_positive() {
            self.scene_rect = target;
            self.zoom_anim = None;
        } else {
            self.zoom_anim = Some((self.scene_rect, target, ctx.input(|i| i.time)));
        }
    }

    fn step(&mut self, ctx: &Context, delta: isize, count: usize) {
        if let Some(i) = self.index {
            let next = (i as isize + delta).rem_euclid(count as isize) as usize;
            self.open(next);
            ctx.request_repaint();
        }
    }
    // endregion: state

    // region: show
    /// Show the lightbox over the whole window if it is open.
    pub fn show(&mut self, ctx: &Context, images: &[LightboxImage], fx: &FxTokens) {
        let Some(index) = self.index.filter(|&i| i < images.len()) else {
            self.index = None;
            return;
        };
        let opened = ctx.animate_bool_with_time_and_easing(Id::unique("lightbox-open"), true, fx.motion.reveal, ease_out_strong);
        // Keys first, so a key press acts on this frame's image.
        let (left, right, escape) = ctx.input(|i| (i.key_pressed(Key::ArrowLeft), i.key_pressed(Key::ArrowRight), i.key_pressed(Key::Escape)));
        if escape {
            self.close();
            return;
        }
        if left || right {
            self.step(ctx, if left { -1 } else { 1 }, images.len());
        }
        let index = self.index.unwrap_or(index);
        let image = &images[index];
        // The stage (backdrop, bar, filmstrip) is dark in both modes, like every photo viewer:
        // images are judged against dark grey. The metadata panel follows the theme.
        let stage = FxTokens { motion: fx.motion, ..FxTokens::dark() };

        let screen = ctx.content_rect();
        Area::new(Id::unique("lightbox"))
            .order(Order::Foreground)
            .fixed_pos(screen.min)
            .fade_in(false)
            .accessible_name("Image viewer")
            .role(egui::Role::Dialog)
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                ui.multiply_opacity(opened);
                // Backdrop: the image itself, tiny and blurred, stretched to cover, under a scrim.
                let uv = cover_uv(image.backdrop.resolution_vec2(), screen.size());
                ui.painter().image(image.backdrop.id(), screen, uv, Color32::WHITE);
                ui.painter().rect_filled(screen, CornerRadius::ZERO, stage.backdrop);

                let panel_w = 280.0;
                let strip_h = 76.0;
                let bar_h = 48.0;
                let viewer = Rect::from_min_max(pos2(screen.left(), screen.top() + bar_h), pos2(screen.right() - panel_w, screen.bottom() - strip_h));
                let panel = Rect::from_min_max(pos2(screen.right() - panel_w, screen.top()), screen.max);
                let strip = Rect::from_min_max(pos2(screen.left(), screen.bottom() - strip_h), pos2(screen.right() - panel_w, screen.bottom()));
                let bar = Rect::from_min_max(screen.min, pos2(screen.right() - panel_w, screen.top() + bar_h));

                self.viewer(ui, viewer, image, &stage);
                self.top_bar(ui, bar, viewer, index, images.len(), &stage);
                self.filmstrip(ui, strip, images, index, &stage);
                meta_panel(ui, panel, image, fx);
            });
    }

    fn viewer(&mut self, ui: &mut Ui, viewer: Rect, image: &LightboxImage, fx: &FxTokens) {
        let ctx = ui.ctx().clone();
        self.image_size = image.size;
        if !self.scene_rect.is_positive() {
            self.scene_rect = Self::fit_rect(image.size);
        }
        if let Some((from, to, start)) = self.zoom_anim {
            let t = ((ctx.input(|i| i.time) - start) as f32 / fx.motion.reveal.max(1e-3)).clamp(0.0, 1.0);
            self.scene_rect = from.lerp_towards(&to, ease_out_strong(t));
            if t >= 1.0 {
                self.zoom_anim = None;
            } else {
                ctx.request_repaint();
            }
        }
        let mut child = ui.new_child(UiBuilder::new().max_rect(viewer));
        child.set_clip_rect(viewer);
        let image_rect = Rect::from_min_size(Pos2::ZERO, image.size);
        let response = Scene::new()
            .zoom_range(0.02..=32.0) // default is ..=1.0: no zooming in past 1:1 points
            .max_inner_size(image.size)
            .scroll_zooms(true) // the wheel zooms around the cursor
            .show(&mut child, &mut self.scene_rect, |ui| {
                let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                ui.painter().add(rounded_image(image_rect, CornerRadius::same(4), image.texture.id(), uv, Color32::WHITE));
                ui.allocate_rect(image_rect, Sense::hover());
            })
            .response;
        if response.dragged() || ctx.input(|i| i.smooth_scroll_delta != Vec2::ZERO && response.contains_pointer()) {
            self.fit = false;
            self.zoom_anim = None;
        }
        if response.double_clicked() {
            let ppp = ctx.pixels_per_point();
            let target = if self.fit {
                // Positions of a response inside a Scene are already in scene (image) coordinates:
                // egui applies the layer's inverse transform to them.
                let at = response.interact_pointer_pos().unwrap_or(image_rect.center());
                Self::actual_rect(viewer, at, ppp)
            } else {
                Self::fit_rect(image.size)
            };
            self.fit = !self.fit;
            self.zoom_to(&ctx, target, fx);
        }
    }

    fn top_bar(&mut self, ui: &mut Ui, bar: Rect, viewer: Rect, index: usize, count: usize, fx: &FxTokens) {
        let ctx = ui.ctx().clone();
        let mut row = ui.new_child(UiBuilder::new().max_rect(bar.shrink2(vec2(16.0, 9.0))).layout(egui::Layout::left_to_right(egui::Align::Center)));
        if bevel_button(&mut row, "‹", fx).on_hover_text("Previous image (←)").clicked() {
            self.step(&ctx, -1, count);
        }
        if bevel_button(&mut row, "›", fx).on_hover_text("Next image (→)").clicked() {
            self.step(&ctx, 1, count);
        }
        let counter = format!("{} / {}", index + 1, count);
        let font = egui::FontId::new(12.0, super::typography::medium());
        let (slot, _) = row.allocate_exact_size(vec2(64.0, 20.0), Sense::hover());
        paint_tabular(row.painter(), pos2(slot.center().x, slot.bottom()), egui::Align::Center, &counter, &font, fx.ink_muted);
        row.with_layout(egui::Layout::right_to_left(egui::Align::Center), |row| {
            if bevel_button(row, "Close", fx).clicked() {
                self.close();
            }
            if bevel_button(row, "1:1", fx).on_hover_text("Actual size (double-click)").clicked() {
                let center = scene_pos(viewer, self.scene_rect, viewer.center());
                self.fit = false;
                self.zoom_to(&ctx, Self::actual_rect(viewer, center, ctx.pixels_per_point()), fx);
            }
            if bevel_button(row, "Fit", fx).on_hover_text("Fit to window (double-click)").clicked() {
                self.fit = true;
                self.zoom_to(&ctx, Self::fit_rect(self.image_size), fx);
            }
        });
    }

    fn filmstrip(&mut self, ui: &mut Ui, strip: Rect, images: &[LightboxImage], index: usize, fx: &FxTokens) {
        let thumb = 52.0;
        let gap = 8.0;
        let total = images.len() as f32 * (thumb + gap) - gap;
        // Keep the current image centred.
        let x0 = if total <= strip.width() - 32.0 {
            strip.center().x - total / 2.0
        } else {
            let centred = strip.center().x - (index as f32 + 0.5) * (thumb + gap) + gap / 2.0;
            centred.clamp(strip.right() - 16.0 - total, strip.left() + 16.0)
        };
        let painter = ui.painter().with_clip_rect(strip);
        for (i, img) in images.iter().enumerate() {
            let rect = Rect::from_min_size(pos2(x0 + i as f32 * (thumb + gap), strip.center().y - thumb / 2.0), Vec2::splat(thumb));
            let response = ui.interact(rect, Id::unique("lightbox-thumb").with(i), Sense::click());
            let current = i == index;
            let hover = ui.ctx().animate_bool_with_time(response.id, response.hovered() || current, fx.motion.hover_in);
            let radius = CornerRadius::same(fx.radius.control);
            painter.add(rounded_image(rect, radius, img.texture.id(), cover_uv(img.size, rect.size()), fade(Color32::WHITE, 0.55 + 0.45 * hover)));
            if current {
                painter.rect_stroke(
                    rect.expand(2.0),
                    CornerRadius::same(fx.radius.control + 2),
                    Stroke::new(2.0, fx.ink_on_color),
                    StrokeKind::Outside,
                );
            } else if response.has_focus() {
                painter.rect_stroke(rect.expand(2.0), CornerRadius::same(fx.radius.control + 2), Stroke::new(2.0, fx.focus), StrokeKind::Outside);
            }
            let name = format!("Image {} of {}: {}", i + 1, images.len(), img.title);
            response.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, current, &name));
            if response.clicked() && !current {
                self.open(i);
            }
        }
    }
}
// endregion: show

// region: meta
/// The metadata side panel: title, rows of label and value, figures aligned.
fn meta_panel(ui: &mut Ui, panel: Rect, image: &LightboxImage, fx: &FxTokens) {
    ui.painter().rect_filled(panel, CornerRadius::ZERO, fx.panel);
    ui.painter().vline(panel.left() + 0.5, panel.y_range(), Stroke::new(1.0, fx.hairline_strong));
    let scale = TypeScale::COMPACT;
    let mut col = ui.new_child(UiBuilder::new().max_rect(panel.shrink(20.0)).layout(egui::Layout::top_down(egui::Align::Min)));
    label(&mut col, &image.title, scale.title, fx.ink);
    col.add_space(16.0);
    for (key, value) in &image.meta {
        label(&mut col, &key.to_uppercase(), scale.hud, fx.ink_faint);
        col.add_space(2.0);
        label(&mut col, value, scale.body, fx.ink);
        col.add_space(12.0);
    }
    let size = format!("{} × {} px", image.size.x, image.size.y);
    label(&mut col, "SIZE", scale.hud, fx.ink_faint);
    col.add_space(2.0);
    label(&mut col, &size, scale.body, fx.ink);
}

/// Paint a caption-sized hint at the bottom centre of `rect` (e.g. "Double-click to zoom").
pub fn hint(ui: &Ui, rect: Rect, text: &str, fx: &FxTokens) {
    ui.painter().text(pos2(rect.center().x, rect.bottom() - 8.0), Align2::CENTER_BOTTOM, text, egui::FontId::proportional(11.0), fx.ink_faint);
}
// endregion: meta
