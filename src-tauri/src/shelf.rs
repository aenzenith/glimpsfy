//! The capture shelf: a panel at the screen's edge where captures taken one after another gather,
//! to be ordered, dragged out together, combined, copied, saved or sent. This module owns the
//! list, the shelf's own files and the panel's place; `src/shelf` only shows what it answers.
//!
//! It is not the strip of recent captures in the menu bar popover, which the popover's page and
//! the older docs also call a shelf (`const shelf` in `src/popover/App.vue`).
//!
//! - **What it holds.** Screenshots only, `MAX` at most, in the user's order. Each is bound to its
//!   history entry, or to the file the user saved. With the history off and nothing saved, the
//!   shelf writes the image into its own folder (`shelf/` in the data folder), and only those
//!   files are ever deleted here: once their images have left the shelf and the undo has passed,
//!   and at every launch and exit.
//! - **What stays away from its files.** The history's retention passes over the entries of
//!   [`held_entries`]. The inbox's sweep never meets a shelf file, because the folder is not the
//!   inbox. What leaves for the clipboard or another app is a copy in the inbox, which outlives
//!   the shelf by a day.
//! - **Captures.** While the shelf is open, `output.rs` hands every finished capture to
//!   [`take_in`] and shows no toast for it. A place is kept at once, so the captures keep their
//!   order, and it fills when the file is there: a moment later, when the history has recorded it.
//! - **The panel** is a pin's kind: above other windows, on every Space, shown without the
//!   keyboard. It takes the keyboard when it is clicked and gives it back after an action. The
//!   system leaves it out of captures (Linux hides it for the moment of one).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, UNIX_EPOCH};

use glimpsfy_capture::{DisplayId, LogicalPoint, LogicalRect};
use glimpsfy_history::{Entry, EntryId, EntryKind};
use tauri::{AppHandle, Emitter, EventTarget, Manager, WebviewWindow};

use crate::commands::capture::CaptureId;
use crate::commands::error::{CommandError, CommandResult, ErrorCode};
use crate::commands::history;
use crate::commands::shelf::events::{ShelfItem, ShelfView, CHANGED, COMBINE_REQUESTED};
use crate::commands::shelf::ShelfToast;
use crate::commands::windows::WindowKind;
use crate::output::{self, Origin, OutputAction, Report};
use crate::settings::ShelfSide;
use crate::windows::{self, FailedAct, Toast, ToastKind};
use crate::{trace, AppState};

pub const LABEL: &str = "shelf";
/// The transparent margin around the panel's glass, in points: room for its shadow.
pub const MARGIN: f64 = 18.0;
/// The most images the shelf holds.
const MAX: usize = 50;
/// The glass's distance to the edges of the work area.
const EDGE: f64 = 18.0;
/// How long images taken off the shelf can be put back. The toast offers it for six seconds, and
/// longer while the pointer rests on it, so the core waits well past that.
const UNDO: Duration = Duration::from_secs(60);
/// How long an image waits for the history to record its capture before the shelf looks for its
/// file itself.
const HISTORY_WAIT: Duration = Duration::from_secs(10);
/// How long the copies of a drag stay for the app they were dropped on.
const DRAG_KEEP: Duration = Duration::from_secs(24 * 60 * 60);
/// Their folder in the shelf's own.
const DRAGS: &str = "drag";
/// The folder of the images' thumbnails under the shelf's.
const THUMBS: &str = "thumbs";

// ----------------------------------------------------------------------------------- the list

/// One image on the shelf.
#[derive(Clone, Debug)]
struct Item {
    id: u64,
    /// The capture and the display it came from; a capture of all displays has one image per
    /// display.
    capture: (u64, Option<u32>),
    /// The history entry the image belongs to, whose current file is read at every use.
    entry: Option<EntryId>,
    /// The image's file; the entry's own at the time it was put here.
    file: PathBuf,
    /// The shelf wrote `file` itself, and deletes it when the image has left.
    own: bool,
    name: String,
    size: (u32, u32),
    thumbnail: Option<PathBuf>,
    /// What Save made of it, so a second Save writes no second file.
    saved: Option<Saved>,
    /// The file is there. An image that waits for it keeps its place and is not shown yet.
    ready: bool,
}

/// A save of an image: from which file, into which folder of the settings, and the file it wrote.
#[derive(Clone, Debug)]
struct Saved {
    from: PathBuf,
    folder: PathBuf,
    path: PathBuf,
}

/// Images that left the shelf together, and where each of them stood.
#[derive(Debug)]
struct Removed {
    token: u64,
    items: Vec<(usize, Item)>,
}

/// The images, in the user's order, and the ones that can still be put back.
#[derive(Debug, Default)]
struct Contents {
    items: Vec<Item>,
    /// Several toasts can offer their undo at once, and each keeps its images until its time ends.
    removed: Vec<Removed>,
    next: u64,
}

impl Contents {
    /// Keeps a place at the end for a capture's image; `None` when the shelf is full.
    fn reserve(&mut self, capture: (u64, Option<u32>), size: (u32, u32)) -> Option<u64> {
        if self.items.len() >= MAX {
            return None;
        }
        self.next += 1;
        self.items.push(Item {
            id: self.next,
            capture,
            entry: None,
            file: PathBuf::new(),
            own: false,
            name: String::new(),
            size,
            thumbnail: None,
            saved: None,
            ready: false,
        });
        Some(self.next)
    }

    /// The shown images named by `ids`, in the shelf's order; all of them when `ids` is empty.
    fn pick(&self, ids: &[u64]) -> Vec<Item> {
        self.items.iter().filter(|i| i.ready && (ids.is_empty() || ids.contains(&i.id))).cloned().collect()
    }

    /// Takes the shown images named by `ids` off; all of them when `ids` is empty.
    fn take(&mut self, ids: &[u64]) -> Vec<(usize, Item)> {
        let mut taken = Vec::new();
        let mut kept = Vec::with_capacity(self.items.len());
        for (index, item) in self.items.drain(..).enumerate() {
            if item.ready && (ids.is_empty() || ids.contains(&item.id)) {
                taken.push((index, item));
            } else {
                kept.push(item);
            }
        }
        self.items = kept;
        taken
    }

