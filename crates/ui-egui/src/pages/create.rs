//! The Create page: settings on the left, the results feed in the middle with a floating prompt
//! box, the inspector on the right.

use egui::{Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use serde_json::{Map, Value, json};
use superimage_core::draft::ImageRef;
use superimage_core::grid::AxisKind;
use superimage_core::remote::{FieldKind, Model, ModelKind, SchemaField};
use superimage_core::request::{CONTROLNET_TYPES, SAMPLERS};
use superimage_core::wildcards::WildcardMode;
use superimage_core::{ClaudeTask, ComposeMode, Draft, JobState, LibraryImage, LibraryQuery};
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskKind};

use crate::app::{App, Dialog};
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// Images shown in the feed.
const FEED_LIMIT: u32 = 120;
/// Gap between feed tiles.
const FEED_GAP: f32 = 6.0;
/// Room the floating prompt box keeps below the feed.
const PROMPT_ROOM: f32 = 170.0;

/// Form revision, catalog time, settings revision.
type EstimateKey = (u64, i64, u64);
/// The price line and the plan's warnings.
type PriceLine = (String, Vec<String>);

#[derive(Default)]
pub struct CreatePage {
    pub model_picker: bool,
    model_query: String,
    negative_open: bool,
    advanced_open: bool,
    snippets_open: bool,
    ideas_open: bool,
    idea: String,
    instruction: String,
    seed_text: Option<String>,
    grid_x: Option<String>,
    grid_y: Option<String>,
    /// The cost line for the current form, by workspace revision.
    /// The price line and what it was computed from: form revision, catalog time, settings revision.
    /// The price line and the plan's warnings (shown on hover), or why there is no plan.
    estimate: Option<(EstimateKey, Result<PriceLine, String>)>,
    feed: Option<(u64, Vec<LibraryImage>)>,
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    egui::Panel::left("create-settings")
        .default_size(t.size.sidebar)
        .size_range(260.0..=460.0)
        .resizable(true)
        .frame(Frame::NONE.fill(t.surface.panel).inner_margin(Margin::same(t.space.pad_panel as i8)))
        .show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| settings(app, ui, &t));
        });
    if app.ui.show_inspector && app.session.focused_image().is_some() {
        egui::Panel::right("create-inspector")
            .default_size(t.size.inspector)
            .size_range(280.0..=560.0)
            .resizable(true)
            .frame(Frame::NONE.fill(t.surface.panel))
            .show(ui, |ui| super::inspector::show(app, ui));
    }
    egui::CentralPanel::default().frame(Frame::NONE.fill(t.surface.background)).show(ui, |ui| {
        let area = ui.max_rect();
        feed(app, ui, &t, area);
        prompt_box(app, ui, &t, area);
    });
    if app.create.model_picker {
        model_picker(app, ui.ctx(), &t);
    }
}

// --- Settings ------------------------------------------------------------------------------------

fn settings(app: &mut App, ui: &mut Ui, t: &Tokens) {
    model_card(app, ui, t);
    let draft = app.session.draft().clone();
    let model = app.session.draft_model().cloned();
    ui.add_space(t.space.section);
    widgets::section(
        ui,
        "Mode",
        Some(
            "Single: one request. Batch: many prompts from {a|b} alternatives and __lists__, and repeats with new seeds. Grid: compare one setting across values, everything else (also the seed) stays the same.",
        ),
    );
    ui.horizontal(|ui| {
        for (mode, label) in [(ComposeMode::Single, "Single"), (ComposeMode::Batch, "Batch"), (ComposeMode::Grid, "Grid")] {
            if widgets::chip(ui, label, draft.mode == mode).clicked() {
                let name = match mode {
                    ComposeMode::Single => "single",
                    ComposeMode::Batch => "batch",
                    ComposeMode::Grid => "grid",
                };
                app.run(c::DRAFT_SET_MODE, json!({"mode": name}));
            }
        }
    });
    match draft.mode {
        ComposeMode::Batch => batch_settings(app, ui, t, &draft),
        ComposeMode::Grid => grid_settings(app, ui, t, &draft),
        ComposeMode::Single => {}
    }
    let Some(model) = model else {
        ui.add_space(t.space.section);
        widgets::muted(ui, "Choose a model to see its settings.");
        return;
    };
    match model.kind() {
        ModelKind::Classic => classic_settings(app, ui, t, &draft, &model),
        ModelKind::GemImage | ModelKind::Video => schema_settings(app, ui, t, &draft, &model),
    }
    ui.add_space(t.space.section);
    presets(app, ui, t);
}

fn model_card(app: &mut App, ui: &mut Ui, t: &Tokens) {
    widgets::section(
        ui,
        "Model",
        Some("Classic models cost credits (1-3 per image). Premium and video models cost gems and offer their own settings."),
    );
    let model = app.session.draft_model().cloned();
    let response = widgets::card_frame(t)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(vec2(48.0, 48.0), Sense::hover());
                ui.painter().rect_filled(rect, CornerRadius::same(t.radius.control), t.surface.sunken);
                if let Some(url) = model.as_ref().and_then(|model| model.featured_image.clone())
                    && let Some(texture) = app.images.web(&url)
                {
                    let [w, h] = texture.size().map(|v| v as f32);
                    ui.painter().image(texture.id(), rect, super::cover_uv(w, h), Color32::WHITE);
                }
                ui.vertical(|ui| match &model {
                    Some(model) => {
                        ui.label(RichText::new(&model.title).family(theme::semibold()).size(t.font.title));
                        ui.horizontal(|ui| {
                            let color = if model.kind().uses_gems() { t.status.badge } else { t.text.muted };
                            widgets::badge(ui, model.kind().label(), color);
                            if let Some((low, high)) = model.price_range() {
                                let unit = if model.kind().uses_gems() { "gems" } else { "cr" };
                                let price = if (low - high).abs() < 1e-9 {
                                    format!("{} {unit}", superimage_core::cost::amount(low))
                                } else {
                                    format!("{}-{} {unit}", superimage_core::cost::amount(low), superimage_core::cost::amount(high))
                                };
                                widgets::faint(ui, price);
                            }
                        });
                    }
                    None => {
                        ui.label(RichText::new("No model chosen").family(theme::semibold()));
                        let hint = if !app.session.has_key() {
                            "Add an API key to load the models"
                        } else if app.session.busy(&TaskKind::Catalog) {
                            "Loading the catalog…"
                        } else if app.session.catalog().is_empty() {
                            "Not loaded: Models → Refresh models"
                        } else {
                            "Click to choose"
                        };
                        widgets::faint(ui, hint);
                    }
                });
            });
        })
        .response
        .interact(Sense::click());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Choose model"));
    if response.on_hover_text("Choose model").clicked() {
        app.create.model_picker = true;
    }
}

