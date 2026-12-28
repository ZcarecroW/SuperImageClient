---
name: rust-storage-images
description: Use when writing or reviewing Rust code that keeps a local image library - SQLite through rusqlite 0.43 (bundled SQLite 3.54.1 with FTS5, WAL, busy_timeout, foreign keys, PRAGMA user_version migrations, params!/named_params!, query_row/optional/query_map, transactions, JSON TEXT and BLOB columns, last_insert_rowid, dynamic WHERE with params_from_iter, safe FTS5 MATCH escaping with bm25 ranking, Mutex<Connection> vs connection-per-thread, two processes on one WAL file), image 0.25.10 (default-features=false PNG/JPEG/WebP, Limits for untrusted bytes, header-only dimensions, thumbnail/resize speed table, RGBA8 for GPU textures, JPEG quality, WebP encode is lossless-only), PNG tEXt/iTXt generation metadata spliced in without re-encoding pixels (plus a reader), and ZIP export with zip 9.9 (pure-Rust deflate, SimpleFileOptions). Has exact Cargo lines with licences, tested code, timings, and API changes vs rusqlite 0.29-0.32, image 0.24, zip 0.6/2.x.
---

# Local image library storage in Rust: rusqlite 0.43, image 0.25, PNG text chunks, zip 9

**In use since 2026-12-28: rusqlite 0.44.0** (SQLite 3.55.0; features `bundled`, `functions`) **and zip 9.10.1.** Only one
source change was needed: `ZipFile::name()` returns a `Result` now (names that are not UTF-8). Spending per local day uses a
registered SQL function (`local_day` in `crates/library/src/notes.rs`), because one UTC offset for all rows is wrong on the
other side of a clock change.

Everything below was compiled, run and checked with `cargo clippy --all-targets -- -D warnings`
(no warnings). The API facts come from the crates' own source in `~/.cargo/registry/src`, and
the "changed since" notes come from diffing against downloaded rusqlite 0.29.0 / 0.32.1,
image 0.24.9 and zip 0.6.6 / 2.6.1 sources.

**Verified on:** rustc 1.100.1 (20ddd0171 2026-11-25), cargo 1.100.1, edition 2024,
x86_64-pc-windows-msvc, Windows 11 Pro 10.0.26300, Intel i7-7700, 2026-12-01.
Crate versions: rusqlite 0.43.0 (libsqlite3-sys 0.40.0, SQLite 3.54.1), image 0.25.10,
png 0.18.1, zip 9.9.0, crc32fast 1.5.6, flate2 1.1.11, serde_json 1.0.154. These were the
newest versions on crates.io on that date (checked with `cargo search`).
macOS and Ubuntu 22.04 were **not** built here; see "Platforms" for what that rests on.
The verification project (it may have been cleaned up since) was
`C:\Users\zcrow\AppData\Local\Temp\claude\1c6ae7ffe73fa810\4fe2d154-5052-4e5b-bd39-6ee05f638265\scratchpad\skill-storage`.
It holds 14 tests (`cargo test --features rusqlite-json`), and
`cargo run --release -- two-proc` / `-- bench` run the two-process test and the timings.

## 1. Dependencies

```toml
[dependencies]
rusqlite   = { version = "0.43.0", features = ["bundled"] }
image      = { version = "0.25.10", default-features = false, features = ["png", "jpeg", "webp"] }
zip        = { version = "9.9.0", default-features = false, features = ["deflate-flate2-zlib-rs", "time"] }
crc32fast  = "1.5"    # CRC of spliced PNG chunks
flate2     = "1.1"    # only to read zTXt / compressed iTXt chunks
serde_json = "1"      # the params JSON column and the embedded JSON
# optional: png = "0.18.1"  # only for png::Decoder text reading / png::text_metadata encoders (tests use it)
```

| crate | why these features | licence |
|---|---|---|
| rusqlite 0.43.0 | `bundled` compiles SQLite 3.54.1 from C source through `cc`. It turns on FTS5, FTS3, JSON1, RTREE and STAT4 and implies `modern_sqlite`. With `bundled`, the build never uses the system libsqlite3. Without it, libsqlite3-sys 0.40 needs a system SQLite **>= 3.45.3**, and Ubuntu 22.04 ships 3.37.2. Default features (`cache` for `prepare_cached`, plus `ffi-sqlite-wasm-rs`, which only applies to wasm32-unknown-unknown) stay on. | MIT (SQLite itself is public domain) |
| image 0.25.10 | `default-features = false` drops avif (ravif/rav1e), exr, tiff, gif, bmp, dds, hdr, ico, pnm, qoi, tga and rayon. `png` decodes and encodes, `jpeg` decodes (zune-jpeg) and encodes (built-in encoder), `webp` decodes lossy and lossless and encodes **lossless only**. | MIT OR Apache-2.0 |
| zip 9.9.0 | The defaults would add aes-crypto, bzip2, deflate64, lzma, ppmd, xz, time and **zstd (C library zstd-sys)**. `deflate-flate2-zlib-rs` is DEFLATE through flate2 with the pure-Rust zlib-rs backend. `time` stamps entries with "now"; without it every entry is dated 1980-01-01. The `deflate` feature is zopfli plus zlib-rs, and zopfli is only used for levels 10..=264, so it is not needed. | MIT |
| crc32fast 1.5 | CRC-32 (ISO-HDLC, the PNG/zip polynomial). It is already in the tree through png and zip. | MIT OR Apache-2.0 |
| flate2 1.1 | zlib inflate for compressed text chunks. Already in the tree through png. | MIT OR Apache-2.0 |
| png 0.18.1 (optional) | Same version that image 0.25.10 uses, so no second copy is built. | MIT OR Apache-2.0 |

Every crate in the resolved normal-dependency tree (`cargo tree -e normal --format "{p} | {l}"`)
has a licence that is compatible with GPL-3.0-or-later: MIT, Apache-2.0, BSD-3-Clause
(moxcms and pxfm, colour management pulled in by image), Zlib (zlib-rs, foldhash),
Unlicense/MIT, CC0/MIT-0/Apache (constant_time_eq), 0BSD/MIT/Apache, and Unicode-3.0
(unicode-ident). macOS adds `nix` (MIT) and `libc`; Linux adds `libc` (MIT OR Apache-2.0).
Apache-2.0 is compatible with GPLv3, but it is not compatible with GPLv2-only code.

**Platforms.** SQLite is the only C code in the tree. Every other crate is pure Rust. That
means a C compiler is needed: MSVC Build Tools on Windows (verified), Xcode Command Line
Tools on macOS, and `build-essential` on Ubuntu 22.04. libsqlite3-sys requires Rust >= 1.88,
rusqlite and zip require >= 1.89, and image requires >= 1.88. Only one crate in the whole
graph can link `sqlite3` (`links = "sqlite3"`). If another dependency pulls a different
libsqlite3-sys major version, for example an older sqlx, resolution fails.

