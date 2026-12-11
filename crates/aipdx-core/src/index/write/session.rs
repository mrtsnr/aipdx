//! The session row that the lines of a transcript belong to.

use rusqlite::{Connection, params};

/// Opens the row of a main session, or finds it and gives it the file when the file
/// that opened it is gone.
const SESSION_ROW_SQL: &str = "INSERT INTO sessions (session_uuid, agent_id, file_id) \
     VALUES (?1, '', ?2) ON CONFLICT (session_uuid, agent_id) \
     DO UPDATE SET file_id = coalesce(sessions.file_id, excluded.file_id) \
     RETURNING id, project_id";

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
