//! The Usage page.

use egui_kittest::kittest::Queryable as _;
use superimage_core::cost::amount;
use superimage_ui_egui::app::Page;

use super::fixture;
use super::queue_page::settle;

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
    harness.get_by_value("Jobs (last 30 days): 1");

    harness.get_by_label("7 days").click();
    settle(&mut harness);
    harness.get_by_value(&format!("Credits spent (last 7 days): {}", amount(expected)));
}
