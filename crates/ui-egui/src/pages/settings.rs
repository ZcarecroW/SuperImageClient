//! The Settings page: the sections on the left, the chosen one on the right.
//!
//! Preferences change through `settings.update` (a JSON merge patch of the camelCase settings),
//! accounts through the `profile.*` commands. The look (appearance, density, tile size) is
//! interface state on [`App::ui`]. Numbers and texts keep what is being typed as a draft and save
//! once it is valid (numbers) or when the field is left (texts); sliders save when let go.

use std::collections::{BTreeSet, HashMap};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use egui::{CornerRadius, Frame, Margin, RichText, Stroke, Ui};
use serde_json::{Value, json};
use superimage_core::ClaudeTask;
use superimage_core::cost::{Cost, amount};
use superimage_core::settings::ClaudeTaskSettings;
use superimage_engine::commands as c;
use superimage_engine::{NoticeKind, TaskKind};

use crate::app::App;
use crate::icons::{self, Icon};
use crate::theme::{self, Appearance, Density, Tokens, Tone};
use crate::updater::{self, Install, UpdateState};
use crate::widgets::{self, Variant};

/// Width of the section list.
const SECTION_LIST: f32 = 210.0;
/// The widest the section content grows, so lines stay readable on wide windows.
const CONTENT_MAX: f32 = 760.0;
/// Width of the label column of a settings row.
const LABEL_COLUMN: f32 = 150.0;
/// Width of the switches in front of the limit fields.
const LIMIT_COLUMN: f32 = 240.0;
/// Width of a number field.
const NUMBER_FIELD: f32 = 96.0;
/// Width of the budget month's start day choice ("the 31st").
const MONTH_DAY_FIELD: f32 = 120.0;
/// Width of a slider in a settings row.
const SLIDER: f32 = 220.0;
/// Width of a path or name field.
const WIDE_FIELD: f32 = 380.0;
/// Width of the model dropdown in the Claude table.
const MODEL_DROPDOWN: f32 = 104.0;
/// Width of the field for a model typed in by hand.
const CUSTOM_MODEL_FIELD: f32 = 150.0;
/// Width of the effort dropdown in the Claude table.
const EFFORT_DROPDOWN: f32 = 96.0;
/// Longest a `claude mcp add` may take before it is given up.
const REGISTER_TIMEOUT: Duration = Duration::from_secs(60);
/// How often the registration worker looks whether `claude` finished.
const REGISTER_POLL: Duration = Duration::from_millis(100);
/// Most characters of release notes shown.
const NOTES_LIMIT: usize = 4000;
/// The dropdown value that stands for "a model typed in by hand".
const CUSTOM_MODEL: &str = "\u{1}custom";
/// Claude Code's model aliases, offered in the dropdown.
const MODEL_ALIASES: [&str; 4] = ["fable", "opus", "sonnet", "haiku"];
/// Where people find their API key.
const SUPERMACHINE_URL: &str = "https://supermachine.art";
/// `CREATE_NO_WINDOW`: running `claude` flashes no console window.
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The sections of the page, in list order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Accounts,
    Costs,
    Generation,
    Library,
    Claude,
    Notifications,
    Integrations,
    Appearance,
    Updates,
    About,
}

impl Section {
    pub const ALL: [Section; 10] = [
        Section::Accounts,
        Section::Costs,
        Section::Generation,
        Section::Library,
        Section::Claude,
        Section::Notifications,
        Section::Integrations,
        Section::Appearance,
        Section::Updates,
        Section::About,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Section::Accounts => "Accounts",
            Section::Costs => "Costs",
            Section::Generation => "Generation",
            Section::Library => "Library",
            Section::Claude => "Claude",
            Section::Notifications => "Notifications",
            Section::Integrations => "Integrations",
            Section::Appearance => "Appearance",
            Section::Updates => "Updates",
            Section::About => "About",
        }
    }

    fn icon(self) -> Icon {
        match self {
            Section::Accounts => Icon::User,
            Section::Costs => Icon::Credits,
            Section::Generation => Icon::Create,
            Section::Library => Icon::Library,
            Section::Claude => Icon::Claude,
            Section::Notifications => Icon::Chat,
            Section::Integrations => Icon::Command,
            Section::Appearance => Icon::Sun,
            Section::Updates => Icon::Download,
            Section::About => Icon::Info,
        }
    }

    fn detail(self) -> &'static str {
        match self {
            Section::Accounts => "Your Supermachine accounts, their balance, and where their keys are kept.",
            Section::Costs => "When the app asks before spending, and where it stops.",
            Section::Generation => "How the queue talks to Supermachine.",
            Section::Library => "Where your pictures are kept and what is stored with them.",
            Section::Claude => "Claude features run through Claude Code on this computer. Each one can be switched off and given its own model.",
            Section::Notifications => "Desktop notifications when jobs finish.",
            Section::Integrations => "Use SuperImage Studio from Claude Code and scripts.",
            Section::Appearance => "Light or dark, compact or roomy, motion.",
            Section::Updates => "New versions from the project's GitHub releases.",
            Section::About => "Version, licence, credits, and where the app keeps its files.",
        }
    }
}

/// Registering the MCP server with Claude Code (a `claude mcp add` on a worker thread).
#[derive(Default)]
enum Register {
    #[default]
    Idle,
    Running(Receiver<Result<String, String>>),
    Done(Result<String, String>),
}

#[derive(Default)]
pub struct SettingsPage {
    section: Section,
    /// What a number or text field holds while it is being typed, by field.
    drafts: HashMap<String, String>,
    /// A change that waits until its field is left ([`text_setting_when_done`]).
    typed: Option<Value>,
    /// The slider being dragged and its value; saved when it is let go.
    sliding: Option<(String, f32)>,
    /// Claude tasks whose model is typed in by hand.
    custom_model: BTreeSet<ClaudeTask>,
    /// The profile whose removal waits for a second click.
    confirm_remove: Option<String>,
    register: Register,
}

impl SettingsPage {
    /// Shows `section` the next time the page is drawn.
    pub fn open(&mut self, section: Section) {
        self.section = section;
    }

    pub fn section(&self) -> Section {
        self.section
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    poll_register(app);
    egui::Panel::left("settings-sections")
        .exact_size(SECTION_LIST)
        .resizable(false)
        .frame(Frame::NONE.fill(t.surface.panel).inner_margin(Margin::same(t.space.pad_panel as i8)))
        .show(ui, |ui| {
            let rect = ui.max_rect();
            ui.painter().vline(rect.right() + t.space.pad_panel - 0.5, rect.y_range(), t.hairline());
            widgets::hud(ui, "Settings");
            ui.add_space(t.space.item);
            ui.spacing_mut().item_spacing.y = t.space.tight;
            for section in Section::ALL {
                let selected = app.settings.section == section;
                let row = widgets::list_row(ui, Some(section.icon()), section.label(), "", selected);
                if row.clicked() {
                    app.settings.section = section;
                }
            }
        });
    egui::CentralPanel::default().frame(Frame::NONE).show(ui, |ui| {
        egui::ScrollArea::vertical().id_salt("settings-content").auto_shrink([false, false]).show(ui, |ui| {
            Frame::NONE.inner_margin(Margin::same(t.space.pad_dialog as i8)).show(ui, |ui| {
                ui.set_max_width(ui.available_width().min(CONTENT_MAX));
                let section = app.settings.section;
                widgets::page_title(ui, section.label());
                widgets::muted(ui, section.detail());
                ui.add_space(t.space.section);
                match section {
                    Section::Accounts => accounts(app, ui, &t),
                    Section::Costs => costs(app, ui, &t),
                    Section::Generation => generation(app, ui),
                    Section::Library => library(app, ui, &t),
                    Section::Claude => claude(app, ui, &t),
                    Section::Notifications => notifications(app, ui),
                    Section::Integrations => integrations(app, ui, &t),
                    Section::Appearance => appearance(app, ui),
                    Section::Updates => updates(app, ui, &t),
                    Section::About => about(app, ui, &t),
                }
                ui.add_space(t.space.section);
            });
        });
    });
}

// --- Shared pieces ---------------------------------------------------------------------------------

/// Changes settings with a merge patch. Returns whether it was applied.
fn patch(app: &mut App, patch: Value) -> bool {
    app.run(c::SETTINGS_UPDATE, json!({ "patch": patch })).is_some()
}

/// A tinted box with an icon and a sentence: a warning, an error, a success.
pub(crate) fn banner(ui: &mut Ui, tone: &Tone, icon: Icon, text: &str) {
    let t = Tokens::get(ui.ctx());
    Frame::new()
        .fill(tone.bg)
        .stroke(Stroke::new(1.0, tone.border))
        .corner_radius(CornerRadius::same(t.radius.surface))
        .inner_margin(Margin::symmetric(t.space.pad_control as i8, t.space.stack as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icons::show(ui, icon, t.size.icon_sm, tone.fg);
                ui.add(egui::Label::new(RichText::new(text).size(t.font.label).color(tone.fg)).wrap());
            });
        });
}

