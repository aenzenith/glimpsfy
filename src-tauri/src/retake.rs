//! Retake: which part of which window a capture shows, and the drawings of a capture on their way
//! to the history. Both are what a later capture of the same place needs.
//!
//! A capture's area is kept relative to the one window it lies in, in logical points, so the
//! window may have moved, or sit on another display, when it is captured again. An area over
//! several windows, or over the desktop, has no such window and is not kept.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use glimpsfy_capture::{Frame, LogicalRect, LogicalSize, PhysicalRect, PhysicalSize, WindowInfo};
use glimpsfy_history::{TakenFrom, TextBox};

use crate::commands::capture::CaptureId;
use crate::commands::error::{CommandError, CommandResult};
use crate::session::is_pickable;

/// A rounded edge may put an area this far (in points) outside the window it was drawn in.
const EDGE: f64 = 1.5;

/// The window `area` (global, logical) lies in, and where in it. The windows are listed frontmost
/// first; the first one the area touches must hold all of it, because a part of the area that
/// shows another window could not be captured again from this one.
pub fn window_under(windows: &[WindowInfo], area: LogicalRect) -> Option<TakenFrom> {
    let (window, rect) = holding(windows, area)?;
    Some(taken(window, rect))
}

/// The window itself that holds `area` as [`window_under`] says, and the part of it, in points
/// from its top-left corner.
pub fn holding(windows: &[WindowInfo], area: LogicalRect) -> Option<(&WindowInfo, LogicalRect)> {
    if area.is_empty() {
        return None;
    }
    // A neighbour that only touches the area's rounded edge does not count.
    let core = LogicalRect::new(
        area.x + EDGE.min(area.width / 4.0),
        area.y + EDGE.min(area.height / 4.0),
        (area.width - 2.0 * EDGE).max(area.width / 2.0),
        (area.height - 2.0 * EDGE).max(area.height / 2.0),
    );
    let window = windows.iter().filter(|w| is_pickable(w)).find(|w| w.bounds.intersection(&core).is_some())?;
    let rect = fits(&area.relative_to(window.bounds.origin()), window.bounds.width, window.bounds.height)?;
    Some((window, rect))
}

/// All of `window`, captured on its own.
pub fn whole_window(window: &WindowInfo) -> TakenFrom {
    let rect = LogicalRect::new(0.0, 0.0, window.bounds.width, window.bounds.height);
    TakenFrom { whole: true, ..taken(window, rect) }
}

/// `rect` cut to a window of `width × height`, when it lies in it but for the rounding.
fn fits(rect: &LogicalRect, width: f64, height: f64) -> Option<LogicalRect> {
    let inside = rect.x >= -EDGE && rect.y >= -EDGE && rect.right() <= width + EDGE && rect.bottom() <= height + EDGE;
    inside.then(|| rect.intersection(&LogicalRect::new(0.0, 0.0, width, height))).flatten()
}

fn taken(window: &WindowInfo, rect: LogicalRect) -> TakenFrom {
    TakenFrom {
        app_name: window.app_name.clone(),
        bundle_id: window.bundle_id.clone(),
        window_title: window.title.clone(),
        window_width: window.bounds.width,
        window_height: window.bounds.height,
        rect: TextBox { x: rect.x, y: rect.y, width: rect.width, height: rect.height },
        whole: false,
    }
}

/// Whether an entry's flat image is its place in the window and no more. A beautified image has
/// room around it, so a crop of it says nothing about the window.
pub fn shows_only_its_place(entry: &glimpsfy_history::Entry) -> bool {
    let (Some(taken), Some(size)) = (&entry.taken_from, entry.size) else { return false };
    let scale = entry.scale.filter(|s| *s > 0.0).unwrap_or(1.0);
    let near = |pixels: u32, points: f64| (f64::from(pixels) / scale - points).abs() <= 2.0 * EDGE;
    taken.whole || (near(size.width, taken.rect.width) && near(size.height, taken.rect.height))
}

/// What an image open in the editor shows of the screen, from which the place of each output's
/// crop follows.
#[derive(Clone, Debug, Default)]
pub enum Place {
    #[default]
    Unknown,
    /// The whole frame of a display: its place in the desktop and the windows on it.
    Screen { frame: LogicalRect, windows: Arc<Vec<WindowInfo>> },
    /// A part of a window. The image may reach past the window's edges.
    Window(TakenFrom),
}

/// A part of an image, each value a fraction of the image's width or height.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Part {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Part {
    pub const ALL: Part = Part { x: 0.0, y: 0.0, width: 1.0, height: 1.0 };

    /// The part `document` exports of its image: its crop, or all of it.
    pub fn of_document(document: Option<&glimpsfy_annotate::Document>) -> Option<Part> {
        let Some(document) = document else { return Some(Part::ALL) };
        let area = document.export_area()?;
        let (w, h) = (document.image.width as f64, document.image.height as f64);
        Some(Part { x: area.x / w, y: area.y / h, width: area.width / w, height: area.height / h })
    }

    fn is_all(&self) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() < 0.002;
        near(self.x, 0.0) && near(self.y, 0.0) && near(self.width, 1.0) && near(self.height, 1.0)
    }
}

impl Place {
    /// The place of an entry's image under its drawings: `part` of that image is what the entry
    /// shows, and `taken` is where that part lies.
    pub fn of_entry(taken: Option<TakenFrom>, part: Option<Part>) -> Place {
        let (Some(taken), Some(part)) = (taken, part) else { return Place::Unknown };
        if part.is_all() {
            return Place::Window(taken);
        }
        if taken.whole || part.width <= 0.0 || part.height <= 0.0 {
            return Place::Unknown;
        }
        let (width, height) = (taken.rect.width / part.width, taken.rect.height / part.height);
        let rect = TextBox { x: taken.rect.x - part.x * width, y: taken.rect.y - part.y * height, width, height };
        Place::Window(TakenFrom { rect, ..taken })
    }