fn classic_settings(app: &mut App, ui: &mut Ui, t: &Tokens, draft: &Draft, model: &Model) {
    ui.add_space(t.space.section);
    widgets::section(
        ui,
        "Size",
        Some("First the shape (aspect ratio), then the size. Larger sizes cost a little more; the price per image is on each size."),
    );
    // Shapes first, sizes of the chosen shape second: a model can offer 20+ sizes.
    let current = aspect_label(draft.width, draft.height);
    let mut shapes: Vec<String> = Vec::new();
    for resolution in &model.config.resolutions {
        let label = aspect_label(resolution.width, resolution.height);
        if !shapes.contains(&label) {
            shapes.push(label);
        }
    }
    ui.horizontal_wrapped(|ui| {
        for shape in &shapes {
            if widgets::chip(ui, shape, *shape == current).on_hover_text(format!("Shape {shape}")).clicked() && *shape != current {
                // The largest size of that shape that is not dearer than needed: the middle one.
                let sizes: Vec<_> = model.config.resolutions.iter().filter(|r| aspect_label(r.width, r.height) == *shape).collect();
                if let Some(resolution) = sizes.get(sizes.len().saturating_sub(1) / 2) {
                    app.run(c::DRAFT_SET, json!({"width": resolution.width, "height": resolution.height}));
                }
            }
        }
        if widgets::icon_button(ui, Icon::Swap, "Swap width and height", t.size.control_sm, false).clicked() {
            app.run(c::DRAFT_SWAP_SIZE, json!({}));
        }
    });
    ui.horizontal_wrapped(|ui| {
        for resolution in model.config.resolutions.iter().filter(|r| aspect_label(r.width, r.height) == current) {
            let selected = resolution.width == draft.width && resolution.height == draft.height;
            let label = format!("{}×{}", resolution.width, resolution.height);
            let response = widgets::chip(ui, &label, selected).on_hover_text(format!(
                "{} · {} credits per image",
                resolution.name,
                superimage_core::cost::amount(resolution.credit_cost)
            ));
            if response.clicked() {
                app.run(c::DRAFT_SET, json!({"width": resolution.width, "height": resolution.height}));
            }
        }
    });
    ui.add_space(t.space.item);
    widgets::row(ui, "Images", Some("How many pictures one request makes (1-4). Each costs the size's price."), |ui, _| {
        for count in 1..=4u32 {
            if widgets::chip(ui, &count.to_string(), draft.count == count).clicked() {
                app.run(c::DRAFT_SET, json!({"count": count}));
            }
        }
    });
    seed_row(app, ui, t, draft);
    // LoRA style and character, when the model supports them.
    if model.capabilities.lora {
        style_row(app, ui, draft, model);
    }
    if model.capabilities.character {
        character_row(app, ui, draft, model);
    }
    ui.add_space(t.space.item);
    let header = egui::CollapsingHeader::new(RichText::new("ADVANCED").family(theme::hud()).size(t.font.hud).color(t.text.faint))
        .id_salt("advanced")
        .default_open(app.create.advanced_open);
    let response = header.show(ui, |ui| advanced(app, ui, t, draft, model));
    app.create.advanced_open = response.fully_open();
}

fn seed_row(app: &mut App, ui: &mut Ui, t: &Tokens, draft: &Draft) {
    widgets::row(
        ui,
        "Seed",
        Some(
            "The starting noise. The same seed with the same settings makes the same picture. Random gives every job a new one; the dice picks a fixed random seed.",
        ),
        |ui, label| {
            let mut random = draft.seed.is_none();
            if widgets::toggle(ui, &mut random, "Random").changed() {
                if random {
                    app.run(c::DRAFT_SET, json!({"seed": null}));
                } else {
                    app.run(c::DRAFT_NEW_SEED, json!({}));
                }
                app.create.seed_text = None;
            }
            if let Some(seed) = draft.seed {
                // The typed text lives only while the field has focus; otherwise the field shows
                // the form's seed (a remix, undo or script may have changed it).
                let field = ui.make_persistent_id("seed-field");
                if !ui.memory(|memory| memory.has_focus(field)) {
                    app.create.seed_text = None;
                }
                let text = app.create.seed_text.get_or_insert_with(|| seed.to_string());
                let response = ui
                    .add(egui::TextEdit::singleline(text).id(field).desired_width(96.0).font(egui::FontId::monospace(t.font.mono)))
                    .labelled_by(label);
                if response.changed()
                    && let Ok(value) = text.trim().parse::<u64>()
                {
                    app.run(c::DRAFT_SET, json!({"seed": value}));
                }
                if response.lost_focus() {
                    app.create.seed_text = None;
                }
                if widgets::icon_button(ui, Icon::Dice, "New random seed", t.size.control_sm, false).clicked() {
                    app.run(c::DRAFT_NEW_SEED, json!({}));
                    app.create.seed_text = None;
                }
            }
        },
    );
}

fn style_row(app: &mut App, ui: &mut Ui, draft: &Draft, model: &Model) {
    let loras = app.session.catalog().loras.get(&model.id).cloned();
    widgets::row(ui, "Style", Some("LoRA styles add a look or a concept. Their trigger words are added to the prompt."), |ui, label| match loras {
        Some(loras) => {
            let current = draft.style.as_ref().map(|style| style.slug.clone()).unwrap_or_default();
            let mut options: Vec<(String, String)> = vec![(String::new(), "None".to_owned())];
            options.extend(loras.iter().map(|lora| (lora.slug.clone(), lora.name.clone())));
            if let Some(slug) = widgets::dropdown(ui, "style", "Style", &current, &options, 180.0) {
                let style = loras.iter().find(|lora| lora.slug == slug).map(superimage_engine::commands::style_from_lora);
                app.run(c::DRAFT_SET, json!({"style": style}));
            }
            let _ = label;
        }
        None => {
            if !app.session.busy(&TaskKind::Loras(model.id.clone())) {
                app.run(c::MODELS_LORAS, json!({"model": model.id}));
            }
            widgets::faint(ui, "Loading styles…");
        }
    });
}

fn character_row(app: &mut App, ui: &mut Ui, draft: &Draft, model: &Model) {
    let characters = app.session.catalog().characters.get(&model.id).cloned();
    widgets::row(
        ui,
        "Character",
        Some("A consistent person who looks the same in every picture. Their code is put in front of the prompt."),
        |ui, _| match characters {
            Some(characters) => {
                let current = draft.character.as_ref().map(|character| character.embed_code.clone()).unwrap_or_default();
                let mut options: Vec<(String, String)> = vec![(String::new(), "None".to_owned())];
                options.extend(characters.iter().map(|character| (character.embed_code.clone(), character.name.clone())));
                if let Some(code) = widgets::dropdown(ui, "character", "Character", &current, &options, 180.0) {
                    let chosen = characters
                        .iter()
                        .find(|character| character.embed_code == code)
                        .map(|character| json!({"name": character.name, "embedCode": character.embed_code}));
                    app.run(c::DRAFT_SET, json!({"character": chosen}));
                }
            }
            None => {
                if !app.session.busy(&TaskKind::Characters(model.id.clone())) {
                    app.run(c::MODELS_CHARACTERS, json!({"model": model.id}));
                }
                widgets::faint(ui, "Loading characters…");
            }
        },
    );
}