/// A web link; opens in the browser (in the window only).
pub(crate) fn link(app: &mut App, ui: &mut Ui, text: &str, url: &str) {
    let t = Tokens::get(ui.ctx());
    let response = ui.add(egui::Link::new(RichText::new(text).size(t.font.label).color(t.accent.text))).on_hover_text(url);
    if response.clicked() {
        open_web(app, url);
    }
}

fn open_web(app: &mut App, url: &str) {
    if !app.platform.desktop {
        app.toast(NoticeKind::Info, "Link", url.to_owned());
        return;
    }
    if let Err(error) = superimage_platform::open_url(url) {
        app.toast(NoticeKind::Error, "Couldn't open the link", error);
    }
}

/// Shows a file or folder in the file manager (in the window only).
fn reveal(app: &mut App, path: &Path) {
    if let Err(error) = superimage_platform::reveal(path) {
        app.toast(NoticeKind::Error, "Couldn't open the folder", error);
    }
}

/// A settings row: label (with an optional "i") in a column wide enough for the longest label of
/// the page, the control on its right.
fn row(ui: &mut Ui, label: &str, help: Option<&str>, content: impl FnOnce(&mut Ui, egui::Id)) {
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        let size = egui::vec2(LABEL_COLUMN, t.size.control_md);
        let column = ui.allocate_ui_with_layout(size, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(LABEL_COLUMN);
            let label = ui.label(RichText::new(label).size(t.font.label).color(t.text.muted));
            if let Some(help) = help {
                widgets::info(ui, help);
            }
            label
        });
        content(ui, column.inner.id);
    });
}

/// Body text that wraps.
fn paragraph(ui: &mut Ui, text: &str) {
    let t = Tokens::get(ui.ctx());
    ui.add(egui::Label::new(RichText::new(text).size(t.font.label).color(t.text.muted)).wrap());
}

/// A number field that saves once its text is a number in `range`; half-typed text stays as typed
/// until the field is left. Returns the new value.
fn number_field(app: &mut App, ui: &mut Ui, key: &str, label: &str, value: f64, range: RangeInclusive<f64>) -> Option<f64> {
    let mut text = app.settings.drafts.get(key).cloned().unwrap_or_else(|| amount(value));
    let response = widgets::text_field(ui, &mut text, label, NUMBER_FIELD).on_hover_text(label);
    let mut saved = None;
    if response.changed() {
        if let Ok(number) = text.trim().replace(',', ".").parse::<f64>()
            && number.is_finite()
            && range.contains(&number)
        {
            saved = Some(number);
        }
        app.settings.drafts.insert(key.to_owned(), text);
    }
    // The typed text lives only while the field has focus (leaving by the rail draws no
    // "lost focus" frame); otherwise the field shows the setting.
    if !response.has_focus() {
        app.settings.drafts.remove(key);
    }
    saved
}

/// A text field that saves as it is typed (leaving by the section list or the rail draws no
/// "lost focus" frame, so saving only then would lose the text). The draft keeps what was typed
/// (spaces at the end too) while the field has focus. Returns the new, trimmed text.
fn text_setting(app: &mut App, ui: &mut Ui, key: &str, label: &str, value: &str, width: f32) -> Option<String> {
    let mut text = app.settings.drafts.get(key).cloned().unwrap_or_else(|| value.to_owned());
    let response = widgets::text_field(ui, &mut text, label, width);
    let mut saved = None;
    if response.changed() {
        app.settings.drafts.insert(key.to_owned(), text.clone());
        if text.trim() != value.trim() {
            saved = Some(text.trim().to_owned());
        }
    }
    // The typed text lives only while the field has focus (leaving by the rail draws no
    // "lost focus" frame); otherwise the field shows the setting.
    if !response.has_focus() {
        app.settings.drafts.remove(key);
    }
    saved
}

/// A [`text_setting`] that takes effect only when the typing is done (Enter, or the field left in
/// any way): half a name must not be used. `patch` makes the settings patch of the new text.
fn text_setting_when_done(app: &mut App, ui: &mut Ui, key: &str, label: &str, value: &str, width: f32, patch: impl Fn(&str) -> Value) {
    if let Some(text) = text_setting(app, ui, key, label, value, width) {
        app.settings.typed = Some(patch(&text));
    }
}

/// Saves what [`text_setting_when_done`] took, once no field has the keyboard any more.
pub fn save_typed(app: &mut App) {
    if let Some(typed) = app.settings.typed.take() {
        patch(app, typed);
    }
}

/// What a settings slider shows.
struct Slide<'a> {
    key: &'a str,
    label: &'a str,
    help: &'a str,
    value: f32,
    range: RangeInclusive<f32>,
    step: f32,
    unit: &'a str,
}

/// A slider row that saves when the knob is let go (or at once from the keyboard).
fn slider_setting(app: &mut App, ui: &mut Ui, slide: Slide<'_>) -> Option<f32> {
    let mut saved = None;
    row(ui, slide.label, Some(slide.help), |ui, _| {
        let dragged = app.settings.sliding.as_ref().filter(|(key, _)| key == slide.key).map(|(_, value)| *value);
        let mut value = dragged.unwrap_or(slide.value);
        // The groove starts on the value column, like the fields and dropdowns of other rows.
        let response = widgets::slider_flush(ui, &mut value, slide.range.clone(), slide.step, SLIDER, slide.label);
        if response.drag_stopped() {
            app.settings.sliding = None;
            if (value - slide.value).abs() > f32::EPSILON {
                saved = Some(value);
            }
        } else if response.dragged() || response.drag_started() {
            app.settings.sliding = Some((slide.key.to_owned(), value));
        } else if response.changed() {
            saved = Some(value);
        }
        widgets::mono(ui, format!("{} {}", amount(f64::from(value)), slide.unit));
    });
    saved
}

/// A switch with an optional "i"; returns the new state when it was flipped.
fn switch(ui: &mut Ui, on: bool, label: &str, help: Option<&str>) -> Option<bool> {
    let mut on = on;
    let mut flipped = false;
    ui.horizontal(|ui| {
        flipped = widgets::toggle(ui, &mut on, label).changed();
        if let Some(help) = help {
            widgets::info(ui, help);
        }
    });
    flipped.then_some(on)
}

/// A label and a value on one line.
fn fact(ui: &mut Ui, label: &str, value: &str) {
    row(ui, label, None, |ui, _| {
        ui.add(egui::Label::new(RichText::new(value).family(egui::FontFamily::Monospace).size(Tokens::get(ui.ctx()).font.mono)).selectable(true));
    });
}

// --- Accounts --------------------------------------------------------------------------------------

