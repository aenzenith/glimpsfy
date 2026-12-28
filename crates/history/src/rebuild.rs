//! Opening a history whose database was lost or damaged: the damaged file is moved aside, the rows
//! that can still be read are copied into a new database, and the captures on disk that no row
//! names become entries again, so the start-up check never takes them for leftovers.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::types::{Value, ValueRef};
use rusqlite::{params_from_iter, Connection, OpenFlags};

use crate::paths::TEMP_PREFIX;
use crate::{
    EntryId, EntryKind, HistoryError, HistoryPaths, HistoryStore, NewEntry, PixelSize, Result, Retention, Trash,
};

/// What [`HistoryStore::open_or_rebuild`] had to do to open the history.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rebuilt {
    /// Where the damaged database is now; `None` when it was missing or empty.
    pub damaged: Option<PathBuf>,
    /// Entries read from the damaged database.
    pub rows: usize,
    /// Entries made from files that no row named.
    pub files: usize,
}

/// The characters of an id (`EntryId::new`), which the history's file names start with.
const ID_LENGTH: usize = 29;

/// The tables a damaged database is read from, each with the order its rows are read backwards
/// in, to reach those behind a damaged page.
const TABLES: [(&str, &str); 4] = [
    ("entries", "seq DESC"),
    ("series_frames", "entry_id DESC, idx DESC"),
    ("segments", "entry_id DESC, idx DESC"),
    ("screen_texts", "entry_id DESC, idx DESC"),
];

/// A file of the history's own folders that no row names.
struct Found {
    path: PathBuf,
    /// The id its name starts with; a name of another shape gets a new one.
    id: Option<EntryId>,
    written: SystemTime,
}

impl HistoryStore {
    /// Opens the history as [`HistoryStore::open`] does, and makes it again when it cannot: a
    /// damaged database is moved aside, never deleted. Whenever the database holds no entry, the
    /// captures found on disk are taken back in one transaction, before anyone else sees the
    /// store; a crash meanwhile leaves the database empty, and the next start does it again.
    ///
    /// A pin is lost with its row. A capture older than `keep` allows can only have outlived the
    /// earlier sweeps through a pin or a longer period, so it comes back pinned instead of going
    /// with the first sweep.
    pub fn open_or_rebuild(
        paths: HistoryPaths,
        trash: Arc<dyn Trash>,
        now_ms: i64,
        keep: Retention,
    ) -> Result<(HistoryStore, Option<Rebuilt>)> {
        let (store, damaged) = match HistoryStore::open(paths.clone(), trash.clone()) {
            Ok(store) => (store, None),
            Err(HistoryError::Damaged(_)) => {
                let aside = paths.set_database_aside()?;
                (HistoryStore::open(paths, trash)?, Some(aside))
            }
            Err(error) => return Err(error),
        };
        let rebuilt = store.take_back(damaged, keep.cutoff_ms(now_ms))?;
        Ok((store, rebuilt))
    }

    fn take_back(&self, damaged: Option<PathBuf>, cutoff_ms: Option<i64>) -> Result<Option<Rebuilt>> {
        let mut conn = self.write();
        let entries = |conn: &Connection| conn.query_row("SELECT count(*) FROM entries", [], |r| r.get::<_, i64>(0));
        if damaged.is_none() && entries(&conn)? > 0 {
            return Ok(None);
        }
        let mut rebuilt = Rebuilt { damaged, ..Rebuilt::default() };
        let tx = conn.transaction()?;
        if let Some(old) = &rebuilt.damaged {
            // What cannot be read stays in the file aside; the files below still come back.
            let _ = copy_rows(old, &tx);
            rebuilt.rows = entries(&tx)? as usize;
        }
        rebuilt.files = self.adopt(&tx, cutoff_ms)?;
        tx.commit()?;
        Ok((rebuilt.damaged.is_some() || rebuilt.files > 0).then_some(rebuilt))
    }

