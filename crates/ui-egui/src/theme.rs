//! Theme tokens: the one place a colour or a size is written down.
//!
//! The look is "Studio Glow" (docs/ux-overhaul.md): ArtCraft's Studio look refined into a
//! finished creative tool. Near-black surfaces with soft hairlines, one blue accent, a faint blue
//! glow at the top of the work area, a blue -> violet gradient only on the primary action, layered
//! soft shadows on what floats, radii 6 / 8 / 12, Geist for text and Geist Mono for numbers and
//! badges. A light variant gets the same care. Screens ask for meaning (`tokens.surface.panel`),
//! never for a hex value; the visual effects read [`Tokens::fx`].

use std::sync::Arc;

use egui::epaint::text::VariationCoords;
use egui::{Color32, CornerRadius, FontFamily, FontId, FontTweak, Stroke, TextStyle, Visuals};
use serde::{Deserialize, Serialize};

const fn hex(rgb: u32) -> Color32 {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

/// A colour with straight alpha, premultiplied for egui.
const fn hexa(rgb: u32, a: u8) -> Color32 {
    let [_, r, g, b] = rgb.to_be_bytes();
    Color32::from_rgba_unmultiplied_const(r, g, b, a)
}

/// The colours the window is drawn in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Dark,
    Light,
}

/// The appearance the user chose: like the operating system (which can change while the app
/// runs), or always light or dark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

impl Appearance {
    /// The colours to draw in, given the mode the system reports (`None`: unknown, drawn dark).
    pub fn mode(self, system: Option<egui::Theme>) -> Mode {
        match self {
            Appearance::Light => Mode::Light,
            Appearance::Dark => Mode::Dark,
            Appearance::System if system == Some(egui::Theme::Light) => Mode::Light,
            Appearance::System => Mode::Dark,
        }
    }

    /// The next one, for a button that steps through them.
    pub fn next(self) -> Self {
        match self {
            Appearance::System => Appearance::Light,
            Appearance::Light => Appearance::Dark,
            Appearance::Dark => Appearance::System,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Appearance::System => "Like the system",
            Appearance::Light => "Light",
            Appearance::Dark => "Dark",
        }
    }
}

/// How roomy the controls are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Density {
    /// The default: what people who work in the app all day prefer.
    #[default]
    Compact,
    Comfortable,
}

pub struct Surface {
    /// Behind the content panel.
    pub background: Color32,
    /// Title bar, top and side bars.
    pub chrome: Color32,
    /// Docked panels, sidebars, the prompt box.
    pub panel: Color32,
    /// Raised: popups, menus, dialogs, cards.
    pub raised: Color32,
    /// Fields, wells, image slots.
    pub sunken: Color32,
    /// Resting fill of secondary controls.
    pub control: Color32,
    /// Slider knobs.
    pub knob: Color32,
    /// The dimmer behind a modal dialog.
    pub scrim: Color32,
    pub shadow: Color32,
}

pub struct TextColors {
    pub normal: Color32,
    pub muted: Color32,
    pub faint: Color32,
    pub disabled: Color32,
    /// Text on the accent fill.
    pub on_accent: Color32,
    /// Text on the inverted primary button.
    pub on_inverted: Color32,
}

pub struct Line {
    /// Every hairline.
    pub divider: Color32,
    /// Edges of fields and controls.
    pub control_edge: Color32,
    /// Dashed drop targets.
    pub dashed: Color32,
    /// Keyboard focus ring.
    pub focus: Color32,
}

pub struct Accent {
    /// Primary actions with text, progress fills.
    pub strong: Color32,
    pub strong_hover: Color32,
    pub strong_pressed: Color32,
    /// Progress, selection rings, slider fill.
    pub solid: Color32,
    /// Blue text and links.
    pub text: Color32,
    /// A quiet "on" state (a toggled chip).
    pub soft: Color32,
    /// The one loud button: a white block (black in light mode).
    pub inverted: Color32,
    pub inverted_hover: Color32,
}

pub struct State {
    pub hover: Color32,
    pub pressed: Color32,
    pub selected: Color32,
    pub wash: Color32,
    pub text_selection: Color32,
}

pub struct Tone {
    pub fg: Color32,
    pub bg: Color32,
    pub border: Color32,
}

