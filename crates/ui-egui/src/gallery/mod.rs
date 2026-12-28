//! One way to handle pictures on every page (docs/ux-overhaul.md, "Images: one logic
//! everywhere"): the same tile, selection, details panel, large view and actions for library
//! pictures and Supermachine cloud pictures, in Create, Library, Cloud and Queue.
//!
//! - Click selects and shows the details; Ctrl+click adds, Shift+click selects a range.
//! - Double-click, Space or Enter opens the large view; arrows move; Esc clears or closes.
//! - Ctrl+A selects all, Ctrl+C copies, Delete deletes, 1-5 rates (0 clears).
//! - Every action is reachable from the details panel, the context menu and the bulk bar.

pub mod actions;
pub mod details;
pub mod drag;
pub mod lightbox;
pub mod os;
pub mod picker;
pub mod tile;

use std::path::PathBuf;

use egui::TextureHandle;
use serde_json::json;
use superimage_core::remote::{RemoteImage, RemoteStatus};
use superimage_core::{ImageId, LibraryImage, RemoteId};
use superimage_engine::commands as c;

use crate::app::App;

/// A picture from the library or from the Supermachine gallery.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Local(Box<LibraryImage>),
    Cloud(Box<RemoteImage>),
}

/// What identifies a picture across frames (selection, the large view).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Local(ImageId),
    Cloud(RemoteId),
}

/// Where a grid's pictures come from: the selection lives in the engine for library pictures,
/// in [`State::cloud`] for cloud pictures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Local,
    Cloud,
}

impl Item {
    pub fn local(image: &LibraryImage) -> Self {
        Item::Local(Box::new(image.clone()))
    }

    pub fn cloud(image: &RemoteImage) -> Self {
        Item::Cloud(Box::new(image.clone()))
    }

    pub fn key(&self) -> Key {
        match self {
            Item::Local(image) => Key::Local(image.id),
            Item::Cloud(image) => Key::Cloud(image.id.clone()),
        }
    }

    pub fn source(&self) -> Source {
        match self {
            Item::Local(_) => Source::Local,
            Item::Cloud(_) => Source::Cloud,
        }
    }

    /// A short name: the title, or the start of the prompt.
    pub fn name(&self) -> String {
        match self {
            Item::Local(image) => image.display_name(),
            Item::Cloud(image) => {
                let prompt = image.prompt.trim();
                if prompt.is_empty() { format!("Cloud picture {}", image.id) } else { prompt.chars().take(60).collect() }
            }
        }
    }

    /// The name for screen readers: unique per picture, so a list of pictures with the same
    /// prompt stays apart.
    pub fn spoken(&self) -> String {
        match self {
            Item::Local(image) => format!("#{} {}", image.id, image.display_name()),
            Item::Cloud(image) => format!("{} ({})", self.name(), image.id),
        }
    }

    pub fn prompt(&self) -> &str {
        match self {
            Item::Local(image) => &image.prompt,
            Item::Cloud(image) => &image.prompt,
        }
    }

    pub fn negative_prompt(&self) -> &str {
        match self {
            Item::Local(image) => &image.negative_prompt,
            Item::Cloud(image) => &image.negative_prompt,
        }
    }

    pub fn model(&self) -> &str {
        match self {
            Item::Local(image) => &image.model_title,
            Item::Cloud(image) => &image.model,
        }
    }

    pub fn size(&self) -> (u32, u32) {
        match self {
            Item::Local(image) => (image.width, image.height),
            Item::Cloud(image) => (image.width, image.height),
        }
    }

    pub fn seed(&self) -> Option<u64> {
        match self {
            Item::Local(image) => image.seed,
            Item::Cloud(image) => image.seed,
        }
    }

    /// The cloud picture's download URL (none for library pictures and unfinished cloud ones).
    pub fn url(&self) -> Option<&str> {
        match self {
            Item::Local(_) => None,
            Item::Cloud(image) => image.url.as_deref().filter(|_| image.status == RemoteStatus::Completed),
        }
    }

    /// Whether the picture can be shown and used (a cloud picture may still be generating).
    pub fn ready(&self) -> bool {
        match self {
            Item::Local(_) => true,
            Item::Cloud(image) => image.status == RemoteStatus::Completed && image.url.is_some(),
        }
    }

    pub fn is_video(&self) -> bool {
        match self {
            Item::Local(image) => image.is_video(),
            Item::Cloud(_) => false,
        }
    }

    /// The thumbnail texture (asked for when missing).
    pub fn thumb(&self, app: &mut App) -> Option<TextureHandle> {
        match self {
            Item::Local(image) => app.images.thumb(image.id),
            Item::Cloud(_) => self.url().and_then(|url| app.images.web(url)),
        }
    }

    /// The full-size preview, falling back to the thumbnail while it loads.
    pub fn full(&self, app: &mut App) -> Option<TextureHandle> {
        match self {
            Item::Local(image) => app.images.full(image.id),
            Item::Cloud(_) => self.url().and_then(|url| app.images.web_full(url)),
        }
    }

