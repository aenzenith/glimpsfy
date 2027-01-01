//! The history deletes user data, so these tests cover what would fail silently and could not be
//! undone: what a sweep and a delete remove, migrations of older databases, the Turkish and CJK
//! search with its index rebuild, the crash invariant, a database that was lost or damaged, an edit
//! revised by later outputs, and text read from an image the entry no longer shows.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use glimpsfy_upload::{DeletionHandle, ProviderId};
use rusqlite::Connection;

use crate::*;

const DAY: i64 = 24 * 60 * 60 * 1000;
const NOW: i64 = 1_794_000_000_000;

/// A Trash that moves files into a folder of its own and remembers what it was given.
struct FakeTrash {
    folder: PathBuf,
    moved: Mutex<Vec<PathBuf>>,
    fail: bool,
}

impl Trash for FakeTrash {
    fn trash(&self, path: &Path) -> io::Result<()> {
        if self.fail {
            return Err(io::Error::other("the Trash refused"));
        }
        let target = self.folder.join(format!(
            "{}-{}",
            self.moved.lock().unwrap().len(),
            path.file_name().unwrap().to_string_lossy()
        ));
        fs::rename(path, target)?;
        self.moved.lock().unwrap().push(path.to_path_buf());
        Ok(())
    }
}

/// How the fake host answers a deletion.
#[derive(Clone, Copy, PartialEq)]
enum Host {
    Deletes,
    Fails,
    /// Deletes on its own web page, as ImgBB does.
    OpensPage,
}

struct Hosts {
    host: Host,
    calls: Mutex<Vec<EntryId>>,
}

impl HostedCopies for Hosts {
    fn delete(&self, entry: &Entry) -> std::result::Result<HostDeletion, String> {
        self.calls.lock().unwrap().push(entry.id.clone());
        match self.host {
            Host::Deletes => Ok(HostDeletion::Deleted),
            Host::Fails => Err("the host answered 503".into()),
            Host::OpensPage => Ok(HostDeletion::PageOpened { url: "https://ibb.co/delete/oK3q".into() }),
        }
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    store: HistoryStore,
    trash: Arc<FakeTrash>,
    /// A folder outside the history, standing for ~/Pictures/Glimpsfy.
    user: PathBuf,
}

fn fixture(trash_fails: bool) -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let trash =
        Arc::new(FakeTrash { folder: dir.path().join("Trash"), moved: Mutex::new(Vec::new()), fail: trash_fails });
    fs::create_dir_all(&trash.folder).unwrap();
    let user = dir.path().join("Pictures");
    fs::create_dir_all(&user).unwrap();
    let store = HistoryStore::open(HistoryPaths::new(dir.path().join("history")), trash.clone()).unwrap();
    Fixture { _dir: dir, store, trash, user }
}

fn screenshot(name: &str, created_at_ms: i64) -> NewEntry {
    NewEntry {
        kind: Some(EntryKind::Screenshot),
        name: name.into(),
        created_at_ms,
        size: Some(PixelSize { width: 40, height: 20 }),
        ..NewEntry::default()
    }
}

fn thumbnail() -> thumbnail::Thumbnail {
    thumbnail::Thumbnail { bytes: b"jpeg".to_vec(), format: thumbnail::ThumbnailFormat::Jpeg, width: 4, height: 2 }
}

fn taken_from() -> TakenFrom {
    TakenFrom {
        app_name: "Safari".into(),
        bundle_id: Some("com.apple.Safari".into()),
        window_title: Some("Ayarlar".into()),
        window_width: 900.0,
        window_height: 640.0,
        rect: TextBox { x: 40.0, y: 60.5, width: 600.0, height: 370.0 },
        whole: false,
    }
}

fn hosted() -> HostedCopy {
    HostedCopy {
        provider: ProviderId::new("0x0"),
        url: "https://0x0.st/oK3q.png".into(),
        deletion: Some(DeletionHandle::Token { token: "secret-token".into(), url: None }),
        uploaded_at_ms: NOW - DAY,
        expires_at_ms: None,
    }
}

/// An entry that owns a copy in the captures folder and a thumbnail, and optionally names a
/// file the user saved.
fn add_owned(f: &Fixture, name: &str, created_at_ms: i64, saved: bool) -> Entry {
    let mut new = screenshot(name, created_at_ms);
    if saved {
        let path = f.user.join(format!("{name}.png"));
        fs::write(&path, b"user's png").unwrap();
        new.saved_path = Some(path);
    }
    let entry = f.store.add(new, OwnFile::Bytes { bytes: b"own png", extension: "png" }).unwrap();
    f.store.set_thumbnail(&entry.id, &thumbnail()).unwrap()
}

fn ids(page: &HistoryPage) -> Vec<String> {
    page.items.iter().map(|i| i.entry.name.clone()).collect()
}

/// Adds a screenshot with an image of its own and stores `text` as the background recognition
/// does: the text thread claims the entry's job and answers it, one line per line of `text`.
fn add_read(f: &Fixture, mut new: NewEntry, text: &str) -> Entry {
    new.recognize_text = true;
    let entry = f.store.add(new, OwnFile::Bytes { bytes: b"png", extension: "png" }).unwrap();
    let job = f.store.next_text_job(NOW).unwrap().unwrap();
    assert_eq!(job.id, entry.id);
    let lines = RecognizedText {
        image_size: PixelSize { width: 800, height: 600 },
        lines: text
            .lines()
            .enumerate()
            .map(|(i, l)| TextLine {
                text: l.into(),
                bounds: TextBox { x: 10.0, y: 30.0 * i as f64, width: 300.0, height: 20.0 },
                words: vec![],
            })
            .collect(),
    };
    f.store.set_text(&job, Some(text.into()), Some(lines)).unwrap().unwrap()
}

/// The sweep removes exactly the unpinned entries older than the period, with their own files,
/// and nothing else: never a pinned entry, never a file outside the history's folder unless the
/// option says so (and then only to the Trash), and nothing at all with "forever" or with the
/// history turned off.
#[test]
fn the_sweep_removes_only_unpinned_entries_older_than_the_period() {
    struct Case {
        keep: Retention,
        trash_saved: bool,
        /// Names of the entries the sweep must remove.
        removed: &'static [&'static str],
    }
    let cases = [
        Case { keep: Retention::Off, trash_saved: true, removed: &[] },
        Case { keep: Retention::Forever, trash_saved: true, removed: &[] },
        Case {
            keep: Retention::Days90,
            trash_saved: false,
            removed: &["100 days", "100 days saved", "100 days damaged"],
        },
        Case {
            keep: Retention::Days30,
            trash_saved: false,
            removed: &["31 days", "100 days", "100 days saved", "100 days damaged"],
        },
        Case {
            keep: Retention::Days7,
            trash_saved: true,
            removed: &["8 days", "31 days", "100 days", "100 days saved", "100 days damaged"],
        },
    ];
    for case in cases {
        let f = fixture(false);
        let mut all = Vec::new();
        for (name, age) in [
            ("today", 0),
            ("7 days exactly", 7 * DAY),
            ("8 days", 8 * DAY),
            ("31 days", 31 * DAY),
            ("100 days", 100 * DAY),
        ] {
            all.push(add_owned(&f, name, NOW - age, false));
        }
        let saved = add_owned(&f, "100 days saved", NOW - 100 * DAY, true);
        all.push(saved.clone());
        let pinned = add_owned(&f, "100 days pinned", NOW - 100 * DAY, true);
        f.store.set_pinned(&pinned.id, true).unwrap();
        all.push(pinned.clone());
        // A damaged row whose "own" file points at a file of the user's.
        let damaged = add_owned(&f, "100 days damaged", NOW - 100 * DAY, false);
        let victim = f.user.join("precious.png");
        fs::write(&victim, b"precious").unwrap();
        Connection::open(f.store.paths().database())
            .unwrap()
            .execute("UPDATE entries SET file = ?1 WHERE id = ?2", [victim.to_string_lossy().as_ref(), &damaged.id.0])
            .unwrap();
        all.push(damaged.clone());

        let report = f.store.sweep(NOW, case.keep, SweepOptions { trash_saved_files: case.trash_saved }).unwrap();

        let label = format!("{:?}", case.keep);
        let mut removed: Vec<String> =
            report.removed().iter().map(|id| all.iter().find(|e| &e.id == id).unwrap().name.clone()).collect();
        removed.sort();
        let mut expected: Vec<String> = case.removed.iter().map(|s| s.to_string()).collect();
        expected.sort();
        assert_eq!(removed, expected, "{label}");
        for entry in &all {
            let gone = case.removed.contains(&entry.name.as_str());
            assert_eq!(f.store.get(&entry.id).is_err(), gone, "{label}: {}", entry.name);
            if entry.id != damaged.id {
                assert_eq!(entry.file.as_ref().unwrap().exists(), !gone, "{label}: own copy of {}", entry.name);
            }
            assert_eq!(entry.thumbnail.as_ref().unwrap().exists(), !gone, "{label}: thumbnail of {}", entry.name);
        }
        // The pinned entry's saved file is never touched, and the user's file behind a damaged
        // row is never unlinked.
        assert!(pinned.saved_path.as_ref().unwrap().exists(), "{label}");
        assert_eq!(fs::read(&victim).unwrap(), b"precious", "{label}");
        // The saved file of a removed entry goes to the Trash only with the option.
        let saved_gone = case.removed.contains(&"100 days saved") && case.trash_saved;
        assert_eq!(saved.saved_path.as_ref().unwrap().exists(), !saved_gone, "{label}");
        assert_eq!(
            *f.trash.moved.lock().unwrap(),
            if saved_gone { vec![saved.saved_path.clone().unwrap()] } else { vec![] },
            "{label}"
        );
    }
}

