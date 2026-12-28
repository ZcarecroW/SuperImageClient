//! The menu catalog and the keyboard shortcuts.
//!
//! One static list drives the menu in the title bar, the shortcut table and the command palette.
//! An id is an engine command id, or starts with `ui.` for what only the window can do (pages,
//! pickers, dialogs, appearance). Only a `ui.` item may open a dialog.

use egui::{Key, KeyboardShortcut, Modifiers};
use serde_json::{Value, json};
use superimage_engine::commands as c;

use crate::app::{App, Dialog, Page};
use crate::i18n::tr;
use crate::icons::Icon;
use crate::theme::Appearance;
use crate::widgets;

pub const PALETTE: &str = "ui.palette";
pub const CHAT: &str = "ui.chat";
pub const IMPORT: &str = "ui.import";
pub const ADD_ACCOUNT: &str = "ui.account.add";
pub const SAVE_PRESET: &str = "ui.preset.save";
pub const DELETE_SELECTED: &str = "ui.library.delete";
pub const EXPORT_SELECTED: &str = "ui.library.export";
pub const APPEARANCE: &str = "ui.appearance.";
pub const PAGE: &str = "ui.page.";
pub const DOCS: &str = "ui.help.docs";
pub const SUPERMACHINE: &str = "ui.help.supermachine";
pub const QUIT: &str = "ui.quit";

pub struct MenuItem {
    pub group: &'static str,
    /// English label; `None` takes the engine command's label.
    pub label: Option<&'static str>,
    pub id: &'static str,
    /// `None` takes the engine command's default shortcut.
    pub shortcut: Option<&'static str>,
}

const fn item(group: &'static str, label: &'static str, id: &'static str, shortcut: Option<&'static str>) -> MenuItem {
    MenuItem { group, label: Some(label), id, shortcut }
}

const fn command(group: &'static str, id: &'static str) -> MenuItem {
    MenuItem { group, label: None, id, shortcut: None }
}

pub const GROUPS: &[&str] = &["File", "Edit", "Generate", "Claude", "View", "Help"];

pub const CATALOG: &[MenuItem] = &[
    item("File", "Import images…", IMPORT, Some("Ctrl+O")),
    item("File", "Export selection as ZIP…", EXPORT_SELECTED, Some("Ctrl+E")),
    item("File", "Add account…", ADD_ACCOUNT, None),
    item("File", "Quit", QUIT, Some("Ctrl+Q")),
    command("Edit", c::UNDO),
    command("Edit", c::REDO),
    item("Edit", "Save form as preset…", SAVE_PRESET, Some("Ctrl+S")),
    item("Edit", "Delete selected images…", DELETE_SELECTED, Some("Delete")),
    command("Edit", c::LIBRARY_TOGGLE_FAVORITE),
    command("Generate", c::GENERATE_RUN),
    command("Generate", c::DRAFT_NEW_SEED),
    command("Generate", c::DRAFT_SWAP_SIZE),
    command("Generate", c::GENERATE_VARIATIONS),
    command("Generate", c::QUEUE_PAUSE),
    command("Generate", c::QUEUE_RESUME),
    command("Generate", c::MODELS_REFRESH),
    command("Generate", c::ACCOUNT_REFRESH),
    command("Claude", c::CLAUDE_ENHANCE),
    command("Claude", c::CLAUDE_TRANSLATE),
    command("Claude", c::CLAUDE_CRITIQUE),
    command("Claude", c::CLAUDE_TAG),
    command("Claude", c::CLAUDE_STOP),
    item("Claude", "Chat", CHAT, Some("Ctrl+J")),
    item("View", "Command palette", PALETTE, Some("Ctrl+K")),
    item("View", "Create", "ui.page.create", Some("Ctrl+1")),
    item("View", "Library", "ui.page.library", Some("Ctrl+2")),
    item("View", "Models", "ui.page.models", Some("Ctrl+3")),
    item("View", "Queue", "ui.page.queue", Some("Ctrl+4")),
    item("View", "Tools", "ui.page.tools", Some("Ctrl+5")),
    item("View", "Claude", "ui.page.assistant", Some("Ctrl+6")),
    item("View", "Usage", "ui.page.stats", Some("Ctrl+7")),
    item("View", "Settings", "ui.page.settings", Some("Ctrl+8")),
    item("View", "Appearance like the system", "ui.appearance.system", None),
    item("View", "Light appearance", "ui.appearance.light", None),
    item("View", "Dark appearance", "ui.appearance.dark", None),
    item("Help", "SuperImage Studio on GitHub", DOCS, None),
    item("Help", "Open supermachine.art", SUPERMACHINE, None),
];

