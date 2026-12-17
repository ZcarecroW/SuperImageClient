//! The SQLite side: opening with the settings a shared desktop database needs, schema migrations,
//! and converting between rows and [`LibraryImage`].

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, Row, TransactionBehavior, named_params};
use serde_json::Value;
use superimage_core::library::{MediaKind, normalize_tag};
use superimage_core::{ImageId, LibraryImage, RemoteId};

use crate::LibraryError;

/// How long a writer waits for another connection (or process) to finish before giving up.
const BUSY_TIMEOUT: Duration = Duration::from_millis(5000);

/// Each entry upgrades the schema from version `i` to `i + 1` (`PRAGMA user_version`). Never edit
/// an entry once released: append a new one.
const MIGRATIONS: &[&str] = &[
    // v1
    "CREATE TABLE images (
        id              INTEGER PRIMARY KEY,
        remote_id       TEXT,
        batch_id        TEXT,
        kind            TEXT    NOT NULL DEFAULT 'generated',
        file            TEXT    NOT NULL,
        thumb           TEXT    NOT NULL DEFAULT '',
        url             TEXT,
        width           INTEGER NOT NULL DEFAULT 0,
        height          INTEGER NOT NULL DEFAULT 0,
        prompt          TEXT    NOT NULL DEFAULT '',
        negative_prompt TEXT    NOT NULL DEFAULT '',
        model_id        TEXT,
        model_title     TEXT    NOT NULL DEFAULT '',
        params          TEXT    NOT NULL DEFAULT 'null',
        seed            INTEGER,
        cost_credits    REAL    NOT NULL DEFAULT 0,
        cost_gems       REAL    NOT NULL DEFAULT 0,
        created_at      INTEGER NOT NULL,
        rating          INTEGER NOT NULL DEFAULT 0,
        favorite        INTEGER NOT NULL DEFAULT 0,
        tags            TEXT    NOT NULL DEFAULT '[]' CHECK (json_valid(tags)),
        title           TEXT    NOT NULL DEFAULT '',
        notes           TEXT    NOT NULL DEFAULT '',
        parent_id       INTEGER REFERENCES images(id) ON DELETE SET NULL,
        folder_id       TEXT,
        profile_id      TEXT    NOT NULL DEFAULT '',
        grid            TEXT,
        grid_id         TEXT
     );
     CREATE INDEX images_created ON images(created_at, id);
     CREATE INDEX images_remote ON images(remote_id);
     CREATE INDEX images_parent ON images(parent_id);
     CREATE INDEX images_model ON images(model_id);
     CREATE INDEX images_grid ON images(grid_id);

     -- The tags of each image as rows, for the tag filter and the tag counts. Derived from
     -- images.tags (a JSON array) by the triggers below, so no code path can let them drift.
     CREATE TABLE image_tags (
        image_id INTEGER NOT NULL REFERENCES images(id) ON DELETE CASCADE,
        tag      TEXT    NOT NULL,
        PRIMARY KEY (image_id, tag)
     ) WITHOUT ROWID;
     CREATE INDEX image_tags_tag ON image_tags(tag);

     -- External-content full-text index over the text people search; the triggers keep it in
     -- sync with every insert, delete and edit of these columns.
     CREATE VIRTUAL TABLE images_fts USING fts5(
        prompt, negative_prompt, title, tags, notes, model_title,
        content='images', content_rowid='id',
        tokenize='unicode61 remove_diacritics 2'
     );
     CREATE TRIGGER images_ai AFTER INSERT ON images BEGIN
        INSERT INTO images_fts(rowid, prompt, negative_prompt, title, tags, notes, model_title)
        VALUES (new.id, new.prompt, new.negative_prompt, new.title, new.tags, new.notes, new.model_title);
        INSERT OR IGNORE INTO image_tags(image_id, tag) SELECT new.id, value FROM json_each(new.tags);
     END;
     CREATE TRIGGER images_ad AFTER DELETE ON images BEGIN
        INSERT INTO images_fts(images_fts, rowid, prompt, negative_prompt, title, tags, notes, model_title)
        VALUES ('delete', old.id, old.prompt, old.negative_prompt, old.title, old.tags, old.notes, old.model_title);
     END;
     CREATE TRIGGER images_au_text AFTER UPDATE OF prompt, negative_prompt, title, tags, notes, model_title ON images BEGIN
        INSERT INTO images_fts(images_fts, rowid, prompt, negative_prompt, title, tags, notes, model_title)
        VALUES ('delete', old.id, old.prompt, old.negative_prompt, old.title, old.tags, old.notes, old.model_title);
        INSERT INTO images_fts(rowid, prompt, negative_prompt, title, tags, notes, model_title)
        VALUES (new.id, new.prompt, new.negative_prompt, new.title, new.tags, new.notes, new.model_title);
     END;
     CREATE TRIGGER images_au_tags AFTER UPDATE OF tags ON images BEGIN
        DELETE FROM image_tags WHERE image_id = new.id;
        INSERT OR IGNORE INTO image_tags(image_id, tag) SELECT new.id, value FROM json_each(new.tags);
     END;

     CREATE TABLE model_notes (
        model_id  TEXT    PRIMARY KEY,
        notes     TEXT    NOT NULL DEFAULT '',
        rating    INTEGER NOT NULL DEFAULT 0,
        last_used INTEGER NOT NULL DEFAULT 0,
        uses      INTEGER NOT NULL DEFAULT 0
     );

     CREATE TABLE spend_events (
        id          INTEGER PRIMARY KEY,
        at          INTEGER NOT NULL,
        profile_id  TEXT    NOT NULL DEFAULT '',
        kind        TEXT    NOT NULL DEFAULT '',
        model_title TEXT    NOT NULL DEFAULT '',
        credits     REAL    NOT NULL DEFAULT 0,
        gems        REAL    NOT NULL DEFAULT 0,
        images      INTEGER NOT NULL DEFAULT 0
     );
     CREATE INDEX spend_events_at ON spend_events(at);

     CREATE TABLE cache (
        key       TEXT    PRIMARY KEY,
        value     TEXT    NOT NULL,
        stored_at INTEGER NOT NULL
     );",
    // v2: when each model was first listed (`seen.rs`); the API gives models no date.
    "CREATE TABLE model_seen (
        model_id   TEXT    PRIMARY KEY,
        first_seen INTEGER NOT NULL,
        initial    INTEGER NOT NULL DEFAULT 0
     ) WITHOUT ROWID;",
];

