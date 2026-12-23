//! Update commands. Owner: app shell. The updater itself is `update.rs`; its state reaches every
//! window as `update://changed`, so these commands only read it or start something.

use tauri::{AppHandle, Manager, State};

use super::error::{CommandError, CommandResult, ErrorCode};
use super::render::{editor_asks_first, Leave};
use crate::update::{Update, UpdateView};

/// The update's state now, for a page that opens after the last `update://changed`.
#[tauri::command]
pub fn update_state(update: State<'_, Update>) -> UpdateView {
    update.view()
}

/// Asks for a new version now (Settings' "Check now"). The answer arrives as events. Fails with
/// `offline` while Settings › General keeps the app offline, and nothing changes then.
#[tauri::command]
pub fn update_check(app: AppHandle, update: State<'_, Update>) -> CommandResult<()> {
    Ok(update.check(&app)?)
}

/// Ends a running take, installs the downloaded update and restarts. It returns only when the
/// editor asks about unsaved drawings first (it calls this again), or when the install failed.
#[tauri::command]
pub async fn update_install(app: AppHandle) -> CommandResult<()> {
    if editor_asks_first(&app, Leave::Update) {
        return Ok(());
    }
    tauri::async_runtime::spawn_blocking(move || {
        app.state::<Update>().install(&app).map_err(|message| CommandError::new(ErrorCode::Internal, message))
    })
    .await
    .map_err(|e| CommandError::internal(e.to_string()))?
}
