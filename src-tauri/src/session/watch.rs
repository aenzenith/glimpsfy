//! The area watch: the user picks an area and says what they wait for (a text appears, the area
//! changes, the movement stops), and Glimpsfy tells them when it happens, and keeps the moment
//! when they want it.
//!
//! - **Start.** `capture_watch_start` with the overlay's selection and the card's plan, which
//!   Settings keep for the next time. The menu, the panel's More list and the assignable shortcut
//!   open the overlay for it (`open`); W does the same inside the overlay.
//! - **What is looked at.** An area that lies in one window is bound to that window through a
//!   live view (`crate::live`), so other windows may cover it. Any other area is a part of the
//!   screen with whatever lies over it, captured by itself; the card says so.
//! - **The watch** runs on the `glimpsfy-watch` thread ([`engine`]), which asks the conditions
//!   ([`judge`]) at most once a second. No picture is taken while the screen is locked, and none
//!   is kept but the one of the moment. It ends once the condition holds, after [`LIMIT`], when
//!   its window closes, or when it is stopped; stopping it ends its capture at once.
//! - **The moment** goes to the history with the found text marked, or, while the history is off,
//!   stays in memory for the notice's Copy.
//!
//! One watch runs at a time. Every change of it reaches every window as `capture://watch`, the
//! menu bar icon is an eye while it runs, and its tag stands at the area ([`tag`]).

pub mod engine;
mod judge;
mod mark;
pub mod tag;
#[cfg(all(test, debug_assertions))]
mod tests;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use glimpsfy_capture::{DisplayId, Frame, LogicalRect};
use glimpsfy_history::{EntryId, TakenFrom};
use glimpsfy_ocr::Bounds;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::commands::capture::{CaptureId, CloseReason, Selection};
use crate::commands::error::{CommandError, CommandResult, ErrorCode};
use crate::live::system::{Rate, System};
use crate::live::{LiveSource, LiveView};
use crate::output::{self, Origin, OutputAction, Report};
use crate::settings::{WatchCondition, WatchPlan};
use crate::windows::{Toast, ToastKind};
use crate::{commands, events, retake, trace, tray, windows, AppState};

use engine::{Blind, End, Engine, Event, Eyes, Stop};
use judge::{ChangeWait, Judge, StillWait, TextWait};

/// A forgotten watch ends after this, as an interval series does.
const LIMIT: Duration = Duration::from_secs(12 * 60 * 60);
/// Frames per second of the window's stream: more than are looked at, so a look finds a new one.
const STREAM_FPS: u32 = 2;
/// A lock shorter than this is not worth a word.
const LOCK_TOLD_AFTER: Duration = Duration::from_secs(60);

/// To every window: a watch began, changed or ended. Payload: [`WatchState`].
pub const CHANGED: &str = "capture://watch";

/// The watch that runs, or an idle state.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchState {
    pub running: bool,
    pub condition: WatchCondition,
    /// The text waited for; empty for the other conditions.
    pub text: String,
    pub still_seconds: u32,
    /// The window's app, or the display's name.
    pub label: String,
    /// The area is bound to a window, and other windows may cover it.
    pub in_window: bool,
    pub started_at_ms: i64,
    /// Why the area cannot be looked at now.
    pub blind: Option<Blind>,
    /// The text is on the screen already and has to go first.
    pub text_is_there: bool,
}

/// What a watch's notice tells.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WatchNotice {
    pub what: WatchNews,
    pub condition: WatchCondition,
    pub text: String,
    pub still_seconds: u32,
    pub label: String,
    pub in_window: bool,
    /// How long the watch ran, or, for `Unlocked`, how long the screen was locked.
    pub seconds: u64,
    pub blind: Option<Blind>,
    pub end: Option<End>,
    /// The moment was captured and can be copied.
    pub captured: bool,
    /// The moment's entry in the history.
    pub entry_id: Option<EntryId>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WatchNews {
    Met,
    /// The area cannot be looked at for now.
    Paused,
    /// The screen was locked for a while, and the watch goes on.
    Unlocked,
    /// The watch ended without what it waited for.
    Ended,
}

/// Where an area is, so the same watch can begin again.
#[derive(Clone, Debug)]
struct Place {
    window: Option<BoundWindow>,
    display: DisplayId,
    display_frame: LogicalRect,
    /// Display-local, in points.
    rect: LogicalRect,
    label: String,
    origin: Origin,
}

