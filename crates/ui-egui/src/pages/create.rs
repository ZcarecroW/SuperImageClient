//! The Create page: settings on the left, the results feed in the middle with a floating prompt
//! box, the inspector on the right.

use egui::{Align, Color32, CornerRadius, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, Ui, pos2, vec2};
use serde_json::{Map, Value, json};
use superimage_core::draft::ImageRef;
use superimage_core::grid::AxisKind;
use superimage_core::remote::{FieldKind, Model, ModelKind, SchemaField, number};
use superimage_core::request::{CONTROLNET_TYPES, SAMPLERS};
use superimage_core::wildcards::WildcardMode;
use superimage_core::{ClaudeTask, ComposeMode, Draft, JobState, LibraryImage, LibraryQuery};
use superimage_engine::TaskKind;
use superimage_engine::commands as c;

use crate::app::{App, Dialog};
use crate::icons::{self, Icon};
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// Images shown in the feed.
const FEED_LIMIT: u32 = 120;
/// Gap between feed tiles.
const FEED_GAP: f32 = 6.0;
/// Room the floating prompt box keeps below the feed until its height is known.
const PROMPT_ROOM: f32 = 170.0;
/// Side of the model's picture on its card.
const MODEL_THUMB: f32 = 48.0;
/// How strongly the brand colours tint the picture of a model that has none, over the well:
/// in the dark theme, and in the light one (where the well is white).
const PLACEHOLDER_TINT_DARK: f32 = 0.55;
const PLACEHOLDER_TINT_LIGHT: f32 = 0.88;
/// Gradient samples between two brand stops of that placeholder.
const PLACEHOLDER_STEPS: usize = 4;
/// Generate is at least this wide where the footer has room.
const GENERATE_WIDTH: f32 = 140.0;
/// Width of the bar while Claude is at work on the prompt.
const BUSY_BAR: f32 = 40.0;
/// The chip that holds the helpers that do not fit, and the least widths of its menu, of the
/// Improve menu and of its instruction field.
const MORE: &str = "More";
/// The most of the work area's height the prompt field takes before it scrolls, and the least it
/// may always have.
const PROMPT_SHARE: f32 = 0.4;
const PROMPT_LEAST: f32 = 80.0;
const MORE_MENU_WIDTH: f32 = 160.0;
const IMPROVE_MENU_WIDTH: f32 = 240.0;
const INSTRUCTION_WIDTH: f32 = 170.0;
/// The button that puts Claude's rewrite or translation into the prompt.
const SUGGESTION: &str = "Use Claude's version";

/// Form revision, catalog time, settings revision.
type EstimateKey = (u64, i64, u64);

/// The price of the form: its line from longest to shortest (all of it; without the job count;
/// the price alone), and the plan's warnings (shown on hover).
#[derive(Clone, Debug)]
struct PriceLine {
    variants: Vec<String>,
    warnings: Vec<String>,
}

#[derive(Default)]
pub struct CreatePage {
    pub model_picker: bool,
    /// The open model picker has put the keyboard into its search field.
    model_picker_focused: bool,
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
    /// The form's price, or why there is no plan, and what it was computed from.
    estimate: Option<(EstimateKey, Result<PriceLine, String>)>,
    feed: Option<(u64, Vec<LibraryImage>)>,
    /// Height of the floating prompt box when last drawn (0: not yet): the feed scrolls its last
    /// row clear of it.
    prompt_height: f32,
    /// Where the settings were drawn last, see [`CreatePage::has_keyboard`].
    settings_rect: Option<Rect>,
    /// The prompt box as drawn last: a picture dropped on it becomes the reference.
    prompt_rect: Option<Rect>,
}

impl CreatePage {
    /// Whether a picture dragged to `pos` is over the prompt box.
    pub fn takes_drop_at(&self, pos: egui::Pos2) -> bool {
        self.prompt_rect.is_some_and(|rect| rect.contains(pos))
    }

