//! The Tools page: image tools (upscale, cut out, edit, reimagine, face swap, image to prompt) on a
//! picture chosen with the one image picker (`gallery::picker`), dropped or pasted; watch folders
//! that run a tool by themselves and deliver where they are told; and the snippets and wildcard
//! lists the Create page builds prompts from.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use egui::{
    Align, Align2, Color32, ColorImage, CornerRadius, FontFamily, FontId, Frame, Layout, Margin, Rect, RichText, Sense, Stroke, TextureHandle, Ui,
    pos2, vec2,
};
use serde_json::{Map, Value, json};
use superimage_core::cost::amount;
use superimage_core::library::MediaKind;
use superimage_core::naming::{self, NameFields};
use superimage_core::request::{UPSCALE_FACTORS, UPSCALERS};
use superimage_core::settings::{WatchFolder, WatchOriginal};
use superimage_core::wildcards::{self, WildcardList};
use superimage_core::workspace::Snippet;
use superimage_core::{Cost, ImageId, ImageRef, Job, JobState, LibraryImage, ToolKind};
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskKind};

use crate::app::{App, Page};
use crate::gallery::picker::{self, Target};
use crate::icons::{self, Icon};
use crate::images::ImageKey;
use crate::theme::{self, Tokens};
use crate::widgets::{self, Variant};

/// Default width of the navigation column.
const NAV_WIDTH: f32 = 280.0;
/// Narrowest and widest the navigation column may be dragged.
const NAV_RANGE: std::ops::RangeInclusive<f32> = 220.0..=400.0;
/// Widest the forms get, so lines stay readable on wide windows.
const CONTENT_MAX: f32 = 760.0;
/// Room from which a tool and the wildcard lists show in two columns, and the gap between them.
const WIDE_LAYOUT: f32 = 1180.0;
const COLUMN_GAP: f32 = 24.0;
/// Side of an input image's preview.
const PREVIEW: f32 = 136.0;
/// Longest side, in pixels, a file preview is decoded at.
const PREVIEW_PIXELS: u32 = 320;
/// Largest file the preview decodes.
const PREVIEW_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// File previews kept before the cache starts over.
const PREVIEW_CACHE: usize = 8;
/// Side of a recent result.
const RECENT_SIDE: f32 = 104.0;
/// Recent results shown.
const RECENT_LIMIT: usize = 12;
/// Width of a slider in a tool's settings.
const SLIDER_WIDTH: f32 = 220.0;
/// Width of the upscaler and tool dropdowns.
const DROPDOWN_WIDTH: f32 = 230.0;
/// Width of the name column of snippet and list rows.
const NAME_COLUMN: f32 = 150.0;
/// Width of a folder field in the watch folder form.
const PATH_FIELD: f32 = 300.0;
/// Width of the file-name field in the watch folder form.
const NAME_FIELD: f32 = 220.0;
/// Room a folder field leaves for its "Choose…" button, and the narrowest it gets.
const FIELD_BUTTON_ROOM: f32 = 140.0;
const FIELD_MIN: f32 = 120.0;
/// Narrowest a starter list card gets before the cards stack in one column.
const STARTER_CARD_MIN: f32 = 300.0;
/// Width of the step labels ("1. A list") of the wildcard example.
const EXAMPLE_LABEL: f32 = 90.0;
/// Width of the keyboard focus ring drawn on custom rows.
const FOCUS_RING: f32 = 2.0;
/// Width of the name field of a wildcard list.
const LIST_NAME_FIELD: f32 = 220.0;
/// Denoise a new reimagine starts with.
const DEFAULT_DENOISE: f32 = 0.6;
/// Prompts the wildcard preview shows.
const PREVIEW_PROMPTS: usize = 4;
/// Seconds between two looks at a network folder, offered as chips.
const POLL_CHOICES: [u32; 4] = [3, 5, 10, 30];
/// Instructions offered as examples.
const INSTRUCTION_EXAMPLES: [&str; 5] = ["make it sunset", "add a hat", "turn it into winter", "make it a watercolor", "remove the people"];
/// Tools a watch folder can run (they need one image and no answer from the user).
const WATCH_TOOLS: [ToolKind; 4] = [ToolKind::Upscale, ToolKind::RemoveBackground, ToolKind::Instruct, ToolKind::FluxImg2Img];
/// Starter wildcard lists, adopted with one click: name, what it is for, values.
const STARTER_LISTS: [(&str, &str, &[&str]); 4] = [
    (
        "light",
        "Light",
        &["golden hour", "blue hour", "soft window light", "overcast daylight", "neon glow", "candlelight", "dramatic rim light", "studio softbox"],
    ),
    (
        "style",
        "Style",
        &["watercolor", "oil painting", "35mm film photo", "3d render", "ink drawing", "pixel art", "art nouveau poster", "gouache illustration"],
    ),
    ("colours", "Colours", &["crimson", "teal", "amber", "violet", "emerald", "ivory", "cobalt blue", "rose gold"]),
    (
        "camera",
        "Camera",
        &[
            "wide-angle shot",
            "close-up portrait",
            "aerial view",
            "low-angle shot",
            "macro shot",
            "over-the-shoulder shot",
            "tilt-shift",
            "telephoto shot",
        ],
    ),
];
/// The prompt the wildcard preview tries while the Create prompt uses no list.
const EXAMPLE_PROMPT: &str = "a lighthouse on a cliff, {golden hour|blue hour|stormy night}";

const UPSCALER_HELP: &str = "General (R-ESRGAN 4x+) suits photos and most pictures. Anime6B is tuned for illustrations, anime and drawings with flat colours and clean lines.";
const WATCH_HELP: &str = "Every new picture that appears in a watched folder is sent through its tool automatically, while the app runs. Each one costs credits like a manual run, and the daily and session limits in Settings → Costs still apply: when one is reached, files are skipped and you get a message.";
const SNIPPET_HELP: &str = "Reusable pieces of prompt text. On the Create page, the tag button under the prompt inserts them with a click. Negative snippets go into the negative prompt.";
const WILDCARD_HELP: &str = "A wildcard list is a named set of words or phrases. Write its name between two double underscores in a prompt (__colours__), and every picture gets one of them. {red|blue|gold} does the same with the choices written right in the prompt. In Batch mode on the Create page, every combination is made (or a random sample); a single picture draws one at random.";
const RESULTS_HELP: &str = "Library: results go into the library, linked to nothing. A folder: each result is also saved as a file in a folder of your choice (for example a folder your web shop or editor picks up). The output folder is never watched, so results are not processed twice.";
const NAMES_HELP: &str = "How the files in the output folder are named. Suffix and prefix add text around the original name; a template builds the whole name from placeholders. Nothing is ever overwritten: a taken name gets (2), (3) …";
const ORIGINAL_HELP: &str = "What happens to the original picture once its result is saved. Moving it into processed/ (inside the watched folder) or to the recycle bin keeps the folder tidy, and both can be undone; it is never deleted outright. If a job fails, the original stays where it is.";
const SUBFOLDERS_HELP: &str = "Pictures in the folders inside it count too. Results and processed/ are skipped.";
const POLL_HELP: &str = "For a network drive or NAS share (\\\\server\\share, a mapped drive): the system does not report changes there reliably, so the app looks for new pictures every few seconds instead.";

/// What the page shows on the right of the navigation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Tool,
    Watch,
    Snippets,
    Wildcards,
}

/// A tool's settings as the form holds them.
#[derive(Clone, Debug)]
struct ToolForm {
    factor: f64,
    upscaler: String,
    face_enhance: bool,
    instruction: String,
    auto_prompt: bool,
    prompt: String,
    denoise: f32,
}

impl Default for ToolForm {
    fn default() -> Self {
        Self {
            factor: 2.0,
            upscaler: UPSCALERS[0].to_owned(),
            face_enhance: false,
            instruction: String::new(),
            auto_prompt: true,
            prompt: String::new(),
            denoise: DEFAULT_DENOISE,
        }
    }
}

impl ToolForm {
    /// The form for settings stored with a watch folder.
    fn from_settings(settings: &Map<String, Value>) -> Self {
        let mut form = Self::default();
        if let Some(factor) = settings.get("factor").and_then(Value::as_f64) {
            form.factor = factor;
        }
        if let Some(upscaler) = settings.get("upscaler").and_then(Value::as_str) {
            form.upscaler = upscaler.to_owned();
        }
        form.face_enhance = settings.get("faceEnhance").and_then(Value::as_bool).unwrap_or(false);
        form.instruction = settings.get("instruction").and_then(Value::as_str).unwrap_or_default().to_owned();
        form.auto_prompt = settings.get("autoPrompt").and_then(Value::as_bool).unwrap_or(true);
        form.prompt = settings.get("prompt").and_then(Value::as_str).unwrap_or_default().to_owned();
        if let Some(denoise) = settings.get("denoise").and_then(Value::as_f64) {
            form.denoise = denoise as f32;
        }
        form
    }

    /// The `settings` object of `tool.run` / `watch.add`.
    fn settings(&self, tool: ToolKind) -> Map<String, Value> {
        let mut settings = Map::new();
        match tool {
            ToolKind::Upscale => {
                settings.insert("factor".into(), json!(self.factor));
                settings.insert("upscaler".into(), json!(self.upscaler));
                settings.insert("faceEnhance".into(), json!(self.face_enhance));
            }
            ToolKind::Instruct => {
                settings.insert("instruction".into(), json!(self.instruction.trim()));
            }
            ToolKind::FluxImg2Img => {
                settings.insert("autoPrompt".into(), json!(self.auto_prompt));
                if !self.auto_prompt {
                    settings.insert("prompt".into(), json!(self.prompt.trim()));
                }
                settings.insert("denoise".into(), json!((f64::from(self.denoise) * 100.0).round() / 100.0));
            }
            ToolKind::RemoveBackground | ToolKind::FaceSwap | ToolKind::ImageToPrompt => {}
        }
        settings
    }

    /// Why the settings are not complete yet.
    fn missing(&self, tool: ToolKind) -> Option<&'static str> {
        match tool {
            ToolKind::Instruct if self.instruction.trim().is_empty() => Some("Write what should change."),
            ToolKind::FluxImg2Img if !self.auto_prompt && self.prompt.trim().is_empty() => Some("Write a prompt, or switch the automatic prompt on."),
            _ => None,
        }
    }
}

/// Where a watch folder's results go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Results {
    Library,
    Both,
    Folder,
}

impl Results {
    const ALL: [Results; 3] = [Results::Library, Results::Both, Results::Folder];

    fn label(self) -> &'static str {
        match self {
            Results::Library => "Library",
            Results::Both => "Library and a folder",
            Results::Folder => "Only a folder",
        }
    }
}

