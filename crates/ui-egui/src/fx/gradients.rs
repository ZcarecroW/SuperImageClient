// region: linear
//! Linear gradients on rounded rectangles, the gradient button, gradient and conic borders.

use std::sync::Arc;

use egui::emath::{GuiRounding as _, Rot2, TSTransform};
use egui::epaint::{BandPoint, BandShape, PathShape, PathStroke, RectShape};
use egui::{
    Align2, Color32, Context, CornerRadius, FontId, Galley, Mesh, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
    WidgetInfo, vec2,
};

use super::foundations::{FxTokens, OklabStops, ease_standard, fade, mix_oklab, recolor, rounded_outline, subdivide_closed, tessellator};

/// A CSS-style linear gradient: `angle` in degrees (0 = to top, 90 = to right, 180 = to bottom),
/// stops as `(position 0..=1, colour)`, sorted by position.
#[derive(Clone, Debug)]
pub struct LinearGradient {
    pub angle: f32,
    pub stops: Vec<(f32, Color32)>,
}

impl LinearGradient {
    pub fn new(angle: f32, stops: &[(f32, Color32)]) -> Self {
        Self { angle, stops: stops.to_vec() }
    }

    /// Unit direction of the gradient line on screen (y points down).
    pub fn direction(&self) -> Vec2 {
        let (sin, cos) = self.angle.to_radians().sin_cos();
        vec2(sin, -cos)
    }

    /// Position 0..=1 of `pos` along the gradient line of `rect`, as CSS computes it
    /// (the line is just long enough for the corners to reach 0 and 1).
    pub fn t_at(&self, rect: Rect, pos: Pos2) -> f32 {
        let dir = self.direction();
        let length = (rect.width() * dir.x).abs() + (rect.height() * dir.y).abs();
        (pos - rect.center()).dot(dir) / length.max(f32::EPSILON) + 0.5
    }
}

/// Fill a rounded rectangle with a multi-stop gradient interpolated in OKLab.
///
/// egui only interpolates vertex colours linearly (in gamma space), so the mesh needs vertices
/// wherever the colour bends: the shape is rebuilt as a [`BandShape`] whose samples run along the
/// gradient, with extra samples at every stop and `steps` more between stops. The tessellator
/// adds the anti-aliased edge; [`recolor`] then paints each vertex from its position.
pub fn linear_gradient_mesh(ctx: &Context, rect: Rect, radius: CornerRadius, gradient: &LinearGradient, steps: usize) -> Mesh {
    let rect = rect.round_to_pixels(ctx.pixels_per_point());
    let dir = gradient.direction();
    let angle = dir.y.atan2(dir.x);
    let to_local = Rot2::from_angle(-angle);
    let outline: Vec<Vec2> = rounded_outline(rect, radius).iter().map(|p| to_local * p.to_vec2()).collect();
    if outline.len() < 3 {
        return Mesh::default();
    }

    // Sample positions along the gradient (local x): every outline vertex, every stop, and
    // `steps` points between neighbouring stops so the OKLab curve survives linear interpolation.
    let (min_x, max_x) = outline.iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), p| (lo.min(p.x), hi.max(p.x)));
    let length = (rect.width() * dir.x).abs() + (rect.height() * dir.y).abs();
    let center_x = (to_local * rect.center().to_vec2()).x;
    let x_of = |t: f32| center_x + (t - 0.5) * length;
    // Outline vertices are always kept (dropping one flattens the rounded corner where the
    // gradient leaves the shape); extra samples closer than a quarter pixel to another are not.
    let mut xs: Vec<f32> = outline.iter().map(|p| p.x).collect();
    xs.sort_by(f32::total_cmp);
    xs.dedup_by(|a, b| (*a - *b).abs() < 1e-4);
    let min_gap = 0.25 / ctx.pixels_per_point();
    let mut extra: Vec<f32> = gradient.stops.iter().map(|&(t, _)| x_of(t)).collect();
    for pair in gradient.stops.windows(2) {
        for k in 1..=steps {
            extra.push(x_of(pair[0].0 + (pair[1].0 - pair[0].0) * k as f32 / (steps + 1) as f32));
        }
    }
    extra.sort_by(f32::total_cmp);
    for x in extra {
        let near = xs.binary_search_by(|v| v.total_cmp(&x)).unwrap_or_else(|i| i);
        let clear = |i: usize| xs.get(i).is_none_or(|v| (v - x).abs() >= min_gap);
        if x > min_x && x < max_x && clear(near) && (near == 0 || clear(near - 1)) {
            xs.insert(near, x);
        }
    }

    // The outline is convex: at each x, its vertical extent is the band.
    let points: Vec<BandPoint> = xs
        .iter()
        .map(|&x| {
            let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
            for (i, a) in outline.iter().enumerate() {
                let b = outline[(i + 1) % outline.len()];
                if x < a.x.min(b.x) - 1e-3 || x > a.x.max(b.x) + 1e-3 {
                    continue;
                }
                let ys = if (b.x - a.x).abs() < 1e-4 {
                    [a.y, b.y]
                } else {
                    let y = a.y + (x - a.x) / (b.x - a.x) * (b.y - a.y);
                    [y, y]
                };
                lo = lo.min(ys[0].min(ys[1]));
                hi = hi.max(ys[0].max(ys[1]));
            }
            BandPoint::new(x, lo.min(hi)..=hi.max(lo))
        })
        .collect();

    let mut band = BandShape::filled(points, Color32::WHITE);
    band.angle = angle;
    let mut mesh = Mesh::default();
    tessellator(ctx).tessellate_band(&band, &mut mesh);
    let stops = OklabStops::new(&gradient.stops);
    recolor(&mut mesh, |pos| stops.sample(gradient.t_at(rect, pos)));
    mesh
}