fn advanced(app: &mut App, ui: &mut Ui, t: &Tokens, draft: &Draft, model: &Model) {
    let steps = model.config.steps;
    if steps.is_adjustable() {
        widgets::row(ui, "Steps", Some("Denoising steps. More can add detail but takes longer; 20-30 is usually enough."), |ui, _| {
            let mut value = draft.steps_for(model) as f32;
            let response = widgets::slider(ui, &mut value, steps.min as f32..=steps.max as f32, steps.step.unwrap_or(1.0) as f32, 130.0, "Steps");
            gesture(app, &response, "Change steps");
            if response.changed() {
                app.run(c::DRAFT_SET, json!({"steps": value.round() as u32}));
            }
            widgets::mono(ui, format!("{}", value.round()));
        });
    }
    let guidance = model.config.guidance;
    if guidance.is_adjustable() {
        widgets::row(
            ui,
            "Guidance",
            Some("How strictly the picture follows the prompt (CFG). Higher is more literal, lower more creative. 7 is a good start."),
            |ui, _| {
                let mut value = draft.guidance_for(model) as f32;
                let response = widgets::slider(
                    ui,
                    &mut value,
                    guidance.min as f32..=guidance.max as f32,
                    guidance.step.unwrap_or(0.5) as f32,
                    130.0,
                    "Guidance",
                );
                gesture(app, &response, "Change guidance");
                if response.changed() {
                    app.run(c::DRAFT_SET, json!({"guidance": value}));
                }
                widgets::mono(ui, format!("{value:.1}"));
            },
        );
    }
    widgets::row(ui, "Sampler", Some("The method that turns noise into the picture. Restart is Supermachine's default."), |ui, _| {
        let current = draft.sampler.clone().unwrap_or_else(|| "Restart".to_owned());
        let options: Vec<(String, String)> = SAMPLERS.iter().map(|name| ((*name).to_owned(), (*name).to_owned())).collect();
        if let Some(sampler) = widgets::dropdown(ui, "sampler", "Sampler", &current, &options, 160.0) {
            app.run(c::DRAFT_SET, json!({"sampler": sampler}));
        }
    });
    if model.capabilities.img2img {
        image_slot(
            app,
            ui,
            t,
            "img2img",
            "Start image",
            "Image to image: the picture is made from this image. Strength 0 keeps it, 1 ignores it.",
            draft.img2img.as_ref().map(|input| &input.image),
        );
        if let Some(input) = &draft.img2img {
            widgets::row(ui, "Strength", None, |ui, _| {
                let mut value = input.strength as f32;
                let response = widgets::slider(ui, &mut value, 0.0..=1.0, 0.05, 130.0, "Strength");
                gesture(app, &response, "Change strength");
                if response.changed() {
                    app.run(c::DRAFT_SET_IMAGE, json!({"slot": "img2img", "image": input.image, "strength": value}));
                }
                widgets::mono(ui, format!("{value:.2}"));
            });
        }
    }
    if model.capabilities.controlnet && superimage_core::request::CONTROLNET_AVAILABLE {
        image_slot(
            app,
            ui,
            t,
            "controlnet",
            "Guide image",
            "ControlNet: keeps edges (canny), the pose (openpose), depth or the composition of this image.",
            draft.controlnet.as_ref().map(|input| &input.image),
        );
        if let Some(input) = &draft.controlnet {
            widgets::row(ui, "Guide", None, |ui, _| {
                let options: Vec<(String, String)> = CONTROLNET_TYPES.iter().map(|kind| ((*kind).to_owned(), (*kind).to_owned())).collect();
                if let Some(kind) = widgets::dropdown(ui, "controlnet", "Guide type", &input.kind, &options, 140.0) {
                    app.run(c::DRAFT_SET_IMAGE, json!({"slot": "controlnet", "image": input.image, "kind": kind}));
                }
            });
        }
    }
    ui.add_space(t.space.item);
    let mut options = draft.options;
    let mut changed = widgets::toggle(ui, &mut options.face_enhance, "Enhance faces").on_hover_text("Fixes small faces after generating.").changed();
    changed |= widgets::toggle(ui, &mut options.prompt_enhance, "Let Supermachine enhance the prompt").changed();
    changed |= widgets::toggle(ui, &mut options.tiling, "Seamless tile")
        .on_hover_text("For patterns and textures that repeat without visible edges.")
        .changed();
    if changed {
        app.run(c::DRAFT_SET, json!({"options": options}));
    }
}

/// "16:9", "3:4", "1:1" for a size; close ratios snap to the common names (1344×768 → 16:9).
pub fn aspect_label(width: u32, height: u32) -> String {
    /// Common shapes, as (name, width share, height share).
    const SHAPES: [(&str, f32, f32); 11] = [
        ("1:1", 1.0, 1.0),
        ("4:5", 4.0, 5.0),
        ("3:4", 3.0, 4.0),
        ("2:3", 2.0, 3.0),
        ("9:16", 9.0, 16.0),
        ("9:21", 9.0, 21.0),
        ("5:4", 5.0, 4.0),
        ("4:3", 4.0, 3.0),
        ("3:2", 3.0, 2.0),
        ("16:9", 16.0, 9.0),
        ("21:9", 21.0, 9.0),
    ];
    if width == 0 || height == 0 {
        return "?".into();
    }
    let ratio = width as f32 / height as f32;
    SHAPES
        .iter()
        .min_by(|a, b| (a.1 / a.2 - ratio).abs().total_cmp(&(b.1 / b.2 - ratio).abs()))
        .filter(|shape| ((shape.1 / shape.2) - ratio).abs() / ratio < 0.06)
        .map_or_else(|| format!("{width}:{height}"), |shape| shape.0.to_owned())
}

/// Wraps a slider's drag into one undo step; Escape (in `App::step`) restores.
fn gesture(app: &mut App, response: &egui::Response, label: &str) {
    if response.drag_started() || response.gained_focus() {
        app.session.begin_gesture(label);
    }
    if response.drag_stopped() || response.lost_focus() {
        app.session.commit_gesture();
    }
}

/// An input image slot: thumbnail or a placeholder, with pick / clear.
fn image_slot(app: &mut App, ui: &mut Ui, t: &Tokens, slot: &str, label: &str, help: &str, image: Option<&ImageRef>) {
    widgets::row(ui, label, Some(help), |ui, _| match image {
        Some(image) => {
            let (rect, response) = ui.allocate_exact_size(vec2(40.0, 40.0), Sense::hover());
            ui.painter().rect_filled(rect, CornerRadius::same(t.radius.control), t.surface.sunken);
            if let ImageRef::Library(id) = image
                && let Some(texture) = app.images.thumb(*id)
            {
                let [w, h] = texture.size().map(|v| v as f32);
                ui.painter().image(texture.id(), rect, super::cover_uv(w, h), Color32::WHITE);
            } else {
                icons::paint(ui, rect, Icon::Library, 16.0, t.text.muted);
            }
            response.on_hover_text(image.describe());
            if widgets::icon_button(ui, Icon::Close, &format!("Remove the {}", label.to_lowercase()), t.size.control_sm, false).clicked() {
                app.run(c::DRAFT_SET_IMAGE, json!({"slot": slot, "image": null}));
            }
        }
        None => {
            let choose = widgets::icon_text_button(ui, Icon::Folder, "Choose…", Variant::Secondary);
            if widgets::named(choose, &format!("Choose the {}…", label.to_lowercase()))
                .on_hover_text("Or drop an image on the window, or paste one (Ctrl+V).")
                .clicked()
            {
                let picked = app.platform.pick_images.as_ref().map(|pick| pick(false)).unwrap_or_default();
                if let Some(path) = picked.first() {
                    app.run(c::DRAFT_SET_IMAGE, json!({"slot": slot, "image": path.to_string_lossy()}));
                }
            }
            if let Some(focused) = app.session.focused_image()
                && widgets::button(ui, "Use selected", Variant::Ghost).on_hover_text("The image shown in the inspector").clicked()
            {
                app.run(c::DRAFT_SET_IMAGE, json!({"slot": slot, "image": focused.0}));
            }
        }
    });
}