#[derive(Clone, Debug)]
struct BoundWindow {
    source: LiveSource,
    pid: i32,
    title: Option<String>,
}

struct Run {
    generation: u64,
    stop: Arc<Stop>,
    state: WatchState,
}

/// What stays of a watch for its notice's buttons, until the notice goes.
struct Moment {
    window: Option<BoundWindow>,
    frame: Option<Arc<Frame>>,
}

static RUN: Mutex<Option<Run>> = Mutex::new(None);
static GENERATION: AtomicU64 = AtomicU64::new(0);
static LAST: Mutex<Option<(WatchPlan, Place)>> = Mutex::new(None);
static MOMENT: Mutex<Option<Moment>> = Mutex::new(None);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// The watch that runs now, or an idle state.
pub fn state() -> WatchState {
    lock(&RUN).as_ref().map(|run| run.state.clone()).unwrap_or_default()
}

pub fn is_running() -> bool {
    lock(&RUN).is_some()
}

/// Whether this platform can watch an area.
pub fn offered() -> bool {
    commands::windows::app_platform().capabilities.area_watch
}

/// Opens the overlay to choose an area to watch.
pub fn open(app: &AppHandle) -> CommandResult<()> {
    if !offered() {
        return Err(CommandError::not_implemented("the area watch on this platform"));
    }
    // An open capture stays as it is, and what it selects is not for a watch.
    if super::delay::is_running() || super::busy(app) {
        return Ok(());
    }
    crate::recording::present::end_drawing(app);
    super::start_for_watch(app)
}

/// Starts to watch the overlay's selection and closes the capture. Fails with `busy` while
/// another watch runs, unless this one is to `replace` it.
pub fn start(app: &AppHandle, selection: Selection, plan: WatchPlan, replace: bool) -> CommandResult<WatchState> {
    if !offered() {
        return Err(CommandError::not_implemented("the area watch on this platform"));
    }
    if is_running() && !replace {
        return Err(CommandError::new(ErrorCode::Busy, "a watch is already running"));
    }
    let plan = plan.clamped();
    // Said while the card is still open: a text with nothing in it, an engine without its model.
    judge_of(&plan)?;
    if plan.condition == WatchCondition::Text {
        commands::ocr::ready_to_read(app)?;
    }
    let state = app.state::<AppState>();
    let id = selection.capture_id;
    let session = state.sessions.get(id).ok_or_else(|| CommandError::not_found(format!("capture #{}", id.0)))?;
    let entry = session
        .display(selection.display_id)
        .ok_or_else(|| CommandError::not_found(format!("display {}", selection.display_id.0)))?;
    let display = entry.display.clone();
    let bounds = LogicalRect::new(0.0, 0.0, display.frame.width, display.frame.height);
    let rect = selection
        .rect
        .intersection(&bounds)
        .filter(|r| r.width >= 1.0 && r.height >= 1.0)
        .ok_or_else(|| CommandError::invalid("the selection is empty"))?;
    let area = LogicalRect::new(display.frame.x + rect.x, display.frame.y + rect.y, rect.width, rect.height);
    let window = commands::windows::app_platform().capabilities.live_pin;
    let window = retake::holding(&session.all_windows, area).filter(|_| window);
    let mut origin = Origin { beautify: None, ..session.origin(display.id) };
    let label = match window {
        Some((window, _)) => {
            origin.app_name = Some(window.app_name.clone());
            origin.bundle_id = window.bundle_id.clone();
            origin.window_title = window.title.clone();
            origin.taken_from = session.taken_from(&selection);
            window.app_name.clone()
        }
        None => display.name.clone(),
    };
    let window = window.map(|(window, part)| BoundWindow {
        source: LiveSource { window: window.id, part, size: window.bounds.size() },
        pid: window.pid,
        title: window.title.clone(),
    });
    let place = Place { window, display: display.id, display_frame: display.frame, rect, label, origin };

    if state.settings.read(|s| s.general.watch != plan) {
        match state.settings.update(|s| s.general.watch = plan.clone()) {
            Ok((saved, _)) => {
                let _ = app.emit(events::SETTINGS_CHANGED, saved);
            }
            Err(error) => trace::log(format!("[glimpsfy] the watch's plan could not be saved: {error}")),
        }
    }
    super::close(app, id, CloseReason::Watch);
    begin(app, plan, place)
}

