// region: tokens
//! Effect tokens, colour maths, easing and mesh helpers shared by every recipe.

use egui::epaint::{RoundedRect, Tessellator, tessellator::path};
use egui::{Color32, Context, CornerRadius, Mesh, Pos2, Rect, Shadow, Vec2};

/// `0xRRGGBB` plus straight alpha 0..=255, premultiplied for egui.
pub const fn rgba(hex: u32, alpha: u8) -> Color32 {
    let [_, r, g, b] = hex.to_be_bytes();
    Color32::from_rgba_unmultiplied_const(r, g, b, alpha)
}

/// `0xRRGGBB`, opaque.
pub const fn rgb(hex: u32) -> Color32 {
    rgba(hex, 255)
}

/// Straight alpha from a percentage: `pct(5)` = 13 (5 % of 255, rounded).
pub const fn pct(percent: u32) -> u8 {
    ((percent * 255 + 50) / 100) as u8
}

/// The bevel of a raised control (Raycast's button recipe).
#[derive(Clone, Copy, Debug)]
pub struct Bevel {
    /// 1 px inset highlight along the top edge.
    pub top_highlight: Color32,
    /// 1 px ring just outside the edge.
    pub ring: Color32,
    /// 1 px inset shade along the bottom edge.
    pub bottom_shade: Color32,
    /// The small drop shadow under the control.
    pub drop: Shadow,
}

/// Stacked shadows per elevation level (paint them in order).
#[derive(Clone, Copy, Debug)]
pub struct Elevation {
    pub card: [Shadow; 2],
    pub card_hover: [Shadow; 2],
    pub popover: [Shadow; 3],
    pub dialog: [Shadow; 3],
}

/// Corner radii, in points.
#[derive(Clone, Copy, Debug)]
pub struct Radii {
    /// Buttons, fields, chips.
    pub control: u8,
    /// Cards, image tiles.
    pub card: u8,
    /// Popovers, menus, dialogs, toasts.
    pub popover: u8,
}

/// Durations in seconds and motion amounts. [`Motion::reduced`] zeroes them.
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    /// Hover highlight fading in.
    pub hover_in: f32,
    /// Hover highlight fading out.
    pub hover_out: f32,
    /// Press feedback.
    pub press: f32,
    /// Popover or menu opening.
    pub popover: f32,
    /// Dialogs, accordions, toasts, page changes (250–450 ms).
    pub reveal: f32,
    /// A new image fading in over its placeholder.
    pub crossfade: f32,
    /// One skeleton pulse, in and out.
    pub skeleton_period: f32,
    /// Lowest opacity of the skeleton pulse (1.0 = no pulse).
    pub skeleton_low: f32,
    /// Scale of a pressed control.
    pub press_scale: f32,
    /// Scale a popover grows from.
    pub popover_scale: f32,
    /// Distance a page or toast travels while it appears, in points.
    pub shift: f32,
}

impl Motion {
    pub const STANDARD: Self = Self {
        hover_in: 0.10,
        hover_out: 0.15,
        press: 0.08,
        popover: 0.20,
        reveal: 0.35,
        crossfade: 0.25,
        skeleton_period: 2.0,
        skeleton_low: 0.5,
        press_scale: 0.97,
        popover_scale: 0.96,
        shift: 8.0,
    };

    /// "Reduce motion": every change is immediate, nothing moves or pulses.
    pub fn reduced(self) -> Self {
        Self {
            hover_in: 0.0,
            hover_out: 0.0,
            press: 0.0,
            popover: 0.0,
            reveal: 0.0,
            crossfade: 0.0,
            skeleton_low: 1.0,
            press_scale: 1.0,
            popover_scale: 1.0,
            shift: 0.0,
            ..self
        }
    }

    pub fn is_reduced(&self) -> bool {
        self.reveal == 0.0
    }
}

