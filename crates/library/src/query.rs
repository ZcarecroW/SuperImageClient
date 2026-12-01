//! Lookups and search.

use std::collections::{HashSet, VecDeque};

use rusqlite::types::Value as SqlValue;
use rusqlite::{OptionalExtension, params_from_iter};
use superimage_core::library::{SortOrder, normalize_tag};
use superimage_core::{ImageId, LibraryImage, LibraryQuery, RemoteId};

use crate::db::{self, IMAGE_COLUMNS};
use crate::{Library, LibraryError, SearchResult};

/// More search words than this are ignored (a pasted essay should not make a huge query).
const MAX_SEARCH_TERMS: usize = 32;
/// bm25 column weights, in the order of the `images_fts` columns: prompt, negative prompt, title,
/// tags, notes, model title. A hit in the prompt or title matters most, one in the negative
/// prompt least.
const RANK: &str = "bm25(images_fts, 10.0, 1.0, 8.0, 6.0, 3.0, 4.0)";

/// Turns what someone typed into a safe FTS5 query. Binding the text as a parameter does not stop
/// FTS5 from parsing it (`"`, `*`, `AND`, `NEAR(`, `col:` are syntax), so every word becomes a
/// quoted string (`"` doubled inside). Words are ANDed, and the last one matches as a prefix so
/// results appear while typing. Words without a letter or digit would match nothing (the
/// tokenizer drops punctuation) and are left out; `None` means no text filter.
pub(crate) fn fts_query(text: &str) -> Option<String> {
    let terms: Vec<String> = text
        .split_whitespace()
        .map(|term| term.chars().filter(|c| !c.is_control()).collect::<String>())
        .filter(|term| term.chars().any(char::is_alphanumeric))
        .take(MAX_SEARCH_TERMS)
        .map(|term| format!("\"{}\"", term.replace('"', "\"\"")))
        .collect();
    if terms.is_empty() {
        return None;
    }
    let mut query = terms.join(" ");
    query.push('*');
    Some(query)
}

impl Library {
    pub fn get(&self, id: ImageId) -> Result<Option<LibraryImage>, LibraryError> {
        db::get_image(&self.lock(), id)
    }

    /// The records of `ids` in the order given; ids that do not exist are left out.
    pub fn get_many(&self, ids: &[ImageId]) -> Result<Vec<LibraryImage>, LibraryError> {
        db::get_images(&self.lock(), ids)
    }

    pub fn by_remote_id(&self, remote: &RemoteId) -> Result<Option<LibraryImage>, LibraryError> {
        if remote.is_empty() {
            return Ok(None);
        }
        let conn = self.lock();
        let sql = format!("SELECT {IMAGE_COLUMNS} FROM images WHERE images.remote_id = ?1 ORDER BY images.id LIMIT 1");
        Ok(conn.query_row(&sql, [remote.as_str()], db::image_from_row).optional()?)
    }

