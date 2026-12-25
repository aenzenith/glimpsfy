//! Voice notes in the overlay and the editor: V pressed, released and taken back, and what the
//! cards for a missing model or permission do. Owner: annotation; the microphone and the reading
//! are `voice_note.rs`.

use std::time::UNIX_EPOCH;

use glimpsfy_capture::{Frame, ImageEncoding, PngEffort};
use glimpsfy_history::EntryKind;
use tauri::ipc::Request;
use tauri::{AppHandle, Manager, WebviewWindow};

use super::capture::{CloseReason, Selection};
use super::error::{CommandError, CommandResult, ErrorCode};
use super::history::CaptureHandoff;
use super::render;
use crate::output::{self, Origin};
use crate::permissions::{self, Permission};
use crate::voice_note::{self, Held, VoiceStart};
use crate::windows::{self, Toast, ToastKind};
use crate::{session, trace, AppState};

/// Events this area owns. The TypeScript copy is in `src/lib/api/voice.ts`. Both go to the window
/// that holds the note alone.
pub mod voice_events {
    /// A note went on: it is read, written, not understood or failed. Payload:
    /// `voice_note::VoiceState`.
    pub const STATE: &str = "voice://state";
    /// The microphone's level while it listens. Payload: `voice_note::VoiceLevel`.
    pub const LEVEL: &str = "voice://level";
}

/// V (or the microphone button) went down: listens for the note `id`, or says what is missing.
/// The answer comes before the microphone runs.
#[tauri::command]
pub async fn voice_start(app: AppHandle, window: WebviewWindow, id: u64, held: Held) -> CommandResult<VoiceStart> {
    render::off_main(move || voice_note::start(&app, &window, id, held)).await
}

/// V was released: the microphone closes and the note is read. The text comes with
/// `voice://state`.
#[tauri::command]
pub async fn voice_stop(app: AppHandle, window: WebviewWindow, id: u64) -> CommandResult<()> {
    render::off_main(move || {
        voice_note::stop(&app, window.label(), id);
        Ok(())
    })
    .await
}

/// Takes the note `id` back, or without one every note of this window that is not written yet.
#[tauri::command]
pub fn voice_cancel(app: AppHandle, window: WebviewWindow, id: Option<u64>) {
    voice_note::cancel(&app, window.label(), id);
}

/// Downloads the speech model for the card in the overlay and the editor. It is the download of
/// `transcript_model_download`, which goes on when the capture closes, so a toast says how it
/// ended.
#[tauri::command]
pub async fn voice_download_model(app: AppHandle) -> CommandResult<()> {
    let result = super::transcript::transcript_model_download(app.clone(), Some("voice-note".into())).await;
    let mut toast = Toast::new(ToastKind::SpeechModel);
    match result {
        Ok(_) => {
            windows::toast(&app, None, toast);
            Ok(())
        }
        Err(error) => {
            if error.code != ErrorCode::Cancelled {
                toast.error_code = Some(error.code);
                windows::toast(&app, None, toast);
            }
            Err(error)
        }
    }
}

/// Close and ask for permission: the system's question would open under the overlay, so the
/// selection goes to the history, the capture closes and the system is asked.
#[tauri::command]
pub async fn voice_keep_capture(app: AppHandle, selection: Selection) -> CommandResult<()> {
    render::off_main(move || {
        let (frame, origin) = output::take(&app, &selection)?;
        session::close(&app, selection.capture_id, CloseReason::Cancelled);
        keep(&app, frame, &origin)
    })
    .await
}

/// The same with drawings, which stay editable in the history. Body: RGBA bytes; header:
/// `x-glimpsfy-render`.
#[tauri::command]
pub async fn voice_keep_capture_rendered(app: AppHandle, request: Request<'_>) -> CommandResult<()> {
    let (header, pixels) = render::read_rendered(&request)?;
    render::off_main(move || {
        let ready = render::prepare(&app, header, pixels, Some(CloseReason::Cancelled), true)?;
        let origin = ready.output_origin(&app);
        keep(&app, ready.frame, &origin)
    })
    .await
}

/// Asks the system for the microphone, or opens its settings once it refused.
#[tauri::command]
pub fn voice_ask_permission(app: AppHandle) {
    ask(&app);
}

fn ask(app: &AppHandle) {
    use glimpsfy_capture::PermissionState::{Granted, NotDetermined, NotRequired};
    match permissions::status(app).microphone {
        Granted | NotRequired => {}
        NotDetermined => {
            permissions::request(app, Permission::Microphone);
        }
        _ => permissions::open_settings(app, Permission::Microphone),
    }
}

/// Records the image in the history and asks for the permission. The capture is closed by now, so
/// an image that could not be kept is told.
fn keep(app: &AppHandle, frame: Frame, origin: &Origin) -> CommandResult<()> {
    let settings = app.state::<AppState>().settings.get();
    let frame = output::finish_pixels(frame, origin, settings.output.retina);
    let kept = frame.encode(ImageEncoding::Png(PngEffort::Balanced)).map_err(CommandError::from).and_then(|png| {
        super::history::record_capture(
            app,
            CaptureHandoff {
                kind: Some(EntryKind::Screenshot),
                capture_id: Some(origin.capture_id.0),
                width: Some(frame.size.width),
                height: Some(frame.size.height),
                scale: Some(frame.scale.0),
                bytes: Some(png.len() as u64),
                app_name: origin.app_name.clone(),
                bundle_id: origin.bundle_id.clone(),
                window_title: origin.window_title.clone(),
                display_id: origin.display.as_ref().map(|d| d.id.0),
                display_name: origin.display.as_ref().map(|d| d.name.clone()),
                created_at_ms: origin.taken_at.duration_since(UNIX_EPOCH).ok().map(|d| d.as_millis() as i64),
                taken_from: origin.taken_from.clone(),
                png: Some(png),
                ..Default::default()
            },
        )
    });
    if let Err(error) = &kept {
        trace::log(format!("[glimpsfy] voice note: the capture was not kept: {}", error.message));
        windows::toast_failure(app, origin.display.as_ref().map(|d| d.id), error);
    }
    ask(app);
    kept.map(|_| ())
}
