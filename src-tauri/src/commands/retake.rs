//! Retake: captures the window of an older capture again, so its drawings can move onto the new
//! image. Owner: history and annotation.
//!
//! The review window (`src/editor/Retake.vue`) works on one entry at a time. The core finds the
//! windows that may be the one, captures the chosen one without an overlay and keeps the frame;
//! the page reads the words of both images, moves the drawings and shows the result. Nothing is
//! written until the user accepts: the new image then becomes an image of the editor
//! (`render::keep_retake`), so it is saved, recorded and edited like any other, as an entry of
//! its own that names the old one. The old entry and its files are never written to.

use std::sync::{Arc, Mutex, MutexGuard};

use glimpsfy_capture::{
    Frame, LogicalRect, PhysicalRect, WindowCaptureOptions, WindowId, WindowInfo, WindowListOptions,
};
use glimpsfy_history::{Entry, EntryId, EntryKind, TakenFrom, TextBox};
use serde::{Deserialize, Serialize};
use tauri::ipc::Response;
use tauri::{AppHandle, Emitter, EventTarget, Manager};

use super::error::{CommandError, CommandResult};
use super::render::{self, EditorEncoding, EditorImage};
use super::windows::WindowKind;
use crate::retake::{area_in, likeness, Place};
use crate::settings::WindowBackground;
use crate::AppState;

/// Events this area owns. The TypeScript copy is in `src/lib/api/retake.ts`.
pub mod events {
    /// To the review window: another capture is to be retaken. Payload: `RetakeSubject`.
    pub const RETAKE_OPENED: &str = "retake://opened";
}

/// What to take again.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RetakeSource {
    Entry {
        entry_id: EntryId,
    },
    /// The editor's image, with its drawings as they are now. `not_found` when the history has no
    /// entry for it.
    Editor {
        token: String,
        document: Option<String>,
    },
}

/// The old capture, as the review window shows it.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetakeSubject {
    /// Changes with every opening, so a late answer never belongs to another capture.
    pub token: String,
    pub entry_id: EntryId,
    pub name: String,
    pub created_at_ms: i64,
    pub app_name: Option<String>,
    pub window_title: Option<String>,
    /// How to read `retake_image`, as `EditorImage` says it.
    pub encoding: EditorEncoding,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub color_space: glimpsfy_capture::ColorSpace,
    pub scale: f64,
    /// The drawings over the image, or `None` when they are part of its pixels or there are none.
    pub document: Option<String>,
    /// The place in the window is known; without it the user selects the area once.
    pub area_known: bool,
}

/// A window that may be the one to capture.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetakeWindow {
    pub id: WindowId,
    pub app_name: String,
    pub title: Option<String>,
    /// Its title is the one the old capture had.
    pub same_title: bool,
}

/// The window just captured. Its pixels are `retake_frame`'s.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RetakeShot {
    pub width: u32,
    pub height: u32,
    pub color_space: glimpsfy_capture::ColorSpace,
    pub scale: f64,
    /// The part of the window the old capture showed, in the frame's pixels; `None` when the old
    /// capture does not say.
    pub area: Option<PhysicalRect>,
}

struct Shot {
    frame: Arc<Frame>,
    window: WindowInfo,
    whole: bool,
    taken_at_ms: i64,
}

struct Open {
    subject: RetakeSubject,
    entry: Entry,
    taken_from: Option<TakenFrom>,
    image: render::RetakeImage,
    shot: Option<Shot>,
}

static OPEN: Mutex<Option<Open>> = Mutex::new(None);

fn open() -> MutexGuard<'static, Option<Open>> {
    OPEN.lock().unwrap_or_else(|p| p.into_inner())
}

/// Runs `with` on the open retake when it is still the one `token` names.
fn with_open<T>(token: &str, with: impl FnOnce(&mut Open) -> CommandResult<T>) -> CommandResult<T> {
    match open().as_mut().filter(|o| o.subject.token == token) {
        Some(found) => with(found),
        None => Err(CommandError::not_found("the retake is no longer open")),
    }
}