/// A saved file on a drive that is not connected is not gone: neither a delete that asks for the
/// Trash nor the sweep may drop the entry, the only thing that still knows the file.
#[test]
fn a_file_on_a_drive_that_is_not_connected_keeps_its_entry() {
    let f = fixture(false);
    let mut new = screenshot("away", NOW - 100 * DAY);
    new.saved_path = Some("/Volumes/Glimpsfy test drive that is not connected/away.png".into());
    let away = f.store.add(new, OwnFile::Bytes { bytes: b"own png", extension: "png" }).unwrap();
    let mut new = screenshot("deleted by hand", NOW - 100 * DAY);
    new.saved_path = Some(f.user.join("gone.png"));
    let gone = f.store.add(new, OwnFile::Bytes { bytes: b"own png", extension: "png" }).unwrap();

    let options = SweepOptions { trash_saved_files: true };
    let report = f.store.sweep(NOW, Retention::Days30, options).unwrap();
    assert_eq!(report.removed(), vec![gone.id]);
    assert_eq!(report.kept(), vec![away.id.clone()]);

    let ask = |trash_saved_file| DeleteOptions { trash_saved_file, delete_hosted_copy: false };
    let hosts = Hosts { host: Host::Deletes, calls: Mutex::new(Vec::new()) };
    let ids = [away.id.clone()];
    assert!(f.store.delete(&ids, &ask(true), &hosts).unwrap().removed().is_empty());
    assert!(f.store.get(&away.id).is_ok());
    // Without the Trash the user asked for the entry alone.
    assert_eq!(f.store.delete(&ids, &ask(false), &hosts).unwrap().removed(), vec![away.id]);

    // A series always takes its folder along, so a drive that never returns must not hold it.
    let mut new = screenshot("series away", NOW);
    new.kind = Some(EntryKind::Series);
    new.saved_path = Some("/Volumes/Glimpsfy test drive that is not connected/series".into());
    new.series_interval_ms = Some(5000);
    let series = f.store.add(new, OwnFile::None).unwrap();
    let report = f.store.delete(std::slice::from_ref(&series.id), &ask(false), &hosts).unwrap();
    assert_eq!(report.removed(), vec![series.id]);
    assert!(matches!(report.outcomes[0].saved_file, StepOutcome::Away { .. }));
}

/// A delete removes the row and the history's own files; the saved file goes to the Trash only
/// when asked and is never unlinked; a hosted copy whose deletion fails, or waits for the user on
/// the host's own page, keeps the entry with its link, and the report says per entry what was and
/// was not removed.
#[test]
fn a_delete_removes_what_it_was_asked_to_and_keeps_the_link_when_the_host_fails() {
    struct Case {
        trash_saved_file: bool,
        delete_hosted_copy: bool,
        host: Host,
        trash_fails: bool,
        removed: bool,
        saved: StepOutcome,
        hosted: StepOutcome,
    }
    let failed = |reason: &str| StepOutcome::Failed { reason: reason.into() };
    let cases = [
        Case {
            trash_saved_file: false,
            delete_hosted_copy: false,
            host: Host::Deletes,
            trash_fails: false,
            removed: true,
            saved: StepOutcome::Untouched,
            hosted: StepOutcome::Untouched,
        },
        Case {
            trash_saved_file: true,
            delete_hosted_copy: false,
            host: Host::Deletes,
            trash_fails: false,
            removed: true,
            saved: StepOutcome::Removed,
            hosted: StepOutcome::Untouched,
        },
        Case {
            trash_saved_file: true,
            delete_hosted_copy: true,
            host: Host::Deletes,
            trash_fails: false,
            removed: true,
            saved: StepOutcome::Removed,
            hosted: StepOutcome::Removed,
        },
        Case {
            trash_saved_file: true,
            delete_hosted_copy: true,
            host: Host::Fails,
            trash_fails: false,
            removed: false,
            saved: StepOutcome::Skipped,
            hosted: failed("the host answered 503"),
        },
        Case {
            trash_saved_file: false,
            delete_hosted_copy: true,
            host: Host::Fails,
            trash_fails: false,
            removed: false,
            saved: StepOutcome::Untouched,
            hosted: failed("the host answered 503"),
        },
        Case {
            trash_saved_file: true,
            delete_hosted_copy: false,
            host: Host::Deletes,
            trash_fails: true,
            removed: false,
            saved: failed("the Trash refused"),
            hosted: StepOutcome::Untouched,
        },
        Case {
            trash_saved_file: true,
            delete_hosted_copy: true,
            host: Host::OpensPage,
            trash_fails: false,
            removed: false,
            saved: StepOutcome::Skipped,
            hosted: StepOutcome::PageOpened { url: "https://ibb.co/delete/oK3q".into() },
        },
    ];
    for (n, case) in cases.into_iter().enumerate() {
        let f = fixture(case.trash_fails);
        let entry = add_owned(&f, "Northwind", NOW, true);
        let entry = f.store.set_hosted(&entry.id, Some(hosted())).unwrap();
        let bystander = add_owned(&f, "Bystander", NOW, true);
        let hosts = Hosts { host: case.host, calls: Mutex::new(Vec::new()) };
        let options =
            DeleteOptions { trash_saved_file: case.trash_saved_file, delete_hosted_copy: case.delete_hosted_copy };

        // The id twice and an unknown id: both are harmless.
        let report =
            f.store.delete(&[entry.id.clone(), entry.id.clone(), EntryId("ffff".into())], &options, &hosts).unwrap();

        assert_eq!(report.outcomes.len(), 1, "case {n}");
        let outcome = &report.outcomes[0];
        assert_eq!(outcome.removed, case.removed, "case {n}");
        assert_eq!(outcome.saved_file, case.saved, "case {n}");
        assert_eq!(outcome.hosted_copy, case.hosted, "case {n}");
        let (own, thumb, saved) =
            (entry.file.as_ref().unwrap(), entry.thumbnail.as_ref().unwrap(), entry.saved_path.as_ref().unwrap());
        if case.removed {
            assert_eq!(outcome.own_files, StepOutcome::Removed, "case {n}");
            assert!(matches!(f.store.get(&entry.id), Err(HistoryError::NotFound(_))), "case {n}");
            assert!(!own.exists() && !thumb.exists(), "case {n}");
            assert_eq!(report.freed_bytes, b"own png".len() as u64 + b"jpeg".len() as u64, "case {n}");
        } else {
            let still = f.store.get(&entry.id).unwrap();
            assert!(own.exists() && thumb.exists(), "case {n}");
            if case.host != Host::Deletes {
                // The link and what deleting it needs are still there for a retry, or for the user
                // to confirm the deletion they finished on the host's page.
                assert_eq!(still.hosted, Some(hosted()), "case {n}");
            }
        }
        // The user's file is in the Trash only when that was asked and worked, and never deleted.
        let trashed = case.saved == StepOutcome::Removed;
        assert_eq!(saved.exists(), !trashed, "case {n}");
        assert_eq!(f.trash.moved.lock().unwrap().len(), trashed as usize, "case {n}");
        assert_eq!(
            *hosts.calls.lock().unwrap(),
            if case.delete_hosted_copy { vec![entry.id.clone()] } else { vec![] },
            "case {n}"
        );
        // Nothing else was touched.
        assert!(f.store.get(&bystander.id).is_ok() && bystander.saved_path.as_ref().unwrap().exists(), "case {n}");
    }

    // Clearing keeps pinned entries, the files the user saved and the hosted copies.
    let f = fixture(false);
    let a = add_owned(&f, "a", NOW, true);
    let b = add_owned(&f, "b", NOW, true);
    f.store.set_pinned(&b.id, true).unwrap();
    let running = add_owned(&f, "running", NOW, true);
    let report = f.store.clear(std::slice::from_ref(&running.id)).unwrap();
    assert_eq!(report.removed(), vec![a.id.clone()]);
    assert_eq!(report.kept(), vec![running.id.clone()]);
    assert!(f.store.get(&running.id).is_ok() && running.file.as_ref().unwrap().exists());
    assert!(a.saved_path.as_ref().unwrap().exists() && f.trash.moved.lock().unwrap().is_empty());
    assert!(f.store.get(&b.id).is_ok() && b.file.as_ref().unwrap().exists());
}

