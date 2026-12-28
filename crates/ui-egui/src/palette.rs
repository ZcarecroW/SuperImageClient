//! The command palette (Ctrl+K): every menu item and engine command, searchable by typing.

use egui::{Align2, CornerRadius, Frame, Key, Margin, RichText, Stroke, vec2};
use serde_json::json;

use crate::app::App;
use crate::menus;
use crate::theme::Tokens;
use crate::widgets;

/// Width of the palette.
const WIDTH: f32 = 560.0;
/// Rows shown at once.
const ROWS: usize = 12;

#[derive(Default)]
pub struct Palette {
    pub open: bool,
    query: String,
    selected: usize,
    just_opened: bool,
}

/// One entry: an id to invoke, what to show, and where it comes from.
struct Entry {
    id: &'static str,
    label: &'static str,
    group: &'static str,
    help: &'static str,
    shortcut: Option<&'static str>,
}

fn entries() -> Vec<Entry> {
    let mut all: Vec<Entry> = menus::CATALOG
        .iter()
        .map(|item| Entry { id: item.id, label: menus::label_of(item), group: item.group, help: "", shortcut: menus::shortcut_text(item) })
        .collect();
    for spec in superimage_engine::command_catalog() {
        if !stands_alone(spec) || all.iter().any(|entry| entry.id == spec.id) {
            continue;
        }
        all.push(Entry { id: spec.id, label: spec.label, group: spec.group, help: spec.help, shortcut: spec.shortcut });
    }
    all
}

/// Whether a command makes sense from its name alone. One that takes parameters would fail without
/// them, or take the selection for granted and delete or move it without a question: the pages and
/// the menu ask first, so such a command is not offered here.
fn stands_alone(spec: &superimage_engine::CommandSpec) -> bool {
    const FINE_WITHOUT: [&str; 2] = [superimage_engine::commands::CLOUD_FOLDERS, superimage_engine::sync::SYNC_RUN];
    !spec.query && (spec.params == "{}" || FINE_WITHOUT.contains(&spec.id))
}

