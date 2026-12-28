//! Live pins: a pin whose image follows a part of a window (`crate::live`), instead of the still
//! every other pin shows. Owner: pins.
//!
//! - **Frames.** The core keeps the newest frame and tells the page that there is one
//!   (`pin://live`); the page fetches it through `glimpsfy-frame://pin/<id>`, no larger than it
//!   draws it, and asks for the next only after it drew the last. A slow page skips frames, and
//!   nothing queues.
//! - **The limit.** [`LIMIT`] pins may run at once. A paused one has no stream and does not
//!   count, and neither does one whose window is closed.
//! - **The end.** The view belongs to the pin: closing the pin drops it, which ends its stream.
//!   The screen's lock ends the streams too, and quitting ends all of them.

use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use glimpsfy_capture::{selection_to_frame, Frame, LogicalRect, LogicalSize, PhysicalSize, PngEffort, WindowId};
use serde::Serialize;
use tauri::{AppHandle, Emitter, EventTarget, Manager};

use super::{label, pins};
use crate::commands::capture::Selection;
use crate::commands::error::{CommandError, CommandResult};
use crate::live::system::{Rate, System};
use crate::live::{LiveShot, LiveSource, LiveState, LiveView};
use crate::windows::{Toast, ToastKind};
use crate::{frames, retake, session, windows, AppState};

/// Live pins that run at once.
pub const LIMIT: usize = 4;

/// To a live pin's page: what it shows changed. Payload: [`LivePin`].
pub const CHANGED: &str = "pin://live";

/// What `pin_open_live` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LiveOpening {
    Opened,
    /// The area does not lie in one window, so there is no window to follow.
    ManyWindows,
    /// [`LIMIT`] live pins run already.
    Limit,
}

/// What a live pin's page draws.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LivePin {
    /// Grows with every change, so a page drops a message that comes late.
    pub version: u64,
    /// Grows with every new picture; 0 while the still of the capture is all there is.
    pub picture: u64,
    pub state: LiveState,
    /// Where the newest picture is fetched from.
    pub url: String,
    /// The share of the pinned part the window still covers, from its top-left corner: 1 and 1
    /// unless the window became smaller.
    pub width: f64,
    pub height: f64,
    /// The app whose window this is.
    pub app: String,
}

/// The window and the part of it that a pin's image was captured from: all a pin needs to go live.
#[derive(Clone, Debug)]
pub(super) struct Origin {
    source: LiveSource,
    title: Option<String>,
    app: String,
}

/// The live half of a pin.
pub(super) struct LivePart {
    view: LiveView,
    window: WindowId,
    title: Option<String>,
    app: String,
    /// The size of the pinned part, in points.
    part: LogicalRect,
    token: String,
}

/// Held while a pin starts to run, so two at once cannot both take the last place.
static STARTING: Mutex<()> = Mutex::new(());

fn starting() -> MutexGuard<'static, ()> {
    STARTING.lock().unwrap_or_else(|p| p.into_inner())
}

/// Whether a pin in `state` counts toward [`LIMIT`]: it has a stream, or gets it back by itself.
fn counts(state: LiveState) -> bool {
    !matches!(state, LiveState::Paused | LiveState::Closed | LiveState::Denied | LiveState::Failed)
}

/// Whether the limit leaves no place for one more pin, `except` aside.
fn full(except: Option<u64>) -> bool {
    let pins = pins();
    let running = pins
        .iter()
        .filter(|(id, _)| Some(**id) != except)
        .filter(|(_, pin)| pin.live.as_ref().is_some_and(|live| counts(live.view.shot().state)));
    running.count() >= LIMIT
}

/// Whether this platform can follow a window.
pub fn offered() -> bool {
    crate::commands::windows::app_platform().capabilities.live_pin
}

/// Opens the overlay to choose the part of a window that opens as a new live pin.
pub fn choose(app: &AppHandle) -> CommandResult<()> {
    if !offered() {
        return Err(CommandError::not_implemented("live pins on this platform"));
    }
    // An open capture stays as it is, and what it selects is not for a live pin.
    if session::delay::is_running() || session::busy(app) {
        return Ok(());
    }
    crate::recording::present::end_drawing(app);
    session::start_for_new_live_pin(app)
}

/// Where `selection` of an open capture came from; `None` when it does not lie in one window.
pub(super) fn origin(app: &AppHandle, selection: &Selection) -> CommandResult<Option<Origin>> {
    let id = selection.capture_id;
    let state = app.state::<AppState>();
    let session = state.sessions.get(id).ok_or_else(|| CommandError::not_found(format!("capture #{}", id.0)))?;
    let display = session
        .display(selection.display_id)
        .ok_or_else(|| CommandError::not_found(format!("display {}", selection.display_id.0)))?
        .display
        .frame;
    let r = selection.rect;
    let area = LogicalRect::new(display.x + r.x, display.y + r.y, r.width, r.height);
    Ok(retake::holding(&session.all_windows, area).map(|(window, part)| Origin {
        source: LiveSource { window: window.id, part, size: window.bounds.size() },
        title: window.title.clone(),
        app: window.app_name.clone(),
    }))
}

