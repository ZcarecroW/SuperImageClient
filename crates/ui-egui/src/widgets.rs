//! The house controls, painted from theme tokens. Screens use these, not ad hoc styling, so the
//! look changes in one place. Every control reports a role and a name to the accessibility tree.

use std::ops::RangeInclusive;

use egui::{Align2, Color32, CornerRadius, FontFamily, FontId, Rect, Response, RichText, Sense, Stroke, Ui, pos2, vec2};

use crate::fx::depth::paint_shadows;
use crate::fx::foundations::fade;
use crate::fx::gradients::{ButtonLook, button_look, crescent, paint_gradient_button};
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};

/// Side padding of a push button.
const BUTTON_PAD: f32 = 14.0;
/// Width of the focus ring.
const FOCUS: f32 = 2.0;
/// Thickness of a slider's groove.
const SLIDER_GROOVE: f32 = 3.0;
/// Radius of a slider's knob.
const SLIDER_KNOB: f32 = 7.0;
/// Letter spacing of capitalised labels, as a share of the font size.
const HUD_TRACKING: f32 = 0.14;
/// Gap between an icon and the label beside it.
const ICON_GAP: f32 = 7.0;

/// How loud a push button is. At most one primary per surface.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Variant {
    /// The one loud button: the brand gradient with a bevel and a soft coloured glow.
    Primary,
    /// Blue: a strong action that is not the surface's main one (Generate in a toolbar).
    Accent,
    /// Control fill with a hairline.
    Secondary,
    /// No fill until hovered.
    Ghost,
    /// Destructive.
    Danger,
}

fn focus_ring(ui: &Ui, response: &Response, rect: Rect, radius: CornerRadius, tokens: &Tokens) {
    if response.has_focus() {
        ui.painter().rect_stroke(rect.expand(FOCUS), radius, Stroke::new(FOCUS, tokens.line.focus), egui::StrokeKind::Outside);
    }
}

/// A push button as wide as its label (and icon).
pub fn button(ui: &mut Ui, label: &str, variant: Variant) -> Response {
    button_full(ui, None, label, variant, 0.0)
}

/// Whether the pointer is over `response`'s widget, also while it rests on a smaller control
/// drawn on top of it (the quick buttons on a tile, the actions in a row). `hovered()` turns
/// false there, so controls shown only while their parent is hovered would vanish under the
/// pointer, flicker, and never take a click. False while something else is being dragged and
/// under a window or popup on another layer.
pub fn pointer_over(ui: &Ui, response: &Response) -> bool {
    response.hovered() || (ui.ctx().dragged_id().is_none() && ui.rect_contains_pointer(response.rect))
}

/// "1 picture", "3 pictures": a count with its noun in the right number, so messages never
/// read "picture(s)".
pub fn count<N>(n: N, one: &str, many: &str) -> String
where
    N: Copy + std::fmt::Display + TryInto<i128>,
{
    let single = n.try_into().ok() == Some(1);
    format!("{n} {}", if single { one } else { many })
}

/// Gives a button a fuller accessible name than its visible label: "Rename…" on every account
/// card becomes "Rename My account…", so repeated controls stay apart for a screen reader.
pub fn named(response: Response, name: &str) -> Response {
    let enabled = response.enabled();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    response
}

/// A push button with an icon before the label.
pub fn icon_text_button(ui: &mut Ui, icon: Icon, label: &str, variant: Variant) -> Response {
    button_full(ui, Some(icon), label, variant, 0.0)
}

/// A push button at least `least_width` wide (a dialog's footer buttons, a full-width action).
/// Hover and press animate (fx motion tokens); a pressed button sinks to 97 %.
pub fn button_full(ui: &mut Ui, icon: Option<Icon>, label: &str, variant: Variant, least_width: f32) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let enabled = ui.is_enabled();
    let font = FontId::new(tokens.font.label, theme::semibold());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, tokens.text.normal);
    let icon_room = if icon.is_some() { tokens.size.icon_sm + ICON_GAP } else { 0.0 };
    let size = vec2((galley.size().x + icon_room + 2.0 * BUTTON_PAD).max(least_width), tokens.size.control_md);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let look = button_look(ui, &response, &tokens.fx);
    let scale = 1.0 - (1.0 - tokens.fx.motion.press_scale) * look.press;
    let center = rect.center().to_vec2();
    let transform = egui::emath::TSTransform::from_translation(center)
        * egui::emath::TSTransform::from_scaling(scale)
        * egui::emath::TSTransform::from_translation(-center);
    crate::fx::motion::paint_transformed(ui, transform, |ui| {
        let ink = paint_button_body(ui, rect, variant, look, &tokens);
        let content = galley.size().x + icon_room;
        let mut x = rect.center().x - content / 2.0;
        if let Some(icon) = icon {
            let icon_rect =
                Rect::from_center_size(pos2(x + tokens.size.icon_sm / 2.0, rect.center().y), vec2(tokens.size.icon_sm, tokens.size.icon_sm));
            icons::paint(ui, icon_rect, icon, tokens.size.icon_sm, ink);
            x += icon_room;
        }
        let text_pos = pos2(x, rect.center().y - galley.size().y / 2.0);
        if variant == Variant::Primary && enabled {
            // A soft text shadow keeps white text crisp on the lighter end of the gradient.
            ui.painter().galley_with_override_text_color(text_pos + vec2(0.0, 1.0), galley.clone(), fade(Color32::BLACK, 0.25));
        }
        ui.painter().galley_with_override_text_color(text_pos, galley, ink);
    });
    focus_ring(ui, &response, rect, CornerRadius::same(tokens.radius.control), &tokens);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
    response
}

