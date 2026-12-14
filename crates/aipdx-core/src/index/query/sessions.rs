//! The session list: main sessions, newest first, in pages that a cursor continues.
//!
//! Sessions with a latest time come first, newest first, and the row id breaks ties,
//! the higher one first; the sessions without a time follow, the higher row id first.
//! SQLite finds no row value below a bound when the value holds NULL, so each part is
//! read with a query of its own, both along an index in the order of the list.
//!
//! Each part is read from its first session without a bound, so that every session is
//! listed, whatever its latest time and row id.
//!
//! A page reads one more session than it shows, so that the last page is known: a
//! page ends the list without a cursor, and never is a page left empty but the first
//! page of an empty list.
//!
//! Pages are read in transactions of their own. When the index is written between two
//! pages, a session never shows twice, since its latest time only grows and moves it
//! towards the front, before the cursor. A session that moves from behind the cursor
//! to before it, or that is added before it, does not show in the pages that follow;
//! a session that is deleted does not show either.

use rusqlite::types::ToSql;
use rusqlite::{Connection, Row};

use super::SESSION_PAGE_MAX;
use super::cursor::{SessionFilter, SessionPosition, read_session_cursor, session_cursor};
use super::error::{Argument, QueryError};
use crate::dto::page::Page;
use crate::dto::session::{SessionListRequest, SessionSummary};
use crate::dto::text::ShownText;

/// Main sessions with a time, from the first; `:root` keeps those whose file is under
/// that root.
const TIMED_FIRST_SQL: &str = "SELECT s.id, s.session_uuid, s.project_id, s.cwd, s.title, \
     s.first_ts, s.last_ts, s.source_gone \
     FROM sessions AS s \
     WHERE s.agent_id = '' AND s.last_ts IS NOT NULL \
     AND (:root IS NULL OR EXISTS \
     (SELECT 1 FROM files AS f WHERE f.id = s.file_id AND f.source_id = :root)) \
     ORDER BY s.last_ts DESC, s.id DESC LIMIT :limit";
/// As [`TIMED_FIRST_SQL`], for the project `:project`. A query of its own, since a
/// condition that may be left out would keep SQLite from the index of the project.
const TIMED_PROJECT_FIRST_SQL: &str = "SELECT s.id, s.session_uuid, s.project_id, s.cwd, \
     s.title, s.first_ts, s.last_ts, s.source_gone \
     FROM sessions AS s \
     WHERE s.agent_id = '' AND s.project_id = :project AND s.last_ts IS NOT NULL \
     AND (:root IS NULL OR EXISTS \
     (SELECT 1 FROM files AS f WHERE f.id = s.file_id AND f.source_id = :root)) \
     ORDER BY s.last_ts DESC, s.id DESC LIMIT :limit";
/// As [`TIMED_FIRST_SQL`], after the session at `(:ts, :id)`.
const TIMED_SQL: &str = "SELECT s.id, s.session_uuid, s.project_id, s.cwd, s.title, \
     s.first_ts, s.last_ts, s.source_gone \
     FROM sessions AS s \
     WHERE s.agent_id = '' AND (s.last_ts, s.id) < (:ts, :id) \
     AND (:root IS NULL OR EXISTS \
     (SELECT 1 FROM files AS f WHERE f.id = s.file_id AND f.source_id = :root)) \
     ORDER BY s.last_ts DESC, s.id DESC LIMIT :limit";
/// As [`TIMED_PROJECT_FIRST_SQL`], after the session at `(:ts, :id)`.
const TIMED_PROJECT_SQL: &str = "SELECT s.id, s.session_uuid, s.project_id, s.cwd, s.title, \
     s.first_ts, s.last_ts, s.source_gone \
     FROM sessions AS s \
     WHERE s.agent_id = '' AND s.project_id = :project AND (s.last_ts, s.id) < (:ts, :id) \
     AND (:root IS NULL OR EXISTS \
     (SELECT 1 FROM files AS f WHERE f.id = s.file_id AND f.source_id = :root)) \
     ORDER BY s.last_ts DESC, s.id DESC LIMIT :limit";