/// Every colour and number the effect recipes use. Widgets never write a literal.
#[derive(Clone, Debug)]
pub struct FxTokens {
    pub dark: bool,
    /// Behind everything.
    pub page: Color32,
    /// Docked panels.
    pub panel: Color32,
    /// Cards, popovers, dialogs.
    pub raised: Color32,
    /// Wells, image slots.
    pub sunken: Color32,
    /// Resting fill of secondary controls.
    pub control: Color32,
    pub control_hover: Color32,
    pub ink: Color32,
    pub ink_muted: Color32,
    pub ink_faint: Color32,
    /// Text on the brand gradient and on image scrims.
    pub ink_on_color: Color32,
    /// Hairlines between and around surfaces (white 6 % in dark mode).
    pub hairline: Color32,
    pub hairline_strong: Color32,
    pub focus: Color32,
    /// Selection rings and checked marks.
    pub accent: Color32,
    /// The primary gradient, first to last stop (Generate button, chart lines).
    pub brand: [Color32; 3],
    /// CSS angle of the brand gradient (0 = to top, 90 = to right, 135 = to bottom right).
    pub brand_angle: f32,
    /// Alpha of the coloured glow under the gradient button: at rest, hovered.
    pub brand_glow: [f32; 2],
    /// Ambient glow at the top of a panel (alpha ≤ 11 %).
    pub ambient: Color32,
    /// Sheen at the top of a raised surface.
    pub sheen: Color32,
    /// Light-catching border, bright and dim stop.
    pub rim_bright: Color32,
    pub rim_dim: Color32,
    /// Darkest point of a text scrim on images (black 85 %).
    pub scrim: Color32,
    /// Dimmer behind a modal or the lightbox.
    pub backdrop: Color32,
    pub skeleton: Color32,
    pub skeleton_highlight: Color32,
    pub good: Color32,
    pub bad: Color32,
    pub bevel: Bevel,
    pub elevation: Elevation,
    pub radius: Radii,
    pub motion: Motion,
}

const fn shadow(y: i8, blur: u8, color: Color32) -> Shadow {
    Shadow { offset: [0, y], blur, spread: 0, color }
}

impl FxTokens {
    pub fn dark() -> Self {
        let black = |p| rgba(0x000000, pct(p));
        let white = |p| rgba(0xffffff, pct(p));
        Self {
            dark: true,
            page: rgb(0x0b0b0d),
            panel: rgb(0x111114),
            raised: rgb(0x18181c),
            sunken: rgb(0x08080a),
            control: rgb(0x1f1f24),
            control_hover: rgb(0x26262c),
            ink: rgb(0xf2f1ee),
            ink_muted: rgba(0xf2f1ee, pct(62)),
            ink_faint: rgba(0xf2f1ee, pct(42)),
            ink_on_color: rgb(0xffffff),
            hairline: white(6),
            hairline_strong: white(10),
            focus: rgb(0x7aa7ff),
            accent: rgb(0x6d8bff),
            brand: [rgb(0xb539c8), rgb(0x7155fa), rgb(0x3b63fb)],
            brand_angle: 135.0,
            brand_glow: [0.18, 0.40],
            ambient: rgba(0x7155fa, pct(11)),
            sheen: white(4),
            rim_bright: white(35),
            rim_dim: white(5),
            scrim: black(85),
            backdrop: black(72),
            skeleton: white(7),
            skeleton_highlight: white(12),
            good: rgb(0x4ade80),
            bad: rgb(0xf87171),
            bevel: Bevel { top_highlight: white(5), ring: white(25), bottom_shade: black(20), drop: shadow(1, 2, black(28)) },
            elevation: Elevation {
                card: [shadow(1, 2, black(30)), shadow(4, 12, black(22))],
                card_hover: [shadow(2, 4, black(32)), shadow(10, 28, black(30))],
                popover: [shadow(1, 2, black(30)), shadow(6, 16, black(30)), shadow(16, 40, black(30))],
                dialog: [shadow(2, 4, black(30)), shadow(12, 32, black(35)), shadow(32, 72, black(40))],
            },
            radius: Radii { control: 6, card: 8, popover: 12 },
            motion: Motion::STANDARD,
        }
    }