    /// Takes images off so that they can be put back, and answers the undo's token.
    fn remove(&mut self, ids: &[u64]) -> Option<u64> {
        let items = self.take(ids);
        if items.is_empty() {
            return None;
        }
        self.next += 1;
        self.removed.push(Removed { token: self.next, items });
        Some(self.next)
    }

    /// Ends the undo of one removal.
    fn end(&mut self, token: u64) -> Option<Removed> {
        let at = self.removed.iter().position(|r| r.token == token)?;
        Some(self.removed.remove(at))
    }

    /// Puts a removal back where its images stood; `false` when its time has passed.
    fn restore(&mut self, token: u64) -> bool {
        let Some(removed) = self.end(token) else { return false };
        for (index, item) in removed.items {
            self.items.insert(index.min(self.items.len()), item);
        }
        true
    }

    /// Ends the undo of a removal and answers its images, whose own files may go now.
    fn forget(&mut self, token: u64) -> Vec<Item> {
        self.end(token).map_or_else(Vec::new, |r| r.items.into_iter().map(|(_, item)| item).collect())
    }

    /// Moves an image before another one, or to the end.
    fn reorder(&mut self, id: u64, before: Option<u64>) {
        if before == Some(id) {
            return;
        }
        let Some(from) = self.items.iter().position(|i| i.id == id) else {
            return;
        };
        let item = self.items.remove(from);
        let to = before.and_then(|b| self.items.iter().position(|i| i.id == b)).unwrap_or(self.items.len());
        self.items.insert(to, item);
    }

    /// The entries whose files must stay: those on the shelf and those that can still be put back.
    fn held(&self) -> Vec<EntryId> {
        let removed = self.removed.iter().flat_map(|r| r.items.iter().map(|(_, item)| item));
        self.items.iter().chain(removed).filter_map(|i| i.entry.clone()).collect()
    }

    /// Drops the images of deleted entries for good, and answers them with how many of them were
    /// on the shelf.
    fn drop_entries(&mut self, ids: &[EntryId]) -> (Vec<Item>, usize) {
        let gone = |item: &Item| item.entry.as_ref().is_some_and(|entry| ids.contains(entry));
        let mut dropped: Vec<Item> = self.items.extract_if(.., |item| gone(item)).collect();
        let shown = dropped.len();
        for removed in &mut self.removed {
            dropped.extend(removed.items.extract_if(.., |(_, item)| gone(item)).map(|(_, item)| item));
        }
        (dropped, shown)
    }
}

/// Deletes what the shelf itself wrote for `items`: their files in `dir` and their thumbnails. A
/// file of the history or of the user is never touched, whatever the item says.
fn discard(dir: &Path, items: &[Item]) {
    for item in items {
        let own = item.own.then_some(&item.file);
        for file in own.into_iter().chain(&item.thumbnail).filter(|f| f.starts_with(dir)) {
            let _ = std::fs::remove_file(file);
        }
    }
}

/// Copies `file` into `folder` as `stem` with its own extension, under a free name.
fn save_one(folder: &Path, stem: &str, file: &Path) -> std::io::Result<PathBuf> {
    output::copy_named(folder, stem, &extension(file), file)
}

fn extension(file: &Path) -> String {
    file.extension().map_or_else(|| "png".into(), |e| e.to_string_lossy().into_owned())
}