/// Opens the database with WAL (readers never block the writer, and the app and the CLI can work
/// on one library together), a busy timeout, foreign keys, and `BEGIN IMMEDIATE` for every
/// transaction: a deferred transaction that reads first and writes later can fail with "database
/// is locked" at once, which the busy timeout cannot help with.
pub(crate) fn open(path: &Path) -> Result<Connection, LibraryError> {
    let mut conn = Connection::open(path).map_err(|error| LibraryError::Database(format!("couldn't open {}: {error}", path.display())))?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    // journal_mode answers with a row, so it needs the "and check" variant.
    let _mode: String = conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
    // NORMAL is safe with WAL (a power cut can lose the last commits, never corrupt the file).
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.set_transaction_behavior(TransactionBehavior::Immediate);
    migrate(&mut conn)?;
    Ok(conn)
}

/// Applies the pending migrations in one transaction. `user_version` is read inside the
/// IMMEDIATE transaction so two instances starting together cannot both run a migration.
fn migrate(conn: &mut Connection) -> Result<(), LibraryError> {
    let tx = conn.transaction()?;
    let current: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let current = usize::try_from(current).unwrap_or(0);
    if current > MIGRATIONS.len() {
        return Err(LibraryError::Database(format!(
            "the library was written by a newer version of SuperImage Studio (schema {current}, this version knows {}); please update the app",
            MIGRATIONS.len()
        )));
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(current) {
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i64::try_from(index + 1).unwrap_or(i64::MAX))?;
    }
    tx.commit()?;
    Ok(())
}

/// The columns [`image_from_row`] reads, for `SELECT {IMAGE_COLUMNS} FROM images …`.
pub(crate) const IMAGE_COLUMNS: &str = "images.id, images.remote_id, images.batch_id, images.kind, images.file, images.thumb, images.url, \
     images.width, images.height, images.prompt, images.negative_prompt, images.model_id, images.model_title, images.params, \
     images.seed, images.cost_credits, images.cost_gems, images.created_at, images.rating, images.favorite, images.tags, \
     images.title, images.notes, images.parent_id, images.folder_id, images.profile_id, images.grid";

