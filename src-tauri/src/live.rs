//! One live view of a part of a window: the thread that owns its stream, the newest frame, and
//! what can honestly be said about that frame. A live pin shows it and the area watch looks at it.
//!
//! The rule everything here follows is that a picture that may be old says so. The stream alone
//! does not tell enough: a minimised window and one on another Space both just stop sending. The
//! window list, the screen's lock and the last status of the stream are read together
//! ([`judge`]), and what cannot be told apart is called [`LiveState::Stale`], never live.
//!
//! - **The stream runs only while it can show something.** Pausing, minimising, hiding, closing
//!   and a locked screen end it; what comes back opens a new one. Dropping [`LiveView`] ends it
//!   for good, and no frame is kept after that call returns.
//! - **One frame in memory.** A newer frame takes the older one's place, whether it was drawn or
//!   not. A frame with the same pixels is dropped here, so a change elsewhere in the window costs
//!   the page nothing.
//! - **Everything the system answers comes in through [`Surroundings`]**, so tests play minimised,
//!   hidden and locked without a system that does them.

pub mod system;

use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use glimpsfy_capture::{
    CaptureBackend, CaptureError, Frame, LiveConfig, LiveFrame, LiveSignal, LiveSink, LiveStream, LogicalRect,
    LogicalSize, WindowId, WindowPresence,
};
use serde::Serialize;

/// How often the window list, the lock and the frame rate are read again.
const TICK: Duration = Duration::from_millis(400);
/// A window the system stopped drawing for this long has no live picture.
const STALE_AFTER: Duration = Duration::from_millis(1500);
/// A window on another Space sends frames only when it changes; without one for this long, its
/// picture is called old, since nothing says that it still holds.
const AWAY_STALE_AFTER: Duration = Duration::from_secs(3);
/// A window that left the screen this close to a change of Space is on another Space.
const SPACE_CHANGE: Duration = Duration::from_millis(1500);
/// A stream that says nothing at all for this long, not even "unchanged", is opened again: a new
/// one starts with a picture, so a stream that went silent cannot hold an old picture for longer.
const SILENT_AFTER: Duration = Duration::from_secs(20);
/// The waits before a broken stream is opened again; after the last one it counts as failed.
const RETRIES: [Duration; 3] = [Duration::from_secs(1), Duration::from_secs(3), Duration::from_secs(8)];

/// What the system says besides the stream, so a test can say it instead.
pub trait Surroundings: Send + Sync {
    /// The screen is locked, or another user's session is in front.
    fn locked(&self) -> bool;
    /// The app of `pid` is hidden (⌘H).
    fn app_hidden(&self, pid: i32) -> bool;
    /// When the user last went to another Space.
    fn space_changed(&self) -> Option<Instant>;
    /// The frames per second to take now.
    fn fps(&self) -> u32;
}

/// What a live view shows now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LiveState {
    /// The first frame is not here yet.
    Starting,
    Live,
    /// The last picture, which may be old: the system stopped drawing the window, or it sits on
    /// another Space and has sent nothing.
    Stale,
    Paused,
    Minimised,
    /// Its app is hidden.
    Hidden,
    Closed,
    /// The screen is locked.
    Locked,
    /// Screen recording was taken away.
    Denied,
    /// The stream broke and did not come back.
    Failed,
}

/// The newest frame and what is known about it.
#[derive(Clone)]
pub struct LiveShot {
    /// Grows with every change.
    pub version: u64,
    /// Grows with every new frame; 0 before the first.
    pub picture: u64,
    pub state: LiveState,
    pub frame: Option<Arc<Frame>>,
    /// The part of the window the frame shows; empty when nothing of the part is left.
    pub shown: LogicalRect,
    /// The window has another size than when the view was made.
    pub resized: bool,
}

/// What `judge` looks at.
#[derive(Clone, Copy, Debug)]
struct Seen {
    paused: bool,
    locked: bool,
    gone: bool,
    denied: bool,
    failed: bool,
    on_screen: bool,
    minimised: Option<bool>,
    app_hidden: bool,
    /// The window left the screen together with a change of Space.
    away: bool,
    /// Since the last picture or "nothing changed" of the stream.
    good: Option<Duration>,
    /// Since the last picture alone.
    pictured: Option<Duration>,
    /// Since the stream said it has nothing to show (blank, suspended), when that was last.
    bad: Option<Duration>,
    /// Since the stream was asked to open.
    waiting: Duration,
    /// The stream broke and is opened again.
    retrying: bool,
    /// A stream is being exchanged for a new one (another rate or size, or a long silence).
    refreshing: bool,
}

