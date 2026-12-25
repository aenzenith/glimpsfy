//! The watch's mark on the screen: an outline around the area for its first two seconds, and the
//! tag at its corner that says how long the watch has run and stops it with a click. It owns the
//! `watch-tag` window, a panel that never takes the keyboard and is left out of captures.
//!
//! The window is no larger than what it draws, because a transparent window still takes the
//! clicks over it: while the outline shows, every click passes through, and afterwards the window
//! is the tag alone.

use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use glimpsfy_capture::LogicalRect;
use serde::Serialize;
use tauri::{AppHandle, Emitter, EventTarget, Manager, WebviewWindow};

use crate::{trace, windows};

pub const LABEL: &str = "watch-tag";
/// To the tag's page: what the window shows. Payload: [`TagView`].
pub const VIEW: &str = "capture://watch-tag";

/// How long the outline stays.
const OUTLINE_FOR: Duration = Duration::from_secs(2);
/// The outline's room around the area, the tag's height, and its distance to the area.
const ROOM: f64 = 4.0;
const HEIGHT: f64 = 26.0;
const GAP: f64 = 6.0;
/// The tag's width until its page has measured it.
const WIDTH: f64 = 200.0;

/// What the tag's page draws, in points of its window.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TagView {
    pub outline: Option<LogicalRect>,
    /// The tag's distance to the window's right edge and its top.
    pub right: f64,
    pub top: f64,
}

#[derive(Default)]
struct Shown {
    generation: u64,
    /// No watch up to this one shows its tag any more.
    closed: u64,
    since: Option<Instant>,
    width: f64,
    area: Option<LogicalRect>,
    /// What the window was last given, so an unmoved area costs nothing.
    last: Option<(LogicalRect, TagView)>,
}

static SHOWN: Mutex<Shown> =
    Mutex::new(Shown { generation: 0, closed: 0, since: None, width: WIDTH, area: None, last: None });

fn shown() -> MutexGuard<'static, Shown> {
    SHOWN.lock().unwrap_or_else(|p| p.into_inner())
}

/// Where the window goes and what it shows for `area` on a screen whose usable part is `usable`:
/// the tag above the area's right corner, else under it, else inside.
fn layout(area: LogicalRect, usable: LogicalRect, width: f64, outlined: bool) -> Option<(LogicalRect, TagView)> {
    let above = area.y - GAP - HEIGHT;
    let below = area.bottom() + GAP;
    let y = if above >= usable.y {
        above
    } else if below + HEIGHT <= usable.bottom() {
        below
    } else if crate::commands::windows::app_platform().capabilities.capture_exclusion {
        area.y.max(usable.y) + GAP
    } else {
        // Inside, the running seconds would be a part of what is watched.
        return None;
    };
    let right = (area.right() - GAP).min(usable.right() - GAP).max(usable.x + width);
    let tag = LogicalRect::new(right - width, y, width, HEIGHT);
    if !outlined {
        return Some((tag, TagView { outline: None, right: 0.0, top: 0.0 }));
    }
    let outline = LogicalRect::new(area.x - ROOM, area.y - ROOM, area.width + 2.0 * ROOM, area.height + 2.0 * ROOM);
    let (x, top) = (outline.x.min(tag.x), outline.y.min(tag.y));
    let (end, bottom) = (outline.right().max(tag.right()), outline.bottom().max(tag.bottom()));
    let window = LogicalRect::new(x, top, end - x, bottom - top);
    let view = TagView {
        outline: Some(LogicalRect::new(area.x - x, area.y - top, area.width, area.height)),
        right: end - tag.right(),
        top: tag.y - top,
    };
    Some((window, view))
}

fn window(app: &AppHandle) -> Option<WebviewWindow> {
    if let Some(window) = app.get_webview_window(LABEL) {
        return Some(window);
    }
    let window = windows::build_panel(app, LABEL, "Glimpsfy")
        .inspect_err(|error| trace::log(format!("[glimpsfy] the watch's tag: {error}")))
        .ok()?;
    #[cfg(target_os = "macos")]
    {
        let panel = window.clone();
        crate::macos::on_main(app, move |mtm| crate::macos::tag::setup(&panel, mtm));
    }
    #[cfg(not(target_os = "macos"))]
    crate::desktop::recording::setup_panel(&window, crate::desktop::recording::Panel::BubbleControls);
    Some(window)
}

/// Puts the tag of the watch `generation` at `area` (global points), or hides it for `None`.
/// Never call it with the watch's lock held: making the window waits for the main thread.
pub fn place(app: &AppHandle, generation: u64, area: Option<LogicalRect>) {
    let Some(window) = window(app) else { return };
    {
        let mut shown = shown();
        if generation <= shown.closed || generation < shown.generation {
            return;
        }
        if shown.generation != generation {
            (shown.generation, shown.since, shown.last) = (generation, Some(Instant::now()), None);
        }
        shown.area = area;
    }
    draw(app, window);
}

/// The page measured the tag.
pub fn fit(app: &AppHandle, width: f64) {
    shown().width = width.clamp(HEIGHT, 480.0).ceil();
    if let Some(window) = app.get_webview_window(LABEL) {
        draw(app, window);
    }
}

/// What the window shows now, for a page that has just loaded.
pub fn view() -> Option<TagView> {
    shown().last.map(|(_, view)| view)
}

/// Hides the tag of the watch `generation`, which ended, for good.
pub fn hide(app: &AppHandle, generation: u64) {
    {
        let mut shown = shown();
        shown.closed = generation.max(shown.closed);
        if shown.generation > generation {
            return;
        }
        (shown.area, shown.last) = (None, None);
    }
    if let Some(window) = app.get_webview_window(LABEL) {
        draw(app, window);
    }
}

fn draw(app: &AppHandle, window: WebviewWindow) {
    let handle = app.clone();
    #[cfg(target_os = "macos")]
    crate::macos::on_main(app, move |mtm| draw_now(&handle, &window, mtm));
    #[cfg(not(target_os = "macos"))]
    crate::desktop::on_main(move || draw_now(&handle, &window));
}

/// On the main thread, with what is wanted by then, so a late call never brings a tag back.
fn draw_now(app: &AppHandle, window: &WebviewWindow, #[cfg(target_os = "macos")] mtm: objc2::MainThreadMarker) {
    let area = shown().area;
    let usable = area.and_then(|area| {
        let middle = Some((area.x + area.width / 2.0, area.y + area.height / 2.0));
        #[cfg(target_os = "macos")]
        return crate::macos::screen_area(middle, mtm).map(|(usable, _)| usable);
        #[cfg(not(target_os = "macos"))]
        crate::desktop::screen_area(middle).map(|(usable, _)| usable)
    });
    let next = {
        let mut shown = shown();
        let outlined = shown.since.is_some_and(|since| since.elapsed() < OUTLINE_FOR);
        let next = shown.area.zip(usable).and_then(|(area, usable)| layout(area, usable, shown.width, outlined));
        if next.is_some() && next == shown.last {
            return;
        }
        shown.last = next;
        next
    };
    let Some((frame, view)) = next else {
        #[cfg(target_os = "macos")]
        crate::macos::recording::hide(window, mtm);
        #[cfg(not(target_os = "macos"))]
        crate::desktop::recording::hide(window);
        return;
    };
    let _ = app.emit_to(EventTarget::webview_window(LABEL), VIEW, view);
    #[cfg(target_os = "macos")]
    crate::macos::recording::show(window, frame, false, view.outline.is_some(), mtm);
    #[cfg(not(target_os = "macos"))]
    crate::desktop::recording::show(window, frame, false, view.outline.is_some());
}
