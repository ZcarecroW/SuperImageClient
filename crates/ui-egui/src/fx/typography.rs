// region: fonts
//! The app registers its faces in `theme::install_fonts`; these names point at its families.
//! Variable fonts (Inter, Geist) with weights through variation coordinates, a type scale
//! with tracking, and aligned figures.

use std::sync::Arc;

use egui::epaint::text::VariationCoords;
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Galley, Painter, Pos2, Ui, vec2};

/// The interface faces, as bytes (embed with `include_bytes!`, OFL text next to them).
pub struct Faces {
    /// Inter Variable (axes `opsz` 14–32, `wght` 100–900) or Geist Variable (`wght`).
    pub sans: &'static [u8],
    /// Geist Mono Variable (`wght`), for code, seeds, hashes and HUD labels.
    pub mono: &'static [u8],
}

/// Weights used by the type scale (Linear's choice: 400 text, 510 medium, 590 semibold).
pub const WEIGHT_REGULAR: f32 = 400.0;
pub const WEIGHT_MEDIUM: f32 = 510.0;
pub const WEIGHT_SEMIBOLD: f32 = 590.0;

pub fn medium() -> FontFamily {
    crate::theme::medium()
}

pub fn semibold() -> FontFamily {
    crate::theme::semibold()
}

/// Monospace at weight 500, for capitalised HUD labels.
pub fn mono_medium() -> FontFamily {
    crate::theme::hud()
}

fn face(bytes: &'static [u8], coords: &[(&[u8; 4], f32)]) -> Arc<FontData> {
    let tweak = FontTweak { coords: VariationCoords::new(coords.iter().copied()), ..FontTweak::default() };
    Arc::new(FontData::from_static(bytes).tweak(tweak))
}

/// Register one variable file several times with different `wght` coordinates, as named
/// families, egui's own faces kept behind as fallback. Call once at startup.
pub fn install_fonts(ctx: &egui::Context, faces: &Faces) {
    let mut fonts = FontDefinitions::default();
    let fallback_sans = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let fallback_mono = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let entries: [(&str, Arc<FontData>, FontFamily, &Vec<String>); 5] = [
        ("sans-400", face(faces.sans, &[(b"wght", WEIGHT_REGULAR)]), FontFamily::Proportional, &fallback_sans),
        ("sans-510", face(faces.sans, &[(b"wght", WEIGHT_MEDIUM)]), medium(), &fallback_sans),
        ("sans-590", face(faces.sans, &[(b"wght", WEIGHT_SEMIBOLD)]), semibold(), &fallback_sans),
        ("mono-400", face(faces.mono, &[(b"wght", WEIGHT_REGULAR)]), FontFamily::Monospace, &fallback_mono),
        ("mono-500", face(faces.mono, &[(b"wght", 500.0)]), mono_medium(), &fallback_mono),
    ];
    for (name, data, family, fallback) in entries {
        fonts.font_data.insert(name.to_owned(), data);
        let mut stack = vec![name.to_owned()];
        stack.extend(fallback.iter().cloned());
        fonts.families.insert(family, stack);
    }
    ctx.set_fonts(fonts);
}
// endregion: fonts

// region: scale
/// One step of the type scale.
#[derive(Clone, Copy, Debug)]
pub struct TypeStep {
    pub size: f32,
    /// Line height in points.
    pub line: f32,
    /// Letter spacing in em (negative = tighter).
    pub tracking: f32,
    pub family: fn() -> FontFamily,
}

fn proportional() -> FontFamily {
    FontFamily::Proportional
}

/// A compact desktop scale: 11 / 12 / 13 / 15 / 18 / 24, tighter as it grows.
#[derive(Clone, Copy, Debug)]
pub struct TypeScale {
    pub caption: TypeStep,
    pub label: TypeStep,
    pub body: TypeStep,
    pub title: TypeStep,
    pub heading: TypeStep,
    pub display: TypeStep,
    /// Capitalised labels in the mono face, widely tracked.
    pub hud: TypeStep,
}

