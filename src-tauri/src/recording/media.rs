//! Finished recordings as the trim window sees them: the takes this run knows (and history
//! entries opened for trimming), the `glimpsfy-recording://` scheme that serves their file, frames
//! and waveform, and the MP4 and GIF exports that keep running when the window closes.

use std::borrow::Cow;
use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use glimpsfy_capture::{ImageEncoding, PhysicalSize};
use glimpsfy_record::captions::Caption;
use glimpsfy_record::export::Subtitles;
use glimpsfy_record::{
    ExportCaptions, ExportFormat, ExportOptions, ExportPurpose, ExportResult, MediaInfo, Original, RecordingId,
    RecordingResult, TrackInfo, TrackKind, TrimRange, VideoCodec,
};
use serde::{Deserialize, Serialize};
use tauri::http::{header, Request, Response, StatusCode};
use tauri::{AppHandle, Emitter, Manager, UriSchemeContext, UriSchemeResponder};

use crate::commands::error::{CommandError, CommandResult, ErrorCode};
use crate::commands::record::events;
use crate::AppState;

/// Serves recordings, their frames and their waveforms to the pages.
pub const SCHEME: &str = "glimpsfy-recording";
/// The largest part of a file one response carries; the player asks for the rest.
const MAX_CHUNK: u64 = 8 * 1024 * 1024;
/// How often an export reports its progress at most.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// A recording the trim window can open.
#[derive(Clone, Debug)]
pub struct Known {
    pub result: RecordingResult,
    pub entry_id: Option<String>,
    source: Option<SourceFile>,
}

/// A trim window can stay open while another file takes the recording's name.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SourceFile {
    bytes: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
    #[cfg(windows)]
    created: std::time::SystemTime,
}

impl SourceFile {
    fn read(path: &Path) -> Option<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        let file = path.symlink_metadata().ok().filter(|m| m.is_file())?;
        Some(Self {
            bytes: file.len(),
            modified: file.modified().ok()?,
            #[cfg(unix)]
            identity: (file.dev(), file.ino()),
            #[cfg(windows)]
            created: file.created().ok()?,
        })
    }
}

impl Known {
    fn new(result: RecordingResult, entry_id: Option<String>) -> Self {
        let source = SourceFile::read(&result.path);
        Self { result, entry_id, source }
    }

    fn unchanged(&self) -> bool {
        self.source.is_some() && self.source == SourceFile::read(&self.result.path)
    }

    fn check_source(&self) -> CommandResult<()> {
        if self.unchanged() {
            Ok(())
        } else {
            Err(CommandError::not_found("the original recording was moved or changed"))
        }
    }
}

/// The takes and history entries this run has opened, by recording id. The scheme serves only
/// these, so a URL can never name an arbitrary file.
#[derive(Default)]
pub struct Library {
    known: Mutex<HashMap<String, Known>>,
    exports: Mutex<HashMap<String, Arc<AtomicBool>>>,
    current: Mutex<Option<RecordingInfo>>,
    leaving: Mutex<Leaving>,
    /// The video this run put on the clipboard last, which stays while a paste may still read it.
    copied: Mutex<Option<PathBuf>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPresence {
    pub microphone: bool,
    pub system: bool,
    pub mixed: bool,
}

/// The trim window's recording (`record://trim`).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordingInfo {
    pub result: RecordingResult,
    pub url: String,
    pub folder_name: String,
    pub audio: AudioPresence,
    pub entry_id: Option<String>,
    pub start_format: StartFormat,
    /// Where the window opens, when a search result opened it.
    pub open_at: Option<OpenAt>,
}

/// The place a search result opens a recording at.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenAt {
    /// Milliseconds of the recording.
    pub at_ms: u64,
    /// The moments the search found, which the timeline marks.
    #[serde(default)]
    pub marks: Vec<u64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum StartFormat {
    #[default]
    Mp4,
    Gif,
}