/// The width [`button_full`] takes for `label` (after an icon when `icon`), before its least
/// width: to decide what fits a row before drawing.
pub fn button_width(ui: &Ui, icon: bool, label: &str) -> f32 {
    let tokens = Tokens::get(ui.ctx());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::new(tokens.font.label, theme::semibold()), tokens.text.normal);
    let icon_room = if icon { tokens.size.icon_sm + ICON_GAP } else { 0.0 };
    galley.size().x + icon_room + 2.0 * BUTTON_PAD
}

/// Paints a push button's surface for `variant` and returns the colour of its label.
fn paint_button_body(ui: &Ui, rect: Rect, variant: Variant, look: ButtonLook, tokens: &Tokens) -> Color32 {
    let fx = &tokens.fx;
    let radius = CornerRadius::same(tokens.radius.control);
    let painter = ui.painter();
    if !look.enabled {
        let fill = if matches!(variant, Variant::Ghost) { Color32::TRANSPARENT } else { tokens.state.wash };
        painter.rect(
            rect,
            radius,
            fill,
            Stroke::new(1.0, if matches!(variant, Variant::Ghost) { Color32::TRANSPARENT } else { tokens.line.divider }),
            egui::StrokeKind::Inside,
        );
        return tokens.text.disabled;
    }
    match variant {
        Variant::Primary => {
            // Background only: the label is painted by the caller (with its icon).
            let empty = painter.layout_no_wrap(String::new(), FontId::new(tokens.font.label, theme::semibold()), Color32::WHITE);
            paint_gradient_button(painter, rect, empty, ButtonLook { focus: false, ..look }, fx);
            fx.ink_on_color
        }
        Variant::Accent => {
            let fill =
                tokens.accent.strong.lerp_to_gamma(tokens.accent.strong_hover, look.hover).lerp_to_gamma(tokens.accent.strong_pressed, look.press);
            paint_shadows(painter, rect, radius, &[fx.bevel.drop]);
            painter.rect_filled(rect, radius, fill);
            painter.add(crescent(rect.shrink(0.5), radius, 1.0, true, fade(Color32::WHITE, 0.18 * (1.0 - look.press))));
            tokens.text.on_accent
        }
        Variant::Secondary => {
            let fill = tokens.surface.control.lerp_to_gamma(fx.control_hover, look.hover).lerp_to_gamma(tokens.state.pressed, 0.5 * look.press);
            paint_shadows(painter, rect, radius, &[fx.bevel.drop]);
            painter.rect(rect, radius, fill, Stroke::new(1.0, tokens.line.control_edge), egui::StrokeKind::Inside);
            painter.add(crescent(rect.shrink(1.0), radius, 1.0, true, fade(fx.bevel.top_highlight, 1.0 - look.press)));
            tokens.text.normal
        }
        Variant::Ghost => {
            let fill = fade(tokens.state.hover, look.hover).lerp_to_gamma(tokens.state.pressed, look.press);
            painter.rect_filled(rect, radius, fill);
            tokens.text.normal
        }
        Variant::Danger => {
            let fill = tokens.status.bad.bg.lerp_to_gamma(tokens.status.bad.border, 0.35 * look.hover + 0.3 * look.press);
            painter.rect(rect, radius, fill, Stroke::new(1.0, tokens.status.bad.border), egui::StrokeKind::Inside);
            tokens.status.bad.fg
        }
    }
}

/// A square button that shows only an icon. `label` names it for assistive technology and the
/// tooltip; `on` shows a toggled state.
pub fn icon_button(ui: &mut Ui, icon: Icon, label: &str, side: f32, on: bool) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let enabled = ui.is_enabled();
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    let look = button_look(ui, &response, &tokens.fx);
    let fill = if on { tokens.accent.soft } else { fade(tokens.state.hover, look.hover).lerp_to_gamma(tokens.state.pressed, look.press) };
    let ink = if !enabled {
        tokens.text.disabled
    } else if on || response.hovered() {
        tokens.text.normal
    } else {
        tokens.text.muted
    };
    let radius = CornerRadius::same(tokens.radius.control);
    ui.painter().rect_filled(rect, radius, fill);
    let icon_side = if side >= 40.0 { 20.0 } else { tokens.size.icon_md };
    icons::paint(ui, rect, icon, icon_side, ink);
    focus_ring(ui, &response, rect, radius, &tokens);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, on, label));
    response.on_hover_text(label)
}