    pub fn search(&self, query: &LibraryQuery) -> Result<SearchResult, LibraryError> {
        let fts = fts_query(&query.text);
        let mut from = String::from(" FROM images");
        let mut conditions: Vec<String> = Vec::new();
        let mut args: Vec<SqlValue> = Vec::new();
        if let Some(fts) = &fts {
            from.push_str(" JOIN images_fts ON images_fts.rowid = images.id");
            conditions.push("images_fts MATCH ?".to_owned());
            args.push(SqlValue::Text(fts.clone()));
        }
        if let Some(model) = query.model_id.as_ref().filter(|model| !model.is_empty()) {
            conditions.push("images.model_id = ?".to_owned());
            args.push(SqlValue::Text(model.0.clone()));
        }
        if !query.kinds.is_empty() {
            conditions.push(format!("images.kind IN ({})", vec!["?"; query.kinds.len()].join(", ")));
            args.extend(query.kinds.iter().map(|kind| SqlValue::Text(kind.as_str().to_owned())));
        }
        if query.min_rating > 0 {
            conditions.push("images.rating >= ?".to_owned());
            args.push(SqlValue::Integer(i64::from(query.min_rating)));
        }
        if query.favorites_only {
            conditions.push("images.favorite <> 0".to_owned());
        }
        if let Some(tag) = query.tag.as_deref().and_then(normalize_tag) {
            conditions.push("EXISTS (SELECT 1 FROM image_tags WHERE image_tags.image_id = images.id AND image_tags.tag = ?)".to_owned());
            args.push(SqlValue::Text(tag));
        }
        if let Some(since) = query.since {
            conditions.push("images.created_at >= ?".to_owned());
            args.push(SqlValue::Integer(since));
        }
        if let Some(until) = query.until {
            conditions.push("images.created_at <= ?".to_owned());
            args.push(SqlValue::Integer(until));
        }
        if let Some(folder) = query.folder_id.as_ref().filter(|folder| !folder.is_empty()) {
            conditions.push("images.folder_id = ?".to_owned());
            args.push(SqlValue::Text(folder.0.clone()));
        }
        if let Some(grid) = query.grid_id.as_ref().filter(|grid| !grid.is_empty()) {
            conditions.push("images.grid_id = ?".to_owned());
            args.push(SqlValue::Text(grid.clone()));
        }
        if let Some(parent) = query.parent_id {
            conditions.push("images.parent_id = ?".to_owned());
            args.push(SqlValue::Integer(parent.0));
        }
        let filter = if conditions.is_empty() { String::new() } else { format!(" WHERE {}", conditions.join(" AND ")) };
        let order = match query.sort {
            SortOrder::Relevance if fts.is_some() => format!("{RANK}, images.created_at DESC, images.id DESC"),
            SortOrder::Newest | SortOrder::Relevance => "images.created_at DESC, images.id DESC".to_owned(),
            SortOrder::Oldest => "images.created_at ASC, images.id ASC".to_owned(),
            SortOrder::Rating => "images.rating DESC, images.created_at DESC, images.id DESC".to_owned(),
        };

        let conn = self.lock();
        let total: i64 = conn.query_row(&format!("SELECT count(*){from}{filter}"), params_from_iter(args.iter()), |row| row.get(0))?;
        args.push(SqlValue::Integer(i64::from(query.limit)));
        args.push(SqlValue::Integer(i64::from(query.offset)));
        let mut statement = conn.prepare(&format!("SELECT {IMAGE_COLUMNS}{from}{filter} ORDER BY {order} LIMIT ? OFFSET ?"))?;
        let images = statement.query_map(params_from_iter(args.iter()), db::image_from_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(SearchResult { images, total: u64::try_from(total).unwrap_or(0) })
    }

    /// The newest id in the library (to notice entries another process added).
    pub fn latest_id(&self) -> Result<Option<ImageId>, LibraryError> {
        let latest: Option<i64> = self.lock().query_row("SELECT max(id) FROM images", [], |row| row.get(0))?;
        Ok(latest.map(ImageId))
    }

    /// The family of an image: its ancestors (oldest first), itself, then its descendants
    /// (breadth first: children, then grandchildren …). Links that loop back (only possible in an
    /// edited database) are followed once.
    pub fn lineage(&self, id: ImageId) -> Result<Vec<LibraryImage>, LibraryError> {
        let conn = self.lock();
        let mut parent_of = conn.prepare("SELECT parent_id FROM images WHERE id = ?1")?;
        let parent = |id: i64, statement: &mut rusqlite::Statement<'_>| -> Result<Option<Option<i64>>, LibraryError> {
            Ok(statement.query_row([id], |row| row.get::<_, Option<i64>>(0)).optional()?)
        };
        let Some(mut next) = parent(id.0, &mut parent_of)? else {
            return Err(LibraryError::NotFound(id.0));
        };
        let mut seen = HashSet::from([id.0]);
        let mut ancestors = Vec::new();
        while let Some(ancestor) = next {
            if !seen.insert(ancestor) {
                break;
            }
            match parent(ancestor, &mut parent_of)? {
                Some(grandparent) => {
                    ancestors.push(ancestor);
                    next = grandparent;
                }
                None => break,
            }
        }
        ancestors.reverse();

        let mut children_of = conn.prepare("SELECT id FROM images WHERE parent_id = ?1 ORDER BY created_at, id")?;
        let mut descendants = Vec::new();
        let mut queue = VecDeque::from([id.0]);
        while let Some(current) = queue.pop_front() {
            let children = children_of.query_map([current], |row| row.get::<_, i64>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for child in children {
                if seen.insert(child) {
                    descendants.push(child);
                    queue.push_back(child);
                }
            }
        }
        drop((parent_of, children_of));

        let family: Vec<ImageId> = ancestors.into_iter().chain([id.0]).chain(descendants).map(ImageId).collect();
        db::get_images(&conn, &family)
    }

    /// Every tag with how many images carry it, most used first.
    pub fn all_tags(&self) -> Result<Vec<(String, u64)>, LibraryError> {
        let conn = self.lock();
        let mut statement = conn.prepare("SELECT tag, count(*) AS uses FROM image_tags GROUP BY tag ORDER BY uses DESC, tag ASC")?;
        let rows = statement.query_map([], |row| Ok((row.get::<_, String>(0)?, u64::try_from(row.get::<_, i64>(1)?).unwrap_or(0))))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Models that made images: (id, title, count), most used first. The title is the one of the
    /// newest image, in case the model was renamed.
    pub fn models_used(&self) -> Result<Vec<(RemoteId, String, u64)>, LibraryError> {
        let conn = self.lock();
        let mut statement = conn.prepare(
            "SELECT model_id,
                    coalesce((SELECT newest.model_title FROM images AS newest
                              WHERE newest.model_id = images.model_id AND newest.model_title <> ''
                              ORDER BY newest.created_at DESC, newest.id DESC LIMIT 1), '') AS title,
                    count(*) AS uses
             FROM images WHERE model_id IS NOT NULL AND model_id <> ''
             GROUP BY model_id ORDER BY uses DESC, title ASC",
        )?;
        let rows = statement.query_map([], |row| {
            Ok((RemoteId(row.get::<_, String>(0)?), row.get::<_, String>(1)?, u64::try_from(row.get::<_, i64>(2)?).unwrap_or(0)))
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }
}