pub struct Status {
    pub good: Tone,
    pub warn: Tone,
    pub bad: Tone,
    /// "NEW" / "BETA" badges, gem prices.
    pub badge: Color32,
}

pub struct Sizes {
    pub control_sm: f32,
    pub control_md: f32,
    pub icon_sm: f32,
    pub icon_md: f32,
    pub bar_title: f32,
    pub bar_status: f32,
    pub panel_header: f32,
    pub rail_width: f32,
    pub rail_button: f32,
    pub sidebar: f32,
    pub inspector: f32,
    pub dialog_width: f32,
    pub dialog_button: f32,
    pub thumb: f32,
}

pub struct Space {
    pub tight: f32,
    pub inline: f32,
    pub stack: f32,
    pub item: f32,
    pub section: f32,
    pub pad_control: f32,
    pub pad_panel: f32,
    pub pad_dialog: f32,
}

pub struct Radius {
    /// Anything pressable: buttons, fields, chips, menus.
    pub control: u8,
    pub surface: u8,
    pub window: u8,
    /// The floating prompt box (the one round exception).
    pub prompt: u8,
}

pub struct Type {
    pub caption: f32,
    pub label: f32,
    pub body: f32,
    pub title: f32,
    pub heading: f32,
    pub display: f32,
    pub mono: f32,
    /// The capitalised "HUD" labels.
    pub hud: f32,
}

pub struct Tokens {
    pub mode: Mode,
    pub surface: Surface,
    pub text: TextColors,
    pub line: Line,
    pub accent: Accent,
    pub state: State,
    pub status: Status,
    pub size: Sizes,
    pub space: Space,
    pub radius: Radius,
    pub font: Type,
    /// The visual effects' tokens (gradient, glow, shadows, bevel, motion), built from the ones above.
    pub fx: crate::fx::foundations::FxTokens,
}

/// The close button's hover fill, the same in every theme.
pub const CAPTION_CLOSE_HOVER: Color32 = hex(0xc42b1c);
/// The close glyph on that fill.
pub const CAPTION_CLOSE_TEXT: Color32 = hex(0xffffff);
/// Categorical colours for charts (model, kind), from the suite's data palette.
pub const DATA_SERIES: [Color32; 8] =
    [hex(0x52a9fe), hex(0xac8ff8), hex(0x2fc183), hex(0xdf911a), hex(0xf47b74), hex(0x00bac9), hex(0xe17cc2), hex(0xa2af29)];