    /// Whether what is typed goes into the form: its prompts or one of its settings (not the chat,
    /// a note on a picture, or an idea for Claude).
    pub fn has_keyboard(&self, ctx: &egui::Context) -> bool {
        let Some(focused) = ctx.memory(|memory| memory.focused()) else { return false };
        [egui::Id::unique("prompt"), egui::Id::unique("negative")].contains(&focused)
            || self.settings_rect.is_some_and(|rect| ctx.read_response(focused).is_some_and(|field| rect.contains(field.rect.center())))
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let settings_panel = egui::Panel::left("create-settings")
        .default_size(t.size.sidebar)
        .size_range(260.0..=460.0)
        .resizable(true)
        .frame(Frame::NONE.fill(t.surface.panel).inner_margin(Margin::same(t.space.pad_panel as i8)))
        .show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| settings(app, ui, &t));
        });
    app.create.settings_rect = Some(settings_panel.response.rect);
    let floating = crate::gallery::details::dock(app, ui, crate::gallery::Source::Local, "create-inspector", 0.0);
    let central = egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
        let mut area = ui.max_rect();
        if floating {
            // The results and the prompt stay left of the floating details panel.
            area.max.x -= crate::gallery::details::float_width(&t, area);
        }
        feed(app, ui, &t, area);
        prompt_box(app, ui, &t, area);
    });
    if floating {
        crate::gallery::details::float(app, ui.ctx(), central.response.rect, crate::gallery::Source::Local, "create-inspector-float");
    }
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
                let (rect, _) = ui.allocate_exact_size(vec2(MODEL_THUMB, MODEL_THUMB), Sense::hover());
                let radius = CornerRadius::same(t.radius.surface);
                let texture = model.as_ref().and_then(|model| model.featured_image.as_deref()).and_then(|url| app.images.web(url));
                match (&model, texture) {
                    (_, Some(texture)) => {
                        let uv = crate::fx::tiles::cover_uv(texture.resolution_vec2(), rect.size());
                        ui.painter().add(crate::fx::tiles::rounded_image(rect, radius, texture.id(), uv, Color32::WHITE));
                    }
                    (Some(model), None) => model_placeholder(ui, t, rect, radius, model),
                    (None, None) => {
                        ui.painter().rect(rect, radius, t.state.wash, Stroke::new(1.0, t.line.control_edge), egui::StrokeKind::Inside);
                        icons::paint(ui, rect, Icon::Models, t.size.icon_md, t.text.faint);
                    }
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

/// The picture of a model that has none: a soft wash of the brand colours with the model's
/// initials, so the card never shows an empty box.
fn model_placeholder(ui: &Ui, t: &Tokens, rect: Rect, radius: CornerRadius, model: &Model) {
    use crate::fx::foundations::mix_oklab;
    use crate::fx::gradients::{LinearGradient, linear_gradient_mesh};
    let tint = if t.fx.dark { PLACEHOLDER_TINT_DARK } else { PLACEHOLDER_TINT_LIGHT };
    let stops: Vec<(f32, Color32)> = t.fx.brand_stops().iter().map(|(at, color)| (*at, mix_oklab(t.surface.sunken, *color, tint))).collect();
    let gradient = LinearGradient::new(t.fx.brand_angle, &stops);
    ui.painter().add(linear_gradient_mesh(ui.ctx(), rect, radius, &gradient, PLACEHOLDER_STEPS));
    ui.painter().rect_stroke(rect, radius, Stroke::new(1.0, t.line.divider), egui::StrokeKind::Inside);
    let font = egui::FontId::new(t.font.title, theme::semibold());
    ui.painter().text(rect.center(), egui::Align2::CENTER_CENTER, initials(&model.title), font, t.fx.ink_on_color);
}

/// "MG" for "Mock General", "Fl" for "Flux": the first letters of the first two words (without
/// the "Supermachine" every title starts with), or the first two of a single word.
pub fn initials(title: &str) -> String {
    let title = title.strip_prefix("Supermachine ").unwrap_or(title);
    let words: Vec<&str> = title.split(|c: char| !c.is_alphanumeric()).filter(|word| !word.is_empty()).collect();
    match words.as_slice() {
        [] => "?".to_owned(),
        [word] => word.chars().take(2).collect(),
        [first, second, ..] => first.chars().take(1).chain(second.chars().take(1)).flat_map(char::to_uppercase).collect(),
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
    split_hint(app, ui, t, draft, model);
    seed_row(app, ui, t, draft);
    // LoRA style and character, when the model supports them.
    if model.capabilities.lora {
        style_row(app, ui, draft, model);
    }
    if model.capabilities.character {
        character_row(app, ui, draft, model);
    }
    ui.add_space(t.space.item);
    let header = egui::CollapsingHeader::new(RichText::new("Advanced").family(theme::semibold()).size(t.font.label).color(t.text.muted))
        .id_salt("advanced")
        .default_open(app.create.advanced_open);
    let response = header.show(ui, |ui| advanced(app, ui, t, draft, model));
    app.create.advanced_open = response.fully_open();
}

/// The hint under the image count when `model` makes fewer images per request than asked for:
/// the planner sends such a request as several jobs (`Catalog::max_images`, from the measured
/// and the learned per-model limits). `None` when one job makes them all.
pub fn split_hint_text(model_title: &str, max: u32, count: u32, mode: ComposeMode) -> Option<String> {
    if max == 0 || count <= max {
        return None;
    }
    let name = model_title.strip_prefix("Supermachine ").unwrap_or(model_title);
    let jobs = count.div_ceil(max);
    let at_once = if max == 1 { "one image at a time".to_owned() } else { format!("at most {max} at once") };
    Some(match mode {
        ComposeMode::Single => format!("{name} makes {at_once}: {count} images run as {jobs} jobs"),
        ComposeMode::Batch | ComposeMode::Grid => format!("{name} makes {at_once}: each request of {count} images runs as {jobs} jobs"),
    })
}

/// One quiet tinted line with an "i" under the image count; see [`split_hint_text`].
fn split_hint(app: &App, ui: &mut Ui, t: &Tokens, draft: &Draft, model: &Model) {
    let max = app.session.catalog().max_images(model);
    let Some(text) = split_hint_text(&model.title, max, draft.images_per_job(Some(model)), draft.mode) else { return };
    ui.add_space(t.space.tight);
    Frame::new()
        .fill(t.accent.soft)
        .corner_radius(CornerRadius::same(t.radius.control))
        .inner_margin(Margin::symmetric(t.space.pad_control as i8, t.space.inline as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = t.space.inline;
                widgets::info(
                    ui,
                    "Supermachine refuses more images per request for this model, so the app sends the rest as extra jobs. The price stays the same, and every job shows in the Queue.",
                );
                ui.add(egui::Label::new(RichText::new(text).size(t.font.caption).color(t.text.normal)).wrap());
            });
        });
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

/// Loads a model's styles or characters the first time they are on show. When that failed, the
/// row offers to try again: asking again by itself would go on without end.
fn load_once(app: &mut App, ui: &mut Ui, kind: &TaskKind, command: &str, model: &Model, noun: &str) {
    if !app.session.has_key() {
        widgets::faint(ui, format!("Add an API key to see its {noun}."));
        return;
    }
    if !app.session.busy(kind) {
        if let Some(error) = app.session.last_failure(kind).map(str::to_owned) {
            let again = widgets::named(widgets::button(ui, "Load again", Variant::Ghost), &format!("Load the {noun} again"));
            if again.on_hover_text(format!("The {noun} could not be loaded. {error}")).clicked() {
                app.run(command, json!({"model": model.id}));
            }
            return;
        }
        app.run(command, json!({"model": model.id}));
    }
    widgets::faint(ui, format!("Loading {noun}…"));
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
            load_once(app, ui, &TaskKind::Loras(model.id.clone()), c::MODELS_LORAS, model, "styles");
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
                load_once(app, ui, &TaskKind::Characters(model.id.clone()), c::MODELS_CHARACTERS, model, "characters");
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
                    app.run(c::DRAFT_SET, json!({"guidance": widgets::exact(value)}));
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
    super::library::cloud_folder_row(app, ui, draft.folder_id.as_ref());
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
                    app.run(c::DRAFT_SET_IMAGE, json!({"slot": "img2img", "image": input.image, "strength": widgets::exact(value)}));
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
                let [w, h] = texture.resolution().map(|v| v as f32);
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
                .on_hover_text("Recent pictures, the library, your cloud gallery or a file. Or drop an image on the window, or paste one (Ctrl+V).")
                .clicked()
            {
                // The one image picker (gallery::picker) sets the slot.
                let target = crate::gallery::picker::Target::Draft { slot: slot.to_owned(), append: false };
                crate::gallery::picker::open(app, target, &format!("the {}", label.to_lowercase()));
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
                        let multiple = field.takes_several();
                        let choose =
                            widgets::icon_text_button(ui, Icon::Folder, if images.is_empty() { "Choose…" } else { "Add…" }, Variant::Secondary);
                        let verb = if images.is_empty() { "Choose" } else { "Add to" };
                        if widgets::named(choose, &format!("{verb} {}…", field.label()))
                            .on_hover_text("Recent pictures, the library, your cloud gallery or a file.")
                            .clicked()
                        {
                            let target = crate::gallery::picker::Target::Draft { slot: field.name.clone(), append: multiple };
                            crate::gallery::picker::open(app, target, field.label());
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
                    let mut slid = number(&value).unwrap_or(low) as f32;
                    let step = slider_step(field.step, low, high) as f32;
                    let response = widgets::slider(ui, &mut slid, low as f32..=high as f32, step, 130.0, field.label());
                    gesture(app, &response, "Change setting");
                    if response.changed() {
                        set(app, json_number(widgets::exact(slid)));
                    }
                    widgets::mono(ui, widgets::exact(slid).to_string());
                } else {
                    let name = format!("{} (empty: automatic)", field.label());
                    if let Some(typed) = widgets::number_field(ui, &field.name, number(&value), "automatic", &name, 120.0) {
                        set(app, typed.map_or(Value::Null, json_number));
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

/// The step of a schema's slider: its own, else whole numbers, or hundredths of a range that has
/// no whole numbers to offer (0 to 1).
fn slider_step(step: Option<f64>, low: f64, high: f64) -> f64 {
    step.filter(|step| *step > 0.0)
        .unwrap_or_else(|| if low.fract() == 0.0 && high.fract() == 0.0 && high - low >= 2.0 { 1.0 } else { (high - low) / 100.0 })
}

/// A number for the API: whole numbers without a decimal point, as the schemas write them.
fn json_number(number: f64) -> Value {
    if number.fract() == 0.0 && number.abs() < 1e15 { Value::from(number as i64) } else { Value::from(number) }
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
    widgets::faint(ui, format!("{} in the grid.", crate::widgets::count(draft.grid.cell_count(), "picture", "pictures")));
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
        ui.push_id(preset.id, |ui| {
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
    // The prompt box floats over the feed's bottom: the feed scrolls under it, and its last row
    // can scroll clear of it (the box's height, its gap to the bottom and one above it).
    let room = if app.create.prompt_height > 0.0 { app.create.prompt_height + 2.0 * t.space.pad_panel } else { PROMPT_ROOM };
    let top = inner.min.y + t.space.pad_panel;
    if images.is_empty() && running.is_empty() {
        let above = Rect::from_min_max(pos2(inner.min.x, top), pos2(inner.max.x, inner.max.y - room));
        let mut feed_ui = ui.new_child(egui::UiBuilder::new().max_rect(above));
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
    let mut feed_ui = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_max(pos2(inner.min.x, top), inner.max)));
    let side = app.ui.thumb_size.clamp(crate::gallery::tile::THUMB_MIN, crate::gallery::tile::THUMB_MAX);
    egui::ScrollArea::vertical().id_salt("feed").auto_shrink([false, false]).show(&mut feed_ui, |ui| {
        let columns = ((ui.available_width() + FEED_GAP) / (side + FEED_GAP)).floor().max(1.0) as usize;
        let side = (ui.available_width() - FEED_GAP * (columns as f32 - 1.0)) / columns as f32;
        let order: Vec<crate::gallery::Key> = images.iter().map(|image| crate::gallery::Key::Local(image.id)).collect();
        let grid = crate::gallery::tile::Grid::new(app, crate::gallery::Source::Local, order, columns);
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
                            let item = crate::gallery::Item::Local(image.clone());
                            crate::gallery::tile::tile(app, ui, &item, side, &grid);
                        }
                    }
                }
            });
            ui.add_space(FEED_GAP);
        }
        crate::gallery::tile::keyboard(app, ui, &grid);
        ui.add_space(room);
    });
}

