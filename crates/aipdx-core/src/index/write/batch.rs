//! Writes one transcript into the index: the rows of the lines read and where reading
//! stopped, in one transaction.
//!
//! The file row holds where reading stopped (offset, line count and the hashes of the
//! bytes before it). It is written in the transaction that writes the rows of the
//! lines before that point, and the times and title of their session, so whatever
//! was committed, a crash included, the stored read position and the stored rows
//! match: reading goes on where the rows end. A transaction that does not commit
//! takes all of it back, and the model ids that the pass looked up are forgotten with
//! it, so no id of a row that the rollback removed is used again.

use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, Transaction, TransactionBehavior, params};

use super::error::WriteError;
use super::lines::{Halt, LineCounts, LineWriter, ModelIds, int};
use super::rows::RowMapper;
use super::session::session_uuid_of;
use crate::index::scan::{AppendReader, FileState, Piece, ReadError, ResumePoint};
use crate::index::schema::LIVE_FILE_CONFLICT_TARGET;
use crate::transcript::ParseCounters;

/// Opens the live row of a main transcript path, or finds it, and returns its id. The
/// update on a conflict changes nothing; it is there so that the row is returned.
static FILE_ROW_SQL: LazyLock<String> = LazyLock::new(|| {
    format!(
        "INSERT INTO files (source_id, rel_path, kind) VALUES (?1, ?2, 'main') \
         ON CONFLICT {LIVE_FILE_CONFLICT_TARGET} DO UPDATE SET rel_path = excluded.rel_path \
         RETURNING id"
    )
});
/// Writes where reading of a file stopped, the file as it was opened and the bad
/// lines of the transaction, added to the stored count.
const PROGRESS_SQL: &str = "UPDATE files SET indexed_offset = ?2, indexed_lines = ?3, \
     anchor_hash = ?4, head_hash = ?5, file_key = ?6, size = ?7, mtime_ns = ?8, status = ?9, \
     bad_lines = bad_lines + ?10, last_indexed_at = ?11 WHERE id = ?1";
/// `status` of a file read to its end.
const STATUS_OK: &str = "ok";
/// `status` of a file read in part.
const STATUS_PARTIAL: &str = "partial";

/// What the writer reads a transcript from: the reader, or a made-up source in tests.
pub(crate) trait PieceSource {
    /// The next piece, `None` at the end; see [`AppendReader::next_piece`].
    fn next_piece(&mut self) -> Result<Option<Piece<'_>>, ReadError>;
    /// Where reading stands after the pieces handed out so far.
    fn resume_point(&self) -> ResumePoint;
    /// The file as it was when it was opened.
    fn file_state(&self) -> FileState;
}

impl PieceSource for AppendReader {
    fn next_piece(&mut self) -> Result<Option<Piece<'_>>, ReadError> {
        Self::next_piece(self)
    }

    fn resume_point(&self) -> ResumePoint {
        Self::resume_point(self)
    }

    fn file_state(&self) -> FileState {
        Self::file_state(self)
    }
}

/// The main transcript that a write goes to. No `Debug`: the path names a project and
/// a session.
pub(crate) struct FileWrite<'a> {
    source_id: i64,
    rel_path: &'a str,
    session_uuid: &'a str,
}

impl<'a> FileWrite<'a> {
    /// The main transcript at `rel_path` below the root of the source `source_id`,
    /// whose lines belong to the session that the path names; `None` when the path is
    /// not that of a main transcript.
    pub(crate) fn main(source_id: i64, rel_path: &'a str) -> Option<Self> {
        let session_uuid = session_uuid_of(rel_path)?;
        Some(Self {
            source_id,
            rel_path,
            session_uuid,
        })
    }
}

/// What a pass keeps from one transcript to the next.
pub(crate) struct PassWrite {
    /// Now, in Unix milliseconds: the time stored as when a file was last indexed.
    clock: fn() -> i64,
    /// The model ids looked up in the pass.
    models: ModelIds,
}

impl PassWrite {
    /// A pass that reads the time from `clock`, [`unix_now_ms`] outside tests.
    pub(crate) fn new(clock: fn() -> i64) -> Self {
        Self {
            clock,
            models: ModelIds::default(),
        }
    }
}

/// How the write of a transcript ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileEnd {
    /// Read up to its length at opening; an unfinished last line stays unread.
    ReadToEnd,
    /// Reading failed; what was read before is committed.
    ReadFailed(ReadError),
    /// A position does not fit an index integer; nothing of the transaction is kept.
    OutOfRange,
}

/// What the write of a transcript committed. Numbers only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FileReport {
    /// Id of the file row, once a transaction committed.
    pub(crate) file_id: Option<i64>,
    /// How the write ended.
    pub(crate) end: FileEnd,
    /// Transactions committed.
    pub(crate) commits: u64,
    /// Bytes read and committed past where reading started, skipped lines included.
    pub(crate) bytes_read: u64,
    /// Lines read and committed, skipped lines included.
    pub(crate) lines_read: u64,
    /// Rows added and bad lines, committed.
    pub(crate) rows: LineCounts,
    /// What the committed lines held.
    pub(crate) parsed: ParseCounters,
    /// Committed lines skipped for being too long.
    pub(crate) oversized_lines: u64,
    /// Committed records whose time is text that is not a time.
    pub(crate) unparsed_times: u64,
}

impl FileReport {
    /// The report of a write that committed nothing.
    fn rolled_back(end: FileEnd) -> Self {
        Self {
            file_id: None,
            end,
            commits: 0,
            bytes_read: 0,
            lines_read: 0,
            rows: LineCounts::default(),
            parsed: ParseCounters::default(),
            oversized_lines: 0,
            unparsed_times: 0,
        }
    }
}