/// A row of `SELECT {IMAGE_COLUMNS}` as a record. Values another program may have written badly
/// (JSON, out-of-range numbers) fall back to defaults instead of failing the whole query.
pub(crate) fn image_from_row(row: &Row<'_>) -> rusqlite::Result<LibraryImage> {
    let remote =
        |name: &str| -> rusqlite::Result<Option<RemoteId>> { Ok(row.get::<_, Option<String>>(name)?.filter(|id| !id.is_empty()).map(RemoteId)) };
    let kind: String = row.get("kind")?;
    let params: String = row.get("params")?;
    let tags: String = row.get("tags")?;
    let grid: Option<String> = row.get("grid")?;
    let seed: Option<i64> = row.get("seed")?;
    Ok(LibraryImage {
        id: ImageId(row.get("id")?),
        remote_id: remote("remote_id")?,
        batch_id: remote("batch_id")?,
        kind: MediaKind::parse(&kind).unwrap_or_default(),
        file: row.get("file")?,
        thumb: row.get("thumb")?,
        url: row.get("url")?,
        width: u32::try_from(row.get::<_, i64>("width")?).unwrap_or(0),
        height: u32::try_from(row.get::<_, i64>("height")?).unwrap_or(0),
        prompt: row.get("prompt")?,
        negative_prompt: row.get("negative_prompt")?,
        model_id: remote("model_id")?,
        model_title: row.get("model_title")?,
        params: serde_json::from_str(&params).unwrap_or(Value::Null),
        // SQLite integers are signed; seeds are stored bit for bit (see `insert_image`).
        seed: seed.map(i64::cast_unsigned),
        cost_credits: row.get("cost_credits")?,
        cost_gems: row.get("cost_gems")?,
        created_at: row.get("created_at")?,
        rating: u8::try_from(row.get::<_, i64>("rating")?.clamp(0, 5)).unwrap_or(0),
        favorite: row.get::<_, i64>("favorite")? != 0,
        tags: serde_json::from_str(&tags).unwrap_or_default(),
        title: row.get("title")?,
        notes: row.get("notes")?,
        parent_id: row.get::<_, Option<i64>>("parent_id")?.map(ImageId),
        folder_id: remote("folder_id")?,
        profile_id: row.get("profile_id")?,
        grid: grid.and_then(|grid| serde_json::from_str(&grid).ok()),
    })
}

/// Normalised, de-duplicated tags in their first order.
pub(crate) fn clean_tags<'a>(tags: impl IntoIterator<Item = &'a String>) -> Vec<String> {
    let mut clean: Vec<String> = Vec::new();
    for tag in tags {
        if let Some(tag) = normalize_tag(tag)
            && !clean.contains(&tag)
        {
            clean.push(tag);
        }
    }
    clean
}

/// Tags as the JSON array stored in `images.tags`.
pub(crate) fn tags_json(tags: &[String]) -> String {
    serde_json::to_string(tags).unwrap_or_else(|_| "[]".to_owned())
}

/// Ids as one JSON array parameter, used as `id IN (SELECT value FROM json_each(?))`: one bound
/// value however many ids, so long selections never hit SQLite's parameter limit.
pub(crate) fn ids_json(ids: &[ImageId]) -> String {
    serde_json::to_string(ids).unwrap_or_else(|_| "[]".to_owned())
}

fn remote_text(id: &Option<RemoteId>) -> Option<&str> {
    id.as_ref().map(RemoteId::as_str).filter(|id| !id.is_empty())
}

/// Remembers the highest number given so far. SQLite would give the number of a deleted newest
/// picture to the next one, and whatever still names it (a job's results, a picture's parent, a
/// loaded thumbnail) would then mean the wrong picture. Call before deleting, in the same
/// transaction.
pub(crate) fn retire_ids(conn: &Connection) -> Result<(), LibraryError> {
    conn.execute(
        "INSERT INTO cache (key, value, stored_at) SELECT 'images.last', max(id), ?1 FROM images WHERE true HAVING max(id) IS NOT NULL
         ON CONFLICT(key) DO UPDATE SET value = max(CAST(value AS INTEGER), CAST(excluded.value AS INTEGER)), stored_at = excluded.stored_at",
        [superimage_core::now_millis()],
    )?;
    Ok(())
}

