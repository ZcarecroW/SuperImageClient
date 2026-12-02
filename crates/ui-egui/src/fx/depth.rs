// region: glow
//! Glows, layered shadows, a faked inner shadow and the bevelled button.

use std::sync::Arc;

use egui::emath::TSTransform;
use egui::epaint::RectShape;
use egui::{
    Color32, ColorImage, Context, CornerRadius, FontId, Galley, Id, Mesh, Painter, Pos2, Rect, Response, Sense, Shadow, Stroke, StrokeKind,
    TextureHandle, TextureOptions, Ui, Vec2, WidgetInfo, pos2, vec2,
};

use super::foundations::{FxTokens, fade, ring_mesh, rounded_outline_fixed};
use super::gradients::{ButtonLook, button_look, crescent};

/// Falloff of a soft glow: 1 at the centre, 0 at the edge with a flat tangent (no visible rim).
/// `(1 - r²)²` keeps a broad body; steeper curves read as a spot, not as light.
pub fn glow_falloff(r: f32) -> f32 {
    let x = (1.0 - r * r).max(0.0);
    x * x
}

/// Elliptical radial glow as a mesh: a centre vertex and `rings` rings of `segments` vertices.
/// `color` is the peak (premultiplied); alpha falls off with [`glow_falloff`].
/// Colours are interpolated in gamma space between rings, so use ≥ 10 rings.
pub fn radial_glow_mesh(center: Pos2, radii: Vec2, color: Color32, rings: usize, segments: usize) -> Mesh {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, color);
    for ring in 1..=rings {
        // Rings closer together near the centre, where the falloff bends most.
        let r = (ring as f32 / rings as f32).powf(0.8);
        let c = fade(color, glow_falloff(r));
        for s in 0..segments {
            let a = std::f32::consts::TAU * s as f32 / segments as f32;
            mesh.colored_vertex(center + vec2(a.cos() * radii.x, a.sin() * radii.y) * r, c);
        }
    }
    let seg = segments as u32;
    for s in 0..seg {
        mesh.add_triangle(0, 1 + s, 1 + (s + 1) % seg);
    }
    for ring in 1..rings as u32 {
        let (inner, outer) = (1 + (ring - 1) * seg, 1 + ring * seg);
        for s in 0..seg {
            let n = (s + 1) % seg;
            mesh.add_triangle(inner + s, outer + s, inner + n);
            mesh.add_triangle(inner + n, outer + s, outer + n);
        }
    }
    mesh
}

/// The same glow rendered once by tiny-skia into a small texture (exact falloff, any
/// colour space), to be stretched over any rect with linear filtering.
pub fn radial_glow_image(size: [u32; 2], color: Color32) -> Option<ColorImage> {
    use tiny_skia::{Color, GradientStop, Paint, Pixmap, Point, RadialGradient, Rect as SkRect, SpreadMode, Transform};
    let [w, h] = size;
    let mut pixmap = Pixmap::new(w, h)?;
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    let stops = (0..=12)
        .map(|i| {
            let t = i as f32 / 12.0;
            let alpha = (f32::from(a) * glow_falloff(t)).round() as u8;
            GradientStop::new(t, Color::from_rgba8(r, g, b, alpha))
        })
        .collect();
    // A circle of radius 1 at the origin, scaled to the ellipse that touches the edges.
    let transform = Transform::from_row(w as f32 / 2.0, 0.0, 0.0, h as f32 / 2.0, w as f32 / 2.0, h as f32 / 2.0);
    let shader = RadialGradient::new(Point::zero(), 0.0, Point::zero(), 1.0, stops, SpreadMode::Pad, transform)?;
    let paint = Paint { shader, ..Paint::default() };
    pixmap.fill_rect(SkRect::from_xywh(0.0, 0.0, w as f32, h as f32)?, &paint, Transform::identity(), None);
    Some(ColorImage::from_rgba_premultiplied([w as usize, h as usize], pixmap.data()))
}

/// Upload a texture once and keep it in egui's temp memory under `id`; `version` changes
/// (e.g. a hash of the colours) rebuild it.
pub fn cached_texture(ctx: &Context, id: Id, version: u64, make: impl FnOnce() -> Option<ColorImage>) -> Option<TextureHandle> {
    if let Some((v, handle)) = ctx.data(|d| d.get_temp::<(u64, TextureHandle)>(id))
        && v == version
    {
        return Some(handle);
    }
    let handle = ctx.load_texture(format!("{id:?}"), make()?, TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, (version, handle.clone())));
    Some(handle)
}

/// Ambient glow across the top of a panel: a wide, flat ellipse centred on the top edge,
/// clipped to the panel. Texture variant (recommended).
pub fn panel_ambient_glow(painter: &Painter, panel: Rect, fx: &FxTokens) {
    let color = fx.ambient;
    let version = u64::from(u32::from_be_bytes(color.to_array()));
    let Some(texture) = cached_texture(painter.ctx(), Id::unique("fx-ambient-glow"), version, || radial_glow_image([128, 64], color)) else {
        return;
    };
    let glow = Rect::from_center_size(pos2(panel.center().x, panel.top()), vec2(panel.width() * 1.2, 280.0));
    let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
    painter.with_clip_rect(panel.intersect(painter.clip_rect())).image(texture.id(), glow, uv, Color32::WHITE);
}