/// Main sessions without a time, from the first.
const UNTIMED_FIRST_SQL: &str = "SELECT s.id, s.session_uuid, s.project_id, s.cwd, s.title, \
     s.first_ts, s.last_ts, s.source_gone \
     FROM sessions AS s \
     WHERE s.agent_id = '' AND s.last_ts IS NULL \
     AND (:root IS NULL OR EXISTS \
     (SELECT 1 FROM files AS f WHERE f.id = s.file_id AND f.source_id = :root)) \
     ORDER BY s.id DESC LIMIT :limit";
/// As [`UNTIMED_FIRST_SQL`], for the project `:project`.
const UNTIMED_PROJECT_FIRST_SQL: &str = "SELECT s.id, s.session_uuid, s.project_id, s.cwd, \
     s.title, s.first_ts, s.last_ts, s.source_gone \
     FROM sessions AS s \
     WHERE s.agent_id = '' AND s.project_id = :project AND s.last_ts IS NULL \
     AND (:root IS NULL OR EXISTS \
     (SELECT 1 FROM files AS f WHERE f.id = s.file_id AND f.source_id = :root)) \
     ORDER BY s.id DESC LIMIT :limit";
/// As [`UNTIMED_FIRST_SQL`], after the session with the row id `:id`.
const UNTIMED_SQL: &str = "SELECT s.id, s.session_uuid, s.project_id, s.cwd, s.title, \
     s.first_ts, s.last_ts, s.source_gone \
     FROM sessions AS s \
     WHERE s.agent_id = '' AND s.last_ts IS NULL AND s.id < :id \
     AND (:root IS NULL OR EXISTS \
     (SELECT 1 FROM files AS f WHERE f.id = s.file_id AND f.source_id = :root)) \
     ORDER BY s.id DESC LIMIT :limit";
/// As [`UNTIMED_PROJECT_FIRST_SQL`], after the session with the row id `:id`.
const UNTIMED_PROJECT_SQL: &str = "SELECT s.id, s.session_uuid, s.project_id, s.cwd, s.title, \
     s.first_ts, s.last_ts, s.source_gone \
     FROM sessions AS s \
     WHERE s.agent_id = '' AND s.project_id = :project AND s.last_ts IS NULL AND s.id < :id \
     AND (:root IS NULL OR EXISTS \
     (SELECT 1 FROM files AS f WHERE f.id = s.file_id AND f.source_id = :root)) \
     ORDER BY s.id DESC LIMIT :limit";

/// Where reading a part of the list starts.
#[derive(Clone, Copy)]
enum PartStart {
    /// At the first session with a time, as the first page does.
    TimedFirst,
    /// At the first session without a time, once those with one are read.
    UntimedFirst,
    /// After the session at this position, in the part that the position is in.
    After(SessionPosition),
}

/// A session as read, with its row id.
struct SessionRow {
    id: i64,
    summary: SessionSummary,
}

/// A page of the main sessions, newest first; with `project_id`, the sessions of that
/// project only, and with `root_id`, those whose transcript is under that root only.
/// Sessions without a project are in the list without a project filter. Sessions
/// whose transcript is gone are in the list, flagged. An unknown project or root
/// gives an empty page.
///
/// `limit` must be within 1 to [`SESSION_PAGE_MAX`]: the request type takes any `u32`,
/// and this function refuses the rest before it reads the cursor.
///
/// Reads in one transaction of `conn`, which must have none open.
///
/// # Errors
/// [`QueryError::InvalidArgument`] when `limit` is not within 1 to
/// [`SESSION_PAGE_MAX`], [`QueryError::InvalidCursor`] when the cursor is malformed or
/// belongs to another filter, and [`QueryError::Database`] when SQLite fails.
pub fn list_sessions(
    conn: &Connection,
    request: &SessionListRequest,
) -> Result<Page<SessionSummary>, QueryError> {
    let limit = page_limit(request.limit)?;
    let filter = SessionFilter {
        project: request.project_id,
        root: request.root_id,
    };
    let start = match &request.cursor {
        Some(cursor) => PartStart::After(read_session_cursor(cursor, filter)?),
        None => PartStart::TimedFirst,
    };
    let rows = read_rows(conn, filter, start, limit + 1)?;
    Ok(into_page(rows, filter, limit))
}

impl SessionRow {
    /// The position after this session.
    const fn position(&self) -> SessionPosition {
        match self.summary.last_ts {
            Some(last_ts) => SessionPosition::Timed {
                last_ts,
                id: self.id,
            },
            None => SessionPosition::Untimed { id: self.id },
        }
    }
}