/// How a watch folder's output files are named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Naming {
    Suffix,
    Prefix,
    Template,
}

impl Naming {
    const ALL: [Naming; 3] = [Naming::Suffix, Naming::Prefix, Naming::Template];

    fn label(self) -> &'static str {
        match self {
            Naming::Suffix => "Add a suffix",
            Naming::Prefix => "Add a prefix",
            Naming::Template => "Template",
        }
    }

    /// The mode and its text for a stored template: a suffix or prefix around one `{name}`.
    fn of(template: &str) -> (Naming, String) {
        if template.matches("{name}").count() == 1 {
            if let Some(rest) = template.strip_prefix("{name}") {
                return (Naming::Suffix, rest.to_owned());
            }
            if let Some(rest) = template.strip_suffix("{name}") {
                return (Naming::Prefix, rest.to_owned());
            }
        }
        (Naming::Template, template.to_owned())
    }

    /// The template for this mode and its text.
    fn template(self, text: &str) -> String {
        match self {
            Naming::Suffix => format!("{{name}}{text}"),
            Naming::Prefix => format!("{text}{{name}}"),
            Naming::Template => text.to_owned(),
        }
    }
}

/// The add-or-change-a-watch-folder form.
#[derive(Clone, Debug)]
struct WatchDraft {
    /// The folder being changed (`None`: a new one).
    id: Option<String>,
    path: String,
    tool: ToolKind,
    form: ToolForm,
    results: Results,
    output: String,
    naming: Naming,
    /// The suffix, the prefix or the whole template.
    name_text: String,
    original: WatchOriginal,
    subfolders: bool,
    poll: bool,
    poll_secs: u32,
}

impl Default for WatchDraft {
    fn default() -> Self {
        let (naming, name_text) = Naming::of(WatchFolder::DEFAULT_TEMPLATE);
        Self {
            id: None,
            path: String::new(),
            tool: ToolKind::Upscale,
            form: ToolForm::default(),
            results: Results::Library,
            output: String::new(),
            naming,
            name_text,
            original: WatchOriginal::Leave,
            subfolders: false,
            poll: false,
            poll_secs: WatchFolder::POLL_SECS,
        }
    }
}

impl WatchDraft {
    fn of(folder: &WatchFolder) -> Self {
        let (naming, name_text) = Naming::of(folder.template());
        let results = match (folder.to_library, folder.output_folder.trim().is_empty()) {
            (_, true) => Results::Library,
            (true, false) => Results::Both,
            (false, false) => Results::Folder,
        };
        Self {
            id: Some(folder.id.clone()),
            path: folder.path.clone(),
            tool: folder.tool,
            form: ToolForm::from_settings(&folder.settings),
            results,
            output: folder.output_folder.clone(),
            naming,
            name_text,
            original: folder.original,
            subfolders: folder.subfolders,
            poll: folder.poll,
            poll_secs: folder.poll_interval(),
        }
    }

    fn template(&self) -> String {
        self.naming.template(&self.name_text)
    }

    /// The parameters of `watch.add` / `watch.update`.
    fn params(&self) -> Value {
        let output = if self.results == Results::Library { "" } else { self.output.trim() };
        let mut params = json!({
            "path": self.path.trim(),
            "tool": serde_json::to_value(self.tool).unwrap_or_default(),
            "settings": self.form.settings(self.tool),
            "output": output,
            "library": self.results != Results::Folder,
            "template": self.template(),
            "original": serde_json::to_value(self.original).unwrap_or_default(),
            "subfolders": self.subfolders,
            "poll": self.poll,
            "pollSecs": self.poll_secs,
        });
        if let Some(id) = &self.id {
            params["id"] = json!(id);
        }
        params
    }

    /// Why it cannot be saved yet.
    fn missing(&self) -> Option<&'static str> {
        if self.path.trim().is_empty() {
            return Some("Choose a folder to watch first.");
        }
        if self.results != Results::Library && self.output.trim().is_empty() {
            return Some("Choose the output folder.");
        }
        if self.results != Results::Library && self.naming == Naming::Template && self.name_text.trim().is_empty() {
            return Some("Write a file-name template, such as {name}_{tool}.");
        }
        self.form.missing(self.tool)
    }
}

/// A snippet being written or edited (`id` is `None` for a new one).
#[derive(Clone, Debug, Default)]
struct SnippetDraft {
    id: Option<u64>,
    category: String,
    name: String,
    text: String,
    negative: bool,
}

/// A wildcard list being written or edited (`original` is the name it had).
#[derive(Clone, Debug, Default)]
struct ListDraft {
    original: Option<String>,
    name: String,
    values: String,
}

enum Preview {
    Ready(TextureHandle),
    Loading,
    Failed,
}

/// Previews of input files, decoded on a worker thread.
#[derive(Default)]
struct Previews {
    ready: HashMap<String, Result<TextureHandle, Unusable>>,
    loading: HashMap<String, Receiver<Result<ColorImage, Unusable>>>,
}

/// Why an input file has no preview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Unusable {
    Missing,
    NotAPicture,
}

impl Previews {
    fn get(&mut self, ctx: &egui::Context, path: &str) -> Preview {
        if let Some(slot) = self.ready.get(path) {
            return slot.clone().map_or(Preview::Failed, Preview::Ready);
        }
        if let Some(receiver) = self.loading.get(path) {
            let image = match receiver.try_recv() {
                Ok(image) => image,
                Err(TryRecvError::Empty) => return Preview::Loading,
                Err(TryRecvError::Disconnected) => Err(Unusable::NotAPicture),
            };
            self.loading.remove(path);
            let texture = image.map(|image| ctx.load_texture(format!("tool-input-{path}"), image, egui::TextureOptions::LINEAR));
            self.ready.insert(path.to_owned(), texture.clone());
            return texture.map_or(Preview::Failed, Preview::Ready);
        }
        if self.ready.len() >= PREVIEW_CACHE {
            self.ready.clear();
        }
        let (sender, receiver) = channel();
        let (owned, repaint) = (path.to_owned(), ctx.clone());
        let spawned = std::thread::Builder::new().name("superimage-tool-preview".into()).spawn(move || {
            let _ = sender.send(load_preview(&owned));
            repaint.request_repaint();
        });
        if spawned.is_err() {
            self.ready.insert(path.to_owned(), Err(Unusable::NotAPicture));
            return Preview::Failed;
        }
        self.loading.insert(path.to_owned(), receiver);
        Preview::Loading
    }

    /// Whether the file was not there when its preview was loaded. Never looks itself: on a
    /// network drive that is gone, asking in every frame would freeze the window.
    fn missing(&self, path: &str) -> bool {
        matches!(self.ready.get(path), Some(Err(Unusable::Missing)))
    }
}

fn load_preview(path: &str) -> Result<ColorImage, Unusable> {
    let size = std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file).ok_or(Unusable::Missing)?.len();
    if size > PREVIEW_MAX_BYTES {
        return Err(Unusable::NotAPicture);
    }
    let bytes = std::fs::read(path).map_err(|_| Unusable::Missing)?;
    let rgba = superimage_library::decode_rgba(&bytes, PREVIEW_PIXELS).map_err(|_| Unusable::NotAPicture)?;
    Ok(ColorImage::from_rgba_unmultiplied([rgba.width as usize, rgba.height as usize], &rgba.pixels))
}

pub struct ToolsPage {
    view: View,
    tool: ToolKind,
    image: Option<ImageRef>,
    /// The face of a face swap.
    face: Option<ImageRef>,
    form: ToolForm,
    previews: Previews,
    /// Recent results: the ids they were read for, the library revision, the records.
    recent: Option<(u64, Vec<ImageId>, Vec<LibraryImage>)>,
    watch: Option<WatchDraft>,
    snippet: Option<SnippetDraft>,
    list: Option<ListDraft>,
    /// The draw of the wildcard preview ("Shuffle" moves it).
    preview_seed: u64,
}

impl Default for ToolsPage {
    fn default() -> Self {
        Self {
            view: View::Tool,
            tool: ToolKind::Upscale,
            image: None,
            face: None,
            form: ToolForm::default(),
            previews: Previews::default(),
            recent: None,
            watch: None,
            snippet: None,
            list: None,
            preview_seed: 1,
        }
    }
}

impl ToolsPage {
    /// Makes a file (or `#id`) the input of the tools (a file dropped or pasted on the page).
    pub fn set_input(&mut self, image: String) {
        if let Some(input) = picker::parse_typed(&image) {
            self.image = Some(input);
            self.view = View::Tool;
        }
    }

    /// The image picker's answer for the input (`face`: the face of a face swap).
    pub fn picked(&mut self, face: bool, image: ImageRef) {
        if face {
            self.face = Some(image);
        } else {
            self.image = Some(image);
        }
        self.view = View::Tool;
    }

    /// The input the next run uses.
    pub fn input(&self) -> Option<&ImageRef> {
        self.image.as_ref()
    }

    /// Shows one of the page's views.
    pub fn show_view(&mut self, view: View) {
        self.view = view;
    }

    /// Opens the add-a-watch-folder form for `path`, saving results into `output` as well when
    /// given (tests and snapshots show it filled in).
    pub fn open_watch_form(&mut self, path: &str, output: Option<&str>) {
        self.view = View::Watch;
        let mut draft = WatchDraft { path: path.to_owned(), ..WatchDraft::default() };
        if let Some(output) = output {
            draft.results = Results::Both;
            draft.output = output.to_owned();
        }
        self.watch = Some(draft);
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    egui::Panel::left("tools-nav")
        .default_size(NAV_WIDTH)
        .size_range(NAV_RANGE)
        .resizable(true)
        .frame(Frame::NONE.fill(t.surface.panel).inner_margin(Margin::same(t.space.pad_panel as i8)))
        .show(ui, |ui| {
            // A row cut at the bottom fades out and the scroll handle shows: more follows.
            widgets::scroll_hint(ui);
            let output = egui::ScrollArea::vertical().id_salt("tools-nav").auto_shrink([false, false]).show(ui, |ui| nav(app, ui, &t));
            widgets::scroll_fade(ui, &output, t.surface.panel);
        });
    egui::CentralPanel::default().frame(Frame::NONE.fill(t.surface.background).inner_margin(Margin::same(t.space.pad_panel as i8))).show(ui, |ui| {
        // The body's fade alone: a handle always shown would sit on its right-aligned buttons.
        let output = egui::ScrollArea::vertical().id_salt("tools-body").auto_shrink([false, false]).show(ui, |ui| {
            // A tool and the wildcard lists use a wide window in two columns (see `two_columns`);
            // the forms and lists of the other views keep a readable width.
            let room = ui.available_width();
            let columns = room >= WIDE_LAYOUT && matches!(app.tools.view, View::Tool | View::Wildcards);
            ui.set_max_width(if columns { room.min(2.0 * CONTENT_MAX + COLUMN_GAP) } else { room.min(CONTENT_MAX) });
            match app.tools.view {
                View::Tool => tool_view(app, ui, &t),
                View::Watch => watch_view(app, ui, &t),
                View::Snippets => snippets_view(app, ui, &t),
                View::Wildcards => wildcards_view(app, ui, &t),
            }
            ui.add_space(t.space.section);
        });
        widgets::scroll_fade(ui, &output, t.surface.background);
    });
}

/// Whether the body has room for [`two_columns`].
fn wide(ui: &Ui) -> bool {
    ui.available_width() >= WIDE_LAYOUT
}

/// Two columns side by side, each at most [`CONTENT_MAX`] wide: on a wide window the input
/// stays at a readable width and what belongs with it (results, the lists) sits beside it
/// instead of below the fold. `add` draws column 0 (left) and 1 (right).
fn two_columns(ui: &mut Ui, mut add: impl FnMut(&mut Ui, usize)) {
    let width = ((ui.available_width() - COLUMN_GAP) / 2.0).min(CONTENT_MAX).floor();
    ui.horizontal_top(|ui| {
        for column in 0..2 {
            if column > 0 {
                ui.add_space(COLUMN_GAP - ui.spacing().item_spacing.x);
            }
            ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(width);
                add(ui, column);
            });
        }
    });
}