impl Tokens {
    pub fn resolve(mode: Mode, density: Density, reduced_motion: bool) -> Self {
        let dark = mode == Mode::Dark;
        let pick = |d: Color32, l: Color32| if dark { d } else { l };
        let compact = density == Density::Compact;
        let size = |c: f32, l: f32| if compact { c } else { l };
        // Ink: a warm white in dark mode, near-black in light mode, and its alpha steps.
        let ink = |alpha: u8| if dark { hexa(0xf2f1ee, alpha) } else { hexa(0x16171a, alpha) };
        let surface = Surface {
            background: pick(hex(0x111216), hex(0xf3f4f6)),
            chrome: pick(hex(0x0a0a0c), hex(0xeaecef)),
            panel: pick(hex(0x0f1013), hex(0xfafafb)),
            raised: pick(hex(0x1b1c21), hex(0xffffff)),
            sunken: pick(hex(0x08080a), hex(0xffffff)),
            control: pick(hex(0x18191d), hex(0xffffff)),
            knob: pick(hex(0xf2f1ee), hex(0xffffff)),
            scrim: pick(hexa(0x000000, 0xa8), hexa(0x0b0c10, 0x5c)),
            shadow: pick(hexa(0x000000, 0x8c), hexa(0x000000, 0x2e)),
        };
        let text = TextColors {
            normal: ink(0xff),
            // Light mode needs more ink for the same contrast: faint text at 0x78 measured only
            // 3.1:1 on white (dark mode 4.4:1). Muted ≈ 7:1 and faint ≈ 4.8:1 on white now.
            muted: ink(if dark { 0xa8 } else { 0xc0 }),
            faint: ink(if dark { 0x78 } else { 0x9c }),
            disabled: ink(if dark { 0x52 } else { 0x6c }),
            on_accent: hex(0xffffff),
            on_inverted: pick(hex(0x0b0b0c), hex(0xf7f7f5)),
        };
        let line = Line {
            divider: ink(if dark { 0x14 } else { 0x16 }),
            control_edge: ink(if dark { 0x24 } else { 0x26 }),
            dashed: ink(0x38),
            focus: pick(hex(0x7aa7ff), hex(0x2563eb)),
        };
        let accent = Accent {
            strong: pick(hex(0x2f6fed), hex(0x2563eb)),
            strong_hover: pick(hex(0x3d7cf5), hex(0x1d4ed8)),
            strong_pressed: pick(hex(0x2560d8), hex(0x1e40af)),
            solid: pick(hex(0x5b95ff), hex(0x3b76f0)),
            text: pick(hex(0x8ab4ff), hex(0x1d4ed8)),
            soft: pick(hexa(0x4f8cff, 0x2a), hexa(0x2563eb, 0x1c)),
            inverted: pick(hex(0xf2f1ee), hex(0x16171a)),
            inverted_hover: pick(hex(0xffffff), hex(0x2a2b30)),
        };
        let state = State {
            hover: ink(if dark { 0x12 } else { 0x0d }),
            pressed: ink(if dark { 0x1c } else { 0x16 }),
            selected: ink(if dark { 0x14 } else { 0x0f }),
            wash: ink(if dark { 0x0a } else { 0x08 }),
            text_selection: hexa(0x4f8cff, 0x5a),
        };
        let status = Status {
            good: Tone { fg: pick(hex(0x86efac), hex(0x166534)), bg: pick(hex(0x0f2a1b), hex(0xdcfce7)), border: pick(hex(0x1f6b3f), hex(0x86d9a5)) },
            warn: Tone { fg: pick(hex(0xffd07e), hex(0x7a5600)), bg: pick(hex(0x2a1f08), hex(0xfdecd0)), border: pick(hex(0x6c4c00), hex(0xe6b96b)) },
            bad: Tone { fg: pick(hex(0xf87171), hex(0xb42330)), bg: pick(hex(0x2e1215), hex(0xffe8e7)), border: pick(hex(0x8a2f33), hex(0xf3a5a5)) },
            badge: pick(hex(0xffc14d), hex(0xb7791f)),
        };
        let radius = Radius { control: 6, surface: 8, window: 12, prompt: 12 };
        let fx = fx_tokens(dark, &surface, &text, &line, &accent, &state, &radius, reduced_motion);
        Tokens {
            mode,
            surface,
            text,
            line,
            accent,
            state,
            status,
            size: Sizes {
                control_sm: size(24.0, 26.0),
                control_md: size(28.0, 32.0),
                icon_sm: 16.0,
                icon_md: 16.0,
                bar_title: size(38.0, 42.0),
                bar_status: size(24.0, 26.0),
                panel_header: size(32.0, 36.0),
                rail_width: size(52.0, 58.0),
                rail_button: size(38.0, 42.0),
                sidebar: size(296.0, 320.0),
                inspector: size(320.0, 340.0),
                dialog_width: 440.0,
                dialog_button: 92.0,
                thumb: 160.0,
            },
            space: Space {
                tight: 2.0,
                inline: size(4.0, 6.0),
                stack: size(6.0, 8.0),
                item: size(6.0, 8.0),
                section: size(12.0, 16.0),
                pad_control: size(8.0, 10.0),
                pad_panel: size(12.0, 16.0),
                pad_dialog: size(16.0, 20.0),
            },
            radius,
            font: Type {
                caption: size(11.0, 11.5),
                label: size(12.5, 13.0),
                body: size(13.0, 14.0),
                title: size(14.0, 15.0),
                heading: size(16.0, 18.0),
                display: size(20.0, 22.0),
                mono: size(12.0, 12.5),
                hud: size(10.5, 11.0),
            },
            fx,
        }
    }

    /// The tokens installed on `ctx` by [`apply`]. Falls back to dark before that.
    pub fn get(ctx: &egui::Context) -> Arc<Tokens> {
        ctx.data(|data| data.get_temp::<Arc<Tokens>>(egui::Id::NULL))
            .unwrap_or_else(|| Arc::new(Tokens::resolve(Mode::Dark, Density::Compact, false)))
    }

    pub fn hairline(&self) -> Stroke {
        Stroke::new(1.0, self.line.divider)
    }
}