enum Tile {
    Pending(String, bool),
    Done(Box<LibraryImage>),
}

/// A picture still being made: a rounded placeholder with a soft shimmer (still while waiting
/// for its turn), at the size the picture will have.
fn pending_tile(ui: &mut Ui, t: &Tokens, side: f32, label: &str, waiting: bool) {
    use crate::fx::tiles::{SkeletonStyle, paint_skeleton, skeleton_phase};
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let radius = CornerRadius::same(t.radius.surface);
    ui.painter().rect_filled(rect, radius, t.surface.sunken);
    let (style, phase) = if waiting { (SkeletonStyle::Pulse, 0.0) } else { (SkeletonStyle::Shimmer, skeleton_phase(ui, &t.fx)) };
    paint_skeleton(ui.painter(), rect, radius, style, phase, &t.fx);
    ui.painter().rect_stroke(rect, radius, Stroke::new(1.0, t.line.divider), egui::StrokeKind::Inside);
    let text = if waiting { "Waiting for its turn" } else { "Generating…" };
    icons::paint(
        ui,
        Rect::from_center_size(rect.center() - vec2(0.0, 10.0), vec2(24.0, 24.0)),
        Icon::Create,
        22.0,
        if waiting { t.text.faint } else { t.accent.solid },
    );
    ui.painter().text(
        rect.center() + vec2(0.0, 16.0),
        egui::Align2::CENTER_CENTER,
        text,
        egui::FontId::new(t.font.caption, theme::medium()),
        t.text.muted,
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, format!("{text} {label}")));
}