/// The one answer to "what does the picture on screen mean now?". Every doubt ends in `Stale`.
fn judge(seen: &Seen) -> LiveState {
    if seen.gone {
        return LiveState::Closed;
    }
    if seen.paused {
        return LiveState::Paused;
    }
    if seen.denied {
        return LiveState::Denied;
    }
    if seen.locked {
        return LiveState::Locked;
    }
    if !seen.on_screen {
        if seen.minimised == Some(true) {
            return LiveState::Minimised;
        }
        if seen.app_hidden {
            return LiveState::Hidden;
        }
        // Windows says `Some(false)` for a window on another virtual desktop.
        if !seen.away && seen.minimised.is_none() {
            return LiveState::Minimised;
        }
    }
    if seen.failed {
        return LiveState::Failed;
    }
    if seen.bad.is_some_and(|since| since >= STALE_AFTER) {
        return LiveState::Stale;
    }
    if !seen.on_screen {
        let fresh = seen.pictured.is_some_and(|since| since < AWAY_STALE_AFTER);
        return if fresh { LiveState::Live } else { LiveState::Stale };
    }
    match seen.good {
        Some(_) => LiveState::Live,
        None if seen.waiting < AWAY_STALE_AFTER && seen.refreshing => LiveState::Live,
        None if seen.waiting < AWAY_STALE_AFTER && !seen.retrying => LiveState::Starting,
        None => LiveState::Stale,
    }
}

/// Whether a stream should run in `state`: only where it can bring something new.
fn streams(state: LiveState) -> bool {
    matches!(state, LiveState::Starting | LiveState::Live | LiveState::Stale)
}

struct Slot {
    shot: LiveShot,
    /// The stream frames are taken from; a frame of an older one is dropped.
    stream: u64,
    paused: bool,
    stopped: bool,
    good: Option<Instant>,
    pictured: Option<Instant>,
    bad: Option<Instant>,
    ended: Option<CaptureError>,
    window: Option<LogicalSize>,
}

struct Inner {
    slot: Mutex<Slot>,
    wake: Condvar,
    /// The window's size when the view was made.
    first: LogicalSize,
    changed: Box<dyn Fn(&LiveShot) + Send + Sync>,
}

impl Inner {
    fn slot(&self) -> MutexGuard<'_, Slot> {
        self.slot.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn tell(&self, shot: Option<LiveShot>) {
        if let Some(shot) = shot {
            (self.changed)(&shot);
        }
    }
}

/// The sink of one opened stream.
struct Sink {
    inner: Arc<Inner>,
    stream: u64,
}

impl Sink {
    /// The slot, unless this stream is no longer the one that counts.
    fn current(&self) -> Option<MutexGuard<'_, Slot>> {
        let slot = self.inner.slot();
        (slot.stream == self.stream && !slot.stopped && !slot.paused).then_some(slot)
    }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1.5
}

impl LiveSink for Sink {
    fn frame(&self, new: LiveFrame) {
        let Some(mut slot) = self.current() else { return };
        let now = Instant::now();
        slot.good = Some(now);
        slot.pictured = Some(now);
        slot.bad = None;
        slot.window = Some(new.window);
        let resized =
            !near(new.window.width, self.inner.first.width) || !near(new.window.height, self.inner.first.height);
        let same = slot.shot.resized == resized
            && slot.shot.shown == new.shown
            && slot.shot.frame.as_ref().is_some_and(|f| f.size == new.frame.size && f.data == new.frame.data);
        if same && slot.shot.state == LiveState::Live {
            return;
        }
        slot.shot.version += 1;
        slot.shot.picture += 1;
        slot.shot.frame = Some(Arc::new(new.frame));
        slot.shot.shown = new.shown;
        slot.shot.resized = resized;
        // The picture is new, so it is live whatever the last look at the window said; the next
        // look corrects it when the window has just left the screen.
        slot.shot.state = LiveState::Live;
        let shot = slot.shot.clone();
        drop(slot);
        self.inner.tell(Some(shot));
    }