    /// Where `part` of the image lies.
    pub fn part(&self, part: Part) -> Option<TakenFrom> {
        let cut = |x: f64, y: f64, width: f64, height: f64| {
            LogicalRect::new(x + part.x * width, y + part.y * height, part.width * width, part.height * height)
        };
        match self {
            Place::Unknown => None,
            Place::Screen { frame, windows } => window_under(windows, cut(frame.x, frame.y, frame.width, frame.height)),
            Place::Window(taken) if part.is_all() && taken.whole => Some(taken.clone()),
            Place::Window(taken) if taken.whole => None,
            Place::Window(taken) => {
                let r = &taken.rect;
                let rect = fits(&cut(r.x, r.y, r.width, r.height), taken.window_width, taken.window_height)?;
                let rect = TextBox { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
                Some(TakenFrom { rect, ..taken.clone() })
            }
        }
    }
}

// ---------------------------------------------------------------------- finding the place again

/// The part of a window that `taken` names, in the pixels of a capture of that window as it is
/// now. The area keeps its distance from the window's top left corner; one that reached the right
/// or the bottom edge still reaches it when the window has another size. `None` when the window
/// is now too small to show any of it.
pub fn area_in(taken: &TakenFrom, window: LogicalSize, frame: PhysicalSize) -> Option<PhysicalRect> {
    let r = &taken.rect;
    let (mut right, mut bottom) = (r.x + r.width, r.y + r.height);
    if right >= taken.window_width - EDGE {
        right = window.width;
    }
    if bottom >= taken.window_height - EDGE {
        bottom = window.height;
    }
    let (sx, sy) = (f64::from(frame.width) / window.width, f64::from(frame.height) / window.height);
    let at = |v: f64, max: u32| v.round().clamp(0.0, f64::from(max)) as i32;
    let (x0, y0) = (at(r.x * sx, frame.width), at(r.y * sy, frame.height));
    let (x1, y1) = (at(right * sx, frame.width), at(bottom * sy, frame.height));
    // A sliver holds nothing of what the old image showed.
    let usable = f64::from(x1 - x0) >= 8.0 * sx && f64::from(y1 - y0) >= 8.0 * sy;
    usable.then(|| PhysicalRect::new(x0, y0, (x1 - x0) as u32, (y1 - y0) as u32))
}

/// How much two window titles share, from 0 to 1 for the same title: titles change with the page,
/// a counter or an unsaved mark, and the closest one is offered first.
pub fn likeness(old: Option<&str>, new: Option<&str>) -> f64 {
    let words = |t: &str| {
        t.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect()
    };
    let (Some(old), Some(new)) = (old, new) else { return 0.0 };
    if old.trim() == new.trim() {
        return 1.0;
    }
    let (a, mut b): (Vec<String>, Vec<String>) = (words(old), words(new));
    let total = a.len() + b.len();
    if total == 0 {
        return 0.0;
    }
    let shared = a.iter().filter(|w| b.iter().position(|other| other == *w).map(|at| b.swap_remove(at)).is_some());
    // Equal words in another order or with other marks between them are close, yet not the same.
    (2.0 * shared.count() as f64 / total as f64).min(0.99)
}

// -------------------------------------------------------------------- the drawings of a capture

/// The overlay's drawings, as the page sent them before an output: the document, and the part of
/// the display's frame its image is.
#[derive(Clone, Debug)]
pub struct CaptureDrawing {
    pub display: glimpsfy_capture::DisplayId,
    pub document: String,
    pub area: PhysicalRect,
}

/// What the history keeps of a capture that left with drawings, besides the flattened image.
pub struct CaptureEdit {
    /// The document and the image its drawings sit on.
    pub drawing: Option<(String, Frame)>,
    pub taken_from: Option<TakenFrom>,
}

/// The edits of captures on their way to the history. Each holds a frame, so only the last two
/// wait; a delivery that failed leaves one behind until then.
static EDITS: Mutex<VecDeque<(CaptureId, CaptureEdit)>> = Mutex::new(VecDeque::new());

pub fn keep_edit(id: CaptureId, edit: CaptureEdit) {
    let mut edits = EDITS.lock().unwrap_or_else(|p| p.into_inner());
    edits.retain(|(other, _)| *other != id);
    edits.push_back((id, edit));
    while edits.len() > 2 {
        edits.pop_front();
    }
}

pub fn take_edit(id: CaptureId) -> Option<CaptureEdit> {
    let mut edits = EDITS.lock().unwrap_or_else(|p| p.into_inner());
    let at = edits.iter().position(|(other, _)| *other == id)?;
    edits.remove(at).map(|(_, edit)| edit)
}

/// The document with the capture's beautify style, and the pixels of `frame` under it.
pub fn drawing_of(
    drawing: &CaptureDrawing,
    frame: &Frame,
    beautify: Option<glimpsfy_annotate::BeautifyStyle>,
) -> CommandResult<(String, Frame)> {
    let mut document =
        glimpsfy_annotate::Document::from_json(&drawing.document).map_err(|e| CommandError::invalid(e.to_string()))?;
    if (document.image.width, document.image.height) != (drawing.area.width, drawing.area.height) {
        return Err(CommandError::invalid("the document is not drawn on the area it names"));
    }
    document.beautify = beautify;
    let json = document.to_json().map_err(|e| CommandError::internal(e.to_string()))?;
    Ok((json, frame.crop(drawing.area)?))
}