// --- Prompt box ----------------------------------------------------------------------------------

fn prompt_box(app: &mut App, ui: &mut Ui, t: &Tokens, area: Rect) {
    let width = (area.width() - 2.0 * t.space.pad_panel).min(860.0);
    // A floating surface: raised fill, a stronger hairline, layered soft shadows (painted below
    // the frame once its size is known).
    let frame = Frame::new()
        .fill(t.surface.raised)
        .stroke(Stroke::new(1.0, t.line.control_edge))
        .corner_radius(CornerRadius::same(t.radius.prompt))
        .inner_margin(Margin::symmetric(12, 10));
    egui::Area::new(egui::Id::unique("prompt-box"))
        .order(egui::Order::Middle)
        .fixed_pos(pos2(area.center().x - width / 2.0, area.bottom()))
        .pivot(egui::Align2::LEFT_BOTTOM)
        .constrain(false)
        .show(ui.ctx(), |ui| {
            ui.set_width(width);
            let shadows = ui.painter().add(egui::Shape::Noop);
            // A picture from the grid is over it: letting go makes it the reference.
            let dragged_here =
                app.gallery.drag.carries() && ui.input(|input| input.pointer.latest_pos()).is_some_and(|pos| app.create.takes_drop_at(pos));
            let frame = if dragged_here { frame.stroke(Stroke::new(2.0, t.accent.solid)) } else { frame };
            let shown = frame.show(ui, |ui| {
                ui.set_width(width - 24.0);
                // A long prompt scrolls in its box, or the box would grow out of the window.
                prompt_contents(app, ui, t, (area.height() * PROMPT_SHARE).max(PROMPT_LEAST));
            });
            app.create.prompt_rect = Some(shown.response.rect);
            let height = shown.response.rect.height();
            if (height - app.create.prompt_height).abs() > 0.5 {
                // The feed below planned its room with the old height.
                app.create.prompt_height = height;
                ui.ctx().request_repaint();
            }
            let radius = CornerRadius::same(t.radius.prompt);
            let layers: Vec<egui::Shape> = t.fx.elevation.dialog.iter().map(|layer| layer.as_shape(shown.response.rect, radius).into()).collect();
            ui.painter().set(shadows, egui::Shape::Vec(layers));
            ui.add_space(t.space.pad_panel);
        });
}