    fn signal(&self, signal: LiveSignal) {
        let Some(mut slot) = self.current() else { return };
        let now = Instant::now();
        match signal {
            LiveSignal::Idle => {
                // "Nothing changed" says something only about a picture that is there.
                if slot.pictured.is_some() {
                    slot.good = Some(now);
                    slot.bad = None;
                }
            }
            LiveSignal::Blank | LiveSignal::Suspended => {
                slot.bad.get_or_insert(now);
            }
            LiveSignal::Outside(window) => {
                slot.good = Some(now);
                slot.pictured = Some(now);
                slot.bad = None;
                slot.window = Some(window);
                if slot.shot.shown == LogicalRect::default() && slot.shot.state == LiveState::Live {
                    return;
                }
                slot.shot.version += 1;
                slot.shot.shown = LogicalRect::default();
                slot.shot.resized = true;
                slot.shot.state = LiveState::Live;
                let shot = slot.shot.clone();
                drop(slot);
                self.inner.tell(Some(shot));
            }
        }
    }

    fn failed(&self, error: CaptureError) {
        if let Some(mut slot) = self.current() {
            slot.ended = Some(error);
            slot.good = None;
            slot.pictured = None;
            self.inner.wake.notify_all();
        }
    }
}

/// A live view. Dropping it ends its stream.
pub struct LiveView {
    inner: Arc<Inner>,
}

/// What a view follows.
#[derive(Clone, Copy, Debug)]
pub struct LiveSource {
    pub window: WindowId,
    /// The part of the window, in points from its top-left corner.
    pub part: LogicalRect,
    /// The window's size when the part was chosen.
    pub size: LogicalSize,
}

impl LiveView {
    /// Starts to follow `source`. `changed` hears of every new frame and of every change of the
    /// state, on the view's threads.
    pub fn start(
        backend: Arc<dyn CaptureBackend>,
        around: Arc<dyn Surroundings>,
        source: LiveSource,
        changed: impl Fn(&LiveShot) + Send + Sync + 'static,
    ) -> std::io::Result<LiveView> {
        let shot = LiveShot {
            version: 0,
            picture: 0,
            state: LiveState::Starting,
            frame: None,
            shown: source.part,
            resized: false,
        };
        let inner = Arc::new(Inner {
            slot: Mutex::new(Slot {
                shot,
                stream: 0,
                paused: false,
                stopped: false,
                good: None,
                pictured: None,
                bad: None,
                ended: None,
                window: None,
            }),
            wake: Condvar::new(),
            first: source.size,
            changed: Box::new(changed),
        });
        let shared = inner.clone();
        std::thread::Builder::new()
            .name("glimpsfy-live-view".into())
            .spawn(move || Follower { inner: shared, backend, around, source }.run())?;
        Ok(LiveView { inner })
    }

    pub fn shot(&self) -> LiveShot {
        self.inner.slot().shot.clone()
    }

    /// Pauses or goes on. A paused view has no stream, and keeps its last frame.
    pub fn set_paused(&self, paused: bool) {
        let shot = {
            let mut slot = self.inner.slot();
            if slot.paused == paused || slot.shot.state == LiveState::Closed {
                return;
            }
            slot.paused = paused;
            // Nothing of the stream that ran until now counts any more.
            slot.stream += 1;
            slot.good = None;
            slot.bad = None;
            slot.pictured = None;
            slot.shot.state = if paused { LiveState::Paused } else { LiveState::Starting };
            slot.shot.version += 1;
            slot.shot.clone()
        };
        self.inner.wake.notify_all();
        self.inner.tell(Some(shot));
    }

    /// Tries a view again that failed or lost the permission.
    pub fn again(&self) {
        let mut slot = self.inner.slot();
        if matches!(slot.shot.state, LiveState::Failed | LiveState::Denied) {
            slot.stream += 1;
        }
        drop(slot);
        self.inner.wake.notify_all();
    }

    /// Looks at the window and the lock at once, instead of at the next tick.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn look(&self) {
        self.inner.wake.notify_all();
    }

    /// Ends the view: its stream stops, and no frame is taken from now on. The thread that stops
    /// it is not waited for, because the system may take seconds to answer.
    pub fn stop(&self) {
        let mut slot = self.inner.slot();
        slot.stopped = true;
        slot.stream += 1;
        slot.shot.frame = None;
        drop(slot);
        self.inner.wake.notify_all();
    }
}