/// A series lives in a folder of the user's: deleting it leaves no frame rows and moves the whole
/// folder to the Trash, never unlinking a frame, and no frame name can lead out of the folder.
#[test]
fn a_deleted_series_goes_to_the_trash_as_one_folder() {
    let f = fixture(false);
    let folder = f.user.join("Aralıklı 2026-11-22 14.32");
    fs::create_dir_all(&folder).unwrap();
    let mut new = screenshot("Aralıklı 2026-11-22 14.32", NOW);
    new.kind = Some(EntryKind::Series);
    new.saved_path = Some(folder.clone());
    new.series_interval_ms = Some(5000);
    let series = f.store.add(new, OwnFile::None).unwrap();
    for (index, file) in [Some("001 14.32.00.png"), None, Some("003 14.32.10.png")].into_iter().enumerate() {
        if let Some(file) = file {
            fs::write(folder.join(file), b"png").unwrap();
        }
        let frame =
            SeriesFrame { index: index as u32, taken_at_ms: NOW + index as i64 * 5000, file: file.map(String::from) };
        f.store.add_series_frame(&series.id, &frame, file.map(|_| 3), None).unwrap();
    }
    assert!(f.store.media(&series.id, Media::Frame(0)).unwrap().is_some());
    assert_eq!(f.store.media(&series.id, Media::Frame(1)).unwrap(), None, "a skipped frame has no file");

    // A frame name that leads out of the folder is refused, and so is a link that does.
    let outside = f.user.join("secret.png");
    fs::write(&outside, b"user's").unwrap();
    let escape = SeriesFrame { index: 3, taken_at_ms: NOW + 15_000, file: Some("../secret.png".into()) };
    assert!(f.store.add_series_frame(&series.id, &escape, None, None).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, folder.join("004 link.png")).unwrap();
        let link = SeriesFrame { index: 3, taken_at_ms: NOW + 15_000, file: Some("004 link.png".into()) };
        f.store.add_series_frame(&series.id, &link, None, None).unwrap();
        assert_eq!(f.store.media(&series.id, Media::Frame(3)).unwrap(), None);
    }

    // Deleting asks for nothing but still moves the folder, whole, to the Trash.
    let report = f.store.delete(std::slice::from_ref(&series.id), &DeleteOptions::default(), &NoHostedCopies).unwrap();
    assert_eq!(report.removed(), vec![series.id.clone()]);
    assert_eq!(*f.trash.moved.lock().unwrap(), vec![folder.clone()]);
    assert!(!folder.exists() && outside.exists());
    let trashed = f.trash.folder.join("0-Aralıklı 2026-11-22 14.32");
    assert!(trashed.join("001 14.32.00.png").is_file() && trashed.join("003 14.32.10.png").is_file());
    assert!(f.store.series_frames(&series.id).unwrap().is_empty(), "no frame row outlives its series");
    let missing = SeriesFrame { index: 9, taken_at_ms: NOW + 60_000, file: None };
    assert!(matches!(f.store.add_series_frame(&series.id, &missing, None, None), Err(HistoryError::NotFound(_))));
}

/// Every frozen database of an older (or the current) schema opens, migrates and keeps every row
/// with its fields, and its text stays searchable.
#[test]
fn every_older_schema_migrates_without_losing_rows() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures");
    let mut fixtures: Vec<PathBuf> = fs::read_dir(&folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().starts_with("schema-v"))
        .collect();
    fixtures.sort();
    assert!(!fixtures.is_empty(), "there is a fixture for every schema version");
    assert!(
        fixtures.iter().any(|p| p.ends_with(format!("schema-v{SCHEMA_VERSION}.sqlite3"))),
        "the current schema has its fixture"
    );

    type Row = (i64, String, String, String, i64, bool, Option<String>, Option<String>);
    for fixture in fixtures {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("history");
        fs::create_dir_all(&root).unwrap();
        fs::copy(&fixture, root.join("history.sqlite3")).unwrap();
        let before: Vec<Row> = {
            let conn = Connection::open(root.join("history.sqlite3")).unwrap();
            let mut statement = conn
                .prepare("SELECT seq, id, kind, name, created_at_ms, pinned, text, hosted_url FROM entries ORDER BY id")
                .unwrap();
            let rows = statement
                .query_map([], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
                })
                .unwrap();
            rows.collect::<rusqlite::Result<_>>().unwrap()
        };
        let frames_before: Vec<(String, u32, Option<String>)> = {
            let conn = Connection::open(root.join("history.sqlite3")).unwrap();
            let frames = match conn.prepare("SELECT entry_id, idx, file FROM series_frames ORDER BY entry_id, idx") {
                Ok(mut statement) => statement
                    .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .unwrap()
                    .collect::<rusqlite::Result<_>>()
                    .unwrap(),
                // A schema older than the series has no frames.
                Err(_) => Vec::new(),
            };
            frames
        };
        assert!(before.len() >= 5, "{} holds a row of every kind", fixture.display());

        let store = HistoryStore::open(HistoryPaths::new(&root), Arc::new(SystemTrash)).unwrap();
        let version: i64 = Connection::open(root.join("history.sqlite3"))
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        let page = store.list(&HistoryQuery { limit: 1000, ..HistoryQuery::default() }).unwrap();
        assert_eq!(page.total as usize, before.len(), "{}", fixture.display());
        let conn = Connection::open(root.join("history.sqlite3")).unwrap();
        for (seq, id, kind, name, created, pinned, text, url) in &before {
            let entry = store.get(&EntryId(id.clone())).unwrap();
            assert_eq!(
                (entry.kind.as_str(), &entry.name, entry.created_at_ms, entry.pinned),
                (kind.as_str(), name, *created, *pinned)
            );
            assert_eq!(&entry.text, text);
            assert_eq!(entry.hosted.map(|h| h.url), *url);
            // The search index is keyed by `seq`, so a rebuilt table keeps every row's own.
            let after: i64 = conn.query_row("SELECT seq FROM entries WHERE id = ?1", [id], |r| r.get(0)).unwrap();
            assert_eq!(after, *seq, "{}", fixture.display());
        }
        for (id, index, file) in &frames_before {
            let frames = store.series_frames(&EntryId(id.clone())).unwrap();
            assert_eq!(frames.iter().find(|f| f.index == *index).map(|f| &f.file), Some(file));
        }
        if !frames_before.is_empty() {
            let series =
                store.list(&HistoryQuery { kinds: vec![EntryKind::Series], ..HistoryQuery::default() }).unwrap();
            let info = series.items[0].entry.series.unwrap();
            assert_eq!((info.count, info.skipped), (3, 1), "{}", fixture.display());
        }
        // The fixture's recognised text is still found, through the rebuilt index if need be.
        assert!(store.search("ışık", &HistoryQuery::default()).unwrap().total >= 1, "{}", fixture.display());
        // So is what was said, from the first schema that knew it.
        if fixture.file_name().unwrap().to_string_lossy().as_ref() >= "schema-v4" {
            let found = store.search("iade", &HistoryQuery::default()).unwrap();
            let moments = &found.items[0].text_match.as_ref().unwrap().moments;
            assert!(moments.len() >= 2, "{}", fixture.display());
        }
    }
}