/// Inserts a record (its `id` is ignored) and returns the new id. A `parent_id` that no longer
/// exists is stored as no parent instead of failing the foreign key: the parent may have been
/// deleted while its child was being made.
pub(crate) fn insert_image(conn: &Connection, image: &LibraryImage) -> Result<i64, LibraryError> {
    let params = serde_json::to_string(&image.params).unwrap_or_else(|_| "null".to_owned());
    let grid = image.grid.as_ref().and_then(|grid| serde_json::to_string(grid).ok());
    conn.execute(
        "INSERT INTO images (id, remote_id, batch_id, kind, file, thumb, url, width, height, prompt, negative_prompt, model_id,
             model_title, params, seed, cost_credits, cost_gems, created_at, rating, favorite, tags, title, notes, parent_id,
             folder_id, profile_id, grid, grid_id)
         VALUES (1 + max(coalesce((SELECT max(id) FROM images), 0), coalesce((SELECT CAST(value AS INTEGER) FROM cache WHERE key = 'images.last'), 0)),
             :remote_id, :batch_id, :kind, :file, :thumb, :url, :width, :height, :prompt, :negative_prompt, :model_id,
             :model_title, :params, :seed, :cost_credits, :cost_gems, :created_at, :rating, :favorite, :tags, :title, :notes,
             (SELECT id FROM images WHERE id = :parent_id), :folder_id, :profile_id, :grid, :grid_id)",
        named_params! {
            ":remote_id": remote_text(&image.remote_id),
            ":batch_id": remote_text(&image.batch_id),
            ":kind": image.kind.as_str(),
            ":file": image.file,
            ":thumb": image.thumb,
            ":url": image.url,
            ":width": image.width,
            ":height": image.height,
            ":prompt": image.prompt,
            ":negative_prompt": image.negative_prompt,
            ":model_id": remote_text(&image.model_id),
            ":model_title": image.model_title,
            ":params": params,
            // A u64 does not fit SQLite's signed integer; the bits are kept, so every seed round-trips.
            ":seed": image.seed.map(u64::cast_signed),
            ":cost_credits": image.cost_credits,
            ":cost_gems": image.cost_gems,
            ":created_at": image.created_at,
            ":rating": image.rating.min(5),
            ":favorite": image.favorite,
            ":tags": tags_json(&clean_tags(&image.tags)),
            ":title": image.title,
            ":notes": image.notes,
            ":parent_id": image.parent_id.map(|id| id.0),
            ":folder_id": remote_text(&image.folder_id),
            ":profile_id": image.profile_id,
            ":grid": grid,
            ":grid_id": image.grid.as_ref().map(|grid| grid.id.as_str()),
        },
    )?;
    Ok(conn.last_insert_rowid())
}

pub(crate) fn get_image(conn: &Connection, id: ImageId) -> Result<Option<LibraryImage>, LibraryError> {
    Ok(conn.query_row(&format!("SELECT {IMAGE_COLUMNS} FROM images WHERE images.id = ?1"), [id.0], image_from_row).optional()?)
}

/// The records of `ids` in the order asked for; ids that do not exist are left out.
pub(crate) fn get_images(conn: &Connection, ids: &[ImageId]) -> Result<Vec<LibraryImage>, LibraryError> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let mut statement = conn.prepare(&format!("SELECT {IMAGE_COLUMNS} FROM images WHERE images.id IN (SELECT value FROM json_each(?1))"))?;
    let found: std::collections::HashMap<ImageId, LibraryImage> =
        statement.query_map([ids_json(ids)], image_from_row)?.map(|row| row.map(|image| (image.id, image))).collect::<rusqlite::Result<_>>()?;
    // `IN` returns rows in table order; callers want theirs (a selection, a lineage).
    Ok(ids.iter().filter_map(|id| found.get(id).cloned()).collect())
}