impl Drop for LiveView {
    fn drop(&mut self) {
        self.stop();
    }
}

/// The view's thread: it opens and ends the stream, and looks at what the stream does not say.
struct Follower {
    inner: Arc<Inner>,
    backend: Arc<dyn CaptureBackend>,
    around: Arc<dyn Surroundings>,
    source: LiveSource,
}

impl Follower {
    fn run(self) {
        let mut stream: Option<Box<dyn LiveStream>> = None;
        let mut stream_fps = 0;
        let mut opened = Instant::now();
        let mut presence: Option<WindowPresence> = None;
        let mut pid = None;
        let mut gone = false;
        let mut away = false;
        let mut was_on_screen = true;
        let mut denied = false;
        let mut failures = 0usize;
        let mut again_at = Instant::now();
        let mut refreshing = false;
        // When the window list and the stream's pictures began to name different sizes, and the
        // size a stream was already opened again for.
        let mut size_off: Option<Instant> = None;
        let mut size_checked: Option<LogicalSize> = None;
        // The stream the running one was opened as; pausing makes the slot's number go on.
        let mut generation = 0;
        loop {
            // What the window and the screen do now.
            let locked = self.around.locked();
            if !gone {
                match self.backend.window_presence(self.source.window) {
                    // A window number the system gave to another app's window is not the window.
                    Ok(Some(now)) if *pid.get_or_insert(now.pid) == now.pid => presence = Some(now),
                    Ok(_) => gone = true,
                    // An answer that did not come changes nothing; the stream's silence shows.
                    Err(_) => {}
                }
            }
            let on_screen = presence.is_none_or(|p| p.on_screen);
            if was_on_screen && !on_screen {
                away = false;
            }
            if !on_screen {
                // The notice of the change may come a moment after the window left the list.
                away |= self.around.space_changed().is_some_and(|at| at.elapsed() < SPACE_CHANGE);
            } else {
                away = false;
            }
            was_on_screen = on_screen;
            let app_hidden = !on_screen && presence.is_some_and(|p| self.around.app_hidden(p.pid));
            let fps = self.around.fps().clamp(1, 60);

            let (state, stopped, ended, told, restarted) = {
                let mut slot = self.inner.slot();
                // The slot went on without this thread closing the stream. A pause that is already
                // over leaves no other trace, and nothing the old stream sends counts any more.
                let restarted = slot.stream != generation;
                if restarted {
                    // A pause: the stream that ran is over, and what follows starts afresh.
                    generation = slot.stream;
                    slot.ended = None;
                    failures = 0;
                    denied = false;
                    refreshing = false;
                    again_at = Instant::now();
                }
                let ended = slot.ended.take();
                match &ended {
                    Some(CaptureError::WindowNotFound(_)) => gone = true,
                    Some(CaptureError::PermissionDenied) => denied = true,
                    _ => {}
                }
                let since = |at: Option<Instant>| at.map(|at| at.elapsed());
                let seen = Seen {
                    paused: slot.paused,
                    locked,
                    gone,
                    denied,
                    failed: failures > RETRIES.len(),
                    on_screen,
                    minimised: presence.and_then(|p| p.minimised),
                    app_hidden,
                    away,
                    good: since(slot.good),
                    pictured: since(slot.pictured),
                    bad: since(slot.bad),
                    waiting: opened.elapsed(),
                    retrying: failures > 0,
                    refreshing,
                };
                let state = judge(&seen);
                let told = (slot.shot.state != state && !slot.stopped).then(|| {
                    slot.shot.state = state;
                    slot.shot.version += 1;
                    slot.shot.clone()
                });
                if gone {
                    // A last frame may still be on its way. Taken after this, it would call the
                    // closed window live, and no thread would be left to correct it.
                    slot.stream += 1;
                }
                (state, slot.stopped, ended, told, restarted)
            };
            if stopped {
                break;
            }
            self.inner.tell(told);
            if gone {
                // A closed window never comes back.
                break;
            }
            if !streams(state) {
                opened = Instant::now();
            }

            // A window the list shows in another size than the last picture did, with no new
            // picture coming, is a stream that stopped following. A new one starts with a picture.
            let listed = presence.filter(|p| p.on_screen).map(|p| p.bounds.size());
            let pictured = self.inner.slot().window;
            let off = match (listed, pictured) {
                (Some(a), Some(b)) => !near(a.width, b.width) || !near(a.height, b.height),
                _ => false,
            };
            size_off = if off { size_off.or(Some(Instant::now())) } else { None };
            let lagging = size_off.is_some_and(|at| at.elapsed() >= STALE_AFTER) && size_checked != listed;
            if lagging {
                size_checked = listed;
            }

            let silent =
                stream.is_some() && on_screen && self.inner.slot().good.is_some_and(|at| at.elapsed() >= SILENT_AFTER);
            let wrong_rate = stream.is_some() && stream_fps != fps;
            // A stream that is only exchanged leaves the last picture as good as it was, for the
            // moment the new one takes to send its own.
            if state == LiveState::Live && (silent || wrong_rate || lagging) {
                refreshing = true;
            } else if state != LiveState::Live || failures > 0 || self.inner.slot().good.is_some() {
                refreshing = false;
            }
            if stream.is_some()
                && (!streams(state)
                    || ended.is_some()
                    || restarted
                    || wrong_rate
                    || lagging
                    || silent
                    || self.stale_stream(generation))
            {
                self.close(&mut stream, &mut generation);
            }
            if ended.is_some() && !gone && !denied {
                failures += 1;
                again_at = Instant::now() + RETRIES.get(failures - 1).copied().unwrap_or_default();
            }
            if stream.is_none() && streams(state) && Instant::now() >= again_at {
                opened = Instant::now();
                match self.open(&mut generation, fps) {
                    Ok(started) => {
                        stream = started;
                        stream_fps = fps;
                    }
                    Err(CaptureError::WindowNotFound(_)) => {
                        // The window list says whether it is gone; ScreenCaptureKit may not have
                        // listed a new window yet.
                        failures += 1;
                        again_at = Instant::now() + RETRIES.get(failures - 1).copied().unwrap_or_default();
                    }
                    Err(CaptureError::PermissionDenied) => denied = true,
                    Err(error) => {
                        crate::trace::log(format!("[glimpsfy] live view: {error}"));
                        failures += 1;
                        again_at = Instant::now() + RETRIES.get(failures - 1).copied().unwrap_or_default();
                    }
                }
                // Opening may have taken long enough for the view to be stopped meanwhile.
                continue;
            }
            if stream.is_some() && opened.elapsed() > Duration::from_secs(30) {
                failures = 0;
            }

            let slot = self.inner.slot();
            if !slot.stopped && slot.ended.is_none() && slot.stream == generation {
                drop(self.inner.wake.wait_timeout(slot, TICK));
            }
        }
        self.close(&mut stream, &mut generation);
    }