fn accounts(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let settings = app.session.settings().clone();
    let active = app.session.active_profile_id();
    let store = app.session.services().keys.name();
    widgets::section(
        ui,
        "Profiles",
        Some("Each profile is one Supermachine account: a name and its API key. The active profile pays for everything you generate."),
    );
    if settings.profiles.is_empty() {
        widgets::muted(ui, "No account yet. Add your Supermachine API key to start.");
    }
    for profile in &settings.profiles {
        let is_active = profile.id == active;
        widgets::card_frame(t).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                icons::show(ui, Icon::User, t.size.icon_md, t.text.muted);
                ui.label(RichText::new(&profile.name).family(theme::semibold()).size(t.font.title));
                if is_active {
                    widgets::badge(ui, "Active", t.status.good.fg);
                }
            });
            let email = if profile.email.is_empty() { "e-mail not loaded yet" } else { profile.email.as_str() };
            widgets::faint(ui, format!("{email} · key {}", profile.key_hint));
            ui.add_space(t.space.stack);
            if app.settings.confirm_remove.as_deref() == Some(profile.id.as_str()) {
                paragraph(ui, &format!("Remove \"{}\"? Its key is deleted from the {store}. Pictures in the library stay.", profile.name));
                ui.horizontal(|ui| {
                    if widgets::button(ui, "Remove account", Variant::Danger).clicked() {
                        app.settings.confirm_remove = None;
                        if app.run(c::PROFILE_REMOVE, json!({"id": profile.id})).is_some() {
                            app.toast(NoticeKind::Success, "Account removed", profile.name.clone());
                        }
                    }
                    if widgets::button(ui, "Keep it", Variant::Ghost).clicked() {
                        app.settings.confirm_remove = None;
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    if !is_active
                        && widgets::named(widgets::button(ui, "Switch to this account", Variant::Secondary), &format!("Switch to {}", profile.name))
                            .clicked()
                    {
                        app.run(c::PROFILE_SWITCH, json!({"id": profile.id}));
                    }
                    if widgets::named(widgets::button(ui, "Rename…", Variant::Ghost), &format!("Rename {}…", profile.name)).clicked() {
                        app.dialog = Some(crate::app::Dialog::Text {
                            title: "Rename account".into(),
                            label: "Account name".into(),
                            value: profile.name.clone(),
                            command: c::PROFILE_RENAME.into(),
                            param: "name".into(),
                            extra: json!({"id": profile.id}),
                        });
                    }
                    if widgets::named(widgets::button(ui, "Change key…", Variant::Ghost), &format!("Change the key of {}…", profile.name)).clicked()
                    {
                        app.dialog = Some(crate::app::Dialog::ChangeKey { profile: profile.id.clone(), key: String::new() });
                    }
                    if widgets::named(widgets::button(ui, "Remove…", Variant::Ghost), &format!("Remove {}…", profile.name)).clicked() {
                        app.settings.confirm_remove = Some(profile.id.clone());
                    }
                });
            }
        });
        ui.add_space(t.space.stack);
    }
    ui.horizontal(|ui| {
        if widgets::icon_text_button(ui, Icon::Add, "Add account…", Variant::Primary).clicked() {
            let name = if settings.profiles.is_empty() { "My account".to_owned() } else { format!("Account {}", settings.profiles.len() + 1) };
            app.dialog = Some(crate::app::Dialog::AddProfile { name, key: String::new() });
        }
        ui.add_space(t.space.item);
        link(app, ui, "Find your API key on supermachine.art (Profile → API)", SUPERMACHINE_URL);
    });

    ui.add_space(t.space.section);
    widgets::section(
        ui,
        "Where keys are kept",
        Some("API keys never go into files or logs. The settings file only holds each key's last characters, to tell them apart."),
    );
    fact(ui, "Stored in", &store);
    if !app.session.services().keys.is_persistent() {
        banner(
            ui,
            &t.status.warn,
            Icon::Warning,
            "This computer offers no lasting keychain, so keys are kept only while the app runs. You will have to enter the key again after a restart.",
        );
    }
    if std::env::var(superimage_platform::ENV_API_KEY).is_ok_and(|key| !key.trim().is_empty()) {
        banner(ui, &t.status.warn, Icon::Info, "SUPERIMAGE_API_KEY is set: that key is used instead of the active profile's.");
    }

    ui.add_space(t.space.section);
    widgets::section(
        ui,
        "Balance",
        Some(
            "Credits pay for classic models and tools; gems for premium and video models. The balance refreshes after each job and every five minutes.",
        ),
    );
    match app.session.account().cloned() {
        Some(account) => {
            fact(ui, "Plan", &account.plan);
            fact(ui, "Credits", &amount(account.credits));
            fact(ui, "Gems", &amount(account.gems));
        }
        None => match app.session.account_error() {
            Some(error) => banner(ui, &t.status.bad, Icon::Warning, &format!("The account could not be loaded: {error}")),
            None if app.session.has_key() => {
                widgets::muted(ui, "Loading the account…");
            }
            None => {
                widgets::muted(ui, "Add an account to see its balance.");
            }
        },
    }
    let busy = app.session.busy(&TaskKind::Account);
    let can = app.session.has_key() && !busy;
    let response = ui
        .add_enabled_ui(can, |ui| {
            widgets::icon_text_button(ui, Icon::Refresh, if busy { "Refreshing…" } else { "Refresh balance" }, Variant::Secondary)
        })
        .inner;
    if response.clicked() {
        app.run(c::ACCOUNT_REFRESH, json!({}));
    }
}

// --- Costs -----------------------------------------------------------------------------------------

fn costs(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let budget = app.session.settings().budget.clone();
    widgets::section(
        ui,
        "Ask before spending",
        Some("Before a request or batch that costs more than this, the app shows the price and waits for your yes. 0 means never ask."),
    );
    row(ui, "Credits", Some("Classic models and tools cost credits (about 1-3 per image)."), |ui, _| {
        if let Some(value) = number_field(app, ui, "confirm-credits", "Ask above this many credits", budget.confirm_above_credits, 0.0..=1_000_000.0)
        {
            patch(app, json!({"budget": {"confirmAboveCredits": value}}));
        }
        widgets::faint(ui, if budget.confirm_above_credits > 0.0 { "credits" } else { "credits · never asks" });
    });
    row(ui, "Gems", Some("Premium and video models cost gems."), |ui, _| {
        if let Some(value) = number_field(app, ui, "confirm-gems", "Ask above this many gems", budget.confirm_above_gems, 0.0..=1_000_000.0) {
            patch(app, json!({"budget": {"confirmAboveGems": value}}));
        }
        widgets::faint(ui, if budget.confirm_above_gems > 0.0 { "gems" } else { "gems · never asks" });
    });

    ui.add_space(t.space.section);
    widgets::section(
        ui,
        "Limits",
        Some(
            "Hard stops. Anything that would go over a limit is refused, and the queue holds the rest. Claude's creative director and Claude Code (through MCP) are bound by them too.",
        ),
    );
    let limits = [
        ("dailyCredits", "Limit credits per day", "Credits per day", budget.daily_credits, 100.0),
        ("dailyGems", "Limit gems per day", "Gems per day", budget.daily_gems, 10.0),
        ("sessionCredits", "Limit credits per session", "Credits per session", budget.session_credits, 50.0),
        ("sessionGems", "Limit gems per session", "Gems per session", budget.session_gems, 5.0),
    ];
    for (field, toggle_label, field_label, value, suggestion) in limits {
        limit_row(app, ui, t, (field, toggle_label, field_label), value, suggestion);
    }
    widgets::faint(ui, "A day starts at midnight on this computer. A session starts when the app starts.");

    ui.add_space(t.space.section);
    widgets::section(
        ui,
        "Monthly limit",
        Some(
            "A budget that starts again every month, on the day you choose (your billing day, say). Warnings come at 75 % and 90 %. At 100 % nothing paid starts unless you say \"this time anyway\" in this window; agents (through MCP) cannot.",
        ),
    );
    let monthly = [
        ("monthlyCredits", "Limit credits per month", "Credits per month", budget.monthly_credits, 1000.0),
        ("monthlyGems", "Limit gems per month", "Gems per month", budget.monthly_gems, 50.0),
    ];
    for (field, toggle_label, field_label, value, suggestion) in monthly {
        limit_row(app, ui, t, (field, toggle_label, field_label), value, suggestion);
    }
    let (first, last) = superimage_engine::budget_month(superimage_engine::today(), budget.month_start_day);
    // In the column of the limit fields above, so the section reads as one table.
    ui.horizontal(|ui| {
        let column = egui::vec2(LIMIT_COLUMN, t.size.control_md);
        ui.allocate_ui_with_layout(column, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(LIMIT_COLUMN);
            ui.label(RichText::new("Month starts on").size(t.font.body).color(t.text.normal));
            widgets::info(ui, "The day each budget month begins, such as your billing day. In a shorter month, a later day falls on its last day.");
        });
        let days: Vec<(u32, String)> = (1..=31).map(|day| (day, format!("the {}", ordinal(day)))).collect();
        if let Some(day) = widgets::dropdown(ui, "month-start-day", "Budget month starts on", &budget.month_start_day, &days, MONTH_DAY_FIELD) {
            patch(app, json!({"budget": {"monthStartDay": day}}));
        }
        widgets::faint(ui, format!("now {} – {}", first.strftime("%-d %b"), last.strftime("%-d %b %Y")));
    });

    ui.add_space(t.space.section);
    widgets::section(
        ui,
        "Spent",
        Some("Today counts this profile's results since midnight, from the library. This session counts what was charged since the app started."),
    );
    let spent = app.session.spent();
    let describe = |cost: Cost| if cost.is_zero() { "nothing yet".to_owned() } else { cost.describe() };
    fact(ui, "Today", &describe(spent.today));
    fact(ui, "This session", &describe(spent.session));
    let share = superimage_core::budget::month_share(&budget, spent.month)
        .map_or_else(String::new, |share| format!(" · {} % of the limit", (share * 100.0).round()));
    fact(ui, "This budget month", &format!("{}{share}", describe(spent.month)));
}