/// Reads `source` to its end, or to its first read error, and writes the rows of its
/// lines, the times and title they give their session and where reading stopped into
/// the live row of `file`, opened when it is missing, in one `IMMEDIATE` transaction.
///
/// The caller writes the files of a session one after the other, and opens `source`
/// at the read position stored for the file, or at the start of a file read again
/// from its start, never on a rewritten file: a line in the place of a stored line
/// adds nothing. A position past the integer range ends the write with
/// [`FileEnd::OutOfRange`] and nothing of it kept. Whatever ends the transaction
/// without its commit forgets the model ids of `pass`.
///
/// # Errors
/// [`WriteError::Database`] when the database refused a statement or the commit;
/// nothing of the transaction is kept.
pub(crate) fn index_file(
    conn: &mut Connection,
    source: &mut dyn PieceSource,
    file: &FileWrite<'_>,
    pass: &mut PassWrite,
) -> Result<FileReport, WriteError> {
    debug_assert!(conn.is_autocommit(), "a transaction is open already");
    let now = pass.clock;
    let mut models = BatchModels {
        models: &mut pass.models,
        committed: false,
    };
    let mut mapper = RowMapper::default();
    let written = write_file(conn, source, file, &mut mapper, &mut models, now);
    match written {
        Ok(written) => Ok(FileReport {
            file_id: Some(written.file_id),
            end: written.end,
            commits: 1,
            bytes_read: written.to.offset.saturating_sub(written.from.offset),
            lines_read: written.to.lines.saturating_sub(written.from.lines),
            rows: written.rows,
            parsed: mapper.parsed,
            oversized_lines: mapper.oversized_lines,
            unparsed_times: mapper.unparsed_times,
        }),
        Err(Halt::OutOfRange) => Ok(FileReport::rolled_back(FileEnd::OutOfRange)),
        Err(Halt::Database(error)) => Err(error),
    }
}

/// Now in Unix milliseconds; 0 before the epoch, and past the integer range.
pub(crate) fn unix_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or(0)
}

/// The model ids of a pass while its transaction is open. Dropped before the commit
/// went through, on any path out, it forgets them.
struct BatchModels<'p> {
    models: &'p mut ModelIds,
    committed: bool,
}

impl Drop for BatchModels<'_> {
    fn drop(&mut self) {
        if !self.committed {
            self.models.forget();
        }
    }
}

/// What a committed write of a file did.
struct Written {
    file_id: i64,
    end: FileEnd,
    from: ResumePoint,
    to: ResumePoint,
    rows: LineCounts,
}

/// Writes the file in one transaction and commits it. On an error the transaction is
/// dropped, which rolls it back, and the writer with it.
fn write_file(
    conn: &mut Connection,
    source: &mut dyn PieceSource,
    file: &FileWrite<'_>,
    mapper: &mut RowMapper,
    models: &mut BatchModels<'_>,
    now: fn() -> i64,
) -> Result<Written, Halt> {
    let from = source.resume_point();
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let file_id = tx
        .prepare_cached(&FILE_ROW_SQL)?
        .query_row(params![file.source_id, file.rel_path], |row| row.get(0))?;
    let mut writer = LineWriter::new(&tx, file_id, file.session_uuid).map_err(Halt::Database)?;
    let end = write_pieces(&tx, source, mapper, &mut writer, models.models)?;
    let to = source.resume_point();
    writer.end_batch(&tx).map_err(Halt::Database)?;
    let at_end = end == FileEnd::ReadToEnd;
    let bad_lines = writer.counts().bad_lines;
    write_progress(
        &tx,
        file_id,
        (&to, source.file_state(), at_end),
        bad_lines,
        now,
    )?;
    tx.commit()?;
    models.committed = true;
    Ok(Written {
        file_id,
        end,
        from,
        to,
        rows: writer.counts(),
    })
}

/// Writes the rows of every piece of `source`, one line at a time, until its end or
/// its first read error.
fn write_pieces(
    tx: &Transaction<'_>,
    source: &mut dyn PieceSource,
    mapper: &mut RowMapper,
    writer: &mut LineWriter<'_>,
    models: &mut ModelIds,
) -> Result<FileEnd, Halt> {
    loop {
        let piece = match source.next_piece() {
            Ok(Some(piece)) => piece,
            Ok(None) => return Ok(FileEnd::ReadToEnd),
            Err(error) => return Ok(FileEnd::ReadFailed(error)),
        };
        mapper.map_piece(&piece, |row| writer.write(tx, row, models))?;
    }
}

/// Writes where reading stopped (`to`), the key of the file as it was opened
/// (`state`) and the bad lines of the transaction. A file read to its end
/// (`at_end`) keeps its size and time at opening and is `ok`; otherwise they are
/// cleared and it is `partial`.
fn write_progress(
    tx: &Transaction<'_>,
    file_id: i64,
    (to, state, at_end): (&ResumePoint, FileState, bool),
    bad_lines: u64,
    now: fn() -> i64,
) -> Result<(), Halt> {
    let size = at_end.then(|| int(state.len)).transpose()?;
    let status = if at_end { STATUS_OK } else { STATUS_PARTIAL };
    tx.prepare_cached(PROGRESS_SQL)?.execute(params![
        file_id,
        int(to.offset)?,
        int(to.lines)?,
        to.anchor_hash,
        to.head_hash,
        state.key.to_string(),
        size,
        state.modified_ns.filter(|_| at_end),
        status,
        int(bad_lines)?,
        now(),
    ])?;
    Ok(())
}

#[cfg(test)]
mod tests;