impl TypeScale {
    pub const COMPACT: Self = Self {
        caption: TypeStep { size: 11.0, line: 16.0, tracking: 0.005, family: proportional },
        label: TypeStep { size: 12.0, line: 16.0, tracking: 0.0, family: medium },
        body: TypeStep { size: 13.0, line: 20.0, tracking: -0.01, family: proportional },
        title: TypeStep { size: 15.0, line: 20.0, tracking: -0.012, family: semibold },
        heading: TypeStep { size: 18.0, line: 24.0, tracking: -0.018, family: semibold },
        display: TypeStep { size: 24.0, line: 30.0, tracking: -0.022, family: semibold },
        hud: TypeStep { size: 10.5, line: 14.0, tracking: 0.08, family: mono_medium },
    };
}

/// A text format for one step: size, weight family, tracking in points, line height.
pub fn format(step: TypeStep, color: Color32) -> TextFormat {
    TextFormat {
        font_id: FontId::new(step.size, (step.family)()),
        extra_letter_spacing: step.tracking * step.size,
        line_height: Some(step.line),
        color,
        ..TextFormat::default()
    }
}

/// Lay out `text` in a step of the scale (wrapping at `wrap_width`, or not when infinite).
pub fn layout(painter: &Painter, text: &str, step: TypeStep, color: Color32, wrap_width: f32) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), format(step, color));
    job.wrap.max_width = wrap_width;
    painter.layout_job(job)
}

/// Show text in a step of the scale as a label (selectable text stays off: it is UI copy).
pub fn label(ui: &mut Ui, text: &str, step: TypeStep, color: Color32) -> egui::Response {
    let mut job = LayoutJob::single_section(text.to_owned(), format(step, color));
    job.wrap.max_width = ui.available_width();
    ui.add(egui::Label::new(job).selectable(false))
}
// endregion: scale

// region: figures
/// The widest advance of the digits 0–9 in `font` (for tabular columns).
pub fn digit_advance(painter: &Painter, font: &FontId) -> f32 {
    "0123456789".chars().fold(0.0_f32, |widest, c| widest.max(painter.layout_no_wrap(c.to_string(), font.clone(), Color32::WHITE).size().x))
}

/// Paint a number with tabular figures although egui cannot turn on the OpenType `tnum`
/// feature: every digit is centred in a cell as wide as the widest digit; other characters
/// (separators, signs, units) keep their own width. `anchor` is the baseline-less bottom
/// corner: left-bottom for `Align::Min`, right-bottom for `Align::Max`. Returns the text's rect.
pub fn paint_tabular(painter: &Painter, anchor: Pos2, align: egui::Align, text: &str, font: &FontId, color: Color32) -> egui::Rect {
    let cell = digit_advance(painter, font);
    let glyphs: Vec<(Arc<Galley>, f32)> = text
        .chars()
        .map(|c| {
            let galley = painter.layout_no_wrap(c.to_string(), font.clone(), color);
            let width = if c.is_ascii_digit() { cell } else { galley.size().x };
            (galley, width)
        })
        .collect();
    let total: f32 = glyphs.iter().map(|(_, w)| w).sum();
    let height = glyphs.iter().map(|(g, _)| g.size().y).fold(0.0, f32::max);
    let left = match align {
        egui::Align::Min => anchor.x,
        egui::Align::Center => anchor.x - total / 2.0,
        egui::Align::Max => anchor.x - total,
    };
    let mut x = left;
    for (galley, width) in glyphs {
        let pos = Pos2::new(x + (width - galley.size().x) / 2.0, anchor.y - galley.size().y);
        painter.galley(pos, galley, color);
        x += width;
    }
    egui::Rect::from_min_max(Pos2::new(left, anchor.y - height), Pos2::new(left + total, anchor.y))
}

/// A text format with `wght` set per span, without registering a family.
pub fn weighted(font_id: FontId, weight: f32, color: Color32) -> TextFormat {
    TextFormat { font_id, coords: VariationCoords::new([(b"wght", weight)]), color, ..TextFormat::default() }
}

/// Room a string of `n` digits takes in tabular layout.
pub fn tabular_width(painter: &Painter, font: &FontId, n: usize) -> egui::Vec2 {
    vec2(digit_advance(painter, font) * n as f32, font.size)
}
// endregion: figures
