//! Changing entries: rating, favourite, tags, title, notes, deletion. The full-text index and the
//! tag rows follow by themselves (triggers in `db`).

use rusqlite::params;
use superimage_core::ImageId;

use crate::db::{self, clean_tags, ids_json, tags_json};
use crate::{Library, LibraryError, files};

impl Library {
    /// Sets the rating (clamped to 0-5); returns how many entries changed.
    pub fn set_rating(&self, ids: &[ImageId], rating: u8) -> Result<usize, LibraryError> {
        let sql = "UPDATE images SET rating = ?1 WHERE id IN (SELECT value FROM json_each(?2)) AND rating <> ?1";
        Ok(self.lock().execute(sql, params![rating.min(5), ids_json(ids)])?)
    }

    /// Returns how many entries changed.
    pub fn set_favorite(&self, ids: &[ImageId], favorite: bool) -> Result<usize, LibraryError> {
        let sql = "UPDATE images SET favorite = ?1 WHERE id IN (SELECT value FROM json_each(?2)) AND favorite <> ?1";
        Ok(self.lock().execute(sql, params![favorite, ids_json(ids)])?)
    }

    /// Replaces the tags of one image (normalised with `superimage_core::library::normalize_tag`).
    pub fn set_tags(&self, id: ImageId, tags: &[String]) -> Result<(), LibraryError> {
        let changed = self.lock().execute("UPDATE images SET tags = ?1 WHERE id = ?2", params![tags_json(&clean_tags(tags)), id.0])?;
        if changed == 0 { Err(LibraryError::NotFound(id.0)) } else { Ok(()) }
    }

    /// Adds tags to every image; returns how many images gained at least one.
    pub fn add_tags(&self, ids: &[ImageId], tags: &[String]) -> Result<usize, LibraryError> {
        let added = clean_tags(tags);
        if added.is_empty() {
            return Ok(0);
        }
        self.edit_tags(ids, |current| {
            for tag in &added {
                if !current.contains(tag) {
                    current.push(tag.clone());
                }
            }
        })
    }

    /// Removes tags from every image; returns how many images lost at least one.
    pub fn remove_tags(&self, ids: &[ImageId], tags: &[String]) -> Result<usize, LibraryError> {
        let removed = clean_tags(tags);
        if removed.is_empty() {
            return Ok(0);
        }
        self.edit_tags(ids, |current| current.retain(|tag| !removed.contains(tag)))
    }

    /// Read-modify-write of the tags of many images in one IMMEDIATE transaction, so a
    /// concurrent edit from another process cannot be lost in between.
    fn edit_tags(&self, ids: &[ImageId], edit: impl Fn(&mut Vec<String>)) -> Result<usize, LibraryError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock();
        let tx = conn.transaction()?;
        let mut changed = 0;
        {
            let mut read = tx.prepare("SELECT id, tags FROM images WHERE id IN (SELECT value FROM json_each(?1))")?;
            let rows = read
                .query_map([ids_json(ids)], |row| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut write = tx.prepare("UPDATE images SET tags = ?1 WHERE id = ?2")?;
            for (id, json) in rows {
                let before: Vec<String> = serde_json::from_str(&json).unwrap_or_default();
                let mut after = clean_tags(&before);
                edit(&mut after);
                if after != before {
                    write.execute(params![tags_json(&after), id])?;
                    changed += 1;
                }
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    pub fn set_title(&self, id: ImageId, title: &str) -> Result<(), LibraryError> {
        let changed = self.lock().execute("UPDATE images SET title = ?1 WHERE id = ?2", params![title, id.0])?;
        if changed == 0 { Err(LibraryError::NotFound(id.0)) } else { Ok(()) }
    }

    pub fn set_notes(&self, id: ImageId, notes: &str) -> Result<(), LibraryError> {
        let changed = self.lock().execute("UPDATE images SET notes = ?1 WHERE id = ?2", params![notes, id.0])?;
        if changed == 0 { Err(LibraryError::NotFound(id.0)) } else { Ok(()) }
    }

    /// Removes entries; with `delete_files` also their files and thumbnails. Children keep
    /// existing (their parent link is cleared). Returns how many entries were removed.
    pub fn delete(&self, ids: &[ImageId], delete_files: bool) -> Result<usize, LibraryError> {
        if ids.is_empty() {
            return Ok(0);
        }
        let ids = ids_json(ids);
        let (deleted, paths) = {
            let mut conn = self.lock();
            let tx = conn.transaction()?;
            let paths = if delete_files {
                let mut statement = tx.prepare("SELECT id, file, thumb FROM images WHERE id IN (SELECT value FROM json_each(?1))")?;
                let rows = statement.query_map([&ids], |row| {
                    let thumb: String = row.get(2)?;
                    // An entry without a recorded thumbnail may have a regenerated one (see `thumbnail_rgba`).
                    Ok((row.get::<_, String>(1)?, if thumb.is_empty() { files::thumb_name_for(row.get(0)?) } else { thumb }))
                })?;
                rows.collect::<rusqlite::Result<Vec<_>>>()?
            } else {
                Vec::new()
            };
            // The foreign key (ON DELETE SET NULL) does this too; doing it here as well keeps the
            // rule true for a database opened somewhere with foreign keys switched off.
            tx.execute(
                "UPDATE images SET parent_id = NULL WHERE parent_id IN (SELECT value FROM json_each(?1)) AND id NOT IN (SELECT value FROM json_each(?1))",
                [&ids],
            )?;
            db::retire_ids(&tx)?;
            let deleted = tx.execute("DELETE FROM images WHERE id IN (SELECT value FROM json_each(?1))", [&ids])?;
            tx.commit()?;
            (deleted, paths)
        };
        // Files go only after the rows are gone for good: a failed commit must not lose files.
        for path in paths.iter().flat_map(|(file, thumb)| [file, thumb]).filter(|path| !path.is_empty()) {
            files::remove(&files::resolve(&self.root, path));
        }
        Ok(deleted)
    }
}