/// A small "i" whose tooltip explains the control beside it.
pub fn info(ui: &mut Ui, text: &str) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let side = tokens.size.icon_sm;
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let ink = if response.hovered() { tokens.text.normal } else { tokens.text.faint };
    ui.painter().circle_stroke(rect.center(), side / 2.0 - 1.0, Stroke::new(1.0, ink));
    ui.painter().text(rect.center() + vec2(0.0, 0.5), Align2::CENTER_CENTER, "i", FontId::new(side * 0.68, theme::semibold()), ink);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("About: {text}")));
    response.on_hover_ui(|ui| {
        ui.set_max_width(300.0);
        ui.label(RichText::new(text).size(tokens.font.label));
    })
}

/// A small section or field label: the text face, semibold, muted, as written (sentence case).
/// Capitals with letter spacing are kept for status badges only (see [`badge`]).
pub fn hud(ui: &mut Ui, text: &str) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let galley = ui.painter().layout_no_wrap(text.to_owned(), FontId::new(tokens.font.label, theme::semibold()), tokens.text.muted);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, tokens.text.muted);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    response
}

fn hud_job(text: &str, tokens: &Tokens, color: Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    let format = egui::TextFormat {
        font_id: FontId::new(tokens.font.hud, theme::hud()),
        color,
        extra_letter_spacing: tokens.font.hud * HUD_TRACKING,
        ..Default::default()
    };
    job.append(&text.to_uppercase(), 0.0, format);
    job
}

/// A section heading: a small semibold label and an optional "i".
pub fn section(ui: &mut Ui, title: &str, help: Option<&str>) {
    let tokens = Tokens::get(ui.ctx());
    ui.add_space(tokens.space.stack);
    ui.horizontal(|ui| {
        hud(ui, title);
        if let Some(help) = help {
            info(ui, help);
        }
    });
    ui.add_space(tokens.space.tight);
}

/// A section heading with controls after it on the same row (a copy button, "Use"), spaced
/// like [`section`]. Calling `section` inside `ui.horizontal` turns its space above into space
/// to the left, so its label would sit further in than the labels around it.
pub fn section_with(ui: &mut Ui, title: &str, help: Option<&str>, trailing: impl FnOnce(&mut Ui)) {
    let tokens = Tokens::get(ui.ctx());
    ui.add_space(tokens.space.stack);
    ui.horizontal(|ui| {
        hud(ui, title);
        if let Some(help) = help {
            info(ui, help);
        }
        trailing(ui);
    });
    ui.add_space(tokens.space.tight);
}

/// Lays out `groups` groups of controls in as few rows as fit. A group never breaks: it moves to
/// the next row whole when the rest of the current one is too narrow, so a hint stays beside its
/// control and a row of buttons never falls into steps (`horizontal_wrapped` wraps widget by
/// widget, and a zero-sized allocation there starts a new row half a control lower).
/// `add(ui, n)` draws group `n`, centred on its row. Rows are planned from the groups' widths in
/// the previous frame; the first frame puts every group on one row.
pub fn flow(ui: &mut Ui, id_salt: impl egui::AsIdSalt, groups: usize, mut add: impl FnMut(&mut Ui, usize)) {
    let id = ui.make_persistent_id(id_salt);
    let widths: Vec<f32> = ui.ctx().data(|data| data.get_temp(id)).unwrap_or_default();
    let room = ui.available_width();
    let gap = ui.spacing().item_spacing.x;
    let mut rows: Vec<Vec<usize>> = Vec::new();
    let mut used = 0.0;
    for group in 0..groups {
        let width = widths.get(group).copied().unwrap_or(0.0);
        match rows.last_mut() {
            Some(row) if used + gap + width <= room => {
                row.push(group);
                used += gap + width;
            }
            _ => {
                rows.push(vec![group]);
                used = width;
            }
        }
    }
    // Each group is measured at its natural width: fields and dropdowns shrink to the room they
    // are given, and a squeezed width would look as if it fitted.
    let wide = room.max(ui.ctx().content_rect().width());
    let height = ui.spacing().interact_size.y;
    let mut measured = vec![0.0; groups];
    for row in rows {
        ui.horizontal(|ui| {
            for group in row {
                let rect = Rect::from_min_size(ui.cursor().min, vec2(wide, height));
                let builder = egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::left_to_right(egui::Align::Center));
                let placed = ui.scope_builder(builder, |ui| add(ui, group));
                measured[group] = placed.response.rect.width();
            }
        });
    }
    ui.ctx().data_mut(|data| data.insert_temp(id, measured));
}