## 2. rusqlite 0.43

### 2.1 FTS5 is in `bundled` (proof)

The libsqlite3-sys 0.40 `build.rs` passes `-DSQLITE_ENABLE_FTS5 -DSQLITE_ENABLE_FTS3
-DSQLITE_ENABLE_JSON1 -DSQLITE_ENABLE_RTREE -DSQLITE_ENABLE_STAT4 -DSQLITE_DEFAULT_FOREIGN_KEYS=1
-DSQLITE_THREADSAFE=1 -DSQLITE_USE_URI ...`. No extra feature is needed. The tests confirmed:
`sqlite_version()` is `3.54.1`, `sqlite_compileoption_used('ENABLE_FTS5')` is `1`, an
external-content FTS5 table with triggers works, `MATCH` combined with
`ORDER BY bm25(images_fts, 10.0, 1.0, 3.0)` ranks the row that has "fox" three times
first, `prompt:creme` finds "Crème" (`remove_diacritics 2`), and
`INSERT INTO images_fts(images_fts) VALUES('integrity-check')` passes after UPDATE and DELETE.
Note: `SQLITE_DEFAULT_FOREIGN_KEYS=1` turns foreign keys on by default in the bundled build.
Still set the pragma, because a non-bundled build defaults to off.

### 2.2 Open, pragmas, migrations, schema, insert, read, search (compiled code)

