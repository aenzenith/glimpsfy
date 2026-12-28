//! Capture shelf commands. Owner: output (P6). The work is `shelf.rs`; these run it off the main
//! thread, because the shelf waits for files, for the history and for the screens. Ids name
//! images on the shelf, and an empty list of them means all of its images.

use glimpsfy_capture::DisplayId;
use glimpsfy_history::EntryId;
use serde::Serialize;
use tauri::ipc::Response;
use tauri::{AppHandle, WebviewWindow};

use super::capture::CaptureId;
use super::error::{CommandError, CommandResult, ErrorCode};
use crate::shelf;
use crate::windows::FailedAct;

/// Event names of the shelf and their payloads. The TypeScript copy is in `src/lib/api/shelf.ts`.
pub mod events {
    use serde::Serialize;

    use crate::settings::ShelfSide;

    /// To the shelf's page: its images or its state changed. Payload: [`ShelfView`].
    pub const CHANGED: &str = "shelf://changed";
    /// To the history window: the shelf wants its images combined; the page takes their entries
    /// with `shelf_take_combine`. No payload.
    pub const COMBINE_REQUESTED: &str = "shelf://combine-requested";

    #[derive(Clone, Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ShelfItem {
        pub id: u64,
        /// The image's size in pixels.
        pub width: u32,
        pub height: u32,
        pub name: String,
        /// The history keeps the image, so Combine can use it.
        pub in_history: bool,
    }

    #[derive(Clone, Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct ShelfView {
        pub open: bool,
        pub collapsed: bool,
        /// In the user's order.
        pub items: Vec<ShelfItem>,
        /// The history records captures now.
        pub history_on: bool,
        /// The shelf holds as many images as it may.
        pub full: bool,
        /// The tallest the shelf may grow, in points: half of its screen's work area.
        pub max_height: f64,
        pub side: ShelfSide,
    }
}

/// What a toast of the shelf counts (`ShelfEmptied`, `ShelfGone`, `ShelfSaved`).
#[derive(Clone, Copy, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfToast {
    pub count: u32,
    /// The whole shelf was emptied.
    pub all: bool,
    /// Some of the images exist nowhere else and are deleted once the undo has passed.
    pub temporary: bool,
    /// The history keeps every one of them.
    pub in_history: bool,
    /// What `shelf_restore` puts back.
    pub token: Option<u64>,
}

async fn off_main<T: Send + 'static>(work: impl FnOnce() -> CommandResult<T> + Send + 'static) -> CommandResult<T> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| CommandError::internal(e.to_string()))?
}

/// [`off_main`] for an action of the panel, which has no room for a sentence: a failure gets a
/// toast of its own. A cancelled one was told already, or needs no telling.
async fn told<T: Send + 'static>(
    app: AppHandle,
    work: impl FnOnce(&AppHandle) -> CommandResult<T> + Send + 'static,
) -> CommandResult<T> {
    off_main(move || {
        work(&app).inspect_err(|error| {
            if error.code != ErrorCode::Cancelled {
                crate::windows::toast_failed_act(&app, FailedAct::Shelf, error);
            }
        })
    })
    .await
}

/// What the shelf shows now; the page reads it once and then follows `shelf://changed`.
#[tauri::command]
pub async fn shelf_state(app: AppHandle) -> CommandResult<events::ShelfView> {
    off_main(move || Ok(shelf::view(&app))).await
}

/// The small picture of an image, as bytes; the page makes a blob URL of them.
#[tauri::command]
pub async fn shelf_image(id: u64) -> CommandResult<Response> {
    off_main(move || shelf::image(id)).await.map(Response::new)
}

/// Opens the shelf, even an empty one, which then takes in the captures that follow.
#[tauri::command]
pub async fn shelf_open(app: AppHandle) -> CommandResult<()> {
    off_main(move || {
        shelf::bring(&app);
        Ok(())
    })
    .await
}

/// Puts the image a toast reports on the shelf, and opens it. `display_id` tells the images of a
/// capture of all displays apart.
#[tauri::command]
pub async fn shelf_add(app: AppHandle, capture_id: CaptureId, display_id: Option<DisplayId>) -> CommandResult<()> {
    told(app, move |app| shelf::add(app, capture_id, display_id)).await
}