    /// Whether the slot has gone on from the running stream (paused and resumed within a tick).
    fn stale_stream(&self, generation: u64) -> bool {
        self.inner.slot().stream != generation
    }

    /// Opens and starts a stream under a number of its own; `None` when the view was paused or
    /// stopped meanwhile.
    fn open(&self, generation: &mut u64, fps: u32) -> Result<Option<Box<dyn LiveStream>>, CaptureError> {
        let number = {
            let mut slot = self.inner.slot();
            if slot.stopped || slot.paused {
                return Ok(None);
            }
            slot.stream += 1;
            slot.good = None;
            slot.pictured = None;
            slot.bad = None;
            slot.ended = None;
            slot.stream
        };
        *generation = number;
        let config = LiveConfig { window: self.source.window, part: self.source.part, fps };
        let mut stream =
            self.backend.open_live(config, Arc::new(Sink { inner: self.inner.clone(), stream: number }))?;
        stream.start()?;
        Ok(Some(stream))
    }

    /// Ends the stream. What it still sends no longer counts.
    fn close(&self, stream: &mut Option<Box<dyn LiveStream>>, generation: &mut u64) {
        if let Some(mut old) = stream.take() {
            {
                let mut slot = self.inner.slot();
                if slot.stream == *generation {
                    slot.stream += 1;
                    *generation = slot.stream;
                }
                slot.good = None;
                slot.pictured = None;
                slot.bad = None;
            }
            old.stop();
        }
    }
}

#[cfg(all(test, debug_assertions))]
pub(crate) mod played;
#[cfg(all(test, debug_assertions))]
mod tests;