/// A row: label (with optional "i") on the left, content on the right of a fixed column.
pub fn row(ui: &mut Ui, label: &str, help: Option<&str>, content: impl FnOnce(&mut Ui, egui::Id)) {
    /// Width of the label column of a row.
    const LABEL_COLUMN: f32 = 92.0;
    let tokens = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        let size = vec2(LABEL_COLUMN, tokens.size.control_md);
        let column = ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(LABEL_COLUMN);
            let label = ui.label(RichText::new(label).size(tokens.font.label).color(tokens.text.muted));
            if let Some(help) = help {
                info(ui, help);
            }
            label
        });
        content(ui, column.inner.id);
    });
}

/// A selectable chip (sizes, filters, modes). Shows its state with a fill and a hairline.
pub fn chip(ui: &mut Ui, label: &str, selected: bool) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let font = FontId::new(tokens.font.label, FontFamily::Proportional);
    let galley = ui.painter().layout_no_wrap(label.to_owned(), font, tokens.text.normal);
    let size = vec2(galley.size().x + CHIP_PAD, tokens.size.control_sm);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let fill = if selected {
        tokens.accent.soft
    } else if response.hovered() && enabled {
        tokens.state.hover
    } else {
        Color32::TRANSPARENT
    };
    let edge = if selected { tokens.accent.solid.gamma_multiply(0.55) } else { tokens.line.control_edge };
    let radius = CornerRadius::same(tokens.radius.control);
    ui.painter().rect(rect, radius, fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    let ink = if !enabled {
        tokens.text.disabled
    } else if selected {
        tokens.text.normal
    } else {
        tokens.text.muted
    };
    ui.painter().galley_with_override_text_color(rect.center() - galley.size() / 2.0, galley, ink);
    focus_ring(ui, &response, rect, radius, &tokens);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, label));
    response
}

/// Room a chip's label takes around it, both sides together.
const CHIP_PAD: f32 = 20.0;

/// The width [`chip`] takes for `label`, to decide what fits before drawing.
pub fn chip_width(ui: &Ui, label: &str) -> f32 {
    let tokens = Tokens::get(ui.ctx());
    ui.painter().layout_no_wrap(label.to_owned(), FontId::new(tokens.font.label, FontFamily::Proportional), tokens.text.normal).size().x + CHIP_PAD
}

/// The width [`menu_chip`] takes for `label`.
pub fn menu_chip_width(ui: &Ui, label: &str) -> f32 {
    let tokens = Tokens::get(ui.ctx());
    chip_width(ui, label) + tokens.size.icon_sm + tokens.space.inline
}

/// A chip that opens a menu (the controls that did not fit a row): its label and a chevron.
/// `open` shows it pressed while its menu is open. Named `name` for assistive technology.
pub fn menu_chip(ui: &mut Ui, label: &str, name: &str, open: bool) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::new(tokens.font.label, FontFamily::Proportional), tokens.text.normal);
    let (rect, response) = ui.allocate_exact_size(vec2(menu_chip_width(ui, label), tokens.size.control_sm), Sense::click());
    let enabled = ui.is_enabled();
    let fill = if open {
        tokens.accent.soft
    } else if response.hovered() && enabled {
        tokens.state.hover
    } else {
        Color32::TRANSPARENT
    };
    let edge = if open { tokens.accent.solid.gamma_multiply(0.55) } else { tokens.line.control_edge };
    let radius = CornerRadius::same(tokens.radius.control);
    ui.painter().rect(rect, radius, fill, Stroke::new(1.0, edge), egui::StrokeKind::Inside);
    let ink = if !enabled {
        tokens.text.disabled
    } else if open || response.hovered() {
        tokens.text.normal
    } else {
        tokens.text.muted
    };
    let left = rect.left() + CHIP_PAD / 2.0;
    ui.painter().galley_with_override_text_color(pos2(left, rect.center().y - galley.size().y / 2.0), galley.clone(), ink);
    let chevron = Rect::from_center_size(
        pos2(left + galley.size().x + tokens.space.inline + tokens.size.icon_sm / 2.0, rect.center().y),
        vec2(tokens.size.icon_sm, tokens.size.icon_sm),
    );
    icons::paint(ui, chevron, Icon::ChevronDown, tokens.size.icon_sm, ink);
    focus_ring(ui, &response, rect, radius, &tokens);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, name));
    response
}

/// A small coloured tag: "NEW", a price, a capability.
/// Room a badge's text takes around it: horizontal, vertical.
const BADGE_PAD: egui::Vec2 = vec2(10.0, 6.0);

/// The width [`badge`] will take for `text`, to decide what fits before drawing.
pub fn badge_width(ui: &Ui, text: &str) -> f32 {
    let tokens = Tokens::get(ui.ctx());
    ui.painter().layout_job(hud_job(text, &tokens, Color32::PLACEHOLDER)).size().x + BADGE_PAD.x
}

pub fn badge(ui: &mut Ui, text: &str, color: Color32) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let job = hud_job(text, &tokens, color);
    let galley = ui.painter().layout_job(job);
    let size = galley.size() + BADGE_PAD;
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_stroke(rect, CornerRadius::same(tokens.radius.control), Stroke::new(1.0, color.gamma_multiply(0.6)), egui::StrokeKind::Inside);
    ui.painter().galley(rect.center() - galley.size() / 2.0, galley, color);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text));
    response
}