/// The form of a premium or video model, built from its input schema.
fn schema_settings(app: &mut App, ui: &mut Ui, t: &Tokens, draft: &Draft, model: &Model) {
    let Some(schema) = model.schema() else { return };
    ui.add_space(t.space.section);
    widgets::section(
        ui,
        if model.kind() == ModelKind::Video { "Video settings" } else { "Settings" },
        Some("These settings come from the model itself. Options marked ×N multiply the gem price."),
    );
    for field in schema.ordered() {
        if matches!(field.name.as_str(), "positivePrompt" | "negativePrompt") {
            continue;
        }
        schema_field(app, ui, t, draft, field);
    }
}

fn schema_field(app: &mut App, ui: &mut Ui, t: &Tokens, draft: &Draft, field: &SchemaField) {
    let value = draft.gem_values.get(&field.name).cloned().unwrap_or_else(|| field.default.clone());
    let help = (!field.description.is_empty()).then_some(field.description.as_str());
    let set = |app: &mut App, value: Value| {
        let mut values = Map::new();
        values.insert(field.name.clone(), value);
        app.run(c::DRAFT_SET, json!({"gemValues": values}));
    };
    match field.kind {
        FieldKind::Dropzone => {
            let images: Vec<ImageRef> = match &value {
                Value::Array(items) => items.iter().filter_map(|item| serde_json::from_value(item.clone()).ok()).collect(),
                other => serde_json::from_value(other.clone()).ok().into_iter().collect(),
            };
            widgets::row(ui, field.label(), help, |ui, _| {
                ui.vertical(|ui| {
                    for image in &images {
                        widgets::faint(ui, image.describe());
                    }
                    ui.horizontal(|ui| {
                        let multiple = field.multiple || field.max_files.is_some_and(|max| max > 1);
                        let choose =
                            widgets::icon_text_button(ui, Icon::Folder, if images.is_empty() { "Choose…" } else { "Add…" }, Variant::Secondary);
                        let verb = if images.is_empty() { "Choose" } else { "Add to" };
                        if widgets::named(choose, &format!("{verb} {}…", field.label())).clicked() {
                            let picked = app.platform.pick_images.as_ref().map(|pick| pick(multiple)).unwrap_or_default();
                            for path in picked {
                                app.run(c::DRAFT_SET_IMAGE, json!({"slot": field.name, "image": path.to_string_lossy(), "append": multiple}));
                            }
                        }
                        if let Some(focused) = app.session.focused_image()
                            && widgets::button(ui, "Use selected", Variant::Ghost).clicked()
                        {
                            app.run(c::DRAFT_SET_IMAGE, json!({"slot": field.name, "image": focused.0, "append": multiple}));
                        }
                        if !images.is_empty()
                            && widgets::icon_button(ui, Icon::Close, &format!("Clear {}", field.label()), t.size.control_sm, false).clicked()
                        {
                            app.run(c::DRAFT_SET_IMAGE, json!({"slot": field.name, "image": null}));
                        }
                    });
                });
            });
        }
        FieldKind::Dropdown => {
            widgets::row(ui, field.label(), help, |ui, _| {
                let options: Vec<(Value, String)> = field
                    .options
                    .iter()
                    .map(|option| {
                        let multiplier = option.gem_multiplier.filter(|m| (*m - 1.0).abs() > 1e-9).map(|m| format!("  ×{m}")).unwrap_or_default();
                        (option.value.clone(), format!("{}{multiplier}", option.label))
                    })
                    .collect();
                let current = field.option_for(&value).map(|option| option.value.clone()).unwrap_or(value.clone());
                if let Some(picked) = widgets::dropdown(ui, &field.name, field.label(), &current, &options, 180.0) {
                    set(app, picked);
                }
            });
        }
        FieldKind::MultiSelect => {
            widgets::row(ui, field.label(), help, |ui, _| {
                ui.horizontal_wrapped(|ui| {
                    let chosen: Vec<Value> = value.as_array().cloned().unwrap_or_default();
                    for option in &field.options {
                        let on = chosen.iter().any(|item| superimage_core::remote::values_match(item, &option.value));
                        if widgets::chip(ui, &option.label, on).clicked() {
                            let mut next: Vec<Value> =
                                chosen.iter().filter(|item| !superimage_core::remote::values_match(item, &option.value)).cloned().collect();
                            if !on {
                                next.push(option.value.clone());
                            }
                            set(app, Value::Array(next));
                        }
                    }
                });
            });
        }
        FieldKind::Boolean => {
            let mut on = value.as_bool().unwrap_or(false);
            ui.horizontal(|ui| {
                if widgets::toggle(ui, &mut on, field.label()).changed() {
                    set(app, Value::Bool(on));
                }
                if let Some(help) = help {
                    widgets::info(ui, help);
                }
            });
        }
        FieldKind::Slider | FieldKind::Number => {
            let (low, high) = (field.min.unwrap_or(0.0), field.max.unwrap_or(f64::from(u16::MAX)));
            widgets::row(ui, field.label(), help, |ui, _| {
                if field.kind == FieldKind::Slider && high > low && high - low <= 10_000.0 {
                    let mut number = value.as_f64().or_else(|| value.as_str().and_then(|text| text.parse().ok())).unwrap_or(low) as f32;
                    let step = field.step.unwrap_or(1.0) as f32;
                    let response = widgets::slider(ui, &mut number, low as f32..=high as f32, step, 130.0, field.label());
                    gesture(app, &response, "Change setting");
                    if response.changed() {
                        set(app, json!(if step >= 1.0 { Value::from(number.round() as i64) } else { Value::from(f64::from(number)) }));
                    }
                    widgets::mono(ui, format!("{number}"));
                } else {
                    let mut text = match &value {
                        Value::Null => String::new(),
                        Value::String(text) => text.clone(),
                        other => other.to_string(),
                    };
                    let response = ui.add(egui::TextEdit::singleline(&mut text).desired_width(120.0).hint_text("automatic"));
                    let name = format!("{} (empty: automatic)", field.label());
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, &name));
                    if response.changed() {
                        let parsed = text
                            .trim()
                            .parse::<f64>()
                            .ok()
                            .map(|number| if number.fract() == 0.0 { Value::from(number as i64) } else { Value::from(number) });
                        set(app, parsed.unwrap_or(Value::Null));
                    }
                }
            });
        }
        FieldKind::Text | FieldKind::Textarea | FieldKind::ColorPalette | FieldKind::Unknown => {
            widgets::row(ui, field.label(), help, |ui, _| {
                let mut text = match &value {
                    Value::Null => String::new(),
                    Value::String(text) => text.clone(),
                    other => other.to_string(),
                };
                let response =
                    widgets::text_field(ui, &mut text, if field.placeholder.is_empty() { field.label() } else { &field.placeholder }, 180.0);
                if response.changed() {
                    let parsed = if matches!(field.kind, FieldKind::ColorPalette | FieldKind::Unknown) {
                        serde_json::from_str(&text).unwrap_or(Value::from(text))
                    } else {
                        Value::from(text)
                    };
                    set(app, parsed);
                }
            });
        }
    }
}