/// The effect tokens, derived from the colours above so the two never drift apart.
#[allow(clippy::too_many_arguments)]
fn fx_tokens(
    dark: bool,
    surface: &Surface,
    text: &TextColors,
    line: &Line,
    accent: &Accent,
    state: &State,
    radius: &Radius,
    reduced_motion: bool,
) -> crate::fx::foundations::FxTokens {
    use crate::fx::foundations::{FxTokens, Radii};
    let base = if dark { FxTokens::dark() } else { FxTokens::light() };
    FxTokens {
        page: surface.background,
        panel: surface.panel,
        raised: surface.raised,
        sunken: surface.sunken,
        control: surface.control,
        control_hover: if dark { hex(0x22232a) } else { hex(0xf4f5f7) },
        ink: text.normal,
        ink_muted: text.muted,
        ink_faint: text.faint,
        hairline: line.divider,
        hairline_strong: line.control_edge,
        focus: line.focus,
        accent: accent.solid,
        // Studio Glow: blue -> indigo -> violet, only on the one primary action.
        brand: [hex(0x3b82f6), hex(0x5b6cf9), hex(0x7c5cf6)],
        brand_angle: 135.0,
        brand_glow: if dark { [0.22, 0.42] } else { [0.14, 0.28] },
        // The faint blue glow at the top of the work area.
        ambient: if dark { hexa(0x4f8cff, 0x26) } else { hexa(0x3b82f6, 0x14) },
        skeleton: state.wash,
        radius: Radii { control: radius.control, card: radius.surface, popover: radius.window },
        ..base
    }
    .with_reduced_motion(reduced_motion)
}

/// Medium weight (500): emphasis inside running text, tabs, chips.
pub fn medium() -> FontFamily {
    FontFamily::Name("medium".into())
}

/// The emphasised weight (titles, buttons, labels). Registered by [`install_fonts`].
pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Headings: Geist at a heavier weight, used with negative tracking.
pub fn display() -> FontFamily {
    FontFamily::Name("display".into())
}

/// The badge face (Geist Mono medium): status badges in capitals, numbers in stat cards.
pub fn hud() -> FontFamily {
    FontFamily::Name("hud".into())
}

/// The faces the app ships (OFL, see ATTRIBUTION.md): one variable file each.
pub struct Faces {
    /// Geist Variable (`wght` 100-900).
    pub sans: &'static [u8],
    /// Geist Mono Variable (`wght` 100-900).
    pub mono: &'static [u8],
}

/// The bundled faces.
pub fn bundled_faces() -> Faces {
    Faces { sans: include_bytes!("../../../assets/fonts/Geist-Variable.ttf"), mono: include_bytes!("../../../assets/fonts/GeistMono-Variable.ttf") }
}

/// One weight of a variable face.
fn weighted(bytes: &'static [u8], weight: f32) -> Arc<egui::FontData> {
    let tweak = FontTweak { coords: VariationCoords::new([(b"wght", weight)]), ..FontTweak::default() };
    Arc::new(egui::FontData::from_static(bytes).tweak(tweak))
}

/// Registers the font families: Proportional (Geist 400), "medium" (500), "semibold" (600),
/// "display" (650), Monospace (Geist Mono 400) and "hud" (Geist Mono 500), each with egui's own
/// faces behind as fallback for missing glyphs.
pub fn install_fonts(ctx: &egui::Context) {
    let faces = bundled_faces();
    let mut fonts = egui::FontDefinitions::default();
    let fallback_text = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let fallback_mono = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let entries = [
        ("geist-400", faces.sans, 400.0, FontFamily::Proportional, &fallback_text),
        ("geist-500", faces.sans, 500.0, medium(), &fallback_text),
        ("geist-600", faces.sans, 600.0, semibold(), &fallback_text),
        ("geist-650", faces.sans, 650.0, display(), &fallback_text),
        ("geist-mono-400", faces.mono, 400.0, FontFamily::Monospace, &fallback_mono),
        ("geist-mono-500", faces.mono, 500.0, hud(), &fallback_mono),
    ];
    for (name, bytes, weight, family, fallback) in entries {
        fonts.font_data.insert(name.to_owned(), weighted(bytes, weight));
        let mut stack = vec![name.to_owned()];
        stack.extend(fallback.iter().cloned());
        fonts.families.insert(family, stack);
    }
    ctx.set_fonts(fonts);
}