/// What `record_open_trim` opens.
#[derive(Clone, Debug, Deserialize)]
#[serde(untagged, rename_all = "camelCase")]
pub enum TrimSource {
    Recording {
        #[serde(rename = "recordingId")]
        recording_id: RecordingId,
    },
    Entry {
        #[serde(rename = "entryId")]
        entry_id: String,
    },
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Library {
    pub fn remember(&self, result: RecordingResult, entry_id: Option<String>) {
        self.insert(Known::new(result, entry_id));
    }

    fn insert(&self, known: Known) {
        lock(&self.known).insert(known.result.id.0.clone(), known);
    }

    pub fn set_entry(&self, id: &RecordingId, entry_id: String) {
        if let Some(known) = lock(&self.known).get_mut(&id.0) {
            known.entry_id = Some(entry_id);
        }
    }

    pub fn get(&self, id: &str) -> Option<Known> {
        lock(&self.known).get(id).cloned()
    }

    pub fn forget(&self, id: &str) -> Option<Known> {
        lock(&self.known).remove(id)
    }

    pub fn current(&self) -> Option<RecordingInfo> {
        lock(&self.current).clone()
    }
}

fn library(app: &AppHandle) -> &Library {
    &app.state::<super::RecordingApp>().inner().library
}

fn scheme_url(id: &RecordingId) -> String {
    // WebKitGTK's player loads no URI scheme of the app's, so Linux plays from the loopback
    // server (`desktop/loopback.rs`) and keeps the scheme only when that could not start.
    #[cfg(target_os = "linux")]
    if let Some(url) = crate::desktop::loopback::recording_url(&id.0) {
        return url;
    }
    if cfg!(target_os = "windows") {
        format!("http://{SCHEME}.localhost/file/{}", id.0)
    } else {
        format!("{SCHEME}://file/{}", id.0)
    }
}

fn presence(tracks: &[TrackInfo]) -> AudioPresence {
    let has = |kind| tracks.iter().any(|t| t.kind == kind);
    AudioPresence {
        microphone: has(TrackKind::Microphone),
        system: has(TrackKind::SystemAudio),
        mixed: has(TrackKind::MixedAudio),
    }
}

fn info(app: &AppHandle, known: &Known, format: StartFormat) -> RecordingInfo {
    let folder = app.state::<AppState>().settings.get().recording.recordings_folder;
    RecordingInfo {
        url: scheme_url(&known.result.id),
        folder_name: folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        audio: presence(&known.result.tracks),
        entry_id: known.entry_id.clone(),
        start_format: format,
        open_at: None,
        result: known.result.clone(),
    }
}

/// The recording id a history entry opens under: its own id with a prefix, so it never meets a
/// take's id and passes [`RecordingId::is_well_formed`], and the file's modification time, so a
/// file that took the recording's place never shows frames a page cached for the old one.
fn entry_recording_id(entry_id: &str, path: &Path) -> RecordingId {
    let clean: String = entry_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(40).collect();
    let modified = std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis())
        .unwrap_or_default();
    RecordingId(format!("h-{clean}-{modified:x}"))
}

/// A history entry of kind recording, described from its file (or from the entry when the file
/// cannot be read yet).
pub(super) fn from_entry(app: &AppHandle, entry_id: &str) -> CommandResult<Known> {
    use glimpsfy_history::{EntryId, EntryKind};
    let store = crate::commands::history::store(app)?;
    let entry = store.get(&EntryId(entry_id.to_string())).map_err(|e| CommandError::not_found(e.to_string()))?;
    if entry.kind != EntryKind::Recording {
        return Err(CommandError::invalid("the history entry is not a recording, so it cannot be trimmed"));
    }
    let path = entry
        .media_path()
        .filter(|p| p.is_file())
        .map(Path::to_path_buf)
        .ok_or_else(|| CommandError::not_found("the recording's file is missing, so it cannot be trimmed"))?;
    let id = entry_recording_id(entry_id, &path);
    let read = glimpsfy_record::platform::inspect(&path).ok();
    let known = Fallback {
        size: entry.size.map(|s| PhysicalSize { width: s.width, height: s.height }),
        duration_ms: entry.duration_ms,
        file_bytes: entry.file_bytes,
        created_at_ms: entry.created_at_ms,
    };
    let result = describe(id, path, read.as_ref(), &known);
    Ok(Known::new(result, Some(entry_id.to_string())))
}

/// What is known of a recording before its file is read, for what the file cannot tell.
struct Fallback {
    size: Option<PhysicalSize>,
    duration_ms: Option<u64>,
    file_bytes: Option<u64>,
    created_at_ms: i64,
}

fn describe(id: RecordingId, path: PathBuf, info: Option<&MediaInfo>, known: &Fallback) -> RecordingResult {
    let size = info.map(|i| i.size).or(known.size).unwrap_or_default();
    let codec = match info.map(|i| i.video_codec.as_str()) {
        Some("hvc1" | "hev1") => VideoCodec::Hevc,
        _ => VideoCodec::H264,
    };
    let mut tracks =
        vec![TrackInfo { kind: TrackKind::Video, codec: info.map(|i| i.video_codec.clone()).unwrap_or_default() }];
    if let Some(info) = info {
        tracks.extend(info.audio.iter().map(|&kind| TrackInfo { kind, codec: "aac".into() }));
    }
    RecordingResult {
        id,
        duration_ms: info.map(|i| i.duration_ms).or(known.duration_ms).unwrap_or(0),
        size,
        file_bytes: std::fs::metadata(&path).map(|m| m.len()).or(known.file_bytes.ok_or(())).unwrap_or(0),
        tracks,
        codec,
        fps: info.map(|i| i.fps.round() as u32).unwrap_or(0),
        created_at_ms: known.created_at_ms,
        stopped_because: None,
        path,
    }
}

