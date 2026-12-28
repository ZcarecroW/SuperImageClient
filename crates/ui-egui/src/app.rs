//! The app: the engine session, the saved interface state, and the frame.
//!
//! Layout (Studio look): an app-drawn title bar with balances and quick actions, a navigation
//! rail on the left, the page in the middle, an optional Claude chat on the right, and a quiet
//! status bar. Panels never change data themselves: they call [`App::run`] with a command id.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use egui::{Align, Align2, CornerRadius, Frame, Layout, Margin, RichText, Stroke, Ui, vec2};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use superimage_automation::{ControlReply, ControlRequest};
use superimage_core::ImageId;
use superimage_core::cost::amount;
use superimage_engine::commands as c;
use superimage_engine::{CommandError, NoticeKind, Session, TaskId};

use crate::icons::{self, Icon};
use crate::images::ImageCache;
use crate::pages;
use crate::palette::Palette;
use crate::theme::{self, Appearance, Density, Mode, Tokens};
use crate::widgets::{self, Variant};
use crate::{APP_NAME, menus, window};

const STORAGE_KEY: &str = "ui";
/// Seconds a toast stays.
const TOAST_SECONDS: f64 = 5.0;
/// Most toasts shown at once.
const MAX_TOASTS: usize = 4;
/// Room between the appearance switch's pill and its three buttons.
const APPEARANCE_PAD: f32 = 2.0;
/// Two clicks (or presses of Enter) closer together than this are one double click.
const DOUBLE_CLICK_SECONDS: f64 = 0.4;
/// How often the balance is refreshed while the window is open.
const ACCOUNT_REFRESH: Duration = Duration::from_secs(300);
/// A request that waits this long is worth a word (most answers take well under two seconds).
const SLOW_ANSWER: Duration = Duration::from_secs(8);

/// The pages of the app, in rail order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Page {
    #[default]
    Create,
    Library,
    Models,
    Queue,
    Tools,
    Assistant,
    Stats,
    Settings,
}

impl Page {
    pub const ALL: [Page; 8] = [Page::Create, Page::Library, Page::Models, Page::Queue, Page::Tools, Page::Assistant, Page::Stats, Page::Settings];

    pub fn label(self) -> &'static str {
        match self {
            Page::Create => "Create",
            Page::Library => "Library",
            Page::Models => "Models",
            Page::Queue => "Queue",
            Page::Tools => "Tools",
            Page::Assistant => "Claude",
            Page::Stats => "Usage",
            Page::Settings => "Settings",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Page::Create => Icon::Create,
            Page::Library => Icon::Library,
            Page::Models => Icon::Models,
            Page::Queue => Icon::Queue,
            Page::Tools => Icon::Tools,
            Page::Assistant => Icon::Claude,
            Page::Stats => Icon::Stats,
            Page::Settings => Icon::Settings,
        }
    }

    /// For `ui.show` from automation: "library", "models" …
    pub fn parse(name: &str) -> Option<Page> {
        Page::ALL.into_iter().find(|page| page.label().eq_ignore_ascii_case(name) || format!("{page:?}").eq_ignore_ascii_case(name))
    }
}

/// Interface state that survives restarts. Everything here is a preference, never data.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct UiState {
    pub appearance: Appearance,
    pub density: Density,
    /// Animations off: every transition jumps to its end.
    pub reduced_motion: bool,
    pub page: Page,
    pub show_chat: bool,
    pub show_inspector: bool,
    /// Library and feed thumbnail size, in points.
    pub thumb_size: f32,
    /// The first-run welcome was seen.
    pub welcomed: bool,
    pub chat_with_image: bool,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            appearance: Appearance::System,
            density: Density::Compact,
            reduced_motion: false,
            page: Page::Create,
            show_chat: false,
            show_inspector: true,
            thumb_size: 220.0,
            welcomed: false,
            chat_with_image: false,
        }
    }
}

pub type PickFiles = Box<dyn Fn(bool) -> Vec<PathBuf>>;
pub type PickFolder = Box<dyn Fn() -> Option<PathBuf>>;
pub type PickSave = Box<dyn Fn(&str, &str) -> Option<PathBuf>>;

/// What the platform provides. The desktop binary fills these in; tests leave them empty.
#[derive(Default)]
pub struct Platform {
    /// Asks for image files (`true`: several).
    pub pick_images: Option<PickFiles>,
    pub pick_folder: Option<PickFolder>,
    /// Asks where to save: suggested name, extension.
    pub pick_save: Option<PickSave>,
    /// Desktop notifications, the image clipboard, opening files (off in tests).
    pub desktop: bool,
}

/// A modal question or form.
pub enum Dialog {
    /// Spending above the threshold: run `command` again with `confirm: true` on yes.
    ConfirmSpend {
        command: String,
        params: Value,
        reason: String,
    },
    /// Over the monthly limit: the user may let this one spend through.
    ConfirmOverLimit {
        command: String,
        params: Value,
        reason: String,
    },
    AddProfile {
        name: String,
        key: String,
    },
    ChangeKey {
        profile: String,
        key: String,
    },
    SavePreset {
        name: String,
        scope: superimage_core::workspace::PresetScope,
        description: String,
    },
    ConfirmDelete {
        ids: Vec<ImageId>,
        cloud: bool,
    },
    /// Pictures or videos to delete from the Supermachine gallery (the local library keeps its
    /// copies).
    ConfirmCloudDelete {
        ids: Vec<superimage_core::RemoteId>,
        videos: bool,
    },
    /// A Supermachine folder to delete, asked for by an agent (the Library's folder list has a
    /// dialog of its own).
    ConfirmCloudFolderDelete {
        id: superimage_core::RemoteId,
        name: String,
        delete_images: bool,
    },
    /// One line of text for a command: `param` gets the text.
    Text {
        title: String,
        label: String,
        value: String,
        command: String,
        param: String,
        extra: Value,
    },
    Welcome {
        key: String,
    },
}

/// A key typed into a dialog is checked with Supermachine before it is stored.
#[derive(Default)]
struct KeyCheck {
    task: Option<superimage_engine::TaskId>,
    error: Option<String>,
    /// The key the error is about: typing another key clears the error.
    checked: String,
}

impl Dialog {
    fn typed_key(&self) -> Option<&str> {
        match self {
            Dialog::Welcome { key } | Dialog::AddProfile { key, .. } | Dialog::ChangeKey { key, .. } => Some(key),
            _ => None,
        }
    }

    /// A deletion: the red button, and Enter does not confirm it (that takes a click).
    fn is_destructive(&self) -> bool {
        matches!(
            self,
            Dialog::ConfirmDelete { .. }
                | Dialog::ConfirmCloudDelete { .. }
                | Dialog::ConfirmCloudFolderDelete { .. }
                | Dialog::ConfirmOverLimit { .. }
        )
    }
}

struct Toast {
    kind: NoticeKind,
    title: String,
    body: String,
    expires_at: f64,
}