fn batch_settings(app: &mut App, ui: &mut Ui, t: &Tokens, draft: &Draft) {
    ui.add_space(t.space.item);
    widgets::row(ui, "Repeats", Some("Each prompt is made this many times, with a new seed each time."), |ui, _| {
        let mut repeats = draft.batch.repeats as f32;
        let response = widgets::slider(ui, &mut repeats, 1.0..=20.0, 1.0, 130.0, "Repeats");
        gesture(app, &response, "Change repeats");
        if response.changed() {
            app.run(c::DRAFT_SET, json!({"batch": {"repeats": repeats as u32}}));
        }
        widgets::mono(ui, format!("{repeats}"));
    });
    widgets::row(
        ui,
        "Variations",
        Some(
            "Write {red|green|blue} for alternatives or __name__ for a wildcard list (Snippets). All makes every combination once; Sample draws a number of them at random.",
        ),
        |ui, _| {
            // Short labels: the row must fit the panel's narrowest width. ("Random" is the seed's.)
            for (mode, label) in [(WildcardMode::Matrix, "All"), (WildcardMode::Random, "Sample")] {
                if widgets::chip(ui, label, draft.batch.wildcard_mode == mode).clicked() {
                    app.run(c::DRAFT_SET, json!({"batch": {"wildcardMode": mode}}));
                }
            }
        },
    );
    if draft.batch.wildcard_mode == WildcardMode::Random {
        widgets::row(ui, "Prompts", None, |ui, _| {
            let mut count = draft.batch.random_count as f32;
            let response = widgets::slider(ui, &mut count, 1.0..=50.0, 1.0, 130.0, "Random prompts");
            gesture(app, &response, "Change prompt count");
            if response.changed() {
                app.run(c::DRAFT_SET, json!({"batch": {"randomCount": count as u32}}));
            }
            widgets::mono(ui, format!("{count}"));
        });
    }
    let combinations = superimage_core::wildcards::combinations(&draft.prompt, &app.session.workspace().wildcards);
    match combinations {
        Ok(count) if count > 1 => widgets::faint(ui, format!("The prompt has {count} combinations.")),
        Ok(_) => widgets::faint(ui, "The prompt has no {a|b} alternatives yet."),
        Err(error) => widgets::faint(ui, error.to_string()),
    };
}

fn grid_settings(app: &mut App, ui: &mut Ui, t: &Tokens, draft: &Draft) {
    ui.add_space(t.space.item);
    for (axis_name, axis, text_slot) in [("x", draft.grid.x.clone(), 0), ("y", draft.grid.y.clone(), 1)] {
        let title = if axis_name == "x" { "Columns" } else { "Rows (optional)" };
        widgets::row(ui, title, None, |ui, _| {
            let mut options: Vec<(Option<AxisKind>, String)> = Vec::new();
            if axis_name == "y" {
                options.push((None, "None".to_owned()));
            }
            options.extend(AxisKind::ALL.iter().map(|kind| (Some(*kind), kind.label().to_owned())));
            let current = axis.as_ref().map(|axis| axis.kind);
            if let Some(kind) = widgets::dropdown(ui, &format!("grid-{axis_name}"), title, &current, &options, 170.0) {
                let value = kind.map(|kind| json!({"kind": kind, "values": axis.as_ref().map(|axis| axis.values.clone()).unwrap_or_default()}));
                app.run(c::DRAFT_SET, json!({"grid": {axis_name: value}}));
            }
        });
        if let Some(axis) = &axis {
            widgets::row(ui, "Values", Some(axis.kind.help()), |ui, _| {
                let slot = if text_slot == 0 { &mut app.create.grid_x } else { &mut app.create.grid_y };
                let text = slot.get_or_insert_with(|| axis.values.join(", "));
                let label = if text_slot == 0 { "Column values, comma separated" } else { "Row values, comma separated" };
                let response = widgets::text_field(ui, text, label, f32::INFINITY);
                if response.changed() {
                    let values: Vec<String> = text.split(',').map(str::trim).filter(|value| !value.is_empty()).map(str::to_owned).collect();
                    let text_copy = text.clone();
                    app.run(c::DRAFT_SET, json!({"grid": {axis_name: {"kind": axis.kind, "values": values}}}));
                    let slot = if text_slot == 0 { &mut app.create.grid_x } else { &mut app.create.grid_y };
                    *slot = Some(text_copy);
                }
                // Typed text lives only while the field has focus; otherwise it shows the form
                // (undo or a script may have changed the values).
                if !response.has_focus() {
                    let slot = if text_slot == 0 { &mut app.create.grid_x } else { &mut app.create.grid_y };
                    *slot = None;
                }
            });
            if axis.kind == AxisKind::Model {
                widgets::faint(ui, "Model values are ids or exact titles; see the Models page (copy id).");
            }
        }
    }
    widgets::faint(ui, format!("{} picture(s) in the grid.", draft.grid.cell_count()));
}

fn presets(app: &mut App, ui: &mut Ui, t: &Tokens) {
    widgets::section(
        ui,
        "Presets",
        Some("A preset stores the form (model, settings, prompt) to bring back with one click. Ctrl+S saves the current form."),
    );
    let presets = app.session.workspace().presets.clone();
    if presets.is_empty() {
        widgets::faint(ui, "No presets yet.");
    }
    for preset in presets {
        ui.horizontal(|ui| {
            let response = widgets::list_row(ui, None, &preset.name, preset.scope.label(), false);
            let response = if preset.description.is_empty() { response } else { response.on_hover_text(&preset.description) };
            if response.clicked() {
                app.run(c::PRESET_APPLY, json!({"id": preset.id}));
            }
            response.context_menu(|ui| {
                if ui.button("Overwrite with the current form").clicked() {
                    app.run(c::PRESET_UPDATE, json!({"id": preset.id}));
                    ui.close();
                }
                if ui.button("Delete").clicked() {
                    app.run(c::PRESET_DELETE, json!({"id": preset.id}));
                    ui.close();
                }
            });
        });
    }
    ui.add_space(t.space.tight);
    if widgets::icon_text_button(ui, Icon::Add, "Save as preset…", Variant::Ghost).clicked() {
        app.dialog = Some(Dialog::SavePreset { name: String::new(), scope: Default::default(), description: String::new() });
    }
}

// --- Feed ----------------------------------------------------------------------------------------

