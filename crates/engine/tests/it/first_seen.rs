//! "Newest": when each model was first listed, recorded at every catalog refresh.

use std::sync::Arc;

use serde_json::{Value, json};
use superimage_api::MockApi;
use superimage_claude::MockClaude;
use superimage_core::first_seen::{Listed, START_ORDER_AT};
use superimage_core::{ModelKind, RemoteId, now_millis};
use superimage_engine::Session;
use superimage_engine::commands as c;

use crate::{fixture, services, settle, temp_dir};

fn titles(list: &Value) -> Vec<&str> {
    list.as_array().map(|models| models.iter().filter_map(|model| model["title"].as_str()).collect()).unwrap_or_default()
}

#[test]
fn the_first_catalog_has_nothing_new_and_lists_every_model_with_its_first_sighting() {
    let mut fixture = fixture();
    let session = &mut fixture.session;
    let notices = session.take_notices();
    assert!(notices.iter().all(|notice| !notice.title.contains("new model")), "{notices:?}");
    let all = session.execute(c::MODELS_LIST, &json!({"sort": "newest"})).unwrap();
    let models = all.as_array().unwrap();
    assert_eq!(models.len(), 3);
    assert!(models.iter().all(|model| model["new"] == json!(false) && model["initial"] == json!(true) && model["firstSeen"].is_i64()));
    assert_eq!(session.execute(c::MODELS_LIST, &json!({"new": true})).unwrap(), json!([]));
    assert!(session.execute(c::MODELS_LIST, &json!({"sort": "oldest"})).is_err(), "an unknown sort is refused");
}

#[test]
fn a_model_that_appears_in_a_later_listing_is_new_and_sorts_first() {
    // This library saw an earlier listing with Mock General only (and no premium models yet).
    let dir = temp_dir();
    let services = services(&dir, Arc::new(MockApi::new()), Arc::new(MockClaude::default()));
    let general = RemoteId::from("classic-1");
    let earlier = [Listed { id: &general, title: "Mock General", kind: ModelKind::Classic }];
    services.library.record_models_seen(&earlier, START_ORDER_AT + 1000).unwrap();
    let mut session = Session::open(services);
    session.execute(c::PROFILE_ADD, &json!({"name": "Test", "key": "sk-test-123456"})).unwrap();
    settle(&mut session);

    let fresh = session.execute(c::MODELS_LIST, &json!({"new": true})).unwrap();
    assert_eq!(titles(&fresh), ["Mock XL"], "the premium model is the first of its kind, so it is not new");
    let newest = session.execute(c::MODELS_LIST, &json!({"sort": "newest"})).unwrap();
    assert_eq!(titles(&newest).first(), Some(&"Mock XL"));
    let seen = newest[0]["firstSeen"].as_i64().unwrap();
    assert!((now_millis() - seen).abs() < 60_000, "first seen now");
    let notices = session.take_notices();
    assert!(notices.iter().any(|notice| notice.title == "A new model on Supermachine" && notice.body.contains("Mock XL")), "{notices:?}");
    let detail = session.execute(c::MODELS_GET, &json!({"model": "Mock XL"})).unwrap();
    assert_eq!(detail["seen"]["new"], json!(true));

    // Refreshing again finds nothing newer and keeps the first sighting.
    session.execute(c::MODELS_REFRESH, &json!({})).unwrap();
    settle(&mut session);
    assert!(session.take_notices().iter().all(|notice| !notice.title.contains("new model")));
    let again = session.execute(c::MODELS_GET, &json!({"model": "Mock XL"})).unwrap();
    assert_eq!(again["seen"]["firstSeen"].as_i64(), Some(seen));
    let _ = std::fs::remove_dir_all(&dir);
}
