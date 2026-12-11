//! The session row that the lines of a transcript belong to, and its project.

use rusqlite::{Connection, OptionalExtension, params};

use crate::sensitive::Sensitive;

/// Opens the row of a main session, or finds it and gives it the file when the file
/// that opened it is gone.
const SESSION_ROW_SQL: &str = "INSERT INTO sessions (session_uuid, agent_id, file_id) \
     VALUES (?1, '', ?2) ON CONFLICT (session_uuid, agent_id) \
     DO UPDATE SET file_id = coalesce(sessions.file_id, excluded.file_id) \
     RETURNING id, project_id";
const FIND_PROJECT_SQL: &str = "SELECT id FROM projects WHERE cwd = ?1";
const ADD_PROJECT_SQL: &str =
    "INSERT INTO projects (cwd, display_name) VALUES (?1, ?2) RETURNING id";
/// Gives a session without a project the project and its working directory, and
/// returns the project that the session has then.
const SESSION_PROJECT_SQL: &str = "UPDATE sessions SET project_id = coalesce(project_id, ?2), \
     cwd = iif(project_id IS NULL, ?3, cwd) WHERE id = ?1 RETURNING project_id";
/// Gives the blocks of a session written without a project the project of the
/// session; it looks them up through the `content_blocks_dup` index.
pub(super) const FILL_BLOCK_PROJECTS_SQL: &str =
    "UPDATE content_blocks SET project_id = ?2 WHERE session_id = ?1 AND project_id IS NULL";

/// The ids of a session row that the rows of its lines copy.
#[derive(Clone, Copy)]
pub(super) struct SessionRow {
    /// Id of the row.
    pub(super) id: i64,
    /// Project of the session, when it is known.
    pub(super) project_id: Option<i64>,
}

/// The row of the main session `session_uuid`, opened for the file `file_id` when it
/// is missing. A session whose lines come from two files keeps one row, owned by the
/// file that opened it.
pub(super) fn session_row(
    conn: &Connection,
    session_uuid: &str,
    file_id: i64,
) -> rusqlite::Result<SessionRow> {
    conn.prepare_cached(SESSION_ROW_SQL)?
        .query_row(params![session_uuid, file_id], |row| {
            Ok(SessionRow {
                id: row.get(0)?,
                project_id: row.get(1)?,
            })
        })
}

/// Gives the session `session_id` the project of the working directory `cwd`, whose
/// row is added when it is missing, unless the session has a project already. The
/// blocks of the session written without a project then get the project of the
/// session, which is returned.
pub(super) fn set_project(
    conn: &Connection,
    session_id: i64,
    cwd: &Sensitive<String>,
) -> rusqlite::Result<i64> {
    let cwd = cwd.expose().as_str();
    let found = conn
        .prepare_cached(FIND_PROJECT_SQL)?
        .query_row([cwd], |row| row.get(0))
        .optional()?;
    let project_id: i64 = match found {
        Some(id) => id,
        None => conn
            .prepare_cached(ADD_PROJECT_SQL)?
            .query_row(params![cwd, display_name(cwd)], |row| row.get(0))?,
    };
    let project_id: i64 = conn
        .prepare_cached(SESSION_PROJECT_SQL)?
        .query_row(params![session_id, project_id, cwd], |row| row.get(0))?;
    conn.prepare_cached(FILL_BLOCK_PROJECTS_SQL)?
        .execute(params![session_id, project_id])?;
    Ok(project_id)
}

/// The name that a project is shown by: the last part of its working directory that
/// is not empty, with `/` and `\` both taken as separators, or the whole directory
/// when no part is, as for `/`.
pub(super) fn display_name(cwd: &str) -> &str {
    cwd.rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(cwd)
}