```rust
//! rusqlite 0.43 (bundled SQLite 3.54.1): open, migrations, FTS5, CRUD, dynamic filters.

use std::path::Path;
use std::time::Duration;

use rusqlite::{
    Connection, OptionalExtension, ToSql, TransactionBehavior, named_params, params,
    params_from_iter,
};

/// Open (or create) the library database with the settings a desktop app wants.
pub fn open_db(path: &Path) -> rusqlite::Result<Connection> {
    let mut conn = Connection::open(path)?;
    // Wait up to 5 s for a lock instead of failing with SQLITE_BUSY at once.
    // (rusqlite already defaults to 5000 ms; set it explicitly so it is visible.)
    conn.busy_timeout(Duration::from_secs(5))?;
    // journal_mode returns a row, so use pragma_update_and_check (or pragma_update,
    // which ignores the row). `conn.execute("PRAGMA journal_mode=WAL", [])` would fail
    // with Error::ExecuteReturnedResults.
    let mode: String =
        conn.pragma_update_and_check(None, "journal_mode", "WAL", |row| row.get(0))?;
    debug_assert!(mode.eq_ignore_ascii_case("wal") || mode == "memory");
    conn.pragma_update(None, "synchronous", "NORMAL")?; // safe with WAL, much faster than FULL
    conn.pragma_update(None, "foreign_keys", true)?; // per-connection; bundled build defaults to ON
    // Writers should take the write lock up front (BEGIN IMMEDIATE): a DEFERRED
    // transaction that reads first and writes later can fail with SQLITE_BUSY
    // immediately (busy_timeout does not help with that lock upgrade).
    conn.set_transaction_behavior(TransactionBehavior::Immediate);
    migrate(&mut conn)?;
    Ok(conn)
}

/// Each entry upgrades the schema from version i to i + 1. Never edit an entry
/// once released: append a new one.
const MIGRATIONS: &[&str] = &[
    // v1
    "CREATE TABLE images (
        id            INTEGER PRIMARY KEY,
        file_path     TEXT    NOT NULL UNIQUE,
        prompt        TEXT    NOT NULL DEFAULT '',
        negative      TEXT    NOT NULL DEFAULT '',
        model         TEXT    NOT NULL DEFAULT '',
        width         INTEGER NOT NULL,
        height        INTEGER NOT NULL,
        params_json   TEXT    NOT NULL DEFAULT '{}' CHECK (json_valid(params_json)),
        thumbnail     BLOB,
        created_at    INTEGER NOT NULL DEFAULT (unixepoch())
     );
     CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE COLLATE NOCASE);
     CREATE TABLE image_tags (
        image_id INTEGER NOT NULL REFERENCES images(id) ON DELETE CASCADE,
        tag_id   INTEGER NOT NULL REFERENCES tags(id)   ON DELETE CASCADE,
        PRIMARY KEY (image_id, tag_id)
     ) WITHOUT ROWID;
     CREATE INDEX image_tags_tag ON image_tags(tag_id);

     -- External-content FTS5 index over images; kept in sync by triggers.
     CREATE VIRTUAL TABLE images_fts USING fts5(
        prompt, negative, model,
        content='images', content_rowid='id',
        tokenize='unicode61 remove_diacritics 2'
     );
     CREATE TRIGGER images_ai AFTER INSERT ON images BEGIN
        INSERT INTO images_fts(rowid, prompt, negative, model)
        VALUES (new.id, new.prompt, new.negative, new.model);
     END;
     CREATE TRIGGER images_ad AFTER DELETE ON images BEGIN
        INSERT INTO images_fts(images_fts, rowid, prompt, negative, model)
        VALUES ('delete', old.id, old.prompt, old.negative, old.model);
     END;
     CREATE TRIGGER images_au AFTER UPDATE OF prompt, negative, model ON images BEGIN
        INSERT INTO images_fts(images_fts, rowid, prompt, negative, model)
        VALUES ('delete', old.id, old.prompt, old.negative, old.model);
        INSERT INTO images_fts(rowid, prompt, negative, model)
        VALUES (new.id, new.prompt, new.negative, new.model);
     END;",
    // v2
    "ALTER TABLE images ADD COLUMN favorite INTEGER NOT NULL DEFAULT 0;
     CREATE INDEX images_created ON images(created_at DESC);",
];

/// Apply pending migrations atomically. Reading `user_version` inside the
/// IMMEDIATE transaction serialises concurrent migrators (two app instances).
pub fn migrate(conn: &mut Connection) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let current: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    let current = usize::try_from(current).unwrap_or(0);
    if current > MIGRATIONS.len() {
        // Database written by a newer app version: refuse rather than corrupt it.
        return Err(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
            Some(format!("db schema v{current} is newer than this build supports")),
        ));
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
        tx.execute_batch(sql)?; // execute_batch: multiple statements allowed
        tx.pragma_update(None, "user_version", (i + 1) as i64)?;
    }
    tx.commit()
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewImage<'a> {
    pub file_path: &'a str,
    pub prompt: &'a str,
    pub negative: &'a str,
    pub model: &'a str,
    pub width: u32,
    pub height: u32,
    pub params: &'a serde_json::Value,
    pub thumbnail: Option<&'a [u8]>,
}

/// Insert an image and its tags in one transaction; returns the new rowid.
pub fn insert_image(conn: &mut Connection, img: &NewImage<'_>, tags: &[&str]) -> rusqlite::Result<i64> {
    let tx = conn.transaction()?; // IMMEDIATE because of set_transaction_behavior above
    tx.execute(
        "INSERT INTO images (file_path, prompt, negative, model, width, height, params_json, thumbnail)
         VALUES (:path, :prompt, :negative, :model, :w, :h, :json, :thumb)",
        named_params! {
            ":path": img.file_path,
            ":prompt": img.prompt,
            ":negative": img.negative,
            ":model": img.model,
            ":w": img.width,          // u32 is fine; u64/usize need the `fallible_uint` feature
            ":h": img.height,
            ":json": img.params.to_string(), // JSON stored as TEXT
            ":thumb": img.thumbnail,          // Option<&[u8]> -> BLOB or NULL
        },
    )?;
    let image_id = tx.last_insert_rowid();
    {
        // prepare_cached needs the default `cache` feature (on unless default-features = false)
        let mut upsert_tag = tx.prepare_cached(
            "INSERT INTO tags(name) VALUES (?1)
             ON CONFLICT(name) DO UPDATE SET name = excluded.name
             RETURNING id",
        )?;
        let mut link = tx.prepare_cached("INSERT OR IGNORE INTO image_tags(image_id, tag_id) VALUES (?1, ?2)")?;
        for tag in tags {
            let tag_id: i64 = upsert_tag.query_row([tag], |r| r.get(0))?;
            link.execute(params![image_id, tag_id])?;
        }
    } // statements borrow `tx`; drop them before commit
    tx.commit()?;
    Ok(image_id)
}

#[derive(Debug, Clone, PartialEq)]
pub struct ImageRow {
    pub id: i64,
    pub file_path: String,
    pub prompt: String,
    pub width: u32,
    pub height: u32,
    pub params: serde_json::Value,
    pub thumbnail: Option<Vec<u8>>,
}

fn row_to_image(row: &rusqlite::Row<'_>) -> rusqlite::Result<ImageRow> {
    let json: String = row.get("params_json")?;
    let params = serde_json::from_str(&json).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(ImageRow {
        id: row.get("id")?,
        file_path: row.get("file_path")?,
        prompt: row.get("prompt")?,
        width: row.get("width")?,
        height: row.get("height")?,
        params,
        thumbnail: row.get("thumbnail")?, // BLOB -> Option<Vec<u8>>
    })
}

const IMAGE_COLS: &str = "images.id, images.file_path, images.prompt, images.width, images.height, images.params_json, images.thumbnail";

/// query_row + optional(): Ok(None) when no row matches.
pub fn get_image(conn: &Connection, id: i64) -> rusqlite::Result<Option<ImageRow>> {
    conn.query_row(
        &format!("SELECT {IMAGE_COLS} FROM images WHERE id = ?1"),
        [id],
        row_to_image,
    )
    .optional()
}

/// Turn arbitrary user text into a safe FTS5 query: every whitespace-separated
/// term becomes a quoted string ("" escapes a quote), terms are ANDed, and the
/// last term gets a prefix `*` for search-as-you-type. Returns None for blank input.
pub fn fts5_query(user_text: &str, prefix_last: bool) -> Option<String> {
    let terms: Vec<String> = user_text
        .split_whitespace()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect();
    if terms.is_empty() {
        return None;
    }
    let mut q = terms.join(" ");
    if prefix_last {
        q.push('*'); // `"term"*` is a valid FTS5 prefix query
    }
    Some(q)
}

#[derive(Debug, Default)]
pub struct Filter<'a> {
    pub text: Option<&'a str>,
    pub model: Option<&'a str>,
    pub min_width: Option<u32>,
    pub tag: Option<&'a str>,
    pub favorites_only: bool,
    pub limit: u32,
}

/// Dynamic WHERE clause: collect SQL fragments and boxed params side by side.
pub fn search(conn: &Connection, f: &Filter<'_>) -> rusqlite::Result<Vec<ImageRow>> {
    let mut sql = format!("SELECT {IMAGE_COLS} FROM images");
    let mut wheres: Vec<&str> = Vec::new();
    let mut args: Vec<Box<dyn ToSql>> = Vec::new();

    let fts = f.text.and_then(|t| fts5_query(t, true));
    if let Some(q) = &fts {
        sql.push_str(" JOIN images_fts ON images_fts.rowid = images.id");
        wheres.push("images_fts MATCH ?");
        args.push(Box::new(q.clone()));
    }
    if let Some(m) = f.model {
        wheres.push("images.model = ?");
        args.push(Box::new(m.to_owned()));
    }
    if let Some(w) = f.min_width {
        wheres.push("images.width >= ?");
        args.push(Box::new(w));
    }
    if let Some(tag) = f.tag {
        wheres.push(
            "EXISTS (SELECT 1 FROM image_tags it JOIN tags t ON t.id = it.tag_id
                     WHERE it.image_id = images.id AND t.name = ?)",
        );
        args.push(Box::new(tag.to_owned()));
    }
    if f.favorites_only {
        wheres.push("images.favorite = 1"); // no param needed
    }
    if !wheres.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&wheres.join(" AND "));
    }
    // bm25(): lower = better. Column weights: prompt 10, negative 1, model 3.
    sql.push_str(if fts.is_some() {
        " ORDER BY bm25(images_fts, 10.0, 1.0, 3.0), images.id DESC"
    } else {
        " ORDER BY images.created_at DESC, images.id DESC"
    });
    sql.push_str(" LIMIT ?");
    args.push(Box::new(f.limit.max(1)));

    let mut stmt = conn.prepare(&sql)?;
    // Box<dyn ToSql> implements ToSql, so an iterator of &Box<dyn ToSql> works:
    let rows = stmt.query_map(params_from_iter(args.iter()), row_to_image)?;
    rows.collect()
}

/// Same idea with a slice of `&dyn ToSql` (the other accepted form).
pub fn count_by_models(conn: &Connection, models: &[&str]) -> rusqlite::Result<i64> {
    if models.is_empty() {
        return Ok(0);
    }
    let placeholders = vec!["?"; models.len()].join(",");
    let sql = format!("SELECT count(*) FROM images WHERE model IN ({placeholders})");
    let refs: Vec<&dyn ToSql> = models.iter().map(|m| m as &dyn ToSql).collect();
    conn.query_row(&sql, refs.as_slice(), |r| r.get(0))
}
```

Verified behaviour (assertions in the tests):

* `journal_mode` reads back as `wal`, `foreign_keys` as 1, `busy_timeout` as 5000, and
  `synchronous` as 1 (NORMAL). `pragma_update(None, "foreign_keys", false/true)` really
  toggles the value (a `bool` binds as 0/1). Re-opening the database re-runs `migrate`
  without changing anything (it stays at user_version 2).
* `get_image(..).optional()` returns `Ok(None)` for a missing id. A BLOB reads back as
  `Option<Vec<u8>>`, NULL as `None`. JSON with non-ASCII text survives the round trip, and
  `json_extract(params_json,'$.seed')` works. `CHECK(json_valid(..))` rejects `{oops`.