/// A docked panel's header: title in the title role over a hairline.
pub fn panel_header(ui: &mut Ui, title: &str) {
    let tokens = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), tokens.size.panel_header), Sense::hover());
    let font = FontId::new(tokens.font.title, theme::semibold());
    ui.painter().text(pos2(rect.left() + tokens.space.pad_panel, rect.center().y), Align2::LEFT_CENTER, title, font, tokens.text.normal);
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, tokens.hairline());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, title));
}

/// A page title in the display face.
pub fn page_title(ui: &mut Ui, title: &str) {
    let tokens = Tokens::get(ui.ctx());
    ui.label(RichText::new(title).family(theme::display()).size(tokens.font.display).color(tokens.text.normal));
}

/// One row of a list. Selection is a quiet neutral fill.
pub fn list_row(ui: &mut Ui, icon: Option<Icon>, label: &str, detail: &str, selected: bool) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), tokens.size.control_md), Sense::click());
    let fill = match (selected, response.hovered()) {
        (true, _) => tokens.state.selected,
        (false, true) => tokens.state.hover,
        (false, false) => Color32::TRANSPARENT,
    };
    ui.painter().rect_filled(rect, CornerRadius::same(tokens.radius.control), fill);
    let mut x = rect.left() + tokens.space.item;
    if let Some(icon) = icon {
        let icon_rect = Rect::from_center_size(pos2(x + 8.0, rect.center().y), vec2(16.0, 16.0));
        icons::paint(ui, icon_rect, icon, 16.0, if selected { tokens.text.normal } else { tokens.text.muted });
        x += 16.0 + ICON_GAP;
    }
    let detail_galley = (!detail.is_empty())
        .then(|| ui.painter().layout_no_wrap(detail.to_owned(), FontId::new(tokens.font.caption, FontFamily::Proportional), tokens.text.faint));
    let detail_width = detail_galley.as_ref().map_or(0.0, |galley| galley.size().x + tokens.space.item);
    let name = elided(
        ui,
        label,
        FontId::new(tokens.font.body, FontFamily::Proportional),
        tokens.text.normal,
        rect.right() - x - detail_width - tokens.space.item,
    );
    ui.painter().galley(pos2(x, rect.center().y - name.size().y / 2.0), name, tokens.text.normal);
    if let Some(galley) = detail_galley {
        ui.painter().galley(
            pos2(rect.right() - tokens.space.item - galley.size().x, rect.center().y - galley.size().y / 2.0),
            galley,
            tokens.text.faint,
        );
    }
    focus_ring(ui, &response, rect.shrink(FOCUS), CornerRadius::same(tokens.radius.control), &tokens);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, label));
    response
}

/// One line of text laid out to at most `width`, ending in an ellipsis where it would not fit.
pub fn elided(ui: &Ui, text: &str, font: FontId, ink: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::simple_singleline(text.to_owned(), font, ink);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    ui.painter().layout_job(job)
}

/// A single-line text field in the house style, named by `label` (shown as its placeholder too).
pub fn text_field(ui: &mut Ui, text: &mut String, label: &str, width: f32) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let font = FontId::new(tokens.font.body, FontFamily::Proportional);
    let response = ui
        .scope(|ui| {
            ui.visuals_mut().selection.stroke = Stroke::new(1.0, tokens.line.control_edge);
            ui.add(
                egui::TextEdit::singleline(text)
                    .desired_width(width)
                    .font(font)
                    .hint_text(RichText::new(label).color(tokens.text.faint))
                    .margin(egui::Margin::symmetric(8, 6))
                    .align(Align2::LEFT_CENTER),
            )
        })
        .inner;
    name_text_input(&response, egui::Role::TextInput, text, label);
    focus_ring(ui, &response, response.rect, CornerRadius::same(tokens.radius.control), &tokens);
    response
}

/// A single-line field for a number, empty for none; `hint` shows while it is empty, `label` is
/// its name. While it has the focus it shows what was typed ("7." on the way to "7.5"), and the
/// new number comes back as soon as the text is one.
pub fn number_field(ui: &mut Ui, id_salt: &str, value: Option<f64>, hint: &str, label: &str, width: f32) -> Option<Option<f64>> {
    let id = ui.scope_id().with(("number-field", id_salt));
    let typed: Option<String> = ui.data(|data| data.get_temp(id));
    let mut text = typed.unwrap_or_else(|| value.map(|value| value.to_string()).unwrap_or_default());
    let response = text_field(ui, &mut text, hint, width);
    name_text_input(&response, egui::Role::TextInput, &text, label);
    let changed = response.changed().then(|| text.trim().replace(',', ".")).and_then(|text| {
        let number = text.parse::<f64>().ok().filter(|number| number.is_finite());
        (number.is_some() || text.is_empty()).then_some(number)
    });
    let typing = response.has_focus();
    ui.data_mut(|data| {
        if typing {
            data.insert_temp(id, text);
        } else {
            data.remove::<String>(id);
        }
    });
    changed
}