/// A push button whose accessible name says more than its label.
fn named(ui: &mut Ui, icon: Option<Icon>, label: &str, name: &str, variant: Variant) -> egui::Response {
    widgets::named(widgets::button_full(ui, icon, label, variant, 0.0), name)
}

/// A chip whose accessible name says more than its label.
fn named_chip(ui: &mut Ui, label: &str, name: &str, selected: bool) -> egui::Response {
    let response = widgets::chip(ui, label, selected);
    let enabled = response.enabled();
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, selected, name));
    response
}

// --- Navigation ----------------------------------------------------------------------------------

fn tool_icon(tool: ToolKind) -> Icon {
    match tool {
        ToolKind::Upscale => Icon::Expand,
        ToolKind::RemoveBackground => Icon::Scissors,
        ToolKind::Instruct => Icon::Pen,
        ToolKind::FluxImg2Img => Icon::Refresh,
        ToolKind::FaceSwap => Icon::User,
        ToolKind::ImageToPrompt => Icon::Eye,
    }
}

/// What a tool makes, for the `{tool}` placeholder.
fn tool_kind(tool: ToolKind) -> MediaKind {
    match tool {
        ToolKind::Upscale => MediaKind::Upscaled,
        ToolKind::RemoveBackground => MediaKind::BackgroundRemoved,
        ToolKind::Instruct => MediaKind::Edited,
        ToolKind::FluxImg2Img => MediaKind::Reimagined,
        ToolKind::FaceSwap => MediaKind::FaceSwapped,
        ToolKind::ImageToPrompt => MediaKind::Imported,
    }
}

fn price(tool: ToolKind) -> String {
    Cost::credits(tool.cost()).describe()
}

fn nav(app: &mut App, ui: &mut Ui, t: &Tokens) {
    widgets::section(
        ui,
        "Image tools",
        Some("Each tool works on one image (face swap on two) and puts its result into the library, linked to the original."),
    );
    for tool in ToolKind::ALL {
        let selected = app.tools.view == View::Tool && app.tools.tool == tool;
        if tool_card(ui, t, tool, selected).clicked() {
            app.tools.tool = tool;
            app.tools.view = View::Tool;
        }
        ui.add_space(t.space.tight);
    }
    ui.add_space(t.space.section);
    widgets::section(ui, "Automation", None);
    let active = app.session.settings().watch_folders.iter().filter(|folder| folder.enabled).count();
    let detail = if active == 0 { String::new() } else { format!("{active} active") };
    if widgets::list_row(ui, Some(Icon::Folder), "Watch folders", &detail, app.tools.view == View::Watch).clicked() {
        app.tools.view = View::Watch;
    }
    ui.add_space(t.space.section);
    widgets::section(
        ui,
        "Prompt building blocks",
        Some("The pieces the Create page builds prompts from: insert snippets with a click, vary prompts with wildcard lists."),
    );
    let workspace = app.session.workspace();
    let (snippets, lists) = (workspace.snippets.len().to_string(), workspace.wildcards.len().to_string());
    if widgets::list_row(ui, Some(Icon::Tag), "Snippets", &snippets, app.tools.view == View::Snippets).clicked() {
        app.tools.view = View::Snippets;
    }
    if widgets::list_row(ui, Some(Icon::Dice), "Wildcard lists", &lists, app.tools.view == View::Wildcards).clicked() {
        app.tools.view = View::Wildcards;
    }
}

/// A tool in the navigation: icon, name, price, and its help on one line.
fn tool_card(ui: &mut Ui, t: &Tokens, tool: ToolKind, selected: bool) -> egui::Response {
    let width = ui.available_width();
    let pad = t.space.item;
    let cost = ui.painter().layout_no_wrap(format!("{} cr", amount(tool.cost())), FontId::new(t.font.mono, FontFamily::Monospace), t.text.faint);
    let text_left = pad + t.size.icon_md + pad;
    let title =
        widgets::elided(ui, tool.label(), FontId::new(t.font.body, theme::semibold()), t.text.normal, width - text_left - pad - cost.size().x - pad);
    let help = widgets::elided(ui, tool.help(), FontId::new(t.font.caption, FontFamily::Proportional), t.text.faint, width - text_left - pad);
    let height = pad + title.size().y + t.space.tight + help.size().y + pad;
    let (rect, response) = ui.allocate_exact_size(vec2(width, height), Sense::click());
    let fill = if selected {
        t.state.selected
    } else if response.hovered() {
        t.state.hover
    } else {
        Color32::TRANSPARENT
    };
    let radius = CornerRadius::same(t.radius.control);
    ui.painter().rect_filled(rect, radius, fill);
    let icon_rect = Rect::from_min_size(rect.min + vec2(pad, pad), vec2(t.size.icon_md, t.size.icon_md));
    icons::paint(ui, icon_rect, tool_icon(tool), t.size.icon_md, if selected { t.text.normal } else { t.text.muted });
    let top = rect.top() + pad;
    ui.painter().galley(pos2(rect.left() + text_left, top), title.clone(), t.text.normal);
    ui.painter().galley(pos2(rect.right() - pad - cost.size().x, top + (title.size().y - cost.size().y) / 2.0), cost, t.text.faint);
    ui.painter().galley(pos2(rect.left() + text_left, top + title.size().y + t.space.tight), help, t.text.faint);
    if response.has_focus() {
        ui.painter().rect_stroke(rect, radius, Stroke::new(FOCUS_RING, t.line.focus), egui::StrokeKind::Inside);
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, tool.label()));
    // The whole help is in the page's text once the tool is open; the tooltip is a shortcut.
    response.on_hover_text(format!("{}\n{} per image", tool.help(), price(tool)))
}

// --- One tool ------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    Image,
    Face,
}

fn tool_view(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let tool = app.tools.tool;
    ui.horizontal(|ui| {
        icons::show(ui, tool_icon(tool), t.size.icon_md, t.text.muted);
        widgets::page_title(ui, tool.label());
        ui.add_space(t.space.item);
        widgets::badge(ui, &price(tool), t.text.muted).on_hover_text("Paid in credits when Supermachine accepts the job.");
    });
    widgets::muted(ui, tool.help());
    ui.add_space(t.space.section);
    // The results beside the form on a wide window, below it otherwise.
    if wide(ui) {
        two_columns(ui, |ui, column| if column == 0 { tool_form(app, ui, t) } else { tool_results(app, ui, t) });
    } else {
        tool_form(app, ui, t);
        ui.add_space(t.space.section);
        tool_results(app, ui, t);
    }
}

/// What the tool made: its recent results, or the descriptions for image to prompt.
fn tool_results(app: &mut App, ui: &mut Ui, t: &Tokens) {
    if app.tools.tool == ToolKind::ImageToPrompt {
        descriptions(app, ui, t);
    } else {
        recent(app, ui, t);
    }
}

/// A tool's input pictures, its settings and the run button.
fn tool_form(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let tool = app.tools.tool;
    let image_help = if tool == ToolKind::FaceSwap {
        "The picture with the person whose face is replaced. Choose it from recent pictures, the library, your cloud gallery or this computer, or drop or paste one on the window."
    } else {
        "Choose it from recent pictures, the library, your cloud gallery or this computer, or drop or paste one on the window (Ctrl+V)."
    };
    widgets::section(ui, if tool == ToolKind::FaceSwap { "Picture" } else { "Image" }, Some(image_help));
    image_slot(app, ui, t, Slot::Image);
    if tool.needs_second_image() {
        ui.add_space(t.space.item);
        widgets::section(ui, "Face", Some("A clear, front-facing photo of the face to put in."));
        image_slot(app, ui, t, Slot::Face);
    }

    if matches!(tool, ToolKind::Upscale | ToolKind::Instruct | ToolKind::FluxImg2Img) {
        ui.add_space(t.space.section);
        widgets::section(ui, "Settings", None);
        let mut form = app.tools.form.clone();
        settings_form(ui, t, tool, &mut form, "tool");
        app.tools.form = form;
    }

    ui.add_space(t.space.section);
    run_row(app, ui, t);
}