    /// The blurred copy behind the large view.
    pub fn backdrop(&self, app: &mut App) -> Option<TextureHandle> {
        match self {
            Item::Local(image) => app.images.backdrop(image.id),
            Item::Cloud(_) => self.url().and_then(|url| app.images.web_backdrop(url)),
        }
    }

    /// Whether the picture could not be loaded: its file is gone or damaged, or the download failed
    /// (tried again later).
    pub fn failed(&self, app: &App) -> bool {
        match self {
            Item::Local(image) => app.images.failed(crate::images::ImageKey::Thumb(image.id)),
            Item::Cloud(_) => self.ready() && self.url().is_some_and(|url| app.images.web_failed(url)),
        }
    }

    /// The file on this computer (library pictures only).
    pub fn path(&self, app: &App) -> Option<PathBuf> {
        match self {
            Item::Local(image) => Some(app.session.library().file_path(image)),
            Item::Cloud(_) => None,
        }
    }
}

/// The picks of one source: what is selected, which picture the details panel shows (the
/// focus), and where a Shift+click range starts (the anchor).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picks {
    pub selected: Vec<Key>,
    pub focus: Option<Key>,
    pub anchor: Option<Key>,
}

/// Which picks are on screen, see [`State::shown`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    Pictures(Source),
    /// The cloud's videos, which keep a selection of their own.
    Videos,
}

/// Gallery state kept by the app across pages.
#[derive(Default)]
pub struct State {
    /// The picks drawn in the last frame (a grid, or a details panel beside none): what the
    /// Delete key and the Edit menu mean.
    pub shown: Option<Shown>,
    /// Where a Shift+click range of library pictures starts (the engine's selection has no place
    /// for it), and the picks it belongs to: another selection starts anew.
    pub anchor: Option<(Key, Vec<Key>)>,
    /// The cloud grid's picks (library picks live in the engine's selection).
    pub cloud: Picks,
    /// The large view, when open.
    pub lightbox: Option<lightbox::Open>,
    /// Actions waiting for cloud pictures to be downloaded first.
    pub waiting: Vec<actions::Waiting>,
    /// A picture being read for the clipboard.
    pub copying: Option<std::sync::mpsc::Receiver<Result<egui::ColorImage, String>>>,
    /// The order of the grid on screen (the large view steps through it).
    pub order: Vec<Key>,
    /// The arrow keys moved here: the grid scrolls it into view in the next frame.
    pub reveal: Option<Key>,
    /// The grid on screen has more pictures than it has loaded (its "Load more"). Cleared by
    /// every new grid, set by the pages that load in batches.
    pub more: bool,
    /// The large view is near the end of what is loaded: the grid's page loads the next batch.
    pub wants_more: bool,
    /// Pictures being dragged out of the window.
    pub drag: drag::DragOut,
}

/// The pictures behind `keys`, in order; keys that are gone are skipped. Cloud pictures come
/// from the gallery listing on screen.
pub fn resolve(app: &App, keys: &[Key]) -> Vec<Item> {
    let cloud = app.session.cloud();
    keys.iter()
        .filter_map(|key| match key {
            Key::Local(id) => app.session.library().get(*id).ok().flatten().map(|image| Item::Local(Box::new(image))),
            Key::Cloud(id) => cloud.images.iter().find(|image| image.id == *id).map(Item::cloud),
        })
        .collect()
}

/// The current picks of `source`.
pub fn picks(app: &App, source: Source) -> Picks {
    match source {
        Source::Local => {
            let selection = app.session.selection();
            let focus = selection.focus.map(Key::Local);
            let selected: Vec<Key> = selection.images.iter().copied().map(Key::Local).collect();
            let anchor = app.gallery.anchor.as_ref().filter(|(_, picked)| *picked == selected).map(|(anchor, _)| anchor.clone());
            Picks { selected, anchor: anchor.or_else(|| focus.clone()), focus }
        }
        Source::Cloud => app.gallery.cloud.clone(),
    }
}

/// Replaces the picks of `source`: through the engine for library pictures, so scripts see the
/// same selection.
pub fn set_picks(app: &mut App, source: Source, picks: Picks) {
    match source {
        Source::Local => {
            let ids: Vec<i64> = picks.selected.iter().filter_map(local_id).map(|id| id.0).collect();
            let focus = picks.focus.as_ref().and_then(local_id).map(|id| id.0);
            app.gallery.anchor = picks.anchor.map(|anchor| (anchor, picks.selected));
            app.run(c::LIBRARY_SELECT, json!({"ids": ids, "focus": focus}));
        }
        Source::Cloud => app.gallery.cloud = picks,
    }
}

/// The library id of a key, if it is one.
pub fn local_id(key: &Key) -> Option<ImageId> {
    match key {
        Key::Local(id) => Some(*id),
        Key::Cloud(_) => None,
    }
}