    /// Makes an entry of every capture and every edit no row names. Answers how many.
    fn adopt(&self, tx: &Connection, cutoff_ms: Option<i64>) -> Result<usize> {
        let mut named: HashSet<PathBuf> = HashSet::new();
        let mut ids: HashSet<String> = HashSet::new();
        {
            let mut statement = tx.prepare("SELECT id, file, annotations, thumbnail FROM entries")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                ids.insert(row.get(0)?);
                for column in 1..=3 {
                    let stored: Option<String> = row.get(column)?;
                    named.extend(stored.map(|stored| self.paths.resolve(&stored)));
                }
            }
        }
        let mut thumbnails: HashMap<EntryId, PathBuf> = HashMap::new();
        for found in unnamed(&self.paths.thumbnails(), &named) {
            if let Some(id) = found.id {
                thumbnails.insert(id, found.path);
            }
        }
        let captures = unnamed(&self.paths.captures(), &named);
        // A document without its image opens nothing.
        let mut edits = unnamed(&self.paths.edits(), &named);
        edits.retain(|e| e.path.extension().is_some_and(|x| x == "json") && HistoryPaths::edit_base(&e.path).is_file());

        let mut added = 0;
        for capture in &captures {
            let edit = edit_of(capture, &captures, &edits).map(|index| edits.swap_remove(index).path);
            let id = capture.id.clone().filter(|id| ids.insert(id.0.clone()));
            let thumbnail = id.as_ref().and_then(|id| thumbnails.remove(id));
            let created = capture.created_at_ms();
            let id = id.unwrap_or_else(|| EntryId::new(created));
            let kind = match extension(&capture.path).as_str() {
                "mp4" | "mov" | "m4v" | "gif" => EntryKind::Recording,
                _ => EntryKind::Screenshot,
            };
            let new = NewEntry {
                created_at_ms: created,
                annotations: edit,
                size: png_size(&capture.path),
                recognize_text: true,
                ..NewEntry::default()
            };
            let bytes = fs::metadata(&capture.path).map(|m| m.len()).unwrap_or(0);
            self.insert(tx, &id, kind, &new, Some(&(capture.path.clone(), bytes)))?;
            self.settle(tx, &id, created, cutoff_ms, thumbnail)?;
            added += 1;
        }
        // An edit whose finished image is the user's own file, or that no capture claims: it opens
        // in the editor with its drawings. It gets no image here, because the one under the
        // drawings shows what a blur or a crop took away.
        for edit in edits {
            let created = edit.created_at_ms();
            let id = EntryId::new(created);
            let new = NewEntry { created_at_ms: created, annotations: Some(edit.path), ..NewEntry::default() };
            self.insert(tx, &id, EntryKind::Screenshot, &new, None)?;
            self.settle(tx, &id, created, cutoff_ms, None)?;
            added += 1;
        }
        Ok(added)
    }

    /// Gives an adopted entry its thumbnail back, and a pin when the next sweep would take it.
    fn settle(
        &self,
        tx: &Connection,
        id: &EntryId,
        created_at_ms: i64,
        cutoff_ms: Option<i64>,
        thumbnail: Option<PathBuf>,
    ) -> Result<()> {
        let bytes = thumbnail.as_deref().and_then(|path| fs::metadata(path).ok()).map(|m| m.len() as i64);
        tx.execute(
            "UPDATE entries SET thumbnail = ?2, thumbnail_bytes = ?3, pinned = ?4 WHERE id = ?1",
            rusqlite::params![
                id.0,
                thumbnail.map(|path| self.paths.to_stored(&path)),
                bytes,
                cutoff_ms.is_some_and(|cutoff| created_at_ms < cutoff),
            ],
        )?;
        Ok(())
    }
}

impl Found {
    /// When the capture was made: its id begins with it, and any other file says when it was
    /// written.
    fn created_at_ms(&self) -> i64 {
        self.id.as_ref().and_then(|id| i64::from_str_radix(&id.0[..12], 16).ok()).unwrap_or_else(|| {
            self.written.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or_default()
        })
    }
}