/// Starts the live half of `pin`.
fn follow(app: &AppHandle, pin: u64, origin: Origin) -> CommandResult<LivePart> {
    let Origin { source, title, app: app_name } = origin;
    let (window, part, token) = (source.window, source.part, session::token());
    let (to, sent_token, sent_app) = (app.clone(), token.clone(), app_name.clone());
    let around = std::sync::Arc::new(System::new(app, Rate::LivePins));
    let view = LiveView::start(app.state::<AppState>().backend.clone(), around, source, move |shot| {
        let payload = describe(pin, &sent_token, &sent_app, part, shot);
        let _ = to.emit_to(EventTarget::webview_window(label(pin)), CHANGED, payload);
    })?;
    Ok(LivePart { view, window, title, app: app_name, part, token })
}

/// Opens a live pin of `selection` in place. After a reselection it takes the old pin's place.
pub fn open(app: &AppHandle, selection: &Selection) -> CommandResult<LiveOpening> {
    if !offered() {
        return Err(CommandError::not_implemented("live pins on this platform"));
    }
    let Some(origin) = origin(app, selection)? else {
        return Ok(LiveOpening::ManyWindows);
    };
    let replaced = app.state::<AppState>().sessions.get(selection.capture_id).and_then(|session| session.live_pin);
    let _one = starting();
    if full(replaced) {
        return Ok(LiveOpening::Limit);
    }

    let (bytes, name, anchor, scale) = super::area_image(app, selection)?;
    super::open_image(app, bytes, name, anchor, scale, None, Some(|pin| follow(app, pin, origin)))?;
    if let Some(old) = replaced {
        super::close(app, old);
    }
    tell_indicator(app);
    Ok(LiveOpening::Opened)
}

/// Whether the frozen pin can go live: its image came from one window, which is still open.
pub fn can_go_live(app: &AppHandle, id: u64) -> CommandResult<bool> {
    let window = {
        let pins = pins();
        let pin = pins.get(&id).ok_or_else(|| CommandError::not_found(format!("pin #{id}")))?;
        match &pin.origin {
            Some(origin) if pin.live.is_none() => origin.source.window,
            _ => return Ok(false),
        }
    };
    Ok(app.state::<AppState>().backend.window_presence(window)?.is_some())
}

/// Turns a frozen pin into a live one of the same part, in place. `false` when the limit keeps it
/// frozen.
pub fn go_live(app: &AppHandle, id: u64) -> CommandResult<bool> {
    let _one = starting();
    let origin = {
        let pins = pins();
        let pin = pins.get(&id).ok_or_else(|| CommandError::not_found(format!("pin #{id}")))?;
        if pin.live.is_some() {
            return Ok(true);
        }
        pin.origin.clone().ok_or_else(|| CommandError::not_found("the window this pin was captured from"))?
    };
    if full(None) {
        windows::toast(app, None, Toast::new(ToastKind::LivePinLimit));
        return Ok(false);
    }
    let part_alone = part_alone(id)?;
    let part = follow(app, id, origin)?;
    match pins().get_mut(&id) {
        Some(pin) => {
            if let Some((size, png)) = part_alone {
                let part = pin.file.with_file_name(format!("{id}-part.png"));
                std::fs::write(&part, png)?;
                let old = std::mem::replace(&mut pin.file, part);
                let _ = std::fs::remove_file(old);
                (pin.info.pixel_width, pin.info.pixel_height) = (size.width, size.height);
                (pin.info.body, pin.info.image_type) = (None, super::ImageType::Png);
            }
            pin.live = Some(part);
            pin.info.live = true;
        }
        // The pin was closed meanwhile, and the view ends with `part`.
        None => return Ok(false),
    }
    tell_indicator(app);
    Ok(true)
}

/// The selected part cut out of a frozen pin's image that came with the window's shadow, because
/// the live picture has none. `None` when the image is that part already.
fn part_alone(id: u64) -> CommandResult<Option<(PhysicalSize, Vec<u8>)>> {
    let (file, info) = {
        let pins = pins();
        let pin = pins.get(&id).ok_or_else(|| CommandError::not_found(format!("pin #{id}")))?;
        (pin.file.clone(), pin.info.clone())
    };
    let Some(body) = info.body else { return Ok(None) };
    let image = crate::output::read_image(&file, Some(info.scale))?;
    let points = LogicalSize {
        width: f64::from(image.size.width) / info.scale,
        height: f64::from(image.size.height) / info.scale,
    };
    let rect = selection_to_frame(body, points, image.size)
        .ok_or_else(|| CommandError::invalid("the pinned part is outside its image"))?;
    let part = image.crop(rect)?;
    Ok(Some((part.size, part.encode_png(PngEffort::Fast)?)))
}

fn describe(pin: u64, token: &str, app: &str, part: LogicalRect, shot: &LiveShot) -> LivePin {
    let share = |shown: f64, all: f64| if shown >= all - 1.0 { 1.0 } else { (shown / all).clamp(0.0, 1.0) };
    LivePin {
        version: shot.version,
        picture: shot.picture,
        state: shot.state,
        url: frames::pin_url(pin, token),
        width: share(shot.shown.width, part.width),
        height: share(shot.shown.height, part.height),
        app: app.to_string(),
    }
}