fn stem(file: &Path) -> String {
    file.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

// ---------------------------------------------------------------------------------- the state

#[derive(Default)]
struct State {
    contents: Contents,
    open: bool,
    collapsed: bool,
    /// A point on the screen the shelf stands on, once it is chosen.
    anchor: Option<(f64, f64)>,
    /// How far the glass stands under the top of the work area.
    top: Option<f64>,
    /// The glass's size and corner radius, as the page measured it.
    size: Option<(f64, f64, f64)>,
    /// Where the window was put last.
    frame: Option<LogicalRect>,
    /// The pointer and the window's frame when the user took the shelf by its header.
    grab: Option<(LogicalPoint, LogicalRect)>,
    /// The user was told that the images are kept nowhere else.
    warned: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

struct Held(MutexGuard<'static, Option<State>>);

impl std::ops::Deref for Held {
    type Target = State;
    fn deref(&self) -> &State {
        self.0.as_ref().expect("the state is made with the guard")
    }
}

impl std::ops::DerefMut for Held {
    fn deref_mut(&mut self) -> &mut State {
        self.0.get_or_insert_with(State::default)
    }
}

/// The shelf's state. It is never held while something waits for the main thread.
fn state() -> Held {
    let mut guard = STATE.lock().unwrap_or_else(|p| p.into_inner());
    guard.get_or_insert_with(State::default);
    Held(guard)
}

/// The shelf's own folder.
fn dir(app: &AppHandle) -> CommandResult<PathBuf> {
    let dir = crate::paths::data_dir(app).map_err(|e| CommandError::internal(e.to_string()))?.join("shelf");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Empties the shelf's own folder: a shelf never outlives the run that opened it. At start, for
/// what a crash left, and at exit. What was dragged out stays its day ([`DRAG_KEEP`]), because the
/// app it was dropped on may hold nothing but its path.
pub fn clear_files(app: &AppHandle) {
    if let Ok(data) = crate::paths::data_dir(app) {
        clear(&data.join("shelf"));
    }
}

fn clear(shelf: &Path) {
    for file in std::fs::read_dir(shelf).into_iter().flatten().flatten().filter(|f| f.file_name() != DRAGS) {
        let _ = std::fs::remove_file(file.path());
    }
    // The thumbnails are Glimpsfy's own files in a folder of their own, which `remove_file` leaves.
    let _ = std::fs::remove_dir_all(shelf.join(THUMBS));
    sweep_drags(&shelf.join(DRAGS));
}

/// The entries the history's retention must leave alone.
pub fn held_entries() -> Vec<EntryId> {
    state().contents.held()
}

// ---------------------------------------------------------------------------------- captures

/// A finished capture's image, as `output.rs` delivered it.
pub struct Incoming<'a> {
    pub origin: &'a Origin,
    pub size: (u32, u32),
    /// The file the user saved.
    pub saved: Option<PathBuf>,
    /// The PNG the history takes over from the inbox.
    pub inbox: Option<PathBuf>,
    /// The PNG of a copy that left no file (the history is off).
    pub png: Option<Arc<Vec<u8>>>,
    /// The delivery goes to the history too.
    pub recorded: bool,
}

/// Puts a finished capture on the shelf when it is open, or when Settings › Output opens it by
/// itself, and says whether it did: the capture then gets no toast. The editor's images belong to
/// no capture and never come here, and a full shelf leaves the capture to its toast.
pub fn take_in(app: &AppHandle, incoming: Incoming<'_>) -> bool {
    let origin = incoming.origin;
    if origin.capture_id.0 == 0 {
        return false;
    }
    let always = app.state::<AppState>().settings.get().output.shelf_always;
    let display = origin.display.as_ref().map(|d| d.id);
    let (id, was_open) = {
        let mut state = state();
        if !state.open && !always {
            return false;
        }
        let Some(id) = state.contents.reserve((origin.capture_id.0, display.map(|d| d.0)), incoming.size) else {
            return false;
        };
        (id, state.open)
    };
    let app = app.clone();
    let origin = origin.clone();
    let Incoming { size, saved, inbox, png, recorded, .. } = incoming;
    std::thread::spawn(move || {
        if !was_open {
            open(&app, display);
        }
        if recorded && history::records(&app) {
            // `recorded` fills the place once the history has its entry.
            let until = std::time::Instant::now() + HISTORY_WAIT;
            while std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(100));
                if !waits(id) {
                    return;
                }
            }
        }
        let found = file_of(&app, &origin, size, saved, inbox, png);
        fill(&app, id, found);
    });
    true
}

/// Whether the image still waits for its file.
fn waits(id: u64) -> bool {
    state().contents.items.iter().any(|i| i.id == id && !i.ready)
}

/// The image's file and whether the shelf wrote it: the saved file, or the PNG written into the
/// shelf's own folder.
fn file_of(
    app: &AppHandle,
    origin: &Origin,
    size: (u32, u32),
    saved: Option<PathBuf>,
    inbox: Option<PathBuf>,
    png: Option<Arc<Vec<u8>>>,
) -> CommandResult<Source> {
    if let Some(file) = saved.filter(|f| f.is_file()) {
        return Ok(Source { entry: None, name: stem(&file), file, own: false });
    }
    let png = match (png, inbox) {
        (Some(png), _) => png,
        (None, Some(inbox)) => Arc::new(std::fs::read(inbox)?),
        (None, None) => return Err(CommandError::not_found("the capture's file")),
    };
    let file = output::write_png_named(app, &dir(app)?, origin, size, &png)?;
    Ok(Source { entry: None, name: stem(&file), file, own: true })
}

/// Where an image of the shelf comes from.
struct Source {
    entry: Option<EntryId>,
    file: PathBuf,
    own: bool,
    name: String,
}

/// The history recorded a capture's image: the place that waits for it takes the entry.
pub fn recorded(app: &AppHandle, capture: CaptureId, display: Option<u32>, entry: &Entry) {
    let waiting =
        state().contents.items.iter().find(|i| !i.ready && i.capture == (capture.0, display)).map(|item| item.id);
    let Some(id) = waiting else { return };
    let (app, entry) = (app.clone(), entry.clone());
    std::thread::spawn(move || {
        let source = source_of_entry(&app, &entry);
        fill(&app, id, source);
    });
}

fn source_of_entry(app: &AppHandle, entry: &Entry) -> CommandResult<Source> {
    let file =
        entry.media_path().filter(|p| p.is_file()).ok_or_else(|| CommandError::not_found("the capture's file"))?;
    Ok(Source {
        entry: Some(entry.id.clone()),
        file: file.to_path_buf(),
        own: false,
        name: history::file_stem_of(app, entry),
    })
}

/// Gives a waiting image its file and shows it, or gives the place up when there is no file.
fn fill(app: &AppHandle, id: u64, source: CommandResult<Source>) {
    let source = match source {
        Ok(source) => source,
        Err(error) => {
            trace::log(format!("[glimpsfy] shelf: a capture has no file: {}", error.message));
            state().contents.items.retain(|i| i.id != id || i.ready);
            windows::toast_failed_act(app, FailedAct::Shelf, &error);
            return changed(app);
        }
    };
    let thumbnail = thumbnail(app, &source.file);
    let own = source.own;
    let (left, warn) = {
        let mut state = state();
        // The place is gone when its image was deleted from the history meanwhile.
        match state.contents.items.iter_mut().find(|i| i.id == id && !i.ready) {
            Some(item) => {
                item.entry = source.entry;
                item.file = source.file;
                item.own = own;
                item.name = source.name;
                item.thumbnail = thumbnail;
                item.ready = true;
                let warn = own && !state.warned;
                state.warned |= warn;
                (None, warn)
            }
            None => {
                let left = Item {
                    id,
                    capture: (0, None),
                    entry: None,
                    file: source.file,
                    own,
                    name: String::new(),
                    size: (0, 0),
                    thumbnail,
                    saved: None,
                    ready: false,
                };
                (Some(left), false)
            }
        }
    };
    if let (Some(left), Ok(dir)) = (left, dir(app)) {
        discard(&dir, &[left]);
        return;
    }
    changed(app);
    if warn {
        windows::toast(app, None, Toast::new(ToastKind::ShelfTemporary));
    }
}

/// The small picture the panel and a drag show, in the shelf's own folder.
fn thumbnail(app: &AppHandle, file: &Path) -> Option<PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let made = history::thumbnail_of(file).inspect_err(|e| trace::log(format!("[glimpsfy] shelf: no thumbnail: {e}")));
    let made = made.ok()?;
    let extension = match made.format {
        glimpsfy_history::thumbnail::ThumbnailFormat::Jpeg => "jpg",
        glimpsfy_history::thumbnail::ThumbnailFormat::Png => "png",
    };
    let folder = dir(app).ok()?.join(THUMBS);
    std::fs::create_dir_all(&folder).ok()?;
    let path = folder.join(format!("{}.{extension}", NEXT.fetch_add(1, Ordering::SeqCst)));
    std::fs::write(&path, made.bytes).ok()?;
    Some(path)
}