    pub fn light() -> Self {
        let black = |p| rgba(0x000000, pct(p));
        let white = |p| rgba(0xffffff, pct(p));
        Self {
            dark: false,
            page: rgb(0xf4f4f2),
            panel: rgb(0xfbfbfa),
            raised: rgb(0xffffff),
            sunken: rgb(0xeeeeec),
            control: rgb(0xffffff),
            control_hover: rgb(0xf6f6f4),
            ink: rgb(0x16171a),
            ink_muted: rgba(0x16171a, pct(64)),
            ink_faint: rgba(0x16171a, pct(46)),
            ink_on_color: rgb(0xffffff),
            hairline: black(8),
            hairline_strong: black(12),
            focus: rgb(0x2f6bff),
            accent: rgb(0x4f5df5),
            brand: [rgb(0xb539c8), rgb(0x7155fa), rgb(0x3b63fb)],
            brand_angle: 135.0,
            brand_glow: [0.12, 0.26],
            ambient: rgba(0x7155fa, pct(8)),
            sheen: white(60),
            // On white, light cannot catch an edge: the rim becomes a hairline that is a little
            // stronger on the lit corners.
            rim_bright: black(13),
            rim_dim: black(6),
            scrim: black(85),
            backdrop: black(45),
            skeleton: black(6),
            skeleton_highlight: black(3),
            good: rgb(0x15803d),
            bad: rgb(0xb91c1c),
            bevel: Bevel { top_highlight: white(80), ring: black(12), bottom_shade: black(6), drop: shadow(1, 2, black(10)) },
            elevation: Elevation {
                card: [shadow(1, 2, black(6)), shadow(4, 12, black(6))],
                card_hover: [shadow(2, 4, black(7)), shadow(10, 28, black(10))],
                popover: [shadow(1, 2, black(6)), shadow(6, 16, black(8)), shadow(16, 40, black(10))],
                dialog: [shadow(2, 4, black(6)), shadow(12, 32, black(10)), shadow(32, 72, black(14))],
            },
            radius: Radii { control: 6, card: 8, popover: 12 },
            motion: Motion::STANDARD,
        }
    }

    pub fn for_theme(theme: egui::Theme) -> Self {
        match theme {
            egui::Theme::Dark => Self::dark(),
            egui::Theme::Light => Self::light(),
        }
    }

    pub fn with_reduced_motion(mut self, reduce: bool) -> Self {
        if reduce {
            self.motion = self.motion.reduced();
        }
        self
    }

    /// Brand gradient stops, evenly spaced.
    pub fn brand_stops(&self) -> [(f32, Color32); 3] {
        [(0.0, self.brand[0]), (0.5, self.brand[1]), (1.0, self.brand[2])]
    }
}
// endregion: tokens

// region: color
/// A colour in OKLab with straight alpha: `[L, a, b, alpha]`.
pub type Oklab = [f32; 4];

fn srgb_to_linear(c: u8) -> f32 {
    egui::ecolor::linear_f32_from_gamma_u8(c)
}

fn linear_to_srgb(l: f32) -> u8 {
    egui::ecolor::gamma_u8_from_linear_f32(l)
}

/// `Color32` (premultiplied sRGB) to OKLab with straight alpha.
pub fn to_oklab(color: Color32) -> Oklab {
    let [r, g, b, a] = color.to_srgba_unmultiplied();
    let (r, g, b) = (srgb_to_linear(r), srgb_to_linear(g), srgb_to_linear(b));
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
        f32::from(a) / 255.0,
    ]
}

/// OKLab with straight alpha back to a premultiplied `Color32` (out-of-gamut values clip).
pub fn from_oklab([l, a, b, alpha]: Oklab) -> Color32 {
    let l_ = (l + 0.396_337_78 * a + 0.215_803_76 * b).powi(3);
    let m_ = (l - 0.105_561_346 * a - 0.063_854_17 * b).powi(3);
    let s_ = (l - 0.089_484_18 * a - 1.291_485_5 * b).powi(3);
    let r = 4.076_741_7 * l_ - 3.307_711_6 * m_ + 0.230_969_94 * s_;
    let g = -1.268_438 * l_ + 2.609_757_4 * m_ - 0.341_319_38 * s_;
    let b = -0.004_196_086_3 * l_ - 0.703_418_6 * m_ + 1.707_614_7 * s_;
    let alpha = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgba_unmultiplied(linear_to_srgb(r), linear_to_srgb(g), linear_to_srgb(b), alpha)
}

