//! The thread of one area watch: it looks at the area at most once a second, asks the judge, and
//! tells what became of it. It owns when the area is looked at and when it is not.
//!
//! It knows neither the app nor a disk. A picture leaves it once, with [`Event::Met`]; every
//! other one is dropped with the next look. Ending it ends its capture: the view of a window is
//! stopped by [`Stop::stop`] itself, and a part of the screen is captured by this thread alone.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime};

use glimpsfy_capture::compare::Sketch;
use glimpsfy_capture::{
    selection_to_frame, CaptureBackend, CaptureError, CaptureOptions, DisplayId, Frame, LogicalRect,
};
use glimpsfy_ocr::{Bounds, CancelToken, OcrResult};
use serde::Serialize;

use super::judge::{Judge, Seen, Verdict};
use crate::live::{LiveState, LiveView, Surroundings};

/// The time between two looks. They take turns, so a cursor that blinks once a second is not met
/// at the same moment of its blink every time.
pub const PACE: [Duration; 2] = [Duration::from_millis(1000), Duration::from_millis(1350)];
/// A picture nobody can vouch for this long is told to the user.
const UNSURE_FOR: Duration = Duration::from_secs(60);
/// A window whose stream broke is asked for again this often.
const AGAIN_EVERY: Duration = Duration::from_secs(60);
/// Readings that fail in a row before the watch gives up.
const READ_FAILURES: u32 = 3;
/// A picture that did not come has to fail to come this often in a row before it is told: one
/// refused capture among thousands is nothing to the user.
const MISSED: u32 = 3;
/// Looks further apart than this were interrupted: the computer slept.
const GAP: Duration = Duration::from_secs(10);

/// Why the area cannot be looked at now.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Blind {
    Locked,
    Minimised,
    /// The window's app is hidden.
    Hidden,
    /// The window became so small that nothing of the area is left in it.
    Outside,
    /// The system draws the window nowhere, or no picture came.
    NoPicture,
    /// The area's display is gone or has another size.
    Display,
}

/// Why a watch ended without what it waited for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum End {
    TimeUp,
    /// The window was closed.
    Closed,
    /// The area moves by itself nearly everywhere.
    Restless,
    /// The screen recording permission was taken away.
    Permission,
    /// The text could not be read.
    Reading,
}

pub enum Event {
    /// The area cannot be looked at, or can be again after so long.
    Blind(Blind),
    Sees {
        again_after: Option<(Blind, Duration)>,
    },
    /// The text waited for is on the screen already, or left it.
    TextIsThere(bool),
    /// A look is over; the window may have moved.
    Looked,
    Met {
        frame: Arc<Frame>,
        places: Vec<Bounds>,
    },
    Ended(End),
}

/// Where the area is.
pub enum Eyes {
    /// A part of a window, seen under other windows too.
    Window(Arc<LiveView>),
    /// A part of the screen, with whatever lies over it.
    Screen { backend: Arc<dyn CaptureBackend>, display: DisplayId, size: LogicalRect, rect: LogicalRect, clean: bool },
}

struct Sight {
    frame: Arc<Frame>,
    /// Grows with every new picture; 0 where only the pixels can say.
    picture: u64,
    sure: bool,
}

enum Glance {
    Sight(Sight),
    /// The first picture is on its way.
    NotYet,
    Blind(Blind),
    End(End),
}

/// Ends a watch from outside.
pub struct Stop {
    stopped: Mutex<bool>,
    wake: Condvar,
    view: Option<Arc<LiveView>>,
    pub cancel: CancelToken,
}

impl Stop {
    pub fn new(eyes: &Eyes) -> Stop {
        let view = match eyes {
            Eyes::Window(view) => Some(view.clone()),
            Eyes::Screen { .. } => None,
        };
        Stop { stopped: Mutex::new(false), wake: Condvar::new(), view, cancel: CancelToken::new() }
    }

    /// Ends the watch and its capture. Nothing is told afterwards.
    pub fn stop(&self) {
        *self.stopped.lock().unwrap_or_else(|p| p.into_inner()) = true;
        self.cancel.cancel();
        if let Some(view) = &self.view {
            view.stop();
        }
        self.wake.notify_all();
    }

    /// Makes the window's view look at its window and at the lock now.
    #[cfg_attr(not(target_os = "macos"), allow(dead_code))]
    pub fn look(&self) {
        if let Some(view) = &self.view {
            view.look();
        }
    }