pub fn label_of(entry: &MenuItem) -> &'static str {
    entry.label.or_else(|| superimage_engine::find(entry.id).map(|spec| spec.label)).unwrap_or(entry.id)
}

pub fn shortcut_text(entry: &MenuItem) -> Option<&'static str> {
    entry.shortcut.or_else(|| superimage_engine::find(entry.id).and_then(|spec| spec.shortcut))
}

fn shortcut_of(entry: &MenuItem) -> Option<KeyboardShortcut> {
    shortcut_text(entry).and_then(parse_shortcut)
}

/// `"Ctrl+Shift+Z"` as an egui shortcut. Ctrl is the command key on macOS.
pub fn parse_shortcut(text: &str) -> Option<KeyboardShortcut> {
    let mut modifiers = Modifiers::NONE;
    let mut key = None;
    for part in text.split('+') {
        match part {
            "Ctrl" => modifiers |= Modifiers::COMMAND,
            "Shift" => modifiers |= Modifiers::SHIFT,
            "Alt" => modifiers |= Modifiers::ALT,
            name => key = Key::from_name(name),
        }
    }
    key.map(|key| KeyboardShortcut::new(modifiers, key))
}

/// Items that act on the picked library pictures.
const ON_PICKED: [&str; 6] =
    [EXPORT_SELECTED, c::LIBRARY_TOGGLE_FAVORITE, c::GENERATE_VARIATIONS, c::CLAUDE_CRITIQUE, c::CLAUDE_TAG, c::DRAFT_FROM_IMAGE];

/// Whether the item would do something now.
pub fn enabled(app: &App, id: &str) -> bool {
    match id {
        DELETE_SELECTED => picked(app).is_some(),
        _ if ON_PICKED.contains(&id) && !matches!(picked(app), Some(Picked::Library(_))) => false,
        _ if id.starts_with("ui.") => true,
        _ => app.session.enabled(id),
    }
}

/// The pictures the Delete key, F and the Edit menu mean.
enum Picked {
    Library(Vec<superimage_core::ImageId>),
    Cloud { ids: Vec<superimage_core::RemoteId>, videos: bool },
}

/// The picks that are on screen now. A selection made on another page (or in the library while the
/// cloud's videos are shown) is not meant: nobody would see what happens to it.
fn picked(app: &App) -> Option<Picked> {
    match app.gallery.shown? {
        crate::gallery::Shown::Pictures(crate::gallery::Source::Local) => {
            let mut ids = app.session.selection().images.clone();
            if ids.is_empty() {
                ids.extend(app.session.focused_image());
            }
            (!ids.is_empty()).then_some(Picked::Library(ids))
        }
        crate::gallery::Shown::Pictures(crate::gallery::Source::Cloud) => {
            let ids: Vec<superimage_core::RemoteId> = app.gallery.cloud.selected.iter().filter_map(crate::gallery::cloud_id).collect();
            (!ids.is_empty()).then_some(Picked::Cloud { ids, videos: false })
        }
        crate::gallery::Shown::Videos => {
            let ids = app.library.picked_videos().to_vec();
            (!ids.is_empty()).then_some(Picked::Cloud { ids, videos: true })
        }
    }
}

/// Why the item would not run, for tooltips.
pub fn why_disabled(app: &App, id: &str) -> Option<&'static str> {
    match id {
        DELETE_SELECTED if !enabled(app, id) => Some("Select pictures first, in the Library or on the Create page."),
        _ if ON_PICKED.contains(&id) && !matches!(picked(app), Some(Picked::Library(_))) => {
            Some("Select library pictures first, in the Library or on the Create page.")
        }
        _ if id.starts_with("ui.") => None,
        _ => app.session.disabled_reason(id),
    }
}

/// For an item that is one of several choices: whether it is the chosen one.
fn checked(app: &App, id: &str) -> Option<bool> {
    let appearance = match id.strip_prefix(APPEARANCE)? {
        "system" => Appearance::System,
        "light" => Appearance::Light,
        "dark" => Appearance::Dark,
        _ => return None,
    };
    Some(app.ui.appearance == appearance)
}