/// Opens the review window on a screenshot of the history. `not_found` when the capture or its
/// file is gone, `invalid_argument` for an entry that is not a screenshot.
#[tauri::command]
pub async fn retake_open(app: AppHandle, source: RetakeSource) -> CommandResult<RetakeSubject> {
    let handle = app.clone();
    let subject = render::off_main(move || {
        let store = super::history::store(&handle)?;
        let (entry, image, document, taken_from) = match source {
            RetakeSource::Entry { entry_id } => {
                let entry = store.get(&entry_id)?;
                let opened = super::history::editor_source(&entry)?;
                let image = render::RetakeImage::File(Arc::new(std::fs::read(&opened.image)?));
                let taken = entry.taken_from.clone();
                (entry, image, opened.document, taken)
            }
            RetakeSource::Editor { token, document } => {
                let (entry_id, image, taken) = render::retake_source(&token, document.as_deref())?;
                (store.get(&entry_id)?, image, document, taken)
            }
        };
        if entry.kind != EntryKind::Screenshot {
            return Err(CommandError::invalid(format!("{} is not a screenshot", entry.id)));
        }
        // The drawings say how many pixels a point has under them (see `editor_open_entry`).
        let drawn = document.as_deref().and_then(|d| glimpsfy_annotate::Document::from_json(d).ok());
        let facts = image.facts(drawn.map(|d| d.scale).or(entry.scale));
        let subject = RetakeSubject {
            token: render::token(),
            entry_id: entry.id.clone(),
            name: super::history::display_name(&handle, &entry),
            created_at_ms: entry.created_at_ms,
            app_name: taken_from.as_ref().map(|t| t.app_name.clone()).or_else(|| entry.source.app_name.clone()),
            window_title: match &taken_from {
                Some(taken) => taken.window_title.clone(),
                None => entry.source.window_title.clone(),
            },
            encoding: facts.encoding,
            width: facts.size.map(|s| s.0),
            height: facts.size.map(|s| s.1),
            color_space: facts.color_space,
            scale: facts.scale,
            document,
            area_known: taken_from.is_some(),
        };
        *open() = Some(Open { subject: subject.clone(), entry, taken_from, image, shot: None });
        Ok(subject)
    })
    .await?;
    show(&app);
    let label = WindowKind::Retake.label();
    let _ = app.emit_to(EventTarget::webview_window(label), events::RETAKE_OPENED, subject.clone());
    Ok(subject)
}

/// Opens the review window. Two images of a whole window must not stay in memory after it is
/// closed, so they go with the request to close; a capture opened between that request and the
/// window's end gets a window of its own.
fn show(app: &AppHandle) {
    let label = WindowKind::Retake.label();
    let made = app.get_webview_window(label).is_none();
    crate::windows::open(app, WindowKind::Retake);
    if let (true, Some(window)) = (made, app.get_webview_window(label)) {
        let app = app.clone();
        window.on_window_event(move |event| match event {
            tauri::WindowEvent::CloseRequested { .. } => *open() = None,
            tauri::WindowEvent::Destroyed => {
                render::drop_unseen();
                if open().is_some() {
                    let app = app.clone();
                    tauri::async_runtime::spawn_blocking(move || show(&app));
                }
            }
            _ => {}
        });
    }
}

/// The open retake, for a page that loads after `retake://opened` was sent.
#[tauri::command]
pub fn retake_pending() -> Option<RetakeSubject> {
    open().as_ref().map(|o| o.subject.clone())
}

/// The old image without its drawings, as raw bytes (see `RetakeSubject::encoding`).
#[tauri::command]
pub async fn retake_image(token: String) -> CommandResult<Response> {
    let image = with_open(&token, |o| Ok(o.image.clone()))?;
    render::off_main(move || Ok(Response::new(image.bytes()))).await
}

/// The windows on screen that may be the captured one, the closest title first: those of the same
/// app, or with `every` all that can be captured. macOS lists only windows of the current Space
/// that are not minimised, so an empty list says no more than that.
#[tauri::command]
pub async fn retake_windows(app: AppHandle, token: String, every: bool) -> CommandResult<Vec<RetakeWindow>> {
    let (name, bundle, title) = with_open(&token, |o| {
        let bundle = match &o.taken_from {
            Some(taken) => taken.bundle_id.clone(),
            None => o.entry.source.bundle_id.clone(),
        };
        Ok((o.subject.app_name.clone(), bundle, o.subject.window_title.clone()))
    })?;
    render::off_main(move || {
        let windows = app.state::<AppState>().backend.windows(WindowListOptions::default())?;
        let same_app = |w: &WindowInfo| match (&bundle, &w.bundle_id) {
            (Some(old), Some(new)) => old == new,
            _ => name.as_ref().is_some_and(|n| n.eq_ignore_ascii_case(&w.app_name)),
        };
        let mut found: Vec<(f64, RetakeWindow)> = windows
            .iter()
            .filter(|w| crate::session::is_pickable(w) && !w.capture_blocked && (every || same_app(w)))
            .map(|w| {
                let alike = likeness(title.as_deref(), w.title.as_deref());
                let own = if same_app(w) { 1.0 } else { 0.0 };
                let window = RetakeWindow {
                    id: w.id,
                    app_name: w.app_name.clone(),
                    title: w.title.clone().filter(|t| !t.trim().is_empty()),
                    same_title: own > 0.0 && alike >= 1.0,
                };
                (own + alike, window)
            })
            .collect();
        // A stable sort, so equal titles stay in the order of the windows, frontmost first.
        found.sort_by(|a, b| b.0.total_cmp(&a.0));
        Ok(found.into_iter().map(|(_, window)| window).collect())
    })
    .await
}