/// One limit: a switch that turns it on (with `suggestion`) or off, and its value.
fn limit_row(app: &mut App, ui: &mut Ui, t: &Tokens, (field, toggle_label, field_label): (&str, &str, &str), value: Option<f64>, suggestion: f64) {
    ui.horizontal(|ui| {
        let column = egui::vec2(LIMIT_COLUMN, t.size.control_md);
        let flipped = ui.allocate_ui_with_layout(column, egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(LIMIT_COLUMN);
            switch(ui, value.is_some(), toggle_label, None)
        });
        if let Some(on) = flipped.inner {
            let value = if on { json!(suggestion) } else { Value::Null };
            patch(app, json!({"budget": {field: value}}));
        }
        if let Some(limit) = value
            && let Some(changed) = number_field(app, ui, &format!("limit-{field}"), field_label, limit, 0.0..=10_000_000.0)
        {
            patch(app, json!({"budget": {field: changed}}));
        }
    });
}

/// 1st, 2nd, 3rd, 4th … 21st, 22nd, 23rd … 31st.
fn ordinal(day: u32) -> String {
    let suffix = match (day % 10, day % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{day}{suffix}")
}

// --- Generation ------------------------------------------------------------------------------------

fn generation(app: &mut App, ui: &mut Ui) {
    let generation = app.session.settings().generation.clone();
    widgets::section(ui, "Checking jobs", Some("Supermachine allows 60 status checks a minute. The queue shares them between running jobs."));
    let slide = Slide {
        key: "poll",
        label: "Images",
        help: "Seconds between status checks of a running image job. Shorter shows results sooner and uses more of the 60 checks a minute.",
        value: generation.poll_secs as f32,
        range: 1.0..=60.0,
        step: 1.0,
        unit: "s",
    };
    if let Some(value) = slider_setting(app, ui, slide) {
        patch(app, json!({"generation": {"pollSecs": value.round() as u32}}));
    }
    let slide = Slide {
        key: "video-poll",
        label: "Videos",
        help: "Seconds between status checks of a running video job. Videos take minutes, so a longer interval saves checks.",
        value: generation.video_poll_secs as f32,
        range: 5.0..=120.0,
        step: 1.0,
        unit: "s",
    };
    if let Some(value) = slider_setting(app, ui, slide) {
        patch(app, json!({"generation": {"videoPollSecs": value.round() as u32}}));
    }
    let slide = Slide {
        key: "timeout",
        label: "Give up after",
        help: "A job that has not finished after this many minutes is marked as failed and no longer checked.",
        value: generation.timeout_minutes as f32,
        range: 1.0..=180.0,
        step: 1.0,
        unit: "min",
    };
    if let Some(value) = slider_setting(app, ui, slide) {
        patch(app, json!({"generation": {"timeoutMinutes": value.round() as u32}}));
    }
    widgets::section(ui, "Sending jobs", None);
    let slide = Slide {
        key: "parallel",
        label: "Parallel jobs",
        help: "How many jobs are sent at the same time. Supermachine accepts 10 new requests a minute; the queue waits when they are used up.",
        value: generation.parallel_jobs as f32,
        range: 1.0..=10.0,
        step: 1.0,
        unit: "",
    };
    if let Some(value) = slider_setting(app, ui, slide) {
        patch(app, json!({"generation": {"parallelJobs": value.round() as u32}}));
    }
}

// --- Library ---------------------------------------------------------------------------------------

fn library(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let settings = app.session.settings().library.clone();
    let root = app.session.library().root().to_path_buf();
    widgets::section(
        ui,
        "Folder",
        Some("Pictures are kept as files in this folder; the index (search, tags, ratings) sits in its .superimage subfolder."),
    );
    ui.add(egui::Label::new(RichText::new(root.display().to_string()).family(egui::FontFamily::Monospace).size(t.font.mono)).selectable(true));
    let configured = PathBuf::from(settings.dir.trim());
    let pending = if settings.dir.trim().is_empty() { superimage_platform::app_dirs().default_library } else { configured };
    if pending != root {
        banner(
            ui,
            &t.status.warn,
            Icon::Info,
            &format!("Changes to {} after a restart. Pictures already in the library stay where they are.", pending.display()),
        );
    }
    // Only a row with a button in it: an empty one would leave a gap like a missing line.
    let (pick, reset, open) = (app.platform.pick_folder.is_some(), !settings.dir.trim().is_empty(), app.platform.desktop);
    if pick || reset || open {
        folder_buttons(app, ui, &settings, &root);
    }
    cloud_settings(app, ui, t, &settings);

    ui.add_space(t.space.section);
    widgets::section(ui, "Files", None);
    let help = "Writes prompt, negative prompt, model, size, seed, steps and guidance into each PNG as a \"parameters\" text chunk, so other image tools can read them. The library's own index has them either way.";
    if let Some(on) = switch(ui, settings.embed_metadata, "Write the settings into each picture", Some(help)) {
        patch(app, json!({"library": {"embedMetadata": on}}));
    }
    let slide = Slide {
        key: "thumbnail",
        label: "Thumbnails",
        help: "Longest side of the small preview stored for each picture, in pixels. Larger looks sharper on big tiles and takes more disk space. Applies to new pictures.",
        value: settings.thumbnail_size as f32,
        range: 128.0..=1024.0,
        step: 32.0,
        unit: "px",
    };
    if let Some(value) = slider_setting(app, ui, slide) {
        patch(app, json!({"library": {"thumbnailSize": value.round() as u32}}));
    }
}

/// Change the library folder, go back to the default one, open it in the file manager.
fn folder_buttons(app: &mut App, ui: &mut Ui, settings: &superimage_core::settings::LibrarySettings, root: &Path) {
    ui.horizontal(|ui| {
        if app.platform.pick_folder.is_some() && widgets::icon_text_button(ui, Icon::Folder, "Change…", Variant::Secondary).clicked() {
            let picked = app.platform.pick_folder.as_ref().and_then(|pick| pick());
            if let Some(folder) = picked
                && patch(app, json!({"library": {"dir": folder.to_string_lossy()}}))
            {
                app.toast(NoticeKind::Info, "Library folder changed", "It takes effect after a restart.");
            }
        }
        if !settings.dir.trim().is_empty() && widgets::button(ui, "Use the default folder", Variant::Ghost).clicked() {
            patch(app, json!({"library": {"dir": ""}}));
        }
        if app.platform.desktop && widgets::button(ui, "Open the library folder", Variant::Ghost).clicked() {
            reveal(app, root);
        }
    });
}

/// Cache sizes offered, in MB.
const CACHE_SIZES: [u32; 6] = [256, 512, 1024, 2048, 5120, 10240];
/// Width of the cache size dropdown.
const CACHE_DROPDOWN: f32 = 120.0;
/// Width of the cache fill bar.
const CACHE_BAR: f32 = 160.0;

/// "312 MB", "1.5 GB".
fn size_text(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = bytes as f64 / MB;
    if mb >= 1024.0 { format!("{} GB", amount((mb / 1024.0 * 10.0).round() / 10.0)) } else { format!("{} MB", amount(mb.round())) }
}

/// Settings → Library, the cloud part: the cache of cloud pictures, the cloud folder for new
/// pictures, and the way to the sync connections.
fn cloud_settings(app: &mut App, ui: &mut Ui, t: &Tokens, settings: &superimage_core::settings::LibrarySettings) {
    ui.add_space(t.space.section);
    widgets::section(
        ui,
        "Cloud",
        Some(
            "Supermachine keeps every picture in your online gallery. These settings decide what this computer keeps of it and where new pictures go there.",
        ),
    );
    // The size is measured once off the UI thread; after that it is known at once.
    let usage = app.session.cache_usage();
    let asked = egui::Id::unique("settings-cache-asked");
    let now = ui.input(|input| input.time);
    let last: f64 = ui.ctx().data(|data| data.get_temp(asked)).unwrap_or(f64::NEG_INFINITY);
    // At most every few seconds: the size is unknown for a moment while the cache is busy.
    if usage.is_none() && !app.session.busy(&TaskKind::Other("cache".into())) && now - last > 5.0 {
        ui.ctx().data_mut(|data| data.insert_temp(asked, now));
        app.run(superimage_engine::sync::CACHE_STATUS, json!({}));
    }
    let cache_help = "Cloud thumbnails and the cloud pictures you looked at are kept here, so they show at once next time. When the cache is full, the pictures used longest ago are removed first. Clearing it removes nothing from your library or from Supermachine.";
    row(ui, "Cache", Some(cache_help), |ui, _| {
        let limit = u64::from(settings.cache_limit_mb) * 1024 * 1024;
        match usage {
            Some(usage) => {
                widgets::progress(ui, Some(usage.bytes as f32 / limit.max(1) as f32), CACHE_BAR);
                widgets::mono(ui, format!("{} of {}", size_text(usage.bytes), size_text(limit)));
            }
            None => {
                widgets::faint(ui, "Measuring…");
            }
        }
    });
    row(ui, "Cache size", None, |ui, _| {
        let mut sizes: Vec<(u32, String)> = CACHE_SIZES.iter().map(|mb| (*mb, size_text(u64::from(*mb) * 1024 * 1024))).collect();
        if !CACHE_SIZES.contains(&settings.cache_limit_mb) {
            sizes.push((settings.cache_limit_mb, size_text(u64::from(settings.cache_limit_mb) * 1024 * 1024)));
        }
        if let Some(mb) = widgets::dropdown(ui, "cache-size", "Cache size", &settings.cache_limit_mb, &sizes, CACHE_DROPDOWN) {
            patch(app, json!({"library": {"cacheLimitMb": mb}}));
        }
        let busy = app.session.busy(&TaskKind::Other("cache".into()));
        let empty = usage.is_some_and(|usage| usage.files == 0);
        let clear = ui.add_enabled(!busy && !empty, |ui: &mut Ui| widgets::button(ui, "Clear cache", Variant::Secondary));
        let clear = if busy {
            clear.on_disabled_hover_text("Working on the cache…")
        } else if empty {
            clear.on_disabled_hover_text("The cache is empty.")
        } else {
            clear.on_hover_text("Deletes the cached cloud pictures now; they are downloaded again when shown.")
        };
        if clear.clicked() && app.run(superimage_engine::sync::CACHE_CLEAR, json!({})).is_some() {
            app.toast(NoticeKind::Success, "Cache cleared", "Cloud pictures are downloaded again when shown.");
        }
    });
    let folder_help = "New pictures from this app (generations and tools) go into this folder of your Supermachine gallery; it is created when missing. Supermachine lists only the 10 newest pictures outside folders, so a folder keeps them easy to find, browse and sync. Leave it empty for no folder. Create can choose another folder per job (Advanced).";
    row(ui, "Cloud folder", Some(folder_help), |ui, _| {
        text_setting_when_done(
            app,
            ui,
            "cloud-folder",
            "Cloud folder for new pictures (empty: none)",
            &settings.cloud_folder,
            WIDE_FIELD,
            |name| json!({"library": {"cloudFolder": name}}),
        );
    });
    let connections = app.session.sync_connections();
    let sync_help = "Copies your Supermachine gallery to this computer, into the library or a folder: at start, every 15 minutes and after each generation. One way only: the API cannot upload.";
    row(ui, "Cloud sync", Some(sync_help), |ui, _| {
        let summary = match connections.len() {
            0 => "Not set up".to_owned(),
            1 => "1 connection".to_owned(),
            count => format!("{count} connections"),
        };
        widgets::muted(ui, summary);
        if widgets::named(widgets::button(ui, "Open sync…", Variant::Ghost), "Open the cloud sync settings…").clicked() {
            app.library.show_cloud_sync();
            app.go(crate::app::Page::Library);
        }
    });
}

// --- Claude ----------------------------------------------------------------------------------------

/// A task's key in the settings file ("ideas", "critique" …).
fn task_key(task: ClaudeTask) -> String {
    serde_json::to_value(task).ok().and_then(|value| value.as_str().map(str::to_owned)).unwrap_or_default()
}

/// Saves one task's switch, model and effort (all three, so a task missing from the file gets
/// its own defaults rather than the generic ones).
fn save_task(app: &mut App, task: ClaudeTask, change: impl FnOnce(&mut ClaudeTaskSettings)) {
    let mut settings = app.session.settings().claude.task(task);
    change(&mut settings);
    let key = task_key(task);
    patch(app, json!({"claude": {"tasks": {key: {"enabled": settings.enabled, "model": settings.model, "effort": settings.effort}}}}));
}

/// What Claude can and cannot judge in a picture, for the features that send pictures. From
/// Anthropic's documentation on vision (platform.claude.com, "Vision": limitations, resolution;
/// read 2026-12-02).
fn judging_pictures(ui: &mut Ui, t: &Tokens) {
    widgets::section(
        ui,
        "How well Claude judges pictures",
        Some("From Anthropic's documentation on Claude's vision. It matters for the features marked \"Sends images\" above."),
    );
    ui.add_space(t.space.tight);
    let points = [
        ("Good at", "composition, light, colour, style and mood, what a picture shows, and whether it matches its prompt."),
        (
            "Less reliable",
            "on very small pictures (under about 200 px), blurry or rotated ones, exact counts of many small things, and exact positions.",
        ),
        ("Cannot", "tell whether a picture was made by AI, or name the people in it."),
        (
            "Large pictures",
            "are scaled down to 1568 px (2576 px on the newest models) before Claude sees them: sending more costs more and shows nothing new.",
        ),
    ];
    for (label, text) in points {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = t.space.tight;
            ui.label(RichText::new(label).family(theme::semibold()).size(t.font.label).color(t.text.normal));
            ui.label(RichText::new(text).size(t.font.label).color(t.text.muted));
        });
    }
    widgets::faint(ui, "Treat Claude's verdict as a second opinion: look before you delete or rate many pictures by it.");
}