/// A retake is an entry of its own: adding it leaves the older entry, its image and the user's
/// saved file exactly as they were, and both the place it was taken from and the link are read
/// back after a restart.
#[test]
fn a_retake_leaves_the_older_version_alone() {
    let f = fixture(false);
    let old = add_owned(&f, "API keys", NOW - DAY, true);
    let (own, saved) = (old.file.clone().unwrap(), old.saved_path.clone().unwrap());
    let before = (fs::read(&own).unwrap(), fs::read(&saved).unwrap());

    let mut new = screenshot("API keys", NOW);
    new.taken_from = Some(taken_from());
    new.previous = Some(old.id.clone());
    let new = f.store.add(new, OwnFile::Bytes { bytes: b"newer png", extension: "png" }).unwrap();

    let reopened = HistoryStore::open(f.store.paths().clone(), f.trash.clone()).unwrap();
    let kept = reopened.get(&new.id).unwrap();
    assert_eq!((kept.taken_from, kept.previous), (Some(taken_from()), Some(old.id.clone())));
    assert_eq!(reopened.get(&old.id).unwrap(), old);
    assert_eq!((fs::read(&own).unwrap(), fs::read(&saved).unwrap()), before);
}

/// What is said in a recording.
fn said() -> Vec<Segment> {
    [
        (1_000, "Bir konuya daha karar verelim."),
        (4_000, "İADE kuralını on dört güne çıkarıyoruz."),
        (9_000, "Işık açık kalsın, iade metnini de ekleyelim."),
    ]
    .into_iter()
    .map(|(start_ms, text)| Segment { start_ms, end_ms: start_ms + 2_500, text: text.into() })
    .collect()
}

/// What stood on a recording's screen.
fn shown() -> Vec<Segment> {
    [(6_000, "İade politikası, sürüm 3"), (7_000, "Siparişler")]
        .into_iter()
        .map(|(start_ms, text)| Segment { start_ms, end_ms: start_ms + 3_000, text: text.into() })
        .collect()
}

/// What was said and shown in a recording leaves the search with the recording, with its text and with its
/// file, and no sentence of it stays in the database.
#[test]
fn speech_is_found_by_its_moments_and_leaves_nothing_behind() {
    let f = fixture(false);
    let add = |name: &str| {
        let mut new = screenshot(name, NOW);
        new.kind = Some(EntryKind::Recording);
        new.saved_path = Some(format!("/nowhere/{name}.mp4").into());
        let entry = f.store.add(new, OwnFile::None).unwrap();
        f.store.set_speech(&entry.id, Some(&said())).unwrap()
    };
    let find = |text: &str| f.store.search(text, &HistoryQuery::default()).unwrap();
    let rows = || -> i64 {
        let conn = Connection::open(f.store.paths().database()).unwrap();
        conn.query_row("SELECT (SELECT count(*) FROM segments) + (SELECT count(*) FROM screen_texts)", [], |r| r.get(0))
            .unwrap()
    };
    let deleted = add("Silinen");
    assert_eq!(deleted.speech_count, Some(3));
    // The words of a search may be said in different sentences.
    let page = find("iade isik karar");
    let found = page.items[0].text_match.as_ref().unwrap();
    assert_eq!(
        found.moments.iter().map(|m| (m.start_ms, m.words)).collect::<Vec<_>>(),
        [(1_000, 1), (4_000, 1), (9_000, 2)]
    );
    assert_eq!(found.snippet, said()[2].text);
    assert_eq!(find("iade fatura").total, 0);

    // What is shown is found next to what is said, and each scope finds its own only.
    let only = |scope| f.store.search("iade", &HistoryQuery { scope, ..HistoryQuery::default() }).unwrap();
    assert_eq!((only(SearchScope::Speech).total, only(SearchScope::Screen).total), (1, 0));
    f.store.set_screen_text(&deleted.id, Some(&shown())).unwrap();
    let both = find("iade").items[0].text_match.clone().unwrap();
    assert_eq!(
        both.moments.iter().map(|m| (m.start_ms, m.kind)).collect::<Vec<_>>(),
        [(4_000, MomentKind::Speech), (6_000, MomentKind::Screen), (9_000, MomentKind::Speech)]
    );
    assert_eq!(both.moment_count, 3);
    let screen = only(SearchScope::Screen).items[0].text_match.clone().unwrap();
    assert_eq!((screen.moments.len(), screen.snippet), (1, shown()[0].text.clone()));
    assert_eq!(find("siparis").total, 1);

    f.store
        .delete(&[deleted.id], &DeleteOptions::default(), &Hosts { host: Host::Deletes, calls: Mutex::new(Vec::new()) })
        .unwrap();
    assert_eq!((rows(), find("iade").total), (0, 0));

    let forgotten = add("Unutulan");
    f.store.set_speech(&forgotten.id, None).unwrap();
    let replaced = add("Kırpılan");
    f.store.set_screen_text(&replaced.id, Some(&shown())).unwrap();
    let size = PixelSize { width: 10, height: 10 };
    let replaced = f.store.set_recording_file(&replaced.id, Path::new("/nowhere/new.mp4"), 900, size, 5).unwrap();
    assert_eq!((rows(), find("iade").total, replaced.speech_count, replaced.screen_count), (0, 0, None, None));
    assert_eq!((f.store.unread_speech().unwrap().len(), f.store.unread_screens().unwrap().len()), (2, 2));

    // Deleting the search index keeps the recordings and leaves none of their text.
    let kept = add("Dizini silinen");
    f.store.set_screen_text(&kept.id, Some(&shown())).unwrap();
    assert!(!f.store.older_texts_taken().unwrap());
    f.store.forget_moments().unwrap();
    assert_eq!((rows(), find("iade").total, find("siparis").total), (0, 0, 0));
    assert!(f.store.older_texts_taken().unwrap());
    assert_eq!(f.store.get(&kept.id).unwrap().speech_count, None);

    let old = add("Eski");
    f.store.set_screen_text(&old.id, Some(&shown())).unwrap();
    let cleared = f.store.clear(&[]).unwrap();
    assert!(!cleared.removed().is_empty());
    assert_eq!((rows(), find("iade").total), (0, 0));
}