/// Captures `window_id` on its own, also when other windows cover it, and keeps the frame.
/// `not_found` when the window is gone.
#[tauri::command]
pub async fn retake_capture(app: AppHandle, token: String, window_id: WindowId) -> CommandResult<RetakeShot> {
    let taken = with_open(&token, |o| Ok(o.taken_from.clone()))?;
    render::off_main(move || {
        let state = app.state::<AppState>();
        let window = state
            .backend
            .windows(WindowListOptions::default())?
            .into_iter()
            .find(|w| w.id == window_id)
            .ok_or_else(|| CommandError::not_found("the window"))?;
        let whole = taken.as_ref().is_some_and(|t| t.whole);
        let settings = crate::session::window_options(&state.settings.get());
        // A whole window looks as the user's window captures do. A part of one is a plain crop, so
        // the window's edge, corners and shadow must not reach into it.
        let options = if whole {
            let background = match state.settings.get().output.window_background {
                WindowBackground::White => Some([255, 255, 255]),
                WindowBackground::Transparent => None,
            };
            WindowCaptureOptions { background, ..settings }
        } else {
            WindowCaptureOptions { shows_cursor: false, include_shadow: false, border: false, ..settings }
        };
        let frame = Arc::new(state.backend.capture_window(window.id, &options)?);
        let all = PhysicalRect::new(0, 0, frame.size.width, frame.size.height);
        let area = match &taken {
            Some(_) if whole => Some(all),
            Some(taken) => area_in(taken, window.bounds.size(), frame.size),
            None => None,
        };
        let shot = RetakeShot {
            width: frame.size.width,
            height: frame.size.height,
            color_space: frame.color.space,
            scale: frame.scale.0,
            area,
        };
        let taken_at_ms = chrono::Utc::now().timestamp_millis();
        with_open(&token, |o| {
            o.shot = Some(Shot { frame, window, whole, taken_at_ms });
            Ok(())
        })?;
        Ok(shot)
    })
    .await
}

/// The captured window's pixels as raw RGBA rows.
#[tauri::command]
pub async fn retake_frame(token: String) -> CommandResult<Response> {
    let frame = with_open(&token, |o| {
        o.shot.as_ref().map(|s| s.frame.clone()).ok_or_else(|| CommandError::not_found("no window was captured yet"))
    })?;
    render::off_main(move || Ok(Response::new(frame.to_rgba()))).await
}

/// The user accepted `area` of the captured window with `document` on it: it becomes an image of
/// the editor, whose first output adds an entry that names the old one as its previous version.
/// With `edit` the editor window opens on it; without, the page sends its output and then lets it
/// go with `editor_close`.
#[tauri::command]
pub async fn retake_accept(
    app: AppHandle,
    token: String,
    area: PhysicalRect,
    document: Option<String>,
    edit: bool,
) -> CommandResult<EditorImage> {
    if let Some(document) = &document {
        let parsed =
            glimpsfy_annotate::Document::from_json(document).map_err(|e| CommandError::invalid(e.to_string()))?;
        if (parsed.image.width, parsed.image.height) != (area.width, area.height) {
            return Err(CommandError::invalid("the document is not drawn on the area it names"));
        }
    }
    let (entry, frame, window, whole, taken_at_ms) = with_open(&token, |o| {
        let shot = o.shot.as_ref().ok_or_else(|| CommandError::not_found("no window was captured yet"))?;
        Ok((o.entry.clone(), shot.frame.clone(), shot.window.clone(), shot.whole, shot.taken_at_ms))
    })?;
    render::off_main(move || {
        let all = area == PhysicalRect::new(0, 0, frame.size.width, frame.size.height);
        let place = if whole && all {
            Place::Window(crate::retake::whole_window(&window))
        } else if whole {
            // The frame has the window's shadow around it, so an area of it is no place in the window.
            Place::Unknown
        } else {
            let (sx, sy) = (
                window.bounds.width / f64::from(frame.size.width),
                window.bounds.height / f64::from(frame.size.height),
            );
            let rect = LogicalRect::new(
                f64::from(area.x) * sx,
                f64::from(area.y) * sy,
                f64::from(area.width) * sx,
                f64::from(area.height) * sy,
            );
            let rect = TextBox { x: rect.x, y: rect.y, width: rect.width, height: rect.height };
            Place::Window(TakenFrom { rect, whole: false, ..crate::retake::whole_window(&window) })
        };
        let frame = if all { frame } else { Arc::new(frame.crop(area)?) };
        let shown = render::Retaken { window: &window, place, at_ms: taken_at_ms };
        Ok(render::keep_retake(&app, &entry, frame, document, shown, edit))
    })
    .await
}

/// Lets the captured images go before the window closes.
#[tauri::command]
pub fn retake_close(token: String) {
    let mut open = open();
    if open.as_ref().is_some_and(|o| o.subject.token == token) {
        *open = None;
    }
}
