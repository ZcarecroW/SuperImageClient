//! When each model was first listed (`model_seen`), next to the notes on models: the API gives
//! models no date, so the app keeps its own. The rules live in `superimage_core::first_seen`.

use std::collections::{HashMap, HashSet};

use rusqlite::params;
use superimage_core::RemoteId;
use superimage_core::first_seen::{self, Listed, Seen};

use crate::{Library, LibraryError};

impl Library {
    /// Every recorded first sighting, by model id.
    pub fn models_seen(&self) -> Result<HashMap<RemoteId, Seen>, LibraryError> {
        let conn = self.lock();
        let mut statement = conn.prepare("SELECT model_id, first_seen, initial FROM model_seen")?;
        let rows =
            statement.query_map([], |row| Ok((RemoteId(row.get(0)?), Seen { first_seen: row.get(1)?, initial: row.get::<_, i64>(2)? != 0 })))?;
        Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
    }

    /// Records the models of a fresh listing that were never listed before (see
    /// [`first_seen::record`]) and returns the ones that count as new. One transaction, so two
    /// processes refreshing at once cannot both take the same listing for the first one.
    pub fn record_models_seen(&self, listing: &[Listed<'_>], now: i64) -> Result<Vec<RemoteId>, LibraryError> {
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let known: HashSet<RemoteId> = {
            let mut statement = tx.prepare("SELECT model_id FROM model_seen")?;
            let ids = statement.query_map([], |row| row.get::<_, String>(0).map(RemoteId))?;
            ids.collect::<rusqlite::Result<_>>()?
        };
        let mut fresh = Vec::new();
        {
            let mut insert = tx.prepare("INSERT OR IGNORE INTO model_seen (model_id, first_seen, initial) VALUES (?1, ?2, ?3)")?;
            for (id, seen) in first_seen::record(listing, &known, now) {
                if insert.execute(params![id.as_str(), seen.first_seen, seen.initial])? == 1 && !seen.initial {
                    fresh.push(id);
                }
            }
        }
        tx.commit()?;
        Ok(fresh)
    }
}