/// The settings of `tool` (shared by the tool form and the watch folder form; `scope` keeps
/// their widget ids apart).
fn settings_form(ui: &mut Ui, t: &Tokens, tool: ToolKind, form: &mut ToolForm, scope: &str) {
    match tool {
        ToolKind::Upscale => {
            widgets::row(
                ui,
                "Factor",
                Some("How much larger the result is: 2× turns 1024 px into 2048 px. Every factor costs the same."),
                |ui, _| {
                    for factor in UPSCALE_FACTORS {
                        if widgets::chip(ui, &format!("{}×", amount(factor)), (form.factor - factor).abs() < 1e-9).clicked() {
                            form.factor = factor;
                        }
                    }
                },
            );
            widgets::row(ui, "Upscaler", Some(UPSCALER_HELP), |ui, _| {
                let options: Vec<(String, String)> = UPSCALERS
                    .iter()
                    .map(|name| {
                        (
                            (*name).to_owned(),
                            if name.contains("Anime") { "Illustrations (Anime6B)".to_owned() } else { "General (R-ESRGAN 4x+)".to_owned() },
                        )
                    })
                    .collect();
                if let Some(upscaler) = widgets::dropdown(ui, &format!("{scope}-upscaler"), "Upscaler", &form.upscaler, &options, DROPDOWN_WIDTH) {
                    form.upscaler = upscaler;
                }
            });
            widgets::row(ui, "", None, |ui, _| {
                widgets::toggle(ui, &mut form.face_enhance, "Enhance faces");
                widgets::info(ui, "Restores faces after enlarging. Good for portraits; leave it off for pictures without people.");
            });
        }
        ToolKind::Instruct => {
            widgets::text_field(ui, &mut form.instruction, "What should change? For example: make it sunset", ui.available_width());
            ui.add_space(t.space.tight);
            ui.horizontal_wrapped(|ui| {
                widgets::faint(ui, "Examples:");
                for example in INSTRUCTION_EXAMPLES {
                    if widgets::chip(ui, example, form.instruction.trim() == example).clicked() {
                        form.instruction = example.to_owned();
                    }
                }
            });
        }
        ToolKind::FluxImg2Img => {
            ui.horizontal(|ui| {
                widgets::toggle(ui, &mut form.auto_prompt, "Write the prompt automatically");
                widgets::info(
                    ui,
                    "On: Supermachine describes the image and redraws it from that description. Off: you write what the new picture should show.",
                );
            });
            if !form.auto_prompt {
                widgets::text_area(ui, &mut form.prompt, "What the new picture should show", 2, egui::Id::unique((scope, "tool-flux-prompt")));
            }
            widgets::row(
                ui,
                "Denoise",
                Some(
                    "How far the result may move away from the original. Low (0.2-0.4) keeps the composition and colours and refines details; high (0.7-1) reimagines the picture freely.",
                ),
                |ui, _| {
                    widgets::slider_flush(ui, &mut form.denoise, 0.0..=1.0, 0.05, SLIDER_WIDTH, "Denoise");
                    widgets::mono(ui, format!("{:.2}", form.denoise));
                    let meaning = if form.denoise < 0.35 {
                        "keeps the original closely"
                    } else if form.denoise < 0.7 {
                        "a balanced redraw"
                    } else {
                        "reimagines it freely"
                    };
                    widgets::faint(ui, meaning);
                },
            );
        }
        ToolKind::RemoveBackground | ToolKind::FaceSwap | ToolKind::ImageToPrompt => {}
    }
}

/// An input slot: a preview that opens the picker, what is set, and choose or clear.
fn image_slot(app: &mut App, ui: &mut Ui, t: &Tokens, slot: Slot) {
    let noun = match slot {
        Slot::Image => "image",
        Slot::Face => "face",
    };
    let current = match slot {
        Slot::Image => app.tools.image.clone(),
        Slot::Face => app.tools.face.clone(),
    };
    let mut clear = false;
    let mut choose = false;
    ui.horizontal(|ui| {
        choose |= preview(app, ui, t, current.as_ref(), noun).clicked();
        ui.add_space(t.space.item);
        ui.vertical(|ui| {
            match &current {
                Some(input) => {
                    ui.label(RichText::new(input.describe()).family(theme::semibold()).size(t.font.body));
                    describe_input(app, ui, t, input);
                }
                None => {
                    widgets::muted(ui, if slot == Slot::Face { "No face yet" } else { "No image yet" });
                    widgets::faint(ui, "Choose one, or drop or paste a picture on the window.");
                }
            }
            ui.add_space(t.space.stack);
            ui.horizontal(|ui| {
                let (label, name) = match (slot, current.is_some()) {
                    (Slot::Image, false) => ("Choose image…", "Choose image…"),
                    (Slot::Image, true) => ("Choose another…", "Choose another image…"),
                    (Slot::Face, false) => ("Choose face…", "Choose face…"),
                    (Slot::Face, true) => ("Choose another…", "Choose another face…"),
                };
                choose |= named(ui, Some(Icon::Library), label, name, Variant::Secondary)
                    .on_hover_text("Recent pictures, the library, your Supermachine cloud gallery or a file on this computer.")
                    .clicked();
                if current.is_some() && widgets::icon_button(ui, Icon::Close, &format!("Clear the {noun}"), t.size.control_md, false).clicked() {
                    clear = true;
                }
            });
        });
    });
    if choose {
        let purpose = match (slot, app.tools.tool) {
            (Slot::Face, _) => "the face to put in".to_owned(),
            (Slot::Image, ToolKind::FaceSwap) => "the picture".to_owned(),
            (Slot::Image, tool) => {
                let verb = match tool {
                    ToolKind::ImageToPrompt => "describe",
                    ToolKind::RemoveBackground => "cut out",
                    ToolKind::Upscale => "upscale",
                    ToolKind::Instruct => "edit",
                    ToolKind::FluxImg2Img => "reimagine",
                    ToolKind::FaceSwap => "use",
                };
                format!("the image to {verb}")
            }
        };
        picker::open(app, Target::Tools { face: slot == Slot::Face }, &purpose);
    }
    if clear {
        match slot {
            Slot::Image => app.tools.image = None,
            Slot::Face => app.tools.face = None,
        }
    }
}

/// The second line of a chosen input: size, path, or why it is not usable.
fn describe_input(app: &App, ui: &mut Ui, t: &Tokens, input: &ImageRef) {
    match input {
        ImageRef::Library(id) => match app.session.library().get(*id).ok().flatten() {
            Some(image) => {
                widgets::faint(ui, format!("{} · {}×{} · library #{}", image.display_name(), image.width, image.height, image.id));
            }
            None => {
                ui.label(RichText::new("There is no such image in the library.").size(t.font.caption).color(t.status.bad.fg));
            }
        },
        ImageRef::File(path) => {
            ui.add(egui::Label::new(RichText::new(path.as_str()).size(t.font.caption).color(t.text.faint)).selectable(true));
            if app.tools.previews.missing(path) {
                ui.label(RichText::new("This file does not exist.").size(t.font.caption).color(t.status.bad.fg));
            }
        }
        ImageRef::Url(_) => {
            widgets::faint(ui, "A picture in your Supermachine cloud gallery");
        }
    }
}

/// A picture of the shared image cache as a preview: there, failed, or on its way.
fn shown(texture: Option<TextureHandle>, failed: bool) -> Preview {
    match texture {
        Some(texture) => Preview::Ready(texture),
        None if failed => Preview::Failed,
        None => Preview::Loading,
    }
}

/// The square preview of an input (a drop hint while there is none). Click opens the picker.
fn preview(app: &mut App, ui: &mut Ui, t: &Tokens, input: Option<&ImageRef>, noun: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(PREVIEW, PREVIEW), Sense::click());
    let radius = CornerRadius::same(t.radius.surface);
    let painter = ui.painter_at(rect.expand(FOCUS_RING));
    let hover = ui.ctx().animate_bool_with_time(response.id.with("hover"), response.hovered(), t.fx.motion.hover_in);
    painter.rect_filled(rect, radius, t.surface.sunken.lerp_to_gamma(t.state.hover, hover));
    let texture = match input {
        Some(ImageRef::Library(id)) => {
            let texture = app.images.thumb(*id);
            shown(texture, app.images.failed(ImageKey::Thumb(*id)))
        }
        Some(ImageRef::Url(url)) => {
            let texture = app.images.web(url);
            shown(texture, app.images.web_failed(url))
        }
        Some(ImageRef::File(path)) => app.tools.previews.get(ui.ctx(), path),
        None => {
            let ink = if response.hovered() { t.text.muted } else { t.text.faint };
            painter.rect_stroke(rect.shrink(0.5), radius, Stroke::new(t.hairline().width, t.line.dashed), egui::StrokeKind::Inside);
            icons::paint(ui, rect.translate(vec2(0.0, -t.space.item)), Icon::Upload, t.size.icon_md, ink);
            painter.text(
                rect.center() + vec2(0.0, t.space.section),
                Align2::CENTER_CENTER,
                "Drop, paste or click",
                FontId::new(t.font.caption, theme::medium()),
                ink,
            );
            if response.has_focus() {
                painter.rect_stroke(rect, radius, Stroke::new(FOCUS_RING, t.line.focus), egui::StrokeKind::Outside);
            }
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("No {noun} yet: choose one")));
            return response.on_hover_text("Choose a picture, or drop or paste one on the window");
        }
    };
    match texture {
        Preview::Ready(texture) => {
            let uv = crate::fx::tiles::cover_uv(texture.resolution_vec2(), rect.size());
            painter.add(crate::fx::tiles::rounded_image(rect, radius, texture.id(), uv, Color32::WHITE));
        }
        Preview::Loading => icons::paint(ui, rect, Icon::Library, t.size.icon_md, t.text.faint),
        Preview::Failed => icons::paint(ui, rect, Icon::Warning, t.size.icon_md, t.text.faint),
    }
    painter.rect_stroke(rect, radius, Stroke::new(1.0, t.fx.hairline), egui::StrokeKind::Inside);
    if response.has_focus() {
        painter.rect_stroke(rect, radius, Stroke::new(FOCUS_RING, t.line.focus), egui::StrokeKind::Outside);
    }
    let name = input.map(ImageRef::describe).unwrap_or_default();
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("The {noun}: {name}. Choose another")));
    response.on_hover_text("Click to choose another picture")
}

/// Why the tool cannot run yet, if it cannot.
fn blocked(app: &App) -> Option<&'static str> {
    let tool = app.tools.tool;
    if let Some(why) = app.session.disabled_reason(if tool == ToolKind::ImageToPrompt { c::TOOL_DESCRIBE } else { c::TOOL_RUN }) {
        return Some(why);
    }
    if app.tools.image.is_none() {
        return Some(if tool == ToolKind::FaceSwap { "Choose the picture first." } else { "Choose an image first." });
    }
    if tool.needs_second_image() && app.tools.face.is_none() {
        return Some("Choose the face too.");
    }
    app.tools.form.missing(tool)
}

fn run_row(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let tool = app.tools.tool;
    let why = blocked(app);
    let describing = tool == ToolKind::ImageToPrompt && app.session.busy(&TaskKind::ImageToPrompt);
    ui.horizontal(|ui| {
        let (label, icon) = if tool == ToolKind::ImageToPrompt {
            (format!("Describe · {}", price(tool)), Icon::Eye)
        } else {
            (format!("Run · {}", price(tool)), Icon::Play)
        };
        let response = ui
            .add_enabled_ui(why.is_none() && !describing, |ui| widgets::button_full(ui, Some(icon), &label, Variant::Primary, t.size.dialog_button))
            .inner;
        let response = match why {
            Some(why) => response.on_disabled_hover_text(why),
            None => response.on_hover_text("Supermachine charges when it accepts the job."),
        };
        if response.clicked() {
            run(app);
        }
        ui.add_space(t.space.item);
        let note = match (why, describing) {
            (_, true) => {
                widgets::progress(ui, None, t.size.dialog_button);
                "Describing…"
            }
            (Some(why), false) => why,
            (None, false) if tool == ToolKind::ImageToPrompt => "The answer appears below.",
            (None, false) => "The result goes into the library and shows up below.",
        };
        widgets::fitted(ui, note, FontId::new(t.font.caption, FontFamily::Proportional), t.text.faint);
    });
}

