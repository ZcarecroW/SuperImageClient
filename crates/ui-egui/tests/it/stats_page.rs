//! The Usage page.

use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::{By, NodeT as _, Queryable as _};
use superimage_core::cost::amount;
use superimage_ui_egui::App;
use superimage_ui_egui::app::Page;

use super::fixture;
use super::settle;

/// The accessible name of the one chart (an image, or the budget's meter) whose name contains
/// `part`.
fn chart(harness: &Harness<'static, App>, part: &str) -> String {
    let chart = harness.query(By::new().role(Role::Image).label_contains(part));
    chart.unwrap_or_else(|| harness.get(By::new().role(Role::ProgressIndicator).label_contains(part))).accesskit_node().label().unwrap_or_default()
}

/// The number written before " in all" in a chart's summary ("…, 1,234 in all, …").
fn in_all(summary: &str) -> f64 {
    let head = summary.split(" in all").next().unwrap_or_default();
    let number = head.rsplit(' ').next().unwrap_or_default().replace(',', "");
    number.parse().unwrap_or_else(|_| panic!("no total in {summary:?}"))
}

fn usage_page() -> Harness<'static, App> {
    let mut harness = super::harness(fixture::with_usage_history(4));
    harness.state_mut().go(Page::Stats);
    settle(&mut harness);
    harness
}

#[test]
fn the_usage_page_shows_the_credits_the_generation_spent() {
    let mut harness = super::harness(fixture::with_images(2));
    // The fixture made two 512×512 images with Mock General: price them from the catalog.
    let session = &harness.state().session;
    let model = session.catalog().find("Mock General").expect("the mock catalog has the model");
    let expected = superimage_core::cost::classic(model, 512, 512, 2).cost.credits;
    assert!(expected > 0.0);

    harness.state_mut().go(Page::Stats);
    settle(&mut harness);
    harness.get_by_value(&format!("Credits spent (last 30 days): {}", amount(expected)));
    harness.get_by_value("Images (last 30 days): 2");

    harness.get_by_label("7 days").click();
    settle(&mut harness);
    harness.get_by_value(&format!("Credits spent (last 7 days): {}", amount(expected)));
}

#[test]
fn the_budget_meter_shows_todays_share_of_the_daily_limit() {
    let mut harness = usage_page();
    let spent = harness.state().session.spent().today.credits;
    let limit = harness.state().session.settings().budget.daily_credits.expect("the fixture sets a daily limit");
    assert!(spent > 0.0 && spent < limit, "the fixture spends part of the limit today");
    let meter = chart(&harness, "Budget meter");
    assert!(meter.contains(&format!("({:.0} %)", spent / limit * 100.0)), "{meter}");
    assert!(meter.contains("resets at midnight"), "{meter}");

    // Without limits there is no meter, and the card offers to set one.
    harness
        .state_mut()
        .run(superimage_engine::commands::SETTINGS_UPDATE, serde_json::json!({"patch": {"budget": {"dailyCredits": null, "dailyGems": null}}}));
    settle(&mut harness);
    assert!(harness.query(By::new().label_contains("Budget meter")).is_none());
    harness.get_by_label("No spending limit set");
    harness.get_by_label("Set a spending limit in Settings → Costs").click();
    settle(&mut harness);
    assert_eq!(harness.state().ui.page, Page::Settings, "the button opens the settings");
}

#[test]
fn a_legend_chip_takes_its_model_out_of_the_stacked_chart() {
    let mut harness = usage_page();
    let before = chart(&harness, "per day by model");
    let chip = By::new().role(Role::CheckBox).label("Flux Dev");
    assert_eq!(harness.get(chip.clone()).accesskit_node().toggled(), Some(egui::accesskit::Toggled::True));
    harness.get(chip.clone()).click();
    settle(&mut harness);
    let after = chart(&harness, "per day by model");
    assert_eq!(harness.get(chip.clone()).accesskit_node().toggled(), Some(egui::accesskit::Toggled::False));
    assert!(after.contains("hidden: Flux Dev"), "{after}");
    assert!(in_all(&after) < in_all(&before), "the stack loses Flux Dev's credits: {before} → {after}");

    harness.get(chip).click();
    settle(&mut harness);
    assert_eq!(chart(&harness, "per day by model"), before, "switched on again, the chart is whole");
}

#[test]
fn every_chart_has_a_numbers_twin_and_claude_is_listed_by_feature() {
    let mut harness = usage_page();
    for title in ["Budget", "This month", "Share of spending", "Spending per day", "Top models", "Claude this session"] {
        // The lower cards are below the window: scroll them in before the click.
        let show = format!("Show the numbers: {title}");
        harness.get_by_label(&show).scroll_to_me();
        harness.run();
        harness.get_by_label(&show).click();
        settle(&mut harness);
        harness.get_by_label(&format!("Show the chart: {title}"));
    }
    assert!(harness.query(By::new().role(Role::Image).label_contains("per day by model")).is_none(), "the table replaces the chart");

    let claude = harness.state().session.claude();
    assert!(claude.by_feature.len() >= 2, "the fixture asked several features");
    let features: f64 = claude.by_feature.iter().map(|spend| spend.cost_usd).sum();
    assert!((features - claude.cost_usd).abs() < 1e-9, "the features add up to the session");
    let rows: Vec<String> = claude.by_feature.iter().map(|spend| format!("{}, answers: {},", spend.task.label(), spend.answers)).collect();
    for row in rows {
        harness.get(By::new().label_contains(&row));
    }
}