/// Runs an item the way a click does.
pub fn invoke(app: &mut App, ctx: &egui::Context, id: &str) {
    if app.dialog.is_some() || !enabled(app, id) {
        return;
    }
    if let Some(page) = id.strip_prefix(PAGE).and_then(Page::parse) {
        app.go(page);
        return;
    }
    match id {
        PALETTE => app.palette.open = !app.palette.open,
        CHAT => app.ui.show_chat = !app.ui.show_chat,
        IMPORT => crate::pages::import_files(app),
        ADD_ACCOUNT => {
            app.dialog = Some(Dialog::AddProfile { name: format!("Account {}", app.session.settings().profiles.len() + 1), key: String::new() })
        }
        SAVE_PRESET => app.dialog = Some(Dialog::SavePreset { name: String::new(), scope: Default::default(), description: String::new() }),
        DELETE_SELECTED => match picked(app) {
            Some(Picked::Library(ids)) => app.dialog = Some(Dialog::ConfirmDelete { ids, cloud: false }),
            Some(Picked::Cloud { ids, videos }) => app.dialog = Some(Dialog::ConfirmCloudDelete { ids, videos }),
            None => {}
        },
        EXPORT_SELECTED => crate::pages::export_selection(app),
        DOCS => open(app, &format!("https://github.com/{}", crate::REPOSITORY)),
        SUPERMACHINE => open(app, "https://supermachine.art"),
        QUIT => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
        _ if id.starts_with(APPEARANCE) => {
            app.ui.appearance = match &id[APPEARANCE.len()..] {
                "light" => Appearance::Light,
                "dark" => Appearance::Dark,
                _ => Appearance::System,
            };
        }
        c::CLAUDE_ENHANCE | c::CLAUDE_TRANSLATE | c::CLAUDE_CRITIQUE | c::CLAUDE_TAG => {
            if app.run(id, Value::Null).is_some() {
                app.toast(superimage_engine::NoticeKind::Info, "Claude is working", "The answer appears where you asked.");
            }
        }
        // The form may not be on screen: say what came back (or went).
        c::UNDO | c::REDO => {
            let label = app.run(id, json!({})).and_then(|answer| answer["label"].as_str().map(str::to_owned));
            if let Some(label) = label.filter(|_| app.ui.page != Page::Create) {
                let what = if id == c::UNDO { "Undone" } else { "Done again" };
                app.toast(superimage_engine::NoticeKind::Info, what, format!("{label} (on the Create page)."));
            }
        }
        _ => {
            app.run(id, json!({}));
        }
    }
}

fn open(app: &mut App, url: &str) {
    if app.platform.desktop
        && let Err(error) = superimage_platform::open_url(url)
    {
        app.toast(superimage_engine::NoticeKind::Error, "Couldn't open the browser", error);
    }
}

/// The menu button in the title bar.
pub fn menu_button(app: &mut App, ui: &mut egui::Ui) {
    let mut clicked = None;
    let tokens = crate::theme::Tokens::get(ui.ctx());
    let button = widgets::icon_button(ui, Icon::Grid, "Menu", tokens.size.control_md, false);
    egui::Popup::menu(&button).show(|ui| {
        ui.set_min_width(260.0);
        for group in GROUPS {
            ui.menu_button(tr(group), |ui| {
                ui.set_min_width(260.0);
                for entry in CATALOG.iter().filter(|entry| entry.group == *group) {
                    if let Some(checked) = checked(app, entry.id) {
                        if ui.radio(checked, tr(label_of(entry))).clicked() {
                            clicked = Some(entry.id);
                        }
                        continue;
                    }
                    let mut button = egui::Button::new(tr(label_of(entry)));
                    if let Some(shortcut) = shortcut_of(entry) {
                        button = button.shortcut_text(ui.ctx().format_shortcut(&shortcut));
                    }
                    let response = ui.add_enabled(enabled(app, entry.id), button);
                    let response = match why_disabled(app, entry.id) {
                        Some(why) => response.on_disabled_hover_text(why),
                        None => response,
                    };
                    if response.clicked() {
                        clicked = Some(entry.id);
                    }
                }
            });
        }
    });
    if let Some(id) = clicked {
        let ctx = ui.ctx().clone();
        invoke(app, &ctx, id);
    }
}

