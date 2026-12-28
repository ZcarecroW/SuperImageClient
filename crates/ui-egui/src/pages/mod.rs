//! The pages, plus what several of them share: image tiles, the inspector, dropping and pasting
//! images, importing and exporting.

pub mod assistant;
pub mod chat;
pub mod create;
pub mod inspector;
pub mod library;
pub mod models;
pub mod queue;
pub mod settings;
pub mod stats;
pub mod tools;

use std::path::PathBuf;

use egui::{Color32, CornerRadius, Rect, Response, Sense, Stroke, Ui, vec2};
use jiff::civil::Date;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use serde_json::json;
use superimage_core::{ImageId, LibraryImage};
use superimage_engine::NoticeKind;
use superimage_engine::commands as c;

use crate::app::{App, Page};
use crate::icons::{self, Icon};
use crate::theme::Tokens;

/// A square-cropped library thumbnail with selection ring, favourite heart and rating dots.
/// Returns the tile's response (click selects, double click opens).
pub fn image_tile(app: &mut App, ui: &mut Ui, image: &LibraryImage, side: f32, selected: bool) -> Response {
    let t = Tokens::get(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::ZERO, t.surface.sunken);
    match app.images.thumb(image.id) {
        Some(texture) => {
            let [w, h] = texture.resolution().map(|v| v as f32);
            painter.image(texture.id(), rect, cover_uv(w, h), Color32::WHITE);
        }
        None if app.images.failed(crate::images::ImageKey::Thumb(image.id)) => {
            icons::paint(ui, rect, Icon::Warning, 24.0, t.text.faint);
        }
        None => {}
    }
    if image.is_video() {
        let badge = Rect::from_min_size(rect.left_top() + vec2(6.0, 6.0), vec2(22.0, 22.0));
        painter.rect_filled(badge, CornerRadius::same(t.radius.control), t.surface.scrim);
        icons::paint(ui, badge, Icon::Video, 16.0, Color32::WHITE);
    }
    if image.favorite {
        let heart = Rect::from_min_size(rect.right_top() + vec2(-28.0, 6.0), vec2(22.0, 22.0));
        painter.rect_filled(heart, CornerRadius::same(t.radius.control), t.surface.scrim);
        icons::paint(ui, heart, Icon::Heart, 16.0, t.status.bad.fg);
    }
    if image.rating > 0 {
        for star in 0..image.rating {
            let center = rect.left_bottom() + vec2(10.0 + f32::from(star) * 8.0, -9.0);
            painter.circle_filled(center, 2.6, t.status.badge);
        }
    }
    let hovered = response.hovered();
    if selected || hovered {
        let color = if selected { t.accent.solid } else { t.line.dashed };
        painter.rect_stroke(rect.shrink(1.0), CornerRadius::ZERO, Stroke::new(if selected { 2.0 } else { 1.0 }, color), egui::StrokeKind::Inside);
    }
    let name = image.display_name();
    // The library number keeps pictures with the same prompt apart for a screen reader.
    let spoken = format!("#{} {name}", image.id);
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::ListBoxOption, true, selected, &spoken));
    response.on_hover_text(format!("{name}\n{} · {}×{}", image.model_title, image.width, image.height))
}

/// UV rectangle that crops a `w`×`h` texture to fill a square.
pub fn cover_uv(w: f32, h: f32) -> Rect {
    if w <= 0.0 || h <= 0.0 {
        return Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    }
    if w > h {
        let share = h / w;
        Rect::from_min_max(egui::pos2((1.0 - share) / 2.0, 0.0), egui::pos2((1.0 + share) / 2.0, 1.0))
    } else {
        let share = w / h;
        Rect::from_min_max(egui::pos2(0.0, (1.0 - share) / 2.0), egui::pos2(1.0, (1.0 + share) / 2.0))
    }
}

/// The rectangle a `w`×`h` picture takes when fitted into `area` (letterboxed).
pub fn fit(area: Rect, w: f32, h: f32) -> Rect {
    if w <= 0.0 || h <= 0.0 {
        return area;
    }
    let scale = (area.width() / w).min(area.height() / h);
    Rect::from_center_size(area.center(), vec2(w * scale, h * scale))
}

