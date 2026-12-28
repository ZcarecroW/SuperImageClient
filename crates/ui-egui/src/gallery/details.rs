//! The details panel beside every grid: one picture (its preview, actions, prompt and
//! settings), several pictures (what can be done with all of them), or a hint when nothing is
//! selected. Library pictures add their title, rating, tags, family, Claude's critique and notes
//! (`pages::inspector`).

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Ui, Vec2, vec2};
use superimage_core::remote::RemoteImage;
use superimage_engine::NoticeKind;

use super::actions::{self, Action};
use super::{Item, Key, Source, picks};
use crate::app::App;
use crate::icons::{self, Icon};
use crate::theme::Tokens;
use crate::widgets::{self, Variant};

/// The actions offered as buttons for one picture, in two columns.
const SINGLE: [Action; 6] = [Action::ViewLarge, Action::SaveTo, Action::Copy, Action::OpenWith, Action::UseValues, Action::UseAsReference];
/// The actions offered for several pictures.
const MULTIPLE: [Action; 6] = [Action::SaveTo, Action::Copy, Action::Compare, Action::Import, Action::ShowInFolder, Action::Delete];

/// Narrowest work area the details panel leaves when it docks; below that it floats.
pub const MIN_WORK_AREA: f32 = 520.0;

/// Whether the details panel is wanted on this page now: switched on, and a picture picked.
pub fn wanted(app: &App, source: Source) -> bool {
    app.ui.show_inspector && !picks(app, source).selected.is_empty()
}

/// Docks the details panel on the right when the page keeps at least [`MIN_WORK_AREA`] for its
/// work area after `reserved` (its other side panels). Returns true when it did not fit and
/// must float instead: call [`float`] after drawing the work area.
pub fn dock(app: &mut App, ui: &mut Ui, source: Source, id: &str, reserved: f32) -> bool {
    if !wanted(app, source) {
        return false;
    }
    let t = Tokens::get(ui.ctx());
    if ui.available_width() - reserved - t.size.inspector < MIN_WORK_AREA {
        return true;
    }
    egui::Panel::right(id.to_owned())
        .default_size(t.size.inspector)
        .size_range(280.0..=560.0)
        .resizable(true)
        .frame(Frame::NONE.fill(t.surface.panel))
        .show(ui, |ui| panel(app, ui, source));
    false
}

/// The details panel floating over the right edge of `area` (a narrow window), with the
/// popover shadow, so the work area keeps its width.
pub fn float(app: &mut App, ctx: &egui::Context, area: egui::Rect, source: Source, id: &str) {
    let t = Tokens::get(ctx);
    let width = float_width(&t, area);
    let rect = egui::Rect::from_min_max(egui::pos2(area.right() - width, area.top()), area.max);
    egui::Area::new(egui::Id::unique(id)).order(egui::Order::Foreground).fixed_pos(rect.min).constrain(false).show(ctx, |ui| {
        // The area is as large as the panel, or the mouse wheel would go to what is under it.
        ui.expand_to_include_rect(rect);
        let radius = CornerRadius::ZERO;
        crate::fx::depth::paint_shadows(ui.painter(), rect, radius, &t.fx.elevation.popover);
        ui.painter().rect_filled(rect, radius, t.surface.panel);
        ui.painter().vline(rect.left() + 0.5, rect.y_range(), egui::Stroke::new(1.0, t.line.control_edge));
        let mut inner = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        inner.set_clip_rect(rect);
        panel(app, &mut inner, source);
    });
}

/// The width the floating panel takes from `area`: pages keep their own content left of it.
pub fn float_width(t: &Tokens, area: egui::Rect) -> f32 {
    t.size.inspector.min(area.width() - 24.0).max(240.0)
}

/// The panel for `source`'s picks. Call inside a right side panel.
pub fn panel(app: &mut App, ui: &mut Ui, source: Source) {
    let t = Tokens::get(ui.ctx());
    app.gallery.shown.get_or_insert(super::Shown::Pictures(source));
    let picks = picks(app, source);
    header(app, ui, &t, if picks.selected.len() > 1 { "Selection" } else { "Details" });
    let order = app.gallery.order.clone();
    egui::ScrollArea::vertical().id_salt(("details", source == Source::Local)).auto_shrink([false, false]).show(ui, |ui| {
        Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| {
            if picks.selected.len() > 1 {
                let items = super::resolve(app, &picks.selected);
                if !items.is_empty() {
                    several(app, ui, &t, &items, &order);
                    return;
                }
            }
            let Some(item) = picks.focus.as_ref().and_then(|focus| super::resolve(app, std::slice::from_ref(focus)).into_iter().next()) else {
                widgets::empty_state(
                    ui,
                    Icon::Library,
                    "Nothing selected",
                    "Click a picture to see it here. Double-click or press Space to view it large.",
                    None,
                );
                return;
            };
            match &item {
                Item::Local(image) => crate::pages::inspector::body(app, ui, &t, image, &item, &order),
                Item::Cloud(image) => cloud(app, ui, &t, image, &item, &order),
            }
        });
    });
}

