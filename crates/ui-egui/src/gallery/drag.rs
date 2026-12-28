//! Dragging library pictures out of the window into Explorer, Finder or another program
//! (Windows and macOS; on Linux winit has no drag source, so Copy and Show in folder stand in).
//!
//! Inside the window a picture dropped on Create's prompt box becomes the reference picture.
//!
//! A drag on a tile arms the files; when the pointer leaves the window the OS drag starts from
//! `App::ui`, which has the window handle. The OS drag loop swallows the button release, so the
//! release is put back into egui's input when the drag ends, and our own files dropped back onto
//! the window are ignored (they would be imported twice). See the `desktop-file-handoff` skill.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use egui::{Event, PointerButton, RawInput, Rect, Response, Vec2};
use serde_json::json;

use super::{Item, Key, Picks};
use crate::app::{App, Page};

/// How long after a drag our own files dropped back onto the window are still ignored.
const OWN_DROP_GRACE: Duration = Duration::from_secs(2);
/// Longest side of the picture under the pointer.
const PREVIEW_SIDE: u32 = superimage_platform::DRAG_PREVIEW_EDGE;

/// The picture shown at the pointer while it is dragged inside the window.
const GHOST_SIDE: f32 = 64.0;
const GHOST_OFFSET: f32 = 12.0;

/// The drag in progress.
pub struct DragOut {
    /// Files (and their preview PNG) ready to go when the pointer leaves the window.
    armed: Option<(Vec<PathBuf>, Vec<u8>)>,
    /// The pointer left the window with armed files: start the OS drag this frame.
    request: bool,
    ended_tx: Sender<()>,
    ended_rx: Receiver<()>,
    /// Our own files, ignored when dropped back onto the window shortly after.
    own: Vec<PathBuf>,
    own_until: Option<Instant>,
}

impl Default for DragOut {
    fn default() -> Self {
        let (ended_tx, ended_rx) = channel();
        Self { armed: None, request: false, ended_tx, ended_rx, own: Vec::new(), own_until: None }
    }
}

impl DragOut {
    /// A picture is being dragged inside the window.
    pub fn carries(&self) -> bool {
        self.armed.is_some()
    }
}

/// Lets a tile's drag carry its files out of the window. Library pictures only; the whole
/// selection goes when the dragged picture is part of it.
pub fn source(app: &mut App, response: &Response, item: &Item, picks: &Picks) {
    if !superimage_platform::DRAG_SUPPORTED || item.source() != super::Source::Local {
        return;
    }
    if response.drag_started() {
        let keys: Vec<Key> = if picks.selected.contains(&item.key()) { picks.selected.clone() } else { vec![item.key()] };
        let paths: Vec<PathBuf> = super::resolve(app, &keys).iter().filter_map(|item| item.path(app)).filter(|path| path.is_file()).collect();
        if !paths.is_empty() {
            let preview = preview_png(app, item).unwrap_or_default();
            app.gallery.drag.armed = Some((paths, preview));
        }
    }
    if response.drag_stopped() {
        let dropped = app.gallery.drag.armed.take().and(response.interact_pointer_pos());
        if dropped.is_some_and(|pos| app.ui.page == Page::Create && app.create.takes_drop_at(pos))
            && let Some(id) = super::local_id(&item.key())
        {
            super::actions::use_as_reference(app, json!(id.0));
        }
    }
    if app.gallery.drag.armed.is_some() && response.dragged() {
        ghost(app, response, item);
    }
    if app.gallery.drag.armed.is_some() && response.dragged() {
        let outside = response.ctx.input(|input| input.pointer.latest_pos().is_none_or(|pos| !input.viewport_rect().contains(pos)));
        if outside {
            app.gallery.drag.request = true;
        }
    }
}

/// The picture under the pointer while it is dragged inside the window.
fn ghost(app: &mut App, response: &Response, item: &Item) {
    let Some(pos) = response.interact_pointer_pos() else { return };
    let Some(texture) = item.thumb(app) else { return };
    response.ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    let rect = Rect::from_min_size(pos + Vec2::splat(GHOST_OFFSET), Vec2::splat(GHOST_SIDE));
    let painter = response.ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("dragged-picture")));
    let uv = crate::fx::tiles::cover_uv(texture.resolution_vec2(), rect.size());
    painter.add(crate::fx::tiles::rounded_image(rect, egui::CornerRadius::same(6), texture.id(), uv, egui::Color32::WHITE));
}

/// A small PNG of the picture for the OS to show under the pointer.
fn preview_png(app: &App, item: &Item) -> Option<Vec<u8>> {
    let Item::Local(image) = item else { return None };
    let rgba = app.session.library().thumbnail_rgba(image).ok()?;
    let picture = image::RgbaImage::from_raw(rgba.width, rgba.height, rgba.pixels)?;
    let small = image::imageops::thumbnail(&picture, PREVIEW_SIDE, PREVIEW_SIDE);
    let (width, height) = small.dimensions();
    superimage_library::encode_png(&superimage_library::Rgba { width, height, pixels: small.into_raw() }).ok()
}

/// Starts the OS drag if a tile asked for it. Call in `App::ui` after drawing (it needs the
/// window). On Windows this blocks until the drop: the window keeps its last frame meanwhile.
pub fn start_if_requested(app: &mut App, ctx: &egui::Context, window: &eframe::Frame) {
    if !std::mem::take(&mut app.gallery.drag.request) {
        return;
    }
    let Some((paths, preview)) = app.gallery.drag.armed.take() else { return };
    let ended = app.gallery.drag.ended_tx.clone();
    let repaint = ctx.clone();
    app.gallery.drag.own.clone_from(&paths);
    app.gallery.drag.own_until = None;
    let count = paths.len();
    let started = superimage_platform::start_drag(window, &paths, preview, move |_outcome| {
        let _ = ended.send(());
        repaint.request_repaint();
    });
    if let Err(error) = started {
        app.gallery.drag.own.clear();
        app.toast(
            superimage_engine::NoticeKind::Error,
            "Couldn't drag the pictures",
            format!("{error:?} ({})", crate::widgets::count(count, "file", "files")),
        );
    }
}

/// Call from `eframe::App::raw_input_hook`: puts back the button release the OS drag loop
/// swallowed, and ignores our own files dropped back onto the window.
pub fn raw_input_hook(app: &mut App, ctx: &egui::Context, raw: &mut RawInput) {
    let drag = &mut app.gallery.drag;
    while drag.ended_rx.try_recv().is_ok() {
        drag.own_until = Some(Instant::now() + OWN_DROP_GRACE);
        let (down, pos, modifiers) = ctx.input(|input| (input.pointer.primary_down(), input.pointer.latest_pos(), input.modifiers));
        if down {
            raw.events.push(Event::PointerButton { pos: pos.unwrap_or_default(), button: PointerButton::Primary, pressed: false, modifiers });
        }
    }
    if !drag.own.is_empty() {
        let own = drag.own.clone();
        raw.dropped_files.retain(|file| !own.iter().any(|path| path.as_path() == file.path()));
        if drag.own_until.is_some_and(|until| Instant::now() > until) {
            drag.own.clear();
        }
    }
}