/// Opens the trim window on a finished take or a history entry and tells it which.
pub fn open_trim(
    app: &AppHandle,
    source: TrimSource,
    format: StartFormat,
    open_at: Option<OpenAt>,
) -> CommandResult<RecordingInfo> {
    let lib = library(app);
    let known = match source {
        TrimSource::Recording { recording_id } => {
            lib.get(&recording_id.0).ok_or_else(|| CommandError::not_found("the recording is not known any more"))?
        }
        TrimSource::Entry { entry_id } => {
            let known = from_entry(app, &entry_id)?;
            lib.insert(known.clone());
            known
        }
    };
    let info = RecordingInfo { open_at, ..info(app, &known, format) };
    *lock(&lib.current) = Some(info.clone());
    crate::windows::open(app, crate::commands::windows::WindowKind::Recorder);
    let _ = app.emit_to(tauri::EventTarget::webview_window("recorder"), events::TRIM, info.clone());
    Ok(info)
}

/// The recording the trim window shows, for its first read.
pub fn current(app: &AppHandle) -> Option<RecordingInfo> {
    library(app).current()
}

/// The file of a take or a history entry this run knows, which the Linux loopback server
/// (`desktop/loopback.rs`) serves as the scheme would.
#[cfg(target_os = "linux")]
pub fn known_file(app: &AppHandle, id: &str) -> Option<PathBuf> {
    if !RecordingId::is_well_formed(id) {
        return None;
    }
    library(app).get(id).map(|known| known.result.path)
}

pub fn recording_info(app: &AppHandle, id: &RecordingId) -> CommandResult<RecordingInfo> {
    let known =
        library(app).get(&id.0).ok_or_else(|| CommandError::not_found("the recording is not known any more"))?;
    let format = library(app).current().filter(|c| c.result.id == *id).map(|c| c.start_format).unwrap_or_default();
    Ok(info(app, &known, format))
}

/// Moves a finished take to the Trash (the trim window's Discard, after its own question).
pub fn trash(app: &AppHandle, id: &RecordingId) -> CommandResult<()> {
    use glimpsfy_record::files::Trash;
    let known =
        library(app).get(&id.0).ok_or_else(|| CommandError::not_found("the recording is not known any more"))?;
    // Discard only the file the user saw. The history entry may now point at a newer export.
    known.check_source()?;
    glimpsfy_record::files::SystemTrash.trash(&known.result.path)?;
    if let Some(entry) = known.entry_id.clone() {
        let options = glimpsfy_history::DeleteOptions { trash_saved_file: false, delete_hosted_copy: false };
        let ids = vec![glimpsfy_history::EntryId(entry)];
        let deleted =
            tauri::async_runtime::block_on(crate::commands::history::history_delete(app.clone(), ids, options));
        if let Err(error) = deleted {
            eprintln!("[glimpsfy] the history entry of a discarded recording stayed: {}", error.message);
        }
    }
    super::transcript::forget(app, &known);
    forget_copies(app, [id.0.as_str()]);
    let lib = library(app);
    lib.forget(&id.0);
    let mut current = lock(&lib.current);
    if current.as_ref().is_some_and(|c| c.result.id == *id) {
        *current = None;
    }
    Ok(())
}

// ------------------------------------------------------------------------------- export

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgress {
    pub recording_id: RecordingId,
    pub format: StartFormat,
    pub fraction: f64,
    pub remaining_ms: Option<u64>,
}

/// Writes an MP4 or a GIF of a known recording. It runs on its own thread, so it goes on when the
/// trim window closes; the toast reports a saved file and a failure.
pub async fn export(app: AppHandle, id: RecordingId, options: ExportOptions) -> CommandResult<ExportResult> {
    let known =
        library(&app).get(&id.0).ok_or_else(|| CommandError::not_found("the recording is not known any more"))?;
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut exports = lock(&library(&app).exports);
        if exports.contains_key(&id.0) {
            return Err(CommandError::new(ErrorCode::Busy, "this recording is already being exported"));
        }
        exports.insert(id.0.clone(), cancel.clone());
    }
    let (tx, rx) = tauri::async_runtime::channel(1);
    let handle = app.clone();
    std::thread::spawn(move || {
        let outcome = run_export(&handle, &known, &options, &cancel);
        lock(&library(&handle).exports).remove(&known.result.id.0);
        report(&handle, &known, &options, &outcome);
        let failed = matches!(&outcome, Err(error) if error.code != ErrorCode::Cancelled);
        let _ = tx.blocking_send(outcome);
        leave_when_done(&handle, failed, options.purpose == ExportPurpose::Upload);
    });
    let mut rx = rx;
    rx.recv().await.unwrap_or_else(|| Err(CommandError::internal("the export stopped without an answer")))
}

pub fn cancel_export(app: &AppHandle, id: &RecordingId) {
    if let Some(flag) = lock(&library(app).exports).get(&id.0) {
        flag.store(true, Ordering::SeqCst);
    }
}

// ------------------------------------------------------------------- quitting during an export