/// Recognised text may hold a password, so a deletion leaves none of it in the database's files,
/// where any program could read it although the search no longer finds it.
#[test]
fn deleted_text_is_gone_from_the_files_too() {
    const SECRET: &str = "Zqxhunterparola";
    let f = fixture(false);
    let holds = || {
        ["history.sqlite3", "history.sqlite3-wal"].iter().any(|name| {
            let bytes = fs::read(f.store.paths().database().with_file_name(name)).unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes).to_lowercase();
            text.contains(&SECRET.to_lowercase())
        })
    };
    let add = |created_at_ms: i64| {
        let mut new = screenshot("Kayıt", created_at_ms);
        new.kind = Some(EntryKind::Recording);
        new.saved_path = Some("/nowhere/kayit.mp4".into());
        let entry = f.store.add(new, OwnFile::None).unwrap();
        let lines: Vec<Segment> = (0..200)
            .map(|i| Segment { start_ms: i * 100, end_ms: i * 100 + 90, text: format!("satır {i} {SECRET}{i}") })
            .collect();
        f.store.set_speech(&entry.id, Some(&lines)).unwrap();
        f.store.set_screen_text(&entry.id, Some(&lines)).unwrap()
    };
    let deleted = add(NOW);
    assert!(holds());
    f.store
        .delete(&[deleted.id], &DeleteOptions::default(), &Hosts { host: Host::Deletes, calls: Mutex::new(Vec::new()) })
        .unwrap();
    assert!(!holds(), "a deleted recording");
    add(NOW);
    f.store.forget_moments().unwrap();
    assert!(!holds(), "a deleted search index");
    add(NOW - 40 * DAY);
    f.store.sweep(NOW, Retention::Days30, SweepOptions::default()).unwrap();
    assert!(!holds(), "a sweep");
}

/// What an older version deleted leaves the file at the next start, and no entry goes with it.
#[test]
fn text_an_older_version_deleted_is_wiped_once_and_no_entry_is_lost() {
    const SECRET: &str = "Zqxhunterparola";
    let f = fixture(false);
    let database = f.store.paths().database();
    let holds = || {
        ["history.sqlite3", "history.sqlite3-wal"].iter().any(|name| {
            let bytes = fs::read(database.with_file_name(name)).unwrap_or_default();
            String::from_utf8_lossy(&bytes).to_lowercase().contains(&SECRET.to_lowercase())
        })
    };
    let add = |name: &str, word: &str, at: i64| {
        let mut new = screenshot(name, at);
        new.kind = Some(EntryKind::Recording);
        new.saved_path = Some("/nowhere/kayit.mp4".into());
        let entry = f.store.add(new, OwnFile::None).unwrap();
        let lines: Vec<Segment> = (0..200)
            .map(|i| Segment { start_ms: i * 100, end_ms: i * 100 + 90, text: format!("satır {i} {word}{i}") })
            .collect();
        f.store.set_speech(&entry.id, Some(&lines)).unwrap()
    };
    let kept = [add("Bir", "elma", NOW), add("Üç", "armut", NOW + 2)];
    let gone = add("İki", SECRET, NOW + 1);
    // As versions before 0.10 deleted: without secure_delete, and the index left as it was.
    {
        let old = rusqlite::Connection::open(&database).unwrap();
        crate::schema::prepare(&old).unwrap();
        old.execute_batch("PRAGMA foreign_keys = ON; PRAGMA secure_delete = OFF;").unwrap();
        old.execute("DELETE FROM segments WHERE entry_id = ?1", [gone.id.as_str()]).unwrap();
        old.execute("DELETE FROM entries WHERE id = ?1", [gone.id.as_str()]).unwrap();
    }
    assert!(holds(), "the older version left the text behind");
    assert!(f.store.wipe_old_deletions().unwrap());
    assert!(!holds());
    for entry in &kept {
        assert_eq!(&f.store.get(&entry.id).unwrap(), entry);
        assert_eq!(f.store.speech(&entry.id).unwrap().len(), 200);
    }
    assert!(!f.store.wipe_old_deletions().unwrap(), "it runs once");
}

/// Writes the fixture of the current schema. Run once when a schema version is added:
/// `cargo test -p glimpsfy-history -- --ignored write_schema_fixture`.
#[test]
#[ignore]
fn write_schema_fixture() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("history");
    let store = HistoryStore::open(HistoryPaths::new(&root), Arc::new(SystemTrash)).unwrap();
    let lines = RecognizedText {
        image_size: PixelSize { width: 1200, height: 740 },
        lines: vec![
            TextLine {
                text: "IŞIK AYARLARI".into(),
                bounds: TextBox { x: 40.0, y: 30.0, width: 240.0, height: 24.0 },
                words: vec![],
            },
            TextLine {
                text: "İstanbul ofisi, kırmızı düğme".into(),
                bounds: TextBox { x: 40.0, y: 70.0, width: 400.0, height: 24.0 },
                words: vec![],
            },
        ],
    };
    let mut shot = screenshot("Ayarlar — Safari", NOW - 3 * DAY);
    shot.source = EntrySource {
        app_name: Some("Safari".into()),
        bundle_id: Some("com.apple.Safari".into()),
        window_title: Some("Ayarlar".into()),
    };
    shot.text = Some("IŞIK AYARLARI\nİstanbul ofisi, kırmızı düğme".into());
    shot.text_lines = Some(lines);
    shot.scale = Some(2.0);
    shot.taken_from = Some(taken_from());
    shot.display = Some(EntryDisplay { id: 1, name: Some("Built-in Retina Display".into()) });
    let shot = store.add(shot, OwnFile::Bytes { bytes: b"png", extension: "png" }).unwrap();
    store.set_hosted(&shot.id, Some(hosted())).unwrap();

    let mut saved = screenshot("Saved — Preview", NOW - 40 * DAY);
    saved.saved_path = Some("/Users/someone/Pictures/Glimpsfy/Glimpsfy 2026-11-16 at 14.32.08.png".into());
    saved.recognize_text = true;
    let saved = store.add(saved, OwnFile::None).unwrap();
    store.set_pinned(&saved.id, true).unwrap();

    let mut recording = screenshot("Checkout flow — staging", NOW - DAY);
    recording.kind = Some(EntryKind::Recording);
    recording.duration_ms = Some(42_000);
    recording.saved_path = Some("/Users/someone/Movies/Glimpsfy/checkout.mp4".into());
    let recording = store.add(recording, OwnFile::None).unwrap();
    store.set_speech(&recording.id, Some(&said())).unwrap();
    store.set_screen_text(&recording.id, Some(&shown())).unwrap();

    let mut text = screenshot("Text from INV-2026-0412.pdf", NOW - 2 * DAY);
    text.kind = Some(EntryKind::TextCopy);
    text.size = None;
    text.text = Some("INVOICE INV-2026-0412\nTotal due €96.00".into());
    store.add(text, OwnFile::None).unwrap();

    store.add(screenshot("Plain", NOW), OwnFile::None).unwrap();

    let mut series = screenshot("Aralıklı 2026-11-22 14.32", NOW - 4 * DAY);
    series.kind = Some(EntryKind::Series);
    series.saved_path = Some("/Users/someone/Desktop/Glimpsfy/Aralıklı 2026-11-22 14.32".into());
    series.series_interval_ms = Some(5000);
    series.source.app_name = Some("Grafana".into());
    let series = store.add(series, OwnFile::None).unwrap();
    for (index, file) in [Some("001 14.32.00.png"), None, Some("003 14.32.10.png")].into_iter().enumerate() {
        let frame = SeriesFrame {
            index: index as u32,
            taken_at_ms: NOW - 4 * DAY + index as i64 * 5000,
            file: file.map(String::from),
        };
        store
            .add_series_frame(&series.id, &frame, file.map(|_| 1200), Some(PixelSize { width: 40, height: 20 }))
            .unwrap();
    }
    drop(store);

    let conn = Connection::open(root.join("history.sqlite3")).unwrap();
    let _: i64 = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| r.get(0)).unwrap();
    let _: String = conn.query_row("PRAGMA journal_mode = DELETE", [], |r| r.get(0)).unwrap();
    drop(conn);
    let target =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures").join(format!("schema-v{SCHEMA_VERSION}.sqlite3"));
    fs::create_dir_all(target.parent().unwrap()).unwrap();
    assert!(!target.exists(), "a fixture is frozen once and never written again");
    fs::copy(root.join("history.sqlite3"), target).unwrap();
}