* `last_insert_rowid()`, `Statement::insert(..)` (which returns the rowid) and
  `INSERT .. RETURNING id` with `query_row` produce consecutive ids.
* `ON DELETE CASCADE` cleared `image_tags`. The FTS triggers kept search correct after UPDATE
  and DELETE.
* Dropping a `Transaction` without `commit()` rolls it back.
* Error cheat sheet (each one asserted):
  * `conn.execute("PRAGMA journal_mode=WAL", [])` and `execute("INSERT .. RETURNING id", [])`
    return `Error::ExecuteReturnedResults`, because any statement that returns rows must go
    through `query_row` or `pragma_update_and_check`.
  * `execute("A; B", [])` returns `Error::MultipleStatement`. Use `execute_batch` instead.
  * `prepare("SELEC 1")` returns `Error::SqlInputError { .. }`, which carries the SQL and the
    offset.
  * A UNIQUE violation gives `e.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation)`.
  * `query_one` returns `Error::QueryReturnedMoreThanOneRow` if more than one row comes back.
    `query_row` silently takes the first row.
  * An FTS5 syntax error is
    `SqliteFailure(ffi::Error { code: ErrorCode::Unknown, extended_code: 1 }, Some("fts5: syntax error near ..."))`.
    It is raised when the statement runs, not when it is prepared.
* With the optional feature `rusqlite/serde_json`, `serde_json::Value` implements
  `ToSql`/`FromSql` directly and is stored as TEXT (also tested). The code above does not
  need that feature.

### 2.3 FTS5: user text must be escaped (measured)

Binding the text with `?` does **not** protect FTS5 syntax. The query string itself is parsed
by FTS5. The table shows `images_fts MATCH ?1` with the raw user string, then with
`fts5_query(input, true)`:

| user input | raw result | escaped query | escaped result |
|---|---|---|---|
| `fox"` | Err "unterminated string" | `"fox"""*` | Ok(3) |
| `fox AND` | Err "fts5: syntax error near """ | `"fox" "AND"*` | Ok(0) |
| `(fox` | Err syntax error | `"(fox"*` | Ok(3) |
| `NEAR(` | Err syntax error | `"NEAR("*` | Ok(0) |
| `fox -winter` | Err "no such column: winter" | `"fox" "-winter"*` | Ok(0) |
| `a:b` | Err "no such column: a" | `"a:b"*` | Ok(0) |
| `*` | Err "unknown special query" | `"*"*` | Ok(0) |
| `-` / `OR` | Err syntax error | `"-"*` / `"OR"*` | Ok(0) |

Every term becomes a quoted string, with `"` doubled inside it. Terms joined by spaces are
ANDed. A `*` after the closing quote makes the last term a prefix query (search as you type).
Blank input gives `None`, so leave out the MATCH. If you want power-user syntax, offer it as a
separate mode and show the error text when it fails.

### 2.4 Threads and processes

* `Connection` is `Send` but **not `Sync`**: the source has `unsafe impl Send for Connection {}`
  and an internal `RefCell`. `Statement<'conn>` and `Transaction<'conn>` borrow it.
  `Connection::open` uses `SQLITE_OPEN_NO_MUTEX`, because rusqlite enforces single-threaded
  use at compile time.
* The pattern verified here, and recommended for an egui app:
  * Keep one **writer** in `Arc<Mutex<Connection>>`, or own it on a dedicated DB thread
    that you send commands to over a channel.
  * Give each worker or reader thread its **own read-only connection**:
    `Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)`
    plus `busy_timeout`.
  * WAL lets readers run during a write.
  * Test: 4 threads each inserted 50 rows through the Mutex while 2 reader threads ran
    `count(*)` 50 times each on their own connections. Result: 200 rows, no errors, and the
    counts never went down.
  * Never lock the DB on the egui UI thread across frames. Do DB and image work on workers
    and send the results back.
* **Two processes** on one WAL file: the parent and a child process (the same exe started
  with `child-writer`) each did 300 separate IMMEDIATE transactions at the same time, with
  `busy_timeout(5 s)`. Run time was 0.35-0.5 s, no `SQLITE_BUSY` reached the code, the final
  count was 300 + 300, and FTS returned all 600. What makes this work:
  * WAL mode.
  * `busy_timeout`.
  * `set_transaction_behavior(TransactionBehavior::Immediate)`. A DEFERRED transaction that
    reads first and writes later can get `SQLITE_BUSY` at once; busy_timeout does not help
    with that lock upgrade.
  * `migrate()` reads `user_version` *inside* an IMMEDIATE transaction, so two instances
    starting together cannot both run the same migration.