fn header(app: &mut App, ui: &mut Ui, t: &Tokens, title: &str) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), t.size.panel_header), Sense::hover());
    ui.painter().text(
        egui::pos2(rect.left() + t.space.pad_panel, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::new(t.font.title, crate::theme::semibold()),
        t.text.normal,
    );
    ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
    let close = egui::Rect::from_center_size(egui::pos2(rect.right() - t.space.pad_panel - 10.0, rect.center().y), Vec2::splat(t.size.control_sm));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(close));
    if widgets::icon_button(&mut child, Icon::Close, "Hide the details panel", t.size.control_sm, false).clicked() {
        app.ui.show_inspector = false;
    }
}

/// The picture, fitted to the panel's width. Click or double-click opens the large view.
pub fn preview(app: &mut App, ui: &mut Ui, t: &Tokens, item: &Item, order: &[Key]) {
    let width = ui.available_width();
    let (w, h) = item.size();
    let aspect = if w > 0 && h > 0 { h as f32 / w as f32 } else { 1.0 };
    let height = (width * aspect).min(width * 1.25);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let radius = CornerRadius::same(t.radius.surface);
    ui.painter().rect_filled(rect, radius, t.surface.sunken);
    match item.full(app) {
        None if item.failed(app) => {
            icons::paint(ui, rect, Icon::Warning, 32.0, t.text.faint);
        }
        Some(texture) => {
            let size = texture.resolution_vec2();
            let target = crate::pages::fit(rect, size.x, size.y);
            ui.painter().add(crate::fx::tiles::rounded_image(
                target,
                radius,
                texture.id(),
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            ));
        }
        None => crate::fx::tiles::paint_skeleton(
            ui.painter(),
            rect,
            radius,
            crate::fx::tiles::SkeletonStyle::Shimmer,
            crate::fx::tiles::skeleton_phase(ui, &t.fx),
            &t.fx,
        ),
    }
    let hover = response.hovered();
    if hover {
        let chip = egui::Rect::from_min_size(rect.right_bottom() - vec2(34.0, 34.0), Vec2::splat(28.0));
        ui.painter().rect_filled(chip, CornerRadius::same(t.radius.control), crate::fx::foundations::fade(Color32::BLACK, 0.65));
        icons::paint(ui, chip, Icon::Expand, 16.0, Color32::WHITE);
    }
    let name = item.spoken();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &name));
    if response.on_hover_text("Click to view it large (Space)").clicked() {
        actions::run(app, ui, Action::ViewLarge, std::slice::from_ref(item), order);
    }
}

/// Action buttons in two columns; each disabled with its reason when it cannot run.
pub fn action_grid(app: &mut App, ui: &mut Ui, t: &Tokens, actions_shown: &[Action], items: &[Item], order: &[Key]) {
    let gap = t.space.inline;
    let full = ui.available_width();
    let half = ((full - gap) / 2.0).floor();
    // The widest button: label, icon and padding. Labels never wrap or clip: when one does not
    // fit half the width, the buttons go one per row.
    let font = egui::FontId::new(t.font.label, crate::theme::semibold());
    let widest = actions_shown
        .iter()
        .map(|action| ui.painter().layout_no_wrap(action.label().to_owned(), font.clone(), Color32::WHITE).size().x + t.size.icon_sm + 7.0 + 28.0)
        .fold(0.0, f32::max);
    let (per_row, width) = if widest <= half { (2, half) } else { (1, full.floor()) };
    for pair in actions_shown.chunks(per_row) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for &action in pair {
                let allowed = actions::check(action, items);
                let response = ui
                    .add_enabled_ui(allowed.is_ok(), |ui| {
                        widgets::named(
                            widgets::button_full(ui, Some(action.icon()), action.label(), Variant::Secondary, width),
                            &format!(
                                "{} ({})",
                                action.label().trim_end_matches('…'),
                                if items.len() == 1 { "this picture" } else { "the selection" }
                            ),
                        )
                    })
                    .inner;
                let response = match allowed {
                    Ok(()) => response.on_hover_text(action.help()),
                    Err(reason) => response.on_disabled_hover_text(reason),
                };
                if action == Action::SaveTo && !app.session.settings().export.recent_folders.is_empty() {
                    // Recent folders first, a new one on request.
                    egui::Popup::menu(&response).show(|ui| actions::save_menu(app, ui, items));
                } else if response.clicked() {
                    actions::run(app, ui, action, items, order);
                }
            }
        });
    }
}

/// The single-picture actions (shared with the library inspector).
pub fn single_actions(app: &mut App, ui: &mut Ui, t: &Tokens, item: &Item, order: &[Key]) {
    action_grid(app, ui, t, &SINGLE, std::slice::from_ref(item), order);
    // The rest lives in the "More" menu, so the panel stays short.
    ui.add_space(t.space.tight);
    ui.horizontal(|ui| {
        let more = widgets::icon_text_button(ui, Icon::ChevronDown, "More actions", Variant::Ghost);
        egui::Popup::menu(&more).show(|ui| actions::menu(app, ui, std::slice::from_ref(item), order));
    });
}