/// Gives a text field an accessible name (its placeholder alone is not a name).
fn name_text_input(response: &Response, role: egui::Role, text: &str, label: &str) {
    let enabled = response.enabled();
    response.widget_info(|| {
        let mut info = egui::WidgetInfo::text_edit(enabled, text, text, label);
        info.role = role;
        info.label = Some(label.to_owned());
        info
    });
}

/// A multi-line text field (prompts, notes), `rows` lines high at least.
pub fn text_area(ui: &mut Ui, text: &mut String, label: &str, rows: usize, id: egui::Id) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let font = FontId::new(tokens.font.body, FontFamily::Proportional);
    let response = ui
        .scope(|ui| {
            ui.visuals_mut().selection.stroke = Stroke::new(1.0, tokens.line.control_edge);
            ui.add(
                egui::TextEdit::multiline(text)
                    .id(id)
                    .desired_width(f32::INFINITY)
                    .desired_rows(rows)
                    .font(font)
                    .hint_text(RichText::new(label).color(tokens.text.faint))
                    .margin(egui::Margin::symmetric(10, 8)),
            )
        })
        .inner;
    name_text_input(&response, egui::Role::MultilineTextInput, text, label);
    focus_ring(ui, &response, response.rect, CornerRadius::same(tokens.radius.control), &tokens);
    response
}

/// A slider's value as the number people read on it: `0.7`, not the `0.699999988…` that a 32-bit
/// float holds.
pub fn exact(value: f32) -> f64 {
    (f64::from(value) * 1e4).round() / 1e4
}

/// A horizontal slider: a thin groove, filled up to a round knob. Arrow keys move it by `step`,
/// counted from the low end. Only a move snaps to the steps: a value between them stays as it is
/// until someone changes it.
/// Senses drags only, so `drag_started`/`drag_stopped` bracket every pointer change.
pub fn slider(ui: &mut Ui, value: &mut f32, range: RangeInclusive<f32>, step: f32, width: f32, label: &str) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let enabled = ui.is_enabled();
    let (rect, mut response) = ui.allocate_exact_size(vec2(width, tokens.size.control_md), Sense::drag());
    let (low, high) = (*range.start(), *range.end());
    let step = if step > 0.0 { step } else { 1.0 };
    let before = *value;
    let mut moved = false;
    let travel = rect.shrink2(vec2(SLIDER_KNOB, 0.0)).x_range();
    if let Some(pointer) = response.interact_pointer_pos()
        && travel.span() > 0.0
    {
        *value = low + ((pointer.x - travel.min) / travel.span()).clamp(0.0, 1.0) * (high - low);
        moved = true;
    }
    if response.has_focus() {
        ui.memory_mut(|memory| memory.set_focus_lock_filter(response.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        let presses = ui.input(|input| input.num_presses(egui::Key::ArrowRight) as f32 - input.num_presses(egui::Key::ArrowLeft) as f32);
        *value += presses * step;
        moved |= presses != 0.0;
    }
    if moved && high > low {
        *value = (low + ((*value - low) / step).round() * step).clamp(low, high);
        if (*value - before).abs() > f32::EPSILON {
            response.mark_changed();
        }
    }
    let fraction = if high > low { ((*value - low) / (high - low)).clamp(0.0, 1.0) } else { 0.0 };
    let knob = pos2(travel.min + fraction * travel.span(), rect.center().y);
    let groove = Rect::from_min_max(pos2(travel.min, knob.y - SLIDER_GROOVE / 2.0), pos2(travel.max, knob.y + SLIDER_GROOVE / 2.0));
    let painter = ui.painter();
    painter.rect_filled(groove, SLIDER_GROOVE / 2.0, tokens.line.control_edge);
    let filled = Rect::from_min_max(groove.min, pos2(knob.x, groove.max.y));
    painter.rect_filled(filled, SLIDER_GROOVE / 2.0, if enabled { tokens.accent.solid } else { tokens.text.disabled });
    painter.circle(knob, SLIDER_KNOB, tokens.surface.knob, Stroke::new(1.0, tokens.line.control_edge));
    if response.has_focus() {
        painter.circle_stroke(knob, SLIDER_KNOB + FOCUS, Stroke::new(FOCUS, tokens.line.focus));
    }
    response.widget_info(|| egui::WidgetInfo::slider(enabled, f64::from(*value), label));
    response
}

/// An on/off switch with its label; the whole row is the hit target.
pub fn toggle(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    /// Size of the switch track.
    const TRACK: egui::Vec2 = egui::vec2(30.0, 17.0);
    let tokens = Tokens::get(ui.ctx());
    let galley = ui.painter().layout_no_wrap(label.to_owned(), FontId::new(tokens.font.body, FontFamily::Proportional), tokens.text.normal);
    let size = vec2(TRACK.x + ICON_GAP + galley.size().x, tokens.size.control_sm.max(TRACK.y));
    let (rect, mut response) = ui.allocate_exact_size(size, Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let track = Rect::from_min_size(pos2(rect.left(), rect.center().y - TRACK.y / 2.0), TRACK);
    let enabled = ui.is_enabled();
    let fill = if *on && enabled { tokens.accent.strong } else { tokens.line.control_edge };
    ui.painter().rect_filled(track, CornerRadius::same((TRACK.y / 2.0) as u8), fill);
    let knob_x = if *on { track.right() - TRACK.y / 2.0 } else { track.left() + TRACK.y / 2.0 };
    ui.painter().circle_filled(pos2(knob_x, track.center().y), TRACK.y / 2.0 - 2.5, tokens.surface.knob);
    let ink = if enabled { tokens.text.normal } else { tokens.text.disabled };
    ui.painter().galley_with_override_text_color(pos2(track.right() + ICON_GAP, rect.center().y - galley.size().y / 2.0), galley, ink);
    focus_ring(ui, &response, track, CornerRadius::same((TRACK.y / 2.0) as u8), &tokens);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, *on, label));
    response
}