fn run(app: &mut App) {
    let tool = app.tools.tool;
    let Some(image) = app.tools.image.clone() else { return };
    if tool == ToolKind::ImageToPrompt {
        app.run(c::TOOL_DESCRIBE, json!({"image": picker::param(&image)}));
        return;
    }
    let mut params =
        json!({"tool": serde_json::to_value(tool).unwrap_or_default(), "image": picker::param(&image), "settings": app.tools.form.settings(tool)});
    if tool.needs_second_image()
        && let Some(face) = &app.tools.face
    {
        params["secondImage"] = picker::param(face);
    }
    if app.run(c::TOOL_RUN, params).is_some() {
        app.toast(NoticeKind::Info, "Queued", format!("{} · {}. Follow it below or on the Queue page.", tool.label(), image.describe()));
    }
}

/// Image to prompt: the answers so far, newest first.
fn descriptions(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let answers = app.session.claude().descriptions.clone();
    widgets::section(
        ui,
        "Descriptions",
        Some("Prompts Supermachine wrote for your images this session. Use one on the Create page to make similar pictures."),
    );
    if answers.is_empty() {
        widgets::faint(ui, "No descriptions yet.");
        return;
    }
    for (number, (label, text)) in answers.iter().enumerate().rev() {
        let number = number + 1;
        widgets::card_frame(t).show(ui, |ui| {
            ui.set_width(ui.available_width());
            widgets::faint(ui, label.as_str());
            ui.add(egui::Label::new(RichText::new(text).size(t.font.body)).selectable(true));
            ui.add_space(t.space.stack);
            ui.horizontal(|ui| {
                if named(ui, Some(Icon::Create), "Use as prompt", &format!("Use description {number} as prompt"), Variant::Secondary)
                    .on_hover_text("Puts it into the Create form")
                    .clicked()
                    && app.run(c::DRAFT_USE_PROMPT, json!({"prompt": text})).is_some()
                {
                    app.toast(NoticeKind::Success, "Prompt set", "It is in the Create form.");
                }
                if widgets::icon_button(ui, Icon::Copy, &format!("Copy description {number}"), t.size.control_md, false).clicked() {
                    ui.ctx().copy_text(text.clone());
                    app.toast(NoticeKind::Success, "Copied", "The description is on the clipboard.");
                }
            });
        });
        ui.add_space(t.space.stack);
    }
}

/// The tool jobs in flight and the last results.
fn recent(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let jobs: Vec<Job> = app.session.jobs().into_iter().rev().filter(|job| job.request.tool().is_some()).collect();
    let ids: Vec<ImageId> = jobs
        .iter()
        .filter_map(|job| match &job.state {
            JobState::Done { images, .. } => Some(images.clone()),
            _ => None,
        })
        .flatten()
        .take(RECENT_LIMIT)
        .collect();
    widgets::section(
        ui,
        "Recent results",
        Some(
            "What the tools made lately, newest first. Click one to make it the input (to run another tool on it); double-click to open it in the Library.",
        ),
    );
    for job in jobs.iter().filter(|job| !job.state.is_finished()) {
        ui.horizontal(|ui| {
            widgets::badge(ui, job.state.label(), if matches!(job.state, JobState::Held { .. }) { t.status.warn.fg } else { t.accent.text });
            widgets::fitted(ui, &job.label, FontId::new(t.font.body, FontFamily::Proportional), t.text.muted);
            if job.state.is_active() {
                widgets::progress(ui, None, t.size.dialog_button);
            }
        });
    }
    for job in jobs.iter().filter(|job| matches!(job.state, JobState::Failed { .. })).take(1) {
        if let JobState::Failed { error } = &job.state {
            ui.horizontal(|ui| {
                widgets::badge(ui, job.state.label(), t.status.bad.fg);
                ui.add(egui::Label::new(RichText::new(format!("{}: {error}", job.label)).size(t.font.label).color(t.status.bad.fg)).selectable(true));
            });
        }
    }
    let revision = app.session.library_revision();
    if app.tools.recent.as_ref().is_none_or(|(seen, seen_ids, _)| *seen != revision || *seen_ids != ids) {
        let records: Vec<LibraryImage> = ids.iter().filter_map(|id| app.session.library().get(*id).ok().flatten()).collect();
        app.tools.recent = Some((revision, ids.clone(), records));
    }
    let records = app.tools.recent.as_ref().map(|(_, _, records)| records.clone()).unwrap_or_default();
    if records.is_empty() {
        widgets::faint(ui, "Results appear here and in the Library.");
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(t.space.inline, t.space.inline);
        for image in &records {
            let selected = app.tools.image == Some(ImageRef::Library(image.id));
            let response = super::image_tile(app, ui, image, RECENT_SIDE, selected);
            let name = format!("Result #{}: {}", image.id, image.display_name());
            response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, &name));
            if response.double_clicked() {
                app.focus_image(image.id);
                app.library.show_local();
                app.go(Page::Library);
            } else if response.clicked() {
                app.tools.image = Some(ImageRef::Library(image.id));
            }
        }
    });
}

// --- Watch folders -------------------------------------------------------------------------------

/// "2× · general · faces enhanced" for a watch folder's row.
fn describe_settings(tool: ToolKind, settings: &Map<String, Value>) -> String {
    let text = |name: &str| settings.get(name).and_then(Value::as_str).unwrap_or_default().to_owned();
    match tool {
        ToolKind::Upscale => {
            let factor = settings.get("factor").and_then(Value::as_f64).unwrap_or(1.5);
            let upscaler = if text("upscaler").contains("Anime") { "illustrations" } else { "general" };
            let faces = if settings.get("faceEnhance").and_then(Value::as_bool).unwrap_or(false) { " · faces enhanced" } else { "" };
            format!("{}× · {upscaler}{faces}", amount(factor))
        }
        ToolKind::Instruct => format!("\"{}\"", text("instruction")),
        ToolKind::FluxImg2Img => {
            let denoise =
                settings.get("denoise").and_then(Value::as_f64).map(|denoise| format!(" · denoise {}", amount(denoise))).unwrap_or_default();
            if settings.get("autoPrompt").and_then(Value::as_bool).unwrap_or(true) {
                format!("automatic prompt{denoise}")
            } else {
                format!("\"{}\"{denoise}", text("prompt"))
            }
        }
        ToolKind::RemoveBackground | ToolKind::FaceSwap | ToolKind::ImageToPrompt => String::new(),
    }
}

/// Where a folder's results go and what happens to originals, in words.
fn describe_delivery(folder: &WatchFolder) -> String {
    let output = folder.output_folder.trim();
    let results = match (folder.to_library || output.is_empty(), output.is_empty()) {
        (true, true) => "Results go into the library".to_owned(),
        (true, false) => format!("Results go into the library and {output} as {}", sample_name(folder.tool, folder.template())),
        (false, _) => format!("Results go only into {output} as {}", sample_name(folder.tool, folder.template())),
    };
    let original = match folder.original {
        WatchOriginal::Leave => "originals stay".to_owned(),
        WatchOriginal::Processed => format!("originals move to {}", WatchFolder::PROCESSED),
        WatchOriginal::RecycleBin => "originals go to the recycle bin".to_owned(),
    };
    format!("{results}; {original}.")
}

/// The name a picture `photo.png` would get in the output folder.
fn sample_name(tool: ToolKind, template: &str) -> String {
    let (date, time) = superimage_library::local_date_time(superimage_core::now_millis());
    let fields = NameFields {
        name: "photo".into(),
        tool: naming::tool_name(tool_kind(tool)).to_owned(),
        model: tool.label().to_owned(),
        date,
        time,
        id: "128".into(),
        width: 2048,
        height: 2048,
        ..NameFields::default()
    };
    naming::file_name(template, &fields, 1, 1, "png")
}

fn watch_view(app: &mut App, ui: &mut Ui, t: &Tokens) {
    ui.horizontal(|ui| {
        icons::show(ui, Icon::Folder, t.size.icon_md, t.text.muted);
        widgets::page_title(ui, "Watch folders");
        widgets::info(ui, WATCH_HELP);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if app.tools.watch.is_none() && widgets::icon_text_button(ui, Icon::Add, "Add watch folder…", Variant::Secondary).clicked() {
                app.tools.watch = Some(WatchDraft::default());
            }
        });
    });
    widgets::muted(
        ui,
        "New pictures that appear in a watched folder go through its tool by themselves. Each one costs the tool's price; results go into the library, a folder of your choice, or both.",
    );
    ui.add_space(t.space.section);
    let folders = app.session.settings().watch_folders.clone();
    let editing = app.tools.watch.as_ref().and_then(|draft| draft.id.clone());
    if app.tools.watch.as_ref().is_some_and(|draft| draft.id.is_none()) {
        watch_form(app, ui, t);
        ui.add_space(t.space.section);
    }
    if folders.is_empty() && app.tools.watch.is_none() {
        if widgets::empty_state(
            ui,
            Icon::Folder,
            "No folder is watched yet",
            "Add a folder, for example the one your camera or scanner saves into, and every new picture is upscaled (or edited) by itself.",
            Some("Add a watch folder"),
        ) {
            app.tools.watch = Some(WatchDraft::default());
        }
        return;
    }
    for folder in &folders {
        if editing.as_deref() == Some(folder.id.as_str()) {
            watch_form(app, ui, t);
        } else {
            watch_row(app, ui, t, folder);
        }
        ui.add_space(t.space.stack);
    }
}