pub struct App {
    pub session: Session,
    pub ui: UiState,
    pub platform: Platform,
    pub images: ImageCache,
    /// Pictures across pages: the cloud picks, the large view, actions waiting for downloads.
    pub gallery: crate::gallery::State,
    /// The app's cache folder (downloads, cloud pictures fetched for copy and open-with).
    pub cache_dir: PathBuf,
    pub dialog: Option<Dialog>,
    /// The image picker, when open (`gallery::picker`).
    pub picker: Option<crate::gallery::picker::Picker>,
    pub palette: Palette,
    pub create: pages::create::CreatePage,
    pub library: pages::library::LibraryPage,
    pub models: pages::models::ModelsPage,
    pub queue: pages::queue::QueuePage,
    pub tools: pages::tools::ToolsPage,
    pub assistant: pages::assistant::AssistantPage,
    pub stats: pages::stats::StatsPage,
    pub settings: pages::settings::SettingsPage,
    pub chat: pages::chat::ChatPanel,
    pub updater: crate::updater::Updater,
    /// The key dialog's check with Supermachine: running task, or why the key was refused.
    key_check: KeyCheck,
    toasts: Vec<Toast>,
    applied: Option<(Mode, Density, bool)>,
    control: Option<Receiver<ControlRequest>>,
    focused: bool,
    last_account_refresh: Option<Instant>,
    /// Supermachine was not answering in the last frame.
    was_down: bool,
    started: bool,
    frames: FrameStats,
    /// Dropped with the window, see [`App::keep`].
    kept: Vec<Box<dyn std::any::Any>>,
    /// Seconds since the start, as of this frame.
    clock: f64,
    /// A menu was open when this frame began. The Esc that closes it does nothing else: by the time
    /// the page looks at the keys, the menu is closed already.
    pub menu_open: bool,
    /// When the open dialog was first on screen.
    dialog_since: Option<f64>,
    /// The last paid start: when, and what exactly (see [`App::rest_of_a_double_click`]).
    paid: Option<(f64, String, Value)>,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, session: Session, platform: Platform, control: Option<Receiver<ControlRequest>>) -> Self {
        let ui = cc.storage.and_then(|storage| eframe::get_value(storage, STORAGE_KEY)).unwrap_or_default();
        let mut app = Self::headless(&cc.egui_ctx, session, ui);
        app.platform = platform;
        app.control = control;
        // Watch folders report from their own thread: an idle window looks at once.
        let ctx = cc.egui_ctx.clone();
        app.session.set_waker(Box::new(move || ctx.request_repaint()));
        app
    }

    /// The app without the window's platform services: tests and offscreen rendering.
    pub fn headless(ctx: &egui::Context, session: Session, ui: UiState) -> Self {
        let services = session.services();
        let cache_dir = services.data_dir.join("cache");
        let images = ImageCache::new(services.library.clone(), services.api.clone(), cache_dir.clone(), ctx.clone());
        Self {
            session,
            ui,
            platform: Platform::default(),
            images,
            gallery: crate::gallery::State::default(),
            cache_dir,
            dialog: None,
            picker: None,
            palette: Palette::default(),
            create: Default::default(),
            library: Default::default(),
            models: Default::default(),
            queue: Default::default(),
            tools: Default::default(),
            assistant: Default::default(),
            stats: Default::default(),
            settings: Default::default(),
            chat: Default::default(),
            updater: Default::default(),
            key_check: KeyCheck::default(),
            toasts: Vec::new(),
            applied: None,
            control: None,
            frames: FrameStats::default(),
            focused: true,
            last_account_refresh: None,
            was_down: false,
            started: false,
            kept: Vec::new(),
            clock: 0.0,
            menu_open: false,
            dialog_since: None,
            paid: None,
        }
    }

    /// Keeps something that has to live as long as the window (the control server). The app is the
    /// eframe app itself, not something inside a wrapper: a wrapper that does not pass on every hook
    /// (`raw_input_hook`, `save` …) switches off what depends on it without a word.
    pub fn keep(&mut self, what: impl std::any::Any) {
        self.kept.push(Box::new(what));
    }

    // --- Commands ------------------------------------------------------------------------------

    /// Runs an engine command for a panel. A failure becomes a toast; spending above the
    /// threshold opens the confirmation dialog and runs again on yes.
    pub fn run(&mut self, id: &str, params: Value) -> Option<Value> {
        if self.rest_of_a_double_click(id, &params) {
            return None;
        }
        let paid = superimage_engine::find(id).is_some_and(|spec| spec.spends);
        match self.session.execute(id, &params) {
            Ok(answer) => {
                if paid {
                    self.paid = Some((self.clock, id.to_owned(), params));
                }
                Some(answer)
            }
            Err(CommandError::NeedsConfirmation { reason, .. }) => {
                self.dialog = Some(Dialog::ConfirmSpend { command: id.to_owned(), params, reason });
                None
            }
            Err(CommandError::OverMonthlyLimit { reason, .. }) => {
                self.dialog = Some(Dialog::ConfirmOverLimit { command: id.to_owned(), params, reason });
                None
            }
            // Not possible right now (no prompt yet, already paused): a hint, not a red error.
            Err(CommandError::Disabled { why, .. }) => {
                self.toast(NoticeKind::Info, "Not right now", why);
                None
            }
            Err(error) => {
                self.toast(NoticeKind::Error, "Couldn't do that", error.to_string());
                None
            }
        }
    }

    /// Whether this is the second click of a double click on a button that spends: it must not pay
    /// twice, nor cancel the job the first click started ("Retry" becomes "Cancel" in its place).
    fn rest_of_a_double_click(&mut self, id: &str, params: &Value) -> bool {
        let Some((at, started, with)) = &self.paid else { return false };
        if self.clock - at > DOUBLE_CLICK_SECONDS {
            return false;
        }
        if started == id && with == params {
            self.toast(NoticeKind::Info, "Started once", "A double click counts as one. Click again for another one.");
            return true;
        }
        id == c::QUEUE_CANCEL
    }

    /// Runs a command and remembers the task it starts, if any.
    pub fn run_task(&mut self, id: &str, params: Value) -> Option<TaskId> {
        self.run(id, params).and_then(|answer| answer.get("task").and_then(Value::as_u64)).map(TaskId)
    }

    pub fn toast(&mut self, kind: NoticeKind, title: impl Into<String>, body: impl Into<String>) {
        let (title, body) = (title.into(), body.into());
        self.toasts.retain(|toast| !(toast.title == title && toast.body == body));
        self.toasts.push(Toast { kind, title, body, expires_at: -1.0 });
        if self.toasts.len() > MAX_TOASTS {
            self.toasts.remove(0);
        }
    }

    /// Shows `page`. What was typed into the form is one finished step: its field is gone with the
    /// page, and cannot say so itself any more.
    pub fn go(&mut self, page: Page) {
        if self.ui.page != page {
            self.session.commit_gesture();
        }
        self.ui.page = page;
    }

    /// Focuses a library image in the inspector of the current page.
    pub fn focus_image(&mut self, id: ImageId) {
        self.run(c::LIBRARY_SELECT, json!({"ids": [id.0], "focus": id.0}));
        self.ui.show_inspector = true;
    }

    // --- Frame ---------------------------------------------------------------------------------

    /// The part of a frame that is not drawing.
    pub fn step(&mut self, ctx: &egui::Context) {
        let mode = self.ui.appearance.mode(ctx.system_theme());
        if self.applied != Some((mode, self.ui.density, self.ui.reduced_motion)) {
            theme::apply(ctx, mode, self.ui.density, self.ui.reduced_motion);
            self.applied = Some((mode, self.ui.density, self.ui.reduced_motion));
        }
        self.clock = ctx.input(|input| input.time);
        self.menu_open = egui::Popup::is_any_open(ctx);
        if !self.started {
            self.started = true;
            self.first_frame();
        }
        if self.session.pump() {
            ctx.request_repaint();
        }
        // Automatic cloud sync and the cache limit (looks once a second).
        superimage_engine::sync::tick(&mut self.session);
        self.images.pump(ctx);
        let focused = ctx.input(|input| input.viewport().focused.unwrap_or(true));
        // Back in the window: look in the watch folders for what the system did not report.
        if focused && !self.focused && !self.session.settings().watch_folders.is_empty() {
            let _ = self.session.execute(c::WATCH_RESCAN, &Value::Null);
        }
        self.focused = focused;
        if ctx.memory(|memory| memory.focused().is_none()) {
            pages::settings::save_typed(self);
        }
        for notice in self.session.take_notices() {
            self.show_notice(notice);
        }
        crate::updater::tick(self, ctx);
        self.serve_control(ctx);
        self.take_drops_and_pastes(ctx);
        if self.session.in_gesture() {
            let (escape, held) = ctx.input(|input| (input.key_pressed(egui::Key::Escape), input.pointer.any_down()));
            if escape {
                self.session.cancel_gesture();
            } else if !held && ctx.memory(|memory| memory.focused().is_none()) {
                // Its field went off the screen (another page, a closed section): what was typed
                // stays, or a later Escape would take it back unseen.
                self.session.commit_gesture();
            }
        }
        if self.dialog.is_none() && !self.palette.open {
            menus::shortcuts(self, ctx);
        }
        if self.session.has_key() && self.last_account_refresh.is_some_and(|at| at.elapsed() > ACCOUNT_REFRESH) {
            self.last_account_refresh = Some(Instant::now());
            let _ = self.session.execute(c::ACCOUNT_REFRESH, &Value::Null);
        }
        // Supermachine is back: what could not be loaded meanwhile is loaded now.
        let down = self.session.health().outage.is_some();
        if self.was_down && !down && self.session.has_key() {
            let _ = self.session.execute(c::ACCOUNT_REFRESH, &Value::Null);
            self.last_account_refresh = Some(Instant::now());
            if self.session.catalog_is_stale() {
                let _ = self.session.execute(c::MODELS_REFRESH, &Value::Null);
            }
        }
        self.was_down = down;
        // Running jobs and tasks animate; keep frames coming while something is in flight.
        let (pending, _) = self.session.queue_summary();
        if pending > 0 || self.session.tasks().any(|task| task.outcome.is_none()) {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
    }

    fn first_frame(&mut self) {
        if self.session.has_key() {
            let _ = self.session.execute(c::ACCOUNT_REFRESH, &Value::Null);
            self.last_account_refresh = Some(Instant::now());
            if self.session.catalog_is_stale() {
                let _ = self.session.execute(c::MODELS_REFRESH, &Value::Null);
            }
        } else if !self.ui.welcomed && self.dialog.is_none() {
            self.dialog = Some(Dialog::Welcome { key: String::new() });
        }
        if self.session.settings().claude.enabled {
            let _ = self.session.execute(c::CLAUDE_CHECK, &Value::Null);
        }
    }

    fn show_notice(&mut self, notice: superimage_engine::Notice) {
        let settings = &self.session.settings().notifications;
        if notice.desktop && self.platform.desktop && settings.enabled && (!settings.only_in_background || !self.focused) {
            superimage_platform::notify(&notice.title, &notice.body, settings.sound);
        }
        self.toast(notice.kind, notice.title, notice.body);
    }

    /// Answers requests from the control channel (Claude Code through the MCP bridge).
    fn serve_control(&mut self, ctx: &egui::Context) {
        let Some(receiver) = &self.control else { return };
        let requests: Vec<ControlRequest> = receiver.try_iter().collect();
        for request in requests.into_iter().filter(|request| !request.expired()) {
            let reply = self.control_request(ctx, &request.method, &request.params);
            let _ = request.reply.send(reply);
        }
    }

    fn control_request(&mut self, ctx: &egui::Context, method: &str, params: &Value) -> ControlReply {
        let failed = |error: CommandError| (error.code().to_owned(), error.to_string());
        match method {
            "command.run" => {
                let id = params.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
                let inner = params.get("params").cloned().unwrap_or(Value::Null);
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.session.execute(&id, &inner)));
                match result {
                    Ok(result) => result.map_err(failed),
                    Err(_) => Err(("FAILED".into(), format!("{id} stopped unexpectedly"))),
                }
            }
            "command.list" => Ok(superimage_engine::list(&self.session)),
            "session.inspect" => Ok(self.session.inspect()),
            "jobs.get" => {
                let ids: Vec<u64> =
                    params.get("ids").and_then(Value::as_array).map(|ids| ids.iter().filter_map(Value::as_u64).collect()).unwrap_or_default();
                let jobs: Vec<_> = ids.iter().filter_map(|id| self.session.job(superimage_core::JobId(*id))).collect();
                Ok(serde_json::to_value(jobs).unwrap_or_default())
            }
            "task.get" => {
                let id = params.get("id").and_then(Value::as_u64).map(TaskId).unwrap_or_default();
                self.session.task(id).map(|task| serde_json::to_value(task).unwrap_or_default()).ok_or(("NOT_FOUND".into(), "no such task".into()))
            }
            "ui.show" => {
                if let Some(page) = params.get("page").and_then(Value::as_str).and_then(Page::parse) {
                    self.go(page);
                }
                if let Some(id) = params.get("imageId").and_then(Value::as_i64) {
                    if !matches!(self.ui.page, Page::Create | Page::Library) {
                        self.go(Page::Library);
                    }
                    self.focus_image(ImageId(id));
                }
                // A minimised window comes back before it is focused.
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                Ok(json!({"shown": true}))
            }
            "ui.confirmDelete" => self.ask_to_delete(ctx, params),
            other => Err(("UNKNOWN_METHOD".into(), format!("the app has no method {other}"))),
        }
    }

    /// After a confirmed "Run again" or "Retry", the Queue's details show the new job, as they do
    /// when no question was asked.
    fn follow_new_job(&mut self, command: &str, answer: Option<&Value>) {
        if command == c::GENERATE_REQUESTS && answer.is_some() {
            self.assistant.all_queued();
        }
        if command != c::QUEUE_RUN_AGAIN && command != c::QUEUE_RETRY {
            return;
        }
        if let Some(job) = answer.and_then(|answer| answer.get("jobs")).and_then(|jobs| jobs.get(0)).and_then(Value::as_u64) {
            self.queue.select(Some(superimage_core::JobId(job)));
        }
    }

    /// An agent asks to delete from the Supermachine gallery (MCP `run_command`): the window
    /// puts the question to the user, and only their "Delete" runs it. Nothing runs here.
    fn ask_to_delete(&mut self, ctx: &egui::Context, params: &Value) -> ControlReply {
        if self.dialog.is_some() {
            return Err(("BUSY".into(), "Another question is open in the SuperImage Studio window; ask again once the user answered it.".into()));
        }
        let command = params.get("command").and_then(Value::as_str).unwrap_or_default();
        let inner = params.get("params").cloned().unwrap_or(Value::Null);
        let bad = |what: &str| Err(("BAD_PARAM".to_owned(), format!("{command} needs {what}.")));
        let dialog = match command {
            c::CLOUD_DELETE => {
                let ids: Vec<superimage_core::RemoteId> = inner
                    .get("ids")
                    .and_then(Value::as_array)
                    .map(|ids| ids.iter().filter_map(|id| id.as_str().map(|id| superimage_core::RemoteId(id.to_owned()))).collect())
                    .unwrap_or_default();
                if ids.is_empty() {
                    return bad("ids: the remote ids to delete");
                }
                Dialog::ConfirmCloudDelete { ids, videos: inner.get("videos").and_then(Value::as_bool).unwrap_or(false) }
            }
            c::CLOUD_DELETE_FOLDER => {
                let Some(id) = inner.get("id").and_then(Value::as_str).map(|id| superimage_core::RemoteId(id.to_owned())) else {
                    return bad("id: the folder's remote id");
                };
                let name =
                    self.session.cloud().folders.iter().find(|folder| folder.id == id).map_or_else(|| id.0.clone(), |folder| folder.name.clone());
                Dialog::ConfirmCloudFolderDelete { id, name, delete_images: inner.get("deleteImages").and_then(Value::as_bool).unwrap_or(false) }
            }
            c::LIBRARY_DELETE => {
                let ids: Vec<ImageId> = inner
                    .get("ids")
                    .and_then(Value::as_array)
                    .map(|ids| ids.iter().filter_map(Value::as_i64).map(ImageId).collect())
                    .unwrap_or_default();
                if ids.is_empty() {
                    return bad("ids: the library ids to delete");
                }
                Dialog::ConfirmDelete { ids, cloud: true }
            }
            other => return Err(("BAD_PARAM".into(), format!("{other} is not a deletion the window asks about."))),
        };
        self.dialog = Some(dialog);
        self.toast(
            NoticeKind::Info,
            "An agent asks to delete",
            "Claude (through MCP) wants to delete from your Supermachine gallery. Nothing happens unless you confirm.",
        );
        // A minimised window comes back before it is focused.
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
        Ok(json!({"asked": true}))
    }

    /// Images dropped on the window or pasted: into the library, then where they are useful.
    fn take_drops_and_pastes(&mut self, ctx: &egui::Context) {
        let (dropped, pasted) = ctx.input(|input| {
            let pasted: Vec<std::sync::Arc<egui::ColorImage>> =
                input.events.iter().filter_map(|event| if let egui::Event::PasteImage(image) = event { Some(image.clone()) } else { None }).collect();
            (input.raw.dropped_files.iter().map(|file| file.path().to_path_buf()).collect::<Vec<_>>(), pasted)
        });
        let images: Vec<PathBuf> = dropped
            .into_iter()
            .filter(|path| {
                path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ["png", "jpg", "jpeg", "webp"].contains(&ext.to_lowercase().as_str()))
            })
            .collect();
        // The open image picker takes a drop or a paste as its pick.
        if !images.is_empty() && !crate::gallery::picker::take_drop(self, &images) {
            pages::dropped_files(self, images);
        }
        for image in pasted {
            let rgba = superimage_library::Rgba {
                width: image.resolution()[0] as u32,
                height: image.resolution()[1] as u32,
                pixels: image.pixels().iter().flat_map(|pixel| pixel.to_srgba_unmultiplied()).collect(),
            };
            match superimage_library::encode_png(&rgba) {
                Ok(png) if crate::gallery::picker::take_paste(self, &png) => {}
                Ok(png) => pages::pasted_image(self, png),
                Err(error) => self.toast(NoticeKind::Error, "Couldn't paste the image", error.to_string()),
            }
        }
    }

    /// The page in the central area.
    fn page(&mut self, ui: &mut Ui) {
        match self.ui.page {
            Page::Create => pages::create::show(self, ui),
            Page::Library => pages::library::show(self, ui),
            Page::Models => pages::models::show(self, ui),
            Page::Queue => pages::queue::show(self, ui),
            Page::Tools => pages::tools::show(self, ui),
            Page::Assistant => pages::assistant::show(self, ui),
            Page::Stats => pages::stats::show(self, ui),
            Page::Settings => pages::settings::show(self, ui),
        }
    }

    pub fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        let t = Tokens::get(&ctx);
        // egui leaves a 1 px gap beside each docked panel for its separator line, and no frame
        // fills it: without this the window's clear colour (near-black) shows through, which
        // reads as a black hairline in light mode.
        ui.painter().rect_filled(ui.max_rect(), 0.0, t.surface.chrome);
        egui::Panel::top("title-bar")
            .exact_size(t.size.bar_title)
            .resizable(false)
            .frame(Frame::NONE.fill(t.surface.chrome))
            .show(ui, |ui| self.title_bar(ui, &t));
        egui::Panel::bottom("status-bar")
            .exact_size(t.size.bar_status)
            .resizable(false)
            .frame(Frame::NONE.fill(t.surface.chrome))
            .show(ui, |ui| self.status_bar(ui, &t));
        egui::Panel::left("rail")
            .exact_size(t.size.rail_width)
            .resizable(false)
            .frame(Frame::NONE.fill(t.surface.chrome))
            .show(ui, |ui| self.rail(ui, &t));
        if self.ui.show_chat {
            egui::Panel::right("chat")
                .default_size(t.size.inspector)
                .size_range(280.0..=520.0)
                .resizable(true)
                .frame(Frame::NONE.fill(t.surface.panel))
                .show(ui, |ui| pages::chat::show(self, ui));
        }
        // What the Delete key and the Edit menu mean: the grids and panels drawn now say it.
        self.gallery.shown = None;
        // Before the page: the picker keeps the keys it uses from the page's grid.
        crate::gallery::picker::show(self, &ctx);
        egui::CentralPanel::default().frame(Frame::NONE.fill(t.surface.background)).show(ui, |ui| {
            // Studio Glow: a faint blue light at the top of the work area (docked panels cover it).
            crate::fx::depth::panel_ambient_glow(ui.painter(), ui.max_rect(), &t.fx);
            self.page(ui);
        });
        crate::gallery::lightbox::show(self, &ctx);
        crate::gallery::actions::pump(self, ui);
        crate::palette::show(self, &ctx);

        self.dialogs(&ctx, &t);
        self.show_toasts(&ctx, &t);
        window::window_edges(&ctx);
    }

    fn title_bar(&mut self, ui: &mut Ui, t: &Tokens) {
        window::title_bar_drag(ui);
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.bottom() - 0.5, t.hairline());
        ui.horizontal_centered(|ui| {
            ui.add_space(window::leading_inset() + t.space.pad_panel);
            ui.label(RichText::new("SuperImage").family(theme::display()).size(t.font.title).color(t.text.normal));
            ui.label(RichText::new("STUDIO").family(theme::hud()).size(t.font.hud).color(t.text.faint));
            ui.add_space(t.space.section);
            menus::menu_button(self, ui);
            ui.add_space(t.space.item);
            widgets::hud(ui, self.ui.page.label());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if window::draws_caption_buttons() {
                    window::caption_buttons(ui, t.size.bar_title);
                    ui.add_space(t.space.item);
                }
                let side = t.size.control_md;
                self.appearance_switch(ui, t);
                ui.add_space(t.space.item);
                if let Some(version) = self.updater.pending().map(str::to_owned) {
                    let label = format!("Restart to update to version {version}");
                    let response = widgets::named(widgets::icon_text_button(ui, Icon::Refresh, "Restart to update", Variant::Primary), &label);
                    if response.on_hover_text(format!("{label}. Without a restart it installs when you close the app.")).clicked() {
                        crate::updater::restart_to_update(self, &ui.ctx().clone());
                    }
                    ui.add_space(t.space.item);
                }
                if widgets::icon_button(ui, Icon::Chat, "Chat with Claude (Ctrl+J)", side, self.ui.show_chat).clicked() {
                    self.ui.show_chat = !self.ui.show_chat;
                }
                if widgets::icon_button(ui, Icon::Command, "Command palette (Ctrl+K)", side, self.palette.open).clicked() {
                    self.palette.open = true;
                }
                ui.add_space(t.space.section);
                self.balance(ui, t);
                self.connection(ui, t);
            });
        });
    }

    /// System, Light and Dark as three icons side by side in one pill, the one in effect lit.
    fn appearance_switch(&mut self, ui: &mut Ui, t: &Tokens) {
        const CHOICES: [(Appearance, Icon, &str); 3] = [
            (Appearance::System, Icon::Monitor, "Appearance: like the system"),
            (Appearance::Light, Icon::Sun, "Appearance: light"),
            (Appearance::Dark, Icon::Moon, "Appearance: dark"),
        ];
        let side = t.size.control_sm;
        let pad = APPEARANCE_PAD;
        let size = vec2(side * CHOICES.len() as f32 + 2.0 * pad, side + 2.0 * pad);
        ui.allocate_ui_with_layout(size, Layout::left_to_right(Align::Center), |ui| {
            let rect = ui.max_rect();
            ui.painter().rect(
                rect,
                CornerRadius::same(t.radius.control.saturating_add(pad as u8)),
                t.surface.sunken,
                t.hairline(),
                egui::StrokeKind::Inside,
            );
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(pad);
            for (appearance, icon, label) in CHOICES {
                if widgets::icon_button(ui, icon, label, side, self.ui.appearance == appearance).clicked() {
                    self.ui.appearance = appearance;
                }
            }
        });
    }

    /// A badge while Supermachine does not answer, or takes unusually long: what waits then waits
    /// for it, the app itself goes on.
    fn connection(&mut self, ui: &mut Ui, t: &Tokens) {
        let health = self.session.health();
        let (text, help) = if let Some(outage) = health.outage {
            let help = format!("{}. The app asks again by itself; what is on this computer works as usual.", outage.error.trim_end_matches('.'));
            ("Supermachine not answering".to_owned(), help)
        } else if let Some(waiting) = health.waiting.filter(|waiting| *waiting >= SLOW_ANSWER) {
            let help = "A request is taking longer than usual. The app goes on meanwhile, and gives up on the request by itself if no answer comes.";
            (format!("Supermachine is slow · {} s", waiting.as_secs()), help.to_owned())
        } else {
            return;
        };
        ui.add_space(t.space.item);
        let response = widgets::badge(ui, &text, t.status.warn.fg).on_hover_text(help).on_hover_cursor(egui::CursorIcon::PointingHand);
        let button = ui.interact(response.rect, response.id.with("open-queue"), egui::Sense::click());
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, format!("{text}: open the queue")));
        if button.clicked() {
            self.go(Page::Queue);
        }
    }

    /// Credits, gems and the account, in the title bar.
    fn balance(&mut self, ui: &mut Ui, t: &Tokens) {
        // A key from SUPERIMAGE_API_KEY works without a profile: name the account after it.
        let profile = self
            .session
            .settings()
            .active()
            .map(|profile| profile.name.clone())
            .or_else(|| self.session.has_key().then(|| "Key from the environment".to_owned()));
        match (self.session.account().cloned(), profile) {
            (Some(account), Some(name)) => {
                let response = ui
                    .horizontal(|ui| {
                        widgets::mono(ui, amount(account.gems));
                        icons::show(ui, Icon::Gems, 16.0, t.status.badge);
                        ui.add_space(t.space.item);
                        widgets::mono(ui, amount(account.credits));
                        icons::show(ui, Icon::Credits, 16.0, t.text.muted);
                        ui.add_space(t.space.item);
                        widgets::faint(ui, name);
                    })
                    .response;
                response.on_hover_text(format!(
                    "{} · {} plan\nCredits pay for classic models and tools; gems for premium and video models.",
                    account.email, account.plan
                ));
            }
            (None, Some(_)) => {
                if self.session.health().outage.is_some() {
                    // Nothing is wrong with the account: the badge beside says what is.
                } else if let Some(error) = self.session.account_error().map(str::to_owned) {
                    // The badge leads to where the key can be fixed.
                    let badge = widgets::badge(ui, "Account error", t.status.bad.fg);
                    let response = ui
                        .interact(badge.rect, badge.id.with("open-accounts"), egui::Sense::click())
                        .on_hover_text(format!("{error}\nClick to open Settings → Accounts."))
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Account error: open Settings → Accounts"));
                    if response.clicked() {
                        self.settings.open(pages::settings::Section::Accounts);
                        self.go(Page::Settings);
                    }
                } else {
                    widgets::faint(ui, "Loading account…");
                }
            }
            (_, None) => {
                if widgets::button(ui, "Add API key", Variant::Accent).clicked() {
                    self.dialog = Some(Dialog::AddProfile { name: "My account".into(), key: String::new() });
                }
            }
        }
    }

    fn rail(&mut self, ui: &mut Ui, t: &Tokens) {
        let rect = ui.max_rect();
        ui.painter().vline(rect.right() - 0.5, rect.y_range(), t.hairline());
        ui.vertical_centered(|ui| {
            ui.add_space(t.space.item);
            ui.spacing_mut().item_spacing.y = t.space.tight;
            for (index, page) in Page::ALL.into_iter().enumerate() {
                if page == Page::Settings {
                    let room = ui.available_height() - t.size.rail_button - t.space.item;
                    if room > 0.0 {
                        ui.add_space(room);
                    }
                }
                let label = format!("{} (Ctrl+{})", page.label(), index + 1);
                let response = widgets::icon_button(ui, page.icon(), &label, t.size.rail_button, self.ui.page == page);
                if page == Page::Queue {
                    let (pending, _) = self.session.queue_summary();
                    if pending > 0 {
                        let center = response.rect.right_top() + vec2(-8.0, 8.0);
                        ui.painter().circle_filled(center, 7.0, t.accent.strong);
                        ui.painter().text(
                            center,
                            Align2::CENTER_CENTER,
                            pending.min(99).to_string(),
                            egui::FontId::proportional(9.0),
                            t.text.on_accent,
                        );
                    }
                }
                if response.clicked() {
                    self.go(page);
                }
            }
        });
    }

    fn status_bar(&mut self, ui: &mut Ui, t: &Tokens) {
        let rect = ui.max_rect();
        ui.painter().hline(rect.x_range(), rect.top() + 0.5, t.hairline());
        ui.horizontal_centered(|ui| {
            ui.add_space(t.space.pad_panel);
            let (running, waiting) = self.session.queue_counts();
            let (_, pending_cost) = self.session.queue_summary();
            let queue = if running + waiting == 0 {
                "Queue empty".to_owned()
            } else {
                format!("{running} running · {waiting} waiting · {} pending", pending_cost.describe())
            };
            if self.session.queue_paused() {
                widgets::badge(ui, "Paused", t.status.warn.fg);
            }
            widgets::faint(ui, queue);
            ui.add_space(t.space.section);
            let spent = self.session.spent();
            let today = if spent.today.is_zero() { "nothing spent".to_owned() } else { format!("{} spent", spent.today.describe()) };
            widgets::faint(ui, format!("Today: {today}")).on_hover_text("This account's spending since midnight, from the library.");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(t.space.pad_panel);
                let rate = self.session.rate_status();
                if rate.writes.limit > 0 {
                    widgets::faint(ui, format!("API {}/{} sends · {}/{} checks left this minute", rate.writes.remaining, rate.writes.limit, rate.reads.remaining, rate.reads.limit))
                        .on_hover_text("Supermachine allows 10 sends (generations, tools, changes) and 60 checks (listings, status) per minute. The queue waits when a budget is used up.");
                }
                match &self.session.claude().status {
                    Some(Ok((_, version))) => {
                        widgets::faint(ui, format!("Claude Code {}", version.split_whitespace().next().unwrap_or_default()));
                    }
                    Some(Err(error)) => {
                        widgets::faint(ui, "Claude Code not available").on_hover_text(error.clone());
                    }
                    None => {}
                }
            });
        });
    }

    // --- Dialogs -------------------------------------------------------------------------------

    fn dialogs(&mut self, ctx: &egui::Context, t: &Tokens) {
        let Some(mut dialog) = self.dialog.take() else {
            self.dialog_since = None;
            self.key_check = KeyCheck::default();
            return;
        };
        // A key check finished: close on success, show the reason otherwise.
        if let Some(task) = self.key_check.task {
            match self.session.task(task).and_then(|record| record.outcome.clone()) {
                Some(Ok(_)) => {
                    self.key_check = KeyCheck::default();
                    match dialog {
                        Dialog::ChangeKey { .. } => self.toast(NoticeKind::Success, "Key saved", "Supermachine accepted it."),
                        _ => {
                            self.ui.welcomed = true;
                            let store = self.session.services().keys.name();
                            self.toast(NoticeKind::Success, "Account added", format!("The key is in the {store}."));
                        }
                    }
                    return;
                }
                Some(Err(error)) => {
                    self.key_check.task = None;
                    self.key_check.error = Some(error);
                }
                None => ctx.request_repaint_after(Duration::from_millis(100)),
            }
        }
        if self.key_check.error.is_some() && dialog.typed_key().is_some_and(|key| key.trim() != self.key_check.checked) {
            self.key_check.error = None;
        }
        let frame = Frame::new()
            .fill(t.surface.raised)
            .stroke(Stroke::new(1.0, t.line.divider))
            .corner_radius(CornerRadius::same(t.radius.window))
            .shadow(ctx.global_style().visuals.window_shadow)
            .inner_margin(Margin::same(t.space.pad_dialog as i8));
        let mut outcome = DialogOutcome::Open;
        let modal = egui::Modal::new(egui::Id::unique("dialog")).frame(frame).backdrop_color(t.surface.scrim).show(ctx, |ui| {
            ui.set_width(t.size.dialog_width);
            outcome = self.dialog_body(ui, t, &mut dialog);
        });
        if outcome == DialogOutcome::Open && modal.should_close() {
            outcome = DialogOutcome::Cancel;
        }
        if outcome != DialogOutcome::Open {
            self.dialog_since = None;
        }
        match outcome {
            DialogOutcome::Open => self.dialog = Some(dialog),
            DialogOutcome::Cancel => {
                if matches!(dialog, Dialog::Welcome { .. }) {
                    self.ui.welcomed = true;
                }
                // A check still running must not store the key the user turned away from.
                if let Some(task) = self.key_check.task.take() {
                    self.session.cancel_task(task);
                }
                self.key_check = KeyCheck::default();
            }
            DialogOutcome::Confirm if dialog.typed_key().is_some() => {
                self.start_key_check(&dialog);
                self.dialog = Some(dialog);
            }
            DialogOutcome::Confirm => self.confirm_dialog(dialog),
        }
    }

    /// Sends the typed key to Supermachine; the dialog stays open until the answer.
    fn start_key_check(&mut self, dialog: &Dialog) {
        if self.key_check.task.is_some() {
            return;
        }
        let answer = match dialog {
            Dialog::Welcome { key } => self.run(c::PROFILE_ADD, json!({"name": "My account", "key": key.trim(), "verify": true})),
            Dialog::AddProfile { name, key } => {
                let name = if name_is_blank(name) { "My account" } else { name.as_str() };
                self.run(c::PROFILE_ADD, json!({"name": name, "key": key.trim(), "verify": true}))
            }
            Dialog::ChangeKey { profile, key } => self.run(c::PROFILE_SET_KEY, json!({"id": profile, "key": key.trim(), "verify": true})),
            _ => None,
        };
        self.key_check.checked = dialog.typed_key().unwrap_or_default().trim().to_owned();
        self.key_check.error = None;
        self.key_check.task = answer.and_then(|answer| answer["task"].as_u64()).map(superimage_engine::TaskId);
    }

    fn dialog_body(&mut self, ui: &mut Ui, t: &Tokens, dialog: &mut Dialog) -> DialogOutcome {
        let title = |ui: &mut Ui, text: &str| {
            ui.label(RichText::new(text).family(theme::semibold()).size(t.font.heading));
            ui.add_space(t.space.item);
        };
        // Enter confirms only what could be read: not the press that opened the dialog (or its
        // repeats), and for money not the second of two quick ones either.
        let since = *self.dialog_since.get_or_insert(self.clock);
        let settled = if matches!(dialog, Dialog::ConfirmSpend { .. } | Dialog::ConfirmOverLimit { .. }) { DOUBLE_CLICK_SECONDS } else { 0.0 };
        let enter = self.clock - since > settled && enter_pressed(ui.ctx());
        let mut confirm_label = "OK";
        let mut confirm_enabled = true;
        match dialog {
            Dialog::ConfirmOverLimit { reason, .. } => {
                title(ui, "This month's limit is reached");
                ui.label(RichText::new(reason.as_str()).color(t.text.normal));
                widgets::faint(
                    ui,
                    "You can let this one through. Nothing else changes: the next paid start asks again. Settings → Costs changes the limit.",
                );
                confirm_label = "This time anyway";
            }
            Dialog::ConfirmSpend { reason, .. } => {
                title(ui, "Spend credits?");
                ui.label(RichText::new(reason.as_str()).color(t.text.normal));
                widgets::faint(ui, "You can change when the app asks in Settings → Costs.");
                confirm_label = "Spend and generate";
            }
            Dialog::AddProfile { name, key } => {
                title(ui, "Add a Supermachine account");
                widgets::muted(
                    ui,
                    "Find your API key on supermachine.art under Profile → API. It is stored in the system keychain, never in a file.",
                );
                ui.add_space(t.space.item);
                widgets::text_field(ui, name, "Account name", f32::INFINITY);
                key_field(ui, key);
                confirm_label = "Add account";
                confirm_enabled = key.trim().len() >= 8;
            }
            Dialog::ChangeKey { key, .. } => {
                title(ui, "Change API key");
                key_field(ui, key);
                confirm_label = "Save key";
                confirm_enabled = key.trim().len() >= 8;
            }
            Dialog::SavePreset { name, scope, description } => {
                title(ui, "Save preset");
                widgets::text_field(ui, name, "Preset name", f32::INFINITY);
                widgets::text_field(ui, description, "What it is for (optional)", f32::INFINITY);
                ui.horizontal(|ui| {
                    use superimage_core::workspace::PresetScope;
                    for option in [PresetScope::Everything, PresetScope::Settings, PresetScope::Prompt] {
                        if widgets::chip(ui, option.label(), *scope == option).clicked() {
                            *scope = option;
                        }
                    }
                });
                confirm_label = "Save";
                confirm_enabled = !name.trim().is_empty();
            }
            Dialog::ConfirmDelete { ids, cloud } => {
                title(ui, &if ids.len() == 1 { "Delete this image?".to_owned() } else { format!("Delete these {} images?", ids.len()) });
                if let Some(image) = ids.first().filter(|_| ids.len() == 1).and_then(|id| self.session.library().get(*id).ok().flatten()) {
                    ui.add(egui::Label::new(RichText::new(image.display_name()).color(t.text.normal)).truncate());
                }
                let (what, file, it) =
                    if ids.len() == 1 { ("The image leaves", "Its file goes", "it") } else { ("The images leave", "Their files go", "them") };
                widgets::muted(ui, format!("{what} the library. {file} to the recycle bin, so you can still restore {it} from there."));
                ui.add_space(t.space.item);
                let label = if ids.len() == 1 {
                    "Also delete it from the Supermachine gallery (for good)"
                } else {
                    "Also delete them from the Supermachine gallery (for good)"
                };
                widgets::toggle(ui, cloud, label);
                confirm_label = "Delete";
            }
            Dialog::ConfirmCloudDelete { ids, videos } => {
                let noun = match (*videos, ids.len()) {
                    (true, 1) => "this video".to_owned(),
                    (true, count) => format!("these {count} videos"),
                    (false, 1) => "this picture".to_owned(),
                    (false, count) => format!("these {count} pictures"),
                };
                title(ui, &format!("Delete {noun} from Supermachine?"));
                let (it, them, copies) = if ids.len() == 1 { ("It is", "it", "A copy") } else { ("They are", "them", "Copies") };
                widgets::muted(
                    ui,
                    format!(
                        "{it} removed from your Supermachine gallery for good; supermachine.art will not show {them} either. {copies} already imported into your library on this computer stay."
                    ),
                );
                confirm_label = "Delete from Supermachine";
            }
            Dialog::ConfirmCloudFolderDelete { name, delete_images, .. } => {
                title(ui, &format!("Delete the folder \"{name}\"?"));
                widgets::muted(
                    ui,
                    "The folder is removed from your Supermachine gallery for good. Its pictures stay in the gallery, outside any folder, unless you delete them too. Your library on this computer is not touched.",
                );
                ui.add_space(t.space.item);
                widgets::toggle(ui, delete_images, "Also delete its pictures from the gallery");
                confirm_label = "Delete folder";
            }
            Dialog::Text { title: heading, label, value, .. } => {
                title(ui, heading);
                let response = widgets::text_field(ui, value, label, f32::INFINITY);
                // Once, when it opens: Tab goes on to the buttons.
                if since == self.clock {
                    response.request_focus();
                }
                confirm_enabled = !value.trim().is_empty();
            }
            Dialog::Welcome { key } => {
                ui.label(RichText::new("Welcome to SuperImage Studio").family(theme::display()).size(t.font.display));
                ui.add_space(t.space.item);
                widgets::muted(
                    ui,
                    "Generate images and videos with your Supermachine account, keep everything in a searchable library, and let Claude help with prompts.",
                );
                ui.add_space(t.space.section);
                widgets::hud(ui, "Your Supermachine API key");
                key_field(ui, key);
                widgets::faint(ui, "supermachine.art → Profile → API. Needs the Master plan or a Lifetime Deal 3X or above.");
                confirm_label = "Start";
                confirm_enabled = key.trim().len() >= 8;
            }
        }
        if dialog.typed_key().is_some() {
            if self.key_check.task.is_some() {
                ui.add_space(t.space.item);
                ui.horizontal(|ui| {
                    ui.spinner();
                    widgets::muted(ui, "Checking the key with Supermachine…");
                });
                confirm_label = "Checking…";
                confirm_enabled = false;
            } else if let Some(error) = &self.key_check.error {
                ui.add_space(t.space.item);
                ui.label(RichText::new(error.as_str()).color(t.status.bad.fg));
            }
        }
        ui.add_space(t.space.section);
        let mut outcome = DialogOutcome::Open;
        let footer = vec2(ui.available_width(), t.size.control_md);
        ui.allocate_ui_with_layout(footer, Layout::right_to_left(Align::Center), |ui| {
            let destructive = dialog.is_destructive();
            let variant = if destructive { Variant::Danger } else { Variant::Primary };
            ui.add_enabled_ui(confirm_enabled, |ui| {
                if widgets::button_full(ui, None, confirm_label, variant, t.size.dialog_button).clicked() {
                    outcome = DialogOutcome::Confirm;
                }
            });
            let cancel = if matches!(dialog, Dialog::Welcome { .. }) { "Later" } else { "Cancel" };
            if widgets::button_full(ui, None, cancel, Variant::Ghost, t.size.dialog_button).clicked() {
                outcome = DialogOutcome::Cancel;
            }
        });
        // Enter never confirms a deletion: that takes a click.
        let destructive = dialog.is_destructive();
        if outcome == DialogOutcome::Open && enter && confirm_enabled && !destructive {
            outcome = DialogOutcome::Confirm;
        }
        outcome
    }

    fn confirm_dialog(&mut self, dialog: Dialog) {
        match dialog {
            Dialog::ConfirmSpend { command, mut params, .. } => {
                if !params.is_object() {
                    params = json!({});
                }
                params["confirm"] = json!(true);
                let answer = self.run(&command, params);
                self.follow_new_job(&command, answer.as_ref());
            }
            Dialog::ConfirmOverLimit { command, mut params, .. } => {
                if !params.is_object() {
                    params = json!({});
                }
                // Saying "this time anyway" also answers the usual question about the price.
                params["confirm"] = json!(true);
                self.session.allow_over_limit_once(true);
                let answer = self.run(&command, params);
                self.session.allow_over_limit_once(false);
                self.follow_new_job(&command, answer.as_ref());
            }
            // Checked with Supermachine first: see `start_key_check`.
            Dialog::AddProfile { .. } | Dialog::Welcome { .. } | Dialog::ChangeKey { .. } => {}
            Dialog::SavePreset { name, scope, description } => {
                let scope = serde_json::to_value(scope).unwrap_or(Value::Null);
                if self.run(c::PRESET_SAVE, json!({"name": name, "scope": scope, "description": description})).is_some() {
                    self.toast(NoticeKind::Success, "Preset saved", name);
                }
            }
            Dialog::ConfirmCloudDelete { ids, videos } => {
                let count = ids.len();
                if self.run(c::CLOUD_DELETE, json!({"ids": ids, "videos": videos})).is_some() {
                    let what =
                        if videos { crate::widgets::count(count, "video", "videos") } else { crate::widgets::count(count, "picture", "pictures") };
                    self.toast(NoticeKind::Info, "Deleting", format!("Removing {what} from your Supermachine gallery."));
                }
            }
            Dialog::ConfirmCloudFolderDelete { id, name, delete_images } => {
                if self.run(c::CLOUD_DELETE_FOLDER, json!({"id": id, "deleteImages": delete_images})).is_some() {
                    self.toast(NoticeKind::Info, "Deleting", format!("The folder \"{name}\" is being deleted from Supermachine."));
                }
            }
            Dialog::ConfirmDelete { ids, cloud } => {
                let ids: Vec<i64> = ids.iter().map(|id| id.0).collect();
                if let Some(answer) = self.run(c::LIBRARY_DELETE, json!({"ids": ids, "cloud": cloud})) {
                    for id in &ids {
                        self.images.forget(ImageId(*id));
                    }
                    let gone: Vec<crate::gallery::Key> = ids.iter().map(|id| crate::gallery::Key::Local(ImageId(*id))).collect();
                    crate::gallery::lightbox::forget(self, &gone);
                    self.toast(
                        NoticeKind::Success,
                        "Deleted",
                        format!("{} moved to the recycle bin.", crate::widgets::count(answer["deleted"].as_u64().unwrap_or(0), "image", "images")),
                    );
                }
            }
            Dialog::Text { value, command, param, extra, .. } => {
                let mut params = if extra.is_object() { extra } else { json!({}) };
                params[param.as_str()] = json!(value.trim());
                self.run(&command, params);
            }
        }
    }

    fn show_toasts(&mut self, ctx: &egui::Context, t: &Tokens) {
        let now = ctx.input(|input| input.time);
        for toast in &mut self.toasts {
            if toast.expires_at < 0.0 {
                // Errors stay a little longer: they are what people want to read.
                toast.expires_at = now + if toast.kind == NoticeKind::Error { TOAST_SECONDS * 2.0 } else { TOAST_SECONDS };
            }
        }
        self.toasts.retain(|toast| toast.expires_at > now);
        if self.toasts.is_empty() {
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(250));
        let mut dismissed = None;
        egui::Area::new(egui::Id::unique("toasts"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_TOP, vec2(-16.0, t.size.bar_title + 12.0))
            .show(ctx, |ui| {
                ui.set_max_width(360.0);
                for (index, toast) in self.toasts.iter().enumerate() {
                    let (tone, icon) = match toast.kind {
                        NoticeKind::Error => (&t.status.bad, Icon::Warning),
                        NoticeKind::Success => (&t.status.good, Icon::Check),
                        NoticeKind::Info => (&t.status.warn, Icon::Info),
                    };
                    let frame = Frame::new()
                        .fill(t.surface.raised)
                        .stroke(Stroke::new(1.0, tone.border))
                        .corner_radius(CornerRadius::same(t.radius.surface))
                        .shadow(ctx.global_style().visuals.popup_shadow)
                        .inner_margin(Margin::symmetric(12, 10));
                    let response = frame
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                icons::show(ui, icon, 16.0, tone.fg);
                                ui.vertical(|ui| {
                                    ui.label(RichText::new(&toast.title).family(theme::semibold()).color(t.text.normal));
                                    if !toast.body.is_empty() {
                                        ui.label(RichText::new(&toast.body).size(t.font.label).color(t.text.muted));
                                    }
                                });
                            });
                        })
                        .response
                        .interact(egui::Sense::click());
                    if response.on_hover_text("Click to dismiss").clicked() {
                        dismissed = Some(index);
                    }
                    ui.add_space(6.0);
                }
            });
        if let Some(index) = dismissed {
            self.toasts.remove(index);
        }
    }
}

