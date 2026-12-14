//! The project list: one row for each project and transcript root.
//!
//! A project has no root of its own in the index: the root of a session is the root
//! of the file that opened it. A project with sessions under two roots has a row for
//! each, and a session whose file row is deleted counts in a row without a root.

use rusqlite::{Connection, Row, named_params};

use super::error::QueryError;
use crate::dto::project::{ProjectListRequest, ProjectSummary, RootRef};
use crate::dto::text::ShownText;

/// Main sessions with a project, grouped by project and by the root of their file,
/// latest session first. `:root` keeps the sessions under that root only. The order
/// repeats the expression of the latest time, as its alias would name the column of
/// the sessions; projects without any time come last, and ties go to the latest
/// project, then to the latest root, a row without a root last.
const LIST_PROJECTS_SQL: &str = "SELECT p.id, p.cwd, p.display_name, f.source_id, src.root_path, \
     count(*), max(s.last_ts), sum(s.source_gone <> 0) \
     FROM sessions AS s \
     JOIN projects AS p ON p.id = s.project_id \
     LEFT JOIN files AS f ON f.id = s.file_id \
     LEFT JOIN sources AS src ON src.id = f.source_id \
     WHERE s.agent_id = '' AND (:root IS NULL OR f.source_id = :root) \
     GROUP BY s.project_id, f.source_id \
     ORDER BY max(s.last_ts) DESC NULLS LAST, s.project_id DESC, f.source_id DESC NULLS LAST";

/// A row of the project list as read, before its counts are checked.
struct ProjectRow {
    id: i64,
    cwd: ShownText,
    display_name: ShownText,
    root_id: Option<i64>,
    root_path: Option<ShownText>,
    session_count: i64,
    last_ts: Option<i64>,
    source_gone_count: i64,
}

/// Lists the projects with main sessions, one row for each project and transcript
/// root, the row with the latest session first; with `root_id`, the rows of that root
/// only. Sessions without a project and subagent sessions count in no row. Sessions
/// whose transcript is gone count like the others and in `source_gone_count` too. An
/// unknown root lists nothing.
///
/// Reads in one transaction of `conn`, which must have none open.
///
/// # Errors
/// [`QueryError::Database`] when SQLite fails, and [`QueryError::Unexpected`] when a
/// count does not fit its type or a row names a root that does not exist.
pub fn list_projects(
    conn: &Connection,
    request: &ProjectListRequest,
) -> Result<Vec<ProjectSummary>, QueryError> {
    let tx = conn.unchecked_transaction()?;
    let mut statement = tx.prepare(LIST_PROJECTS_SQL)?;
    let rows = statement.query_map(named_params! {":root": request.root_id}, read_row)?;
    let projects = rows
        .map(|row| row?.into_summary())
        .collect::<Result<_, _>>()?;
    Ok(projects)
}

impl ProjectRow {
    /// The summary of the row; fails when a count does not fit or the root is
    /// half known.
    fn into_summary(self) -> Result<ProjectSummary, QueryError> {
        let root = match (self.root_id, self.root_path) {
            (Some(id), Some(display_path)) => Some(RootRef { id, display_path }),
            (None, None) => None,
            (Some(_), None) | (None, Some(_)) => return Err(QueryError::Unexpected),
        };
        Ok(ProjectSummary {
            id: self.id,
            cwd: self.cwd,
            display_name: self.display_name,
            root,
            session_count: count(self.session_count)?,
            last_ts: self.last_ts,
            source_gone_count: count(self.source_gone_count)?,
        })
    }
}

fn read_row(row: &Row<'_>) -> rusqlite::Result<ProjectRow> {
    Ok(ProjectRow {
        id: row.get(0)?,
        cwd: ShownText::new(row.get(1)?),
        display_name: ShownText::new(row.get(2)?),
        root_id: row.get(3)?,
        root_path: row.get::<_, Option<String>>(4)?.map(ShownText::new),
        session_count: row.get(5)?,
        last_ts: row.get(6)?,
        source_gone_count: row.get(7)?,
    })
}

/// A count of sessions as the list sends it.
fn count(value: i64) -> Result<u32, QueryError> {
    u32::try_from(value).map_err(|_| QueryError::Unexpected)
}

#[cfg(test)]
mod tests;