/// `tallest`: how high the prompt field may grow.
fn prompt_contents(app: &mut App, ui: &mut Ui, t: &Tokens, tallest: f32) {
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
    let response = egui::ScrollArea::vertical()
        .id_salt("prompt-scroll")
        .max_height(tallest)
        .show(ui, |ui| widgets::text_area(ui, &mut prompt, "Describe the picture… (Ctrl+Enter generates)", 2, egui::Id::unique("prompt")))
        .inner;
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
        // Older forms of premium models keep it with the model's own fields.
        let premium = model.as_ref().is_some_and(|model| model.kind() != ModelKind::Classic);
        let older = draft.gem_values.get("negativePrompt").and_then(Value::as_str).filter(|_| premium && draft.negative_prompt.is_empty());
        let mut negative = older.map_or_else(|| draft.negative_prompt.clone(), str::to_owned);
        let response = egui::ScrollArea::vertical()
            .id_salt("negative-scroll")
            .max_height(tallest / 2.0)
            .show(ui, |ui| {
                widgets::text_area(
                    ui,
                    &mut negative,
                    "Negative prompt: what to avoid (blurry, text, extra fingers…)",
                    1,
                    egui::Id::unique("negative"),
                )
            })
            .inner;
        if response.gained_focus() {
            app.session.begin_gesture("Edit negative prompt");
        }
        if response.changed() {
            let fields = if premium {
                json!({"negativePrompt": negative, "gemValues": {"negativePrompt": negative}})
            } else {
                json!({"negativePrompt": negative})
            };
            app.run(c::DRAFT_SET, fields);
        }
        if response.lost_focus() {
            app.session.commit_gesture();
        }
    }
    ui.add_space(t.space.item);
    footer(app, ui, t, &draft, classic);
}

/// A helper under the prompt, in the order they are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Helper {
    Avoid,
    Snippets,
    Ideas,
    Improve,
    Translate,
}

impl Helper {
    fn label(self) -> &'static str {
        match self {
            Helper::Avoid => "Avoid",
            Helper::Snippets => "Snippets",
            Helper::Ideas => "Ideas",
            Helper::Improve => "Improve",
            Helper::Translate => "Translate",
        }
    }

    /// Why one would use it; `busy`: Claude is at work on it.
    fn help(self, busy: bool) -> &'static str {
        match self {
            Helper::Avoid => "Negative prompt: what should not be in the picture",
            Helper::Snippets => "Ready-made prompt pieces and wildcard lists",
            Helper::Ideas if busy => "Claude is writing prompts…",
            Helper::Ideas => "Claude turns a few words (in any language) into ready prompts",
            Helper::Improve => "Claude rewrites your prompt: choose how",
            Helper::Translate => "Claude translates the prompt into English (image models understand English best)",
        }
    }

    /// The Claude task behind it, for Claude's helpers.
    fn task(self) -> Option<ClaudeTask> {
        match self {
            Helper::Avoid | Helper::Snippets => None,
            Helper::Ideas => Some(ClaudeTask::Ideas),
            Helper::Improve => Some(ClaudeTask::Enhance),
            Helper::Translate => Some(ClaudeTask::Translate),
        }
    }
}

/// The helpers offered now: Avoid for models with a negative prompt, Claude's when switched on.
fn helpers(app: &App, classic: bool) -> Vec<Helper> {
    let claude = &app.session.settings().claude;
    [Helper::Avoid, Helper::Snippets, Helper::Ideas, Helper::Improve, Helper::Translate]
        .into_iter()
        .filter(|helper| match helper.task() {
            None => *helper != Helper::Avoid || classic,
            Some(task) => claude.enabled && claude.is_enabled(task),
        })
        .collect()
}

/// What Claude is doing or what went wrong, shown after the helpers.
enum Status {
    Busy,
    Failed(String),
}

impl Status {
    fn width(&self, t: &Tokens) -> f32 {
        match self {
            Status::Busy => BUSY_BAR,
            Status::Failed(_) => t.size.icon_md,
        }
    }
}

fn statuses(app: &App) -> Vec<Status> {
    let mut statuses = Vec::new();
    if !app.session.settings().claude.enabled {
        return statuses;
    }
    for task in [ClaudeTask::Enhance, ClaudeTask::Translate, ClaudeTask::Ideas] {
        if app.session.busy(&TaskKind::Claude(task)) {
            statuses.push(Status::Busy);
            break;
        }
        if let Some(error) = app.session.claude().error(task) {
            statuses.push(Status::Failed(error.to_owned()));
        }
    }
    statuses
}

/// Claude's latest rewrite or translation, offered once while it differs from the prompt:
/// what it is, its text, and what changed.
fn suggestion(app: &App) -> Option<(&'static str, String, String)> {
    if !app.session.settings().claude.enabled {
        return None;
    }
    let claude = app.session.claude();
    let (what, text, note) = claude
        .rewrite
        .as_ref()
        .map(|rewrite| ("rewrite", rewrite.prompt.clone(), rewrite.changes.clone()))
        .or_else(|| claude.translation.clone().map(|text| ("translation", text, "Translated".to_owned())))?;
    (text != app.session.draft().prompt).then_some((what, text, note))
}