/// The cheap variant for two stops: tessellate egui's own rounded rect and recolour its
/// vertices. Exact for two stops (interpolated in gamma space), wrong for three or more:
/// a straight edge has vertices only at its ends, so middle stops vanish.
pub fn two_stop_gradient_mesh(ctx: &Context, rect: Rect, radius: CornerRadius, gradient: &LinearGradient) -> Mesh {
    let mut mesh = Mesh::default();
    tessellator(ctx).tessellate_rect(&RectShape::filled(rect, radius, Color32::WHITE), &mut mesh);
    let (from, to) = match (gradient.stops.first(), gradient.stops.last()) {
        (Some(&(_, a)), Some(&(_, b))) => (a, b),
        _ => return mesh,
    };
    recolor(&mut mesh, |pos| from.lerp_to_gamma(to, gradient.t_at(rect, pos).clamp(0.0, 1.0)));
    mesh
}
// endregion: linear

// region: button
/// How a button looks this frame. Widgets compute it from their response and animations;
/// previews and tests can paint any state directly.
#[derive(Clone, Copy, Debug, Default)]
pub struct ButtonLook {
    /// 0 = resting, 1 = fully hovered (animated).
    pub hover: f32,
    /// 0 = up, 1 = fully pressed (animated).
    pub press: f32,
    pub focus: bool,
    pub enabled: bool,
}

/// Animate a hover or press flag: fast in, slower out, eased.
pub fn animate_state(ctx: &Context, id: egui::Id, on: bool, time_in: f32, time_out: f32) -> f32 {
    ctx.animate_bool_with_time_and_easing(id, on, if on { time_in } else { time_out }, ease_standard)
}

/// Read the look of a clickable response (hover in 100 ms, out 150 ms, press 80 ms).
pub fn button_look(ui: &Ui, response: &Response, fx: &FxTokens) -> ButtonLook {
    let enabled = ui.is_enabled();
    let m = &fx.motion;
    let hovered = enabled && response.hovered();
    let pressed = enabled && response.is_pointer_button_down_on();
    ButtonLook {
        hover: animate_state(ui.ctx(), response.id.with("hover"), hovered, m.hover_in, m.hover_out),
        press: animate_state(ui.ctx(), response.id.with("press"), pressed, m.press, m.hover_out),
        focus: response.has_focus(),
        enabled,
    }
}

