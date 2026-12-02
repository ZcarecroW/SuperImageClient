//! When each model was first listed.

use superimage_core::first_seen::{Listed, NEW_FOR_MS, START_ORDER_AT};
use superimage_core::{ModelKind, RemoteId};

use crate::Fixture;

#[test]
fn the_first_listing_is_kept_as_initial_and_a_later_model_is_new_after_reopening() {
    let fixture = Fixture::fresh();
    let ids = [RemoteId::from("vega"), RemoteId::from("general"), RemoteId::from("fresh")];
    let first = [
        Listed { id: &ids[0], title: "Supermachine Vega", kind: ModelKind::Classic },
        Listed { id: &ids[1], title: "Supermachine General", kind: ModelKind::Classic },
    ];
    let start = START_ORDER_AT + 40 * 86_400_000;
    assert!(fixture.record_models_seen(&first, start).unwrap().is_empty(), "nothing in the first listing is new");
    let seen = fixture.models_seen().unwrap();
    assert_eq!(seen.len(), 2);
    assert!(seen.values().all(|seen| seen.initial));
    assert!(seen[&ids[0]].first_seen > seen[&ids[1]].first_seen, "the start order survives the database");

    // The next listing brings one more model; the next process sees it too.
    let later = start + 1000;
    let mut second = first.to_vec();
    second.push(Listed { id: &ids[2], title: "Brand new", kind: ModelKind::Classic });
    assert_eq!(fixture.record_models_seen(&second, later).unwrap(), vec![ids[2].clone()]);
    assert!(fixture.record_models_seen(&second, later + 5000).unwrap().is_empty(), "a model is recorded once");
    let reopened = fixture.dir.open();
    let seen = reopened.models_seen().unwrap();
    let fresh = seen[&ids[2]];
    assert_eq!(fresh.first_seen, later, "the first sighting is kept, not the last");
    assert!(fresh.is_new(later) && !fresh.is_new(later + NEW_FOR_MS));
    assert!(!seen[&ids[0]].is_new(later));
}