/// The finished files of `folder` that no row names, the oldest first. A write cut short is not one.
fn unnamed(folder: &Path, named: &HashSet<PathBuf>) -> Vec<Found> {
    let mut found: Vec<Found> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|item| {
            let (path, meta) = (item.path(), item.metadata().ok()?);
            let name = item.file_name().to_string_lossy().into_owned();
            if !meta.is_file() || meta.len() == 0 || name.starts_with(TEMP_PREFIX) || named.contains(&path) {
                return None;
            }
            let id = name
                .get(..ID_LENGTH)
                .filter(|id| id.as_bytes()[12] == b'-' && EntryId::is_well_formed(id))
                .map(|id| EntryId(id.to_string()));
            Some(Found { path, id, written: meta.modified().unwrap_or(UNIX_EPOCH) })
        })
        .collect();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// Which of `edits` is `capture`'s. No name joins them, but an output writes its image and its
/// document within the same moment, so they belong together when each is the only one the other
/// could mean.
fn edit_of(capture: &Found, captures: &[Found], edits: &[Found]) -> Option<usize> {
    const MOMENT: Duration = Duration::from_secs(5);
    let near = |a: &Found, b: &Found| {
        a.written.duration_since(b.written).or_else(|_| b.written.duration_since(a.written)).is_ok_and(|d| d < MOMENT)
    };
    let mut close = edits.iter().enumerate().filter(|(_, edit)| near(edit, capture));
    let (index, edit) = close.next()?;
    let alone = close.next().is_none() && captures.iter().filter(|other| near(other, edit)).count() == 1;
    alone.then_some(index)
}

fn extension(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// The pixel size in a PNG's header.
fn png_size(path: &Path) -> Option<PixelSize> {
    let mut head = [0u8; 24];
    fs::File::open(path).ok()?.read_exact(&mut head).ok()?;
    let number = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let png = head.starts_with(b"\x89PNG\r\n\x1a\n") && &head[12..16] == b"IHDR";
    png.then(|| PixelSize { width: number(16), height: number(20) })
}

/// Copies the rows that can still be read from the database at `old`.
fn copy_rows(old: &Path, new: &Connection) -> Result<()> {
    let old = Connection::open_with_flags(old, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    crate::schema::prepare(&old)?;
    for (table, backwards) in TABLES {
        let columns: HashSet<String> = new
            .prepare(&format!("SELECT * FROM {table} LIMIT 0"))?
            .column_names()
            .into_iter()
            .map(String::from)
            .collect();
        // Reading stops at the first damaged page, so a table that breaks is read from its other
        // end too. A row both passes meet is taken once.
        if copy_table(&old, new, table, &columns, "").is_err() {
            let _ = copy_table(&old, new, table, &columns, &format!("ORDER BY {backwards}"));
        }
    }
    Ok(())
}

fn copy_table(old: &Connection, new: &Connection, table: &str, columns: &HashSet<String>, order: &str) -> Result<()> {
    let mut statement = old.prepare(&format!("SELECT * FROM {table} {order}"))?;
    let kept: Vec<(usize, String)> = statement
        .column_names()
        .into_iter()
        .enumerate()
        .filter(|(_, name)| columns.contains(*name))
        .map(|(index, name)| (index, name.to_string()))
        .collect();
    let names: Vec<&str> = kept.iter().map(|(_, name)| name.as_str()).collect();
    let mut insert = new.prepare(&format!(
        "INSERT OR IGNORE INTO {table} ({}) VALUES ({})",
        names.join(", "),
        vec!["?"; names.len()].join(", ")
    ))?;
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        let mut values = Vec::with_capacity(kept.len());
        for (index, _) in &kept {
            values.push(match row.get_ref(*index)? {
                // A damaged text must not cost its row.
                ValueRef::Text(text) => Value::Text(String::from_utf8_lossy(text).into_owned()),
                other => Value::try_from(other).unwrap_or(Value::Null),
            });
        }
        // A row whose values break the table's rules is damaged, and the next one may not be.
        let _ = insert.execute(params_from_iter(&values));
    }
    Ok(())
}