/// Selection with Ctrl (toggle) and Shift (range over `order`), like a file manager.
pub fn select_click(app: &mut App, ui: &Ui, id: ImageId, order: &[ImageId]) {
    let (ctrl, shift) = ui.input(|input| (input.modifiers.command, input.modifiers.shift));
    let mut ids = app.session.selection().images.clone();
    if ctrl {
        if let Some(position) = ids.iter().position(|selected| *selected == id) {
            ids.remove(position);
        } else {
            ids.push(id);
        }
    } else if shift && let Some(anchor) = app.session.focused_image() {
        let (from, to) = (order.iter().position(|x| *x == anchor), order.iter().position(|x| *x == id));
        if let (Some(from), Some(to)) = (from, to) {
            let (low, high) = (from.min(to), from.max(to));
            ids = order[low..=high].to_vec();
        }
    } else {
        ids = vec![id];
    }
    let raw: Vec<i64> = ids.iter().map(|id| id.0).collect();
    app.run(c::LIBRARY_SELECT, json!({"ids": raw, "focus": id.0}));
}

/// Files dropped on the window.
pub fn dropped_files(app: &mut App, paths: Vec<PathBuf>) {
    let Some(first) = paths.first().cloned() else { return };
    match app.ui.page {
        Page::Tools => {
            app.tools.set_input(first.to_string_lossy().into_owned());
            app.toast(NoticeKind::Info, "Image ready", "It is the input of the tool.");
        }
        Page::Create if crate::gallery::actions::takes_reference(app) => {
            crate::gallery::actions::use_as_reference(app, json!(first.to_string_lossy()));
        }
        _ => import_paths(app, paths),
    }
}

/// An image pasted from the clipboard (PNG bytes): stored as a file first, then like a drop.
pub fn pasted_image(app: &mut App, png: Vec<u8>) {
    let dir = app.session.services().data_dir.join("pasted");
    let path = dir.join(format!("pasted-{}.png", superimage_core::now_millis()));
    match superimage_platform::write_atomic(&path, &png) {
        Ok(()) => dropped_files(app, vec![path]),
        Err(error) => app.toast(NoticeKind::Error, "Couldn't paste the image", error.to_string()),
    }
}

fn import_paths(app: &mut App, paths: Vec<PathBuf>) {
    let count = paths.len();
    let paths: Vec<String> = paths.into_iter().map(|path| path.to_string_lossy().into_owned()).collect();
    if app.run(c::LIBRARY_IMPORT, json!({"paths": paths})).is_some() {
        app.toast(NoticeKind::Info, "Importing", format!("{} into the library.", crate::widgets::count(count, "image", "images")));
    }
}

/// File → Import images…
pub fn import_files(app: &mut App) {
    let picked = app.platform.pick_images.as_ref().map(|pick| pick(true)).unwrap_or_default();
    if !picked.is_empty() {
        import_paths(app, picked);
    }
}

/// File → Export selection as ZIP…
pub fn export_selection(app: &mut App) {
    let mut ids: Vec<i64> = app.session.selection().images.iter().map(|id| id.0).collect();
    if ids.is_empty() {
        ids.extend(app.session.focused_image().map(|id| id.0));
    }
    let Some(path) = app.platform.pick_save.as_ref().and_then(|pick| pick("superimage-export.zip", "zip")) else { return };
    if app.run(c::LIBRARY_EXPORT_ZIP, json!({"ids": ids, "path": path})).is_some() {
        app.toast(NoticeKind::Info, "Exporting", format!("{} → {}", crate::widgets::count(ids.len(), "image", "images"), path.display()));
    }
}

/// Unix milliseconds in this computer's time zone.
pub fn local_time(millis: i64) -> Option<ZonedDateTime> {
    Some(Timestamp::from_millisecond(millis).ok()?.to_zoned_datetime(TimeZone::system()))
}

/// Whole days from one date to another.
pub fn days_between(from: Date, to: Date) -> i64 {
    to.duration_since(from).as_hours() / 24
}

/// "3 min ago", "yesterday 14:02", "2026-11-30".
pub fn when(millis: i64) -> String {
    let Some(time) = local_time(millis) else { return String::new() };
    let now = ZonedDateTime::now();
    let minutes = now.duration_since(&time).as_mins();
    match minutes {
        ..1 => "just now".to_owned(),
        1..60 => format!("{minutes} min ago"),
        _ if time.date() == now.date() => time.strftime("%H:%M").to_string(),
        _ if days_between(time.date(), now.date()) == 1 => format!("yesterday {}", time.strftime("%H:%M")),
        _ => time.date().to_string(),
    }
}
