//! The text that stands on the screen in a recording, for the history's search: which pictures
//! are read, the lines they hold with the time each was shown, and the one thread that reads.
//!
//! Nothing is read unless `recording.search_screen_text` is on, because a recording has no
//! redactions and a password shown in it would enter the index. A recording is read once it ends,
//! or when the user asks for the older ones in Settings. The text is kept in the history's
//! database only, and leaves it with the recording.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use glimpsfy_capture::{Frame, PhysicalSize};
use glimpsfy_history::{EntryId, HistoryError, Segment};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::commands::error::{CommandError, CommandResult, ErrorCode};
use crate::settings::write_atomically;
use crate::{trace, AppState};

/// The reading of recordings for on-screen text went on, began or ended. Payload:
/// [`ScreenTextState`]. The TypeScript copy is in `src/lib/api/transcript.ts`.
pub const STATE_EVENT: &str = "screentext://state";

/// How far apart the pictures are that are read. A text that stood for less may be missed.
const EVERY_MS: u64 = 3_000;
/// A 5K picture is read at this height; its smallest interface text stays legible.
const MAX_HEIGHT: u32 = 2160;
/// More lines than an hour of scrolling shows; past them a recording adds nothing to the index.
const MAX_LINES: usize = 20_000;
/// The picture is compared in cells of this grid.
const GRID: PhysicalSize = PhysicalSize { width: 192, height: 108 };
/// A cell that differs by more than this changed, and with more than [`CELLS`] of them the
/// picture is read again. A moved pointer changes fewer.
const LEVEL: u8 = 5;
const CELLS: usize = 3;
/// What the last exit left unread waits this long after the start, until the app has settled.
const RESUME_AFTER: Duration = Duration::from_secs(20);

/// What Settings shows about the recordings that were never read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScreenTextState {
    /// How many are left: of the ones being read while `reading`, of the history otherwise.
    pub left: u32,
    pub reading: bool,
    /// How many could not be read since the reading began.
    pub failed: u32,
}

#[derive(Default)]
struct Work {
    queue: VecDeque<EntryId>,
    /// The recording being read, and the flag that stops it.
    current: Option<(EntryId, Arc<AtomicBool>)>,
    running: bool,
    failed: u32,
}

/// Managed by Tauri.
#[derive(Default)]
pub struct ScreenText(Mutex<Work>);

fn work(app: &AppHandle) -> MutexGuard<'_, Work> {
    app.state::<ScreenText>().inner().0.lock().unwrap_or_else(|e| e.into_inner())
}

fn on(app: &AppHandle) -> bool {
    app.state::<AppState>().settings.get().recording.search_screen_text
}

pub fn setup(app: &AppHandle) {
    app.manage(ScreenText::default());
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(RESUME_AFTER);
        resume(&handle);
    });
}

/// Where the recordings wait that an exit kept from being read.
fn left_file(app: &AppHandle) -> Option<PathBuf> {
    Some(crate::paths::data_dir(app).ok()?.join("screen-text-left.json"))
}