/// The last watch again, for as long as before (the notice's Try again).
pub fn again(app: &AppHandle) -> CommandResult<WatchState> {
    let (plan, place) = lock(&LAST).clone().ok_or_else(|| CommandError::not_found("no watch ran yet"))?;
    if is_running() {
        return Err(CommandError::new(ErrorCode::Busy, "a watch is already running"));
    }
    begin(app, plan, place)
}

fn judge_of(plan: &WatchPlan) -> CommandResult<Judge> {
    Ok(match plan.condition {
        WatchCondition::Text => {
            Judge::Text(TextWait::new(&plan.text).ok_or_else(|| CommandError::invalid("there is no text to wait for"))?)
        }
        WatchCondition::Change => Judge::Change(ChangeWait::default()),
        WatchCondition::Still => Judge::Still(StillWait::new(Duration::from_secs(plan.still_seconds.into()))),
    })
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or_default()
}

fn begin(app: &AppHandle, plan: WatchPlan, place: Place) -> CommandResult<WatchState> {
    let judge = judge_of(&plan)?;
    let app_state = app.state::<AppState>();
    let around = Arc::new(System::new(app, Rate::Fixed(STREAM_FPS)));
    let eyes = match &place.window {
        Some(window) => {
            let view = LiveView::start(app_state.backend.clone(), around.clone(), window.source, |_| {})?;
            Eyes::Window(Arc::new(view))
        }
        None => Eyes::Screen {
            backend: app_state.backend.clone(),
            display: place.display,
            size: place.display_frame,
            rect: place.rect,
            clean: app_state.settings.read(|s| s.output.clean_desktop),
        },
    };
    let stop = Arc::new(Stop::new(&eyes));
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let state = WatchState {
        running: true,
        condition: plan.condition,
        text: if plan.condition == WatchCondition::Text { plan.text.clone() } else { String::new() },
        still_seconds: plan.still_seconds,
        label: place.label.clone(),
        in_window: place.window.is_some(),
        started_at_ms: now_ms(),
        blind: None,
        text_is_there: false,
    };
    let old = lock(&RUN).replace(Run { generation, stop: stop.clone(), state: state.clone() });
    if let Some(old) = old {
        old.stop.stop();
    }
    *lock(&LAST) = Some((plan.clone(), place.clone()));
    *lock(&MOMENT) = None;
    trace::log(format!(
        "[glimpsfy] area watch: {:?} in {}",
        plan.condition,
        if place.window.is_some() { "a window" } else { "a part of the screen" }
    ));

    let pid = place.window.as_ref().map(|window| window.pid);
    let reader = app.clone();
    let watcher = Watcher { app: app.clone(), generation, plan, place, started: SystemTime::now() };
    watcher.place_tag();
    let engine = Engine {
        eyes,
        judge,
        around,
        read: Box::new(move |frame, cancel| {
            commands::ocr::read_quietly(&reader, frame, cancel.clone()).map_err(|e| e.message)
        }),
        in_front: Box::new(move || pid.is_some() && frontmost() == pid),
        tell: Box::new(move |event| watcher.hear(event)),
        stop: stop.clone(),
        until: SystemTime::now() + LIMIT,
        pace: engine::PACE,
    };
    if let Err(error) = std::thread::Builder::new().name("glimpsfy-watch".into()).spawn(move || engine.run()) {
        stop.stop();
        if take_run(generation) {
            tag::hide(app, generation);
        }
        announce(app);
        return Err(CommandError::internal(error.to_string()));
    }
    announce(app);
    Ok(state)
}

fn frontmost() -> Option<i32> {
    #[cfg(target_os = "macos")]
    return crate::macos::frontmost_pid();
    #[cfg(not(target_os = "macos"))]
    crate::desktop::frontmost_pid()
}

/// Takes the run away when it is still `generation`'s; answers whether it was.
fn take_run(generation: u64) -> bool {
    let mut run = lock(&RUN);
    let own = run.as_ref().is_some_and(|run| run.generation == generation);
    if own {
        *run = None;
    }
    own
}

/// Stops the watch that runs, and its capture with it. Answers whether one ran.
pub fn stop(app: &AppHandle) -> bool {
    let Some(run) = lock(&RUN).take() else { return false };
    run.stop.stop();
    tag::hide(app, run.generation);
    trace::log("[glimpsfy] area watch stopped by the user");
    announce(app);
    true
}

/// Ends the capture: the app quits.
pub fn end_for_exit() {
    if let Some(run) = lock(&RUN).take() {
        run.stop.stop();
    }
}

/// Makes the window's view look at the lock now. Only macOS tells of the lock.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn look() {
    if let Some(run) = lock(&RUN).as_ref() {
        run.stop.look();
    }
}

