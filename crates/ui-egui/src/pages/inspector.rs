//! The inspector: everything about the focused library image, and what can be done with it.

use egui::{Color32, CornerRadius, Frame, Margin, RichText, Sense, Ui, vec2};
use serde_json::{Value, json};
use superimage_core::{ClaudeTask, ImageId, LibraryImage, MediaKind};
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskKind};

use crate::app::{App, Dialog};
use crate::icons::Icon;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// Per-image text being edited, so typing does not write on every key.
#[derive(Default)]
pub struct Drafts {
    image: Option<ImageId>,
    title: String,
    notes: String,
    tag: String,
    instruction: String,
    intent: String,
    family: Option<(ImageId, u64, Vec<LibraryImage>)>,
}

thread_local! {
    static DRAFTS: std::cell::RefCell<Drafts> = std::cell::RefCell::new(Drafts::default());
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let Some(id) = app.session.focused_image() else {
        widgets::empty_state(ui, Icon::Library, "Nothing selected", "Click a picture to see it here.", None);
        return;
    };
    let Ok(Some(image)) = app.session.library().get(id) else {
        widgets::empty_state(ui, Icon::Warning, "Gone", "This picture is no longer in the library.", None);
        return;
    };
    DRAFTS.with(|drafts| {
        let mut drafts = drafts.borrow_mut();
        if drafts.image != Some(id) {
            *drafts = Drafts { image: Some(id), title: image.title.clone(), notes: image.notes.clone(), ..Drafts::default() };
        }
    });
    ui.horizontal(|ui| {
        widgets::panel_header(ui, "Inspector");
    });
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        Frame::NONE.inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| body(app, ui, &t, &image));
    });
}

fn body(app: &mut App, ui: &mut Ui, t: &Tokens, image: &LibraryImage) {
    preview(app, ui, t, image);
    ui.add_space(t.space.item);
    // Title, rating, favourite.
    DRAFTS.with(|drafts| {
        let mut drafts = drafts.borrow_mut();
        let response = widgets::text_field(ui, &mut drafts.title, "Title", f32::INFINITY);
        // Saved as typed: a click on another picture must not lose it.
        if response.changed() && drafts.title.trim() != image.title {
            app.run(c::LIBRARY_SET_TITLE, json!({"id": image.id.0, "title": drafts.title.trim()}));
        }
    });
    ui.horizontal(|ui| {
        if let Some(rating) = widgets::rating(ui, image.rating, "Rating") {
            app.run(c::LIBRARY_RATE, json!({"ids": [image.id.0], "rating": rating}));
        }
        ui.add_space(t.space.item);
        let heart = widgets::icon_button(
            ui,
            Icon::Heart,
            if image.favorite { "Unmark favourite (F)" } else { "Mark favourite (F)" },
            t.size.control_sm + 4.0,
            image.favorite,
        );
        if heart.clicked() {
            app.run(c::LIBRARY_FAVORITE, json!({"ids": [image.id.0], "favorite": !image.favorite}));
        }
    });
    actions(app, ui, t, image);
    prompt_section(app, ui, t, image);
    details(app, ui, t, image);
    tags(app, ui, t, image);
    family(app, ui, t, image);
    claude_section(app, ui, t, image);
    DRAFTS.with(|drafts| {
        let mut drafts = drafts.borrow_mut();
        widgets::section(ui, "Notes", None);
        let response = widgets::text_area(ui, &mut drafts.notes, "Your notes on this picture", 2, egui::Id::unique(("notes", image.id)));
        if response.changed() && drafts.notes != image.notes {
            app.run(c::LIBRARY_SET_NOTES, json!({"id": image.id.0, "notes": drafts.notes}));
        }
    });
}