/// Gradient stops converted to OKLab once (premultiplied by alpha: `[L·α, a·α, b·α, α]`), so a
/// mesh can sample hundreds of vertices without converting the stops again for each one.
#[derive(Clone, Debug, Default)]
pub struct OklabStops(Vec<(f32, [f32; 4])>);

impl OklabStops {
    /// `stops` sorted by position; positions may lie outside 0..=1.
    pub fn new(stops: &[(f32, Color32)]) -> Self {
        Self(
            stops
                .iter()
                .map(|&(t, c)| {
                    let [l, a, b, alpha] = to_oklab(c);
                    (t, [l * alpha, a * alpha, b * alpha, alpha])
                })
                .collect(),
        )
    }

    /// Colour at `t`; before the first or after the last stop it clamps.
    /// A fully transparent stop takes the hue of its neighbour (CSS premultiplied interpolation).
    pub fn sample(&self, t: f32) -> Color32 {
        let Some(&(first_t, first)) = self.0.first() else { return Color32::TRANSPARENT };
        let mut p = first;
        if t > first_t {
            p = self.0.last().map_or(first, |&(_, c)| c);
            for pair in self.0.windows(2) {
                let ((t0, c0), (t1, c1)) = (pair[0], pair[1]);
                if t <= t1 {
                    let k = ((t - t0) / (t1 - t0).max(f32::EPSILON)).clamp(0.0, 1.0);
                    p = std::array::from_fn(|i| c0[i] + (c1[i] - c0[i]) * k);
                    break;
                }
            }
        }
        if p[3] <= 0.0 {
            return Color32::TRANSPARENT;
        }
        from_oklab([p[0] / p[3], p[1] / p[3], p[2] / p[3], p[3]])
    }
}

/// Mix two colours in OKLab, premultiplied by alpha, so a fade to `TRANSPARENT` keeps its hue.
pub fn mix_oklab(from: Color32, to: Color32, t: f32) -> Color32 {
    OklabStops::new(&[(0.0, from), (1.0, to)]).sample(t)
}

/// Colour at `t` along sorted `(position, colour)` stops, interpolated in OKLab (one-off use;
/// for many samples build an [`OklabStops`] once).
pub fn sample_stops(stops: &[(f32, Color32)], t: f32) -> Color32 {
    OklabStops::new(stops).sample(t)
}

/// The same colour with its alpha multiplied by `factor` (premultiplied-safe).
pub fn fade(color: Color32, factor: f32) -> Color32 {
    color.gamma_multiply(factor.clamp(0.0, 1.0))
}
// endregion: color

// region: easing
/// CSS `cubic-bezier(x1, y1, x2, y2)` evaluated at `t` (Newton steps, then bisection).
pub fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let bez = |a: f32, b: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    let slope = |a: f32, b: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * a + 6.0 * u * s * (b - a) + 3.0 * s * s * (1.0 - b)
    };
    let mut s = t;
    for _ in 0..6 {
        let err = bez(x1, x2, s) - t;
        let d = slope(x1, x2, s);
        if err.abs() < 1e-5 || d.abs() < 1e-6 {
            break;
        }
        s = (s - err / d).clamp(0.0, 1.0);
    }
    if (bez(x1, x2, s) - t).abs() > 1e-4 {
        let (mut lo, mut hi) = (0.0, 1.0);
        for _ in 0..24 {
            s = 0.5 * (lo + hi);
            if bez(x1, x2, s) < t { lo = s } else { hi = s }
        }
    }
    bez(y1, y2, s)
}

/// `cubic-bezier(.16, 1, .3, 1)`: the strong ease-out of Linear, Raycast and Vercel reveals.
/// A plain `fn`, so it fits `animate_bool_with_time_and_easing(.., easing: fn(f32) -> f32)`.
pub fn ease_out_strong(t: f32) -> f32 {
    cubic_bezier(0.16, 1.0, 0.3, 1.0, t)
}