/// Search finds Turkish text whatever its case and whichever i it uses, in names and in the
/// recognised text, and never finds the text of an entry that was deleted, cleared or swept.
#[test]
fn search_finds_turkish_text_by_any_i_and_forgets_deleted_entries() {
    let f = fixture(false);
    let add = |name: &str, text: &str, age: i64| add_read(&f, screenshot(name, NOW - age), text);
    let lights = add("Ekran ayarları", "IŞIK AYARLARI\nParlaklık", 0);
    let keyboard = add("Klavye", "Arka ışıklı klavye", DAY);
    let office = add("İSTANBUL OFİSİ", "Adres", 2 * DAY);
    let invoice = add("Mail", "INVOICE INV-2026-0412", 3 * DAY);
    let red = add("Renkler", "Kırmızı düğme", 10 * DAY);

    let cases: &[(&str, &[&str])] = &[
        ("ışık", &["Ekran ayarları", "Klavye"]),
        ("IŞIK", &["Ekran ayarları", "Klavye"]),
        ("Işık", &["Ekran ayarları", "Klavye"]),
        ("isik", &["Ekran ayarları", "Klavye"]),
        ("İŞİK", &["Ekran ayarları", "Klavye"]),
        ("istanbul", &["İSTANBUL OFİSİ"]),
        ("İstanbul", &["İSTANBUL OFİSİ"]),
        ("ISTANBUL", &["İSTANBUL OFİSİ"]),
        ("ıstanbul ofis", &["İSTANBUL OFİSİ"]),
        ("invoice", &["Mail"]),
        ("İNVOİCE", &["Mail"]),
        ("ınvoıce", &["Mail"]),
        ("inv-2026", &["Mail"]),
        ("KIRMIZI", &["Renkler"]),
        ("kirmizi dug", &["Renkler"]),
        ("parlaklik", &["Ekran ayarları"]),
        ("\"; DROP TABLE entries; --", &[]),
    ];
    for (query, expected) in cases {
        let page = f.store.search(query, &HistoryQuery::default()).unwrap();
        let mut found = ids(&page);
        found.sort();
        let mut expected: Vec<String> = expected.iter().map(|s| s.to_string()).collect();
        expected.sort();
        assert_eq!(found, expected, "query {query:?}");
        for item in &page.items {
            let found = item.text_match.as_ref().unwrap();
            assert!(!found.highlights.is_empty(), "query {query:?} marks its match");
        }
    }
    // The marks fall on the original letters.
    let page = f.store.search("isik", &HistoryQuery::default()).unwrap();
    let lights_match = page.items.iter().find(|i| i.entry.id == lights.id).unwrap().text_match.clone().unwrap();
    let marked: String = {
        let units: Vec<u16> = lights_match.snippet.encode_utf16().collect();
        let h = lights_match.highlights[0];
        String::from_utf16_lossy(&units[h.start as usize..h.end as usize])
    };
    assert_eq!(marked, "IŞIK");
    assert_eq!(lights_match.boxes.len(), 1);

    // Deleted, cleared and swept entries leave the index.
    let none = Hosts { host: Host::Deletes, calls: Mutex::new(Vec::new()) };
    f.store.delete(std::slice::from_ref(&office.id), &DeleteOptions::default(), &none).unwrap();
    assert_eq!(f.store.search("istanbul", &HistoryQuery::default()).unwrap().total, 0);
    f.store.sweep(NOW, Retention::Days7, SweepOptions::default()).unwrap();
    f.store.set_pinned(&keyboard.id, true).unwrap();
    f.store.clear(&[]).unwrap();
    assert_eq!(ids(&f.store.search("ışık", &HistoryQuery::default()).unwrap()), vec!["Klavye".to_string()]);
    for gone in [&invoice, &red, &lights] {
        assert!(f.store.get(&gone.id).is_err());
    }
    let raw: i64 = Connection::open(f.store.paths().database())
        .unwrap()
        .query_row("SELECT count(*) FROM entries_fts", [], |r| r.get(0))
        .unwrap();
    assert_eq!(raw, 1, "the index holds nothing of deleted entries");
}

/// Chinese and Japanese leave no space between words, and Korean glues particles to its words, so
/// a word is found inside a run, in the recognised text and in names, and marked on its own
/// characters; Latin words keep matching from their start only. An index the first folding made
/// (each run one token, which found nothing inside it) is rebuilt at the next start.
#[test]
fn search_finds_cjk_words_inside_a_run_and_rebuilds_an_older_index() {
    let f = fixture(false);
    let minutes = add_read(&f, screenshot("議事録", NOW), "明日の会議資料を送ります");
    add_read(&f, screenshot("预算", NOW - DAY), "我们明天开会讨论预算");
    add_read(&f, screenshot("메모", NOW - 2 * DAY), "회의실예약을확인하세요");
    add_read(&f, screenshot("Mail", NOW - 3 * DAY), "Q3会議 notes");

    let cases: &[(&str, &[&str])] = &[
        ("会議", &["議事録", "Mail"]),
        ("資料", &["議事録"]),
        ("会議資料", &["議事録"]),
        ("資会", &[]),
        ("事録", &["議事録"]),
        ("开会", &["预算"]),
        ("讨论预算", &["预算"]),
        ("예약", &["메모"]),
        ("q3", &["Mail"]),
        ("q3会議", &["Mail"]),
        ("otes", &[]),
    ];
    for (query, expected) in cases {
        let page = f.store.search(query, &HistoryQuery::default()).unwrap();
        let mut found = ids(&page);
        found.sort();
        let mut expected: Vec<String> = expected.iter().map(|s| s.to_string()).collect();
        expected.sort();
        assert_eq!(found, expected, "query {query:?}");
    }
    let marked = |query: &str, id: &EntryId| -> Vec<String> {
        let page = f.store.search(query, &HistoryQuery::default()).unwrap();
        let found = page.items.iter().find(|i| &i.entry.id == id).unwrap().text_match.clone().unwrap();
        let units: Vec<u16> = found.snippet.encode_utf16().collect();
        found.highlights.iter().map(|h| String::from_utf16_lossy(&units[h.start as usize..h.end as usize])).collect()
    };
    assert_eq!(marked("会議", &minutes.id), vec!["会議".to_string()]);

    let conn = Connection::open(f.store.paths().database()).unwrap();
    conn.execute(
        "UPDATE entries_fts SET text = ?1 WHERE rowid = (SELECT seq FROM entries WHERE id = ?2)",
        ["明日の会議資料を送ります", &minutes.id.0],
    )
    .unwrap();
    conn.execute("UPDATE meta SET value = 1 WHERE key = 'fold_version'", []).unwrap();
    drop(conn);
    assert_eq!(f.store.search("資料", &HistoryQuery::default()).unwrap().total, 0, "the old index misses it");
    let reopened = HistoryStore::open(f.store.paths().clone(), f.trash.clone()).unwrap();
    assert_eq!(ids(&reopened.search("資料", &HistoryQuery::default()).unwrap()), vec!["議事録".to_string()]);
}