fn preview(app: &mut App, ui: &mut Ui, t: &Tokens, image: &LibraryImage) {
    let width = ui.available_width();
    let aspect = if image.width > 0 && image.height > 0 { image.height as f32 / image.width as f32 } else { 1.0 };
    let height = (width * aspect).min(width * 1.5);
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, t.surface.sunken);
    if let Some(texture) = app.images.full(image.id) {
        let [w, h] = texture.size().map(|v| v as f32);
        let target = super::fit(rect, w, h);
        ui.painter().image(texture.id(), target, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
    } else {
        widgets::progress(
            &mut ui.new_child(egui::UiBuilder::new().max_rect(egui::Rect::from_center_size(rect.center(), vec2(80.0, 4.0)))),
            None,
            80.0,
        );
    }
    let name = image.display_name();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &name));
    let response = response.on_hover_text(if image.is_video() {
        "Double-click to play in your video player"
    } else {
        "Double-click to open in your image viewer"
    });
    if response.double_clicked() {
        open_file(app, image);
    }
}

fn open_file(app: &mut App, image: &LibraryImage) {
    if !app.platform.desktop {
        return;
    }
    let path = app.session.library().file_path(image);
    if let Err(error) = superimage_platform::open_path(&path) {
        app.toast(NoticeKind::Error, "Couldn't open the file", error);
    }
}

fn actions(app: &mut App, ui: &mut Ui, t: &Tokens, image: &LibraryImage) {
    let id = image.id.0;
    ui.add_space(t.space.item);
    ui.horizontal_wrapped(|ui| {
        let has_settings = image.params.get("draft").is_some();
        if ui
            .add_enabled_ui(has_settings, |ui| widgets::icon_text_button(ui, Icon::Refresh, "Remix", Variant::Secondary))
            .inner
            .on_hover_text("Load the settings that made this picture into the form")
            .clicked()
        {
            app.run(c::DRAFT_FROM_IMAGE, json!({"id": id}));
            app.go(crate::app::Page::Create);
        }
        if ui
            .add_enabled_ui(has_settings, |ui| widgets::icon_text_button(ui, Icon::Dice, "Variations", Variant::Secondary))
            .inner
            .on_hover_text("Make it again with 4 new seeds")
            .clicked()
        {
            app.run(c::GENERATE_VARIATIONS, json!({"id": id, "count": 4}));
        }
        if image.kind != MediaKind::Video {
            if widgets::icon_text_button(ui, Icon::Expand, "Upscale ×2", Variant::Secondary)
                .on_hover_text("2 credits. More options on the Tools page.")
                .clicked()
            {
                app.run(c::TOOL_RUN, json!({"tool": "upscale", "image": id, "settings": {"factor": 2.0, "faceEnhance": true}}));
            }
            if widgets::icon_text_button(ui, Icon::Scissors, "Cut out", Variant::Secondary)
                .on_hover_text("Remove the background (2 credits)")
                .clicked()
            {
                app.run(c::TOOL_RUN, json!({"tool": "removeBackground", "image": id}));
            }
        }
        if widgets::icon_button(ui, Icon::Copy, "Copy the image", t.size.control_md, false).clicked() {
            copy_image(app, ui, image);
        }
        if widgets::icon_button(ui, Icon::Folder, "Show the file", t.size.control_md, false).clicked() && app.platform.desktop {
            let path = app.session.library().file_path(image);
            let _ = superimage_platform::reveal(&path);
        }
        if widgets::icon_button(ui, Icon::Trash, "Delete…", t.size.control_md, false).clicked() {
            app.dialog = Some(Dialog::ConfirmDelete { ids: vec![image.id], cloud: false });
        }
    });
    if image.kind != MediaKind::Video {
        DRAFTS.with(|drafts| {
            let mut drafts = drafts.borrow_mut();
            ui.horizontal(|ui| {
                let field = widgets::text_field(ui, &mut drafts.instruction, "Edit: \"make it sunset\", \"add a hat\"…", ui.available_width() - 44.0);
                let go = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                let enabled = !drafts.instruction.trim().is_empty();
                let send = ui
                    .add_enabled_ui(enabled, |ui| {
                        widgets::icon_button(ui, Icon::Pen, "Edit with this instruction (2 credits)", t.size.control_md, false)
                    })
                    .inner;
                if (send.clicked() || go) && enabled {
                    app.run(c::TOOL_RUN, json!({"tool": "instruct", "image": id, "settings": {"instruction": drafts.instruction.trim()}}));
                    drafts.instruction.clear();
                }
            });
        });
    }
}

