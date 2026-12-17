//! The Claude chat beside any page: it knows the form and, if allowed, the selected picture.

use egui::{Frame, Margin, RichText, Ui};
use serde_json::json;
use superimage_core::ClaudeTask;
use superimage_engine::TaskKind;
use superimage_engine::commands as c;

use crate::app::App;
use crate::icons::Icon;
use crate::theme::Tokens;
use crate::widgets::{self, Variant};

#[derive(Default)]
pub struct ChatPanel {
    message: String,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        widgets::panel_header(ui, "Chat with Claude");
    });
    let settings = app.session.settings().claude.clone();
    if !settings.is_enabled(ClaudeTask::Chat) {
        Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| {
            widgets::muted(ui, "The chat is switched off in Settings → Claude.");
        });
        return;
    }
    let busy = app.session.busy(&TaskKind::Claude(ClaudeTask::Chat));
    egui::Panel::bottom("chat-input").resizable(false).frame(Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8))).show(ui, |ui| {
        let response = widgets::text_area(
            ui,
            &mut app.chat.message,
            "Ask about prompts, models, settings… (Enter sends, Shift+Enter: new line)",
            2,
            egui::Id::unique("chat-message"),
        );
        let enter = response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter) && !input.modifiers.shift);
        ui.horizontal(|ui| {
            let can_send_images = settings.is_enabled(ClaudeTask::Critique);
            let mut with_image = app.ui.chat_with_image && can_send_images;
            ui.add_enabled_ui(can_send_images && app.session.focused_image().is_some(), |ui| {
                if widgets::toggle(ui, &mut with_image, "Show Claude the selected picture").changed() {
                    app.ui.chat_with_image = with_image;
                }
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let enabled = !busy && !app.chat.message.trim().is_empty();
                let send = ui.add_enabled_ui(enabled, |ui| widgets::icon_button(ui, Icon::Send, "Send", t.size.control_md, false)).inner;
                if (send.clicked() || enter) && enabled {
                    let message = app.chat.message.trim().to_owned();
                    let params = json!({"message": message, "includeImage": with_image && app.session.focused_image().is_some()});
                    // What was typed stays when it could not be sent.
                    if app.run(c::CLAUDE_CHAT, params).is_some() {
                        app.chat.message.clear();
                    }
                }
                if widgets::button(ui, "Clear", Variant::Ghost).clicked() {
                    app.run(c::CLAUDE_CHAT_CLEAR, json!({}));
                }
            });
        });
    });
    egui::CentralPanel::default().frame(Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8))).show(ui, |ui| {
        let messages = app.session.claude().chat.clone();
        egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink([false, false]).show(ui, |ui| {
            if messages.is_empty() {
                widgets::muted(ui, "Ask Claude anything about your picture or prompt. Prompts it suggests get a button to use them.");
            }
            for message in &messages {
                let mine = message.role == "user";
                let frame = Frame::new()
                    .fill(if mine { t.state.wash } else { t.surface.raised })
                    .corner_radius(egui::CornerRadius::same(t.radius.surface))
                    .inner_margin(Margin::same(10));
                frame.show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    widgets::hud(ui, if mine { "You" } else { "Claude" });
                    ui.add(egui::Label::new(RichText::new(&message.text).size(t.font.label)).selectable(true));
                    if !mine {
                        for prompt in superimage_claude::tasks::prompts_in(&message.text) {
                            if widgets::button(ui, "Use this prompt", Variant::Accent).on_hover_text(&prompt).clicked() {
                                app.run(c::DRAFT_USE_PROMPT, json!({"prompt": prompt}));
                            }
                        }
                    }
                });
                ui.add_space(6.0);
            }
            if busy {
                widgets::progress(ui, None, 120.0);
            }
            if let Some(error) = app.session.claude().error(ClaudeTask::Chat) {
                ui.label(RichText::new(error).size(t.font.caption).color(t.status.bad.fg));
            }
        });
    });
}