/// Tells every window, and draws the menu bar icon and its menu.
fn announce(app: &AppHandle) {
    tell_state(app);
    tray::show_watch(app, is_running());
    tray::refresh(app);
}

/// The state every window hears last is the one that holds, whichever threads tell it at once.
fn tell_state(app: &AppHandle) {
    static TELLING: Mutex<()> = Mutex::new(());
    let _telling = lock(&TELLING);
    let _ = app.emit(CHANGED, &state());
}

/// Brings the window of the last watch forward. Blocks when the app hangs.
pub fn go_to_source(app: &AppHandle) -> CommandResult<bool> {
    let window = lock(&MOMENT).as_ref().and_then(|moment| moment.window.clone());
    let window = window.ok_or_else(|| CommandError::not_found("the watch had no window"))?;
    let presence = app.state::<AppState>().backend.window_presence(window.source.window)?;
    let Some(presence) = presence.filter(|p| p.pid == window.pid) else { return Ok(false) };
    #[cfg(target_os = "macos")]
    return Ok(crate::macos::raise::bring_forward(presence.pid, presence.bounds, window.title.as_deref()));
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (presence, window.title);
        Ok(crate::desktop::live::bring_forward(window.source.window))
    }
}

/// Copies the picture of the moment, without the mark. The history has it already, or is off.
pub fn copy(app: &AppHandle) -> CommandResult<()> {
    let frame = lock(&MOMENT).as_ref().and_then(|moment| moment.frame.clone());
    let frame = frame.ok_or_else(|| CommandError::not_found("the moment was not captured"))?;
    let quiet = Report { toast: false, handoff: false };
    output::deliver_reported(app, (*frame).clone(), Origin::unknown(CaptureId(0)), OutputAction::Copy, quiet)?;
    Ok(())
}

/// The notice went, so nothing asks for the moment again.
pub fn forget_moment() {
    *lock(&MOMENT) = None;
}

/// The app's ear to one watch: it runs on the watch's thread.
struct Watcher {
    app: AppHandle,
    generation: u64,
    plan: WatchPlan,
    place: Place,
    started: SystemTime,
}

impl Watcher {
    fn hear(&self, event: Event) {
        match event {
            Event::Looked => self.place_tag(),
            Event::TextIsThere(there) => self.change(|state| state.text_is_there = there),
            Event::Blind(why) => {
                self.change(|state| state.blind = Some(why));
                // Nobody reads a notice on a locked screen; the unlock tells of it.
                if why != Blind::Locked && self.is_current() {
                    self.notify(WatchNotice { blind: Some(why), ..self.notice(WatchNews::Paused) });
                }
            }
            Event::Sees { again_after } => {
                self.change(|state| state.blind = None);
                if let Some((Blind::Locked, away)) = again_after.filter(|(_, away)| *away >= LOCK_TOLD_AFTER) {
                    if self.is_current() {
                        self.notify(WatchNotice { seconds: away.as_secs(), ..self.notice(WatchNews::Unlocked) });
                    }
                }
            }
            Event::Met { frame, places } => {
                // A stop that came first wins: nothing is kept and nothing is told.
                if self.finish() {
                    self.met(frame, &places);
                }
            }
            Event::Ended(end) => {
                if self.finish() {
                    trace::log(format!("[glimpsfy] area watch ended: {end:?}"));
                    self.keep(None);
                    self.notify(WatchNotice { end: Some(end), ..self.notice(WatchNews::Ended) });
                }
            }
        }
    }

    /// The watch ended by itself. Answers whether it was still the one that runs.
    fn finish(&self) -> bool {
        let own = take_run(self.generation);
        if own {
            tag::hide(&self.app, self.generation);
            announce(&self.app);
        }
        own
    }

    fn is_current(&self) -> bool {
        lock(&RUN).as_ref().is_some_and(|run| run.generation == self.generation)
    }

    fn change(&self, change: impl FnOnce(&mut WatchState)) {
        {
            let mut run = lock(&RUN);
            let Some(run) = run.as_mut().filter(|run| run.generation == self.generation) else { return };
            change(&mut run.state);
        }
        tell_state(&self.app);
    }

    fn keep(&self, frame: Option<Arc<Frame>>) {
        *lock(&MOMENT) = Some(Moment { window: self.place.window.clone(), frame });
    }

