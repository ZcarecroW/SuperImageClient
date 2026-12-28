//! Model notes, spending records and the small key-value cache.

use jiff::Timestamp;
use jiff::tz::TimeZone;
use rusqlite::functions::FunctionFlags;
use rusqlite::{OptionalExtension, Row, params};
use superimage_core::library::{DayModelRow, ModelNote, SpendEvent, UsageReport, UsageRow};
use superimage_core::{Cost, RemoteId, now_millis};

use crate::{Library, LibraryError};

/// The group name of spending without a model (tools, for example).
const NO_MODEL: &str = "(no model)";

fn note_from_row(row: &Row<'_>) -> rusqlite::Result<ModelNote> {
    Ok(ModelNote {
        model_id: RemoteId(row.get(0)?),
        notes: row.get(1)?,
        rating: u8::try_from(row.get::<_, i64>(2)?.clamp(0, 5)).unwrap_or(0),
        last_used: row.get(3)?,
        uses: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
    })
}

/// A row of `SELECT key, total(credits), total(gems), sum(images), count(*)`.
fn usage_from_row(row: &Row<'_>) -> rusqlite::Result<UsageRow> {
    Ok(UsageRow {
        key: row.get(0)?,
        credits: row.get(1)?,
        gems: row.get(2)?,
        images: u64::try_from(row.get::<_, Option<i64>>(3)?.unwrap_or(0)).unwrap_or(0),
        jobs: u64::try_from(row.get::<_, i64>(4)?).unwrap_or(0),
    })
}

/// A row of `SELECT day, model, total(credits), total(gems), sum(images), count(*)`.
fn day_model_from_row(row: &Row<'_>) -> rusqlite::Result<DayModelRow> {
    Ok(DayModelRow {
        day: row.get(0)?,
        model: row.get(1)?,
        credits: row.get(2)?,
        gems: row.get(3)?,
        images: u64::try_from(row.get::<_, Option<i64>>(4)?.unwrap_or(0)).unwrap_or(0),
        jobs: u64::try_from(row.get::<_, i64>(5)?).unwrap_or(0),
    })
}

impl Library {
    /// The note on a model; an empty one (with the model's id) when none was written yet.
    pub fn model_note(&self, model: &RemoteId) -> Result<ModelNote, LibraryError> {
        let conn = self.lock();
        let note = conn
            .query_row("SELECT model_id, notes, rating, last_used, uses FROM model_notes WHERE model_id = ?1", [model.as_str()], note_from_row)
            .optional()?;
        Ok(note.unwrap_or_else(|| ModelNote { model_id: model.clone(), ..ModelNote::default() }))
    }