/// The crash invariant: a file written for an entry whose row never got committed (or a
/// half-written file) is never listed, counted or searched, and the next start removes it,
/// while every file a row names stays.
#[test]
fn a_crash_between_the_file_and_the_row_leaves_no_entry() {
    let f = fixture(false);
    let kept = add_owned(&f, "kept", NOW, false);
    let paths = f.store.paths().clone();
    // What a crash leaves behind: a capture and a thumbnail written under an id no row has, and
    // a write cut short.
    let orphan = paths.captures().join(format!("{}.png", EntryId::new(NOW)));
    let orphan_thumbnail = paths.thumbnails().join(format!("{}.jpg", EntryId::new(NOW)));
    let half = paths.captures().join(".writing-0190000000000-1.png");
    for path in [&orphan, &orphan_thumbnail, &half] {
        fs::write(path, b"bytes").unwrap();
    }
    // A user's file next to the history is not the history's to remove.
    let outside = paths.root().join("notes.txt");
    fs::write(&outside, b"mine").unwrap();

    let reopened = HistoryStore::open(paths.clone(), f.trash.clone()).unwrap();
    let page = reopened.list(&HistoryQuery::default()).unwrap();
    assert_eq!(ids(&page), vec!["kept".to_string()]);
    assert_eq!(reopened.usage().unwrap().entries, 1);
    assert_eq!(reopened.usage().unwrap().own_bytes, (b"own png".len() + b"jpeg".len()) as u64);
    assert_eq!(reopened.search("png", &HistoryQuery::default()).unwrap().total, 0);

    // A write still in progress (newer than the start) is spared; older leftovers go.
    let started = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let report = reopened.reconcile(Some(started)).unwrap();
    assert!(report.removed_files.is_empty(), "files newer than the start may be writes in progress");
    let report = reopened.reconcile(None).unwrap();
    let mut removed = report.removed_files.clone();
    removed.sort();
    let mut expected = vec![orphan, orphan_thumbnail, half];
    expected.sort();
    assert_eq!(removed, expected);
    assert!(kept.file.as_ref().unwrap().exists() && kept.thumbnail.as_ref().unwrap().exists());
    assert_eq!(fs::read(&outside).unwrap(), b"mine");
}

/// The editor's outputs of one image revise one entry: a later Save names the user's file and
/// drops the history's own copy, a later Copy brings a new own copy and keeps the saved file
/// named, the edit's document is rewritten in place beside the image it draws on, a restart keeps
/// the edit's files, and a delete removes every file of the history's and never the user's.
#[test]
fn an_edit_revised_by_later_outputs_keeps_the_saved_file_and_its_drawings() {
    let f = fixture(false);
    let paths = f.store.paths().clone();

    // Copy: the first output adds the entry with its own copy and the edit.
    let document = f.store.write_edit(b"{\"objects\":[1]}", Some(b"base png"), None).unwrap();
    let base = HistoryPaths::edit_base(&document);
    let inbox = f.user.join("inbox.png");
    fs::write(&inbox, b"copied png").unwrap();
    let mut new = screenshot("edited", NOW);
    new.annotations = Some(document.clone());
    let entry = f.store.add(new, OwnFile::Move { from: &inbox }).unwrap();
    let entry = f.store.set_thumbnail(&entry.id, &thumbnail()).unwrap();
    let (first_copy, first_thumbnail) = (entry.file.clone().unwrap(), entry.thumbnail.clone().unwrap());

    // Save: the same entry names the user's file; the own copy and the stale thumbnail go.
    let saved = f.user.join("edited.png");
    fs::write(&saved, b"saved png").unwrap();
    let rewritten = f.store.write_edit(b"{\"objects\":[1,2]}", None, Some(&document)).unwrap();
    assert_eq!(rewritten, document, "an edit's document is rewritten in place");
    let revision = Revision {
        own: OwnFile::None,
        saved_path: Some(saved.clone()),
        size: Some(PixelSize { width: 80, height: 40 }),
        scale: None,
        file_bytes: Some(9),
        annotations: Some(rewritten),
        taken_from: None,
    };
    let entry = f.store.revise(&entry.id, revision).unwrap();
    assert_eq!(f.store.list(&HistoryQuery::default()).unwrap().total, 1);
    assert_eq!(entry.saved_path.as_deref(), Some(saved.as_path()));
    assert!(entry.file.is_none() && entry.thumbnail.is_none());
    assert!(!first_copy.exists() && !first_thumbnail.exists());
    assert_eq!(fs::read(&document).unwrap(), b"{\"objects\":[1,2]}");
    assert_eq!(fs::read(&base).unwrap(), b"base png");

    // Copy again: a new own copy, and the saved file stays named.
    let inbox = f.user.join("inbox-2.png");
    fs::write(&inbox, b"copied again").unwrap();
    let revision = Revision {
        own: OwnFile::Move { from: &inbox },
        saved_path: None,
        size: None,
        scale: None,
        file_bytes: None,
        annotations: None,
        taken_from: None,
    };
    let entry = f.store.revise(&entry.id, revision).unwrap();
    let own = entry.file.clone().unwrap();
    assert_eq!(fs::read(&own).unwrap(), b"copied again");
    assert!(!inbox.exists());
    assert_eq!(entry.saved_path.as_deref(), Some(saved.as_path()));
    assert_eq!(entry.annotations.as_deref(), Some(document.as_path()));

    // A restart keeps the edit's files.
    let reopened = HistoryStore::open(paths, f.trash.clone()).unwrap();
    assert!(reopened.reconcile(None).unwrap().removed_files.is_empty());
    assert!(document.exists() && base.exists() && own.exists());

    // A delete removes the history's files and leaves the user's.
    let none = Hosts { host: Host::Deletes, calls: Mutex::new(Vec::new()) };
    reopened.delete(std::slice::from_ref(&entry.id), &DeleteOptions::default(), &none).unwrap();
    assert!(!document.exists() && !base.exists() && !own.exists());
    assert_eq!(fs::read(&saved).unwrap(), b"saved png");
}

/// The text thread reads an image while a later output may revise its entry: a Save, then a Copy
/// after blurring a password. What it read belongs to the old image, so it is never stored on the
/// revised entry, neither a failure nor a pause on the old image (which the revision unlinks)
/// touches the entry, and the next job reads the image the entry shows. The scheme, the copy and
/// the drag-out serve that same newer image.
#[test]
fn text_read_from_an_image_the_entry_no_longer_shows_is_not_stored() {
    let f = fixture(false);
    let saved = f.user.join("Login.png");
    fs::write(&saved, b"the password in clear").unwrap();
    let mut new = screenshot("Login", NOW);
    new.saved_path = Some(saved.clone());
    new.recognize_text = true;
    let entry = f.store.add(new, OwnFile::None).unwrap();

    let stale = f.store.next_text_job(NOW).unwrap().unwrap();
    assert_eq!(stale.image, saved);
    let inbox = f.user.join("inbox.png");
    fs::write(&inbox, b"the password blurred").unwrap();
    let revision = Revision {
        own: OwnFile::Move { from: &inbox },
        saved_path: None,
        size: None,
        scale: None,
        file_bytes: None,
        annotations: None,
        taken_from: None,
    };
    let revised = f.store.revise(&entry.id, revision).unwrap();
    let own = revised.file.clone().unwrap();
    assert_eq!(revised.saved_path.as_deref(), Some(saved.as_path()));
    assert_eq!(revised.media_path(), Some(own.as_path()), "the entry shows its newer own copy");
    assert_eq!(f.store.media(&entry.id, Media::File).unwrap(), Some(own.clone()));

    assert!(f.store.set_text(&stale, Some("hunter2".into()), None).unwrap().is_none());
    f.store.postpone_text(&stale, NOW + DAY, true).unwrap();
    f.store.text_failed(&stale).unwrap();
    let still = f.store.get(&entry.id).unwrap();
    assert_eq!((still.text_state, still.text), (TextState::Pending, None));
    assert_eq!(f.store.search("hunter2", &HistoryQuery::default()).unwrap().total, 0);

    let fresh = f.store.next_text_job(NOW).unwrap().unwrap();
    assert_eq!((&fresh.id, &fresh.image, fresh.attempts), (&entry.id, &own, 0));
    let done = f.store.set_text(&fresh, Some("Password ••••".into()), None).unwrap().unwrap();
    assert_eq!(done.text_state, TextState::Done);

    // A job whose entry was deleted meanwhile writes nothing and fails nothing.
    let mut new = screenshot("gone", NOW);
    new.recognize_text = true;
    let gone = f.store.add(new, OwnFile::Bytes { bytes: b"png", extension: "png" }).unwrap();
    let job = f.store.next_text_job(NOW).unwrap().unwrap();
    assert_eq!(job.id, gone.id);
    let none = Hosts { host: Host::Deletes, calls: Mutex::new(Vec::new()) };
    f.store.delete(std::slice::from_ref(&gone.id), &DeleteOptions::default(), &none).unwrap();
    assert!(f.store.set_text(&job, Some("late".into()), None).unwrap().is_none());
}

