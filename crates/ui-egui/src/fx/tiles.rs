// region: tile
//! Image tiles (rounded texture, hover lift, selection ring, scrim, check badge), skeleton
//! loaders and the cross-fade when the image arrives.

use egui::epaint::RectShape;
use egui::{
    Color32, CornerRadius, Galley, Id, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, TextureId, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use std::sync::Arc;

use super::depth::{lerp_shadows, paint_shadows};
use super::foundations::{FxTokens, ease_standard, fade};
use super::gradients::{LinearGradient, linear_gradient_mesh};

/// The part of a texture that fills `target` without distortion ("object-fit: cover").
pub fn cover_uv(image_size: Vec2, target: Vec2) -> Rect {
    let image_aspect = image_size.x / image_size.y.max(1.0);
    let target_aspect = target.x / target.y.max(1.0);
    if image_aspect > target_aspect {
        let w = target_aspect / image_aspect;
        Rect::from_min_max(pos2(0.5 - w / 2.0, 0.0), pos2(0.5 + w / 2.0, 1.0))
    } else {
        let h = image_aspect / target_aspect;
        Rect::from_min_max(pos2(0.0, 0.5 - h / 2.0), pos2(1.0, 0.5 + h / 2.0))
    }
}

/// A texture in a rounded rect: egui clips the corners with the tessellator's anti-aliasing.
pub fn rounded_image(rect: Rect, radius: CornerRadius, texture: TextureId, uv: Rect, tint: Color32) -> Shape {
    RectShape::filled(rect, radius, tint).with_texture(texture, uv).into()
}

/// What a tile shows this frame (animated values 0..=1).
#[derive(Clone, Copy, Debug, Default)]
pub struct TileLook {
    pub hover: f32,
    pub selected: bool,
    /// Multi-select: `None` hides the badge, `Some(checked)` shows it.
    pub check: Option<bool>,
    pub focus: bool,
    /// 0 = placeholder, 1 = image fully shown.
    pub loaded: f32,
    /// Skeleton animation phase 0..1 (see [`skeleton_phase`]).
    pub phase: f32,
    /// How far the caption sits above its usual place, for a row of buttons the page draws
    /// along the tile's bottom edge (the scrim grows by as much).
    pub caption_lift: f32,
}

/// The bottom scrim under captions: black 0 → `fx.scrim` with an eased ramp (no hard edge).
pub fn scrim_gradient(fx: &FxTokens) -> LinearGradient {
    let at = |t: f32| fade(fx.scrim, t);
    LinearGradient::new(180.0, &[(0.0, at(0.0)), (0.3, at(0.12)), (0.55, at(0.38)), (0.8, at(0.72)), (1.0, at(1.0))])
}

/// Paint one gallery tile. `image` is `(texture, size in pixels)` once it has loaded.
pub fn paint_tile(painter: &Painter, rect: Rect, image: Option<(TextureId, Vec2)>, caption: Option<Arc<Galley>>, look: TileLook, fx: &FxTokens) {
    let radius = CornerRadius::same(fx.radius.card);
    // Hover lift: up 2 pt, shadow grows.
    let rect = rect.translate(vec2(0.0, -2.0 * look.hover));
    paint_shadows(painter, rect, radius, &lerp_shadows(&fx.elevation.card, &fx.elevation.card_hover, look.hover));
    // The placeholder stays opaque under the arriving image, so the cross-fade never dips.
    if look.loaded < 1.0 {
        painter.rect_filled(rect, radius, fx.sunken);
        paint_skeleton(painter, rect, radius, SkeletonStyle::Shimmer, look.phase, fx);
    }
    if let Some((texture, size)) = image
        && look.loaded > 0.0
    {
        let tint = fade(Color32::WHITE, look.loaded);
        painter.add(rounded_image(rect, radius, texture, cover_uv(size, rect.size()), tint));
    }
    // Caption on a scrim along the bottom 45 %.
    if let Some(galley) = caption {
        let scrim_rect =
            Rect::from_min_max(pos2(rect.left(), rect.bottom() - (rect.height() * 0.45 + look.caption_lift).min(rect.height())), rect.max);
        let bottom = CornerRadius { nw: 0, ne: 0, sw: fx.radius.card, se: fx.radius.card };
        let mut scrim = linear_gradient_mesh(painter.ctx(), scrim_rect, bottom, &scrim_gradient(fx), 2);
        for v in &mut scrim.vertices {
            v.color = fade(v.color, 0.75 + 0.25 * look.hover);
        }
        painter.add(scrim);
        let pos = pos2(rect.left() + 10.0, rect.bottom() - 9.0 - look.caption_lift - galley.size().y);
        painter.galley_with_override_text_color(pos, galley, fx.ink_on_color);
    }
    // Inner hairline keeps light images from bleeding into a light page.
    painter.rect_stroke(rect, radius, Stroke::new(1.0, fx.hairline), StrokeKind::Inside);
    if look.selected {
        let ring = CornerRadius::same(fx.radius.card + 3);
        painter.rect_stroke(rect.expand(3.0), ring, Stroke::new(2.0, fx.accent), StrokeKind::Outside);
    } else if look.focus {
        let ring = CornerRadius::same(fx.radius.card + 3);
        painter.rect_stroke(rect.expand(3.0), ring, Stroke::new(2.0, fx.focus), StrokeKind::Outside);
    }
    if let Some(checked) = look.check {
        paint_check_badge(painter, pos2(rect.left() + 16.0, rect.top() + 16.0), checked, fx);
    }
}

/// A round multi-select badge: an empty ring on a dark disc, or an accent disc with a tick.
pub fn paint_check_badge(painter: &Painter, center: Pos2, checked: bool, fx: &FxTokens) {
    let r = 9.0;
    if checked {
        painter.circle(center, r, fx.accent, Stroke::new(1.5, fx.ink_on_color));
        let tick = vec![center + vec2(-4.0, 0.2), center + vec2(-1.2, 3.0), center + vec2(4.2, -2.8)];
        painter.add(Shape::line(tick, Stroke::new(1.8, fx.ink_on_color)));
    } else {
        painter.circle(center, r, fade(Color32::BLACK, 0.28), Stroke::new(1.5, fade(Color32::WHITE, 0.85)));
    }
}

/// A gallery tile widget: click selects, the badge toggles `checked` in multi-select mode.
pub fn image_tile(
    ui: &mut Ui,
    size: Vec2,
    image: Option<(TextureId, Vec2)>,
    name: &str,
    selected: bool,
    check: Option<bool>,
    fx: &FxTokens,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let m = &fx.motion;
    let hover_on = response.hovered() || response.has_focus();
    let hover = ui.ctx().animate_bool_with_time_and_easing(
        response.id.with("hover"),
        hover_on,
        if hover_on { m.hover_in } else { m.hover_out },
        ease_standard,
    );
    let loaded = ui.ctx().animate_bool_with_time(response.id.with("loaded"), image.is_some(), m.crossfade);
    let caption =
        Some(super::typography::layout(ui.painter(), name, super::typography::TypeScale::COMPACT.caption, fx.ink_on_color, rect.width() - 20.0));
    // Show the badge on hover too, so multi-select is discoverable.
    let check = check.or((hover > 0.5).then_some(false));
    let phase = if loaded < 1.0 { skeleton_phase(ui, fx) } else { 0.0 };
    let look = TileLook { hover, selected, check, focus: response.has_focus(), loaded, phase, caption_lift: 0.0 };
    paint_tile(ui.painter(), rect, image, caption, look, fx);
    response.widget_info(|| WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, name));
    response
}
// endregion: tile