/// Puts the capture a toast reports on the shelf and opens it (the toast's plus button). Not on
/// the main thread, since the history may still be recording the capture.
pub fn add(app: &AppHandle, capture: CaptureId, display: Option<DisplayId>) -> CommandResult<()> {
    let recent =
        output::recent(capture, display).ok_or_else(|| CommandError::not_found(format!("capture #{}", capture.0)))?;
    let key = (capture.0, display.map(|d| d.0));
    let reserved = {
        let mut state = state();
        state.collapsed = false;
        let known = state.contents.items.iter().any(|i| i.capture == key);
        (!known).then(|| state.contents.reserve(key, recent.size))
    };
    let reserved = reserved.map(|place| place.ok_or_else(|| full(app))).transpose()?;
    open(app, display);
    let Some(id) = reserved else { return Ok(()) };
    let entry = history::records(app)
        .then(|| history::entry_of_capture(key, Duration::from_secs(3)))
        .flatten()
        .and_then(|entry| history::store(app).ok()?.get(&entry).ok());
    let source = match entry {
        Some(entry) => source_of_entry(app, &entry),
        None => file_of(app, &recent.origin, recent.size, recent.saved_path, recent.file, recent.png),
    };
    fill(app, id, source);
    Ok(())
}

/// Puts a screenshot of the history on the shelf and opens it. One that is there already stays
/// where it is.
pub fn add_entry(app: &AppHandle, id: EntryId) -> CommandResult<()> {
    let entry = history::store(app)?.get(&id)?;
    if entry.kind != EntryKind::Screenshot {
        return Err(CommandError::invalid("the shelf holds screenshots only"));
    }
    let source = source_of_entry(app, &entry)?;
    let size = entry.size.map_or((0, 0), |s| (s.width, s.height));
    let reserved = {
        let mut state = state();
        state.collapsed = false;
        let known = state.contents.items.iter().any(|i| i.entry.as_ref() == Some(&id));
        (!known).then(|| state.contents.reserve((0, None), size))
    };
    let reserved = reserved.map(|place| place.ok_or_else(|| full(app))).transpose()?;
    open(app, None);
    if let Some(place) = reserved {
        fill(app, place, Ok(source));
    }
    Ok(())
}

/// Says that the shelf is full. The answer is `cancelled`, because the user was told.
fn full(app: &AppHandle) -> CommandError {
    let mut toast = Toast::new(ToastKind::ShelfFull);
    toast.shelf = Some(ShelfToast { count: MAX as u32, ..Default::default() });
    windows::toast(app, None, toast);
    CommandError::new(ErrorCode::Cancelled, "the shelf is full")
}

/// Entries left the history. Those on the shelf leave it too, and the user is told: the retention
/// never removes them, so the user did.
pub fn entries_removed(app: &AppHandle, ids: &[EntryId]) {
    let (dropped, gone) = state().contents.drop_entries(ids);
    // The small picture of a deleted capture does not stay behind.
    if let (false, Ok(dir)) = (dropped.is_empty(), dir(app)) {
        discard(&dir, &dropped);
    }
    if gone > 0 {
        changed(app);
        tell_gone(app, gone);
    }
}

fn tell_gone(app: &AppHandle, count: usize) {
    let mut toast = Toast::new(ToastKind::ShelfGone);
    toast.shelf = Some(ShelfToast { count: count as u32, ..Default::default() });
    windows::toast(app, None, toast);
}

// ------------------------------------------------------------------------------------ the view

/// What the page shows.
pub fn view(app: &AppHandle) -> ShelfView {
    let output = app.state::<AppState>().settings.get().output;
    let history_on = output.history_retention != crate::settings::HistoryRetention::Off;
    let state = state();
    let area = state.anchor;
    let items: Vec<ShelfItem> = state
        .contents
        .items
        .iter()
        .filter(|i| i.ready)
        .map(|i| ShelfItem {
            id: i.id,
            width: i.size.0,
            height: i.size.1,
            name: i.name.clone(),
            in_history: i.entry.is_some(),
        })
        .collect();
    let (open, collapsed, full) = (state.open, state.collapsed, state.contents.items.len() >= MAX);
    drop(state);
    let max_height = (work_area(app, area).height / 2.0).round();
    ShelfView { open, collapsed, items, history_on, full, max_height, side: output.shelf_side }
}

fn changed(app: &AppHandle) {
    if app.get_webview_window(LABEL).is_some() {
        let _ = app.emit_to(EventTarget::webview_window(LABEL), CHANGED, view(app));
    }
}

/// The thumbnail of an image as bytes.
pub fn image(id: u64) -> CommandResult<Vec<u8>> {
    let file = {
        let state = state();
        let item = state.contents.items.iter().find(|i| i.id == id && i.ready);
        let item = item.ok_or_else(|| CommandError::not_found(format!("shelf image {id}")))?;
        item.thumbnail.clone().unwrap_or_else(|| item.file.clone())
    };
    Ok(std::fs::read(file)?)
}

// ----------------------------------------------------------------------------------- the panel

fn window(app: &AppHandle) -> Option<WebviewWindow> {
    static BUILDING: Mutex<()> = Mutex::new(());
    // Two captures at once must not both make the window.
    let _one = BUILDING.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(window) = app.get_webview_window(LABEL) {
        return Some(window);
    }
    let window = windows::build_panel(app, LABEL, "Glimpsfy")
        .inspect_err(|error| trace::log(format!("[glimpsfy] shelf: {error}")))
        .ok()?;
    #[cfg(target_os = "macos")]
    {
        let panel = window.clone();
        crate::macos::on_main(app, move |mtm| crate::macos::shelf::setup(&panel, mtm));
    }
    #[cfg(not(target_os = "macos"))]
    crate::desktop::setup_shelf(&window);
    Some(window)
}

/// Makes the hidden window. A recording lists the windows it leaves out when it begins, so a
/// shelf that first opens during one would be in the film. Not on the main thread.
pub fn prepare(app: &AppHandle) {
    let _ = window(app);
}

/// Opens the shelf from a menu, folded out and even when it is empty. Not on the main thread.
pub fn bring(app: &AppHandle) {
    state().collapsed = false;
    open(app, None);
}