fn watch_row(app: &mut App, ui: &mut Ui, t: &Tokens, folder: &WatchFolder) {
    widgets::card_frame(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            icons::show(ui, Icon::Folder, t.size.icon_md, if folder.enabled { t.text.normal } else { t.text.faint });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::icon_button(ui, Icon::Trash, &format!("Stop watching {}", folder.path), t.size.control_md, false).clicked() {
                    app.run(c::WATCH_REMOVE, json!({"id": folder.id}));
                }
                if widgets::icon_button(ui, Icon::Pen, &format!("Change watch folder {}", folder.path), t.size.control_md, false).clicked() {
                    app.tools.watch = Some(WatchDraft::of(folder));
                }
                let mut on = folder.enabled;
                let response = widgets::toggle(ui, &mut on, "Active");
                response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, on, format!("Watch {}", folder.path)));
                let response = response.on_hover_text("Off: the folder stays in the list but is not watched.");
                if response.changed() {
                    app.run(c::WATCH_UPDATE, json!({"id": folder.id, "enabled": on}));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    // The whole path, wrapped and selectable: nothing hides behind a tooltip.
                    ui.add(egui::Label::new(RichText::new(&folder.path).size(t.font.body).family(theme::semibold())).selectable(true).wrap());
                });
            });
        });
        ui.add_space(t.space.tight);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = t.space.inline;
            let settings = describe_settings(folder.tool, &folder.settings);
            let tool = if settings.is_empty() {
                format!("{} · {}", folder.tool.label(), price(folder.tool))
            } else {
                format!("{} · {settings} · {}", folder.tool.label(), price(folder.tool))
            };
            widgets::badge(ui, folder.tool.label(), t.accent.text);
            ui.label(RichText::new(tool).size(t.font.label).color(t.text.muted));
            if folder.subfolders {
                widgets::badge(ui, "Subfolders", t.text.muted);
            }
            if folder.poll {
                widgets::badge(ui, &format!("Network · {} s", folder.poll_interval()), t.text.muted);
            }
            if !folder.enabled {
                widgets::badge(ui, "Paused", t.status.warn.fg);
            }
        });
        ui.add(egui::Label::new(RichText::new(describe_delivery(folder)).size(t.font.label).color(t.text.faint)).selectable(true).wrap());
    });
}

/// The add-or-change form; a row of the list while a folder is being changed.
fn watch_form(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let Some(mut draft) = app.tools.watch.clone() else { return };
    let mut keep = true;
    let editing = draft.id.is_some();
    widgets::card_frame(t).inner_margin(Margin::same(t.space.pad_panel as i8)).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(if editing { "Change watch folder" } else { "Add a watch folder" }).family(theme::semibold()).size(t.font.title));
        ui.add_space(t.space.item);

        widgets::section(ui, "Watch", None);
        widgets::row(ui, "Folder", Some("New pictures that appear in this folder are processed. Pictures already in it are left alone."), |ui, _| {
            widgets::text_field(ui, &mut draft.path, "Folder to watch", PATH_FIELD.min(ui.available_width() - FIELD_BUTTON_ROOM).max(FIELD_MIN));
            if named(ui, Some(Icon::Folder), "Choose…", "Choose the folder to watch…", Variant::Secondary).clicked()
                && let Some(folder) = app.platform.pick_folder.as_ref().and_then(|pick| pick())
            {
                draft.path = folder.to_string_lossy().into_owned();
            }
        });
        widgets::row(ui, "", None, |ui, _| {
            widgets::toggle(ui, &mut draft.subfolders, "Include subfolders");
            widgets::info(ui, SUBFOLDERS_HELP);
            ui.add_space(t.space.section);
            widgets::toggle(ui, &mut draft.poll, "Network drive");
            widgets::info(ui, POLL_HELP);
        });
        if draft.poll {
            widgets::row(
                ui,
                "Look every",
                Some("How often the app lists a network folder. Shorter finds pictures sooner; longer puts less load on the share."),
                |ui, _| {
                    for secs in POLL_CHOICES {
                        if named_chip(ui, &format!("{secs} s"), &format!("Look every {secs} seconds"), draft.poll_secs == secs).clicked() {
                            draft.poll_secs = secs;
                        }
                    }
                },
            );
        }

        widgets::section(ui, "Tool", None);
        widgets::row(ui, "Tool", Some("Face swap and image to prompt need you, so they cannot run on their own."), |ui, _| {
            let options: Vec<(ToolKind, String)> = WATCH_TOOLS.iter().map(|tool| (*tool, format!("{} · {}", tool.label(), price(*tool)))).collect();
            if let Some(tool) = widgets::dropdown(ui, "watch-tool", "Tool for the folder", &draft.tool, &options, DROPDOWN_WIDTH) {
                draft.tool = tool;
            }
        });
        settings_form(ui, t, draft.tool, &mut draft.form, "watch");

        widgets::section(ui, "Results", Some(RESULTS_HELP));
        widgets::row(ui, "Save in", None, |ui, _| {
            for results in Results::ALL {
                if named_chip(ui, results.label(), &format!("Results: {}", results.label().to_lowercase()), draft.results == results).clicked() {
                    draft.results = results;
                }
            }
        });
        if draft.results != Results::Library {
            widgets::row(
                ui,
                "Output",
                Some("The output folder: each result is saved here as a file. It must not be the watched folder itself; a subfolder of it is fine."),
                |ui, _| {
                    widgets::text_field(
                        ui,
                        &mut draft.output,
                        "Output folder",
                        PATH_FIELD.min(ui.available_width() - FIELD_BUTTON_ROOM).max(FIELD_MIN),
                    );
                    if named(ui, Some(Icon::Folder), "Choose…", "Choose the output folder…", Variant::Secondary).clicked()
                        && let Some(folder) = app.platform.pick_folder.as_ref().and_then(|pick| pick())
                    {
                        draft.output = folder.to_string_lossy().into_owned();
                    }
                },
            );
            widgets::row(ui, "File names", Some(NAMES_HELP), |ui, _| {
                for naming in Naming::ALL {
                    if named_chip(ui, naming.label(), &format!("File names: {}", naming.label().to_lowercase()), draft.naming == naming).clicked()
                        && draft.naming != naming
                    {
                        // Keep what the names look like when switching how they are written.
                        let template = draft.template();
                        draft.naming = naming;
                        draft.name_text = match naming {
                            Naming::Template => template,
                            Naming::Suffix | Naming::Prefix => Naming::of(&template).1.replace("{name}", ""),
                        };
                    }
                }
            });
            widgets::row(ui, "", None, |ui, _| {
                let label = match draft.naming {
                    Naming::Suffix => "Text after the name",
                    Naming::Prefix => "Text before the name",
                    Naming::Template => "File-name template",
                };
                widgets::text_field(ui, &mut draft.name_text, label, NAME_FIELD);
                let placeholders: String =
                    naming::PLACEHOLDERS.iter().map(|(placeholder, meaning)| format!("{placeholder}: {meaning}")).collect::<Vec<_>>().join("\n");
                widgets::info(ui, &format!("Placeholders you can use:\n{placeholders}"));
            });
            widgets::row(ui, "", None, |ui, _| {
                let sample = sample_name(draft.tool, &draft.template());
                widgets::faint(ui, "photo.png →");
                ui.label(RichText::new(sample).family(FontFamily::Monospace).size(t.font.mono).color(t.text.normal));
            });
        }

        widgets::section(ui, "The original", Some(ORIGINAL_HELP));
        widgets::row(ui, "Afterwards", None, |ui, _| {
            for original in WatchOriginal::ALL {
                if named_chip(ui, original.label(), &format!("Original: {}", original.label().to_lowercase()), draft.original == original).clicked() {
                    draft.original = original;
                }
            }
        });

        ui.add_space(t.space.section);
        let why = draft.missing();
        ui.horizontal(|ui| {
            let label = if editing { "Save changes" } else { "Start watching" };
            let response =
                ui.add_enabled_ui(why.is_none(), |ui| widgets::button_full(ui, Some(Icon::Eye), label, Variant::Primary, t.size.dialog_button)).inner;
            let response = match why {
                Some(why) => response.on_disabled_hover_text(why),
                None => response.on_hover_text(format!("Each new picture costs {}.", price(draft.tool))),
            };
            if response.clicked() {
                let command = if editing { c::WATCH_UPDATE } else { c::WATCH_ADD };
                if app.run(command, draft.params()).is_some() {
                    let text = format!("{} → {}", draft.path.trim(), draft.tool.label());
                    app.toast(NoticeKind::Success, if editing { "Watch folder changed" } else { "Watching" }, text);
                    keep = false;
                }
            }
            let cancel = widgets::button(ui, "Cancel", Variant::Ghost);
            if widgets::named(cancel, "Cancel the watch folder form").clicked() {
                keep = false;
            }
            if let Some(why) = why {
                widgets::fitted(ui, why, FontId::new(t.font.caption, FontFamily::Proportional), t.text.faint);
            }
        });
    });
    // The form may have been closed meanwhile (another folder's Edit replaced it).
    if app.tools.watch.as_ref().is_some_and(|open| open.id == draft.id) {
        app.tools.watch = keep.then_some(draft);
    }
}

// --- Snippets ------------------------------------------------------------------------------------

fn snippets_view(app: &mut App, ui: &mut Ui, t: &Tokens) {
    ui.horizontal(|ui| {
        icons::show(ui, Icon::Tag, t.size.icon_md, t.text.muted);
        widgets::page_title(ui, "Snippets");
        widgets::info(ui, SNIPPET_HELP);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let adding = app.tools.snippet.as_ref().is_some_and(|draft| draft.id.is_none());
            if !adding && widgets::icon_text_button(ui, Icon::Add, "New snippet…", Variant::Secondary).clicked() {
                let category = app.session.workspace().snippet_categories().first().cloned().unwrap_or_default();
                app.tools.snippet = Some(SnippetDraft { category, ..SnippetDraft::default() });
            }
        });
    });
    widgets::muted(ui, "Pieces of prompt text you insert with a click on the Create page.");
    ui.add_space(t.space.item);
    if app.tools.snippet.as_ref().is_some_and(|draft| draft.id.is_none()) {
        snippet_form(app, ui, t);
        ui.add_space(t.space.item);
    }
    let snippets = app.session.workspace().snippets.clone();
    let categories = app.session.workspace().snippet_categories();
    if snippets.is_empty() {
        widgets::faint(ui, "No snippets yet.");
    }
    for category in categories {
        widgets::section(ui, &category, None);
        for snippet in snippets.iter().filter(|snippet| snippet.category == category) {
            if app.tools.snippet.as_ref().is_some_and(|draft| draft.id == Some(snippet.id)) {
                snippet_form(app, ui, t);
            } else {
                snippet_row(app, ui, t, snippet);
            }
            ui.add_space(t.space.tight);
        }
    }
}