/// What a quit that met a running export waits for.
#[derive(Default)]
struct Leaving {
    /// When the trim window was asked, until it answers.
    asked: Option<Instant>,
    /// The page took the question.
    heard: bool,
    /// Quit once the exports have ended.
    when_done: bool,
    /// The user chose to quit now, so the next exit goes through.
    now: bool,
}

/// The answers of the trim window's question.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum QuitAnswer {
    Now,
    WhenDone,
    /// Neither: Glimpsfy goes on.
    Stay,
}

/// How long the page has to take the question. A page that crashed or hangs never does, and it
/// must not keep Glimpsfy from quitting for good, so a quit after this goes through.
const QUIT_HEARD: Duration = Duration::from_secs(4);
/// How long a cancelled export has to remove its working files before the app exits.
const CANCEL_WAIT: Duration = Duration::from_secs(10);

/// Asked when the app is about to exit. While an export runs, the trim window comes forward with
/// the question and this exit has to wait; the answer starts it again.
pub fn hold_exit(app: &AppHandle) -> bool {
    let Some(recording) = app.try_state::<super::RecordingApp>() else { return false };
    let lib = &recording.library;
    if lock(&lib.exports).is_empty() {
        return false;
    }
    {
        let mut leaving = lock(&lib.leaving);
        let unheard = !leaving.heard && leaving.asked.is_some_and(|at| at.elapsed() >= QUIT_HEARD);
        if leaving.now || unheard {
            return false;
        }
        // The first unanswered question keeps its time, so a dead page cannot win more of it.
        let asked = leaving.asked.filter(|_| !leaving.heard).unwrap_or_else(Instant::now);
        *leaving = Leaving { asked: Some(asked), ..Leaving::default() };
    }
    // The window may have to be made, which must not happen inside the event loop's own callback.
    let app = app.clone();
    std::thread::spawn(move || {
        crate::windows::open(&app, crate::commands::windows::WindowKind::Recorder);
        let _ = app.emit_to(tauri::EventTarget::webview_window("recorder"), events::QUIT_ASKED, ());
    });
    true
}

pub fn quit_question(app: &AppHandle) -> bool {
    let mut leaving = lock(&library(app).leaving);
    leaving.heard = true;
    leaving.asked.is_some()
}

pub fn quit_answer(app: &AppHandle, answer: QuitAnswer) {
    let lib = library(app);
    *lock(&lib.leaving) =
        Leaving { when_done: answer == QuitAnswer::WhenDone, now: answer == QuitAnswer::Now, ..Leaving::default() };
    match answer {
        QuitAnswer::Stay => {}
        // The last export may have ended while the question stood.
        QuitAnswer::WhenDone => leave_when_done(app, false, false),
        QuitAnswer::Now => {
            let app = app.clone();
            std::thread::spawn(move || {
                end_exports(&app, Instant::now());
                app.exit(0);
            });
        }
    }
}

/// Quits after the last export when the user asked for that. An export that failed keeps the app
/// open, so its toast is read. A video made for an upload is waited for until the upload ended.
fn leave_when_done(app: &AppHandle, failed: bool, uploads: bool) {
    let lib = library(app);
    {
        let mut leaving = lock(&lib.leaving);
        if failed {
            leaving.when_done = false;
        }
        if !leaving.when_done || !lock(&lib.exports).is_empty() {
            return;
        }
        leaving.when_done = false;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        if uploads {
            // The page starts the upload once it has the file.
            let begin = Instant::now() + Duration::from_secs(5);
            while !crate::commands::upload::busy() && Instant::now() < begin {
                std::thread::sleep(Duration::from_millis(50));
            }
            while crate::commands::upload::busy() {
                std::thread::sleep(Duration::from_millis(200));
            }
            // The link still has to reach the history and the clipboard.
            std::thread::sleep(Duration::from_secs(1));
        }
        crate::commands::windows::app_quit(app);
    });
}

/// Waits for the exports until `deadline`, then cancels what still runs and waits until it has
/// removed its working files.
pub fn end_exports(app: &AppHandle, deadline: Instant) {
    let exports = &library(app).exports;
    let ended = |deadline: Instant| {
        while !lock(exports).is_empty() {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    };
    if ended(deadline) {
        return;
    }
    lock(exports).values().for_each(|cancel| cancel.store(true, Ordering::SeqCst));
    if !ended(Instant::now() + CANCEL_WAIT) {
        crate::trace::log("[glimpsfy] quit: an export did not stop in time");
    }
}

// ------------------------------------------------------------------ videos for a copy or upload

/// Where the exports for Copy and Upload go: a folder per recording, under its history entry's id
/// or its own. Nobody else writes here.
fn copies_dir(app: &AppHandle) -> Option<PathBuf> {
    crate::paths::cache_dir(app).ok().map(|dir| dir.join("exports"))
}

/// Whether `path` is a video made for a copy or an upload.
pub fn is_copy(app: &AppHandle, path: &Path) -> bool {
    copies_dir(app).is_some_and(|dir| path.starts_with(dir))
}

/// Deletes the videos made from the recordings `ids` for a copy or an upload, since a recording
/// the user deleted must not live on in the cache. A paste of one that is still on the clipboard
/// then finds nothing.
pub fn forget_copies<'a>(app: &AppHandle, ids: impl IntoIterator<Item = &'a str>) {
    let Some(root) = copies_dir(app) else { return };
    for id in ids {
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
            continue;
        }
        let folder = root.join(id);
        for file in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let _ = std::fs::remove_file(file.path());
        }
        let _ = std::fs::remove_dir(folder);
    }
}