/// macOS lights its recording indicator while a live pin runs; the first one says so.
fn tell_indicator(app: &AppHandle) {
    #[cfg(target_os = "macos")]
    {
        let state = app.state::<AppState>();
        if state.settings.read(|s| s.general.live_pins.indicator_told) {
            return;
        }
        if let Ok((saved, _)) = state.settings.update(|s| s.general.live_pins.indicator_told = true) {
            let _ = app.emit(crate::events::SETTINGS_CHANGED, saved);
        }
        windows::toast(app, None, Toast::new(ToastKind::LivePinIndicator));
    }
    #[cfg(not(target_os = "macos"))]
    let _ = app;
}

/// What the pin shows now; `None` for a frozen pin.
pub fn now(id: u64) -> CommandResult<Option<LivePin>> {
    let pins = pins();
    let pin = pins.get(&id).ok_or_else(|| CommandError::not_found(format!("pin #{id}")))?;
    Ok(pin.live.as_ref().map(|l| describe(id, &l.token, &l.app, l.part, &l.view.shot())))
}

/// Pauses the pin or lets it go on; going on also tries a pin again that failed. `false` when
/// the limit keeps it from going on.
pub fn pause(app: &AppHandle, id: u64, paused: bool) -> CommandResult<bool> {
    let _one = starting();
    if !paused && full(Some(id)) {
        windows::toast(app, None, Toast::new(ToastKind::LivePinLimit));
        return Ok(false);
    }
    let pins = pins();
    let live = pins.get(&id).and_then(|pin| pin.live.as_ref());
    let live = live.ok_or_else(|| CommandError::not_found(format!("live pin #{id}")))?;
    live.view.set_paused(paused);
    if !paused {
        live.view.again();
    }
    Ok(true)
}

/// Brings the pin's window forward. Blocks when the app hangs.
pub fn go_to_source(app: &AppHandle, id: u64) -> CommandResult<bool> {
    let (window, title) = {
        let pins = pins();
        let live = pins.get(&id).and_then(|pin| pin.live.as_ref());
        let live = live.ok_or_else(|| CommandError::not_found(format!("live pin #{id}")))?;
        (live.window, live.title.clone())
    };
    let presence = app.state::<AppState>().backend.window_presence(window)?;
    let Some(presence) = presence else { return Ok(false) };
    #[cfg(target_os = "macos")]
    return Ok(crate::macos::raise::bring_forward(presence.pid, presence.bounds, title.as_deref()));
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (presence, title);
        Ok(crate::desktop::live::bring_forward(window))
    }
}

/// Opens the overlay to choose the pin's part again.
pub fn reselect(app: &AppHandle, id: u64) -> CommandResult<()> {
    session::start_for_live_pin(app, id)
}

pub fn is_open(id: u64) -> bool {
    pins().contains_key(&id)
}

/// The newest frame as a BMP, about `width` pixels wide when it is much larger than that. A
/// little too large is sent as it is, because the page scales better than it would cost here.
pub fn frame_bmp(id: u64, token: &str, width: u32) -> Option<Vec<u8>> {
    let frame = {
        let pins = pins();
        let live = pins.get(&id)?.live.as_ref().filter(|live| live.token == token)?;
        live.view.shot().frame?
    };
    let size = frame.size;
    if width >= 16 && f64::from(width) < f64::from(size.width) * 0.75 {
        let height = (u64::from(size.height) * u64::from(width)).div_ceil(u64::from(size.width)) as u32;
        return Some(frame.resized(PhysicalSize::new(width, height)).to_bmp());
    }
    Some(frame.to_bmp())
}

/// The frame a live pin shows now as a PNG, for Copy, Save and Edit; `None` while it shows the
/// still it opened with.
pub(super) fn still(live: &LivePart) -> CommandResult<Option<std::sync::Arc<Frame>>> {
    let shot = live.view.shot();
    if shot.frame.is_some() && shot.shown.is_empty() {
        return Err(CommandError::not_found("nothing of the pinned part is left in its window"));
    }
    Ok(shot.frame)
}

/// Writes `frame` next to the pin's image, into a file of its own, so what the editor opened
/// stays what it was.
pub(super) fn write_still(folder: &std::path::Path, id: u64, frame: &Frame) -> CommandResult<std::path::PathBuf> {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let file = folder.join(format!("{id}-frame-{}.png", NEXT.fetch_add(1, Ordering::SeqCst)));
    std::fs::File::create_new(&file)?.write_all(&frame.encode_png(PngEffort::Fast)?)?;
    Ok(file)
}

/// Makes every view look at the lock and at its window now. Only macOS tells of the lock.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn look_all() {
    for pin in pins().values() {
        if let Some(live) = &pin.live {
            live.view.look();
        }
    }
}

/// Ends every stream: the app quits.
pub fn end_all() {
    for pin in pins().values() {
        if let Some(live) = &pin.live {
            live.view.stop();
        }
    }
}