    pub fn is_stopped(&self) -> bool {
        *self.stopped.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Waits, and answers whether the watch goes on.
    fn wait(&self, time: Duration) -> bool {
        let stopped = self.stopped.lock().unwrap_or_else(|p| p.into_inner());
        let (stopped, _) =
            self.wake.wait_timeout_while(stopped, time, |stopped| !*stopped).unwrap_or_else(|p| p.into_inner());
        !*stopped
    }
}

type Read = dyn Fn(Arc<Frame>, &CancelToken) -> Result<OcrResult, String> + Send;

/// Since when the area cannot be looked at.
struct Since {
    why: Blind,
    looks: u32,
    told: bool,
    clock: SystemTime,
}

pub struct Engine {
    pub eyes: Eyes,
    pub judge: Judge,
    pub around: Arc<dyn Surroundings>,
    pub read: Box<Read>,
    /// Whether the window's app is the one in front; its window is drawn anew when that changes.
    pub in_front: Box<dyn Fn() -> bool + Send>,
    pub tell: Box<dyn Fn(Event) + Send>,
    pub stop: Arc<Stop>,
    /// The watch ends when the clock on the wall passes this, the computer's sleep included.
    pub until: SystemTime,
    pub pace: [Duration; 2],
}

impl Engine {
    pub fn run(mut self) {
        let end = self.watch();
        // Whatever ended it, the capture ends with it.
        self.stop.stop();
        if let Some(event) = end {
            (self.tell)(event);
        }
    }

    fn watch(&mut self) -> Option<Event> {
        // A part of the screen is first looked at once the overlay has left it: not every platform
        // keeps the app's own windows out of a capture.
        if matches!(self.eyes, Eyes::Screen { .. }) && !self.stop.wait(self.pace[0] / 2) {
            return None;
        }
        let started = Instant::now();
        let mut last: Option<(Arc<Frame>, u64, Sketch)> = None;
        let mut blind: Option<Since> = None;
        let mut unsure: Option<Instant> = None;
        let mut unsure_told = false;
        let mut there = false;
        let mut in_front = (self.in_front)();
        let mut looked = Instant::now();
        let mut again = Instant::now();
        let mut read_from = Instant::now();
        let mut failures = 0;
        for turn in 0usize.. {
            if self.stop.is_stopped() {
                return None;
            }
            let glance = self.glance();
            if self.stop.is_stopped() {
                return None;
            }
            // The condition first: what happened while nobody looked is found before the time is up.
            let time_up = SystemTime::now() >= self.until;
            if looked.elapsed() > GAP {
                self.judge.interrupted();
            }
            looked = Instant::now();
            match glance {
                Glance::End(end) => return Some(Event::Ended(end)),
                Glance::NotYet => {}
                Glance::Blind(why) => {
                    self.judge.interrupted();
                    unsure = None;
                    let since =
                        blind.get_or_insert_with(|| Since { why, looks: 0, told: false, clock: SystemTime::now() });
                    if since.why != why {
                        (since.why, since.looks, since.told) = (why, 0, false);
                    }
                    since.looks += 1;
                    let missed = matches!(why, Blind::NoPicture | Blind::Display) && since.looks < MISSED;
                    if !since.told && !missed {
                        since.told = true;
                        (self.tell)(Event::Blind(why));
                    }
                    if why == Blind::NoPicture && again.elapsed() >= AGAIN_EVERY {
                        again = Instant::now();
                        if let Eyes::Window(view) = &self.eyes {
                            view.again();
                        }
                    }
                }
                Glance::Sight(sight) => {
                    if let Some(since) = blind.take().filter(|since| since.told) {
                        // The wall clock counts the time the computer slept as well.
                        let away = since.clock.elapsed().unwrap_or_default();
                        (self.tell)(Event::Sees { again_after: Some((since.why, away)) });
                    }
                    if sight.sure {
                        if unsure.take().is_some() && std::mem::take(&mut unsure_told) {
                            (self.tell)(Event::Sees { again_after: None });
                        }
                    } else if unsure.get_or_insert(Instant::now()).elapsed() >= UNSURE_FOR && !unsure_told {
                        unsure_told = true;
                        (self.tell)(Event::Blind(Blind::NoPicture));
                    }
                    let front = (self.in_front)();
                    if front != in_front {
                        in_front = front;
                        self.judge.repainted();
                    }
                    let fresh = last.as_ref().is_none_or(|(frame, picture, _)| {
                        if sight.picture > 0 {
                            *picture != sight.picture
                        } else {
                            frame.size != sight.frame.size || frame.data != sight.frame.data
                        }
                    });
                    if fresh {
                        let sketch = Sketch::of(&sight.frame);
                        last = Some((sight.frame, sight.picture, sketch));
                    }
                    let Some((frame, _, sketch)) = &last else { continue };
                    let seen = Seen { sketch, fresh, sure: sight.sure, at: started.elapsed() };
                    let mut text = None;
                    // Reading takes at most a third of the time, however busy the area is.
                    if self.judge.wants_text(&seen) && Instant::now() >= read_from {
                        let begun = Instant::now();
                        match (self.read)(frame.clone(), &self.stop.cancel) {
                            Ok(read) => {
                                failures = 0;
                                text = Some(read);
                            }
                            Err(_) if self.stop.is_stopped() => return None,
                            Err(error) => {
                                crate::trace::log(format!("[glimpsfy] area watch: the text was not read: {error}"));
                                failures += 1;
                                if failures >= READ_FAILURES {
                                    return Some(Event::Ended(End::Reading));
                                }
                            }
                        }
                        read_from = Instant::now() + begun.elapsed() * 2;
                    }
                    match self.judge.look(&seen, text.as_ref()) {
                        Verdict::Wait => {}
                        Verdict::Restless => return Some(Event::Ended(End::Restless)),
                        Verdict::Met(places) => {
                            return (!self.stop.is_stopped()).then(|| Event::Met { frame: frame.clone(), places })
                        }
                    }
                    if self.judge.text_is_there() != there {
                        there = !there;
                        (self.tell)(Event::TextIsThere(there));
                    }
                }
            }
            if time_up {
                return Some(Event::Ended(End::TimeUp));
            }
            (self.tell)(Event::Looked);
            if !self.stop.wait(self.pace[turn % 2]) {
                return None;
            }
        }
        None
    }