    fn met(&self, frame: Arc<Frame>, places: &[Bounds]) {
        trace::log("[glimpsfy] area watch: what it waited for happened");
        if self.plan.sound {
            chime();
        }
        let entry_id = if self.plan.capture { self.record(&frame, places) } else { None };
        self.keep(self.plan.capture.then_some(frame));
        self.notify(WatchNotice { captured: self.plan.capture, entry_id, ..self.notice(WatchNews::Met) });
    }

    /// The moment as an entry of the history, the found text marked by a drawing the editor can
    /// take away. `None` while the history is off.
    fn record(&self, frame: &Arc<Frame>, places: &[Bounds]) -> Option<EntryId> {
        if !commands::history::records(&self.app) {
            return None;
        }
        let state = self.app.state::<AppState>();
        let id = state.sessions.next_id();
        let origin = Origin { capture_id: id, taken_at: SystemTime::now(), ..self.place.origin.clone() };
        let full = frame.size.width.max(1) as f64;
        let base = output::finish_pixels((**frame).clone(), &origin, state.settings.read(|s| s.output.retina));
        let factor = base.size.width as f64 / full;
        let taken_from: Option<TakenFrom> = origin.taken_from.clone();
        let marked = mark::marked(&base, places, factor);
        let image = marked.as_ref().map_or(&base, |marked| &marked.image);
        let png = match image.encode_png(glimpsfy_capture::PngEffort::Balanced) {
            Ok(png) => png,
            Err(error) => {
                trace::log(format!("[glimpsfy] area watch: the moment was not kept: {error}"));
                return None;
            }
        };
        let handoff = commands::history::CaptureHandoff {
            capture_id: Some(id.0),
            width: Some(base.size.width),
            height: Some(base.size.height),
            scale: Some(base.scale.0),
            bytes: Some(png.len() as u64),
            app_name: origin.app_name.clone(),
            bundle_id: origin.bundle_id.clone(),
            window_title: origin.window_title.clone(),
            display_id: origin.display.as_ref().map(|d| d.id.0),
            display_name: origin.display.as_ref().map(|d| d.name.clone()),
            created_at_ms: Some(now_ms()),
            taken_from: taken_from.clone(),
            png: Some(png),
            ..Default::default()
        };
        if let Some(marked) = marked {
            let drawing = Some((marked.document, base));
            retake::keep_edit(id, retake::CaptureEdit { drawing, taken_from });
        }
        match commands::history::record_capture(&self.app, handoff) {
            Ok(entry) => entry.map(|entry| entry.id),
            Err(error) => {
                trace::log(format!("[glimpsfy] area watch: the moment was not kept: {error}"));
                None
            }
        }
    }

    fn notice(&self, what: WatchNews) -> WatchNotice {
        WatchNotice {
            what,
            condition: self.plan.condition,
            text: if self.plan.condition == WatchCondition::Text { self.plan.text.clone() } else { String::new() },
            still_seconds: self.plan.still_seconds,
            label: self.place.label.clone(),
            in_window: self.place.window.is_some(),
            seconds: self.started.elapsed().unwrap_or_default().as_secs(),
            blind: None,
            end: None,
            captured: false,
            entry_id: None,
        }
    }

    fn notify(&self, notice: WatchNotice) {
        let mut toast = Toast::new(ToastKind::Watch);
        toast.watch = Some(notice);
        windows::toast(&self.app, Some(self.place.display), toast);
    }

    /// The tag follows its window, and hides while the window is not on the screen.
    fn place_tag(&self) {
        let screen = LogicalRect::new(
            self.place.display_frame.x + self.place.rect.x,
            self.place.display_frame.y + self.place.rect.y,
            self.place.rect.width,
            self.place.rect.height,
        );
        let area = match &self.place.window {
            None => Some(screen),
            Some(window) => match self.app.state::<AppState>().backend.window_presence(window.source.window) {
                Ok(Some(now)) if now.on_screen => {
                    let part = window.source.part;
                    let inside = LogicalRect::new(0.0, 0.0, now.bounds.width, now.bounds.height);
                    part.intersection(&inside)
                        .map(|p| LogicalRect::new(now.bounds.x + p.x, now.bounds.y + p.y, p.width, p.height))
                }
                Ok(_) => None,
                Err(_) => return,
            },
        };
        // The tag keeps to itself which watch it was hidden for, so a late call brings none back.
        tag::place(&self.app, self.generation, area);
    }
}

/// A short sound that something happened. Only macOS has one.
fn chime() {
    #[cfg(target_os = "macos")]
    crate::macos::tag::chime();
}