/// Opens the shelf on the display it was last left on, or on `display`. Not on the main thread.
fn open(app: &AppHandle, display: Option<DisplayId>) {
    let kept = app.state::<AppState>().settings.get().output.shelf_display.map(DisplayId);
    let displays = app.state::<AppState>().backend.displays().unwrap_or_default();
    let centre = [kept, display].into_iter().flatten().find_map(|id| {
        let frame = displays.iter().find(|d| d.id == id)?.frame;
        Some((frame.x + frame.width / 2.0, frame.y + frame.height / 2.0))
    });
    {
        let mut state = state();
        if !state.open {
            state.open = true;
            state.anchor = centre;
        }
    }
    let _ = window(app);
    changed(app);
    // A page that is already there keeps its last size until it measures itself again; a new one
    // brings the window in with its first `fit`.
    place(app);
}

fn work_area(app: &AppHandle, anchor: Option<(f64, f64)>) -> LogicalRect {
    crate::pins::work_area(app, anchor)
}

/// Puts the window where the shelf belongs, and shows it. Not on the main thread.
fn place(app: &AppHandle) {
    let (anchor, top, size, grabbed) = {
        let state = state();
        let Some(size) = state.size.filter(|_| state.open) else { return };
        (state.anchor, state.top, size, state.grab.and(state.frame))
    };
    let (width, height, radius) = size;
    let area = work_area(app, anchor);
    let side = app.state::<AppState>().settings.get().output.shelf_side;
    let (x, y) = match grabbed {
        // The user holds it: it changes its size in the hand.
        Some(frame) => (frame.x + MARGIN, frame.y + MARGIN),
        None => {
            let x = match side {
                ShelfSide::Left => area.x + EDGE,
                ShelfSide::Right => area.x + area.width - EDGE - width,
            };
            let lowest = (area.height - EDGE - height).max(EDGE);
            (x, area.y + top.unwrap_or(EDGE).clamp(EDGE, lowest))
        }
    };
    let frame =
        LogicalRect { x: x - MARGIN, y: y - MARGIN, width: width + 2.0 * MARGIN, height: height + 2.0 * MARGIN };
    {
        let mut state = state();
        if !state.open {
            return;
        }
        state.frame = Some(frame);
        // The screen under the pointer was chosen once, and the shelf stays on it.
        state.anchor.get_or_insert((area.x + area.width / 2.0, area.y + area.height / 2.0));
    }
    show(app, frame, radius);
}

fn show(app: &AppHandle, frame: LogicalRect, radius: f64) {
    let Some(window) = app.get_webview_window(LABEL) else { return };
    #[cfg(target_os = "macos")]
    crate::macos::on_main(app, move |mtm| {
        // Closed while this waited for the main thread.
        if state().open {
            crate::macos::shelf::show(&window, frame, MARGIN, radius, mtm);
        }
    });
    #[cfg(not(target_os = "macos"))]
    {
        let _ = radius;
        crate::desktop::show_shelf(&window, frame);
    }
}

/// The page measured the glass.
pub fn fit(app: &AppHandle, width: f64, height: f64, radius: f64) -> CommandResult<()> {
    if ![width, height, radius].iter().all(|n| n.is_finite() && (0.0..10_000.0).contains(n))
        || width < 1.0
        || height < 1.0
    {
        return Err(CommandError::invalid("the shelf needs a size of at least one point"));
    }
    state().size = Some((width, height, radius));
    place(app);
    Ok(())
}

/// Folds the shelf into a thin tab at its edge, or opens it out again.
pub fn collapse(app: &AppHandle, collapsed: bool) {
    state().collapsed = collapsed;
    changed(app);
    if collapsed {
        release(app);
    }
}

/// Closes an empty shelf. One that holds images folds up, so nothing is lost by a close.
pub fn close(app: &AppHandle) {
    {
        let mut state = state();
        if !state.contents.items.is_empty() {
            drop(state);
            return collapse(app, true);
        }
        state.open = false;
        state.collapsed = false;
        state.warned = false;
        state.grab = None;
        state.anchor = None;
    }
    changed(app);
    if let Some(window) = app.get_webview_window(LABEL) {
        #[cfg(target_os = "macos")]
        crate::macos::on_main(app, move |mtm| crate::macos::shelf::hide(&window, mtm));
        #[cfg(not(target_os = "macos"))]
        crate::desktop::hide_shelf(&window);
    }
}

/// Gives the keyboard back to the app in front, when a click on the shelf took it.
pub fn release(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    if let Some(window) = app.get_webview_window(LABEL) {
        crate::macos::on_main(app, move |mtm| crate::macos::recording::resign_key(&window, mtm));
    }
    // Elsewhere a click makes the shelf the active window like any other, and the user's next
    // click leaves it.
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// The displays changed: an open shelf finds its place again.
pub fn displays_changed(app: &AppHandle) {
    if !state().open {
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        changed(&app);
        place(&app);
    });
}

fn pointer() -> Option<LogicalPoint> {
    #[cfg(target_os = "macos")]
    return Some(crate::macos::pointer());
    #[cfg(not(target_os = "macos"))]
    crate::desktop::pointer_if_known()
}

/// The user took the shelf by its header. `false` where the system does not tell where the
/// pointer is (Wayland): the page then lets the system move the window.
pub fn grab() -> bool {
    let Some(at) = pointer() else { return false };
    let mut state = state();
    state.grab = state.frame.map(|frame| (at, frame));
    state.grab.is_some()
}

/// The pointer moved with the shelf in it. The page asks at every frame; the core reads the
/// pointer itself, because the page's own coordinates do not hold across screens of two scales.
pub fn pull(app: &AppHandle) {
    let Some(at) = pointer() else { return };
    let (frame, radius) = {
        let mut state = state();
        let (Some((from, start)), Some(now), Some((_, _, radius))) = (state.grab, state.frame, state.size) else {
            return;
        };
        let frame = LogicalRect { x: start.x + at.x - from.x, y: start.y + at.y - from.y, ..now };
        state.frame = Some(frame);
        (frame, radius)
    };
    show(app, frame, radius);
}