fn left(path: &Path) -> Vec<EntryId> {
    std::fs::read(path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
}

/// Goes on with what the last exit, or an update that failed to install, interrupted.
pub fn resume(app: &AppHandle) {
    let Some(path) = left_file(app) else { return };
    let ids = left(&path);
    let _ = std::fs::remove_file(path);
    if on(app) && !ids.is_empty() {
        push(app, ids);
    }
}

/// Writes down what is being read or waits, for [`resume`]. An exit may ask twice, and the take it
/// waited for joins the queue in between.
fn keep_left(app: &AppHandle) {
    let waiting: Vec<EntryId> = {
        let work = work(app);
        let current = work.current.iter().filter(|(_, stop)| !stop.load(Ordering::SeqCst)).map(|(id, _)| id);
        current.chain(&work.queue).cloned().collect()
    };
    let Some(path) = left_file(app).filter(|_| !waiting.is_empty()) else { return };
    let mut ids = left(&path);
    ids.extend(waiting.into_iter().filter(|id| !ids.contains(id)).collect::<Vec<_>>());
    let written = serde_json::to_vec(&ids).map_err(std::io::Error::from).and_then(|b| write_atomically(&path, &b));
    if let Err(error) = written {
        trace::log(format!("[glimpsfy] on-screen text: what is left was not kept: {error}"));
    }
}

/// A recording was added to the history, or its file was replaced: it is read when the switch
/// is on.
pub fn recorded(app: &AppHandle, id: &EntryId) {
    if on(app) {
        push(app, vec![id.clone()]);
    }
}

/// The recordings whose pictures were never read and whose file is still there.
fn unread(app: &AppHandle) -> CommandResult<Vec<EntryId>> {
    let mut entries = crate::commands::history::store(app)?.unread_screens()?;
    entries.retain(|e| e.media_path().is_some_and(Path::is_file));
    Ok(entries.into_iter().map(|e| e.id).collect())
}

pub fn state(app: &AppHandle) -> CommandResult<ScreenTextState> {
    let now = reading(&work(app));
    if now.reading {
        return Ok(now);
    }
    Ok(ScreenTextState { left: unread(app)?.len() as u32, ..now })
}

fn reading(work: &Work) -> ScreenTextState {
    let left = work.queue.len() + usize::from(work.current.is_some());
    ScreenTextState { left: left as u32, reading: work.running, failed: work.failed }
}

/// Reads every recording that was never read, the newest first. Refused while the switch is off.
pub fn read_unread(app: &AppHandle) -> CommandResult<ScreenTextState> {
    if !on(app) {
        return Err(CommandError::invalid("on-screen text is not searched"));
    }
    push(app, unread(app)?);
    state(app)
}

fn push(app: &AppHandle, ids: Vec<EntryId>) {
    {
        let mut work = work(app);
        for id in ids {
            // A reading that was stopped writes nothing any more, so its recording waits again; the
            // one thread takes it up after it has left the stopped reading.
            let being_read = work.current.as_ref().is_some_and(|(c, stop)| *c == id && !stop.load(Ordering::SeqCst));
            let known = being_read || work.queue.contains(&id);
            if !known {
                work.queue.push_back(id);
            }
        }
        if work.running || work.queue.is_empty() {
            return;
        }
        work.running = true;
        work.failed = 0;
    }
    let handle = app.clone();
    let spawned = std::thread::Builder::new().name("glimpsfy-screen-text".into()).spawn(move || run(&handle));
    if let Err(error) = spawned {
        trace::log(format!("[glimpsfy] on-screen text: no thread: {error}"));
        *work(app) = Work::default();
    }
}

/// Stops the reading and forgets what was waiting; what was read stays.
pub fn stop(app: &AppHandle) {
    let mut work = work(app);
    work.queue.clear();
    if let Some((_, stop)) = &work.current {
        stop.store(true, Ordering::SeqCst);
    }
}

/// Entries were deleted, or their file was replaced: nothing more of them is read or written.
pub fn forget(app: &AppHandle, ids: &[EntryId]) {
    let Some(state) = app.try_state::<ScreenText>() else { return };
    let mut work = state.0.lock().unwrap_or_else(|e| e.into_inner());
    work.queue.retain(|id| !ids.contains(id));
    if let Some((_, stop)) = work.current.as_ref().filter(|(id, _)| ids.contains(id)) {
        stop.store(true, Ordering::SeqCst);
    }
}

/// Takes everything said and shown in recordings out of the search, and stops what would write
/// into it meanwhile.
pub fn forget_index(app: &AppHandle) -> CommandResult<()> {
    super::transcript::stop_unread(app);
    let mut work = work(app);
    work.queue.clear();
    if let Some((_, stop)) = &work.current {
        stop.store(true, Ordering::SeqCst);
    }
    // What the last exit left unread would bring its text back.
    if let Some(path) = left_file(app) {
        let _ = std::fs::remove_file(path);
    }
    // Under the lock a finished reading writes with, so none lands after the deletion.
    crate::commands::history::store(app)?.forget_moments()?;
    Ok(())
}

/// Asked when the app is about to exit: the reading ends, and a picture being read has a moment
/// to finish, so its engine is not torn down under it.
pub fn end_for_exit(app: &AppHandle) {
    if app.try_state::<ScreenText>().is_none() {
        return;
    }
    keep_left(app);
    stop(app);
    let deadline = Instant::now() + Duration::from_secs(2);
    while work(app).running && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn run(app: &AppHandle) {
    loop {
        let (id, stop) = {
            let mut work = work(app);
            work.current = None;
            let Some(id) = work.queue.pop_front() else {
                work.running = false;
                break;
            };
            let stop = Arc::new(AtomicBool::new(false));
            work.current = Some((id.clone(), stop.clone()));
            (id, stop)
        };
        let _ = app.emit(STATE_EVENT, reading(&work(app)));
        // A take being recorded needs the machine more than the search does.
        while super::recorder_state(app) != glimpsfy_record::RecordingState::Idle && !stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(500));
        }
        let started = Instant::now();
        match read_entry(app, &id, &stop) {
            Ok(Some(lines)) => trace::log(format!(
                "[glimpsfy] on-screen text: {lines} lines of {id} in {} ms",
                started.elapsed().as_millis()
            )),
            Ok(None) => {}
            Err(_) if stop.load(Ordering::SeqCst) => {}
            Err(error) => {
                trace::log(format!("[glimpsfy] on-screen text: {id} was not read: {}", error.message));
                work(app).failed += 1;
            }
        }
    }
    if let Ok(state) = state(app) {
        let _ = app.emit(STATE_EVENT, state);
    }
}

