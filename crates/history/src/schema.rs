//! The database layout and its forward migrations.
//!
//! `PRAGMA user_version` holds the schema version. Opening a database runs every migration above
//! its version, in order, inside one transaction, so a failed or interrupted migration leaves the
//! database as it was. A database from a newer Glimpsfy is left untouched and refused.
//!
//! Adding a version: append one migration to [`MIGRATIONS`] (never edit a released one), then
//! run `cargo test -p glimpsfy-history -- --ignored write_schema_fixture` once to freeze a
//! database of the new version in `crates/history/fixtures/`. The migration test opens every
//! fixture there and checks that no row is lost.

use rusqlite::functions::FunctionFlags;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};

use crate::fold::{fold, fold_for_sorting, fold_words, FOLD_VERSION};
use crate::{HistoryError, Result};

/// One SQL batch per version; `MIGRATIONS[0]` makes version 1 from an empty database.
const MIGRATIONS: &[&str] = &[
    // ----------------------------------------------------------------------------------- 1
    r#"
    CREATE TABLE entries (
        seq INTEGER PRIMARY KEY,
        id TEXT NOT NULL UNIQUE,
        kind TEXT NOT NULL CHECK (kind IN ('screenshot', 'recording', 'textCopy')),
        name TEXT NOT NULL,
        created_at_ms INTEGER NOT NULL,
        -- the history's own files, relative to the history's folder
        file TEXT,
        thumbnail TEXT,
        thumbnail_bytes INTEGER,
        annotations TEXT,
        -- the user's own file, absolute
        saved_path TEXT,
        width INTEGER,
        height INTEGER,
        scale REAL,
        duration_ms INTEGER,
        file_bytes INTEGER,
        app_name TEXT,
        bundle_id TEXT,
        window_title TEXT,
        display_id INTEGER,
        display_name TEXT,
        -- recognised or copied text, and the recognised lines with their boxes as JSON
        text TEXT,
        text_lines TEXT,
        text_line_count INTEGER NOT NULL DEFAULT 0,
        text_state TEXT NOT NULL DEFAULT 'none',
        text_attempts INTEGER NOT NULL DEFAULT 0,
        text_retry_at_ms INTEGER,
        hosted_provider TEXT,
        hosted_url TEXT,
        hosted_deletion TEXT,
        hosted_uploaded_at_ms INTEGER,
        hosted_expires_at_ms INTEGER,
        pinned INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX entries_by_time ON entries (created_at_ms, seq);
    CREATE INDEX entries_by_app ON entries (app_name);
    CREATE INDEX entries_text_queue ON entries (text_state, text_retry_at_ms);

    CREATE TABLE meta (key TEXT PRIMARY KEY, value) WITHOUT ROWID;

    -- The search index holds folded copies (fold.rs) of the searchable fields, kept in step with
    -- `entries` by the triggers below; its rowid is `entries.seq`.
    CREATE VIRTUAL TABLE entries_fts USING fts5 (
        name, window_title, app_name, text,
        tokenize = 'unicode61 remove_diacritics 0',
        prefix = '2 3'
    );
    CREATE TRIGGER entries_fts_insert AFTER INSERT ON entries BEGIN
        INSERT INTO entries_fts (rowid, name, window_title, app_name, text)
        VALUES (new.seq, history_fold(new.name), history_fold(new.window_title),
                history_fold(new.app_name), history_fold(new.text));
    END;
    CREATE TRIGGER entries_fts_update AFTER UPDATE OF name, window_title, app_name, text ON entries BEGIN
        UPDATE entries_fts SET name = history_fold(new.name), window_title = history_fold(new.window_title),
            app_name = history_fold(new.app_name), text = history_fold(new.text)
        WHERE rowid = new.seq;
    END;
    CREATE TRIGGER entries_fts_delete AFTER DELETE ON entries BEGIN
        DELETE FROM entries_fts WHERE rowid = old.seq;
    END;
    "#,
    // ----------------------------------------------------------------------------------- 2
    // A series of interval captures is one entry whose `saved_path` is the series' folder, with
    // one row per frame in `series_frames`. SQLite cannot change a CHECK in place, so `entries`
    // is rebuilt with the new kind; `seq` is copied as it is, which keeps every row's search
    // index entry (its rowid) valid, and the triggers are made again on the new table.
    r#"
    CREATE TABLE entries_v2 (
        seq INTEGER PRIMARY KEY,
        id TEXT NOT NULL UNIQUE,
        kind TEXT NOT NULL CHECK (kind IN ('screenshot', 'recording', 'textCopy', 'series')),
        name TEXT NOT NULL,
        created_at_ms INTEGER NOT NULL,
        file TEXT,
        thumbnail TEXT,
        thumbnail_bytes INTEGER,
        annotations TEXT,
        saved_path TEXT,
        width INTEGER,
        height INTEGER,
        scale REAL,
        duration_ms INTEGER,
        file_bytes INTEGER,
        app_name TEXT,
        bundle_id TEXT,
        window_title TEXT,
        display_id INTEGER,
        display_name TEXT,
        text TEXT,
        text_lines TEXT,
        text_line_count INTEGER NOT NULL DEFAULT 0,
        text_state TEXT NOT NULL DEFAULT 'none',
        text_attempts INTEGER NOT NULL DEFAULT 0,
        text_retry_at_ms INTEGER,
        hosted_provider TEXT,
        hosted_url TEXT,
        hosted_deletion TEXT,
        hosted_uploaded_at_ms INTEGER,
        hosted_expires_at_ms INTEGER,
        pinned INTEGER NOT NULL DEFAULT 0,
        -- a series: the planned interval, the frames written so far and how many were skipped
        series_interval_ms INTEGER,
        series_count INTEGER,
        series_skipped INTEGER
    );
    INSERT INTO entries_v2 (seq, id, kind, name, created_at_ms, file, thumbnail, thumbnail_bytes, annotations,
        saved_path, width, height, scale, duration_ms, file_bytes, app_name, bundle_id, window_title, display_id,
        display_name, text, text_lines, text_line_count, text_state, text_attempts, text_retry_at_ms,
        hosted_provider, hosted_url, hosted_deletion, hosted_uploaded_at_ms, hosted_expires_at_ms, pinned)
    SELECT seq, id, kind, name, created_at_ms, file, thumbnail, thumbnail_bytes, annotations,
        saved_path, width, height, scale, duration_ms, file_bytes, app_name, bundle_id, window_title, display_id,
        display_name, text, text_lines, text_line_count, text_state, text_attempts, text_retry_at_ms,
        hosted_provider, hosted_url, hosted_deletion, hosted_uploaded_at_ms, hosted_expires_at_ms, pinned
    FROM entries;
    DROP TABLE entries;
    ALTER TABLE entries_v2 RENAME TO entries;
    CREATE INDEX entries_by_time ON entries (created_at_ms, seq);
    CREATE INDEX entries_by_app ON entries (app_name);
    CREATE INDEX entries_text_queue ON entries (text_state, text_retry_at_ms);
    CREATE TRIGGER entries_fts_insert AFTER INSERT ON entries BEGIN
        INSERT INTO entries_fts (rowid, name, window_title, app_name, text)
        VALUES (new.seq, history_fold(new.name), history_fold(new.window_title),
                history_fold(new.app_name), history_fold(new.text));
    END;
    CREATE TRIGGER entries_fts_update AFTER UPDATE OF name, window_title, app_name, text ON entries BEGIN
        UPDATE entries_fts SET name = history_fold(new.name), window_title = history_fold(new.window_title),
            app_name = history_fold(new.app_name), text = history_fold(new.text)
        WHERE rowid = new.seq;
    END;
    CREATE TRIGGER entries_fts_delete AFTER DELETE ON entries BEGIN
        DELETE FROM entries_fts WHERE rowid = old.seq;
    END;

    -- One row per frame of a series, in order. `file` is the frame's name inside the series'
    -- folder, or NULL for a frame that was skipped (the system did not deliver it in time).
    CREATE TABLE series_frames (
        entry_id TEXT NOT NULL,
        idx INTEGER NOT NULL,
        taken_at_ms INTEGER NOT NULL,
        file TEXT,
        PRIMARY KEY (entry_id, idx)
    ) WITHOUT ROWID;
    "#,
    // ----------------------------------------------------------------------------------- 3
    // Retake: `taken_from` (JSON, `TakenFrom`) says which part of which window a capture shows,
    // and `previous_id` names the entry a retake is the newer version of. Both only add a
    // nullable column, so every older row stays as it is.
    r#"
    ALTER TABLE entries ADD COLUMN taken_from TEXT;
    ALTER TABLE entries ADD COLUMN previous_id TEXT;
    "#,
    // ----------------------------------------------------------------------------------- 4
    // What is said in a recording. `spoken` holds all of it and joins the search index, so the
    // words of a search may fall into different sentences and still find the recording.
    // `segments` holds the sentences with their times, which say where in it. `speech_count` is
    // NULL until a recording's speech was read, and 0 when nothing is said in it. FTS5 cannot add
    // a column, so the index is made again from `entries`.
    r#"
    ALTER TABLE entries ADD COLUMN spoken TEXT;
    ALTER TABLE entries ADD COLUMN speech_count INTEGER;
    CREATE TABLE segments (
        entry_id TEXT NOT NULL,
        idx INTEGER NOT NULL,
        start_ms INTEGER NOT NULL,
        end_ms INTEGER NOT NULL,
        text TEXT NOT NULL,
        -- its folded words (`fold_words`), which the search looks through
        folded TEXT NOT NULL,
        PRIMARY KEY (entry_id, idx)
    ) WITHOUT ROWID;
    DROP TRIGGER entries_fts_insert;
    DROP TRIGGER entries_fts_update;
    DROP TRIGGER entries_fts_delete;
    DROP TABLE entries_fts;
    CREATE VIRTUAL TABLE entries_fts USING fts5 (
        name, window_title, app_name, text, spoken,
        tokenize = 'unicode61 remove_diacritics 0',
        prefix = '2 3'
    );
    INSERT INTO entries_fts (rowid, name, window_title, app_name, text, spoken)
    SELECT seq, history_fold(name), history_fold(window_title), history_fold(app_name), history_fold(text), NULL
    FROM entries;
    CREATE TRIGGER entries_fts_insert AFTER INSERT ON entries BEGIN
        INSERT INTO entries_fts (rowid, name, window_title, app_name, text, spoken)
        VALUES (new.seq, history_fold(new.name), history_fold(new.window_title),
                history_fold(new.app_name), history_fold(new.text), history_fold(new.spoken));
    END;
    CREATE TRIGGER entries_fts_update AFTER UPDATE OF name, window_title, app_name, text, spoken ON entries BEGIN
        UPDATE entries_fts SET name = history_fold(new.name), window_title = history_fold(new.window_title),
            app_name = history_fold(new.app_name), text = history_fold(new.text), spoken = history_fold(new.spoken)
        WHERE rowid = new.seq;
    END;
    -- Whatever deletes an entry deletes its sentences in the same transaction.
    CREATE TRIGGER entries_fts_delete AFTER DELETE ON entries BEGIN
        DELETE FROM entries_fts WHERE rowid = old.seq;
        DELETE FROM segments WHERE entry_id = old.id;
    END;
    "#,
    // ----------------------------------------------------------------------------------- 5
    // What is written on the screen in a recording, built as the speech is: `shown` joins the
    // search index, `screen_texts` holds each line with the span it stood on the screen, and
    // `screen_count` is NULL until the recording's pictures were read.
    r#"
    ALTER TABLE entries ADD COLUMN shown TEXT;
    ALTER TABLE entries ADD COLUMN screen_count INTEGER;
    CREATE TABLE screen_texts (
        entry_id TEXT NOT NULL,
        idx INTEGER NOT NULL,
        start_ms INTEGER NOT NULL,
        end_ms INTEGER NOT NULL,
        text TEXT NOT NULL,
        folded TEXT NOT NULL,
        PRIMARY KEY (entry_id, idx)
    ) WITHOUT ROWID;
    DROP TRIGGER entries_fts_insert;
    DROP TRIGGER entries_fts_update;
    DROP TRIGGER entries_fts_delete;
    DROP TABLE entries_fts;
    CREATE VIRTUAL TABLE entries_fts USING fts5 (
        name, window_title, app_name, text, spoken, shown,
        tokenize = 'unicode61 remove_diacritics 0',
        prefix = '2 3'
    );
    INSERT INTO entries_fts (rowid, name, window_title, app_name, text, spoken, shown)
    SELECT seq, history_fold(name), history_fold(window_title), history_fold(app_name), history_fold(text),
        history_fold(spoken), NULL
    FROM entries;
    CREATE TRIGGER entries_fts_insert AFTER INSERT ON entries BEGIN
        INSERT INTO entries_fts (rowid, name, window_title, app_name, text, spoken, shown)
        VALUES (new.seq, history_fold(new.name), history_fold(new.window_title), history_fold(new.app_name),
                history_fold(new.text), history_fold(new.spoken), history_fold(new.shown));
    END;
    CREATE TRIGGER entries_fts_update
    AFTER UPDATE OF name, window_title, app_name, text, spoken, shown ON entries BEGIN
        UPDATE entries_fts SET name = history_fold(new.name), window_title = history_fold(new.window_title),
            app_name = history_fold(new.app_name), text = history_fold(new.text), spoken = history_fold(new.spoken),
            shown = history_fold(new.shown)
        WHERE rowid = new.seq;
    END;
    -- Whatever deletes an entry deletes its sentences and lines in the same transaction.
    CREATE TRIGGER entries_fts_delete AFTER DELETE ON entries BEGIN
        DELETE FROM entries_fts WHERE rowid = old.seq;
        DELETE FROM segments WHERE entry_id = old.id;
        DELETE FROM screen_texts WHERE entry_id = old.id;
    END;
    "#,
];

/// The version this build writes.
pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

/// A text as it is stored. A damaged one must not fail the statement that folds it: a migration
/// would then never end, and the history never open.
fn text_of(value: rusqlite::types::ValueRef<'_>) -> Option<std::borrow::Cow<'_, str>> {
    value.as_bytes_or_null().ok().flatten().map(String::from_utf8_lossy)
}

/// Sets up a connection the way every connection of the store is set up.
pub(crate) fn prepare(conn: &Connection) -> Result<()> {
    conn.busy_timeout(std::time::Duration::from_secs(5))?;
    conn.create_scalar_function(
        "history_fold",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| Ok(text_of(ctx.get_raw(0)).map(|text| fold(&text))),
    )?;
    conn.create_scalar_function(
        "history_words",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        |ctx| Ok(fold_words(&text_of(ctx.get_raw(0)).unwrap_or_default())),
    )?;
    conn.create_collation("FOLDED", |a, b| fold_for_sorting(a).cmp(&fold_for_sorting(b)))?;
    Ok(())
}

/// Brings the database up to [`SCHEMA_VERSION`] and the search index up to the current folding.
pub(crate) fn migrate(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let found: i64 = tx.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if found > SCHEMA_VERSION {
        return Err(HistoryError::NewerSchema { found, known: SCHEMA_VERSION });
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(found.max(0) as usize) {
        tx.execute_batch(sql).map_err(|error| match HistoryError::from(error) {
            HistoryError::Storage(why) => {
                HistoryError::Storage(format!("the migration to schema {} failed: {why}", index + 1))
            }
            other => other,
        })?;
    }
    if found != SCHEMA_VERSION {
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }

    // An index folded by another version of `fold` is rebuilt, so search never mixes two foldings.
    let folded_with: Option<i64> =
        tx.query_row("SELECT value FROM meta WHERE key = 'fold_version'", [], |row| row.get(0)).optional()?;
    if folded_with != Some(FOLD_VERSION) {
        tx.execute_batch(
            "DELETE FROM entries_fts;
             INSERT INTO entries_fts (rowid, name, window_title, app_name, text, spoken, shown)
             SELECT seq, history_fold(name), history_fold(window_title), history_fold(app_name), history_fold(text),
                history_fold(spoken), history_fold(shown)
             FROM entries;
             UPDATE segments SET folded = history_words(text);
             UPDATE screen_texts SET folded = history_words(text);",
        )?;
        tx.execute("INSERT OR REPLACE INTO meta (key, value) VALUES ('fold_version', ?1)", params![FOLD_VERSION])?;
    }
    tx.commit()?;
    Ok(())
}

/// Fails with [`HistoryError::Damaged`] when the file's pages do not hold together, the search
/// index's included: a damaged index refuses every new entry, and nothing would say so.
pub(crate) fn check(conn: &Connection) -> Result<()> {
    let answer: String = conn.query_row("PRAGMA quick_check(1)", [], |row| row.get(0))?;
    if answer == "ok" {
        Ok(())
    } else {
        Err(HistoryError::Damaged(answer))
    }
}