fn feed(app: &mut App, ui: &mut Ui, t: &Tokens, area: Rect) {
    let revision = app.session.library_revision();
    if app.create.feed.as_ref().is_none_or(|(seen, _)| *seen != revision) {
        let query = LibraryQuery { limit: FEED_LIMIT, ..LibraryQuery::default() };
        let images = app.session.library().search(&query).map(|result| result.images).unwrap_or_default();
        app.create.feed = Some((revision, images));
    }
    let images = app.create.feed.as_ref().map(|(_, images)| images.clone()).unwrap_or_default();
    let running: Vec<(String, u32, bool)> = app
        .session
        .jobs()
        .iter()
        .filter(|job| !job.state.is_finished())
        .map(|job| (job.label.clone(), job.expected, matches!(job.state, JobState::Queued | JobState::Held { .. })))
        .collect();
    let inner = area.shrink2(vec2(t.space.pad_panel, 0.0));
    let mut feed_ui = ui.new_child(
        egui::UiBuilder::new().max_rect(Rect::from_min_max(inner.min + vec2(0.0, t.space.pad_panel), pos2(inner.max.x, inner.max.y - PROMPT_ROOM))),
    );
    if images.is_empty() && running.is_empty() {
        let has_key = app.session.has_key();
        let (title, body) = if has_key {
            ("Nothing made yet", "Write a prompt below and press Generate (Ctrl+Enter). Your pictures appear here and in the Library.")
        } else {
            ("Add your API key to start", "SuperImage Studio needs a Supermachine API key (Profile → API on supermachine.art).")
        };
        if widgets::empty_state(&mut feed_ui, Icon::Create, title, body, (!has_key).then_some("Add API key")) {
            app.dialog = Some(Dialog::AddProfile { name: "My account".into(), key: String::new() });
        }
        return;
    }
    let side = app.ui.thumb_size.clamp(96.0, 360.0);
    egui::ScrollArea::vertical().id_salt("feed").auto_shrink([false, false]).show(&mut feed_ui, |ui| {
        let columns = ((ui.available_width() + FEED_GAP) / (side + FEED_GAP)).floor().max(1.0) as usize;
        let side = (ui.available_width() - FEED_GAP * (columns as f32 - 1.0)) / columns as f32;
        let order: Vec<superimage_core::ImageId> = images.iter().map(|image| image.id).collect();
        let selection = app.session.selection().images.clone();
        let mut tiles: Vec<Tile> =
            running.iter().flat_map(|(label, expected, waiting)| (0..*expected).map(|_| Tile::Pending(label.clone(), *waiting))).collect();
        tiles.extend(images.iter().cloned().map(|image| Tile::Done(Box::new(image))));
        for chunk in tiles.chunks(columns) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = FEED_GAP;
                for tile in chunk {
                    match tile {
                        Tile::Pending(label, waiting) => pending_tile(ui, t, side, label, *waiting),
                        Tile::Done(image) => {
                            let response = super::image_tile(app, ui, image, side, selection.contains(&image.id));
                            if response.clicked() {
                                super::select_click(app, ui, image.id, &order);
                                app.ui.show_inspector = true;
                            }
                            if response.double_clicked() {
                                app.run(c::DRAFT_FROM_IMAGE, json!({"id": image.id.0}));
                            }
                            tile_menu(app, &response, image);
                        }
                    }
                }
            });
            ui.add_space(FEED_GAP);
        }
        ui.add_space(t.space.section);
    });
}

enum Tile {
    Pending(String, bool),
    Done(Box<LibraryImage>),
}

fn pending_tile(ui: &mut Ui, t: &Tokens, side: f32, label: &str, waiting: bool) {
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::ZERO, t.surface.sunken);
    ui.painter().rect_stroke(rect.shrink(0.5), CornerRadius::ZERO, Stroke::new(1.0, t.line.dashed), egui::StrokeKind::Inside);
    let time = ui.input(|input| input.time) as f32;
    let pulse = 0.5 + 0.5 * (time * 2.0).sin();
    let color = if waiting { t.text.faint } else { t.accent.solid.gamma_multiply(0.5 + 0.5 * pulse) };
    icons::paint(ui, rect, Icon::Create, 24.0, color);
    let text = if waiting { "Waiting" } else { "Generating" };
    ui.painter().text(
        rect.center_bottom() + vec2(0.0, -14.0),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::new(t.font.hud, theme::hud()),
        t.text.faint,
    );
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, format!("{text}: {label}")));
}

/// Right-click menu of a result.
pub fn tile_menu(app: &mut App, response: &egui::Response, image: &LibraryImage) {
    response.context_menu(|ui| {
        if ui.button("Remix (load its settings)").clicked() {
            app.run(c::DRAFT_FROM_IMAGE, json!({"id": image.id.0}));
            ui.close();
        }
        if ui.button("Variations").clicked() {
            app.run(c::GENERATE_VARIATIONS, json!({"id": image.id.0}));
            ui.close();
        }
        if ui.button("Upscale ×2").clicked() {
            app.run(c::TOOL_RUN, json!({"tool": "upscale", "image": image.id.0, "settings": {"factor": 2.0}}));
            ui.close();
        }
        if ui.button("Remove background").clicked() {
            app.run(c::TOOL_RUN, json!({"tool": "removeBackground", "image": image.id.0}));
            ui.close();
        }
        if ui.button(if image.favorite { "Unmark favourite" } else { "Mark favourite" }).clicked() {
            app.run(c::LIBRARY_FAVORITE, json!({"ids": [image.id.0], "favorite": !image.favorite}));
            ui.close();
        }
        if ui.button("Copy prompt").clicked() {
            ui.ctx().copy_text(image.prompt.clone());
            app.toast(NoticeKind::Success, "Copied", "The prompt is on the clipboard.");
            ui.close();
        }
        ui.separator();
        if ui.button("Delete…").clicked() {
            app.dialog = Some(Dialog::ConfirmDelete { ids: vec![image.id], cloud: false });
            ui.close();
        }
    });
}

// --- Prompt box ----------------------------------------------------------------------------------

fn prompt_box(app: &mut App, ui: &mut Ui, t: &Tokens, area: Rect) {
    let width = (area.width() - 2.0 * t.space.pad_panel).min(860.0);
    let frame = Frame::new()
        .fill(t.surface.raised)
        .stroke(Stroke::new(1.0, t.line.divider))
        .corner_radius(CornerRadius::same(t.radius.prompt))
        .shadow(egui::epaint::Shadow { offset: [0, 8], blur: 24, spread: 0, color: t.surface.shadow })
        .inner_margin(Margin::symmetric(14, 12));
    egui::Area::new(egui::Id::unique("prompt-box"))
        .order(egui::Order::Middle)
        .fixed_pos(pos2(area.center().x - width / 2.0, area.bottom()))
        .pivot(egui::Align2::LEFT_BOTTOM)
        .constrain(false)
        .show(ui.ctx(), |ui| {
            ui.set_width(width);
            frame.show(ui, |ui| {
                ui.set_width(width - 28.0);
                prompt_contents(app, ui, t);
            });
            ui.add_space(t.space.pad_panel);
        });
}