* Not tested here (SQLite's own documentation): WAL needs shared memory, so the DB, `-wal` and
  `-shm` files must be on a local disk, not a network share.

### 2.5 Changes since 0.29-0.32 that break old code (from a source diff)

| old (0.29 / 0.32) | 0.43 |
|---|---|
| `u64`, `usize`, `NonZeroU64` and `NonZeroUsize` implement `ToSql`/`FromSql` | Only with the feature **`fallible_uint`**. Without it you get a compile error. Store sizes and timestamps as `i64` (or `u32`), or enable the feature. |
| `pragma_update(Some(DatabaseName::Main), ..)`, `DatabaseName` enum | `DatabaseName` is gone. `pragma_*` take `Option<&str>` (`None` = main). Other APIs take `N: rusqlite::Name` (`&str` or `&CStr`; `MAIN_DB`/`TEMP_DB` are `&CStr`). |
| `prepare`/`execute` silently ignored statements after the first one (they errored only with `extra_check`) | Always `Error::MultipleStatement`. Use `execute_batch` for scripts. |
| no `query_one` | `Connection::query_one` / `Statement::query_one` (exactly one row) |
| edition 2018 (0.29, libsqlite3-sys 0.26) / 2021 (0.32, libsqlite3-sys 0.30), no `rust-version` field | edition 2024, `rust-version = 1.89`, libsqlite3-sys 0.40 bundling SQLite 3.54.1; without `bundled` the system SQLite must be >= 3.45.3 |

Unchanged but easy to get wrong:
* `[]` / `()` means no parameters.
* `params![..]` builds `&[&dyn ToSql]`.
* `named_params!{":k": v}` builds `&[(&str, &dyn ToSql)]`.
* `&[(&str, T)]` with a single `T` also works.
* Arrays `[T; N]` (N <= 32) of one type work.
* `Row::get` accepts an index or a column name. For `images.id` the name is `"id"`.
* `changes()` returns `u64`, `execute()` returns `usize`.
* The default busy timeout is 5000 ms.

## 3. image 0.25.10 (PNG/JPEG/WebP, no default features)

```rust
//! image 0.25.10 with default-features = false, features = ["png", "jpeg", "webp"].

use std::io::Cursor;

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::codecs::webp::WebPEncoder;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, ImageResult, Limits};

/// Decode bytes from an untrusted source with hard limits.
/// Format is sniffed from magic bytes, never from the file extension.
pub fn decode_untrusted(bytes: &[u8], max_side: u32, max_alloc: u64) -> ImageResult<DynamicImage> {
    // `Limits` is #[non_exhaustive]: start from default()/no_limits() and set fields.
    let mut limits = Limits::default(); // default: max_alloc = 512 MiB, no dimension limit
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(max_alloc);

    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?; // io::Error -> ImageError via ?
    match reader.format() {
        Some(ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::WebP) => {}
        _ => {
            return Err(image::ImageError::Unsupported(
                image::error::UnsupportedError::from_format_and_kind(
                    image::error::ImageFormatHint::Unknown,
                    image::error::UnsupportedErrorKind::GenericFeature("only PNG/JPEG/WebP accepted".into()),
                ),
            ));
        }
    }
    reader.limits(limits); // &mut self setter, not a builder
    reader.decode()
}

/// Format + dimensions from the header only (no pixel decode).
pub fn probe(bytes: &[u8]) -> ImageResult<(ImageFormat, u32, u32)> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let format = reader.format().ok_or_else(|| {
        image::ImageError::Unsupported(image::error::UnsupportedError::from_format_and_kind(
            image::error::ImageFormatHint::Unknown,
            image::error::UnsupportedErrorKind::Format(image::error::ImageFormatHint::Unknown),
        ))
    })?;
    let decoder = reader.into_decoder()?; // parses headers only
    let (w, h) = decoder.dimensions();
    Ok((format, w, h))
}

/// Thumbnail that fits in `max_side` x `max_side`, keeping the aspect ratio.
/// `thumbnail()` = fast box-average downscale (good for >= 2x shrink).
/// `resize(.., Triangle)` = bilinear, a little slower, smoother.
/// Note: `thumbnail()` also UPSCALES smaller images (100x50 -> 256x128), so guard it.
pub fn make_thumbnail(img: &DynamicImage, max_side: u32) -> DynamicImage {
    if img.width() <= max_side && img.height() <= max_side {
        return img.clone();
    }
    img.thumbnail(max_side, max_side)
}

/// RGBA8 buffer for a GPU texture, e.g.
/// `egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &pixels)`.
pub fn to_texture_rgba8(img: DynamicImage) -> ([usize; 2], Vec<u8>) {
    let rgba = img.into_rgba8(); // no copy if it already is Rgba8
    let size = [rgba.width() as usize, rgba.height() as usize];
    (size, rgba.into_raw())
}

/// JPEG with explicit quality (1..=100). JPEG has no alpha: convert first.
pub fn encode_jpeg(img: &DynamicImage, quality: u8) -> ImageResult<Vec<u8>> {
    let mut out = Vec::new();
    let rgb = DynamicImage::ImageRgb8(img.to_rgb8());
    rgb.write_with_encoder(JpegEncoder::new_with_quality(&mut out, quality))?;
    Ok(out)
}

/// PNG; CompressionType::Fast is already the default in 0.25.
pub fn encode_png(img: &DynamicImage, best: bool) -> ImageResult<Vec<u8>> {
    let mut out = Vec::new();
    let compression = if best { CompressionType::Best } else { CompressionType::Fast };
    img.write_with_encoder(PngEncoder::new_with_quality(&mut out, compression, PngFilter::Adaptive))?;
    Ok(out)
}

/// WebP output is lossless (VP8L) only in the image crate.
pub fn encode_webp_lossless(img: &DynamicImage) -> ImageResult<Vec<u8>> {
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(img.to_rgba8()).write_with_encoder(WebPEncoder::new_lossless(&mut out))?;
    Ok(out)
}
```

Verified behaviour:

* **Decoding**
  * PNG, JPEG and lossless WebP each round-trip, and `probe` returns the right
    `(ImageFormat, 300, 200)` for all three.
  * PNG and WebP-lossless pixels come back identical.
  * JPEG decodes to `ImageRgb8`.
  * A real **lossy** WebP (VP8) decodes to Rgb8 1024x682. A lossy WebP **with alpha**
    (VP8X + ALPH) decodes to Rgba8 1847x886. Both were sample files from an Android Studio
    install.
* **Limits**
  * A 1000-wide image with `max_side = 512` gives `ImageError::Limits`.
  * A 40 000-byte output with `max_alloc = 30_000` gives `ImageError::Limits`.
  * Truncated PNG, random text, empty input and a GIF header all return `Err`, with no panic.
  * `Limits` is `#[non_exhaustive]`, so a struct literal does not compile. Mutate
    `Limits::default()` instead (its default is `max_alloc = 512 MiB` with no dimension limit).
  * `reader.limits(l)` is a `&mut self` setter, not a builder method.
* **Encoders**
  * `JpegEncoder::encode(rgba_bytes, w, h, ExtendedColorType::Rgba8)` returns
    `ImageError::Unsupported`. JPEG accepts only L8 and Rgb8.
  * `DynamicImage::write_with_encoder(..)` and `write_to(.., ImageFormat::Jpeg)` convert
    automatically and silently drop alpha.
  * q50 output is smaller than q95.
* **`thumbnail` also upscales:** `thumbnail(256,256)` on a 100x50 image returns 256x128.
  `resize` behaves the same way. `make_thumbnail` above guards against this.
* **Resize variants**
  * `resize` and `thumbnail` keep the aspect ratio: 2048x1024 becomes 256x128.
  * `resize_exact` stretches the image to 256x256.
  * `resize_to_fill` scales and crops the centre to 256x256.
* **WebP encoding is lossless only:** `WebPEncoder::new_lossless`. The source says "Right now
  only **lossless** encoding is supported. If you need **lossy** encoding, you'll have to use
  `libwebp`". `write_to(.., ImageFormat::WebP)` uses the lossless encoder too.
* The egui call in the comment (`ColorImage::from_rgba_unmultiplied`) is egui API and was not
  compiled here. `to_texture_rgba8` returns exactly `[w, h]` and `w*h*4` bytes (asserted).

**Timings** (release build, 2048x2048 RGBA8 image made of gradients plus noise, i7-7700,
Windows, single thread). Each number is the minimum of 7 runs. The range covers three
separate runs, because the machine was under background load:

| operation | fastest | range |
|---|---|---|
| decode PNG (Fast, 11.8 MB; noisy content) | 38 ms | 38-63 |
| decode JPEG q90 (2.7 MB) | 48 ms | 48-63 |
| decode WebP lossless (4.9 MB) | 70 ms | 70-74 |
| `probe` (header only) | <0.1 ms | - |
| `thumbnail(256,256)` | 8 ms | 8-21 |
| `resize(256,256, Nearest)` | 9 ms | 9-13 |
| `resize(.., Triangle)` | 26 ms | 26-31 |
| `resize(.., CatmullRom)` | 40 ms | 40-51 |
| `resize(.., Gaussian)` | 67 ms | 67-153 |
| `resize(.., Lanczos3)` | 88 ms | 88-257 |
| `clone().into_rgba8()` (already RGBA8) | 5 ms | 5-7 |
| encode 256x256 thumb: JPEG q85 / PNG Fast / WebP lossless | 1.6 / 0.7 / 1.0 ms | up to 2.7 / 1.1 / 1.3 |
| encode 2048: PNG Fast / PNG Best | 54 / 668 ms | 54-96 / 668-899 |
| encode 2048: WebP lossless / JPEG q90 | 44 / 168 ms | 44-63 / 168-184 |

What to use, given these numbers:
* Thumbnails: `thumbnail()` is the fastest good-looking downscale (box average), about 3x
  faster than `Triangle`.
* Large previews where quality matters: `Triangle` or `CatmullRom`.
* Avoid `Lanczos3` and `Gaussian` for bulk thumbnail generation.
* Store thumbnails as JPEG q80-85, or as lossless WebP or PNG if they need alpha.
* Never use PNG `Best` on the UI path.
* For a list view, `probe` costs nothing, so call it on every file.

Not benchmarked, a standard Cargo setting: debug builds decode images very slowly. Adding
`[profile.dev.package."*"] opt-level = 2` to the app's Cargo.toml usually fixes that.

### Changes since image 0.24 that break old code
* `image::io::Reader` is now `image::ImageReader` (the old alias is deprecated).
  `ImageReader::new` requires `BufRead + Seek`: use a `Cursor<&[u8]>`, or `BufReader<File>`
  for a file (`ImageReader::open` already wraps it).
* `ImageOutputFormat` (which held `Jpeg(quality)`) was removed. `write_to(w, ImageFormat)` has
  no quality argument, so use `write_with_encoder(JpegEncoder::new_with_quality(..))`.
  `write_to` needs `Write + Seek`; `write_with_encoder` with a `&mut Vec<u8>` does not.
* Features: `jpeg_rayon` is gone, and there is a new `default-formats` group with `avif`
  turned on by default. Always set `default-features = false`.
* `load_from_memory` uses the default `Limits`: 512 MiB allocation and **no** dimension limit.
  Use `decode_untrusted` for files from outside.

## 4. PNG text metadata without re-encoding

This keeps generation parameters inside the PNG. The code splices in a `tEXt` chunk (ASCII
text, for example `parameters`) or an uncompressed `iTXt` chunk (UTF-8, for example
`superimage` holding JSON) **right after IHDR**:
* The chunk layout is a 4-byte big-endian length, the 4-byte type, the data, then a CRC-32
  over type plus data.
* Every other chunk, IDAT included, is copied byte for byte.
* Any existing `tEXt`/`zTXt`/`iTXt` chunk with the same keyword is removed, so saving again
  does not create duplicates.