/// Paint the primary gradient button: brand gradient, soft coloured glow on hover, a 1 px top
/// highlight and bottom shade, a text shadow, the focus ring.
pub fn paint_gradient_button(painter: &Painter, rect: Rect, label: Arc<Galley>, look: ButtonLook, fx: &FxTokens) {
    let radius = CornerRadius::same(fx.radius.control);
    let ctx = painter.ctx();
    if look.enabled {
        // Coloured glow: brand middle, grows with hover.
        let glow = fx.brand_glow;
        let glow = egui::Shadow { offset: [0, 2], blur: 18, spread: 0, color: fade(fx.brand[1], glow[0] + (glow[1] - glow[0]) * look.hover) };
        painter.add(glow.as_shape(rect, radius));
        let lift = 0.06 * look.hover - 0.06 * look.press;
        let stops: Vec<(f32, Color32)> = fx
            .brand_stops()
            .iter()
            .map(|&(t, c)| (t, if lift >= 0.0 { mix_oklab(c, Color32::WHITE, lift) } else { mix_oklab(c, Color32::BLACK, -lift) }))
            .collect();
        let gradient = LinearGradient { angle: fx.brand_angle, stops };
        painter.add(linear_gradient_mesh(ctx, rect, radius, &gradient, 6));
        // Bevel: light along the top inside edge, shade along the bottom inside edge.
        let inner = rect.shrink(0.5);
        painter.add(crescent(inner, radius, 1.0, true, fade(Color32::WHITE, 0.22)));
        painter.add(crescent(inner, radius, 1.0, false, fade(Color32::BLACK, 0.18)));
    } else {
        painter.rect(rect, radius, fx.control, Stroke::new(1.0, fx.hairline_strong), StrokeKind::Inside);
    }
    let ink = if look.enabled { fx.ink_on_color } else { fx.ink_faint };
    let text_pos = rect.center() - label.size() / 2.0;
    if look.enabled {
        painter.galley_with_override_text_color(text_pos + vec2(0.0, 1.0), label.clone(), fade(Color32::BLACK, 0.25));
    }
    painter.galley_with_override_text_color(text_pos, label, ink);
    if look.focus {
        let ring = RectShape::stroke(rect.expand(2.0), CornerRadius::same(fx.radius.control + 2), Stroke::new(2.0, fx.focus), StrokeKind::Outside);
        painter.add(ring);
    }
}

/// A thin crescent along the top (or bottom) inside edge of a rounded rect: the shape minus
/// itself moved by `thickness`. Used for bevel highlights and shades.
pub fn crescent(rect: Rect, radius: CornerRadius, thickness: f32, top: bool, color: Color32) -> Shape {
    let segments = 6;
    let r = f32::from(radius.nw.max(radius.ne));
    let outer = super::foundations::rounded_outline_fixed(rect, r, segments);
    let moved = if top { rect.with_min_y(rect.top() + thickness) } else { rect.with_max_y(rect.bottom() - thickness) };
    let inner = super::foundations::rounded_outline_fixed(moved, r, segments);
    // Keep only the half of the ring that faces the edge, so the sides stay clean.
    let mut mesh = Mesh::default();
    let n = outer.len();
    for k in 0..n {
        let next = (k + 1) % n;
        let mid_y = 0.5 * (outer[k].y + outer[next].y);
        if (top && mid_y > rect.center().y) || (!top && mid_y < rect.center().y) {
            continue;
        }
        let base = mesh.vertices.len() as u32;
        for p in [outer[k], outer[next], inner[k], inner[next]] {
            mesh.colored_vertex(p, color);
        }
        mesh.add_triangle(base, base + 1, base + 2);
        mesh.add_triangle(base + 2, base + 1, base + 3);
    }
    Shape::mesh(mesh)
}