/// The label of the Generate button for the form's mode.
fn generate_label(mode: ComposeMode) -> &'static str {
    match mode {
        ComposeMode::Single => "Generate",
        ComposeMode::Batch => "Generate batch",
        ComposeMode::Grid => "Generate grid",
    }
}

/// The width of the first `count` helpers side by side (Claude's a little apart), and of a
/// "More" chip after them when `more` is given.
fn helpers_width(helpers: &[Helper], widths: &[f32], count: usize, more: Option<f32>, spacing: f32, apart: f32) -> f32 {
    let shown = &helpers[..count.min(helpers.len())];
    let mut width: f32 = widths.iter().take(shown.len()).sum::<f32>() + spacing * shown.len().saturating_sub(1) as f32;
    if shown.iter().any(|helper| helper.task().is_none()) && shown.iter().any(|helper| helper.task().is_some()) {
        width += apart;
    }
    if let Some(more) = more {
        width += more + if shown.is_empty() { 0.0 } else { spacing };
    }
    width
}

/// The footer under the prompt: the helpers, Claude's suggestion and status, the price, and
/// Generate. One row when all of it fits; else the helpers get a row (those that do not fit go
/// into a "More" menu) and the price and Generate the next, the price shortened before it would
/// be cut ("4 credits · 4 images · 2 jobs", "4 credits · 4 images", "4 credits"). Nothing wraps,
/// is cut off or overlaps, and the price stays beside Generate down to the narrowest box.
fn footer(app: &mut App, ui: &mut Ui, t: &Tokens, draft: &Draft, classic: bool) {
    let helpers = helpers(app, classic);
    let suggestion = suggestion(app);
    let statuses = statuses(app);
    let price = price(app);
    let spacing = ui.spacing().item_spacing.x;
    let full = ui.available_width();
    let label = generate_label(draft.mode);
    let generate = [widgets::button_width(ui, true, label).max(GENERATE_WIDTH), widgets::button_width(ui, true, label)];
    let widths: Vec<f32> = helpers.iter().map(|helper| widgets::chip_width(ui, helper.label())).collect();
    let suggestion_width = suggestion.as_ref().map_or(0.0, |_| widgets::button_width(ui, false, SUGGESTION) + spacing);
    let status_width: f32 = statuses.iter().map(|status| status.width(t) + spacing).sum();
    let (texts, font) = price_texts(&price, t);
    let price_widths: Vec<f32> = texts.iter().map(|text| ui.painter().layout_no_wrap(text.clone(), font.clone(), t.text.muted).size().x).collect();
    let all = helpers_width(&helpers, &widths, helpers.len(), None, spacing, t.space.inline) + suggestion_width + status_width;
    if all + t.space.section + price_widths[0] + spacing + generate[0] <= full {
        ui.horizontal(|ui| {
            helper_row(app, ui, t, &helpers, helpers.len());
            suggestion_button(app, ui, suggestion.as_ref());
            status_items(ui, t, &statuses);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                generate_button(app, ui, draft, generate[0]);
                price_label(ui, t, &price, 0);
            });
        });
        return;
    }
    // Claude's suggestion gets a row of its own when it would leave no room for "More".
    let more = widgets::menu_chip_width(ui, MORE);
    let own_row = suggestion_width + status_width + more > full;
    if own_row {
        suggestion_button(app, ui, suggestion.as_ref());
        ui.add_space(t.space.inline);
    }
    let room = full - status_width - if own_row { 0.0 } else { suggestion_width };
    let fits = |count: usize, more: Option<f32>| helpers_width(&helpers, &widths, count, more, spacing, t.space.inline) <= room;
    let shown = if fits(helpers.len(), None) { helpers.len() } else { (0..helpers.len()).rev().find(|count| fits(*count, Some(more))).unwrap_or(0) };
    ui.horizontal(|ui| {
        ui.set_min_height(t.size.control_sm);
        helper_row(app, ui, t, &helpers, shown);
        if shown < helpers.len() {
            more_menu(app, ui, &helpers[shown..]);
        }
        if !own_row {
            suggestion_button(app, ui, suggestion.as_ref());
        }
        status_items(ui, t, &statuses);
    });
    ui.add_space(t.space.inline);
    // The longest price that fits beside the widest Generate that leaves room for it.
    let choice =
        (0..texts.len()).flat_map(|text| generate.map(|button| (text, button))).find(|(text, button)| price_widths[*text] + spacing + button <= full);
    let row = vec2(full, t.size.control_md);
    match choice {
        Some((text, button)) => {
            ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| {
                generate_button(app, ui, draft, button);
                price_label(ui, t, &price, text);
            });
        }
        None => {
            // Not even the price alone fits beside the button: it gets a row of its own above it.
            match &price {
                Ok(_) => {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| price_label(ui, t, &price, texts.len() - 1));
                }
                Err(error) => {
                    ui.add(egui::Label::new(RichText::new(error).size(t.font.caption).color(t.status.warn.fg)).wrap());
                }
            }
            ui.allocate_ui_with_layout(row, Layout::right_to_left(Align::Center), |ui| generate_button(app, ui, draft, generate[1]));
        }
    }
}