/// A copy or an upload is over long before this, and a clipboard rarely lives longer.
const COPY_KEEP: Duration = Duration::from_secs(24 * 60 * 60);

/// Deletes the day-old videos made for a copy or an upload, at start and every hour (`send.rs`).
pub fn sweep_copies(app: &AppHandle) {
    let Some(root) = copies_dir(app) else { return };
    let copied = app.try_state::<super::RecordingApp>().and_then(|r| lock(&r.library.copied).clone());
    let removed = sweep_copies_in(&root, std::time::SystemTime::now(), copied.as_deref());
    if removed > 0 {
        crate::trace::log(format!("[glimpsfy] deleted {removed} day-old video(s) made for a copy or an upload"));
    }
}

/// The sweep of `root` and the folders in it: plain videos and their subtitles, never a link, a
/// folder that is not empty, or `copied` with its subtitles.
fn sweep_copies_in(root: &Path, now: std::time::SystemTime, copied: Option<&Path>) -> usize {
    let mut removed = 0;
    let mut sweep = |folder: &Path| {
        glimpsfy_record::files::remove_stale_parts(folder, COPY_KEEP);
        for file in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = file.path();
            let ours = path.extension().is_some_and(|e| ["mp4", "gif", "srt", "vtt"].iter().any(|own| e == *own))
                && !file.file_name().to_string_lossy().starts_with('.');
            // `DirEntry::metadata` does not follow a link.
            let old = file
                .metadata()
                .ok()
                .filter(|m| m.is_file())
                .and_then(|m| m.modified().ok())
                .and_then(|written| now.duration_since(written).ok())
                .is_some_and(|age| age > COPY_KEEP);
            let pasted = copied.is_some_and(|c| c.with_extension("") == path.with_extension(""));
            if ours && old && !pasted && std::fs::remove_file(&path).is_ok() {
                removed += 1;
            }
        }
    };
    sweep(root);
    for folder in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if folder.file_type().is_ok_and(|t| t.is_dir()) {
            sweep(&folder.path());
            // Goes only when it is empty.
            let _ = std::fs::remove_dir(folder.path());
        }
    }
    removed
}

fn run_export(
    app: &AppHandle,
    known: &Known,
    options: &ExportOptions,
    cancel: &AtomicBool,
) -> CommandResult<ExportResult> {
    known.check_source()?;
    let settings = app.state::<AppState>().settings.get();
    let folder = match options.purpose {
        ExportPurpose::Save => {
            options.destination.clone().unwrap_or_else(|| settings.recording.recordings_folder.clone())
        }
        ExportPurpose::Copy | ExportPurpose::Upload => {
            let owner = known.entry_id.as_deref().unwrap_or(&known.result.id.0);
            copies_dir(app).ok_or_else(|| CommandError::new(ErrorCode::Io, "the cache folder is unknown"))?.join(owner)
        }
    };
    // A file with cuts is a trimmed copy too, so it never takes the recording's own name.
    let trimmed = options.trim.is_some() || !options.cuts.is_empty();
    let wanted = glimpsfy_record::export::wanted_path(&folder, &known.result.path, &options.format, trimmed);
    let format = match options.format {
        ExportFormat::Mp4 { .. } => StartFormat::Mp4,
        ExportFormat::Gif { .. } => StartFormat::Gif,
    };
    let id = known.result.id.clone();
    let mut last = Instant::now() - PROGRESS_EVERY;
    let mut progress = |p: glimpsfy_record::export::Progress| {
        if p.fraction < 1.0 && last.elapsed() < PROGRESS_EVERY {
            return;
        }
        last = Instant::now();
        let payload =
            ExportProgress { recording_id: id.clone(), format, fraction: p.fraction, remaining_ms: p.remaining_ms };
        let _ = app.emit(events::EXPORT_PROGRESS, payload);
    };
    // The subtitles come from the saved transcript, with the user's corrections; the trim window
    // offers them only once the speech is read.
    let transcript = match options.format {
        ExportFormat::Mp4 { .. } if options.captions != ExportCaptions::None => {
            Some(super::transcript::for_export(app, known)?)
        }
        _ => None,
    };
    let build = |kept: &[TrimRange]| transcript.as_ref().map(|t| captions_of(t, kept)).unwrap_or_default();
    let subtitles = transcript.as_ref().map(|t| Subtitles { language: &t.language, captions: &build });
    let mut result = glimpsfy_record::export::export_with(
        &known.result.id,
        &known.result.path,
        options,
        &wanted,
        subtitles.as_ref(),
        cancel,
        &mut progress,
    )?;
    if options.purpose == ExportPurpose::Copy {
        copy_file(&result.path)?;
        *lock(&library(app).copied) = Some(result.path.clone());
    }
    let replaces = options.replace_original
        && options.purpose == ExportPurpose::Save
        && matches!(options.format, ExportFormat::Mp4 { .. });
    if replaces {
        result.original = if known.unchanged() { replace(app, known, &mut result) } else { Original::Stayed };
    }
    Ok(result)
}