/// Every file in the history's own folders.
fn own_files(paths: &HistoryPaths) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = [paths.captures(), paths.thumbnails(), paths.edits()]
        .iter()
        .flat_map(|folder| fs::read_dir(folder).unwrap())
        .map(|item| item.unwrap().path())
        .collect();
    files.sort();
    files
}

fn drop_database(paths: &HistoryPaths) {
    for suffix in ["", "-wal", "-shm"] {
        let _ = fs::remove_file(format!("{}{suffix}", paths.database().display()));
    }
}

/// What the app does at every start: open, check the files, sweep.
fn start(f: &Fixture, paths: &HistoryPaths, keep: Retention) -> (HistoryStore, Option<Rebuilt>) {
    let (store, rebuilt) = HistoryStore::open_or_rebuild(paths.clone(), f.trash.clone(), NOW, keep).unwrap();
    store.reconcile(None).unwrap();
    store.sweep(NOW, keep, SweepOptions::default()).unwrap();
    (store, rebuilt)
}

/// A database that is gone knows no file, and the start-up check deletes the files no row names:
/// without the rebuild, losing the one file cost every capture. Each comes back as an entry with
/// its own time and thumbnail, one that only a pin kept past the period comes back pinned, and an
/// edit finds its drawings.
#[test]
fn a_lost_database_costs_no_capture() {
    let mut f = fixture(false);
    let recent: Vec<Entry> = (0..3).map(|n| add_owned(&f, &format!("c{n}"), NOW - n * DAY, false)).collect();
    let old = add_owned(&f, "old and pinned", NOW - 60 * DAY, false);
    f.store.set_pinned(&old.id, true).unwrap();
    let document = f.store.write_edit(b"{}", Some(b"base"), None).unwrap();
    let paths = f.store.paths().clone();
    // The files of the others were written long before the edit; one capture came with it.
    let long_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    for entry in recent.iter().skip(1).chain([&old]) {
        fs::File::options().write(true).open(entry.file.as_ref().unwrap()).unwrap().set_modified(long_ago).unwrap();
    }
    let before = own_files(&paths);
    f.store = HistoryStore::open(HistoryPaths::new(f.user.join("elsewhere")), f.trash.clone()).unwrap();
    drop_database(&paths);

    let (store, rebuilt) = start(&f, &paths, Retention::Days30);
    assert_eq!(rebuilt, Some(Rebuilt { damaged: None, rows: 0, files: 4 }));
    assert_eq!(own_files(&paths), before, "no file may go because the database is new");
    for entry in recent.iter().chain([&old]) {
        let back = store.get(&entry.id).unwrap();
        assert_eq!(
            (back.created_at_ms, &back.file, &back.thumbnail),
            (entry.created_at_ms, &entry.file, &entry.thumbnail)
        );
        assert_eq!(back.pinned, entry.id == old.id);
        assert_eq!(back.annotations, (entry.id == recent[0].id).then(|| document.clone()));
    }
    drop(store);

    // The next start finds a history like any other, and its leftovers go again.
    let orphan = paths.captures().join(format!("{}.png", EntryId::new(NOW)));
    fs::write(&orphan, b"left by a crash").unwrap();
    let (store, rebuilt) = start(&f, &paths, Retention::Days30);
    assert_eq!((rebuilt, store.usage().unwrap().entries), (None, 4));
    assert!(!orphan.exists());
    assert!(f.trash.moved.lock().unwrap().is_empty());
}

/// A damaged database never closed the history for good again: it is moved aside whole, and the
/// captures come back from the rows that can be read and from the files.
#[test]
fn a_damaged_database_is_set_aside_and_the_history_goes_on() {
    // Not a database at all, a file cut short, and one page in the middle overwritten.
    for (case, keeps_names) in [("garbage", false), ("cut", false), ("one page", true)] {
        let mut f = fixture(false);
        for n in 0..40 {
            let mut new = screenshot(&format!("Capture {n}"), NOW - n * 1000);
            new.text = Some("words ".repeat(200));
            let entry = f.store.add(new, OwnFile::Bytes { bytes: b"own png", extension: "png" }).unwrap();
            f.store.set_thumbnail(&entry.id, &thumbnail()).unwrap();
        }
        let paths = f.store.paths().clone();
        f.store = HistoryStore::open(HistoryPaths::new(f.user.join("elsewhere")), f.trash.clone()).unwrap();
        let mut bytes = fs::read(paths.database()).unwrap();
        match case {
            "garbage" => bytes = b"not a database, and long enough to be read as one ".repeat(40),
            "cut" => bytes.truncate(8192),
            _ => {
                let conn = Connection::open(paths.database()).unwrap();
                let page: u32 = conn
                    .query_row("SELECT rootpage FROM sqlite_master WHERE name = 'entries_by_time'", [], |r| r.get(0))
                    .unwrap();
                drop(conn);
                let end = page as usize * 4096;
                bytes[end - 4096..end].fill(0xAA);
            }
        }
        fs::write(paths.database(), &bytes).unwrap();
        let before = own_files(&paths);

        let (store, rebuilt) = start(&f, &paths, Retention::Days30);
        let rebuilt = rebuilt.unwrap_or_else(|| panic!("{case}: the damage was not seen"));
        assert_eq!(rebuilt.rows + rebuilt.files, 40, "{case}");
        assert_eq!(fs::read(rebuilt.damaged.unwrap()).unwrap(), bytes, "{case}: the damaged file is kept as it was");
        assert_eq!(own_files(&paths), before, "{case}");
        assert_eq!(store.usage().unwrap().entries, 40, "{case}");
        assert_eq!(store.search("Capture 7", &HistoryQuery::default()).unwrap().total > 0, keeps_names, "{case}");
        f.store = store;
        add_owned(&f, "new", NOW, false);

        let reopened = HistoryStore::open(paths, Arc::new(SystemTrash)).unwrap();
        assert_eq!(reopened.usage().unwrap().entries, 41, "{case}");
    }
}

/// Deleting captures with their hosted copies asks only the hosts that can delete: a copy without
/// a deletion key (Catbox) kept its whole entry, which the user had deleted.
#[test]
fn a_copy_without_a_deletion_key_does_not_keep_its_entry() {
    let f = fixture(false);
    let (with, without) = (add_owned(&f, "s3", NOW, false), add_owned(&f, "catbox", NOW, false));
    f.store.set_hosted(&with.id, Some(hosted())).unwrap();
    f.store.set_hosted(&without.id, Some(HostedCopy { deletion: None, ..hosted() })).unwrap();
    let hosts = Hosts { host: Host::Deletes, calls: Mutex::new(Vec::new()) };
    let options = DeleteOptions { trash_saved_file: false, delete_hosted_copy: true };
    let report = f.store.delete(&[with.id.clone(), without.id.clone()], &options, &hosts).unwrap();
    assert_eq!(report.removed(), vec![with.id.clone(), without.id]);
    assert_eq!(*hosts.calls.lock().unwrap(), vec![with.id]);
}