/// The first `count` helpers as chips; Claude's stand a little apart.
fn helper_row(app: &mut App, ui: &mut Ui, t: &Tokens, helpers: &[Helper], count: usize) {
    let mut before = None;
    for helper in helpers.iter().take(count) {
        if before.is_some_and(|previous: Helper| previous.task().is_none()) && helper.task().is_some() {
            ui.add_space(t.space.inline);
        }
        helper_chip(app, ui, *helper);
        before = Some(*helper);
    }
}

fn claude_busy(app: &App, helper: Helper) -> bool {
    helper.task().is_some_and(|task| app.session.busy(&TaskKind::Claude(task)))
}

/// Switches a panel helper (Avoid, Snippets, Ideas) on or off.
fn toggle_helper(app: &mut App, helper: Helper) {
    let open = match helper {
        Helper::Avoid => &mut app.create.negative_open,
        Helper::Snippets => &mut app.create.snippets_open,
        Helper::Ideas => &mut app.create.ideas_open,
        Helper::Improve | Helper::Translate => return,
    };
    *open = !*open;
}

fn helper_open(app: &App, helper: Helper) -> bool {
    match helper {
        Helper::Avoid => app.create.negative_open,
        Helper::Snippets => app.create.snippets_open,
        Helper::Ideas => app.create.ideas_open,
        Helper::Improve | Helper::Translate => false,
    }
}

fn helper_chip(app: &mut App, ui: &mut Ui, helper: Helper) {
    let busy = claude_busy(app, helper);
    match helper {
        Helper::Avoid | Helper::Snippets | Helper::Ideas => {
            if widgets::chip(ui, helper.label(), helper_open(app, helper)).on_hover_text(helper.help(busy)).clicked() {
                toggle_helper(app, helper);
            }
        }
        Helper::Improve => {
            let response = ui.add_enabled_ui(!busy, |ui| widgets::chip(ui, helper.label(), false)).inner.on_hover_text(helper.help(busy));
            // Clicks inside (the instruction field) keep it open; a choice closes it.
            egui::Popup::menu(&response).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| improve_menu(app, ui));
        }
        Helper::Translate => {
            let response = ui.add_enabled_ui(!busy, |ui| widgets::chip(ui, helper.label(), false)).inner.on_hover_text(helper.help(busy));
            if response.clicked() {
                app.run(c::CLAUDE_TRANSLATE, json!({}));
            }
        }
    }
}

/// "More": the helpers that do not fit the row, as a menu.
fn more_menu(app: &mut App, ui: &mut Ui, hidden: &[Helper]) {
    let id = ui.make_persistent_id("prompt-more");
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    let names: Vec<&str> = hidden.iter().map(|helper| helper.label()).collect();
    let response = widgets::menu_chip(ui, MORE, "More prompt helpers", open).on_hover_text(format!("{} (no room for them here)", names.join(", ")));
    egui::Popup::menu(&response).id(id).close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside).show(|ui| {
        ui.set_min_width(MORE_MENU_WIDTH);
        for helper in hidden {
            let busy = claude_busy(app, *helper);
            match helper {
                Helper::Avoid | Helper::Snippets | Helper::Ideas => {
                    let on = helper_open(app, *helper);
                    if ui.add(egui::Button::selectable(on, helper.label())).on_hover_text(helper.help(busy)).clicked() {
                        toggle_helper(app, *helper);
                        ui.close();
                    }
                }
                Helper::Improve => {
                    ui.add_enabled_ui(!busy, |ui| ui.menu_button(helper.label(), |ui| improve_menu(app, ui)));
                }
                Helper::Translate => {
                    if ui.add_enabled(!busy, egui::Button::new(helper.label())).on_hover_text(helper.help(busy)).clicked() {
                        app.run(c::CLAUDE_TRANSLATE, json!({}));
                        ui.close();
                    }
                }
            }
        }
    });
}

/// How Claude should rewrite the prompt: ready instructions, or one of the user's own.
fn improve_menu(app: &mut App, ui: &mut Ui) {
    ui.set_min_width(IMPROVE_MENU_WIDTH);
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
        widgets::text_field(ui, &mut app.create.instruction, "Your own instruction", INSTRUCTION_WIDTH);
        if widgets::button(ui, "Go", Variant::Secondary).clicked() {
            app.run(c::CLAUDE_ENHANCE, json!({"instruction": app.create.instruction}));
            ui.close();
        }
    });
}