/// The user let the shelf go: it stands at the nearer edge of the screen it is on, and both are
/// remembered.
pub fn settle(app: &AppHandle) {
    let frame = {
        let mut state = state();
        if state.grab.take().is_none() {
            return;
        }
        state.frame
    };
    let Some(frame) = frame else { return };
    let centre = (frame.x + frame.width / 2.0, frame.y + frame.height / 2.0);
    let area = work_area(app, Some(centre));
    let side = if centre.0 < area.x + area.width / 2.0 { ShelfSide::Left } else { ShelfSide::Right };
    let middle = LogicalPoint { x: area.x + area.width / 2.0, y: area.y + area.height / 2.0 };
    {
        let mut state = state();
        state.anchor = Some((middle.x, middle.y));
        state.top = Some(frame.y + MARGIN - area.y);
    }
    let app_state = app.state::<AppState>();
    let displays = app_state.backend.displays().unwrap_or_default();
    let display = displays.iter().find(|d| d.frame.contains(middle)).map(|d| d.id.0);
    let output = app_state.settings.get().output;
    if output.shelf_side != side || output.shelf_display != display {
        let saved = app_state.settings.update(|settings| {
            settings.output.shelf_side = side;
            settings.output.shelf_display = display;
        });
        match saved {
            Ok((saved, _)) => {
                let _ = app.emit(crate::events::SETTINGS_CHANGED, saved);
            }
            Err(error) => trace::log(format!("[glimpsfy] shelf: its place was not saved: {error}")),
        }
    }
    changed(app);
    place(app);
}

// --------------------------------------------------------------------------------- the actions

/// An image whose file is there now.
struct Ready {
    item: Item,
    file: PathBuf,
}

/// The images named by `ids` (all of them when it is empty) with their files as they are now. An
/// image whose file is gone leaves the shelf, and the user is told.
fn ready(app: &AppHandle, ids: &[u64]) -> CommandResult<Vec<Ready>> {
    let items = state().contents.pick(ids);
    let store = history::store(app).ok();
    let mut found = Vec::with_capacity(items.len());
    let mut gone = Vec::new();
    for item in items {
        let file = match &item.entry {
            // An edit of the entry since then has a file of its own.
            Some(entry) => store
                .as_ref()
                .and_then(|store| store.get(entry).ok())
                .and_then(|entry| entry.media_path().map(Path::to_path_buf)),
            None => Some(item.file.clone()),
        };
        match file.filter(|f| f.is_file()) {
            Some(file) => found.push(Ready { item, file }),
            None => gone.push(item),
        }
    }
    if !gone.is_empty() {
        let ids: Vec<u64> = gone.iter().map(|i| i.id).collect();
        let _ = state().contents.take(&ids);
        if let Ok(dir) = dir(app) {
            discard(&dir, &gone);
        }
        changed(app);
        tell_gone(app, gone.len());
    }
    if found.is_empty() {
        return Err(CommandError::new(ErrorCode::Cancelled, "the shelf holds none of these images"));
    }
    Ok(found)
}

/// The images' files for the clipboard or another app, which may read them after the shelf is
/// empty: a file the shelf wrote is copied into the inbox, where it stays for a day.
pub fn lasting_files(app: &AppHandle, ids: &[u64]) -> CommandResult<Vec<PathBuf>> {
    ready(app, ids)?.iter().map(|ready| lasting(app, ready)).collect()
}

fn lasting(app: &AppHandle, ready: &Ready) -> CommandResult<PathBuf> {
    if !ready.item.own {
        return Ok(ready.file.clone());
    }
    let inbox = output::inbox_dir(app)
        .ok_or_else(|| CommandError::new(ErrorCode::Io, "the history inbox folder could not be made"))?;
    Ok(save_one(&inbox, &ready.item.name, &ready.file)?)
}

/// Copies images: one as its picture, several as their files, which is how a file manager copies
/// them and what apps that take many pastes read.
pub fn copy(app: &AppHandle, ids: &[u64]) -> CommandResult<()> {
    let files = lasting_files(app, ids)?;
    copy_images(&files)?;
    release(app);
    Ok(())
}

/// Puts one image on the clipboard as its picture, and several as files.
pub fn copy_images(files: &[PathBuf]) -> CommandResult<()> {
    if let [one] = files {
        return match extension(one).to_ascii_lowercase().as_str() {
            "png" => history::copy_to_clipboard(history::Clipboard::Png(&std::fs::read(one)?)),
            "jpg" | "jpeg" => history::copy_to_clipboard(history::Clipboard::Jpeg(&std::fs::read(one)?)),
            _ => history::copy_to_clipboard(history::Clipboard::File(one)),
        };
    }
    copy_as_files(files)
}

/// Puts files on the clipboard in their order.
pub fn copy_as_files(files: &[PathBuf]) -> CommandResult<()> {
    #[cfg(target_os = "macos")]
    let copied = crate::macos::recording::copy_files(files);
    #[cfg(not(target_os = "macos"))]
    let copied = crate::desktop::copy_files(files);
    copied.map_err(|reason| CommandError::new(ErrorCode::Io, reason))
}