/// Enter on its own, pressed now: a held key repeats, and Ctrl+Enter means "Generate".
pub(crate) fn enter_pressed(ctx: &egui::Context) -> bool {
    ctx.input(|input| {
        input.events.iter().any(
            |event| matches!(event, egui::Event::Key { key: egui::Key::Enter, pressed: true, repeat: false, modifiers, .. } if modifiers.is_none()),
        )
    })
}

fn name_is_blank(name: &str) -> bool {
    name.trim().is_empty()
}

/// A password-style field for an API key.
fn key_field(ui: &mut Ui, key: &mut String) {
    let tokens = Tokens::get(ui.ctx());
    let response = ui.add(
        egui::TextEdit::singleline(key)
            .password(true)
            .desired_width(f32::INFINITY)
            .hint_text(RichText::new("sk-…").color(tokens.text.faint))
            .margin(Margin::symmetric(8, 6)),
    );
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::PasswordInput, true, "API key"));
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DialogOutcome {
    Open,
    Cancel,
    Confirm,
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        if let Some(seconds) = frame.info().cpu_usage {
            self.frames.add(seconds, self.ui.page);
        }
        self.frames.pace();
        self.step(ctx);
        if ctx.input(|input| input.viewport().close_requested()) {
            self.session.shutdown();
            crate::updater::on_close(self);
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.draw(ui);
        let ctx = ui.ctx().clone();
        crate::gallery::drag::start_if_requested(self, &ctx, frame);
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        crate::gallery::drag::raw_input_hook(self, ctx, raw_input);
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        eframe::set_value(storage, STORAGE_KEY, &self.ui);
        self.session.save_workspace(true);
    }

    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }
}