/// "Use Claude's version": Claude's latest rewrite or translation into the prompt.
fn suggestion_button(app: &mut App, ui: &mut Ui, suggestion: Option<&(&'static str, String, String)>) {
    let Some((what, text, note)) = suggestion else { return };
    if widgets::button(ui, SUGGESTION, Variant::Accent).on_hover_text(format!("{note}\n\n{text}")).clicked() {
        app.run(c::CLAUDE_APPLY, json!({"what": what}));
    }
}

fn status_items(ui: &mut Ui, t: &Tokens, statuses: &[Status]) {
    for status in statuses {
        match status {
            Status::Busy => {
                widgets::progress(ui, None, BUSY_BAR);
            }
            Status::Failed(error) => {
                icons::show(ui, Icon::Warning, t.size.icon_md, t.status.bad.fg).on_hover_text(error.clone());
            }
        }
    }
}

/// The one loud button, at least `least` wide. A form the planner refuses (a grid without
/// values …) cannot be generated: the reason is the price line's error, shown in the tooltip.
fn generate_button(app: &mut App, ui: &mut Ui, draft: &Draft, least: f32) {
    let plan_error = app.create.estimate.as_ref().and_then(|(_, line)| line.as_ref().err().cloned());
    let enabled = app.session.enabled(c::GENERATE_RUN) && !draft.prompt.trim().is_empty() && plan_error.is_none();
    let response =
        ui.add_enabled_ui(enabled, |ui| widgets::button_full(ui, Some(Icon::Create), generate_label(draft.mode), Variant::Primary, least)).inner;
    let why = app.session.disabled_reason(c::GENERATE_RUN).map(|why| why.to_string()).or(plan_error);
    let response = match why {
        Some(why) => response.on_disabled_hover_text(why),
        None => response.on_hover_text("Ctrl+Enter"),
    };
    if response.clicked() {
        app.run(c::GENERATE_RUN, json!({}));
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

/// The price of the form from `generate.estimate`, cached per form revision, catalog and
/// settings: its line from longest to shortest, or why there is no plan.
fn price(app: &mut App) -> Result<PriceLine, String> {
    // The price depends on the form, the catalog, and the settings (a key added or removed).
    let key = (app.session.revision(), app.session.catalog().fetched_at, app.session.settings_revision());
    if let Some((computed, line)) = &app.create.estimate
        && *computed == key
    {
        return line.clone();
    }
    let line = match app.session.execute(c::GENERATE_ESTIMATE, &json!({})) {
        Ok(plan) => {
            let estimate: superimage_core::Estimate = serde_json::from_value(plan["estimate"].clone()).unwrap_or_default();
            let images = plan["images"].as_u64().unwrap_or(0);
            let jobs = plan["jobCount"].as_u64().unwrap_or(0);
            let noun = if app.session.draft_model().is_some_and(|model| model.kind() == ModelKind::Video) { "video" } else { "image" };
            let cost = estimate.describe();
            let with_images = format!("{cost} · {images} {noun}{}", if images == 1 { "" } else { "s" });
            let mut variants = Vec::new();
            if jobs > 1 {
                variants.push(format!("{with_images} · {jobs} jobs"));
            }
            variants.push(with_images);
            variants.push(cost);
            let warnings: Vec<String> =
                plan["warnings"].as_array().map(|list| list.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default();
            Ok(PriceLine { variants, warnings })
        }
        Err(error) => Err(error.to_string()),
    };
    app.create.estimate = Some((key, line.clone()));
    line
}

/// The texts the price can be shown as, longest first, and their font.
fn price_texts(price: &Result<PriceLine, String>, t: &Tokens) -> (Vec<String>, egui::FontId) {
    match price {
        Ok(line) => (line.variants.clone(), egui::FontId::new(t.font.mono, egui::FontFamily::Monospace)),
        Err(error) => (vec![error.clone()], egui::FontId::new(t.font.caption, egui::FontFamily::Proportional)),
    }
}

/// The price as its `variant`-th text ("≈ 6 credits · 4 images", shorter ones when room is
/// short). Hovering shows all of it and the plan's warnings; its accessible name is all of it.
fn price_label(ui: &mut Ui, t: &Tokens, price: &Result<PriceLine, String>, variant: usize) {
    let (texts, font) = price_texts(price, t);
    let ink = if price.is_ok() { t.text.muted } else { t.status.warn.fg };
    let Some(text) = texts.get(variant).or(texts.last()) else { return };
    let whole = texts.first().cloned().unwrap_or_default();
    let galley = ui.painter().layout_no_wrap(text.clone(), font, ink);
    let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
    ui.painter().galley(rect.min, galley, ink);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &whole));
    let mut hover = String::new();
    if *text != whole {
        hover.push_str(&whole);
        hover.push_str("\n\n");
    }
    hover.push_str("Price from the model's list. Supermachine charges when the job is accepted.");
    if let Ok(line) = price {
        for warning in &line.warnings {
            hover.push_str("\n\n");
            hover.push_str(warning);
        }
    }
    response.on_hover_text(hover);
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
            // Once, when it opens: Tab goes on to the list.
            if !std::mem::replace(&mut app.create.model_picker_focused, true) {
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
        app.create.model_picker_focused = false;
        app.create.model_query.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::{aspect_label, initials};

    #[test]
    fn a_model_without_a_picture_shows_its_initials() {
        assert_eq!(initials("Mock General"), "MG");
        assert_eq!(initials("Supermachine Flux Pro"), "FP", "the prefix every title has says nothing");
        assert_eq!(initials("Flux"), "Fl");
        assert_eq!(initials("realistic-vision v6"), "RV");
        assert_eq!(initials("  "), "?");
    }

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