/// Saves images the way every save goes (`output::deliver`): the format, the scale, the name and
/// the folder of Settings › Output, the default folder when that one cannot be written, and never
/// over a file. An image that is saved there already is left as it is. One toast tells of all of
/// them, and an image that failed stays unsaved for the next try.
pub fn save(app: &AppHandle, ids: &[u64]) -> CommandResult<()> {
    let images = ready(app, ids)?;
    let folder = app.state::<AppState>().settings.get().output.save_folder;
    let (mut paths, mut fallback, mut failure) = (Vec::with_capacity(images.len()), None, None);
    // One at a time, so no more than one image is in memory.
    for image in &images {
        if !image.item.own && image.file.parent() == Some(folder.as_path()) {
            paths.push(image.file.clone());
            continue;
        }
        if let Some(saved) =
            image.item.saved.as_ref().filter(|s| s.from == image.file && s.folder == folder && s.path.is_file())
        {
            paths.push(saved.path.clone());
            continue;
        }
        match save_one_image(app, image) {
            Ok((path, from)) => {
                let saved = Saved { from: image.file.clone(), folder: folder.clone(), path: path.clone() };
                if let Some(item) = state().contents.items.iter_mut().find(|i| i.id == image.item.id) {
                    item.saved = Some(saved);
                }
                fallback = fallback.or(from);
                paths.push(path);
            }
            // The folders fail for the next image too.
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    if let Some(first) = paths.first() {
        let mut toast = Toast::new(ToastKind::ShelfSaved);
        toast.shelf = Some(ShelfToast { count: paths.len() as u32, ..Default::default() });
        toast.folder = first.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        toast.path = Some(first.to_string_lossy().into_owned());
        toast.fallback_from = fallback;
        windows::toast(app, None, toast);
    }
    match failure {
        Some(error) => Err(error),
        None => {
            release(app);
            Ok(())
        }
    }
}

/// Saves one image and answers its file and the folder that could not take it. It belongs to no
/// capture any more, and the history has it already or was off, so nothing else is reported.
fn save_one_image(app: &AppHandle, image: &Ready) -> CommandResult<(PathBuf, Option<String>)> {
    let entry = image.item.entry.as_ref().and_then(|id| history::store(app).ok()?.get(id).ok());
    let frame = output::read_image(&image.file, entry.as_ref().and_then(|e| e.scale))?;
    let mut origin = Origin::unknown(CaptureId(0));
    if let Some(entry) = entry {
        origin.taken_at = UNIX_EPOCH + Duration::from_millis(entry.created_at_ms.max(0) as u64);
        origin.app_name = entry.source.app_name;
        origin.window_title = entry.source.window_title;
    }
    let quiet = Report { toast: false, handoff: false };
    let done = output::deliver_reported(app, frame, origin, OutputAction::Save, quiet)?;
    let path = done.path.ok_or_else(|| CommandError::internal("the save answered no file"))?;
    Ok((path.into(), done.fallback_from))
}

/// Takes images off the shelf. With `told`, or when an image exists nowhere else, a toast says so
/// and offers to put them back.
pub fn remove(app: &AppHandle, ids: &[u64], told: bool) -> CommandResult<()> {
    let dir = dir(app)?;
    let (token, count, temporary, kept, all) = {
        let mut state = state();
        let Some(token) = state.contents.remove(ids) else { return Ok(()) };
        let items: Vec<&Item> =
            state.contents.removed.iter().filter(|r| r.token == token).flat_map(|r| &r.items).map(|(_, i)| i).collect();
        let temporary = items.iter().any(|i| i.own);
        let kept = items.iter().all(|i| i.entry.is_some());
        let count = items.len() as u32;
        let all = state.contents.items.is_empty();
        if all {
            state.warned = false;
        }
        (token, count, temporary, kept, all)
    };
    changed(app);
    if told || temporary {
        let mut toast = Toast::new(ToastKind::ShelfEmptied);
        toast.shelf = Some(ShelfToast { count, all: all && told, temporary, in_history: kept, token: Some(token) });
        windows::toast(app, None, toast);
    }
    std::thread::spawn(move || {
        std::thread::sleep(UNDO);
        let gone = state().contents.forget(token);
        discard(&dir, &gone);
    });
    if told {
        release(app);
    }
    Ok(())
}

/// Puts back what a removal took off (the toast's Undo). Too late, it does nothing.
pub fn restore(app: &AppHandle, token: u64) -> bool {
    let (restored, open) = {
        let mut state = state();
        (state.contents.restore(token), state.open)
    };
    if restored {
        if open {
            changed(app);
        } else {
            self::open(app, None);
        }
    }
    restored
}

pub fn reorder(app: &AppHandle, id: u64, before: Option<u64>) {
    state().contents.reorder(id, before);
    changed(app);
}

/// Starts dragging images out of the shelf's window: one as its own file, several as copies whose
/// names begin with their numbers, so they keep the shelf's order wherever they land.
pub fn drag_out(app: &AppHandle, window: &WebviewWindow, ids: &[u64]) -> CommandResult<()> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let images = ready(app, ids)?;
    let files = if images.len() == 1 {
        vec![lasting(app, &images[0])?]
    } else {
        let drags = dir(app)?.join(DRAGS);
        sweep_drags(&drags);
        let folder = drags.join(format!("{}-{}", since_epoch(), NEXT.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&folder)?;
        number(&folder, images.iter().map(|i| (i.item.name.as_str(), i.file.as_path())))?
    };
    let pictures: Vec<PathBuf> =
        images.iter().map(|i| i.item.thumbnail.clone().unwrap_or_else(|| i.file.clone())).collect();
    let fit = |(width, height): (u32, u32)| {
        let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
        let scale = (DRAG_SIZE.0 / width).min(DRAG_SIZE.1 / height);
        ((width * scale).max(24.0), (height * scale).max(24.0))
    };
    let size = if images.len() == 1 { fit(images[0].item.size) } else { DRAG_SIZE };
    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        let window = window.clone();
        crate::macos::on_main(app, move |mtm| {
            let _ = tx.send(crate::macos::drag_out(&window, &files, &pictures, size, true, mtm));
        });
        rx.recv_timeout(Duration::from_secs(2))
            .map_err(|_| CommandError::internal("the drag did not start in time"))?
            .map_err(CommandError::internal)
    }
    #[cfg(not(target_os = "macos"))]
    {
        if !crate::desktop::describe().capabilities.drag_out {
            return Err(CommandError::not_implemented("dragging captures out on this platform"));
        }
        crate::desktop::drag_out(window, &files, &pictures[0], size).map_err(CommandError::internal)
    }
}

/// The picture under the pointer, in points.
const DRAG_SIZE: (f64, f64) = (168.0, 112.0);

/// Copies files into `folder` with their numbers in front of their names, in their order. The
/// numbers have as many digits as the last one, so ten files sort like four.
fn number<'a>(
    folder: &Path,
    files: impl ExactSizeIterator<Item = (&'a str, &'a Path)>,
) -> std::io::Result<Vec<PathBuf>> {
    let digits = files.len().to_string().len();
    files
        .enumerate()
        .map(|(index, (name, file))| save_one(folder, &format!("{:0digits$} {name}", index + 1), file))
        .collect()
}

/// Deletes the copies of drags that ended long ago.
/// Milliseconds since the Unix epoch: the folders of an earlier run are still there.
fn since_epoch() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()
}

fn sweep_drags(dir: &Path) {
    for folder in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let age = folder.metadata().and_then(|m| m.modified()).ok().and_then(|at| at.elapsed().ok());
        if age.is_some_and(|age| age > DRAG_KEEP) {
            let _ = std::fs::remove_dir_all(folder.path());
        }
    }
}

/// The entries the history window should combine, until its page takes them.
static COMBINE: Mutex<Option<Vec<EntryId>>> = Mutex::new(None);