/// Lets a saved MP4 take the place of the recording it was made from
/// (`ExportOptions::replace_original`): the recording goes to the Trash once the file is
/// complete, the file takes the recording's name, and the history entry, the trim window and the
/// transcript follow the new file. When the Trash refuses, both files stay.
fn replace(app: &AppHandle, known: &Known, result: &mut ExportResult) -> Original {
    let placed = match glimpsfy_record::files::replace_original(
        &known.result.path,
        &result.path,
        result.captions_path.as_deref(),
        &glimpsfy_record::files::SystemTrash,
    ) {
        Ok(placed) => placed,
        Err(error) => {
            crate::trace::log(format!("[glimpsfy] the recording stayed next to its export: {error}"));
            return Original::Stayed;
        }
    };
    result.path = placed.path;
    result.captions_path = placed.captions_path;
    // A new id: the pages cache frames and the waveform by URL, and the URL holds the id.
    let read = glimpsfy_record::platform::inspect(&result.path).ok();
    let before = Fallback {
        size: Some(result.size),
        duration_ms: Some(result.duration_ms),
        file_bytes: Some(result.file_bytes),
        created_at_ms: known.result.created_at_ms,
    };
    let reopened =
        Known::new(describe(RecordingId::new(), result.path.clone(), read.as_ref(), &before), known.entry_id.clone());
    if let Some(entry) = &known.entry_id {
        let r = &reopened.result;
        let size = glimpsfy_history::PixelSize { width: r.size.width, height: r.size.height };
        let id = glimpsfy_history::EntryId(entry.clone());
        if let Err(error) =
            crate::commands::history::recording_replaced(app, &id, &r.path, r.duration_ms, size, r.file_bytes)
        {
            crate::trace::log(format!("[glimpsfy] the history entry kept the old recording: {}", error.message));
        }
    }
    // The text was read from the old file; the new one is read again when the panel asks.
    super::transcript::forget(app, known);
    if let Some(entry) = &known.entry_id {
        let entry = glimpsfy_history::EntryId(entry.clone());
        // A reading of the old file may have written its lines after the entry changed files.
        super::screen_text::forget(app, std::slice::from_ref(&entry));
        crate::commands::history::screen_text_forgotten(app, &entry);
        super::screen_text::recorded(app, &entry);
    }
    let lib = library(app);
    lib.forget(&known.result.id.0);
    lib.insert(reopened.clone());
    // Opening another recording must not race the check and the replacement of the current one.
    let mut current = lock(&lib.current);
    if let Some(showing) = current.as_ref().filter(|c| c.result.id == known.result.id) {
        *current = Some(info(app, &reopened, showing.start_format));
    }
    Original::Replaced { reopen_as: reopened.result.id }
}

/// The captions of a file that holds the `kept` parts of the recording `transcript` was read from.
fn captions_of(transcript: &glimpsfy_speech::Transcript, kept: &[TrimRange]) -> Vec<Caption> {
    let spans: Vec<glimpsfy_speech::Span> =
        kept.iter().map(|k| glimpsfy_speech::Span { start_ms: k.start_ms, end_ms: k.end_ms }).collect();
    glimpsfy_speech::captions::cues(&transcript.words, &transcript.language, &spans)
        .into_iter()
        .map(|c| Caption { start_ms: c.start_ms, end_ms: c.end_ms, text: c.text })
        .collect()
}

#[cfg(target_os = "macos")]
fn copy_file(path: &Path) -> CommandResult<()> {
    crate::macos::recording::copy_file(path).map_err(|e| CommandError::new(ErrorCode::Io, e))
}

#[cfg(not(target_os = "macos"))]
fn copy_file(path: &Path) -> CommandResult<()> {
    crate::desktop::recording::copy_file(path).map_err(|e| CommandError::new(ErrorCode::Io, e))
}