```rust
//! Insert / read PNG text chunks (tEXt, iTXt, zTXt) by splicing chunks.
//! The pixel data (IDAT) is copied byte-for-byte: no decode, no re-encode.

use std::fmt;
use std::io::Read;

const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];
/// Cap for inflating zTXt / compressed iTXt (zip-bomb guard).
const MAX_INFLATED_TEXT: u64 = 8 * 1024 * 1024;

#[derive(Debug)]
pub enum PngTextError {
    NotPng,
    Truncated,
    MissingIhdr,
    BadKeyword,
    TextContainsNul,
    TooLarge,
    BadCrc([u8; 4]),
    BadTextChunk([u8; 4]),
}

impl fmt::Display for PngTextError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotPng => f.write_str("not a PNG file"),
            Self::Truncated => f.write_str("truncated PNG chunk"),
            Self::MissingIhdr => f.write_str("first chunk is not IHDR"),
            Self::BadKeyword => f.write_str("keyword must be 1-79 printable Latin-1 chars"),
            Self::TextContainsNul => f.write_str("text must not contain NUL"),
            Self::TooLarge => f.write_str("chunk larger than 2^31-1 bytes"),
            Self::BadCrc(t) => write!(f, "CRC mismatch in {} chunk", String::from_utf8_lossy(t)),
            Self::BadTextChunk(t) => write!(f, "malformed {} chunk", String::from_utf8_lossy(t)),
        }
    }
}
impl std::error::Error for PngTextError {}

struct Chunk<'a> {
    ty: [u8; 4],
    data: &'a [u8],
    /// whole chunk incl. length, type and CRC
    raw: &'a [u8],
}

/// Walk chunks (stops after IEND); validates signature, lengths and that IHDR comes first.
fn chunks(png: &[u8]) -> Result<Vec<Chunk<'_>>, PngTextError> {
    if png.len() < 8 || png[..8] != PNG_SIG {
        return Err(PngTextError::NotPng);
    }
    let mut out = Vec::new();
    let mut pos = 8;
    while pos < png.len() {
        let hdr = png.get(pos..pos + 8).ok_or(PngTextError::Truncated)?;
        let len = u32::from_be_bytes(hdr[..4].try_into().unwrap()) as usize;
        if len > i32::MAX as usize {
            return Err(PngTextError::TooLarge);
        }
        let ty: [u8; 4] = hdr[4..8].try_into().unwrap();
        let end = pos
            .checked_add(12 + len)
            .filter(|&e| e <= png.len())
            .ok_or(PngTextError::Truncated)?;
        out.push(Chunk { ty, data: &png[pos + 8..pos + 8 + len], raw: &png[pos..end] });
        pos = end;
        if &ty == b"IEND" {
            break; // ignore trailing garbage after IEND
        }
    }
    match out.first() {
        Some(c) if &c.ty == b"IHDR" && c.data.len() == 13 => Ok(out),
        _ => Err(PngTextError::MissingIhdr),
    }
}

fn write_chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) -> Result<(), PngTextError> {
    let len = u32::try_from(data.len()).ok().filter(|&l| l <= i32::MAX as u32).ok_or(PngTextError::TooLarge)?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(ty);
    out.extend_from_slice(data);
    let mut h = crc32fast::Hasher::new(); // CRC-32/ISO-HDLC over type + data, as PNG requires
    h.update(ty);
    h.update(data);
    out.extend_from_slice(&h.finalize().to_be_bytes());
    Ok(())
}

fn valid_keyword(k: &str) -> bool {
    // PNG: 1-79 bytes of Latin-1, printable (32-126, 161-255), no leading/trailing/double spaces.
    (1..=79).contains(&k.chars().count())
        && k.chars().all(|c| matches!(c as u32, 32..=126 | 161..=255))
        && !k.starts_with(' ')
        && !k.ends_with(' ')
        && !k.contains("  ")
}

/// Keyword of a tEXt/zTXt/iTXt chunk (bytes before the first NUL), if any.
fn text_keyword<'a>(c: &Chunk<'a>) -> Option<&'a [u8]> {
    matches!(&c.ty, b"tEXt" | b"zTXt" | b"iTXt")
        .then(|| c.data.split(|&b| b == 0).next())
        .flatten()
}

fn latin1_bytes(s: &str) -> Vec<u8> {
    s.chars().map(|c| c as u32 as u8).collect() // only called after validation
}

/// Return a copy of `png` with a text chunk for `keyword` inserted right after IHDR.
/// Existing tEXt/zTXt/iTXt chunks with the same keyword are removed (so re-saving
/// does not duplicate). ASCII text -> `tEXt`; anything else -> uncompressed UTF-8 `iTXt`.
pub fn add_png_text(png: &[u8], keyword: &str, text: &str) -> Result<Vec<u8>, PngTextError> {
    if !valid_keyword(keyword) {
        return Err(PngTextError::BadKeyword);
    }
    if text.contains('\0') {
        return Err(PngTextError::TextContainsNul);
    }
    let kw = latin1_bytes(keyword);
    let all = chunks(png)?;

    let mut data = Vec::with_capacity(kw.len() + text.len() + 5);
    data.extend_from_slice(&kw);
    data.push(0);
    let ty: &[u8; 4] = if text.is_ascii() {
        data.extend_from_slice(text.as_bytes()); // tEXt: keyword \0 text (Latin-1)
        b"tEXt"
    } else {
        // iTXt: keyword \0 compression_flag compression_method language_tag \0 translated_keyword \0 text(UTF-8)
        data.extend_from_slice(&[0, 0, 0, 0]);
        data.extend_from_slice(text.as_bytes());
        b"iTXt"
    };

    let mut out = Vec::with_capacity(png.len() + data.len() + 12);
    out.extend_from_slice(&PNG_SIG);
    for (i, c) in all.iter().enumerate() {
        if text_keyword(c) == Some(kw.as_slice()) {
            continue; // drop old value of this keyword
        }
        out.extend_from_slice(c.raw);
        if i == 0 {
            write_chunk(&mut out, ty, &data)?; // directly after IHDR
        }
    }
    Ok(out)
}

fn inflate_capped(z: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(z).take(MAX_INFLATED_TEXT + 1).read_to_end(&mut out).ok()?;
    (out.len() as u64 <= MAX_INFLATED_TEXT).then_some(out)
}

/// Read all text chunks (keyword, text) without decoding pixels.
/// Handles tEXt (Latin-1), zTXt and iTXt (compressed or not). Verifies CRCs of text chunks.
pub fn read_png_texts(png: &[u8]) -> Result<Vec<(String, String)>, PngTextError> {
    let mut out = Vec::new();
    for c in chunks(png)? {
        if !matches!(&c.ty, b"tEXt" | b"zTXt" | b"iTXt") {
            continue;
        }
        let stored_crc = u32::from_be_bytes(c.raw[c.raw.len() - 4..].try_into().unwrap());
        let mut h = crc32fast::Hasher::new();
        h.update(&c.ty);
        h.update(c.data);
        if h.finalize() != stored_crc {
            return Err(PngTextError::BadCrc(c.ty));
        }
        let bad = || PngTextError::BadTextChunk(c.ty);
        let nul = c.data.iter().position(|&b| b == 0).ok_or_else(bad)?;
        let keyword: String = c.data[..nul].iter().map(|&b| b as char).collect(); // Latin-1
        let rest = &c.data[nul + 1..];
        let text = match &c.ty {
            b"tEXt" => rest.iter().map(|&b| b as char).collect(),
            b"zTXt" => {
                // compression method byte (0 = zlib) then zlib stream of Latin-1 text
                let (&method, z) = rest.split_first().ok_or_else(bad)?;
                if method != 0 {
                    return Err(bad());
                }
                inflate_capped(z).ok_or_else(bad)?.iter().map(|&b| b as char).collect()
            }
            _ => {
                // iTXt
                let (&flag, rest) = rest.split_first().ok_or_else(bad)?;
                let (_method, rest) = rest.split_first().ok_or_else(bad)?;
                let lang_end = rest.iter().position(|&b| b == 0).ok_or_else(bad)?;
                let rest = &rest[lang_end + 1..];
                let tk_end = rest.iter().position(|&b| b == 0).ok_or_else(bad)?;
                let body = &rest[tk_end + 1..];
                let bytes = if flag == 1 { inflate_capped(body).ok_or_else(bad)? } else { body.to_vec() };
                String::from_utf8(bytes).map_err(|_| bad())?
            }
        };
        out.push((keyword, text));
    }
    Ok(out)
}
```

Verified behaviour:
* After adding `parameters` (ASCII) and `superimage` (JSON with "猫" and an emoji), and adding
  `parameters` a second time, `read_png_texts` returns exactly two entries.
* `png::Decoder` (which checks CRCs by default) reports `tEXt` in
  `info.uncompressed_latin1_text` and the `iTXt` in `info.utf8_text` (`get_text()` returns the
  JSON).
* `image::load_from_memory` decodes the result with **identical RGBA pixels**. The IDAT chunk
  bytes are identical, and the chunk order is `IHDR, tEXt, iTXt, IDAT, IEND`.
* The chunk bytes are **identical** to what `png::text_metadata::TEXtChunk::new(k, v).encode(&mut buf)`
  and `ITXtChunk::new(k, v).encode(&mut buf)` produce. Those encoders write a complete chunk
  (length, type, data, CRC), so they are a drop-in way to build the chunk if `png` is already
  a dependency.
* The reader also decodes chunks written by the png crate: a `tEXt` before IDAT, plus a `zTXt`
  and a *compressed* `iTXt` **after** IDAT.
* The following are rejected: not a PNG, a truncated file, an empty keyword, an 80-character
  keyword, a non-Latin-1 keyword, NUL in the text, and a flipped data byte (`BadCrc`).

Reading text with the png crate instead:
* `png::Decoder::new(Cursor::new(bytes)).read_info()?`
* `reader.info()` only contains chunks that come **before** the first IDAT. Call
  `reader.finish()?` first to also collect chunks that come after the image data.
* The image crate does not expose PNG text chunks at all. `ImageDecoder` only has
  `icc_profile`, `exif_metadata`, `xmp_metadata`, `iptc_metadata` and `orientation`.
* The manual reader above never inflates IDAT, so it is the cheap choice when scanning a
  whole library.

## 5. ZIP export with zip 9.9