/// Five stars; a click sets the rating, a click on the current rating clears it.
pub fn rating(ui: &mut Ui, value: u8, label: &str) -> Option<u8> {
    let tokens = Tokens::get(ui.ctx());
    let mut chosen = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        for star in 1..=5u8 {
            let (rect, response) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
            let lit = star <= value;
            let color = if lit {
                tokens.status.badge
            } else if response.hovered() {
                tokens.text.muted
            } else {
                tokens.text.disabled
            };
            if lit {
                // A filled star: the outline icon over a filled shape of the same colour.
                ui.painter().circle_filled(rect.center(), 3.0, color);
            }
            icons::paint(ui, rect, Icon::Star, 16.0, color);
            let name = format!("{label}: {star} star{}", if star == 1 { "" } else { "s" });
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, lit, &name));
            if response.on_hover_text(&name).clicked() {
                chosen = Some(if value == star { 0 } else { star });
            }
        }
    });
    chosen
}

/// A thin progress bar, `fraction` 0..1; `None` animates (unknown progress).
pub fn progress(ui: &mut Ui, fraction: Option<f32>, width: f32) -> Response {
    let tokens = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(width, 3.0), Sense::hover());
    ui.painter().rect_filled(rect, 1.5, tokens.line.divider);
    match fraction {
        Some(fraction) => {
            let filled = Rect::from_min_size(rect.min, vec2(rect.width() * fraction.clamp(0.0, 1.0), rect.height()));
            ui.painter().rect_filled(filled, 1.5, tokens.accent.solid);
        }
        None => {
            let time = ui.input(|input| input.time) as f32;
            let start = (time * 0.7).fract();
            let x0 = rect.left() + rect.width() * start;
            let x1 = (x0 + rect.width() * 0.3).min(rect.right());
            ui.painter().rect_filled(Rect::from_min_max(pos2(x0, rect.top()), pos2(x1, rect.bottom())), 1.5, tokens.accent.solid);
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
        }
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, "Progress"));
    response
}

/// A centred message for an empty area, with an optional action button. Returns its click.
pub fn empty_state(ui: &mut Ui, icon: Icon, title: &str, body: &str, action: Option<&str>) -> bool {
    let tokens = Tokens::get(ui.ctx());
    let mut clicked = false;
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.25).max(tokens.space.section));
        icons::show(ui, icon, 24.0, tokens.text.faint);
        ui.add_space(tokens.space.item);
        ui.label(RichText::new(title).family(theme::semibold()).size(tokens.font.title).color(tokens.text.normal));
        ui.add_space(tokens.space.tight);
        ui.label(RichText::new(body).size(tokens.font.body).color(tokens.text.muted));
        if let Some(action) = action {
            ui.add_space(tokens.space.section);
            clicked = button(ui, action, Variant::Secondary).clicked();
        }
    });
    clicked
}

/// A framed card on the raised surface (dialogs' inner blocks, model cards).
pub fn card_frame(tokens: &Tokens) -> egui::Frame {
    egui::Frame::new()
        .fill(tokens.surface.raised)
        .stroke(Stroke::new(1.0, tokens.line.divider))
        .corner_radius(CornerRadius::same(tokens.radius.surface))
        .inner_margin(egui::Margin::same(12))
}

/// Muted small text.
pub fn faint(ui: &mut Ui, text: impl Into<String>) -> Response {
    let tokens = Tokens::get(ui.ctx());
    ui.label(RichText::new(text.into()).size(tokens.font.caption).color(tokens.text.faint))
}

/// Muted body text.
pub fn muted(ui: &mut Ui, text: impl Into<String>) -> Response {
    let tokens = Tokens::get(ui.ctx());
    ui.label(RichText::new(text.into()).size(tokens.font.body).color(tokens.text.muted))
}