/// A subsequence match score: higher is better; `None` when the letters do not all appear in order.
pub fn score(query: &str, text: &str) -> Option<i32> {
    let query: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if query.is_empty() {
        return Some(0);
    }
    let text: Vec<char> = text.to_lowercase().chars().collect();
    let mut score = 0;
    let mut at = 0;
    let mut previous: Option<usize> = None;
    for wanted in query {
        let found = (at..text.len()).find(|index| text[*index] == wanted)?;
        // Consecutive letters and word starts count more.
        if previous.is_some_and(|previous| previous + 1 == found) {
            score += 5;
        }
        if found == 0 || text.get(found.wrapping_sub(1)).is_some_and(|c| !c.is_alphanumeric()) {
            score += 8;
        }
        score -= (found - at) as i32;
        previous = Some(found);
        at = found + 1;
    }
    Some(score)
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    if !app.palette.open {
        app.palette.just_opened = true;
        return;
    }
    let t = Tokens::get(ctx);
    let mut matches: Vec<(i32, Entry)> = entries()
        .into_iter()
        .filter_map(|entry| {
            let haystack = format!("{} {} {}", entry.label, entry.group, entry.id);
            score(&app.palette.query, &haystack).map(|score| (score, entry))
        })
        .collect();
    matches.sort_by_key(|(score, _)| std::cmp::Reverse(*score));
    matches.truncate(40);
    let (up, down, escape) = ctx.input(|input| (input.key_pressed(Key::ArrowUp), input.key_pressed(Key::ArrowDown), input.key_pressed(Key::Escape)));
    // Not the Enter that opened the palette (on its button).
    let enter = !app.palette.just_opened && crate::app::enter_pressed(ctx);
    if escape {
        app.palette.open = false;
        app.palette.query.clear();
        return;
    }
    if down {
        app.palette.selected = (app.palette.selected + 1).min(matches.len().saturating_sub(1));
    }
    if up {
        app.palette.selected = app.palette.selected.saturating_sub(1);
    }
    app.palette.selected = app.palette.selected.min(matches.len().saturating_sub(1));
    let mut chosen = None;
    if enter && let Some((_, entry)) = matches.get(app.palette.selected) {
        chosen = Some(entry.id);
    }
    let frame = Frame::new()
        .fill(t.surface.raised)
        .stroke(Stroke::new(1.0, t.line.divider))
        .corner_radius(CornerRadius::same(t.radius.window))
        .shadow(ctx.global_style().visuals.window_shadow)
        .inner_margin(Margin::same(10));
    egui::Area::new(egui::Id::unique("palette")).order(egui::Order::Foreground).anchor(Align2::CENTER_TOP, vec2(0.0, t.size.bar_title + 40.0)).show(
        ctx,
        |ui| {
            frame.show(ui, |ui| {
                ui.set_width(WIDTH);
                let field = widgets::text_field(ui, &mut app.palette.query, "Type a command…", f32::INFINITY);
                if app.palette.just_opened {
                    field.request_focus();
                    app.palette.just_opened = false;
                    app.palette.selected = 0;
                }
                if field.changed() {
                    app.palette.selected = 0;
                }
                ui.add_space(6.0);
                egui::ScrollArea::vertical().max_height(ROWS as f32 * t.size.control_md).show(ui, |ui| {
                    for (index, (_, entry)) in matches.iter().enumerate() {
                        let enabled = menus::enabled(app, entry.id);
                        let selected = index == app.palette.selected;
                        let response = ui
                            .add_enabled_ui(enabled, |ui| {
                                ui.horizontal(|ui| {
                                    let row = widgets::list_row(ui, None, entry.label, entry.shortcut.unwrap_or(entry.group), selected);
                                    if selected {
                                        row.scroll_to_me(None);
                                    }
                                    row
                                })
                                .inner
                            })
                            .inner;
                        let response = if let Some(why) = menus::why_disabled(app, entry.id) {
                            response.on_disabled_hover_text(why)
                        } else if !entry.help.is_empty() {
                            response.on_hover_text(entry.help)
                        } else {
                            response
                        };
                        if response.clicked() {
                            chosen = Some(entry.id);
                        }
                    }
                    if matches.is_empty() {
                        ui.label(RichText::new("No command matches.").color(t.text.faint));
                    }
                });
            });
        },
    );
    if let Some(id) = chosen {
        app.palette.open = false;
        app.palette.query.clear();
        if id.starts_with("ui.") || menus::CATALOG.iter().any(|item| item.id == id) {
            menus::invoke(app, ctx, id);
        } else {
            app.run(id, json!({}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closer_matches_score_higher_and_missing_letters_do_not_match() {
        let exact = score("gen", "Generate").unwrap();
        let scattered = score("gen", "Change settings now").unwrap_or(i32::MIN);
        assert!(exact > scattered);
        assert!(score("xyz", "Generate").is_none());
        assert_eq!(score("", "anything"), Some(0));
    }

    #[test]
    fn nothing_that_deletes_or_needs_to_be_told_what_is_offered_by_name_alone() {
        use superimage_engine::commands as c;
        let offered: Vec<&str> = entries().into_iter().map(|entry| entry.id).collect();
        for id in [c::LIBRARY_DELETE, c::PROFILE_REMOVE, c::CLOUD_MOVE, c::CLOUD_DELETE, c::DRAFT_SET, c::LIBRARY_RATE] {
            assert!(!offered.contains(&id), "{id}");
        }
        for id in ["ui.library.delete", c::GENERATE_RUN, c::QUEUE_PAUSE, c::MODELS_REFRESH, c::CLOUD_FOLDERS] {
            assert!(offered.contains(&id), "{id}");
        }
    }
}
