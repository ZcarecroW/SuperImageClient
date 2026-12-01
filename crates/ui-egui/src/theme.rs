//! Theme tokens: the one place a colour or a size is written down.
//!
//! The look is ArtCraft's "Studio" look (near-black surfaces, white hairlines at 15 %, one blue
//! accent, an inverted white primary button, 3 px corners on what is pressable, square large
//! surfaces, Inter for text, Archivo for display headings, Geist Mono capitals for labels), with
//! a light variant for people whose system is light. Screens ask for meaning
//! (`tokens.surface.panel`), never for a hex value.

use std::sync::Arc;

use egui::{Color32, CornerRadius, FontFamily, FontId, Stroke, TextStyle, Visuals};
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
    Compact,
    #[default]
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
}

/// The close button's hover fill, the same in every theme.
pub const CAPTION_CLOSE_HOVER: Color32 = hex(0xc42b1c);
/// The close glyph on that fill.
pub const CAPTION_CLOSE_TEXT: Color32 = hex(0xffffff);
/// Categorical colours for charts (model, kind), from the suite's data palette.
pub const DATA_SERIES: [Color32; 8] =
    [hex(0x52a9fe), hex(0xac8ff8), hex(0x2fc183), hex(0xdf911a), hex(0xf47b74), hex(0x00bac9), hex(0xe17cc2), hex(0xa2af29)];

impl Tokens {
    pub fn resolve(mode: Mode, density: Density) -> Self {
        let dark = mode == Mode::Dark;
        let pick = |d: Color32, l: Color32| if dark { d } else { l };
        let compact = density == Density::Compact;
        let size = |c: f32, l: f32| if compact { c } else { l };
        // Ink: the Studio look's warm white, and its alpha steps.
        let ink = |alpha: u8| if dark { hexa(0xf2f1ee, alpha) } else { hexa(0x121316, alpha) };
        Tokens {
            mode,
            surface: Surface {
                background: pick(hex(0x121316), hex(0xefefec)),
                chrome: pick(hex(0x0a0a0c), hex(0xe6e6e2)),
                panel: pick(hex(0x101014), hex(0xfafaf8)),
                raised: pick(hex(0x1e1f22), hex(0xffffff)),
                sunken: pick(hex(0x060607), hex(0xffffff)),
                control: pick(hex(0x1e1f22), hex(0xebebe8)),
                knob: pick(hex(0xf2f1ee), hex(0xffffff)),
                scrim: pick(hexa(0x000000, 0xa0), hexa(0x000000, 0x59)),
                shadow: pick(hexa(0x000000, 0x8c), hexa(0x000000, 0x30)),
            },
            text: TextColors {
                normal: ink(0xff),
                muted: ink(0x99),
                faint: ink(0x75),
                disabled: ink(0x55),
                on_accent: hex(0xffffff),
                on_inverted: pick(hex(0x0b0b0c), hex(0xf7f7f5)),
            },
            line: Line { divider: ink(0x26), control_edge: ink(0x33), dashed: ink(0x40), focus: pick(hex(0x74aaff), hex(0x1f63d6)) },
            accent: Accent {
                strong: pick(hex(0x2d81ff), hex(0x1f6fe5)),
                strong_hover: pick(hex(0x4a93ff), hex(0x1a60c8)),
                strong_pressed: pick(hex(0x1f6fe5), hex(0x1553ad)),
                solid: pick(hex(0x59a7ff), hex(0x2d81ff)),
                text: pick(hex(0x74aaff), hex(0x1458c4)),
                soft: ink(0x1f),
                inverted: pick(hex(0xf2f1ee), hex(0x121316)),
                inverted_hover: pick(hex(0xffffff), hex(0x2a2b30)),
            },
            state: State { hover: ink(0x1a), pressed: ink(0x24), selected: ink(0x14), wash: ink(0x0d), text_selection: hexa(0x2d81ff, 0x5a) },
            status: Status {
                good: Tone {
                    fg: pick(hex(0x86efac), hex(0x166534)),
                    bg: pick(hex(0x0f2a1b), hex(0xdcfce7)),
                    border: pick(hex(0x1f6b3f), hex(0x86d9a5)),
                },
                warn: Tone {
                    fg: pick(hex(0xffd07e), hex(0x7a5600)),
                    bg: pick(hex(0x2a1f08), hex(0xfdecd0)),
                    border: pick(hex(0x6c4c00), hex(0xe6b96b)),
                },
                bad: Tone {
                    fg: pick(hex(0xf87171), hex(0xb42330)),
                    bg: pick(hex(0x2e1215), hex(0xffe8e7)),
                    border: pick(hex(0x8a2f33), hex(0xf3a5a5)),
                },
                badge: pick(hex(0xffc14d), hex(0xb7791f)),
            },
            size: Sizes {
                control_sm: size(22.0, 26.0),
                control_md: size(28.0, 34.0),
                icon_sm: 16.0,
                icon_md: size(16.0, 18.0),
                bar_title: size(38.0, 44.0),
                bar_status: size(24.0, 28.0),
                panel_header: size(30.0, 36.0),
                rail_width: size(52.0, 60.0),
                rail_button: size(40.0, 44.0),
                sidebar: 320.0,
                inspector: 340.0,
                dialog_width: 440.0,
                dialog_button: 96.0,
                thumb: 160.0,
            },
            space: Space {
                tight: 2.0,
                inline: size(4.0, 6.0),
                stack: size(6.0, 8.0),
                item: 8.0,
                section: size(12.0, 16.0),
                pad_control: size(8.0, 12.0),
                pad_panel: size(12.0, 16.0),
                pad_dialog: size(16.0, 20.0),
            },
            radius: Radius { control: 3, surface: 4, window: 6, prompt: 18 },
            font: Type {
                caption: size(11.0, 12.0),
                label: size(12.5, 13.5),
                body: size(13.0, 14.0),
                title: size(14.0, 15.0),
                heading: size(17.0, 19.0),
                display: size(22.0, 24.0),
                mono: size(11.5, 12.5),
                hud: size(10.0, 11.0),
            },
        }
    }