/// The page size asked for, when it is within 1 to [`SESSION_PAGE_MAX`].
fn page_limit(limit: u32) -> Result<usize, QueryError> {
    let refused = QueryError::InvalidArgument(Argument::Limit);
    if !(1..=SESSION_PAGE_MAX).contains(&limit) {
        return Err(refused);
    }
    usize::try_from(limit).map_err(|_| refused)
}

/// Up to `wanted` sessions after `start`: those with a time first, then those without.
fn read_rows(
    conn: &Connection,
    filter: SessionFilter,
    start: PartStart,
    wanted: usize,
) -> Result<Vec<SessionRow>, QueryError> {
    let tx = conn.unchecked_transaction()?;
    let mut rows = Vec::with_capacity(wanted);
    let untimed_start = match start {
        PartStart::TimedFirst | PartStart::After(SessionPosition::Timed { .. }) => {
            read_part(&tx, filter, start, wanted, &mut rows)?;
            PartStart::UntimedFirst
        }
        PartStart::UntimedFirst | PartStart::After(SessionPosition::Untimed { .. }) => start,
    };
    if rows.len() < wanted {
        let left = wanted - rows.len();
        read_part(&tx, filter, untimed_start, left, &mut rows)?;
    }
    Ok(rows)
}

/// Adds up to `wanted` sessions from `start` of the part of the list that `start` is
/// in: those with a time or those without.
fn read_part(
    conn: &Connection,
    filter: SessionFilter,
    start: PartStart,
    wanted: usize,
    rows: &mut Vec<SessionRow>,
) -> Result<(), QueryError> {
    let (all_sql, project_sql, last_ts, id) = match start {
        PartStart::TimedFirst => (TIMED_FIRST_SQL, TIMED_PROJECT_FIRST_SQL, None, None),
        PartStart::UntimedFirst => (UNTIMED_FIRST_SQL, UNTIMED_PROJECT_FIRST_SQL, None, None),
        PartStart::After(SessionPosition::Timed { last_ts, id }) => {
            (TIMED_SQL, TIMED_PROJECT_SQL, Some(last_ts), Some(id))
        }
        PartStart::After(SessionPosition::Untimed { id }) => {
            (UNTIMED_SQL, UNTIMED_PROJECT_SQL, None, Some(id))
        }
    };
    let sql = if filter.project.is_some() {
        project_sql
    } else {
        all_sql
    };
    // At most one more than the largest page, so the conversion holds.
    let limit = i64::try_from(wanted).map_err(|_| QueryError::Unexpected)?;
    let mut params: Vec<(&str, &dyn ToSql)> = vec![(":root", &filter.root), (":limit", &limit)];
    if let Some(last_ts) = &last_ts {
        params.push((":ts", last_ts));
    }
    if let Some(id) = &id {
        params.push((":id", id));
    }
    if let Some(project) = &filter.project {
        params.push((":project", project));
    }
    let mut statement = conn.prepare(sql)?;
    for row in statement.query_map(params.as_slice(), read_row)? {
        rows.push(row?);
    }
    Ok(())
}

fn read_row(row: &Row<'_>) -> rusqlite::Result<SessionRow> {
    Ok(SessionRow {
        id: row.get(0)?,
        summary: SessionSummary {
            id: row.get(1)?,
            project_id: row.get(2)?,
            cwd: row.get::<_, Option<String>>(3)?.map(ShownText::new),
            title: row.get::<_, Option<String>>(4)?.map(ShownText::new),
            first_ts: row.get(5)?,
            last_ts: row.get(6)?,
            source_gone: row.get(7)?,
        },
    })
}

/// The first `limit` of `rows` as a page, with the cursor after its last session when
/// `rows` holds more.
fn into_page(
    mut rows: Vec<SessionRow>,
    filter: SessionFilter,
    limit: usize,
) -> Page<SessionSummary> {
    let mut next_cursor = None;
    if rows.len() > limit {
        rows.truncate(limit);
        next_cursor = rows
            .last()
            .map(|row| session_cursor(filter, row.position()));
    }
    Page {
        items: rows.into_iter().map(|row| row.summary).collect(),
        next_cursor,
    }
}

#[cfg(test)]
mod tests;