// region: skeleton
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkeletonStyle {
    /// Opacity 1 → `skeleton_low` → 1 every `skeleton_period` seconds.
    Pulse,
    /// A soft highlight sweeping across, same period.
    Shimmer,
}

/// Phase 0..1 of the skeleton animation, shared by every placeholder so they move in step.
/// Requests the next frame at ~30 fps while something is loading (enough for a soft pulse).
pub fn skeleton_phase(ui: &Ui, fx: &FxTokens) -> f32 {
    if fx.motion.skeleton_low >= 1.0 {
        return 0.0; // reduced motion: static placeholder, no repaints
    }
    ui.ctx().request_repaint_after_secs(1.0 / 30.0);
    let period = f64::from(fx.motion.skeleton_period.max(0.1));
    (ui.input(|i| i.time) / period).fract() as f32
}

/// Paint a loading placeholder in `rect` at animation `phase` 0..1.
pub fn paint_skeleton(painter: &Painter, rect: Rect, radius: CornerRadius, style: SkeletonStyle, phase: f32, fx: &FxTokens) {
    match style {
        SkeletonStyle::Pulse => {
            // cos: 1 at phase 0, `low` at phase 0.5.
            let wave = 0.5 + 0.5 * (std::f32::consts::TAU * phase).cos();
            let opacity = fx.motion.skeleton_low + (1.0 - fx.motion.skeleton_low) * wave;
            painter.rect_filled(rect, radius, fade(fx.skeleton, opacity));
        }
        SkeletonStyle::Shimmer => {
            // The highlight's centre runs from -0.3 to 1.3 so it enters and leaves fully.
            let c = -0.3 + 1.6 * phase;
            let (base, high) = (fx.skeleton, fx.skeleton.blend(fx.skeleton_highlight));
            let stops = [(c - 0.3, base), (c, high), (c + 0.3, base)];
            let gradient = LinearGradient::new(105.0, &stops);
            painter.add(linear_gradient_mesh(painter.ctx(), rect, radius, &gradient, 3));
        }
    }
}

/// Text-line placeholders: `lines` bars, the last one shorter.
pub fn paint_text_skeleton(ui: &Ui, origin: Pos2, width: f32, lines: usize, fx: &FxTokens) {
    let phase = skeleton_phase(ui, fx);
    for i in 0..lines {
        let w = if i + 1 == lines { width * 0.6 } else { width };
        let bar = Rect::from_min_size(origin + vec2(0.0, i as f32 * 18.0), vec2(w, 10.0));
        paint_skeleton(ui.painter(), bar, CornerRadius::same(3), SkeletonStyle::Pulse, phase, fx);
    }
}

/// Cross-fade amount for an image that may still be loading, stable per `id`. Images that
/// were already there on the first frame show at once (no fade when scrolling back).
pub fn arrival(ui: &Ui, id: Id, loaded: bool, fx: &FxTokens) -> f32 {
    ui.ctx().animate_bool_with_time(id.with("arrival"), loaded, fx.motion.crossfade)
}
// endregion: skeleton