/// The primary gradient button ("Generate"). Scales to 97 % while pressed.
pub fn gradient_button(ui: &mut Ui, label: &str, fx: &FxTokens) -> Response {
    let font = FontId::new(13.0, super::typography::semibold());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, fx.ink_on_color);
    let size = vec2(galley.size().x + 32.0, 32.0);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let look = button_look(ui, &response, fx);
    let scale = 1.0 - (1.0 - fx.motion.press_scale) * look.press;
    let transform = TSTransform::from_translation(rect.center().to_vec2())
        * TSTransform::from_scaling(scale)
        * TSTransform::from_translation(-rect.center().to_vec2());
    super::motion::paint_transformed(ui, transform, |ui| paint_gradient_button(ui.painter(), rect, galley, look, fx));
    let enabled = ui.is_enabled();
    response.widget_info(|| WidgetInfo::labeled(egui::Role::Button, enabled, label));
    response
}
// endregion: button

// region: borders
/// A 1 px border whose colour follows a linear gradient (stroke vertices coloured by position).
pub fn gradient_border(rect: Rect, radius: CornerRadius, width: f32, gradient: LinearGradient) -> Shape {
    let points = subdivide_closed(&rounded_outline(rect.shrink(width / 2.0), radius), 6.0);
    let stops = OklabStops::new(&gradient.stops);
    let stroke = PathStroke::new_uv(width, move |_bounds, pos| stops.sample(gradient.t_at(rect, pos)));
    PathShape::closed_line(points, stroke).into()
}

/// A "light-catching" conic border: brightness alternates around the centre between `bright`
/// and `dim`, peaking at `peaks` angles (degrees, 0 = up, clockwise; e.g. `[315.0, 135.0]`
/// lights the top-left and bottom-right corners).
pub fn conic_border(rect: Rect, radius: CornerRadius, width: f32, bright: Color32, dim: Color32, peaks: Vec<f32>) -> Shape {
    let points = subdivide_closed(&rounded_outline(rect.shrink(width / 2.0), radius), 4.0);
    let center = rect.center();
    let aspect = rect.height() / rect.width().max(1.0);
    let stroke = PathStroke::new_uv(width, move |_bounds, pos| {
        // Angle around the centre, measured on a square so corners sit at 45°, 135°, …
        let d = pos - center;
        let angle = (d.x * aspect).atan2(-d.y).to_degrees().rem_euclid(360.0);
        let nearest = peaks
            .iter()
            .map(|p| {
                let diff = (angle - p).rem_euclid(360.0);
                diff.min(360.0 - diff)
            })
            .fold(180.0_f32, f32::min);
        // Smooth falloff over 90° on either side of a peak.
        let k = (1.0 - nearest / 90.0).clamp(0.0, 1.0);
        let k = k * k * (3.0 - 2.0 * k);
        dim.lerp_to_gamma(bright, k)
    });
    PathShape::closed_line(points, stroke).into()
}

/// A card with a conic light-catching rim: fill, rim, and a faint sheen across the top.
pub fn paint_rim_card(painter: &Painter, rect: Rect, fx: &FxTokens) {
    let radius = CornerRadius::same(fx.radius.card);
    painter.rect_filled(rect, radius, fx.raised);
    let sheen = LinearGradient::new(180.0, &[(0.0, fx.sheen), (0.35, fade(fx.sheen, 0.0))]);
    painter.add(linear_gradient_mesh(painter.ctx(), rect, radius, &sheen, 2));
    painter.add(conic_border(rect, radius, 1.0, fx.rim_bright, fx.rim_dim, vec![315.0, 135.0]));
}

/// Label helper for previews: text centred in `rect`.
pub fn caption(painter: &Painter, rect: Rect, text: &str, color: Color32) {
    painter.text(rect.center(), Align2::CENTER_CENTER, text, FontId::proportional(12.0), color);
}
// endregion: borders