/// Resolves the tokens, stores them on `ctx` and styles egui's own widgets from them. Call when
/// the mode or density changes, not every frame.
pub fn apply(ctx: &egui::Context, mode: Mode, density: Density, reduced_motion: bool) {
    let t = Tokens::resolve(mode, density, reduced_motion);
    let mut v = if mode == Mode::Dark { Visuals::dark() } else { Visuals::light() };
    let radius = CornerRadius::same(t.radius.control);
    v.panel_fill = t.surface.panel;
    v.window_fill = t.surface.raised;
    v.extreme_bg_color = t.surface.sunken;
    v.text_edit_bg_color = Some(t.surface.sunken);
    v.faint_bg_color = t.state.wash;
    v.code.bg_color = t.surface.sunken;
    v.window_stroke = Stroke::new(1.0, t.line.divider);
    v.window_corner_radius = CornerRadius::same(t.radius.window);
    v.menu_corner_radius = CornerRadius::same(t.radius.surface);
    // egui draws one shadow layer for its own windows and popups: the deepest layer of the
    // effect tokens. Surfaces the app draws itself stack all layers (fx::depth::paint_shadows).
    v.window_shadow = t.fx.elevation.dialog[2];
    v.popup_shadow = t.fx.elevation.popover[2];
    v.override_text_color = Some(t.text.normal);
    v.hyperlink_color = t.accent.text;
    v.selection.bg_fill = t.state.text_selection;
    v.selection.stroke = Stroke::new(1.0, t.text.normal);
    v.warn_fg_color = t.status.warn.fg;
    v.error_fg_color = t.status.bad.fg;
    v.grid.striped = false;
    v.table.striped = false;
    // Whole-pixel glyphs: sharper stems on standard displays than quarter-pixel positions.
    v.text_options.subpixel_binning = false;
    let states = [
        (&mut v.widgets.noninteractive, t.surface.panel, t.line.divider, t.text.muted),
        (&mut v.widgets.inactive, t.surface.control, t.line.control_edge, t.text.normal),
        (&mut v.widgets.hovered, t.state.hover, t.line.control_edge, t.text.normal),
        (&mut v.widgets.active, t.state.pressed, t.line.control_edge, t.text.normal),
        (&mut v.widgets.open, t.state.pressed, t.line.control_edge, t.text.normal),
    ];
    for (widget, fill, edge, ink) in states {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::new(1.0, edge);
        widget.fg_stroke = Stroke::new(1.0, ink);
        widget.corner_radius = radius;
        widget.expansion = 0.0;
    }
    let theme = if mode == Mode::Dark { egui::Theme::Dark } else { egui::Theme::Light };
    ctx.set_visuals_of(theme, v);
    ctx.set_theme(if mode == Mode::Dark { egui::ThemePreference::Dark } else { egui::ThemePreference::Light });
    let (space, size, font) = (&t.space, &t.size, &t.font);
    let text_styles = [
        (TextStyle::Small, FontId::new(font.caption, FontFamily::Proportional)),
        (TextStyle::Body, FontId::new(font.body, FontFamily::Proportional)),
        (TextStyle::Button, FontId::new(font.label, FontFamily::Proportional)),
        (TextStyle::Heading, FontId::new(font.heading, semibold())),
        (TextStyle::Monospace, FontId::new(font.mono, FontFamily::Monospace)),
    ];
    let (item_spacing, button_padding, control, pad_dialog) =
        (egui::vec2(space.item, space.stack), egui::vec2(12.0, 6.0), size.control_md, space.pad_dialog as i8);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = item_spacing;
        style.spacing.button_padding = button_padding;
        style.spacing.interact_size.y = control;
        style.spacing.menu_margin = egui::Margin::same(6);
        style.spacing.window_margin = egui::Margin::same(pad_dialog);
        style.spacing.scroll = egui::style::ScrollStyle::floating();
        style.spacing.scroll.bar_width = 8.0;
        style.text_styles = text_styles.clone().into();
        style.animation_time = if reduced_motion { 0.0 } else { 0.12 };
    });
    ctx.data_mut(|data| data.insert_temp(egui::Id::NULL, Arc::new(t)));
}