/// A value in the mono face (sizes, seeds, prices).
/// Narrowest room [`fitted`] still draws text into; below it, nothing is drawn.
const FITTED_MIN: f32 = 24.0;

/// One line of text cut with "…" to the room left in the row (a cost line beside buttons). The
/// whole text stays in the tooltip and the accessible name. `None` when there is no room at all.
pub fn fitted(ui: &mut Ui, text: &str, font: FontId, ink: Color32) -> Option<Response> {
    let room = ui.available_width();
    if room < FITTED_MIN {
        return None;
    }
    let full = ui.painter().layout_no_wrap(text.to_owned(), font.clone(), ink).size().x;
    let galley = elided(ui, text, font, ink, room);
    let cut = galley.size().x + 0.5 < full;
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, ink);
    let owned = text.to_owned();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &owned));
    Some(if cut { response.on_hover_text(text) } else { response })
}

pub fn mono(ui: &mut Ui, text: impl Into<String>) -> Response {
    let tokens = Tokens::get(ui.ctx());
    ui.label(RichText::new(text.into()).family(FontFamily::Monospace).size(tokens.font.mono).color(tokens.text.muted))
}

/// Narrowest a dropdown gets in a cramped row.
const MIN_DROPDOWN: f32 = 90.0;

/// A dropdown over `options` (value, label); returns the new value when the user picks one.
pub fn dropdown<T: Clone + PartialEq>(ui: &mut Ui, id: &str, label: &str, current: &T, options: &[(T, String)], width: f32) -> Option<T> {
    let mut picked = None;
    let shown = options.iter().find(|(value, _)| value == current).map_or_else(|| "—".to_owned(), |(_, text)| text.clone());
    // A long choice ("Square 1:1 (1024 x 1024)") is cut with "…" instead of widening the
    // dropdown, and the dropdown never takes more than the room left (a panel would grow).
    let width = width.min(ui.available_width()).max(MIN_DROPDOWN);
    let response = egui::ComboBox::from_id_salt(id).selected_text(shown).width(width).truncate().show_ui(ui, |ui| {
        for (value, text) in options {
            if ui.selectable_label(value == current, text).clicked() {
                picked = Some(value.clone());
                // A choice made through the accessibility tree (a screen reader) is no pointer
                // click, which is what closes the list on its own.
                ui.close();
            }
        }
    });
    response.response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, label));
    picked
}

/// A [`slider`] whose groove starts at the cursor, so it lines up with the fields of a value
/// column above and below it; the knob at either end reaches its radius past the groove.
pub fn slider_flush(ui: &mut Ui, value: &mut f32, range: RangeInclusive<f32>, step: f32, width: f32, label: &str) -> Response {
    ui.add_space(-SLIDER_KNOB);
    slider(ui, value, range, step, width + 2.0 * SLIDER_KNOB, label)
}

/// Height of the fade at a scrolled area's cut edge.
const SCROLL_FADE: f32 = 28.0;
/// Opacity of a scroll bar's thin handle while the pointer is elsewhere, in an area that shows
/// [`scroll_fade`]: with the fade it says that more follows (floating bars hide it otherwise).
const SCROLL_HINT: f32 = 0.5;

/// Shows the thin scroll handle of the areas `ui` adds from now on while they can scroll, not
/// only on hover. Use with [`scroll_fade`].
pub fn scroll_hint(ui: &mut Ui) {
    ui.spacing_mut().scroll.dormant_handle_opacity = SCROLL_HINT;
}

/// Fades the bottom (and the top) of a scrolled area into `fill` where more content is hidden
/// there: a row cut in half then reads as "more below" (the floating scroll bars show only on
/// hover). Call right after the area, with its output.
pub fn scroll_fade<R>(ui: &Ui, output: &egui::scroll_area::ScrollAreaOutput<R>, fill: Color32) {
    let rect = output.inner_rect;
    let height = SCROLL_FADE.min(rect.height() / 3.0);
    let below = output.content_size.y - output.state.clamped_offset().y - rect.height();
    let above = output.state.clamped_offset().y;
    let ramp = |angle: f32| crate::fx::gradients::LinearGradient::new(angle, &[(0.0, fade(fill, 0.0)), (0.55, fade(fill, 0.6)), (1.0, fill)]);
    // Each fade grows in over its first few points of hidden content, so it never pops in.
    for (hidden, band, angle) in [
        (below, Rect::from_min_max(pos2(rect.left(), rect.bottom() - height), rect.max), 180.0),
        (above, Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + height)), 0.0),
    ] {
        if hidden > 0.5 {
            let mut mesh = crate::fx::gradients::linear_gradient_mesh(ui.ctx(), band, CornerRadius::ZERO, &ramp(angle), 2);
            let strength = (hidden / height).clamp(0.0, 1.0);
            for vertex in &mut mesh.vertices {
                vertex.color = fade(vertex.color, strength);
            }
            ui.painter().add(mesh);
        }
    }
}