/// Runs the items whose shortcuts were pressed. Call once per frame, before the UI.
pub fn shortcuts(app: &mut App, ctx: &egui::Context) {
    let mut table: Vec<(KeyboardShortcut, &'static str)> = CATALOG.iter().filter_map(|entry| Some((shortcut_of(entry)?, entry.id))).collect();
    // Engine commands with shortcuts that are not in the menu.
    for spec in superimage_engine::command_catalog() {
        if let Some(shortcut) = spec.shortcut.and_then(parse_shortcut)
            && !table.iter().any(|(_, id)| *id == spec.id)
        {
            table.push((shortcut, spec.id));
        }
    }
    // Ctrl+Y is redo on Windows and Linux too (the menu shows Ctrl+Shift+Z).
    if !cfg!(target_os = "macos") {
        table.push((KeyboardShortcut::new(Modifiers::COMMAND, egui::Key::Y), superimage_engine::commands::REDO));
    }
    // Ctrl+Shift+Z before Ctrl+Z: a shortcut also matches with extra Shift held.
    table.sort_by_key(|(shortcut, _)| std::cmp::Reverse(modifier_count(shortcut.modifiers)));
    let typing = ctx.egui_wants_keyboard_input();
    // In a text field that is not the form's (a note, the chat, a search) these keys are the
    // field's: Ctrl+Z takes back what was typed there, and Ctrl+Enter starts nothing.
    let elsewhere = ctx.text_edit_focused() && !app.create.has_keyboard(ctx);
    // The form is what Ctrl+Enter sends: it has to be on screen, with its price.
    let form_shown = app.ui.page == Page::Create && app.gallery.lightbox.is_none() && app.picker.is_none();
    for (shortcut, id) in table {
        // A bare key (Delete, F) belongs to the text field being edited.
        if typing && !shortcut.modifiers.command {
            continue;
        }
        let undo = matches!(id, c::UNDO | c::REDO);
        if elsewhere && (undo || id == c::GENERATE_RUN) {
            continue;
        }
        if pressed(ctx, &shortcut, undo) && (id != c::GENERATE_RUN || form_shown) {
            invoke(app, ctx, id);
        }
    }
}

/// Whether `shortcut` was pressed; takes its key events. A key that is held down repeats: only
/// undo and redo go on with it, or Ctrl+Enter held a moment too long would pay again and again.
fn pressed(ctx: &egui::Context, shortcut: &KeyboardShortcut, repeats: bool) -> bool {
    ctx.input_mut(|input| {
        let mut found = false;
        input.events.retain(|event| match event {
            egui::Event::Key { key, pressed: true, repeat, modifiers, .. }
                if *key == shortcut.logical_key && modifiers.matches_logically(shortcut.modifiers) =>
            {
                found |= repeats || !repeat;
                false
            }
            _ => true,
        });
        found
    })
}

fn modifier_count(modifiers: Modifiers) -> u8 {
    u8::from(modifiers.command) + u8::from(modifiers.shift) + u8::from(modifiers.alt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_menu_item_names_a_real_command_a_listed_group_and_a_readable_shortcut() {
        for entry in CATALOG {
            assert!(entry.id.starts_with("ui.") || superimage_engine::find(entry.id).is_some(), "{} is not an engine command", entry.id);
            assert!(GROUPS.contains(&entry.group), "{} is in an unlisted group", entry.id);
            if let Some(text) = shortcut_text(entry) {
                assert!(parse_shortcut(text).is_some(), "{} has an unreadable shortcut", entry.id);
            }
        }
        for spec in superimage_engine::command_catalog() {
            if let Some(text) = spec.shortcut {
                assert!(parse_shortcut(text).is_some(), "{} has an unreadable shortcut", spec.id);
            }
        }
    }

    #[test]
    fn no_two_items_share_a_shortcut() {
        let mut seen = std::collections::HashMap::new();
        let all = CATALOG
            .iter()
            .filter_map(|entry| shortcut_text(entry).map(|text| (text, entry.id)))
            .chain(superimage_engine::command_catalog().iter().filter_map(|spec| spec.shortcut.map(|text| (text, spec.id))));
        for (text, id) in all {
            if let Some(other) = seen.insert(text, id) {
                assert_eq!(other, id, "{text} is bound to {other} and {id}");
            }
        }
    }
}
