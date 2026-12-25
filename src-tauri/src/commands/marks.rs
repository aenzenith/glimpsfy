//! Marking commands: what the overlay's marking panel, the toasts about marks and Settings ›
//! Agents call. Owner: agents. The flow behind them is `src-tauri/src/agents/marking.rs`.

use glimpsfy_ocr::Bounds;
use serde::Serialize;
use tauri::ipc::Request;
use tauri::{AppHandle, WebviewWindow};

use super::capture::{CaptureId, CloseReason};
use super::error::{CommandError, CommandResult, ErrorCode};
use super::render::{off_main, prepare, read_rendered, RenderSource};
use crate::agents::marking;

/// Whom a marking is for.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkingFor {
    /// An agent asked for it; otherwise the user started it.
    pub asked: bool,
    /// The name the agent gave itself.
    pub agent: Option<String>,
    pub question: Option<String>,
}

/// The marks that wait for an agent to collect them.
#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitingMarks {
    pub count: u32,
    pub left_ms: u64,
}

fn overlay_only(window: &WebviewWindow) -> CommandResult<()> {
    if crate::windows::overlay_display(window.label()).is_some() {
        Ok(())
    } else {
        Err(CommandError::new(ErrorCode::InvalidArgument, "only the overlay marks for an agent"))
    }
}

/// Whom the marking of an open capture is for.
#[tauri::command]
pub fn marks_for(app: AppHandle, capture_id: CaptureId) -> CommandResult<MarkingFor> {
    marking::info(&app, capture_id)
}

/// The user pressed Send. `button` is the Send button's place in the window; the click must lie
/// in it, or the key be ⌘↩, and come from the hardware. Call it before rendering: it is
/// synchronous, so it reads the very click that led to it.
#[tauri::command]
pub fn marks_confirm(
    app: AppHandle,
    window: WebviewWindow,
    capture_id: CaptureId,
    button: Bounds,
) -> CommandResult<()> {
    overlay_only(&window)?;
    marking::confirm(&app, &window, capture_id, button)
}

/// Sends the drawn image with its notes after `marks_confirm`, and closes the capture. The text
/// under each box is read from these pixels. Body: RGBA bytes; header: `x-glimpsfy-render` with
/// `marks`.
#[tauri::command]
pub async fn marks_send(app: AppHandle, window: WebviewWindow, request: Request<'_>) -> CommandResult<()> {
    overlay_only(&window)?;
    let (mut header, pixels) = read_rendered(&request)?;
    let RenderSource::Capture { capture_id, display_id } = header.source else {
        return Err(CommandError::invalid("only the overlay marks for an agent"));
    };
    if header.marks.is_empty() {
        return Err(CommandError::invalid("there is no mark to send"));
    }
    off_main(move || {
        let marks = std::mem::take(&mut header.marks);
        marking::take_confirmation(&app, capture_id)?;
        match prepare(&app, header, pixels, Some(CloseReason::Agent), false) {
            Ok(ready) => {
                marking::deliver(&app, capture_id, display_id, ready.frame, &marks);
                Ok(())
            }
            Err(error) => {
                marking::hand_over_failed(&app, capture_id);
                Err(error)
            }
        }
    })
    .await
}

/// Copies the waiting marks as text with the path of their image; `not_found` once an agent
/// collected them or their 10 minutes are over.
#[tauri::command]
pub async fn marks_copy(app: AppHandle) -> CommandResult<()> {
    off_main(move || marking::copy(&app)).await
}

/// Deletes the waiting marks.
#[tauri::command]
pub fn marks_delete(app: AppHandle) {
    marking::delete(&app);
}