fn copy_image(app: &mut App, ui: &Ui, image: &LibraryImage) {
    match app.session.library().image_rgba(image, 4096) {
        Ok(rgba) => {
            let color = egui::ColorImage::from_rgba_unmultiplied([rgba.width as usize, rgba.height as usize], &rgba.pixels);
            ui.ctx().copy_image(color);
            app.toast(NoticeKind::Success, "Copied", "The picture is on the clipboard.");
        }
        Err(error) => app.toast(NoticeKind::Error, "Couldn't copy the picture", error.to_string()),
    }
}

fn prompt_section(app: &mut App, ui: &mut Ui, t: &Tokens, image: &LibraryImage) {
    if image.prompt.is_empty() {
        return;
    }
    ui.horizontal(|ui| {
        widgets::section(ui, "Prompt", None);
        if widgets::icon_button(ui, Icon::Copy, "Copy the prompt", t.size.control_sm, false).clicked() {
            ui.ctx().copy_text(image.prompt.clone());
            app.toast(NoticeKind::Success, "Copied", "The prompt is on the clipboard.");
        }
        if widgets::named(widgets::button(ui, "Use", Variant::Ghost), "Use this prompt in the form")
            .on_hover_text("Put this prompt into the form")
            .clicked()
        {
            app.run(c::DRAFT_USE_PROMPT, json!({"prompt": image.prompt, "negativePrompt": image.negative_prompt}));
        }
    });
    ui.add(egui::Label::new(RichText::new(&image.prompt).size(t.font.label)).selectable(true));
    if !image.negative_prompt.is_empty() {
        widgets::hud(ui, "Avoid");
        ui.add(egui::Label::new(RichText::new(&image.negative_prompt).size(t.font.label).color(t.text.muted)).selectable(true));
    }
}

fn details(app: &mut App, ui: &mut Ui, t: &Tokens, image: &LibraryImage) {
    widgets::section(ui, "Details", None);
    let mut rows: Vec<(&str, String)> =
        vec![("Model", image.model_title.clone()), ("Size", format!("{} × {}", image.width, image.height)), ("Kind", image.kind.label().to_owned())];
    if let Some(seed) = image.seed {
        rows.push(("Seed", seed.to_string()));
    }
    for (key, label) in [("steps", "Steps"), ("guidance", "Guidance"), ("sampler", "Sampler")] {
        if let Some(value) = image.params.get(key).filter(|value| !value.is_null()) {
            rows.push((label, value.as_str().map_or_else(|| value.to_string(), str::to_owned)));
        }
    }
    if let Some(style) = image.params.pointer("/style/name").and_then(Value::as_str) {
        rows.push(("Style", style.to_owned()));
    }
    let cost = superimage_core::Cost { credits: image.cost_credits, gems: image.cost_gems };
    if !cost.is_zero() {
        rows.push(("Cost", cost.describe()));
    }
    rows.push(("Made", super::when(image.created_at)));
    egui::Grid::new(("details", image.id)).num_columns(2).spacing(vec2(t.space.section, 4.0)).show(ui, |ui| {
        for (label, value) in rows {
            ui.label(RichText::new(label).size(t.font.label).color(t.text.faint));
            ui.add(egui::Label::new(RichText::new(value).size(t.font.label)).selectable(true));
            ui.end_row();
        }
    });
    if image.seed.is_some() && widgets::button(ui, "Copy seed", Variant::Ghost).clicked() {
        ui.ctx().copy_text(image.seed.unwrap_or_default().to_string());
        app.toast(NoticeKind::Success, "Copied", "The seed is on the clipboard.");
    }
}

fn tags(app: &mut App, ui: &mut Ui, t: &Tokens, image: &LibraryImage) {
    widgets::section(ui, "Tags", Some("Words to find the picture by. Claude can add them for you (Claude → Auto-tag)."));
    ui.horizontal_wrapped(|ui| {
        for tag in &image.tags {
            let response = widgets::chip(ui, &format!("{tag}  ×"), false).on_hover_text("Click to remove");
            if response.clicked() {
                app.run(c::LIBRARY_REMOVE_TAGS, json!({"ids": [image.id.0], "tags": [tag]}));
            }
        }
    });
    DRAFTS.with(|drafts| {
        let mut drafts = drafts.borrow_mut();
        let response = widgets::text_field(ui, &mut drafts.tag, "Add a tag and press Enter", f32::INFINITY);
        if response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)) && !drafts.tag.trim().is_empty() {
            app.run(c::LIBRARY_ADD_TAGS, json!({"ids": [image.id.0], "tags": [drafts.tag.trim()]}));
            drafts.tag.clear();
            response.request_focus();
        }
    });
    let _ = t;
}

