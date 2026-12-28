//! What the details panel shows for a library picture beyond what every picture has
//! (`gallery::details`): title, rating, favourite, variations, an edit by instruction, tags,
//! its family, Claude's critique and notes.

use egui::{CornerRadius, Frame, Margin, RichText, Ui, vec2};
use serde_json::{Value, json};
use superimage_core::{ClaudeTask, ImageId, LibraryImage, MediaKind};
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskKind};

use crate::app::App;
use crate::icons::Icon;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// Per-image text being edited, so typing does not write on every key.
#[derive(Default)]
pub struct Drafts {
    image: Option<ImageId>,
    title: String,
    notes: String,
    /// Title and notes as the library had them last.
    stored: (String, String),
    /// What four variations cost, with the catalog it was computed from.
    variations: Option<(i64, Option<String>)>,
    tag: String,
    instruction: String,
    intent: String,
    family: Option<(ImageId, u64, Vec<LibraryImage>)>,
}

thread_local! {
    static DRAFTS: std::cell::RefCell<Drafts> = std::cell::RefCell::new(Drafts::default());
}

/// The details of one library picture, inside the details panel's scroll area.
pub fn body(app: &mut App, ui: &mut Ui, t: &Tokens, image: &LibraryImage, item: &crate::gallery::Item, order: &[crate::gallery::Key]) {
    let id = image.id;
    DRAFTS.with(|drafts| {
        let mut drafts = drafts.borrow_mut();
        if drafts.image != Some(id) {
            *drafts = Drafts {
                image: Some(id),
                title: image.title.clone(),
                notes: image.notes.clone(),
                stored: (image.title.clone(), image.notes.clone()),
                ..Drafts::default()
            };
        }
        // Changed by something else (Claude's tags, a script): the next letter typed must not put
        // the old text back. What is typed here is stored at once, so it is never the older one.
        if drafts.stored.0 != image.title {
            if drafts.title.trim() != image.title {
                drafts.title.clone_from(&image.title);
            }
            drafts.stored.0.clone_from(&image.title);
        }
        if drafts.stored.1 != image.notes {
            drafts.notes.clone_from(&image.notes);
            drafts.stored.1.clone_from(&image.notes);
        }
    });
    crate::gallery::details::preview(app, ui, t, item, order);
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
    ui.add_space(t.space.item);
    crate::gallery::details::single_actions(app, ui, t, item, order);
    more_actions(app, ui, t, image);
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

/// What only library pictures offer: variations of the settings that made it, and an edit by
/// instruction ("make it sunset").
fn more_actions(app: &mut App, ui: &mut Ui, t: &Tokens, image: &LibraryImage) {
    let id = image.id.0;
    ui.add_space(t.space.item);
    let has_settings = image.params.get("draft").is_some();
    if has_settings {
        let price = variations_price(app, image);
        let label = price.as_ref().map_or_else(|| "4 variations".to_owned(), |price| format!("4 variations · {price}"));
        if widgets::named(widgets::icon_text_button(ui, Icon::Dice, &label, Variant::Secondary), "Variations")
            .on_hover_text("Makes it again with 4 new seeds")
            .clicked()
        {
            app.run(c::GENERATE_VARIATIONS, json!({"id": id, "count": 4}));
        }
    }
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
                    // What was typed stays when nothing was started (too dear, not confirmed yet).
                    if app
                        .run(c::TOOL_RUN, json!({"tool": "instruct", "image": id, "settings": {"instruction": drafts.instruction.trim()}}))
                        .is_some()
                    {
                        drafts.instruction.clear();
                    }
                }
            });
        });
    }
}

fn variations_price(app: &mut App, image: &LibraryImage) -> Option<String> {
    let catalog = app.session.catalog().fetched_at;
    if let Some((seen, price)) = DRAFTS.with(|drafts| drafts.borrow().variations.clone())
        && seen == catalog
    {
        return price;
    }
    let price = crate::gallery::actions::price(app, crate::gallery::actions::Action::Variations, &[crate::gallery::Item::local(image)]);
    DRAFTS.with(|drafts| drafts.borrow_mut().variations = Some((catalog, price.clone())));
    price
}

fn prompt_section(app: &mut App, ui: &mut Ui, t: &Tokens, image: &LibraryImage) {
    if image.prompt.is_empty() {
        return;
    }
    widgets::section_with(ui, "Prompt", None, |ui| {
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