/// The cloud id of a key, if it is one.
pub fn cloud_id(key: &Key) -> Option<RemoteId> {
    match key {
        Key::Local(_) => None,
        Key::Cloud(id) => Some(id.clone()),
    }
}

/// Applies a click with the current modifiers: plain replaces, Ctrl/Cmd toggles, Shift selects
/// the range from the anchor over `order` (the grid's order).
pub fn click(app: &mut App, ui: &egui::Ui, source: Source, key: &Key, order: &[Key]) {
    let (toggle, range) = ui.input(|input| {
        // The modifiers the click itself carried count too: a quick click (from remote desktop
        // or automation) can press and release Ctrl within one frame, and by the end of that
        // frame `input.modifiers` no longer has it.
        let at_click = input
            .events
            .iter()
            .rev()
            .find_map(|event| match event {
                egui::Event::PointerButton { button: egui::PointerButton::Primary, modifiers, .. } => Some(*modifiers),
                _ => None,
            })
            .unwrap_or_default();
        (input.modifiers.command || at_click.command, input.modifiers.shift || at_click.shift)
    });
    let current = picks(app, source);
    set_picks(app, source, clicked(current, key, order, toggle, range));
}

/// The picks after a click (pure, for tests).
pub fn clicked(mut picks: Picks, key: &Key, order: &[Key], toggle: bool, range: bool) -> Picks {
    if range
        && let Some(anchor) = picks.anchor.clone()
        && let (Some(from), Some(to)) = (order.iter().position(|k| *k == anchor), order.iter().position(|k| k == key))
    {
        picks.selected = order[from.min(to)..=from.max(to)].to_vec();
        picks.focus = Some(key.clone());
        // The anchor stays where the range started.
        return picks;
    }
    if toggle {
        if let Some(position) = picks.selected.iter().position(|k| k == key) {
            picks.selected.remove(position);
            picks.focus = picks.selected.last().cloned();
        } else {
            picks.selected.push(key.clone());
            picks.focus = Some(key.clone());
        }
    } else {
        picks.selected = vec![key.clone()];
        picks.focus = Some(key.clone());
    }
    picks.anchor = Some(key.clone());
    picks
}

/// Moves the focus by `step` over `order` (arrow keys), selecting only the new picture.
pub fn moved(picks: &Picks, order: &[Key], step: isize) -> Option<Picks> {
    if order.is_empty() {
        return None;
    }
    let current = picks.focus.as_ref().and_then(|focus| order.iter().position(|k| k == focus));
    let next = match current {
        Some(index) => (index as isize + step).clamp(0, order.len() as isize - 1) as usize,
        None => 0,
    };
    let key = order[next].clone();
    Some(Picks { selected: vec![key.clone()], focus: Some(key.clone()), anchor: Some(key) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(n: i64) -> Vec<Key> {
        (1..=n).map(|id| Key::Local(ImageId(id))).collect()
    }

    #[test]
    fn plain_click_selects_one_and_moves_the_anchor() {
        let order = keys(5);
        let picks = clicked(Picks::default(), &order[2], &order, false, false);
        assert_eq!(picks.selected, vec![order[2].clone()]);
        assert_eq!(picks.anchor, Some(order[2].clone()));
        assert_eq!(picks.focus, Some(order[2].clone()));
    }

    #[test]
    fn shift_click_selects_the_range_from_the_anchor_in_either_direction() {
        let order = keys(6);
        let start = clicked(Picks::default(), &order[3], &order, false, false);
        let down = clicked(start.clone(), &order[5], &order, false, true);
        assert_eq!(down.selected, order[3..=5].to_vec());
        let up = clicked(down, &order[1], &order, false, true);
        assert_eq!(up.selected, order[1..=3].to_vec(), "the anchor stays where the range started");
    }

    #[test]
    fn ctrl_click_toggles_without_losing_the_rest() {
        let order = keys(4);
        let one = clicked(Picks::default(), &order[0], &order, false, false);
        let two = clicked(one, &order[2], &order, true, false);
        assert_eq!(two.selected.len(), 2);
        let back = clicked(two, &order[0], &order, true, false);
        assert_eq!(back.selected, vec![order[2].clone()]);
        assert_eq!(back.focus, Some(order[2].clone()));
    }

    #[test]
    fn arrows_move_within_bounds() {
        let order = keys(3);
        let at_end = Picks { selected: vec![order[2].clone()], focus: Some(order[2].clone()), anchor: None };
        assert_eq!(moved(&at_end, &order, 1).and_then(|p| p.focus), Some(order[2].clone()));
        assert_eq!(moved(&at_end, &order, -2).and_then(|p| p.focus), Some(order[0].clone()));
        assert_eq!(moved(&Picks::default(), &order, 1).and_then(|p| p.focus), Some(order[0].clone()));
    }
}