/// Mesh variant of [`panel_ambient_glow`]: no texture, ~600 vertices.
pub fn panel_ambient_glow_mesh(painter: &Painter, panel: Rect, fx: &FxTokens) {
    let mesh = radial_glow_mesh(pos2(panel.center().x, panel.top()), vec2(panel.width() * 0.6, 140.0), fx.ambient, 14, 48);
    painter.with_clip_rect(panel.intersect(painter.clip_rect())).add(mesh);
}
// endregion: glow

// region: shadows
/// Paint stacked shadows under a rounded rect (back to front). egui's [`Shadow`] is one layer
/// with a linear falloff; two or three layers read as a soft, natural elevation.
pub fn paint_shadows(painter: &Painter, rect: Rect, radius: CornerRadius, layers: &[Shadow]) {
    for layer in layers {
        painter.add(layer.as_shape(rect, radius));
    }
}

/// Lerp between two stacks of shadows (hover lift).
pub fn lerp_shadows<const N: usize>(from: &[Shadow; N], to: &[Shadow; N], t: f32) -> [Shadow; N] {
    let lerp_i8 = |a: i8, b: i8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as i8;
    let lerp_u8 = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round() as u8;
    std::array::from_fn(|i| Shadow {
        offset: [lerp_i8(from[i].offset[0], to[i].offset[0]), lerp_i8(from[i].offset[1], to[i].offset[1])],
        blur: lerp_u8(from[i].blur, to[i].blur),
        spread: lerp_u8(from[i].spread, to[i].spread),
        color: from[i].color.lerp_to_gamma(to[i].color, t),
    })
}

/// A surface at an elevation: shadows, fill, hairline.
pub fn paint_surface(painter: &Painter, rect: Rect, radius: CornerRadius, shadows: &[Shadow], fx: &FxTokens) {
    paint_shadows(painter, rect, radius, shadows);
    painter.rect(rect, radius, fx.raised, Stroke::new(1.0, fx.hairline_strong), StrokeKind::Inside);
}

/// A coloured glow around a shape: a shadow with no offset, tinted.
pub fn color_glow(rect: Rect, radius: CornerRadius, color: Color32, blur: u8, spread: u8) -> RectShape {
    Shadow { offset: [0, 0], blur, spread, color }.as_shape(rect, radius)
}

/// Faked inner shadow (egui has none): rings from the edge inwards, `color` at the edge, 35 %
/// at a third of `depth`, transparent at `depth` (a roughly exponential falloff; a single
/// linear ring reads as a grey border). `offset_y` > 0 makes the top edge deeper (a pressed well).
pub fn inner_shadow(rect: Rect, radius: f32, depth: f32, offset_y: f32, color: Color32) -> Mesh {
    let segments = 8;
    let depth = depth.max(0.5);
    let inset = |d: f32| {
        let inner = Rect::from_min_max(rect.min + vec2(d, d + offset_y * d / depth), rect.max - vec2(d, (d - offset_y * d / depth).max(0.0)));
        rounded_outline_fixed(inner, (radius - d).max(radius * 0.5), segments)
    };
    let (edge, mid, inner) = (rounded_outline_fixed(rect, radius, segments), inset(depth * 0.33), inset(depth));
    let mut mesh = ring_mesh(&edge, &mid, color, fade(color, 0.35));
    mesh.append(ring_mesh(&mid, &inner, fade(color, 0.35), Color32::TRANSPARENT));
    mesh
}
// endregion: shadows

// region: bevel
/// Paint a bevelled control (Raycast recipe): drop shadow, fill, 1 px outer ring, 1 px inset
/// highlight along the top, 1 px inset shade along the bottom, then the label.
pub fn paint_bevel_button(painter: &Painter, rect: Rect, label: Arc<Galley>, look: ButtonLook, fx: &FxTokens) {
    let radius = CornerRadius::same(fx.radius.control);
    let bevel = fx.bevel;
    painter.add(bevel.drop.as_shape(rect, radius));
    let fill = fx.control.lerp_to_gamma(fx.control_hover, look.hover);
    let fill = if look.press > 0.0 { fill.lerp_to_gamma(fx.sunken, 0.35 * look.press) } else { fill };
    painter.rect(rect, radius, fill, Stroke::new(1.0, bevel.ring), StrokeKind::Outside);
    // The highlight fades while pressed: a pressed key is not lit from above.
    painter.add(crescent(rect, radius, 1.0, true, fade(bevel.top_highlight, 1.0 - look.press)));
    painter.add(crescent(rect, radius, 1.0, false, bevel.bottom_shade));
    let ink = if look.enabled { fx.ink } else { fx.ink_faint };
    painter.galley_with_override_text_color(rect.center() - label.size() / 2.0, label, ink);
    if look.focus {
        painter.rect_stroke(rect.expand(3.0), CornerRadius::same(fx.radius.control + 3), Stroke::new(2.0, fx.focus), StrokeKind::Outside);
    }
}

/// The bevelled secondary button.
pub fn bevel_button(ui: &mut Ui, label: &str, fx: &FxTokens) -> Response {
    let font = FontId::new(13.0, super::typography::medium());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, fx.ink);
    let (rect, response) = ui.allocate_exact_size(vec2(galley.size().x + 28.0, 30.0), Sense::click());
    let look = button_look(ui, &response, fx);
    let scale = 1.0 - (1.0 - fx.motion.press_scale) * look.press;
    let c = rect.center().to_vec2();
    let transform = TSTransform::from_translation(c) * TSTransform::from_scaling(scale) * TSTransform::from_translation(-c);
    super::motion::paint_transformed(ui, transform, |ui| paint_bevel_button(ui.painter(), rect, galley, look, fx));
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, label));
    response
}
// endregion: bevel