/// Reads one recording and writes its lines; `None` when there was nothing to do.
fn read_entry(app: &AppHandle, id: &EntryId, stop: &AtomicBool) -> CommandResult<Option<usize>> {
    let store = crate::commands::history::store(app)?;
    let entry = match store.get(id) {
        Ok(entry) if entry.screen_count.is_none() => entry,
        Ok(_) | Err(HistoryError::NotFound(_)) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let path = entry.media_path().ok_or_else(|| CommandError::not_found("the recording has no file"))?;
    // The reader does not know a GIF, so the search now knows that nothing was found in it.
    let lines = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("gif")) {
        Vec::new()
    } else {
        let mut recognize = |frame: Frame| {
            let found = crate::commands::history::recognize_frame(app, frame)
                .map_err(|e| CommandError::new(ErrorCode::Internal, e.to_string()))?;
            Ok(found.lines.into_iter().map(|l| l.text).collect())
        };
        read(path, &mut recognize, stop)?
    };
    // `forget` takes this lock to stop a reading: the lines of a recording are written either
    // before it is deleted or replaced, or not at all.
    let _work = work(app);
    if stop.load(Ordering::SeqCst) {
        return Err(CommandError::new(ErrorCode::Cancelled, "the reading was stopped"));
    }
    crate::commands::history::screen_text_read(app, id, &lines);
    Ok(Some(lines.len()))
}

/// The lines shown in the recording at `path`, each with the span it stood on the screen.
fn read(
    path: &Path,
    recognize: &mut dyn FnMut(Frame) -> CommandResult<Vec<String>>,
    stop: &AtomicBool,
) -> CommandResult<Vec<Segment>> {
    let info = glimpsfy_record::platform::inspect(path)?;
    let mut times: Vec<u64> =
        glimpsfy_record::platform::video_timestamps(path)?.into_iter().map(|ns| ns.div_ceil(1_000_000)).collect();
    times.sort_unstable();
    let mut lines = Lines::default();
    let mut seen: Option<Vec<u8>> = None;
    for at in moments(&times, info.duration_ms) {
        if stop.load(Ordering::SeqCst) {
            return Err(CommandError::new(ErrorCode::Cancelled, "the reading was stopped"));
        }
        let frame = glimpsfy_record::platform::frame_at(path, at, MAX_HEIGHT)?;
        let look = levels(&frame);
        if seen.as_ref().is_some_and(|before| !differs(before, &look)) {
            continue;
        }
        seen = Some(look);
        lines.show(at, recognize(frame)?);
    }
    Ok(lines.end(info.duration_ms))
}

/// When to look: the picture on the screen every [`EVERY_MS`], at the time it came up, so a still
/// screen, which records no new picture, is read once.
fn moments(times: &[u64], duration_ms: u64) -> Vec<u64> {
    let mut out: Vec<u64> = Vec::new();
    let last = duration_ms.saturating_sub(1);
    for at in (0..last).step_by(EVERY_MS as usize).chain([last]) {
        let shown = match times.partition_point(|&t| t <= at) {
            0 => times.first().copied().unwrap_or(0),
            after => times[after - 1],
        };
        if out.last().is_none_or(|&before| shown > before) {
            out.push(shown);
        }
    }
    out
}

/// The picture as a small grid of brightness.
fn levels(frame: &Frame) -> Vec<u8> {
    let small = frame.resized(GRID);
    let row = |y: usize| &small.data[y * small.bytes_per_row..][..GRID.width as usize * 4];
    (0..GRID.height as usize)
        .flat_map(|y| row(y).chunks_exact(4).map(|p| ((p[0] as u16 + 2 * p[1] as u16 + p[2] as u16) / 4) as u8))
        .collect()
}

fn differs(before: &[u8], now: &[u8]) -> bool {
    before.iter().zip(now).filter(|(a, b)| a.abs_diff(**b) > LEVEL).count() > CELLS
}

/// The lines seen so far. A line that stays is one segment however often it is read, and one that
/// a single reading misses stays too, since recognition is not equally sure of every picture.
#[derive(Default)]
struct Lines {
    segments: Vec<Segment>,
    /// The lines on the screen: their segment, and when they were first missed.
    open: HashMap<String, (usize, Option<u64>)>,
}

impl Lines {
    fn show(&mut self, at: u64, texts: Vec<String>) {
        let mut now: HashMap<String, String> = HashMap::new();
        let mut order = Vec::new();
        for text in texts {
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            // A lone letter or a rule read as dashes is no text to search for.
            if text.chars().filter(|c| c.is_alphanumeric()).count() < 2 {
                continue;
            }
            let key = text.to_lowercase();
            if now.insert(key.clone(), text).is_none() {
                order.push(key);
            }
        }
        let segments = &mut self.segments;
        self.open.retain(|key, (index, missed)| {
            if now.contains_key(key) {
                *missed = None;
                return true;
            }
            match *missed {
                None => {
                    *missed = Some(at);
                    true
                }
                Some(since) => {
                    segments[*index].end_ms = since;
                    false
                }
            }
        });
        for key in order {
            if self.open.contains_key(&key) || self.segments.len() >= MAX_LINES {
                continue;
            }
            let text = now.remove(&key).unwrap_or_default();
            self.open.insert(key, (self.segments.len(), None));
            self.segments.push(Segment { start_ms: at, end_ms: at, text });
        }
    }

    fn end(mut self, duration_ms: u64) -> Vec<Segment> {
        for (index, missed) in self.open.into_values() {
            self.segments[index].end_ms = missed.unwrap_or(duration_ms);
        }
        self.segments
    }
}
