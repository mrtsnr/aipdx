//! What the index holds for its status: the transcript roots it reads and the size of
//! its database.

use rusqlite::{Connection, Row};

use super::error::QueryError;
use crate::dto::project::RootRef;
use crate::dto::text::ShownText;

/// The enabled roots, in the order they were added.
const ROOTS_SQL: &str = "SELECT id, root_path FROM sources WHERE enabled = 1 ORDER BY id";
/// The size of the database in the state that the query reads.
const DB_BYTES_SQL: &str =
    "SELECT page_count * page_size FROM pragma_page_count(), pragma_page_size()";

/// What the index holds for its status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredStatus {
    /// The enabled transcript roots, in the order they were added.
    pub roots: Vec<RootRef>,
    /// Size of the database in bytes in the state that the query reads: its page count
    /// times its page size. Free pages count, and so do the pages that commits wrote to
    /// the write-ahead log and no checkpoint has copied to the database file yet, so the
    /// size can be larger than that file; the write-ahead log file is not counted.
    pub db_bytes: u64,
}

/// Reads the enabled transcript roots and the size of the database, both from one state
/// of the database.
///
/// Reads in one transaction of `conn`, which must have none open.
///
/// # Errors
/// [`QueryError::Database`] when SQLite fails, and [`QueryError::Unexpected`] when the
/// size is below zero.
pub fn stored_status(conn: &Connection) -> Result<StoredStatus, QueryError> {
    let tx = conn.unchecked_transaction()?;
    let mut statement = tx.prepare(ROOTS_SQL)?;
    let roots = statement
        .query_map([], read_root)?
        .collect::<Result<_, _>>()?;
    let bytes: i64 = tx.query_row(DB_BYTES_SQL, [], |row| row.get(0))?;
    let db_bytes = u64::try_from(bytes).map_err(|_| QueryError::Unexpected)?;
    Ok(StoredStatus { roots, db_bytes })
}

fn read_root(row: &Row<'_>) -> rusqlite::Result<RootRef> {
    Ok(RootRef {
        id: row.get(0)?,
        display_path: ShownText::new(row.get(1)?),
    })
}

#[cfg(test)]
mod tests;