    /// The tokens installed on `ctx` by [`apply`]. Falls back to dark before that.
    pub fn get(ctx: &egui::Context) -> Arc<Tokens> {
        ctx.data(|data| data.get_temp::<Arc<Tokens>>(egui::Id::NULL)).unwrap_or_else(|| Arc::new(Tokens::resolve(Mode::Dark, Density::Comfortable)))
    }

    pub fn hairline(&self) -> Stroke {
        Stroke::new(1.0, self.line.divider)
    }
}

/// The emphasised weight (titles, buttons). Registered by [`install_fonts`].
pub fn semibold() -> FontFamily {
    FontFamily::Name("semibold".into())
}

/// Display headings (Archivo).
pub fn display() -> FontFamily {
    FontFamily::Name("display".into())
}

/// The capitalised label face (Geist Mono).
pub fn hud() -> FontFamily {
    FontFamily::Name("hud".into())
}

/// The faces the app ships (OFL, see ATTRIBUTION.md).
pub struct Faces {
    pub regular: &'static [u8],
    pub semibold: &'static [u8],
    pub display: &'static [u8],
    pub mono: &'static [u8],
}

/// The bundled faces.
pub fn bundled_faces() -> Faces {
    Faces {
        regular: include_bytes!("../../../assets/fonts/Inter-Regular.ttf"),
        semibold: include_bytes!("../../../assets/fonts/Inter-SemiBold.ttf"),
        display: include_bytes!("../../../assets/fonts/ArchivoSemiExpanded-SemiBold.ttf"),
        mono: include_bytes!("../../../assets/fonts/GeistMono-Medium.ttf"),
    }
}

/// Registers the font families: Proportional (Inter), "semibold", "display", Monospace and
/// "hud" (Geist Mono), each with egui's own faces behind as fallback for missing glyphs.
pub fn install_fonts(ctx: &egui::Context) {
    let faces = bundled_faces();
    let mut fonts = egui::FontDefinitions::default();
    let fallback_text = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let fallback_mono = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let mut family = |name: &str, bytes: &'static [u8], family: FontFamily, fallback: &[String]| {
        fonts.font_data.insert(name.to_owned(), Arc::new(egui::FontData::from_static(bytes)));
        let mut stack = vec![name.to_owned()];
        stack.extend(fallback.iter().cloned());
        fonts.families.insert(family, stack);
    };
    family("inter", faces.regular, FontFamily::Proportional, &fallback_text);
    family("inter-semibold", faces.semibold, semibold(), &fallback_text);
    family("archivo", faces.display, display(), &fallback_text);
    family("geist-mono", faces.mono, FontFamily::Monospace, &fallback_mono);
    family("geist-mono-hud", faces.mono, hud(), &fallback_mono);
    ctx.set_fonts(fonts);
}

/// Resolves the tokens, stores them on `ctx` and styles egui's own widgets from them. Call when
/// the mode or density changes, not every frame.
pub fn apply(ctx: &egui::Context, mode: Mode, density: Density) {
    let t = Tokens::resolve(mode, density);
    let mut v = if mode == Mode::Dark { Visuals::dark() } else { Visuals::light() };
    let radius = CornerRadius::same(t.radius.control);
    v.panel_fill = t.surface.panel;
    v.window_fill = t.surface.raised;
    v.extreme_bg_color = t.surface.sunken;
    v.text_edit_bg_color = Some(t.surface.sunken);
    v.faint_bg_color = t.state.wash;
    v.code_bg_color = t.surface.sunken;
    v.window_stroke = Stroke::new(1.0, t.line.divider);
    v.window_corner_radius = CornerRadius::same(t.radius.window);
    v.menu_corner_radius = CornerRadius::same(t.radius.surface);
    v.window_shadow = egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: t.surface.shadow };
    v.popup_shadow = egui::epaint::Shadow { offset: [0, 6], blur: 20, spread: 0, color: t.surface.shadow };
    v.override_text_color = Some(t.text.normal);
    v.hyperlink_color = t.accent.text;
    v.selection.bg_fill = t.state.text_selection;
    v.selection.stroke = Stroke::new(1.0, t.text.normal);
    v.warn_fg_color = t.status.warn.fg;
    v.error_fg_color = t.status.bad.fg;
    v.striped = false;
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
    });
    ctx.data_mut(|data| data.insert_temp(egui::Id::NULL, Arc::new(t)));
}