fn claude(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let settings = app.session.settings().claude.clone();
    let help = "Off: no Claude buttons anywhere and nothing is sent to Claude. Claude runs through Claude Code on this computer, on your Claude plan or API key.";
    if let Some(on) = switch(ui, settings.enabled, "Use Claude", Some(help)) {
        patch(app, json!({"claude": {"enabled": on}}));
    }
    ui.add_space(t.space.item);
    widgets::section(
        ui,
        "Claude Code",
        Some("The features call the claude command line program (Claude Code). Install it and sign in once in a terminal."),
    );
    claude_status(app, ui, t);
    row(ui, "Program", Some("Leave empty to look on the PATH and in the usual install folders. A change takes effect after a restart."), |ui, _| {
        if let Some(path) = text_setting(app, ui, "claude-path", "Path to claude (empty: find it)", &settings.cli_path, WIDE_FIELD) {
            patch(app, json!({"claude": {"cliPath": path}}));
        }
    });

    ui.add_space(t.space.section);
    widgets::section(
        ui,
        "Features",
        Some(
            "Each feature has its own switch, model and effort. Stronger models (opus, fable) write better and cost more of your Claude usage; haiku is quick and light. Effort: how long Claude thinks; Default lets Claude Code decide.",
        ),
    );
    ui.add_enabled_ui(settings.enabled, |ui| claude_tasks(app, ui, t));

    ui.add_space(t.space.section);
    judging_pictures(ui, t);

    ui.add_space(t.space.section);
    widgets::section(ui, "Requests", None);
    let slide = Slide {
        key: "claude-image",
        label: "Image size",
        help: "Pictures are made smaller before Claude sees them (longest side, in pixels). Smaller costs fewer tokens; 768 is plenty to judge composition and style. Under about 200 px Claude makes more mistakes, and above 1568 px (2576 px on the newest models) Claude scales a picture down itself.",
        value: settings.image_max_side as f32,
        range: 256.0..=2048.0,
        step: 64.0,
        unit: "px",
    };
    if let Some(value) = slider_setting(app, ui, slide) {
        patch(app, json!({"claude": {"imageMaxSide": value.round() as u32}}));
    }
    let slide = Slide {
        key: "claude-timeout",
        label: "Timeout",
        help: "Seconds before a Claude request is given up. The creative director has its own hour.",
        value: settings.timeout_secs as f32,
        range: 20.0..=1800.0,
        step: 10.0,
        unit: "s",
    };
    if let Some(value) = slider_setting(app, ui, slide) {
        patch(app, json!({"claude": {"timeoutSecs": value.round() as u32}}));
    }
    let slide = Slide {
        key: "claude-ideas",
        label: "Ideas",
        help: "How many prompts \"Idea to prompts\" writes per request.",
        value: settings.idea_count as f32,
        range: 1.0..=12.0,
        step: 1.0,
        unit: "prompts",
    };
    if let Some(value) = slider_setting(app, ui, slide) {
        patch(app, json!({"claude": {"ideaCount": value.round() as u32}}));
    }
    ui.add_space(t.space.item);
    ui.horizontal(|ui| {
        widgets::hud(ui, "House style");
        widgets::info(ui, "Added to every prompt Claude writes: a look you always want, words to avoid, how long prompts should be.");
    });
    let mut text = settings.house_style.clone();
    let response = widgets::text_area(
        ui,
        &mut text,
        "e.g. Always natural light, muted colours. Never text or watermarks.",
        3,
        egui::Id::unique("settings-house-style"),
    );
    // Saved as it is typed: see `text_setting`.
    if response.changed() {
        patch(app, json!({"claude": {"houseStyle": text}}));
    }
}

