//! The history that the index holds: the projects, a page of the sessions and a page of
//! the messages of one session.
//!
//! Each command takes a reader of the index and runs its query on a thread that may
//! block, so that a query never holds up the threads that serve the other calls. The
//! request is checked by the query alone; an error carries a kind and the fixed
//! message of that kind, never a value of the failure.

use aipdx_core::dto::error::{AppError, ErrorKind};
use aipdx_core::dto::page::Page;
use aipdx_core::dto::project::{ProjectListRequest, ProjectSummary};
use aipdx_core::dto::session::{SessionListRequest, SessionRequest, SessionSummary, SessionView};
use aipdx_core::index::pool::PooledReader;
use aipdx_core::index::query::{self, QueryError};
use tauri::State;

use crate::state::AppState;

/// The projects of every transcript root, or of the root that `request.root_id` names,
/// the project with the latest session first.
///
/// # Errors
/// While the index is not open, the kind of its failure or `index.unavailable`;
/// otherwise the kind of the failure of the query, or `internal` when the query
/// panicked.
#[tauri::command]
pub async fn list_projects(
    state: State<'_, AppState>,
    request: ProjectListRequest,
) -> Result<Vec<ProjectSummary>, AppError> {
    read_index(&state, move |reader| {
        query::list_projects(reader.connection(), &request)
    })
    .await
}

/// A page of the sessions, the latest first, of the project and the root that the
/// request names; `request.cursor` is the one that the previous page gave.
///
/// # Errors
/// As [`list_projects`], and `query.invalid_argument` when the limit is out of range or
/// `query.invalid_cursor` when the cursor does not belong to this list.
#[tauri::command]
pub async fn list_sessions(
    state: State<'_, AppState>,
    request: SessionListRequest,
) -> Result<Page<SessionSummary>, AppError> {
    read_index(&state, move |reader| {
        query::list_sessions(reader.connection(), &request)
    })
    .await
}

/// The header of one session and a page of its messages, in the order they were
/// written; `request.cursor` is the one that the previous page gave.
///
/// # Errors
/// As [`list_sessions`], and `query.not_found` when the index has no such session.
#[tauri::command]
pub async fn get_session(
    state: State<'_, AppState>,
    request: SessionRequest,
) -> Result<SessionView, AppError> {
    read_index(&state, move |reader| {
        query::get_session(reader.connection(), &request)
    })
    .await
}

/// Runs `job` on a thread that may block and gives its result. A job that panicked or
/// was cancelled gives `internal`: the error that tells so is dropped unread, since it
/// holds the message of the panic, which can quote a path or the text of a transcript.
pub(crate) async fn run_query<T: Send + 'static>(
    job: impl FnOnce() -> Result<T, AppError> + Send + 'static,
) -> Result<T, AppError> {
    tauri::async_runtime::spawn_blocking(job)
        .await
        .unwrap_or_else(|_| Err(AppError::new(ErrorKind::Internal)))
}

/// Runs `query` with a reader of the index through [`run_query`], and gives the reader
/// back once it returns, also when it panics. Every command reads the index through
/// this function; the crate's tests call it as well, with a query that panics.
pub(crate) async fn read_index<T: Send + 'static>(
    state: &AppState,
    query: impl FnOnce(&PooledReader) -> Result<T, QueryError> + Send + 'static,
) -> Result<T, AppError> {
    let readers = state.index().readers()?;
    run_query(move || {
        let reader = readers.get()?;
        Ok(query(&reader)?)
    })
    .await
}