fn prompt_contents(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let draft = app.session.draft().clone();
    let model = app.session.draft_model().cloned();
    if app.create.ideas_open {
        ideas_panel(app, ui, t);
    }
    if app.create.snippets_open {
        snippets_panel(app, ui, t);
    }
    if let Some(source) = draft.remix_of {
        ui.horizontal(|ui| {
            widgets::faint(ui, format!("Remix of #{source}"))
                .on_hover_text("The results join this picture's family (Show family), and Supermachine links the new batch to the one it came from.");
            if widgets::icon_button(ui, Icon::Close, "Stop linking to the remixed picture", t.size.control_sm, false).clicked() {
                app.run(c::DRAFT_SET, json!({"remixOf": null}));
            }
        });
        ui.add_space(4.0);
    }
    let mut prompt = draft.prompt.clone();
    let response = widgets::text_area(ui, &mut prompt, "Describe the picture… (Ctrl+Enter generates)", 2, egui::Id::unique("prompt"));
    if response.gained_focus() {
        app.session.begin_gesture("Edit prompt");
    }
    if response.changed() {
        app.run(c::DRAFT_SET, json!({"prompt": prompt}));
    }
    if response.lost_focus() {
        app.session.commit_gesture();
    }
    let classic = model
        .as_ref()
        .is_none_or(|model| model.kind() == ModelKind::Classic || model.schema().is_some_and(|schema| schema.field("negativePrompt").is_some()));
    if app.create.negative_open && classic {
        ui.add_space(4.0);
        let mut negative = draft.negative_prompt.clone();
        let response =
            widgets::text_area(ui, &mut negative, "Negative prompt: what to avoid (blurry, text, extra fingers…)", 1, egui::Id::unique("negative"));
        if response.gained_focus() {
            app.session.begin_gesture("Edit negative prompt");
        }
        if response.changed() {
            let field = if model.as_ref().is_some_and(|model| model.kind() != ModelKind::Classic) {
                json!({"gemValues": {"negativePrompt": negative}})
            } else {
                json!({"negativePrompt": negative})
            };
            app.run(c::DRAFT_SET, field);
        }
        if response.lost_focus() {
            app.session.commit_gesture();
        }
    }
    ui.add_space(6.0);
    let mut cost_fits = true;
    ui.horizontal(|ui| {
        if classic
            && widgets::chip(ui, "Avoid", app.create.negative_open).on_hover_text("Negative prompt: what should not be in the picture").clicked()
        {
            app.create.negative_open = !app.create.negative_open;
        }
        if widgets::chip(ui, "Snippets", app.create.snippets_open).on_hover_text("Ready-made prompt pieces and wildcard lists").clicked() {
            app.create.snippets_open = !app.create.snippets_open;
        }
        ui.add_space(4.0);
        claude_buttons(app, ui, t);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // A form the planner refuses (a grid without values …) cannot be generated: the reason
            // is the price line's error, shown beside the button.
            let plan_error = app.create.estimate.as_ref().and_then(|(_, line)| line.as_ref().err().cloned());
            let enabled = app.session.enabled(c::GENERATE_RUN) && !draft.prompt.trim().is_empty() && plan_error.is_none();
            let label = match draft.mode {
                ComposeMode::Single => "Generate",
                ComposeMode::Batch => "Generate batch",
                ComposeMode::Grid => "Generate grid",
            };
            let response = ui.add_enabled_ui(enabled, |ui| widgets::button_full(ui, Some(Icon::Create), label, Variant::Primary, 140.0)).inner;
            let why = app.session.disabled_reason(c::GENERATE_RUN).map(|why| why.to_string()).or(plan_error);
            let response = match why {
                Some(why) => response.on_disabled_hover_text(why),
                None => response.on_hover_text("Ctrl+Enter"),
            };
            if response.clicked() {
                app.run(c::GENERATE_RUN, json!({}));
            }
            cost_fits = cost_line(app, ui, t);
        });
    });
    if !cost_fits {
        // A narrow window: the price goes on a row of its own under the buttons.
        let row = vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
            cost_line(app, ui, t);
        });
    }
}

fn claude_buttons(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let settings = app.session.settings().claude.clone();
    if !settings.enabled {
        return;
    }
    let busy = |app: &App, task| app.session.busy(&TaskKind::Claude(task));
    if settings.is_enabled(ClaudeTask::Ideas) {
        let help = if busy(app, ClaudeTask::Ideas) {
            "Claude is writing prompts…"
        } else {
            "Claude turns a few words (in any language) into ready prompts"
        };
        if widgets::chip(ui, "Ideas", app.create.ideas_open).on_hover_text(help).clicked() {
            app.create.ideas_open = !app.create.ideas_open;
        }
    }
    if settings.is_enabled(ClaudeTask::Enhance) {
        let response = ui
            .add_enabled_ui(!busy(app, ClaudeTask::Enhance), |ui| widgets::chip(ui, "Improve", false))
            .inner
            .on_hover_text("Claude rewrites your prompt: choose how");
        egui::Popup::menu(&response).show(|ui| {
            ui.set_min_width(240.0);
            widgets::hud(ui, "How should Claude change it?");
            for preset in ["More detail", "Shorter", "More cinematic", "As a watercolor", "Photorealistic", "For the chosen model"] {
                if ui.button(preset).clicked() {
                    app.create.instruction = preset.to_owned();
                    app.run(c::CLAUDE_ENHANCE, json!({"instruction": preset}));
                    ui.close();
                }
            }
            ui.separator();
            ui.horizontal(|ui| {
                widgets::text_field(ui, &mut app.create.instruction, "Your own instruction", 170.0);
                if widgets::button(ui, "Go", Variant::Secondary).clicked() {
                    app.run(c::CLAUDE_ENHANCE, json!({"instruction": app.create.instruction}));
                    ui.close();
                }
            });
        });
    }
    if settings.is_enabled(ClaudeTask::Translate) {
        let response = ui
            .add_enabled_ui(!busy(app, ClaudeTask::Translate), |ui| widgets::chip(ui, "Translate", false))
            .inner
            .on_hover_text("Claude translates the prompt into English (image models understand English best)");
        if response.clicked() {
            app.run(c::CLAUDE_TRANSLATE, json!({}));
        }
    }
    // Claude's latest rewrite or translation, offered once.
    let suggestion = app
        .session
        .claude()
        .rewrite
        .as_ref()
        .map(|rewrite| ("rewrite", rewrite.prompt.clone(), rewrite.changes.clone()))
        .or_else(|| app.session.claude().translation.clone().map(|text| ("translation", text, "Translated".to_owned())));
    if let Some((what, text, note)) = suggestion
        && text != app.session.draft().prompt
    {
        let response = widgets::button(ui, "Use Claude's version", Variant::Accent).on_hover_text(format!("{note}\n\n{text}"));
        if response.clicked() {
            app.run(c::CLAUDE_APPLY, json!({"what": what}));
        }
    }
    for task in [ClaudeTask::Enhance, ClaudeTask::Translate, ClaudeTask::Ideas] {
        if busy(app, task) {
            widgets::progress(ui, None, 40.0);
            break;
        }
        if let Some(error) = app.session.claude().error(task) {
            icons::show(ui, Icon::Warning, 16.0, t.status.bad.fg).on_hover_text(error.to_owned());
        }
    }
}

fn ideas_panel(app: &mut App, ui: &mut Ui, t: &Tokens) {
    ui.horizontal(|ui| {
        let response =
            widgets::text_field(ui, &mut app.create.idea, "Your idea, in any language (\"Fuchs im Schnee, Aquarell\")", ui.available_width() - 110.0);
        let go = response.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        let busy = app.session.busy(&TaskKind::Claude(ClaudeTask::Ideas));
        if (ui
            .add_enabled_ui(!busy && !app.create.idea.trim().is_empty(), |ui| widgets::button(ui, "Write prompts", Variant::Accent))
            .inner
            .clicked()
            || go)
            && !busy
        {
            let idea = app.create.idea.clone();
            app.run(c::CLAUDE_IDEAS, json!({"idea": idea}));
        }
    });
    let ideas = app.session.claude().ideas.clone();
    if !ideas.is_empty() {
        egui::ScrollArea::vertical().id_salt("ideas").max_height(180.0).show(ui, |ui| {
            for (index, idea) in ideas.iter().enumerate() {
                ui.horizontal(|ui| {
                    let use_it = widgets::button(ui, "Use", Variant::Secondary);
                    if widgets::named(use_it, &format!("Use idea {}: {}", index + 1, idea.title)).clicked() {
                        app.run(c::CLAUDE_APPLY, json!({"what": "idea", "index": index}));
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&idea.title).family(theme::semibold()).size(t.font.label));
                        ui.label(RichText::new(&idea.prompt).size(t.font.label).color(t.text.muted));
                        if !idea.notes.is_empty() {
                            widgets::faint(ui, &idea.notes);
                        }
                    });
                });
                ui.add_space(4.0);
            }
        });
    }
    ui.separator();
}