fn claude_status(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let checking = app.session.busy(&TaskKind::ClaudeCheck);
    let status = app.session.claude().status.clone();
    ui.horizontal(|ui| {
        match &status {
            Some(Ok((path, version))) => {
                icons::show(ui, Icon::Check, t.size.icon_sm, t.status.good.fg);
                ui.label(RichText::new(format!("Claude Code {version}")).size(t.font.label).color(t.status.good.fg)).on_hover_text(path);
            }
            Some(Err(_)) => {
                icons::show(ui, Icon::Warning, t.size.icon_sm, t.status.bad.fg);
                ui.label(RichText::new("Not available").size(t.font.label).color(t.status.bad.fg));
            }
            None if checking => {
                widgets::progress(ui, None, t.size.thumb / 2.0);
                widgets::muted(ui, "Looking for Claude Code…");
            }
            None => {
                widgets::muted(ui, "Not checked yet.");
            }
        }
        ui.add_space(t.space.item);
        let response = ui.add_enabled_ui(!checking, |ui| widgets::icon_text_button(ui, Icon::Refresh, "Check again", Variant::Secondary)).inner;
        if response.on_hover_text("Finds Claude Code and asks for its version.").clicked() {
            app.run(c::CLAUDE_CHECK, json!({}));
        }
    });
    match &status {
        Some(Ok((path, _))) => {
            widgets::faint(ui, path.as_str());
        }
        Some(Err(error)) => banner(ui, &t.status.bad, Icon::Warning, error),
        None => {}
    }
}

fn claude_tasks(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let settings = app.session.settings().claude.clone();
    egui::Grid::new("claude-tasks").num_columns(3).spacing(egui::vec2(t.space.section, t.space.stack)).show(ui, |ui| {
        widgets::hud(ui, "Feature");
        widgets::hud(ui, "Model");
        ui.horizontal(|ui| {
            widgets::hud(ui, "Effort");
            widgets::info(ui, "How long Claude thinks before it answers. Higher can be better for planning (storyboard, director) and costs more usage. Default: Claude Code's choice.");
        });
        ui.end_row();
        for task in ClaudeTask::ALL {
            let current = settings.task(task);
            ui.horizontal(|ui| {
                let mut on = current.enabled;
                if widgets::toggle(ui, &mut on, task.label()).changed() {
                    save_task(app, task, |task| task.enabled = on);
                }
                widgets::info(ui, task.help());
                if task.sends_images() {
                    widgets::badge(ui, "Sends images", t.status.warn.fg)
                        .on_hover_text("This feature shows Claude your pictures, which costs more tokens per request. It starts switched off.");
                }
            });
            ui.horizontal(|ui| model_cell(app, ui, task, &current));
            let efforts: Vec<(String, String)> =
                [("", "Default"), ("low", "Low"), ("medium", "Medium"), ("high", "High"), ("xhigh", "Extra high"), ("max", "Max")].iter().map(|(value, text)| ((*value).to_owned(), (*text).to_owned())).collect();
            let id = format!("claude-effort-{}", task_key(task));
            if let Some(effort) = widgets::dropdown(ui, &id, &format!("Effort for {}", task.label()), &current.effort, &efforts, EFFORT_DROPDOWN) {
                save_task(app, task, |task| task.effort = effort);
            }
            ui.end_row();
        }
    });
}

fn model_cell(app: &mut App, ui: &mut Ui, task: ClaudeTask, current: &ClaudeTaskSettings) {
    let alias = MODEL_ALIASES.contains(&current.model.as_str());
    let custom = !alias || app.settings.custom_model.contains(&task);
    let shown = if custom { CUSTOM_MODEL.to_owned() } else { current.model.clone() };
    let mut options: Vec<(String, String)> = MODEL_ALIASES.iter().map(|name| ((*name).to_owned(), (*name).to_owned())).collect();
    options.push((CUSTOM_MODEL.to_owned(), "custom…".to_owned()));
    let key = task_key(task);
    let draft_key = format!("claude-model-{key}");
    if let Some(picked) =
        widgets::dropdown(ui, &format!("claude-model-{key}"), &format!("Model for {}", task.label()), &shown, &options, MODEL_DROPDOWN)
    {
        if picked == CUSTOM_MODEL {
            app.settings.custom_model.insert(task);
        } else {
            app.settings.custom_model.remove(&task);
            app.settings.drafts.remove(&draft_key);
            save_task(app, task, |task| task.model = picked);
        }
    }
    if custom {
        let mut text = app.settings.drafts.get(&draft_key).cloned().unwrap_or_else(|| if alias { String::new() } else { current.model.clone() });
        let response = widgets::text_field(ui, &mut text, &format!("Model name for {}", task.label()), CUSTOM_MODEL_FIELD)
            .on_hover_text("A full model name, e.g. claude-sonnet-4-5.");
        // Saved as it is typed: see `text_setting`.
        if response.changed() {
            app.settings.drafts.insert(draft_key.clone(), text.clone());
            let name = text.trim().to_owned();
            if !name.is_empty() && name != current.model {
                save_task(app, task, |task| task.model = name);
            }
        }
        if !response.has_focus() {
            app.settings.drafts.remove(&draft_key);
        }
    }
}

// --- Notifications ---------------------------------------------------------------------------------

fn notifications(app: &mut App, ui: &mut Ui) {
    let settings = app.session.settings().notifications.clone();
    widgets::section(
        ui,
        "Desktop notifications",
        Some("A notification when a job or a batch finishes, or fails. Messages inside the window appear either way."),
    );
    if let Some(on) = switch(ui, settings.enabled, "Notify when jobs finish", None) {
        patch(app, json!({"notifications": {"enabled": on}}));
    }
    ui.add_enabled_ui(settings.enabled, |ui| {
        if let Some(on) = switch(
            ui,
            settings.only_in_background,
            "Only while the window is in the background",
            Some("No notification while you are looking at the app."),
        ) {
            patch(app, json!({"notifications": {"onlyInBackground": on}}));
        }
        if let Some(on) = switch(ui, settings.sound, "Play a sound", Some("The system's notification sound.")) {
            patch(app, json!({"notifications": {"sound": on}}));
        }
    });
    let t = Tokens::get(ui.ctx());
    ui.add_space(t.space.item);
    let response =
        ui.add_enabled_ui(app.platform.desktop && settings.enabled, |ui| widgets::button(ui, "Send a test notification", Variant::Secondary)).inner;
    let response = if app.platform.desktop { response } else { response.on_disabled_hover_text("Only in the app window.") };
    if response.clicked() {
        superimage_platform::notify("SuperImage Studio", "Notifications work. You will see one like this when a job finishes.", settings.sound);
        app.toast(NoticeKind::Info, "Test notification sent", "If none appeared, check the system's notification settings for SuperImage Studio.");
    }
}