    /// Every stored note, most recently used first.
    pub fn model_notes(&self) -> Result<Vec<ModelNote>, LibraryError> {
        let conn = self.lock();
        let mut statement = conn.prepare("SELECT model_id, notes, rating, last_used, uses FROM model_notes ORDER BY last_used DESC, model_id ASC")?;
        Ok(statement.query_map([], note_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Stores the note (all its fields), replacing an older one.
    pub fn set_model_note(&self, note: &ModelNote) -> Result<(), LibraryError> {
        self.lock().execute(
            "INSERT INTO model_notes (model_id, notes, rating, last_used, uses) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(model_id) DO UPDATE SET notes = excluded.notes, rating = excluded.rating,
                 last_used = excluded.last_used, uses = excluded.uses",
            params![note.model_id.as_str(), note.notes, note.rating.min(5), note.last_used, i64::try_from(note.uses).unwrap_or(i64::MAX)],
        )?;
        Ok(())
    }

    /// Counts a use of a model and sets its "last used" time. One statement, so two processes
    /// counting at once both count.
    pub fn touch_model(&self, model: &RemoteId) -> Result<(), LibraryError> {
        self.lock().execute(
            "INSERT INTO model_notes (model_id, uses, last_used) VALUES (?1, 1, ?2)
             ON CONFLICT(model_id) DO UPDATE SET uses = uses + 1, last_used = excluded.last_used",
            params![model.as_str(), now_millis()],
        )?;
        Ok(())
    }

    /// Records a spend (`at` 0 means now); returns its number, for [`Library::refund_spend`].
    pub fn record_spend(&self, event: &SpendEvent) -> Result<i64, LibraryError> {
        let at = if event.at == 0 { now_millis() } else { event.at };
        let conn = self.lock();
        conn.execute(
            "INSERT INTO spend_events (at, profile_id, kind, model_title, credits, gems, images) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![at, event.profile_id, event.kind, event.model_title, event.credits, event.gems, event.images],
        )?;
        Ok(conn.last_insert_rowid())
    }

    /// Takes a refund off a recorded spend: `back`, and the pictures that did not come.
    pub fn refund_spend(&self, spend: i64, back: Cost, images: u32) -> Result<(), LibraryError> {
        self.lock().execute(
            "UPDATE spend_events SET credits = max(credits - ?2, 0), gems = max(gems - ?3, 0), images = max(images - ?4, 0) WHERE id = ?1",
            params![spend, back.credits, back.gems, images],
        )?;
        Ok(())
    }

    /// Spending since `since` (Unix ms), grouped, optionally for one profile. Days are the days of
    /// `zone` with its clock changes: an evening in July stays on its day when asked in December.
    /// `by_day` is in date order, `by_model` and `by_kind` biggest first (credits, then gems:
    /// the two currencies cannot be compared); `today` is the day of now, whatever `since`
    /// is. Spending without a model is grouped as "(no model)".
    pub fn usage(&self, since: i64, zone: &TimeZone, profile: Option<&str>) -> Result<UsageReport, LibraryError> {
        let now = Timestamp::now().to_zoned_datetime(zone.clone());
        let start_of_today = now.start_of_day().map_or(0, |start| start.timestamp().as_millisecond());
        let model = format!("CASE WHEN trim(model_title) = '' THEN '{NO_MODEL}' ELSE model_title END");
        let sums = "total(credits), total(gems), sum(images), count(*)";
        let from = "FROM spend_events WHERE at >= ?1 AND (?2 IS NULL OR profile_id = ?2)";

        let conn = self.lock();
        let zone = zone.clone();
        conn.create_scalar_function("local_day", 1, FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DIRECTONLY, move |context| {
            let at: i64 = context.get(0)?;
            Ok(Timestamp::from_millisecond(at).map_or_else(|_| String::new(), |at| at.to_zoned_datetime(zone.clone()).date().to_string()))
        })?;
        let grouped = |key: &str, order: &str| -> Result<Vec<UsageRow>, LibraryError> {
            let sql = format!("SELECT {key} AS key, {sums} {from} GROUP BY 1 ORDER BY {order}");
            let mut statement = conn.prepare(&sql)?;
            Ok(statement.query_map(params![since, profile], usage_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?)
        };
        let by_day = grouped("local_day(at)", "1 ASC")?;
        let by_model = grouped(&model, "2 DESC, 3 DESC, 1 ASC")?;
        let by_kind = grouped("kind", "2 DESC, 3 DESC, 1 ASC")?;
        let single = |key: &str, since: i64| -> Result<UsageRow, LibraryError> {
            let sql = format!("SELECT ?3, {sums} {from}");
            Ok(conn.query_row(&sql, params![since, profile, key], usage_from_row)?)
        };
        let total = single("total", since)?;
        let today = single(&now.date().to_string(), start_of_today)?;
        let by_day_model = {
            let sql = format!("SELECT local_day(at), {model}, {sums} {from} GROUP BY 1, 2 ORDER BY 1 ASC, 3 DESC, 4 DESC, 2 ASC");
            let mut statement = conn.prepare(&sql)?;
            statement.query_map(params![since, profile], day_model_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?
        };
        Ok(UsageReport { by_day, by_model, by_kind, total, today, by_day_model })
    }

    /// Total spent since `since` (Unix ms), optionally for one profile.
    pub fn spent_since(&self, since: i64, profile: Option<&str>) -> Result<Cost, LibraryError> {
        let (credits, gems): (f64, f64) = self.lock().query_row(
            "SELECT total(credits), total(gems) FROM spend_events WHERE at >= ?1 AND (?2 IS NULL OR profile_id = ?2)",
            params![since, profile],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(Cost { credits, gems })
    }

    /// A small key-value cache (model catalog, cloud listings): the value and when it was stored (Unix ms).
    pub fn cache_get(&self, key: &str) -> Result<Option<(String, i64)>, LibraryError> {
        let conn = self.lock();
        Ok(conn.query_row("SELECT value, stored_at FROM cache WHERE key = ?1", [key], |row| Ok((row.get(0)?, row.get(1)?))).optional()?)
    }

    /// The entries whose key starts with `prefix` (key, value), oldest first.
    pub fn cache_list(&self, prefix: &str) -> Result<Vec<(String, String)>, LibraryError> {
        let conn = self.lock();
        let mut statement = conn.prepare_cached("SELECT key, value FROM cache WHERE substr(key, 1, length(?1)) = ?1 ORDER BY stored_at, key")?;
        let rows = statement.query_map([prefix], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn cache_remove(&self, key: &str) -> Result<(), LibraryError> {
        self.lock().execute("DELETE FROM cache WHERE key = ?1", [key])?;
        Ok(())
    }

    pub fn cache_put(&self, key: &str, value: &str) -> Result<(), LibraryError> {
        self.lock().execute(
            "INSERT INTO cache (key, value, stored_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, stored_at = excluded.stored_at",
            params![key, value, now_millis()],
        )?;
        Ok(())
    }
}