/// A cloud picture: preview, actions, prompt and what the gallery knows about it.
fn cloud(app: &mut App, ui: &mut Ui, t: &Tokens, image: &RemoteImage, item: &Item, order: &[Key]) {
    preview(app, ui, t, item, order);
    ui.add_space(t.space.item);
    single_actions(app, ui, t, item, order);
    prompt(app, ui, t, item);
    widgets::section(ui, "Details", None);
    let mut rows: Vec<(&str, String)> = vec![("Model", image.model.clone()), ("Size", format!("{} × {}", image.width, image.height))];
    if let Some(seed) = image.seed {
        rows.push(("Seed", seed.to_string()));
    }
    if let Some(steps) = image.steps {
        rows.push(("Steps", format!("{steps}")));
    }
    if let Some(guidance) = image.guidance {
        rows.push(("Guidance", format!("{guidance}")));
    }
    if !image.created_at.is_empty() {
        rows.push(("Made", image.created_at.replace('T', " ").chars().take(16).collect()));
    }
    // Looked up each time: an import from this panel changes the answer at once.
    let local = app.session.library().by_remote_id(&image.id).ok().flatten();
    let place = match local {
        Some(copy) => format!("Supermachine gallery and your library (#{})", copy.id.0),
        None => "Supermachine gallery only (not on this computer)".to_owned(),
    };
    rows.push(("Where", place));
    facts(ui, t, &rows, &image.id.to_string());
}

/// Prompt and "avoid" text, selectable, with a copy button.
pub fn prompt(app: &mut App, ui: &mut Ui, t: &Tokens, item: &Item) {
    if item.prompt().trim().is_empty() {
        return;
    }
    widgets::section_with(ui, "Prompt", None, |ui| {
        if widgets::icon_button(ui, Icon::Copy, "Copy the prompt", t.size.control_sm, false).clicked() {
            ui.ctx().copy_text(item.prompt().to_owned());
            app.toast(NoticeKind::Success, "Copied", "The prompt is on the clipboard.");
        }
    });
    ui.add(egui::Label::new(RichText::new(item.prompt()).size(t.font.label)).selectable(true));
    if !item.negative_prompt().trim().is_empty() {
        widgets::hud(ui, "Avoid");
        ui.add(egui::Label::new(RichText::new(item.negative_prompt()).size(t.font.label).color(t.text.muted)).selectable(true));
    }
}

/// Label-value rows, values selectable.
pub fn facts(ui: &mut Ui, t: &Tokens, rows: &[(&str, String)], salt: &str) {
    egui::Grid::new(("facts", salt)).num_columns(2).spacing(vec2(t.space.section, 4.0)).show(ui, |ui| {
        for (label, value) in rows {
            ui.label(RichText::new(*label).size(t.font.label).color(t.text.faint));
            ui.add(egui::Label::new(RichText::new(value).size(t.font.label)).selectable(true).truncate());
            ui.end_row();
        }
    });
}

/// Several pictures: a strip of them, and what can be done with all of them.
fn several(app: &mut App, ui: &mut Ui, t: &Tokens, items: &[Item], order: &[Key]) {
    ui.label(RichText::new(format!("{} pictures selected", items.len())).size(t.font.title).family(crate::theme::semibold()));
    widgets::faint(ui, "Ctrl+click adds or removes one, Shift+click a range, Esc clears.");
    ui.add_space(t.space.item);
    let side = ((ui.available_width() - 3.0 * t.space.inline) / 4.0).floor();
    let shown = items.len().min(12);
    for row in items[..shown].chunks(4) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = t.space.inline;
            for item in row {
                let (rect, response) = ui.allocate_exact_size(Vec2::splat(side), Sense::click());
                let radius = CornerRadius::same(t.radius.control);
                ui.painter().rect_filled(rect, radius, t.surface.sunken);
                if let Some(texture) = item.thumb(app) {
                    let uv = crate::fx::tiles::cover_uv(texture.resolution_vec2(), rect.size());
                    ui.painter().add(crate::fx::tiles::rounded_image(rect, radius, texture.id(), uv, Color32::WHITE));
                }
                let name = item.spoken();
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &name));
                if response.on_hover_text("View it large").clicked() {
                    actions::run(app, ui, Action::ViewLarge, std::slice::from_ref(item), order);
                }
            }
        });
        ui.add_space(t.space.inline);
    }
    if items.len() > shown {
        widgets::faint(ui, format!("and {} more", items.len() - shown));
    }
    ui.add_space(t.space.item);
    action_grid(app, ui, t, &MULTIPLE, items, order);
    ui.add_space(t.space.tight);
    ui.horizontal(|ui| {
        let more = widgets::icon_text_button(ui, Icon::ChevronDown, "More actions", Variant::Ghost);
        egui::Popup::menu(&more).show(|ui| actions::menu(app, ui, items, order));
        if widgets::button(ui, "Clear selection", Variant::Ghost).clicked()
            && let Some(first) = items.first()
        {
            super::set_picks(app, first.source(), super::Picks::default());
        }
    });
}
