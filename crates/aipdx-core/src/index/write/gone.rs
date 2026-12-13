//! Marks the file rows of transcripts that are no longer found as gone, and sets those
//! whose transcript is found again back to pending.
//!
//! Marking a row changes its status only: its size, time, read position, bad lines
//! and messages stay. Only a row that a marking changed changes the sessions it is
//! the file of. A superseded row is left alone.
//!
//! A session keeps as its file the row of the transcript that opened it, also once
//! that row is marked gone. A transcript moved to another project directory gets a row
//! of its own under its new path, where its lines are stored again; its session is
//! flagged once the old row is marked gone, and stays flagged although the moved file
//! is read, until the old path is found again.

use rusqlite::{Connection, TransactionBehavior, params};

use super::batch::{STATUS_OK, STATUS_PARTIAL};
use super::error::WriteError;

/// Marks the row `?1` as `?2`, gone, when its status is one of `?3` to `?5`: those of a
/// transcript that was found.
const MARK_GONE_SQL: &str = "UPDATE files SET status = ?2 WHERE id = ?1 AND status IN (?3, ?4, ?5)";
/// Sets the row `?1` to `?2`, pending, when its status is `?3`, gone.
const MARK_BACK_SQL: &str = "UPDATE files SET status = ?2 WHERE id = ?1 AND status = ?3";
/// Flags, or unflags, the sessions whose file is the row `?1` as having lost it.
const SESSION_FLAG_SQL: &str = "UPDATE sessions SET source_gone = ?2 WHERE file_id = ?1";
/// `status` of a file no longer found.
const STATUS_GONE: &str = "gone";
/// `status` of a file to read.
const STATUS_PENDING: &str = "pending";

/// How many file rows a marking changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Marked {
    /// Rows marked gone.
    pub(super) gone: u64,
    /// Rows set back to pending.
    pub(super) back: u64,
}

/// Marks the rows of `gone`, whose file is no longer found, as gone and flags the
/// sessions they are the file of; sets the rows of `back`, marked gone but whose file
/// is found again, back to pending and unflags their sessions. All in one `IMMEDIATE`
/// transaction, none when both lists are empty. A row in another status than the one
/// it is taken from, a superseded row included, is left alone and not counted, and so
/// are its sessions.
///
/// # Errors
/// [`WriteError::Database`] when the database refused a statement or the commit;
/// nothing is marked then.
pub(super) fn mark_files(
    conn: &mut Connection,
    gone: &[i64],
    back: &[i64],
) -> Result<Marked, WriteError> {
    let mut marked = Marked::default();
    if gone.is_empty() && back.is_empty() {
        return Ok(marked);
    }
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for &file_id in gone {
        if mark_gone(&tx, file_id)? {
            marked.gone += 1;
        }
    }
    for &file_id in back {
        if mark_back(&tx, file_id)? {
            marked.back += 1;
        }
    }
    tx.commit()?;
    Ok(marked)
}

/// Marks the row `file_id` gone and flags its sessions, when it was found before.
/// Tells whether the row changed.
fn mark_gone(conn: &Connection, file_id: i64) -> rusqlite::Result<bool> {
    let changed = conn.prepare_cached(MARK_GONE_SQL)?.execute(params![
        file_id,
        STATUS_GONE,
        STATUS_OK,
        STATUS_PENDING,
        STATUS_PARTIAL,
    ])? > 0;
    if changed {
        flag_sessions(conn, file_id, true)?;
    }
    Ok(changed)
}

/// Sets the row `file_id` back to pending and unflags its sessions, when it is gone.
/// Tells whether the row changed.
fn mark_back(conn: &Connection, file_id: i64) -> rusqlite::Result<bool> {
    let changed = conn.prepare_cached(MARK_BACK_SQL)?.execute(params![
        file_id,
        STATUS_PENDING,
        STATUS_GONE
    ])? > 0;
    if changed {
        flag_sessions(conn, file_id, false)?;
    }
    Ok(changed)
}

/// Sets whether the sessions whose file is the row `file_id` lost it.
fn flag_sessions(conn: &Connection, file_id: i64, source_gone: bool) -> rusqlite::Result<()> {
    conn.prepare_cached(SESSION_FLAG_SQL)?
        .execute(params![file_id, source_gone])?;
    Ok(())
}

#[cfg(test)]
mod tests;
