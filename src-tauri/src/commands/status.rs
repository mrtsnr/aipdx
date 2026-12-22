//! The status of the index, for the status bar of the window.

use aipdx_core::dto::error::AppError;
use aipdx_core::dto::status::IndexStatus;
use tauri::State;

use crate::state::AppState;

/// The phase, the progress, the roots and the size of the index, and why the indexing
/// failed when it did. Reads what the indexer keeps, without any input or output.
///
/// # Errors
/// Never: the error type is the one every command shares.
#[tauri::command]
pub async fn index_status(state: State<'_, AppState>) -> Result<IndexStatus, AppError> {
    Ok(state.index().status())
}
