//! Spending statistics, model notes and the cache.

use superimage_core::RemoteId;
use superimage_core::library::{ModelNote, SpendEvent, UsageRow};

use crate::Fixture;

fn utc(day: u32, hour: u32, minute: u32) -> i64 {
    chrono::NaiveDate::from_ymd_opt(2026, 3, day).unwrap().and_hms_opt(hour, minute, 0).unwrap().and_utc().timestamp_millis()
}

fn days(rows: &[UsageRow]) -> Vec<(&str, u64)> {
    rows.iter().map(|row| (row.key.as_str(), row.jobs)).collect()
}

#[test]
fn usage_groups_by_local_day_with_the_utc_offset() {
    let library = Fixture::fresh();
    let spend = |at: i64, profile: &str, kind: &str, model: &str, credits: f64, gems: f64, images: u32| {
        let event = SpendEvent { at, profile_id: profile.into(), kind: kind.into(), model_title: model.into(), credits, gems, images };
        library.record_spend(&event).unwrap();
    };
    spend(utc(1, 12, 0), "p1", "generate", "Fluxy", 50.0, 0.0, 1); // before `since`
    spend(utc(10, 23, 30), "p1", "generate", "Fluxy", 2.0, 0.0, 2);
    spend(utc(11, 0, 30), "p2", "gem", "", 0.0, 30.0, 1);
    spend(utc(11, 22, 30), "p1", "generate", "Fluxy", 1.0, 0.0, 1);
    let since = utc(5, 0, 0);

    assert_eq!(days(&library.usage(since, 0).unwrap().by_day), vec![("2026-03-10", 1), ("2026-03-11", 2)]);
    assert_eq!(days(&library.usage(since, 120).unwrap().by_day), vec![("2026-03-11", 2), ("2026-03-12", 1)], "UTC+2 moves late events a day on");
    assert_eq!(days(&library.usage(since, -60).unwrap().by_day), vec![("2026-03-10", 2), ("2026-03-11", 1)], "UTC-1 moves early events a day back");

    let report = library.usage(since, 0).unwrap();
    assert_eq!(days(&report.by_model), vec![("Fluxy", 2), ("(no model)", 1)]);
    assert_eq!(days(&report.by_kind), vec![("generate", 2), ("gem", 1)]);
    assert_eq!((report.total.credits, report.total.gems, report.total.images, report.total.jobs), (3.0, 30.0, 4, 3));
    assert_eq!(report.today.jobs, 0);

    assert_eq!(library.spent_since(since, Some("p1")).unwrap().credits, 3.0);
    let everyone = library.spent_since(since, None).unwrap();
    assert_eq!((everyone.credits, everyone.gems), (3.0, 30.0));
    assert_eq!(library.spent_since(0, None).unwrap().credits, 53.0);

    // `at` 0 means now, which is today whatever `since` says.
    spend(0, "p1", "video", "Clipper", 4.0, 0.0, 1);
    let report = library.usage(since, 0).unwrap();
    assert_eq!((report.today.jobs, report.today.credits), (1, 4.0));
    assert_eq!(report.today.key, chrono::Utc::now().format("%Y-%m-%d").to_string());
}

#[test]
fn usage_splits_each_day_by_model_and_the_cells_add_up_to_the_day() {
    let library = Fixture::fresh();
    let spend = |at: i64, kind: &str, model: &str, credits: f64, gems: f64, images: u32| {
        let event = SpendEvent { at, profile_id: "p1".into(), kind: kind.into(), model_title: model.into(), credits, gems, images };
        library.record_spend(&event).unwrap();
    };
    spend(utc(10, 9, 0), "generate", "Fluxy", 6.0, 0.0, 2);
    spend(utc(10, 10, 0), "generate", "Fluxy", 4.0, 0.0, 1);
    spend(utc(10, 11, 0), "generate", "Sdxl", 12.0, 0.0, 4);
    spend(utc(10, 12, 0), "upscale", " ", 3.0, 0.0, 1);
    spend(utc(11, 9, 0), "gem", "Premium", 0.0, 8.0, 1);
    let report = library.usage(utc(5, 0, 0), 0).unwrap();

    let cells: Vec<(&str, &str, f64, u64)> =
        report.by_day_model.iter().map(|row| (row.day.as_str(), row.model.as_str(), row.credits, row.jobs)).collect();
    assert_eq!(
        cells,
        vec![
            ("2026-03-10", "Sdxl", 12.0, 1),
            ("2026-03-10", "Fluxy", 10.0, 2),
            ("2026-03-10", "(no model)", 3.0, 1),
            ("2026-03-11", "Premium", 0.0, 1),
        ],
        "by day, then the biggest spender first; a blank model is grouped as no model"
    );
    for day in &report.by_day {
        let cells = report.by_day_model.iter().filter(|row| row.day == day.key);
        let (credits, gems, images, jobs) =
            cells.fold((0.0, 0.0, 0, 0), |sum, row| (sum.0 + row.credits, sum.1 + row.gems, sum.2 + row.images, sum.3 + row.jobs));
        assert_eq!((credits, gems, images, jobs), (day.credits, day.gems, day.images, day.jobs), "the cells of {} add up to the day", day.key);
    }
}

#[test]
fn model_notes_count_uses_and_the_cache_keeps_the_last_value() {
    let library = Fixture::fresh();
    let model = RemoteId::from("m7");
    assert_eq!(library.model_note(&model).unwrap(), ModelNote { model_id: model.clone(), ..ModelNote::default() });

    library.touch_model(&model).unwrap();
    library.touch_model(&model).unwrap();
    let mut note = library.model_note(&model).unwrap();
    assert_eq!(note.uses, 2);
    assert!(note.last_used > 0);
    note.notes = "great at portraits".into();
    note.rating = 4;
    library.set_model_note(&note).unwrap();
    library.touch_model(&model).unwrap();
    let after = library.model_note(&model).unwrap();
    assert_eq!((after.notes.as_str(), after.rating, after.uses), ("great at portraits", 4, 3), "touching keeps the notes");
    assert_eq!(library.model_notes().unwrap().len(), 1);

    assert_eq!(library.cache_get("catalog").unwrap(), None);
    library.cache_put("catalog", "[1]").unwrap();
    library.cache_put("catalog", "[1,2]").unwrap();
    let (value, stored_at) = library.cache_get("catalog").unwrap().unwrap();
    assert_eq!(value, "[1,2]");
    assert!(stored_at > 0);
}