/// The image's ancestors and descendants (upscales, edits, variations), as a strip of thumbnails.
fn family(app: &mut App, ui: &mut Ui, t: &Tokens, image: &LibraryImage) {
    let revision = app.session.library_revision();
    let cached = DRAFTS.with(|drafts| drafts.borrow().family.clone());
    let family = match cached {
        Some((id, seen, family)) if id == image.id && seen == revision => family,
        _ => {
            let family = app.session.library().lineage(image.id).unwrap_or_default();
            DRAFTS.with(|drafts| drafts.borrow_mut().family = Some((image.id, revision, family.clone())));
            family
        }
    };
    if family.len() < 2 {
        return;
    }
    widgets::section(ui, "Family", Some("Where this picture came from and what was made from it (upscales, edits, variations)."));
    egui::ScrollArea::horizontal().id_salt("family").show(ui, |ui| {
        ui.horizontal(|ui| {
            for member in &family {
                let response = super::image_tile(app, ui, member, 56.0, member.id == image.id);
                if response.clicked() {
                    app.focus_image(member.id);
                }
            }
        });
    });
    let _ = t;
}

fn claude_section(app: &mut App, ui: &mut Ui, t: &Tokens, image: &LibraryImage) {
    let settings = app.session.settings().claude.clone();
    if !settings.enabled || image.is_video() {
        return;
    }
    widgets::section(ui, "Claude", Some(ClaudeTask::Critique.help()));
    if !settings.is_enabled(ClaudeTask::Critique) {
        widgets::faint(ui, "Image review is off (it sends the picture to Claude). Switch it on in Settings → Claude.");
        return;
    }
    let busy = app.session.busy(&TaskKind::Claude(ClaudeTask::Critique));
    DRAFTS.with(|drafts| {
        let mut drafts = drafts.borrow_mut();
        widgets::text_field(ui, &mut drafts.intent, "What did you want? (optional)", f32::INFINITY);
        if ui
            .add_enabled_ui(!busy, |ui| {
                widgets::icon_text_button(ui, Icon::Claude, if busy { "Claude is looking…" } else { "Review with Claude" }, Variant::Secondary)
            })
            .inner
            .clicked()
        {
            app.run(c::CLAUDE_CRITIQUE, json!({"id": image.id.0, "intent": drafts.intent}));
        }
    });
    if let Some(error) = app.session.claude().error(ClaudeTask::Critique) {
        ui.label(RichText::new(error).size(t.font.caption).color(t.status.bad.fg));
    }
    let critique = app.session.claude().critique.clone().filter(|(id, _)| *id == image.id).map(|(_, critique)| critique);
    if let Some(critique) = critique {
        widgets::card_frame(t).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new(format!("{}/10", critique.score)).family(theme::display()).size(t.font.heading));
                ui.label(RichText::new(&critique.summary).size(t.font.label));
            });
            for problem in &critique.problems {
                ui.label(RichText::new(format!("– {problem}")).size(t.font.label).color(t.text.muted));
            }
            for suggestion in &critique.suggestions {
                ui.label(RichText::new(format!("+ {suggestion}")).size(t.font.label).color(t.text.muted));
            }
            if !critique.settings_advice.is_empty() {
                widgets::faint(ui, &critique.settings_advice);
            }
            ui.add_space(4.0);
            ui.label(RichText::new(&critique.prompt).size(t.font.label));
            if widgets::button(ui, "Use the improved prompt", Variant::Accent).clicked() {
                app.run(c::CLAUDE_APPLY, json!({"what": "critique"}));
                app.go(crate::app::Page::Create);
            }
        });
    }
}

/// A frame for small blocks inside the inspector.
pub fn block(t: &Tokens) -> Frame {
    Frame::new().fill(t.state.wash).corner_radius(CornerRadius::same(t.radius.surface)).inner_margin(Margin::same(8))
}