/// Puts a screenshot of the history on the shelf, and opens it.
#[tauri::command]
pub async fn shelf_add_entry(app: AppHandle, entry_id: EntryId) -> CommandResult<()> {
    told(app, move |app| shelf::add_entry(app, entry_id)).await
}

/// The page measured its glass: the window takes that size, with the blur cut to `radius`.
#[tauri::command]
pub async fn shelf_fit(app: AppHandle, width: f64, height: f64, radius: f64) -> CommandResult<()> {
    off_main(move || shelf::fit(&app, width, height, radius)).await
}

/// Folds the shelf into a thin tab, or opens it out again.
#[tauri::command]
pub async fn shelf_collapse(app: AppHandle, collapsed: bool) -> CommandResult<()> {
    off_main(move || {
        shelf::collapse(&app, collapsed);
        Ok(())
    })
    .await
}

/// Closes an empty shelf; one that holds images folds up instead.
#[tauri::command]
pub async fn shelf_close(app: AppHandle) -> CommandResult<()> {
    off_main(move || {
        shelf::close(&app);
        Ok(())
    })
    .await
}

/// Moves an image before another one, or to the end without one.
#[tauri::command]
pub async fn shelf_move(app: AppHandle, id: u64, before: Option<u64>) -> CommandResult<()> {
    off_main(move || {
        shelf::reorder(&app, id, before);
        Ok(())
    })
    .await
}

/// Takes images off the shelf. `told` shows the toast with its Undo (the Empty button); an image
/// that exists nowhere else always gets it.
#[tauri::command]
pub async fn shelf_remove(app: AppHandle, ids: Vec<u64>, told: bool) -> CommandResult<()> {
    off_main(move || shelf::remove(&app, &ids, told)).await
}

/// Puts back what a removal took off; `false` when it is too late, which a toast then says.
#[tauri::command]
pub async fn shelf_restore(app: AppHandle, token: u64) -> CommandResult<bool> {
    off_main(move || {
        let restored = shelf::restore(&app, token);
        if !restored {
            let late = CommandError::not_found("the time to put the images back has passed");
            crate::windows::toast_failed_act(&app, FailedAct::Undo, &late);
        }
        Ok(restored)
    })
    .await
}

/// Copies images: one as its picture, several as files.
#[tauri::command]
pub async fn shelf_copy(app: AppHandle, ids: Vec<u64>) -> CommandResult<()> {
    told(app, move |app| shelf::copy(app, &ids)).await
}

/// Saves images into the save folder of Settings › Output, never over a file.
#[tauri::command]
pub async fn shelf_save(app: AppHandle, ids: Vec<u64>) -> CommandResult<()> {
    told(app, move |app| shelf::save(app, &ids)).await
}

/// Starts dragging images out of the shelf's window. The page calls it once the pointer moved a
/// few points with the button down.
#[tauri::command]
pub async fn shelf_drag_out(app: AppHandle, window: WebviewWindow, ids: Vec<u64>) -> CommandResult<()> {
    told(app, move |app| shelf::drag_out(app, &window, &ids)).await
}

/// Opens the history window's Combine sheet on images, in the shelf's order.
#[tauri::command]
pub async fn shelf_combine(app: AppHandle, ids: Vec<u64>) -> CommandResult<()> {
    told(app, move |app| shelf::combine(app, &ids)).await
}

/// The entries `shelf_combine` asked the history window to combine, once.
#[tauri::command]
pub fn shelf_take_combine() -> Option<Vec<EntryId>> {
    shelf::take_combine()
}

/// The user took the shelf by its header; `false` where only the system can move a window.
#[tauri::command]
pub fn shelf_grab() -> bool {
    shelf::grab()
}

/// The pointer moved with the shelf in it.
#[tauri::command]
pub fn shelf_pull(app: AppHandle) {
    shelf::pull(&app);
}

/// The user let the shelf go: it stands at the nearer edge of the screen it is on.
#[tauri::command]
pub async fn shelf_drop(app: AppHandle) -> CommandResult<()> {
    off_main(move || {
        shelf::settle(&app);
        Ok(())
    })
    .await
}

/// Gives the keyboard back to the app in front (Esc).
#[tauri::command]
pub fn shelf_release(app: AppHandle) {
    shelf::release(&app);
}