/// `cubic-bezier(.2, 0, 0, 1)`: the standard ease for hover, press and small moves.
pub fn ease_standard(t: f32) -> f32 {
    cubic_bezier(0.2, 0.0, 0.0, 1.0, t)
}
// endregion: easing

// region: mesh
/// A tessellator for this frame's pixel density and egui's anti-aliasing settings.
pub fn tessellator(ctx: &Context) -> Tessellator {
    let options = ctx.tessellation_options(|o| *o);
    // The font texture size only matters for text; prepared discs only speed up circles.
    Tessellator::new(ctx.pixels_per_point(), options, [1, 1], Vec::new())
}

/// Recolour a mesh tessellated with a WHITE fill: each vertex takes `color_at(pos)`, scaled by
/// its coverage (the anti-aliasing fringe has alpha 0, the inside 255).
pub fn recolor(mesh: &mut Mesh, color_at: impl Fn(Pos2) -> Color32) {
    for v in &mut mesh.vertices {
        let coverage = f32::from(v.color.a()) / 255.0;
        v.color = color_at(v.pos).gamma_multiply(coverage);
    }
}

/// The outline of a rounded rectangle as egui tessellates it (clockwise, no duplicate points).
pub fn rounded_outline(rect: Rect, radius: CornerRadius) -> Vec<Pos2> {
    let mut points = Vec::new();
    path::rounded_rectangle(&mut points, RoundedRect::new(rect, radius));
    points
}

/// A rounded-rectangle outline with exactly `4 * (segments + 1)` points, whatever the radius,
/// so two outlines can be stitched into a ring.
pub fn rounded_outline_fixed(rect: Rect, radius: f32, segments: usize) -> Vec<Pos2> {
    let r = radius.clamp(0.0, 0.5 * rect.width().min(rect.height()));
    let centers = [
        (Pos2::new(rect.right() - r, rect.bottom() - r), 0.0),
        (Pos2::new(rect.left() + r, rect.bottom() - r), 1.0),
        (Pos2::new(rect.left() + r, rect.top() + r), 2.0),
        (Pos2::new(rect.right() - r, rect.top() + r), 3.0),
    ];
    let mut points = Vec::with_capacity(4 * (segments + 1));
    for (center, quadrant) in centers {
        for i in 0..=segments {
            let angle = (quadrant + i as f32 / segments.max(1) as f32) * std::f32::consts::FRAC_PI_2;
            points.push(center + r * Vec2::angled(angle));
        }
    }
    points
}

/// Stitch two closed outlines with the same number of points into a ring of triangles,
/// coloured `outer_color` on `outer` and `inner_color` on `inner`.
pub fn ring_mesh(outer: &[Pos2], inner: &[Pos2], outer_color: Color32, inner_color: Color32) -> Mesh {
    let mut mesh = Mesh::default();
    let n = outer.len().min(inner.len()) as u32;
    mesh.reserve_vertices(2 * n as usize);
    mesh.reserve_triangles(2 * n as usize);
    for (o, i) in outer.iter().zip(inner) {
        mesh.colored_vertex(*o, outer_color);
        mesh.colored_vertex(*i, inner_color);
    }
    for k in 0..n {
        let next = (k + 1) % n;
        let (o0, i0, o1, i1) = (2 * k, 2 * k + 1, 2 * next, 2 * next + 1);
        mesh.add_triangle(o0, o1, i0);
        mesh.add_triangle(i0, o1, i1);
    }
    mesh
}

/// Insert points so no segment of the closed outline is longer than `max_len`
/// (vertex colours only change at vertices).
pub fn subdivide_closed(points: &[Pos2], max_len: f32) -> Vec<Pos2> {
    let mut out = Vec::with_capacity(points.len() * 2);
    for (i, &a) in points.iter().enumerate() {
        let b = points[(i + 1) % points.len()];
        let steps = ((a.distance(b) / max_len.max(0.5)).ceil() as usize).max(1);
        for s in 0..steps {
            out.push(a.lerp(b, s as f32 / steps as f32));
        }
    }
    out
}
// endregion: mesh