fn snippet_row(app: &mut App, ui: &mut Ui, t: &Tokens, snippet: &Snippet) {
    let name = format!("{} / {}", snippet.category, snippet.name);
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(NAME_COLUMN, t.size.control_md), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(NAME_COLUMN);
            let galley = widgets::elided(ui, &snippet.name, FontId::new(t.font.body, theme::semibold()), t.text.normal, NAME_COLUMN);
            let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
            ui.painter().galley(rect.min, galley, t.text.normal);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &snippet.name));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::icon_button(ui, Icon::Trash, &format!("Delete snippet {name}"), t.size.control_md, false).clicked()
                && app.run(c::SNIPPET_DELETE, json!({"id": snippet.id})).is_some()
            {
                app.toast(NoticeKind::Info, "Snippet deleted", "Undo (Ctrl+Z) brings it back.");
            }
            if widgets::icon_button(ui, Icon::Pen, &format!("Edit snippet {name}"), t.size.control_md, false).clicked() {
                app.tools.snippet = Some(SnippetDraft {
                    id: Some(snippet.id),
                    category: snippet.category.clone(),
                    name: snippet.name.clone(),
                    text: snippet.text.clone(),
                    negative: snippet.negative,
                });
            }
            if snippet.negative {
                widgets::badge(ui, "Negative", t.text.muted).on_hover_text("Goes into the negative prompt");
            }
            let width = ui.available_width();
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let galley = widgets::elided(ui, &snippet.text, FontId::new(t.font.label, FontFamily::Proportional), t.text.muted, width);
                let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
                ui.painter().galley(rect.min, galley, t.text.muted);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &snippet.text));
                response.on_hover_text(&snippet.text);
            });
        });
    });
}

/// The form of the snippet being written or edited.
fn snippet_form(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let Some(mut draft) = app.tools.snippet.clone() else { return };
    let editing = draft.id.is_some();
    let mut close = false;
    widgets::card_frame(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(if editing { "Edit snippet" } else { "New snippet" }).family(theme::semibold()).size(t.font.title));
        ui.add_space(t.space.stack);
        ui.horizontal(|ui| {
            widgets::text_field(ui, &mut draft.category, "Snippet category", NAME_COLUMN);
            widgets::text_field(ui, &mut draft.name, "Snippet name", ui.available_width());
        });
        widgets::text_area(ui, &mut draft.text, "Snippet text", 2, egui::Id::unique(("tools-snippet-text", draft.id)));
        ui.horizontal(|ui| {
            widgets::toggle(ui, &mut draft.negative, "Negative snippet");
            widgets::info(ui, "A negative snippet is added to the negative prompt (what to avoid) instead of the prompt.");
        });
        ui.add_space(t.space.stack);
        ui.horizontal(|ui| {
            let ready = !draft.text.trim().is_empty();
            let label = if editing { "Save snippet" } else { "Add snippet" };
            let response = ui
                .add_enabled_ui(ready, |ui| widgets::icon_text_button(ui, Icon::Check, label, Variant::Accent))
                .inner
                .on_disabled_hover_text("Write the text first.");
            if response.clicked() {
                let fields =
                    json!({"category": draft.category.trim(), "name": draft.name.trim(), "text": draft.text.trim(), "negative": draft.negative});
                let done = match draft.id {
                    Some(id) => {
                        let mut params = fields;
                        params["id"] = json!(id);
                        app.run(c::SNIPPET_UPDATE, params).is_some()
                    }
                    None => app.run(c::SNIPPET_ADD, fields).is_some(),
                };
                if done {
                    close = true;
                }
            }
            if widgets::button(ui, "Cancel", Variant::Ghost).clicked() {
                close = true;
            }
            if !editing {
                widgets::fitted(
                    ui,
                    "Without a category it goes into Mine; without a name, the text names it.",
                    FontId::new(t.font.caption, FontFamily::Proportional),
                    t.text.faint,
                );
            }
        });
    });
    app.tools.snippet = if close { None } else { Some(draft) };
}

// --- Wildcard lists ------------------------------------------------------------------------------

fn wildcards_view(app: &mut App, ui: &mut Ui, t: &Tokens) {
    ui.horizontal(|ui| {
        icons::show(ui, Icon::Dice, t.size.icon_md, t.text.muted);
        widgets::page_title(ui, "Wildcard lists");
        widgets::info(ui, WILDCARD_HELP);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let adding = app.tools.list.as_ref().is_some_and(|draft| draft.original.is_none());
            if !adding && widgets::icon_text_button(ui, Icon::Add, "New list…", Variant::Secondary).clicked() {
                app.tools.list = Some(ListDraft::default());
            }
        });
    });
    widgets::muted(
        ui,
        "Vary your pictures without writing every prompt yourself: a list name in the prompt picks a different word for each picture.",
    );
    ui.add_space(t.space.section);
    // On a wide window, how it works and the preview on the left, the lists beside them.
    if wide(ui) {
        two_columns(ui, |ui, column| {
            if column == 0 {
                wildcards_learn(app, ui, t);
            } else {
                wildcards_lists(app, ui, t);
            }
        });
    } else {
        wildcards_learn(app, ui, t);
        ui.add_space(t.space.section);
        wildcards_lists(app, ui, t);
    }
}

/// A new list's form, how lists work, and the Create prompt with its preview.
fn wildcards_learn(app: &mut App, ui: &mut Ui, t: &Tokens) {
    // A new list's form opens where "New list…" was pressed, not below the fold.
    if app.tools.list.as_ref().is_some_and(|draft| draft.original.is_none()) {
        list_form(app, ui, t);
        ui.add_space(t.space.section);
    }
    explanation(ui, t);
    ui.add_space(t.space.section);
    try_it(app, ui, t);
}

/// The user's lists and the starter lists.
fn wildcards_lists(app: &mut App, ui: &mut Ui, t: &Tokens) {
    your_lists(app, ui, t);
    ui.add_space(t.space.section);
    starter_lists(app, ui, t);
}

/// How a list works, with an example: the list, the prompt, the pictures.
fn explanation(ui: &mut Ui, t: &Tokens) {
    widgets::card_frame(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new("How it works").family(theme::semibold()).size(t.font.body).color(t.text.normal));
        ui.add_space(t.space.stack);
        // One centred row per step, so the step's label and its example share a line.
        let line = |ui: &mut Ui, label: &str, add: &dyn Fn(&mut Ui)| {
            ui.horizontal(|ui| {
                ui.allocate_ui_with_layout(vec2(EXAMPLE_LABEL, t.size.control_sm), Layout::left_to_right(Align::Center), |ui| {
                    ui.set_min_width(EXAMPLE_LABEL);
                    widgets::faint(ui, label);
                });
                add(ui);
            });
        };
        line(ui, "1. A list", &|ui| {
            ui.label(RichText::new("colors").family(FontFamily::Monospace).size(t.font.mono).color(t.accent.text));
            widgets::muted(ui, "red, blue, gold");
        });
        line(ui, "2. A prompt", &|ui| {
            let mut job = egui::text::LayoutJob::default();
            let body = egui::TextFormat { font_id: FontId::new(t.font.body, FontFamily::Proportional), color: t.text.normal, ..Default::default() };
            let list = egui::TextFormat { font_id: FontId::new(t.font.mono, FontFamily::Monospace), color: t.accent.text, ..Default::default() };
            job.append("a ", 0.0, body.clone());
            job.append("__colors__", 0.0, list);
            job.append(" vintage car", 0.0, body);
            ui.label(job);
        });
        line(ui, "3. Pictures", &|ui| {
            for color in ["red", "blue", "gold"] {
                example_tag(ui, t, &format!("a {color} vintage car"));
            }
        });
        ui.add_space(t.space.stack);
        widgets::faint(
            ui,
            "Each picture gets one word from the list. In Batch mode on the Create page you get every combination (or a random sample); a single picture draws one at random. {red|blue|gold} written in the prompt works the same without a list.",
        );
    });
}

/// One example picture's prompt in a quiet outlined tag (sentence case, not a status badge).
fn example_tag(ui: &mut Ui, t: &Tokens, text: &str) {
    Frame::new()
        .stroke(t.hairline())
        .corner_radius(CornerRadius::same(t.radius.control))
        .inner_margin(Margin::symmetric(t.space.pad_control as i8, t.space.tight as i8))
        .show(ui, |ui| ui.label(RichText::new(text).size(t.font.label).color(t.text.normal)));
}

/// The Create prompt, editable, and what the next prompts could look like.
fn try_it(app: &mut App, ui: &mut Ui, t: &Tokens) {
    widgets::section(
        ui,
        "Try it with your prompt",
        Some("This is the prompt of the Create page: changes here are changes there. Insert a list below with one click and see what it does."),
    );
    let mut prompt = app.session.draft().prompt.clone();
    let response = widgets::text_area(ui, &mut prompt, "The Create prompt", 2, egui::Id::unique("tools-wildcard-prompt"));
    if response.gained_focus() {
        app.session.begin_gesture("Edit prompt");
    }
    if response.changed() {
        app.run(c::DRAFT_SET, json!({"prompt": prompt}));
    }
    if response.lost_focus() {
        app.session.commit_gesture();
    }
    let lists = app.session.workspace().wildcards.clone();
    let uses_lists = wildcards::has_variations(&prompt);
    let sample = if uses_lists { prompt.clone() } else { EXAMPLE_PROMPT.to_owned() };
    ui.add_space(t.space.stack);
    widgets::card_frame(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let heading = if uses_lists {
                format!("Your next {PREVIEW_PROMPTS} prompts could look like this…")
            } else {
                "Your prompt uses no list yet. With one, it could look like this…".to_owned()
            };
            ui.label(RichText::new(heading).family(theme::semibold()).size(t.font.label).color(t.text.normal));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if named(ui, Some(Icon::Dice), "Shuffle", "Shuffle the preview", Variant::Ghost)
                    .on_hover_text("Draws other words from the lists")
                    .clicked()
                {
                    let seed = app.tools.preview_seed;
                    app.tools.preview_seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                }
            });
        });
        if !uses_lists {
            ui.horizontal_wrapped(|ui| {
                widgets::faint(ui, "Example:");
                ui.label(RichText::new(EXAMPLE_PROMPT).family(FontFamily::Monospace).size(t.font.mono).color(t.text.muted));
            });
        }
        ui.add_space(t.space.stack);
        match wildcards::expand_random(&sample, &lists, PREVIEW_PROMPTS, app.tools.preview_seed) {
            Ok(prompts) => {
                for (number, prompt) in prompts.iter().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        widgets::mono(ui, format!("{}.", number + 1));
                        ui.add(egui::Label::new(RichText::new(prompt).size(t.font.body).color(t.text.normal)).selectable(true).wrap());
                    });
                }
                if uses_lists && let Ok(total) = wildcards::combinations(&sample, &lists) {
                    ui.add_space(t.space.stack);
                    let note = if total == 1 {
                        "Only one combination: every picture gets the same prompt.".to_owned()
                    } else {
                        format!("{total} combinations. Batch mode on the Create page can make every one, or a random sample.")
                    };
                    widgets::faint(ui, note);
                }
            }
            Err(error) => {
                let text = error.to_string();
                let advice = match error {
                    wildcards::WildcardError::UnknownList(_) => " Add it below, or check the spelling.",
                    _ => "",
                };
                ui.label(RichText::new(format!("{}{advice}", capitalised(&text))).size(t.font.label).color(t.status.warn.fg));
            }
        }
    });
}