```rust
//! zip 9.9 with default-features = false, features = ["deflate-flate2-zlib-rs", "time"].

use std::fs::File;
use std::io::{BufWriter, Cursor, Seek, Write};
use std::path::Path;

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

pub struct ExportEntry<'a> {
    /// Path inside the archive, always with '/' separators.
    pub name: &'a str,
    pub data: &'a [u8],
}

/// Write entries to any `Write + Seek` (a File, a Cursor<Vec<u8>>, ...).
/// Already-compressed media (PNG/JPEG/WebP) is stored, text is deflated.
pub fn write_zip<W: Write + Seek>(out: W, entries: &[ExportEntry<'_>]) -> zip::result::ZipResult<W> {
    let mut zip = ZipWriter::new(out);
    let deflated = SimpleFileOptions::default() // last_modified_time = now (needs the `time` feature)
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(6)) // Option<i64>; 1..=9 for flate2 backends
        .unix_permissions(0o644);
    // Stored only accepts compression_level(None): reset it, or start_file fails with
    // UnsupportedArchive("Unsupported compression level").
    let stored = deflated
        .compression_method(CompressionMethod::Stored)
        .compression_level(None);
    zip.add_directory("images/", deflated)?;
    for e in entries {
        let is_media = [".png", ".jpg", ".jpeg", ".webp"]
            .iter()
            .any(|ext| e.name.to_ascii_lowercase().ends_with(ext));
        zip.start_file(e.name, if is_media { stored } else { deflated })?;
        zip.write_all(e.data)?; // ZipWriter implements io::Write
    }
    zip.finish() // writes the central directory; returns the inner writer
}

/// Export to a file on disk (buffered). Write to a temp name and rename so a
/// crash never leaves a half-written .zip under the final name.
pub fn export_to_file(path: &Path, entries: &[ExportEntry<'_>]) -> zip::result::ZipResult<()> {
    let tmp = path.with_extension("zip.part");
    let file = File::create(&tmp)?;
    let writer = write_zip(BufWriter::new(file), entries)?;
    let file = writer.into_inner().map_err(|e| e.into_error())?; // flush BufWriter
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Add a file from disk without loading it fully into memory.
pub fn add_file_streaming<W: Write + Seek>(
    zip: &mut ZipWriter<W>,
    name_in_zip: &str,
    src: &Path,
    options: SimpleFileOptions,
) -> zip::result::ZipResult<u64> {
    zip.start_file(name_in_zip, options)?;
    let mut f = File::open(src)?;
    Ok(std::io::copy(&mut f, zip)?)
}

/// In-memory zip (e.g. for clipboard / upload).
pub fn zip_to_vec(entries: &[ExportEntry<'_>]) -> zip::result::ZipResult<Vec<u8>> {
    Ok(write_zip(Cursor::new(Vec::new()), entries)?.into_inner())
}
```

Verified behaviour:
* **Reading back:** a `ZipArchive` contains 4 entries (the directory plus 3 files).
  * The `.png` is `Stored` with its original size.
  * The JSON is `Deflated`, with `compressed_size < size`, and reads back identical.
  * `images/` reports `is_dir()`.
* **Writing:**
  * The file export reads back.
  * Streaming a 100 kB file with `io::copy` works, and the default method is `Deflated`
    (because a deflate feature is enabled).
  * A duplicate entry name causes `start_file` to fail.
* **Timestamps**, three cases:
  * `time` enabled with `SimpleFileOptions::default()`: the timestamp is "now" in **UTC**.
    The test printed 00:23 while local time (UTC+1) was 01:23. Unzip tools show DOS times as
    local time.
  * `SimpleFileOptions::DEFAULT` (a const) is always 1980-01-01 00:00:00.
  * An explicit time: `zip::DateTime::from_date_and_time(2026, 12, 1, 10, 30, 0)?` with
    `.last_modified_time(dt)` reads back equal.
* **Trap (found while testing):** if you derive `Stored` options from options that set
  `compression_level(Some(6))`, `start_file` fails with
  `UnsupportedArchive("Unsupported compression level")`. Stored only accepts `None`, so reset
  it with `.compression_level(None)`.

### Changes since zip 0.6 / 2.x that break old code (from source diff and CHANGELOG)
* **0.6:**
  * `FileOptions` was a concrete struct used as `FileOptions::default()`.
  * `compression_level(Option<i32>)`.
  * `finish(&mut self)`.
  * `start_file<S: Into<String>>`.
  * The `deflate` feature meant flate2's miniz backend; `deflate-miniz` and `deflate-zlib`
    also existed.
* **2.x:**
  * `FileOptions<'k, T>` with the aliases `SimpleFileOptions` and `FullFileOptions<'k>`.
  * `compression_level(Option<i64>)`.
  * `finish(self)` consumes the writer.
* **9.9:**
  * `FileOptions<'k, 'n, T>` has a second lifetime for `.name(&[u8])`, which allows raw,
    non-UTF-8 names. Use the alias `SimpleFileOptions` (= `FileOptions<'static,'static,()>`)
    and do not name the generic type.
  * `start_file<S: ToString, T>(name, options)`.
  * `SimpleFileOptions::DEFAULT` is a const (since 7.0).
  * `deflate-miniz` was removed (3.0).
  * `deflate-zlib` is now `deflate-flate2-zlib`, and there are `-zlib-ng`, `-zlib-ng-compat`
    and `-zlib-rs` variants.
  * Since 3.0 `deflate-flate2` alone no longer picks a flate2 backend, so pick a `deflate-flate2-*` feature.
  * 7.0 removed the `getrandom`, `hmac`, `pbkdf2`, `sha1` and `zeroize` features (and the
    `lzma-static`/`xz-static` aliases).
  * Edition 2024 and MSRV 1.89.
* **Dropping** a `ZipWriter` finalizes the archive, but any error is only printed to stderr.
  Always call `finish()` and handle its `Result`.
* `ZipWriter::new_stream(w)` handles writers without `Seek`. `ZipWriter::set_auto_large_file()`
  turns on ZIP64 automatically.

## 6. Pitfall checklist
* rusqlite:
  * No `u64`/`usize` binding without `fallible_uint`.
  * Statements that return rows need `query_row`, never `execute`.
  * One statement per `prepare`/`execute`; use `execute_batch` for scripts.
  * Use `Immediate` transactions for writers.
  * Read `user_version` inside the migration transaction.
  * Escape FTS5 input, and remember that `bm25()` is "lower is better".
  * Prefer `i64` for ids. `last_insert_rowid` belongs to the connection, so call it while you
    hold the Mutex.
* image:
  * `default-features = false`, otherwise you get avif/rav1e and rayon.
  * Use `Limits` and `with_guessed_format()` for untrusted bytes.
  * `thumbnail` upscales.
  * JPEG has no alpha.
  * WebP encoding is lossless only.
* PNG text:
  * tEXt is Latin-1, so use iTXt for anything that is not ASCII.
  * Keywords must be 1-79 Latin-1 characters.
  * Insert after IHDR so that readers which stop at IDAT still see the chunk.
  * Never re-encode the image just to add metadata.
* zip:
  * `default-features = false`, otherwise you pull in C zstd.
  * Add `time`, or set `last_modified_time` yourself.
  * Stored entries need `compression_level(None)`.
  * Call `finish()`.
  * Store PNG/JPEG/WebP files as `Stored`, because they are already compressed.