// --- Integrations ----------------------------------------------------------------------------------

/// The `superimage-cli` executable agents start.
fn cli_exe(app: &App) -> Option<PathBuf> {
    app.session.cli_exe().filter(|path| path.is_file()).or_else(|| superimage_platform::current_exe_sibling("superimage-cli"))
}

/// The command that registers the MCP server for the current user.
pub fn mcp_command(cli: Option<&Path>) -> String {
    let program = cli.map_or_else(|| "superimage-cli".to_owned(), |path| format!("\"{}\"", path.display()));
    format!("claude mcp add --scope user superimage -- {program} mcp")
}

fn integrations(app: &mut App, ui: &mut Ui, t: &Tokens) {
    widgets::section(
        ui,
        "Claude Code (MCP)",
        Some(
            "MCP is how Claude Code uses other programs. Registered once, every Claude Code session on this computer can use SuperImage Studio's tools.",
        ),
    );
    paragraph(ui, "Claude Code can generate, search your library and drive this window. Your limits and the ask-before amounts apply to it as well.");
    ui.add_space(t.space.item);
    let cli = cli_exe(app);
    let command = mcp_command(cli.as_deref());
    Frame::new()
        .fill(t.surface.sunken)
        .stroke(t.hairline())
        .corner_radius(CornerRadius::same(t.radius.control))
        .inner_margin(Margin::same(t.space.pad_control as i8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(RichText::new(&command).family(egui::FontFamily::Monospace).size(t.font.mono)).selectable(true).wrap());
        });
    if cli.is_none() {
        banner(
            ui,
            &t.status.warn,
            Icon::Warning,
            "superimage-cli was not found next to the app, so the command names it without a folder. That works only if it is on your PATH.",
        );
    }
    ui.add_space(t.space.stack);
    let running = matches!(app.settings.register, Register::Running(_));
    ui.horizontal(|ui| {
        if widgets::icon_text_button(ui, Icon::Copy, "Copy command", Variant::Secondary).clicked() {
            ui.ctx().copy_text(command.clone());
            app.toast(NoticeKind::Success, "Copied", "Paste it into a terminal to register SuperImage Studio with Claude Code.");
        }
        let response = ui.add_enabled_ui(!running, |ui| widgets::button(ui, "Register with Claude Code", Variant::Primary)).inner;
        if response.on_hover_text("Runs the command above for you.").clicked() {
            start_register(app, cli.clone());
        }
    });
    match &app.settings.register {
        Register::Idle => {}
        Register::Running(_) => {
            ui.horizontal(|ui| {
                widgets::progress(ui, None, t.size.thumb / 2.0);
                widgets::muted(ui, "Registering…");
            });
        }
        Register::Done(Ok(output)) => {
            let text = "Registered. Start a new Claude Code session and ask it to use SuperImage Studio.".to_owned();
            banner(ui, &t.status.good, Icon::Check, &text);
            if !output.trim().is_empty() {
                widgets::faint(ui, output.trim());
            }
        }
        Register::Done(Err(error)) => {
            let hint = if error.contains("already exists") {
                "\nIt is registered already. To replace it, run: claude mcp remove superimage -s user"
            } else {
                ""
            };
            banner(ui, &t.status.bad, Icon::Warning, &format!("{error}{hint}"));
        }
    }

    ui.add_space(t.space.section);
    widgets::section(ui, "Control channel", Some("A local connection (127.0.0.1) that needs a token from a file only your user account can read."));
    paragraph(
        ui,
        "While the window is open, superimage-cli and Claude Code reach it through the control channel, so their results show up here at once. Start the app with superimage --no-control to turn it off.",
    );
}

fn start_register(app: &mut App, cli: Option<PathBuf>) {
    let configured = app.session.settings().claude.cli_path.trim().to_owned();
    let checked = match &app.session.claude().status {
        Some(Ok((path, _))) => Some(PathBuf::from(path)),
        _ => None,
    };
    let claude = checked
        .filter(|path| path.is_file())
        .or_else(|| superimage_claude::locate::find(Some(Path::new(&configured))))
        .or_else(|| superimage_platform::find_on_path("claude", &[]));
    let Some(claude) = claude else {
        app.settings.register = Register::Done(Err("Claude Code was not found. Install it, or set its path in Settings → Claude.".into()));
        return;
    };
    let program = cli.unwrap_or_else(|| PathBuf::from("superimage-cli"));
    let (sender, receiver) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new().name("superimage-mcp-add".into()).spawn(move || {
        let _ = sender.send(register(&claude, &program));
    });
    app.settings.register = match spawned {
        Ok(_) => Register::Running(receiver),
        Err(error) => Register::Done(Err(format!("Couldn't start: {error}"))),
    };
}

/// Runs `claude mcp add --scope user superimage -- <cli> mcp` and waits (at most
/// [`REGISTER_TIMEOUT`]). Worker thread only.
fn register(claude: &Path, cli: &Path) -> Result<String, String> {
    let mut command = std::process::Command::new(claude);
    command.args(["mcp", "add", "--scope", "user", "superimage", "--"]).arg(cli).arg("mcp");
    command.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|error| format!("Couldn't run {}: {error}", claude.display()))?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() > REGISTER_TIMEOUT => {
                let _ = child.kill();
                return Err("Claude Code did not answer within a minute.".into());
            }
            Ok(None) => std::thread::sleep(REGISTER_POLL),
            Err(error) => return Err(format!("Couldn't wait for Claude Code: {error}")),
        }
    }
    let output = child.wait_with_output().map_err(|error| format!("Couldn't read Claude Code's answer: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if output.status.success() {
        Ok(stdout)
    } else if !stderr.is_empty() {
        Err(stderr)
    } else if !stdout.is_empty() {
        Err(stdout)
    } else {
        Err(format!("claude mcp add ended with {}", output.status))
    }
}

fn poll_register(app: &mut App) {
    let Register::Running(receiver) = &app.settings.register else { return };
    match receiver.try_recv() {
        Ok(result) => app.settings.register = Register::Done(result),
        Err(TryRecvError::Empty) => {}
        Err(TryRecvError::Disconnected) => app.settings.register = Register::Done(Err("The registration stopped unexpectedly.".into())),
    }
}

// --- Appearance ------------------------------------------------------------------------------------

fn appearance(app: &mut App, ui: &mut Ui) {
    widgets::section(ui, "Colours", Some("Like the system follows your system's light or dark mode, also when it changes while the app runs."));
    ui.horizontal(|ui| {
        for option in [Appearance::System, Appearance::Light, Appearance::Dark] {
            if widgets::chip(ui, option.label(), app.ui.appearance == option).clicked() {
                app.ui.appearance = option;
            }
        }
    });
    widgets::section(ui, "Density", Some("Compact fits more on the screen; Comfortable gives controls and text more room."));
    ui.horizontal(|ui| {
        for (option, label) in [(Density::Compact, "Compact"), (Density::Comfortable, "Comfortable")] {
            if widgets::chip(ui, label, app.ui.density == option).clicked() {
                app.ui.density = option;
            }
        }
    });
    widgets::section(
        ui,
        "Motion",
        Some(
            "Hover highlights, panels and new pictures fade and move softly (a quarter of a second at most). Reduced motion turns every animation off.",
        ),
    );
    let mut reduced = app.ui.reduced_motion;
    if widgets::toggle(ui, &mut reduced, "Reduced motion").changed() {
        app.ui.reduced_motion = reduced;
    }
    widgets::section(ui, "Pictures", None);
    row(ui, "Tile size", Some("How large pictures are shown in the Create feed and the Library."), |ui, _| {
        let mut size = app.ui.thumb_size;
        if widgets::slider_flush(ui, &mut size, 96.0..=360.0, 4.0, SLIDER, "Tile size").changed() {
            app.ui.thumb_size = size;
        }
        widgets::mono(ui, format!("{}", size.round()));
    });
}

// --- Updates ---------------------------------------------------------------------------------------