fn capitalised(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Appends `__name__` to the Create prompt.
fn insert_list(app: &mut App, name: &str) {
    let prompt = app.session.draft().prompt.trim_end().trim_end_matches(',').to_owned();
    let token = format!("__{name}__");
    let prompt = if prompt.trim().is_empty() { token } else { format!("{prompt}, {token}") };
    app.run(c::DRAFT_SET, json!({"prompt": prompt}));
}

/// The lists the user has, each with Insert, Edit and Delete.
fn your_lists(app: &mut App, ui: &mut Ui, t: &Tokens) {
    widgets::section(ui, "Your lists", Some("Insert puts the list's name into the Create prompt. Edit changes its words: one per line."));
    let lists = app.session.workspace().wildcards.clone();
    if lists.is_empty() {
        widgets::faint(ui, "No lists yet. Adopt a starter list below, or make a new one.");
    }
    for list in &lists {
        if app.tools.list.as_ref().is_some_and(|draft| draft.original.as_deref() == Some(list.name.as_str())) {
            list_form(app, ui, t);
        } else {
            list_row(app, ui, t, list);
        }
        ui.add_space(t.space.tight);
    }
}

fn list_row(app: &mut App, ui: &mut Ui, t: &Tokens, list: &WildcardList) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(vec2(NAME_COLUMN, t.size.control_md), Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(NAME_COLUMN);
            let galley =
                widgets::elided(ui, &format!("__{}__", list.name), FontId::new(t.font.mono, FontFamily::Monospace), t.accent.text, NAME_COLUMN);
            let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::hover());
            ui.painter().galley(rect.min, galley, t.accent.text);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, format!("List {}", list.name)));
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if widgets::icon_button(ui, Icon::Trash, &format!("Delete list {}", list.name), t.size.control_md, false).clicked()
                && app.run(c::WILDCARD_DELETE, json!({"name": list.name})).is_some()
            {
                app.toast(NoticeKind::Info, "List deleted", "Undo (Ctrl+Z) brings it back.");
            }
            if widgets::icon_button(ui, Icon::Pen, &format!("Edit list {}", list.name), t.size.control_md, false).clicked() {
                app.tools.list = Some(ListDraft { original: Some(list.name.clone()), name: list.name.clone(), values: list.values.join("\n") });
            }
            if named(ui, Some(Icon::Add), "Insert", &format!("Insert __{}__ into the prompt", list.name), Variant::Secondary)
                .on_hover_text("Adds the list to the end of the Create prompt")
                .clicked()
            {
                insert_list(app, &list.name);
            }
            widgets::faint(ui, format!("{} values", list.values.len()));
            // Cut words end a clear gap before the count, not touching it.
            let width = (ui.available_width() - t.space.section).max(0.0);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                let joined = list.values.join(", ");
                // The words are cut to the row; a click opens the list's form, which shows them all.
                let galley = widgets::elided(ui, &joined, FontId::new(t.font.label, FontFamily::Proportional), t.text.muted, width);
                let (rect, response) = ui.allocate_exact_size(galley.size(), Sense::click());
                let ink = if response.hovered() { t.text.normal } else { t.text.muted };
                ui.painter().galley_with_override_text_color(rect.min, galley, ink);
                let name = format!("Show every value of {}", list.name);
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
                if response.on_hover_text("Click to see and change every value").clicked() {
                    app.tools.list = Some(ListDraft { original: Some(list.name.clone()), name: list.name.clone(), values: list.values.join("\n") });
                }
            });
        });
    });
}

/// Ready-made lists to adopt with one click.
fn starter_lists(app: &mut App, ui: &mut Ui, t: &Tokens) {
    widgets::section(
        ui,
        "Starter lists",
        Some("Ready-made lists to start from. Adopting one adds it to your lists, where you can change its words."),
    );
    let lists = app.session.workspace().wildcards.clone();
    let width = ui.available_width();
    let columns = if width > 2.0 * STARTER_CARD_MIN { 2 } else { 1 };
    let card_width = (width - t.space.item * (columns as f32 - 1.0)) / columns as f32;
    for row in STARTER_LISTS.chunks(columns) {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = t.space.item;
            for (name, title, values) in row {
                ui.allocate_ui_with_layout(vec2(card_width, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(card_width);
                    starter_card(app, ui, t, &lists, name, title, values);
                });
            }
        });
        ui.add_space(t.space.item);
    }
}

fn starter_card(app: &mut App, ui: &mut Ui, t: &Tokens, lists: &[WildcardList], name: &str, title: &str, values: &[&str]) {
    let adopted = lists.iter().any(|list| list.name.eq_ignore_ascii_case(name));
    widgets::card_frame(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).family(theme::semibold()).size(t.font.body).color(t.text.normal));
            ui.label(RichText::new(format!("__{name}__")).family(FontFamily::Monospace).size(t.font.mono).color(t.accent.text));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if adopted {
                    if named(ui, Some(Icon::Add), "Insert", &format!("Insert starter list {name} into the prompt"), Variant::Ghost).clicked() {
                        insert_list(app, name);
                    }
                    widgets::badge(ui, "Added", t.status.good.fg);
                } else if named(ui, Some(Icon::Add), "Add", &format!("Add starter list {name}"), Variant::Secondary)
                    .on_hover_text("Adds it to your lists")
                    .clicked()
                    && app.run(c::WILDCARD_SET, json!({"name": name, "values": values})).is_some()
                {
                    app.toast(NoticeKind::Success, "List added", format!("Write __{name}__ in a prompt, or press Insert."));
                }
            });
        });
        ui.add(egui::Label::new(RichText::new(values.join(", ")).size(t.font.label).color(t.text.muted)).wrap());
    });
}

/// The form of the list being written or edited.
fn list_form(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let Some(mut draft) = app.tools.list.clone() else { return };
    let editing = draft.original.is_some();
    let mut close = false;
    widgets::card_frame(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.label(RichText::new(if editing { "Edit list" } else { "New list" }).family(theme::semibold()).size(t.font.title));
        ui.add_space(t.space.stack);
        // The name as the engine stores it (it drops anything but letters, digits, - and _).
        let mut name = String::new();
        ui.horizontal(|ui| {
            widgets::text_field(ui, &mut draft.name, "List name", LIST_NAME_FIELD);
            name = draft.name.trim().chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect();
            if !name.is_empty() {
                widgets::faint(ui, format!("In a prompt: __{name}__"));
            } else {
                widgets::faint(ui, "Letters, digits, - and _");
            }
        });
        // Saving under another list's name would replace that list's values.
        let renamed = draft.original.as_ref().is_none_or(|original| !original.eq_ignore_ascii_case(&name));
        let taken = renamed && app.session.workspace().wildcards.iter().any(|list| list.name.eq_ignore_ascii_case(&name));
        widgets::text_area(ui, &mut draft.values, "List values, one per line", 4, egui::Id::unique(("tools-list-values", draft.original.clone())));
        ui.add_space(t.space.stack);
        ui.horizontal(|ui| {
            let count = draft.values.lines().filter(|line| !line.trim().is_empty()).count();
            let ready = !name.is_empty() && count > 0 && !taken;
            let why = if taken { format!("There is already a list named __{name}__.") } else { "Give it a name and at least one value.".to_owned() };
            let response = ui
                .add_enabled_ui(ready, |ui| widgets::icon_text_button(ui, Icon::Check, "Save list", Variant::Accent))
                .inner
                .on_disabled_hover_text(why);
            if let Some(saved) = response.clicked().then(|| app.run(c::WILDCARD_SET, json!({"name": name, "values": draft.values}))).flatten() {
                // Renamed: the old list goes, judged by the name the engine really stored.
                let stored = saved["name"].as_str().unwrap_or(&name).to_owned();
                if let Some(original) = &draft.original
                    && !original.eq_ignore_ascii_case(&stored)
                {
                    app.run(c::WILDCARD_DELETE, json!({"name": original}));
                }
                close = true;
            }
            if taken {
                ui.label(RichText::new(format!("__{name}__ already exists")).size(t.font.caption).color(t.status.warn.fg));
            }
            if widgets::button(ui, "Cancel", Variant::Ghost).clicked() {
                close = true;
            }
            widgets::faint(ui, crate::widgets::count(count, "value", "values"));
        });
    });
    app.tools.list = if close { None } else { Some(draft) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suffix_and_prefix_round_trip_through_the_template() {
        for template in ["{name}_{tool}", "web-{name}", "{date}_{n}_{name}_x", "{name}"] {
            let (naming, text) = Naming::of(template);
            assert_eq!(naming.template(&text), template, "{template} as {naming:?}");
        }
        assert_eq!(Naming::of("{name}_{tool}").0, Naming::Suffix);
        assert_eq!(Naming::of("web-{name}").0, Naming::Prefix);
        assert_eq!(Naming::of("{date}_{name}_{name}").0, Naming::Template, "two names are no suffix");
    }

    #[test]
    fn a_folder_form_sends_what_the_folder_holds() {
        let folder = WatchFolder {
            id: "w1".into(),
            path: "/in".into(),
            output_folder: "/out".into(),
            to_library: false,
            name_template: "web-{name}".into(),
            original: WatchOriginal::Processed,
            subfolders: true,
            poll: true,
            poll_secs: 10,
            ..WatchFolder::default()
        };
        let params = WatchDraft::of(&folder).params();
        assert_eq!(params["id"], "w1");
        assert_eq!(params["output"], "/out");
        assert_eq!(params["library"], false);
        assert_eq!(params["template"], "web-{name}");
        assert_eq!(params["original"], "processed");
        assert_eq!((params["subfolders"].as_bool(), params["poll"].as_bool(), params["pollSecs"].as_u64()), (Some(true), Some(true), Some(10)));
    }

    #[test]
    fn library_only_results_send_no_output_folder() {
        let draft = WatchDraft { path: "/in".into(), output: "/left/over".into(), results: Results::Library, ..WatchDraft::default() };
        assert_eq!(draft.params()["output"], "", "the folder typed before switching to Library is not used");
        assert_eq!(draft.missing(), None);
        let folder_only = WatchDraft { results: Results::Folder, output: String::new(), ..draft };
        assert!(folder_only.missing().is_some(), "a folder-only result needs a folder");
    }
}