/// The toast after an export: a saved file with Show in Finder, or why it failed. A cancelled
/// export and a copy or an upload (whose window says the rest) say nothing here.
fn report(app: &AppHandle, known: &Known, options: &ExportOptions, outcome: &CommandResult<ExportResult>) {
    use crate::windows::{toast, toast_failure, Toast, ToastKind};
    match outcome {
        Ok(done) if options.purpose == ExportPurpose::Save => {
            let mut saved = Toast::new(ToastKind::Saved);
            saved.path = Some(done.path.display().to_string());
            saved.folder = done.path.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
            saved.width = Some(done.size.width);
            saved.height = Some(done.size.height);
            saved.bytes = Some(done.file_bytes);
            saved.format = Some(match options.format {
                ExportFormat::Mp4 { .. } => "mp4",
                ExportFormat::Gif { .. } => "gif",
            });
            let shown =
                if matches!(done.original, Original::Replaced { .. }) { &done.path } else { &known.result.path };
            saved.thumbnail = super::thumbnail(shown);
            toast(app, None, saved);
        }
        Ok(_) => {}
        Err(error) if error.code == ErrorCode::Cancelled => {}
        Err(error) => toast_failure(app, None, error),
    }
}

// ------------------------------------------------------------------------------- the scheme

enum Ask {
    File,
    Frame { at_ms: u64, height: u32 },
    Wave { bins: usize },
}

/// What a URL asks for: `glimpsfy-recording://file/<id>`, `…/frame/<id>?t=&h=` or
/// `…/wave/<id>?n=`, in either form of the scheme (`http://glimpsfy-recording.localhost/…` on
/// Windows).
fn parse(uri: &tauri::http::Uri) -> Option<(Ask, String)> {
    let path = uri.path().trim_matches('/');
    let (kind, id) = match uri.host() {
        Some(host @ ("file" | "frame" | "wave")) => (host, path),
        _ => path.split_once('/')?,
    };
    let id = id.to_string();
    if !RecordingId::is_well_formed(&id) {
        return None;
    }
    let query: HashMap<&str, &str> =
        uri.query().unwrap_or("").split('&').filter_map(|pair| pair.split_once('=')).collect();
    let number = |key: &str| query.get(key).and_then(|v| v.parse::<u64>().ok());
    let ask = match kind {
        "file" => Ask::File,
        "frame" => {
            Ask::Frame { at_ms: number("t").unwrap_or(0), height: number("h").unwrap_or(90).clamp(16, 1080) as u32 }
        }
        "wave" => Ask::Wave { bins: number("n").unwrap_or(400).clamp(1, 4000) as usize },
        _ => return None,
    };
    Some((ask, id))
}

/// The scheme's handler (`register_asynchronous_uri_scheme_protocol`): every answer is read on a
/// thread of its own, so decoding a frame never holds up a page.
pub fn serve(context: UriSchemeContext<'_, tauri::Wry>, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    let app = context.app_handle().clone();
    std::thread::spawn(move || {
        let mut response = respond(&app, &request);
        // The pages come from another origin (the dev server, or `tauri://`), and `fetch` (the
        // waveform) refuses an answer that does not allow it; images and video do not ask.
        response.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, header::HeaderValue::from_static("*"));
        responder.respond(response)
    });
}

fn empty(status: StatusCode) -> Response<Cow<'static, [u8]>> {
    Response::builder().status(status).body(Cow::Borrowed(&[][..])).unwrap_or_default()
}

fn respond(app: &AppHandle, request: &Request<Vec<u8>>) -> Response<Cow<'static, [u8]>> {
    let Some((ask, id)) = parse(request.uri()) else {
        return empty(StatusCode::BAD_REQUEST);
    };
    let Some(known) = library(app).get(&id) else {
        return empty(StatusCode::NOT_FOUND);
    };
    let path = known.result.path;
    match ask {
        Ask::File => file(request, &path),
        Ask::Frame { at_ms, height } => match glimpsfy_record::platform::frame_at(&path, at_ms, height) {
            Ok(frame) => match frame.encode(ImageEncoding::Jpeg { quality: 82, background: [0, 0, 0] }) {
                Ok(jpeg) => Response::builder()
                    .header(header::CONTENT_TYPE, "image/jpeg")
                    .header(header::CACHE_CONTROL, "max-age=31536000, immutable")
                    .body(Cow::Owned(jpeg))
                    .unwrap_or_else(|_| empty(StatusCode::INTERNAL_SERVER_ERROR)),
                Err(_) => empty(StatusCode::INTERNAL_SERVER_ERROR),
            },
            Err(_) => empty(StatusCode::INTERNAL_SERVER_ERROR),
        },
        Ask::Wave { bins } => match glimpsfy_record::platform::waveform(&path, bins) {
            Ok(peaks) => {
                let body = serde_json::to_vec(&serde_json::json!({ "peaks": peaks })).unwrap_or_default();
                Response::builder()
                    .header(header::CONTENT_TYPE, "application/json")
                    .header(header::CACHE_CONTROL, "max-age=31536000, immutable")
                    .body(Cow::Owned(body))
                    .unwrap_or_else(|_| empty(StatusCode::INTERNAL_SERVER_ERROR))
            }
            Err(_) => empty(StatusCode::INTERNAL_SERVER_ERROR),
        },
    }
}