/// How long frames take: a frame above [`SLOW_FRAME`] is logged (debug level), and with
/// `SUPERIMAGE_FRAME_STATS` set a summary every few seconds (frames, average and slowest).
#[derive(Default)]
struct FrameStats {
    since: Option<Instant>,
    count: u32,
    total: f32,
    slowest: f32,
    /// When the last frame started, and how long `pace` slept in it (not work: left out of the
    /// frame's time).
    last_start: Option<Instant>,
    slept: f32,
}

/// The shortest time between two frames. egui's animations (hover fades, smooth scrolling) ask
/// for the next frame at once and rely on vsync to wait; where vsync does not hold (a covered
/// window on Windows, some drivers) they ran at ~1000 frames a second and kept a CPU core busy.
const MIN_FRAME: Duration = Duration::from_micros(8_333);

/// CPU time of a frame (seconds) that is worth a log line.
const SLOW_FRAME: f32 = 0.05;
/// How often the summary is written.
const FRAME_STATS_EVERY: Duration = Duration::from_secs(5);

impl FrameStats {
    /// Waits so that frames start at most every [`MIN_FRAME`] (about 120 a second).
    fn pace(&mut self) {
        self.slept = 0.0;
        if let Some(last) = self.last_start {
            let elapsed = last.elapsed();
            if elapsed < MIN_FRAME {
                std::thread::sleep(MIN_FRAME - elapsed);
                self.slept = (MIN_FRAME - elapsed).as_secs_f32();
            }
        }
        self.last_start = Some(Instant::now());
    }

    fn add(&mut self, seconds: f32, page: Page) {
        // The previous frame's time includes the wait in `pace`.
        let seconds = (seconds - self.slept).max(0.0);
        if seconds > SLOW_FRAME {
            log::debug!(target: "superimage::frames", "slow frame on {page:?}: {:.0} ms", seconds * 1000.0);
        }
        if std::env::var_os("SUPERIMAGE_FRAME_STATS").is_none() {
            return;
        }
        let since = *self.since.get_or_insert_with(Instant::now);
        self.count += 1;
        self.total += seconds;
        self.slowest = self.slowest.max(seconds);
        if since.elapsed() >= FRAME_STATS_EVERY {
            log::info!(
                target: "superimage::frames",
                "{page:?}: {} frames in {:.1} s, cpu {:.1} ms average, {:.1} ms slowest",
                self.count,
                since.elapsed().as_secs_f32(),
                self.total * 1000.0 / self.count as f32,
                self.slowest * 1000.0
            );
            *self = Self { since: Some(Instant::now()), last_start: self.last_start, slept: self.slept, ..Self::default() };
        }
    }
}

/// The app name, for window titles.
pub fn title() -> &'static str {
    APP_NAME
}