fn snippets_panel(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let workspace = app.session.workspace().clone();
    egui::ScrollArea::vertical().id_salt("snippets").max_height(160.0).show(ui, |ui| {
        for category in workspace.snippet_categories() {
            ui.horizontal_wrapped(|ui| {
                widgets::hud(ui, &category);
                for snippet in workspace.snippets.iter().filter(|snippet| snippet.category == category) {
                    let response = widgets::chip(ui, &snippet.name, false).on_hover_text(&snippet.text);
                    if response.clicked() {
                        app.run(c::DRAFT_INSERT_SNIPPET, json!({"id": snippet.id}));
                    }
                    response.context_menu(|ui| {
                        if ui.button("Delete snippet").clicked() {
                            app.run(c::SNIPPET_DELETE, json!({"id": snippet.id}));
                            ui.close();
                        }
                    });
                }
            });
        }
        ui.horizontal_wrapped(|ui| {
            widgets::hud(ui, "Wildcards");
            for list in &workspace.wildcards {
                let response = widgets::chip(ui, &format!("__{}__", list.name), false).on_hover_text(list.values.join(", "));
                if response.clicked() {
                    let prompt = format!("{} __{}__", app.session.draft().prompt.trim_end(), list.name);
                    app.run(c::DRAFT_SET, json!({"prompt": prompt.trim_start()}));
                }
            }
        });
    });
    ui.horizontal(|ui| {
        widgets::faint(ui, "Click to insert. Manage snippets and lists in Tools.");
        let _ = t;
    });
    ui.separator();
}

/// "≈ 6 credits · 4 images", from `generate.estimate`, cached per form revision. Returns false
/// (and draws nothing) when the row has no room for the whole line: the caller then gives it a
/// row of its own, because the price must always be readable.
fn cost_line(app: &mut App, ui: &mut Ui, t: &Tokens) -> bool {
    // The price depends on the form, the catalog, and the settings (a key added or removed).
    let key = (app.session.revision(), app.session.catalog().fetched_at, app.session.settings_revision());
    if app.create.estimate.as_ref().is_none_or(|(computed, _)| *computed != key) {
        let line = match app.session.execute(c::GENERATE_ESTIMATE, &json!({})) {
            Ok(plan) => {
                let estimate: superimage_core::Estimate = serde_json::from_value(plan["estimate"].clone()).unwrap_or_default();
                let images = plan["images"].as_u64().unwrap_or(0);
                let jobs = plan["jobCount"].as_u64().unwrap_or(0);
                let noun = if app.session.draft_model().is_some_and(|model| model.kind() == ModelKind::Video) { "video" } else { "image" };
                let mut line = format!("{} · {images} {noun}{}", estimate.describe(), if images == 1 { "" } else { "s" });
                if jobs > 1 {
                    line.push_str(&format!(" · {jobs} jobs"));
                }
                let warnings: Vec<String> =
                    plan["warnings"].as_array().map(|list| list.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
                Ok((line, warnings))
            }
            Err(error) => Err(error.to_string()),
        };
        app.create.estimate = Some((key, line));
    }
    let mut hover = "Price from the model's list. Supermachine charges when the job is accepted.".to_owned();
    let (text, font, ink) = match app.create.estimate.as_ref().map(|(_, line)| line.clone()) {
        Some(Ok((line, warnings))) => {
            for warning in warnings {
                hover.push_str("\n\n");
                hover.push_str(&warning);
            }
            (line, egui::FontId::new(t.font.mono, egui::FontFamily::Monospace), t.text.muted)
        }
        Some(Err(error)) => (error, egui::FontId::new(t.font.caption, egui::FontFamily::Proportional), t.status.warn.fg),
        None => return true,
    };
    let width = ui.painter().layout_no_wrap(text.clone(), font.clone(), ink).size().x;
    if width > ui.available_width() {
        return false;
    }
    if let Some(response) = widgets::fitted(ui, &text, font, ink) {
        response.on_hover_text(hover);
    }
    true
}

// --- Model picker --------------------------------------------------------------------------------

fn model_picker(app: &mut App, ctx: &egui::Context, t: &Tokens) {
    let mut open = true;
    let favorites = app.session.settings().favorite_models.clone();
    let current = app.session.draft().model_id.clone();
    let models = app.session.catalog().models.clone();
    let mut chosen = None;
    egui::Window::new("Choose a model")
        .id(egui::Id::unique("model-picker"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size(vec2(560.0, 600.0))
        .anchor(egui::Align2::CENTER_CENTER, vec2(0.0, 0.0))
        .show(ctx, |ui| {
            let field = widgets::text_field(ui, &mut app.create.model_query, "Search models", f32::INFINITY);
            if !field.has_focus() && app.create.model_query.is_empty() && !ui.memory(|memory| memory.has_focus(field.id)) {
                field.request_focus();
            }
            let query = app.create.model_query.to_lowercase();
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
                for (kind, title) in
                    [(ModelKind::Classic, "Classic · credits"), (ModelKind::GemImage, "Premium · gems"), (ModelKind::Video, "Video · gems")]
                {
                    let mut list: Vec<&Model> = models
                        .iter()
                        .filter(|model| model.kind() == kind)
                        .filter(|model| {
                            query.is_empty()
                                || model.title.to_lowercase().contains(&query)
                                || model.categories.iter().any(|category| category.name.to_lowercase().contains(&query))
                        })
                        .collect();
                    if list.is_empty() {
                        continue;
                    }
                    list.sort_by_key(|model| (!favorites.contains(&model.id.0), model.title.to_lowercase()));
                    widgets::section(ui, title, None);
                    for model in list {
                        let star = if favorites.contains(&model.id.0) { "★ " } else { "" };
                        let price = model
                            .price_range()
                            .map(|(low, high)| {
                                if (low - high).abs() < 1e-9 {
                                    superimage_core::cost::amount(low)
                                } else {
                                    format!("{}-{}", superimage_core::cost::amount(low), superimage_core::cost::amount(high))
                                }
                            })
                            .unwrap_or_default();
                        let selected = current.as_ref() == Some(&model.id);
                        let price = if app.session.catalog().is_unavailable(model) { "unavailable".to_owned() } else { price };
                        let response = widgets::list_row(ui, None, &format!("{star}{}", model.title), &price, selected);
                        if response.clicked() {
                            chosen = Some(model.id.clone());
                        }
                    }
                }
                if models.is_empty() {
                    widgets::muted(ui, "The model list is not loaded. Check your API key in Settings.");
                }
            });
        });
    let _ = t;
    if let Some(id) = chosen {
        app.run(c::DRAFT_SET_MODEL, json!({"model": id}));
        open = false;
    }
    if !open || ctx.input(|input| input.key_pressed(egui::Key::Escape)) {
        app.create.model_picker = false;
        app.create.model_query.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::aspect_label;

    #[test]
    fn real_supermachine_sizes_fall_into_the_common_shapes() {
        for (width, height, shape) in [
            (1024, 1024, "1:1"),
            (1344, 768, "16:9"),
            (1280, 720, "16:9"),
            (768, 1024, "3:4"),
            (884, 1184, "3:4"),
            (288, 512, "9:16"),
            (1536, 1152, "4:3"),
        ] {
            assert_eq!(aspect_label(width, height), shape, "{width}x{height}");
        }
        // An odd size keeps its own label instead of being forced into a wrong shape.
        assert_eq!(aspect_label(1000, 300), "1000:300");
    }
}
