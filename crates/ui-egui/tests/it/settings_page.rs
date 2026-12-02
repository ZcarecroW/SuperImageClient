//! The Settings page through its controls: what a click or a typed value changes in the settings.

use egui::{Key, Modifiers};
use egui_kittest::kittest::Queryable as _;
use superimage_core::ClaudeTask;
use superimage_ui_egui::app::Page;
use superimage_ui_egui::pages::settings::Section;

use crate::fixture::with_images;

fn on_section(section: Section) -> egui_kittest::Harness<'static, superimage_ui_egui::App> {
    let mut harness = crate::harness(with_images(0));
    harness.state_mut().settings.open(section);
    harness.state_mut().go(Page::Settings);
    // Background work (the account, the Claude check) finishes at any moment and may move the
    // rows: wait for it, so a click lands on the control it names.
    crate::settle(&mut harness);
    harness
}

/// Replaces the text of the focused field.
fn retype(harness: &mut egui_kittest::Harness<'static, superimage_ui_egui::App>, label: &str, text: &str) {
    harness.get_by_label(label).focus();
    harness.run();
    harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    harness.get_by_label(label).type_text(text);
    harness.run();
}

#[test]
fn typing_an_ask_before_amount_saves_it_and_only_it() {
    let mut harness = on_section(Section::Costs);
    let before = harness.state().session.settings().budget.clone();
    assert!((before.confirm_above_credits - 35.0).abs() > 1e-9, "the test needs a value other than the current one");
    retype(&mut harness, "Ask above this many credits", "35");
    let after = harness.state().session.settings().budget.clone();
    assert!((after.confirm_above_credits - 35.0).abs() < 1e-9, "saved: {}", after.confirm_above_credits);
    assert_eq!(after.confirm_above_gems, before.confirm_above_gems, "the gem amount is untouched");
    // Half-typed text that is not a number changes nothing.
    retype(&mut harness, "Ask above this many credits", "3x");
    assert!((harness.state().session.settings().budget.confirm_above_credits - 35.0).abs() < 1e-9);
}

#[test]
fn switching_a_limit_on_sets_a_limit_and_off_removes_it() {
    let mut harness = on_section(Section::Costs);
    assert_eq!(harness.state().session.settings().budget.daily_credits, None);
    harness.get_by_label("Limit credits per day").click();
    harness.run();
    let limit = harness.state().session.settings().budget.daily_credits;
    assert!(limit.is_some_and(|limit| limit > 0.0), "{limit:?}");
    retype(&mut harness, "Credits per day", "12");
    assert_eq!(harness.state().session.settings().budget.daily_credits, Some(12.0));
    harness.get_by_label("Limit credits per day").click();
    harness.run();
    assert_eq!(harness.state().session.settings().budget.daily_credits, None);
}

#[test]
fn a_claude_feature_is_switched_on_and_gets_its_own_model() {
    let mut harness = on_section(Section::Claude);
    let before = harness.state().session.settings().claude.clone();
    assert!(!before.task(ClaudeTask::Critique).enabled, "image features start switched off");
    harness.get_by_label("Critique image").click();
    harness.run();
    assert!(harness.state().session.settings().claude.task(ClaudeTask::Critique).enabled);
    harness.get_by_label("Model for Critique image").click();
    harness.run();
    harness.get_by_label("fable").click();
    harness.run();
    let after = harness.state().session.settings().claude.clone();
    let critique = after.task(ClaudeTask::Critique);
    assert_eq!(critique.model, "fable");
    assert!(critique.enabled, "choosing a model keeps the switch");
    for task in ClaudeTask::ALL.into_iter().filter(|task| *task != ClaudeTask::Critique) {
        assert_eq!(after.task(task), before.task(task), "{task:?} is untouched");
    }
}

#[test]
fn renaming_a_profile_through_the_dialog_renames_it() {
    let mut harness = on_section(Section::Accounts);
    let id = harness.state().session.active_profile_id();
    harness.get_by_label("Rename Test…").click();
    harness.run();
    assert!(harness.state().dialog.is_some(), "the dialog opened");
    retype(&mut harness, "Account name", "Studio account");
    harness.get_by_label("OK").click();
    harness.run();
    assert!(harness.state().dialog.is_none(), "the dialog closed");
    let profile = harness.state().session.settings().profiles.iter().find(|profile| profile.id == id).cloned().unwrap();
    assert_eq!(profile.name, "Studio account");
}

#[test]
fn removing_a_profile_asks_first() {
    let mut harness = on_section(Section::Accounts);
    harness.get_by_label("Remove Test…").click();
    harness.run();
    assert_eq!(harness.state().session.settings().profiles.len(), 1, "one click only asks");
    harness.get_by_label("Remove account").click();
    harness.run();
    assert!(harness.state().session.settings().profiles.is_empty());
}

#[test]
fn the_mcp_command_quotes_the_program_and_falls_back_to_its_name() {
    use superimage_ui_egui::pages::settings::mcp_command;
    let path = std::path::Path::new("C:/Program Files/SuperImage/superimage-cli.exe");
    assert_eq!(mcp_command(Some(path)), "claude mcp add --scope user superimage -- \"C:/Program Files/SuperImage/superimage-cli.exe\" mcp");
    assert_eq!(mcp_command(None), "claude mcp add --scope user superimage -- superimage-cli mcp");
}

#[test]
fn every_section_draws_with_named_controls() {
    let mut harness = on_section(Section::Accounts);
    for section in Section::ALL {
        harness.state_mut().settings.open(section);
        harness.run();
    }
}