/// Opens the history window's Combine sheet on images, in the shelf's order. It works on history
/// entries, so an image that has none cannot take part.
pub fn combine(app: &AppHandle, ids: &[u64]) -> CommandResult<()> {
    let images = ready(app, ids)?;
    let entries: Vec<EntryId> = images.iter().filter_map(|i| i.item.entry.clone()).collect();
    if entries.len() < 2 || entries.len() != images.len() {
        return Err(CommandError::invalid("Combine needs two captures of the history or more"));
    }
    *COMBINE.lock().unwrap_or_else(|p| p.into_inner()) = Some(entries);
    let handle = app.clone();
    app.run_on_main_thread(move || {
        windows::open(&handle, WindowKind::History);
        let target = EventTarget::webview_window(WindowKind::History.label());
        let _ = handle.emit_to(target, COMBINE_REQUESTED, ());
    })
    .map_err(|e| CommandError::internal(e.to_string()))
}

pub fn take_combine() -> Option<Vec<EntryId>> {
    COMBINE.lock().unwrap_or_else(|p| p.into_inner()).take()
}

// -------------------------------------------------------------------------------------- tests

/// What a mistake here would destroy for good: a file of the history or of the user.
#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use glimpsfy_history::{
        EntryKind, HistoryPaths, HistoryStore, NewEntry, OwnFile, Retention, SweepOptions, SystemTrash,
    };

    use super::*;

    fn item(contents: &mut Contents, entry: Option<EntryId>, file: &Path, own: bool) -> u64 {
        let id = contents.reserve((1, None), (1, 1)).unwrap();
        let item = contents.items.last_mut().unwrap();
        (item.entry, item.file, item.own, item.ready) = (entry, file.to_path_buf(), own, true);
        id
    }

    #[test]
    fn emptying_the_shelf_deletes_only_the_files_it_wrote() {
        let root = tempfile::tempdir().unwrap();
        let shelf = root.path().join("shelf");
        let others = root.path().join("captures");
        std::fs::create_dir_all(&shelf).unwrap();
        std::fs::create_dir_all(&others).unwrap();
        let (history, saved, own) = (others.join("a.png"), others.join("b.png"), shelf.join("c.png"));
        for file in [&history, &saved, &own] {
            std::fs::write(file, b"png").unwrap();
        }
        let mut contents = Contents::default();
        item(&mut contents, Some(EntryId("a".into())), &history, false);
        item(&mut contents, None, &saved, false);
        item(&mut contents, None, &own, true);
        // A wrong mark on a file outside the shelf's folder must not cost the user the file.
        item(&mut contents, None, &saved, true);

        let token = contents.remove(&[]).unwrap();
        // Another removal meanwhile leaves the first one's undo as it was.
        let later = item(&mut contents, None, &saved, false);
        let second = contents.remove(&[later]).unwrap();
        discard(&shelf, &contents.forget(second));
        assert!(own.is_file(), "the undo still needs the file");
        assert!(contents.restore(token));
        assert_eq!(contents.items.len(), 4);
        assert!(contents.forget(token).is_empty(), "what was put back is not deleted when the undo ends");

        let token = contents.remove(&[]).unwrap();
        discard(&shelf, &contents.forget(token));
        assert!(!own.exists());
        assert!(history.is_file() && saved.is_file());
    }

    #[test]
    fn the_sweeps_leave_shelved_files_alone() {
        let root = tempfile::tempdir().unwrap();
        let store = HistoryStore::open(HistoryPaths::new(root.path().join("history")), Arc::new(SystemTrash)).unwrap();
        let add = |name: &str| {
            let new = NewEntry {
                kind: Some(EntryKind::Screenshot),
                name: name.into(),
                created_at_ms: 1,
                ..Default::default()
            };
            store.add(new, OwnFile::Bytes { bytes: b"png", extension: "png" }).unwrap()
        };
        let (shelved, removed, other) = (add("shelved"), add("removed"), add("other"));
        let mut contents = Contents::default();
        item(&mut contents, Some(shelved.id.clone()), shelved.media_path().unwrap(), false);
        let taken = item(&mut contents, Some(removed.id.clone()), removed.media_path().unwrap(), false);
        let token = contents.remove(&[taken]).unwrap();

        let year = 365 * 24 * 60 * 60 * 1000;
        let sweep = |contents: &Contents| {
            store.sweep_except(year, Retention::Days7, SweepOptions::default(), &contents.held()).unwrap();
        };
        sweep(&contents);
        assert!(shelved.media_path().unwrap().is_file());
        assert!(removed.media_path().unwrap().is_file(), "it can still be put back");
        assert!(!other.media_path().unwrap().exists());
        contents.forget(token);
        sweep(&contents);
        assert!(shelved.media_path().unwrap().is_file());
        assert!(!removed.media_path().unwrap().exists());

        // The inbox's sweep a week later: the shelf's folder lies beside the inbox, not in it.
        let (inbox, shelf) = (root.path().join("history-inbox"), root.path().join("shelf"));
        std::fs::create_dir_all(&inbox).unwrap();
        std::fs::create_dir_all(&shelf).unwrap();
        let (own, stale) = (shelf.join("own.png"), inbox.join("stale.png"));
        std::fs::write(&own, b"png").unwrap();
        std::fs::write(&stale, b"png").unwrap();
        output::sweep_inbox(&inbox, SystemTime::now() + Duration::from_secs(7 * 24 * 60 * 60));
        assert!(own.is_file() && !stale.exists());
    }

    #[test]
    fn saving_and_numbering_never_replace_a_file() {
        let root = tempfile::tempdir().unwrap();
        let source = root.path().join("source.png");
        std::fs::write(&source, b"new").unwrap();
        let folder = root.path().join("saved");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("Capture.png"), b"the user's").unwrap();

        let first = save_one(&folder, "Capture", &source).unwrap();
        let second = save_one(&folder, "Capture", &source).unwrap();
        assert_ne!(first, second);
        assert_eq!(std::fs::read(folder.join("Capture.png")).unwrap(), b"the user's");
        assert_eq!(std::fs::read(second).unwrap(), b"new");

        let names = ["b", "a", "b"].map(|name| (name, source.as_path()));
        let numbered = number(&folder, names.into_iter()).unwrap();
        let names: Vec<_> = numbered.iter().map(|f| f.file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(names, ["1 b.png", "2 a.png", "3 b.png"]);
    }
}