/// The byte range of a `Range: bytes=a-b` header, clamped to the file and to [`MAX_CHUNK`].
fn range(header: &str, length: u64) -> Option<(u64, u64)> {
    let spec = header.trim().strip_prefix("bytes=")?.split(',').next()?.trim();
    let (start, end) = spec.split_once('-')?;
    let last = length.checked_sub(1)?;
    let (start, end) = match (start.trim(), end.trim()) {
        ("", suffix) => (length.saturating_sub(suffix.parse().ok()?), last),
        (start, "") => (start.parse().ok()?, last),
        (start, end) => (start.parse().ok()?, end.parse::<u64>().ok()?.min(last)),
    };
    (start <= end && start < length).then(|| (start, end.min(start + MAX_CHUNK - 1)))
}

/// The recording's file, by ranges: a `<video>` asks for the parts it plays, and a recording
/// asked for whole is answered with its first part, so a long one is never read at once.
fn file(request: &Request<Vec<u8>>, path: &Path) -> Response<Cow<'static, [u8]>> {
    let Ok(mut file) = File::open(path) else {
        return empty(StatusCode::NOT_FOUND);
    };
    let length = file.metadata().map(|m| m.len()).unwrap_or(0);
    let kind = match path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).as_deref() {
        Some("mov") => "video/quicktime",
        Some("gif") => "image/gif",
        _ => "video/mp4",
    };
    let asked = request.headers().get(header::RANGE).and_then(|v| v.to_str().ok());
    let asked = asked.or((length > MAX_CHUNK).then_some("bytes=0-"));
    let (status, start, end) = match asked {
        Some(value) => match range(value, length) {
            Some((start, end)) => (StatusCode::PARTIAL_CONTENT, start, end),
            None => {
                return Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(header::CONTENT_RANGE, format!("bytes */{length}"))
                    .body(Cow::Borrowed(&[][..]))
                    .unwrap_or_default()
            }
        },
        None => (StatusCode::OK, 0, length.saturating_sub(1)),
    };
    let size = if length == 0 { 0 } else { end - start + 1 };
    let mut body = vec![0u8; size as usize];
    if file.seek(SeekFrom::Start(start)).and_then(|_| file.read_exact(&mut body)).is_err() {
        return empty(StatusCode::INTERNAL_SERVER_ERROR);
    }
    let builder = Response::builder()
        .header(header::CONTENT_TYPE, kind)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-cache");
    let builder = if status == StatusCode::PARTIAL_CONTENT {
        builder.header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{length}"))
    } else {
        builder
    };
    builder.status(status).body(Cow::Owned(body)).unwrap_or_else(|_| empty(StatusCode::INTERNAL_SERVER_ERROR))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sweep reaches only old videos in the exports folder: a fresh one, the one on the
    /// clipboard, another kind of file and what a link points to all stay.
    #[cfg(unix)]
    #[test]
    fn the_sweep_of_copies_deletes_only_old_videos_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let (root, users) = (dir.path().join("exports"), dir.path().join("Recordings"));
        let entry = root.join("entry-1");
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::create_dir_all(root.join("entry-2")).unwrap();
        std::fs::create_dir_all(&users).unwrap();
        let now = std::time::SystemTime::now();
        let write = |path: PathBuf, hours: u64| {
            std::fs::write(&path, b"video").unwrap();
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(now - Duration::from_secs(hours * 3600)).unwrap();
            path
        };
        let gone = [
            write(root.join("Take.mp4"), 25),
            write(entry.join("Take (trimmed).gif"), 25),
            write(root.join("entry-2").join("Take.mp4"), 25),
        ];
        let copied = write(entry.join("Copied.mp4"), 25);
        let stay = [
            copied.clone(),
            write(entry.join("Copied.srt"), 25),
            write(entry.join("Fresh.mp4"), 1),
            write(entry.join("notes.txt"), 25),
            write(users.join("Take.mp4"), 25),
        ];
        std::os::unix::fs::symlink(&users, root.join("linked")).unwrap();
        std::os::unix::fs::symlink(users.join("Take.mp4"), entry.join("Link.mp4")).unwrap();

        assert_eq!(sweep_copies_in(&root, now, Some(&copied)), gone.len());
        assert!(gone.iter().all(|path| !path.exists()));
        assert!(stay.iter().all(|path| path.exists()));
        assert!(!root.join("entry-2").exists());
    }

    #[test]
    fn a_reused_name_does_not_authorize_discarding_the_new_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Take.mp4");
        std::fs::write(&path, b"original").unwrap();
        let before = Fallback { size: None, duration_ms: None, file_bytes: None, created_at_ms: 0 };
        let known = Known::new(describe(RecordingId::new(), path.clone(), None, &before), None);
        assert!(known.check_source().is_ok());
        std::fs::rename(&path, dir.path().join("Moved.mp4")).unwrap();
        assert!(known.check_source().is_err());
        std::fs::write(path, b"unrelated file").unwrap();
        assert!(known.check_source().is_err());
    }
}