fn updates(app: &mut App, ui: &mut Ui, t: &Tokens) {
    let settings = app.session.settings().updates.clone();
    let help = "At most every 12 hours the app asks GitHub for the newest release: one request, nothing about you or your pictures is sent.";
    if let Some(on) = switch(ui, settings.check_on_start, "Look for a new version when the app starts", Some(help)) {
        patch(app, json!({"updates": {"checkOnStart": on}}));
    }
    let auto_help = "A new version downloads in the background and is checked against its release's checksums. It installs when you close the app, or at once with Restart to update in the title bar; the app starts again by itself. A restart waits until the queue is empty.";
    let auto =
        ui.add_enabled_ui(settings.check_on_start, |ui| switch(ui, settings.auto_install, "Install updates automatically", Some(auto_help))).inner;
    if let Some(on) = auto {
        patch(app, json!({"updates": {"autoInstall": on}}));
    }
    ui.add_space(t.space.item);
    fact(ui, "This version", updater::CURRENT_VERSION);
    let last = if settings.last_check > 0 { super::when(settings.last_check.saturating_mul(1000)) } else { "never".to_owned() };
    fact(ui, "Last check", &last);
    let busy = app.updater.busy();
    let response = ui.add_enabled_ui(!busy, |ui| widgets::icon_text_button(ui, Icon::Refresh, "Check now", Variant::Secondary)).inner;
    if response.clicked() {
        updater::check_now(app, &ui.ctx().clone());
    }
    ui.add_space(t.space.item);
    match app.updater.state().clone() {
        UpdateState::Idle => {}
        UpdateState::Checking => {
            ui.horizontal(|ui| {
                widgets::progress(ui, None, t.size.thumb / 2.0);
                widgets::muted(ui, "Looking for a newer version…");
            });
        }
        UpdateState::UpToDate { latest } => {
            let text = match latest {
                Some(_) => "You have the newest version.".to_owned(),
                None => "No release has been published yet.".to_owned(),
            };
            banner(ui, &t.status.good, Icon::Check, &text);
        }
        UpdateState::Available(release) => available(app, ui, t, &release, &settings.skipped_version),
        UpdateState::Downloading(release) => {
            ui.horizontal(|ui| {
                widgets::progress(ui, None, t.size.thumb / 2.0);
                widgets::muted(ui, format!("Downloading and checking version {}…", release.version));
            });
        }
        UpdateState::Pending { release, .. } => {
            banner(
                ui,
                &t.status.good,
                Icon::Check,
                &format!("Version {} is downloaded and checked. It installs when you close the app.", release.version),
            );
            ui.add_space(t.space.stack);
            if widgets::icon_text_button(ui, Icon::Refresh, "Restart to update", Variant::Primary).clicked() {
                updater::restart_to_update(app, &ui.ctx().clone());
            }
        }
        UpdateState::Ready { release, path, note } => {
            banner(ui, &t.status.good, Icon::Check, &format!("Version {}: {note}", release.version));
            widgets::faint(ui, path.display().to_string());
            if app.platform.desktop && widgets::button(ui, "Show the file", Variant::Ghost).clicked() {
                reveal(app, &path);
            }
        }
        UpdateState::Failed(error) => banner(ui, &t.status.bad, Icon::Warning, &error),
    }
    if !settings.skipped_version.is_empty() {
        ui.horizontal(|ui| {
            widgets::faint(ui, format!("Skipped version: {}", settings.skipped_version));
            if widgets::button(ui, "Remind me again", Variant::Ghost).clicked() {
                patch(app, json!({"updates": {"skippedVersion": ""}}));
            }
        });
    }
    ui.add_space(t.space.section);
    widgets::section(ui, "About the downloads", None);
    paragraph(
        ui,
        "The builds are not code-signed, so Windows and macOS may warn before installing. The download is checked against the checksum list published with the release: that catches broken or incomplete downloads, it does not prove who made the file.",
    );
}

fn available(app: &mut App, ui: &mut Ui, t: &Tokens, release: &superimage_api::updates::Release, skipped: &str) {
    let ctx = ui.ctx().clone();
    widgets::card_frame(t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Version {} is available", release.version)).family(theme::semibold()).size(t.font.title));
            if release.version == skipped.trim_start_matches(['v', 'V']) {
                widgets::badge(ui, "Skipped", t.text.muted);
            }
        });
        let published = release.published_at.split('T').next().unwrap_or_default();
        if !published.is_empty() {
            widgets::faint(ui, format!("Published {published}"));
        }
        if !release.notes.trim().is_empty() {
            egui::CollapsingHeader::new(RichText::new("WHAT IS NEW").family(theme::hud()).size(t.font.hud).color(t.text.faint))
                .id_salt("release-notes")
                .show(ui, |ui| {
                    let notes: String = release.notes.chars().take(NOTES_LIMIT).collect();
                    ui.add(egui::Label::new(RichText::new(notes).size(t.font.label).color(t.text.muted)).selectable(true).wrap());
                });
        }
        ui.add_space(t.space.stack);
        let plan = updater::plan_for(release);
        let what = match plan {
            Install::Msi => "Downloads the installer, checks it, and restarts the app with the new version (once the queue is empty).",
            Install::Dmg => "Downloads the disk image, checks it and opens it; you drag the app to Applications.",
            Install::AppImage => "Downloads the new AppImage, checks it and puts it in place of this one; a restart finishes.",
            Install::ReleasePage => "There is no automatic update for this system; the release page has the downloads.",
        };
        paragraph(ui, what);
        ui.horizontal(|ui| {
            if plan == Install::ReleasePage {
                if widgets::button(ui, "Open the release page", Variant::Primary).clicked() {
                    updater::open_release_page(app, release);
                }
            } else {
                if widgets::icon_text_button(ui, Icon::Download, "Download and install", Variant::Primary).clicked() {
                    updater::download(app, &ctx);
                }
                if widgets::button(ui, "Release page", Variant::Ghost).clicked() {
                    updater::open_release_page(app, release);
                }
            }
            if release.version != skipped.trim_start_matches(['v', 'V']) && widgets::button(ui, "Skip this version", Variant::Ghost).clicked() {
                updater::skip(app);
            }
        });
    });
}

// --- About -----------------------------------------------------------------------------------------

fn about(app: &mut App, ui: &mut Ui, t: &Tokens) {
    ui.label(RichText::new(crate::APP_NAME).family(theme::display()).size(t.font.heading));
    paragraph(ui, "An independent, unofficial client for supermachine.art. It is not made by or affiliated with Supermachine.");
    ui.add_space(t.space.item);
    fact(ui, "Version", updater::CURRENT_VERSION);
    fact(ui, "Licence", "GPL-3.0-or-later");
    let repository = format!("https://github.com/{}", crate::REPOSITORY);
    row(ui, "Source", None, |ui, _| link(app, ui, &repository, &repository));

    ui.add_space(t.space.section);
    widgets::section(ui, "Credits", None);
    paragraph(ui, "Fonts: Geist and Geist Mono, under the SIL Open Font License 1.1.");
    paragraph(ui, "Icons: Nucleo, licensed to the project owner. They are not open source and not covered by the GPL.");
    paragraph(ui, "Look: inspired by ArtCraft's Studio style (tokens and architecture published under MIT/Apache-2.0).");

    ui.add_space(t.space.section);
    widgets::section(
        ui,
        "Where files are kept",
        Some("SUPERIMAGE_CONFIG_DIR and SUPERIMAGE_DATA_DIR move these folders; a file named \"portable\" next to the app keeps them beside it."),
    );
    let services = app.session.services();
    let folders = [
        ("Settings", services.config_dir.clone()),
        ("Data", services.data_dir.clone()),
        ("Cache", superimage_platform::app_dirs().cache),
        ("Library", app.session.library().root().to_path_buf()),
    ];
    for (label, path) in folders {
        row(ui, label, None, |ui, _| {
            ui.add(
                egui::Label::new(RichText::new(path.display().to_string()).family(egui::FontFamily::Monospace).size(t.font.mono))
                    .selectable(true)
                    .truncate(),
            );
            if app.platform.desktop && widgets::button(ui, &format!("Open the {} folder", label.to_lowercase()), Variant::Ghost).clicked() {
                reveal(app, &path);
            }
        });
    }
}
