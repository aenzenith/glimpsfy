//! A window's own stream for a live view of a part of it: a live pin and an area watch.
//!
//! A recording's window stream crops the display to the place the window had when the take began.
//! A live view needs the other kind: a stream bound to the window itself, which goes on while
//! other windows cover it and while it moves. It delivers small frames, only the asked part of the
//! window, and it says what the system says between frames (idle, blank, suspended), so the one
//! who shows them can tell an unchanged window from one the system no longer draws.

use crate::display::WindowId;
use crate::error::CaptureError;
use crate::error::Result;
use crate::frame::Frame;
use crate::geometry::{selection_to_frame, LogicalRect, LogicalSize, PhysicalRect, PhysicalSize};

/// What a live stream follows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LiveConfig {
    pub window: WindowId,
    /// The part of the window to deliver, in points from the window's top-left corner. It keeps
    /// that distance when the window is resized.
    pub part: LogicalRect,
    /// Frames per second at most; an unchanged window sends none.
    pub fps: u32,
}

/// One new picture of the part.
#[derive(Clone, Debug)]
pub struct LiveFrame {
    /// The pixels of `shown`, in memory, sRGB.
    pub frame: Frame,
    /// The window's size now, in points.
    pub window: LogicalSize,
    /// The part of the window `frame` holds: the asked part, cut to the window.
    pub shown: LogicalRect,
}

/// What the system says about a frame it sends without a new picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LiveSignal {
    /// Nothing in the window changed: the last picture still holds.
    Idle,
    /// The system sent a frame without content, so the last picture may no longer hold.
    Blank,
    /// The system suspended the stream, so the last picture may no longer hold.
    Suspended,
    /// The window is so small now that nothing of the part is left in it.
    Outside(LogicalSize),
}

/// Receives what a live stream delivers, on the backend's threads.
pub trait LiveSink: Send + Sync {
    fn frame(&self, frame: LiveFrame);
    fn signal(&self, signal: LiveSignal);
    /// The stream ended by itself, with the reason. A stop the owner asked for is not reported.
    fn failed(&self, error: CaptureError);
}

/// A running or stopped live stream. Dropping it stops it. Both calls may wait for the system, so
/// they run on a worker thread.
pub trait LiveStream: Send {
    fn start(&mut self) -> Result<()>;
    fn stop(&mut self);
}

/// How a window stands on the desktop now, read from the window list, which needs no permission.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WindowPresence {
    pub pid: i32,
    /// The window's frame in the global desktop space, in points.
    pub bounds: LogicalRect,
    /// The system draws the window on the desktop the user looks at.
    pub on_screen: bool,
    /// Whether the window is minimised, where the system tells it; macOS does not, it only says
    /// that the window is not on screen.
    pub minimised: Option<bool>,
}

/// The pixels of `part` in a picture of the whole window: `content` is where the window lies in
/// the delivered surface. Answers the pixels and the part of the window they show, or `None` when
/// nothing of the part is left in the window.
pub fn part_in(part: LogicalRect, window: LogicalSize, content: PhysicalRect) -> Option<(PhysicalRect, LogicalRect)> {
    let whole = LogicalRect::new(0.0, 0.0, window.width, window.height);
    let shown = part.intersection(&whole).filter(|r| r.width >= 1.0 && r.height >= 1.0)?;
    let crop = selection_to_frame(shown, window, PhysicalSize::new(content.width, content.height))?;
    let crop = PhysicalRect::new(content.x + crop.x, content.y + crop.y, crop.width, crop.height);
    Some((crop, shown))
}