    fn glance(&self) -> Glance {
        match &self.eyes {
            Eyes::Window(view) => {
                let shot = view.shot();
                let sure = match shot.state {
                    LiveState::Live => true,
                    LiveState::Stale => false,
                    LiveState::Starting | LiveState::Paused => return Glance::NotYet,
                    LiveState::Minimised => return Glance::Blind(Blind::Minimised),
                    LiveState::Hidden => return Glance::Blind(Blind::Hidden),
                    LiveState::Locked => return Glance::Blind(Blind::Locked),
                    LiveState::Failed => return Glance::Blind(Blind::NoPicture),
                    LiveState::Closed => return Glance::End(End::Closed),
                    LiveState::Denied => return Glance::End(End::Permission),
                };
                match shot.frame {
                    _ if shot.picture > 0 && shot.shown.is_empty() => Glance::Blind(Blind::Outside),
                    Some(frame) => Glance::Sight(Sight { frame, picture: shot.picture, sure }),
                    None if sure => Glance::NotYet,
                    None => Glance::Blind(Blind::NoPicture),
                }
            }
            Eyes::Screen { backend, display, size, rect, clean } => {
                if self.around.locked() {
                    return Glance::Blind(Blind::Locked);
                }
                match screen(backend.as_ref(), *display, *size, *rect, *clean) {
                    Ok(frame) => Glance::Sight(Sight { frame: Arc::new(frame), picture: 0, sure: true }),
                    Err(CaptureError::PermissionDenied) => Glance::End(End::Permission),
                    Err(CaptureError::DisplayNotFound(_)) => Glance::Blind(Blind::Display),
                    Err(error) => {
                        crate::trace::log(format!("[glimpsfy] area watch: no picture: {error}"));
                        Glance::Blind(Blind::NoPicture)
                    }
                }
            }
        }
    }
}

/// The area as the screen shows it now. It means the same pixels only while its display keeps
/// its size.
fn screen(
    backend: &dyn CaptureBackend,
    id: DisplayId,
    size: LogicalRect,
    rect: LogicalRect,
    clean_desktop: bool,
) -> Result<Frame, CaptureError> {
    let gone = || CaptureError::DisplayNotFound(id);
    let now = backend.displays()?.into_iter().find(|d| d.id == id).ok_or_else(gone)?;
    if (now.frame.width - size.width).abs() >= 0.5 || (now.frame.height - size.height).abs() >= 0.5 {
        return Err(gone());
    }
    let options = CaptureOptions { shows_cursor: false, exclude_own_windows: true, clean_desktop };
    let frames = backend.capture_displays(&[id], &options)?;
    let frame = frames.into_iter().find(|(d, _)| *d == id).map(|(_, frame)| frame).ok_or_else(gone)?;
    let pixels = selection_to_frame(rect, now.frame.size(), frame.size)
        .ok_or_else(|| CaptureError::InvalidArgument("the area is outside its display".into()))?;
    frame.crop(pixels)
}
