//! Writes one transcript into the index: the rows of the lines read and where reading
//! stopped, batch by batch, each batch in a transaction of its own.
//!
//! The file row holds where reading stopped (offset, line count and the hashes of the
//! bytes before it). Each transaction writes it after the rows of the lines it read,
//! and the times and title these give their session, so whatever was committed, a
//! crash included, the stored read position and the stored rows match: reading goes
//! on where the rows end. A transaction that does not commit takes all of it back, the
//! commits before it stay, and the model ids that the pass looked up are forgotten,
//! so no id of a row that the rollback removed is used again.
//!
//! The `parser_version` of a file row is the version of the parser that read the first
//! bytes of the file, its [`PARSER_VERSION`]. Reading on leaves it alone, whatever
//! version reads on: the rows of the earlier lines are still those of the first one. So
//! a 0, from before versions were stored, stays 0. Only a row of which nothing was read
//! yet takes the version that starts to read it, whatever version it held. That holds
//! as long as a stored offset of 0 means that the row has no stored lines, which a
//! caller of [`index_file`] that reads a file again from its start has to see to.
//! Nothing reads a transcript again because its version is old.
//!
//! The `generation` of a file row is not written yet and keeps its default of 0.

use std::sync::LazyLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, Transaction, TransactionBehavior, params};

use super::error::WriteError;
use super::lines::{Halt, LineCounts, LineWriter, ModelIds, int};
use super::rows::RowMapper;
use super::session::session_uuid_of;
use crate::index::scan::{AppendReader, FileState, Piece, ReadError, ResumePoint};
use crate::index::schema::LIVE_FILE_CONFLICT_TARGET;
use crate::transcript::{PARSER_VERSION, ParseCounters};

/// Opens the live row of a main transcript path with the parser version `?3`, or finds
/// it, and returns its id. The update on a conflict gives the version to a row of which
/// nothing was read; any other row gets back the version it has, though SQLite counts
/// it as changed, so that the row is returned.
static FILE_ROW_SQL: LazyLock<String> = LazyLock::new(|| {
    format!(
        "INSERT INTO files (source_id, rel_path, kind, parser_version) \
         VALUES (?1, ?2, 'main', ?3) \
         ON CONFLICT {LIVE_FILE_CONFLICT_TARGET} DO UPDATE SET parser_version = \
         iif(files.indexed_offset = 0, excluded.parser_version, files.parser_version) \
         RETURNING id"
    )
});
/// Writes where reading of a file stopped, the file as it was opened and the bad
/// lines of the transaction, added to the stored count.
const PROGRESS_SQL: &str = "UPDATE files SET indexed_offset = ?2, indexed_lines = ?3, \
     anchor_hash = ?4, head_hash = ?5, file_key = ?6, size = ?7, mtime_ns = ?8, status = ?9, \
     bad_lines = bad_lines + ?10, last_indexed_at = ?11 WHERE id = ?1";
/// `status` of a file read to its end.
pub(super) const STATUS_OK: &str = "ok";
/// `status` of a file read in part.
pub(super) const STATUS_PARTIAL: &str = "partial";
/// Lines after which a transaction commits, unless the pass sets other limits.
const DEFAULT_BATCH_LINES: u64 = 5_000;
/// Bytes after which a transaction commits: 8 MiB.
const DEFAULT_BATCH_BYTES: u64 = 8 << 20;
/// Time after which a transaction commits.
const DEFAULT_BATCH_AGE: Duration = Duration::from_millis(250);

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
    /// When a transaction commits.
    limits: BatchLimits,
    /// Now, in Unix milliseconds: the time stored as when a file was last indexed.
    clock: fn() -> i64,
    /// The model ids looked up in the pass.
    models: ModelIds,
}

impl PassWrite {
    /// A pass whose transactions commit at `limits`, [`BatchLimits::DEFAULT`] outside
    /// tests, and that reads the time from `clock`, [`unix_now_ms`] outside tests.
    pub(crate) fn new(limits: BatchLimits, clock: fn() -> i64) -> Self {
        Self {
            limits,
            clock,
            models: ModelIds::default(),
        }
    }
}

/// When the transaction of a batch commits: at the end of the first piece after which
/// it holds this many lines or bytes, or has been open this long, whichever comes
/// first. The lines of a piece are never split between two transactions, so a batch
/// goes past a limit by at most one piece.
///
/// Two things can hold a transaction open longer than the limits suggest. The reader
/// reads a line to its end before it hands out anything of it: a line longer than
/// [`MAX_LINE_BYTES`](crate::index::scan::MAX_LINE_BYTES), which it skips, and an
/// unfinished last line, of which it hands out nothing, are read inside the
/// transaction all the same. And when a session gets its project late, one statement
/// gives the project to every block of the session written without one, those of
/// earlier batches and of other files included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BatchLimits {
    /// Lines read, skipped lines included.
    pub(crate) lines: u64,
    /// Bytes read, those of skipped lines included.
    pub(crate) bytes: u64,
    /// Time since the transaction began, reading included.
    pub(crate) age: Duration,
}

impl BatchLimits {
    /// 5000 lines, 8 MiB or 250 ms.
    pub(crate) const DEFAULT: Self = Self {
        lines: DEFAULT_BATCH_LINES,
        bytes: DEFAULT_BATCH_BYTES,
        age: DEFAULT_BATCH_AGE,
    };

    /// Whether a batch that read `lines` lines and `bytes` bytes in `age` is full.
    fn reached(&self, lines: u64, bytes: u64, age: Duration) -> bool {
        lines >= self.lines || bytes >= self.bytes || age >= self.age
    }
}

/// How the write of a transcript ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileEnd {
    /// Read up to its length at opening; an unfinished last line stays unread.
    ReadToEnd,
    /// The caller stopped the write after a commit, before the end of the file; what
    /// was read before is committed.
    Stopped,
    /// Reading failed; what was read before is committed.
    ReadFailed(ReadError),
    /// A position does not fit an index integer; nothing of the transaction it came up
    /// in is kept, the commits before it stay.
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

/// What the write of a transcript has committed so far, as its caller is told after
/// each commit. Numbers only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Committed {
    /// Offset of the stored read position.
    pub(crate) offset: u64,
    /// Lines before the stored read position.
    pub(crate) lines: u64,
    /// Bytes read past where the write started, skipped lines included: the total
    /// that this write has committed so far.
    pub(crate) bytes_read: u64,
    /// Lines that could not be parsed or read: the total that this write has committed
    /// so far, not the count stored for the file.
    pub(crate) bad_lines: u64,
    /// Whether the commit is the last one of a file read to its end.
    pub(crate) at_end: bool,
}

/// Whether the write of a transcript goes on after a commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Flow {
    /// Read and write the next batch.
    Continue,
    /// End the write; the next one starts at the stored read position.
    Stop,
}

/// Reads `source` to its end, or to its first read error, and writes the rows of its
/// lines, the times and title they give their session and where reading stopped into
/// the live row of `file`, opened when it is missing, batch by batch: each batch in an
/// `IMMEDIATE` transaction that commits at the limits of `pass`. A file row committed
/// before the end of the file is `partial`, without size and time.
///
/// The caller writes the files of a session one after the other, and opens `source`
/// at the read position stored for the file, or at the start of a file read again
/// from its start, never on a rewritten file: a line in the place of a stored line
/// adds nothing. Of the bytes before the resume point, the reader checks only the first
/// 4096 of the file and the 4096 just before the point: a change between them that
/// keeps the length of what was read, such as a line rewritten in place to one of the
/// same length, is noticed by neither the reader nor the writer, and the stored rows of
/// the line stay as they were. A position past the integer range ends the write with
/// [`FileEnd::OutOfRange`] and nothing of its transaction kept. Whatever ends a
/// transaction without its commit forgets the model ids of `pass`.
///
/// A caller that reads a file again from its start must first delete the stored rows of
/// the file and set its stored offset to 0, both in the same transaction. Without that, a
/// read that fails before its first piece stores the offset 0 beside the old rows, and
/// the next read marks these with the version of the running parser, which did not read
/// them. No caller reads a file again from its start today.
///
/// After each commit, with no transaction open, `on_commit` is told what the write
/// has committed so far. [`Flow::Stop`] after a commit before the end of the file ends
/// the write with [`FileEnd::Stopped`] before anything more is read; after the last
/// commit it changes nothing. A panic of `on_commit` leaves the commits as they are.
///
/// # Errors
/// [`WriteError::Database`] when the database refused a statement or a commit;
/// nothing of that transaction is kept, the commits before it stay.
pub(crate) fn index_file(
    conn: &mut Connection,
    source: &mut dyn PieceSource,
    file: &FileWrite<'_>,
    pass: &mut PassWrite,
    on_commit: &mut dyn FnMut(&Committed) -> Flow,
) -> Result<FileReport, WriteError> {
    debug_assert!(conn.is_autocommit(), "a transaction is open already");
    let mut writing = Writing {
        mapper: RowMapper::default(),
        from: source.resume_point(),
        report: FileReport::rolled_back(FileEnd::OutOfRange),
    };
    let end = loop {
        let (committed, end) = match writing.batch(conn, source, file, pass) {
            Ok(batch) => batch,
            Err(Halt::OutOfRange) => break FileEnd::OutOfRange,
            Err(Halt::Database(error)) => return Err(error),
        };
        match (end, on_commit(&committed)) {
            (Some(end), _) => break end,
            (None, Flow::Stop) => break FileEnd::Stopped,
            (None, Flow::Continue) => {}
        }
    };
    Ok(FileReport {
        end,
        ..writing.report
    })
}

/// Now in Unix milliseconds; 0 before the epoch, and past the integer range.
pub(crate) fn unix_now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or(0)
}

/// The model ids of a pass while one transaction is open; each transaction gets its
/// own. Dropped before its commit went through, on any path out, it forgets them all:
/// those of the transaction may name rows that the rollback removed, those of earlier
/// commits are looked up again.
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

/// A write of one transcript: the mapper of its reading, where the reading began and
/// what its commits hold so far.
struct Writing {
    mapper: RowMapper,
    from: ResumePoint,
    /// What the commits so far hold; its `end` is set when the write ends.
    report: FileReport,
}

impl Writing {
    /// Writes the next batch of the file in a transaction and commits it: the rows of
    /// the pieces up to the end of the first that fills the batch, the end of the file
    /// or its first read error, then the times and title of the session and where
    /// reading stopped. Returns what the write has committed, and how it ended when it
    /// ended with the commit. On an error the transaction is dropped, which rolls it
    /// back, with its writer.
    fn batch(
        &mut self,
        conn: &mut Connection,
        source: &mut dyn PieceSource,
        file: &FileWrite<'_>,
        pass: &mut PassWrite,
    ) -> Result<(Committed, Option<FileEnd>), Halt> {
        let mut models = BatchModels {
            models: &mut pass.models,
            committed: false,
        };
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let file_id = match self.report.file_id {
            Some(id) => id,
            None => tx.prepare_cached(&FILE_ROW_SQL)?.query_row(
                params![file.source_id, file.rel_path, PARSER_VERSION],
                |row| row.get(0),
            )?,
        };
        let mut writer =
            LineWriter::new(&tx, file_id, file.session_uuid).map_err(Halt::Database)?;
        let lines = (&mut self.mapper, &mut writer, &mut *models.models);
        let end = write_pieces(&tx, source, lines, &pass.limits)?;
        let to = source.resume_point();
        writer.end_batch(&tx).map_err(Halt::Database)?;
        let at_end = end == Some(FileEnd::ReadToEnd);
        let rows = writer.counts();
        let state = source.file_state();
        write_progress(
            &tx,
            file_id,
            (&to, state, at_end),
            rows.bad_lines,
            pass.clock,
        )?;
        tx.commit()?;
        models.committed = true;
        self.committed(file_id, &to, rows);
        let committed = Committed {
            offset: to.offset,
            lines: to.lines,
            bytes_read: self.report.bytes_read,
            bad_lines: self.report.rows.bad_lines,
            at_end,
        };
        Ok((committed, end))
    }

    /// Takes in a commit of the file row `file_id` that wrote `rows` and stored `to`.
    fn committed(&mut self, file_id: i64, to: &ResumePoint, rows: LineCounts) {
        let report = &mut self.report;
        report.file_id = Some(file_id);
        report.commits += 1;
        report.bytes_read = to.offset.saturating_sub(self.from.offset);
        report.lines_read = to.lines.saturating_sub(self.from.lines);
        report.rows += rows;
        report.parsed = self.mapper.parsed.clone();
        report.oversized_lines = self.mapper.oversized_lines;
        report.unparsed_times = self.mapper.unparsed_times;
    }
}

/// Writes the rows of the pieces of `source`, one line at a time, until a piece fills
/// the batch (`None`), the end of the file or its first read error.
fn write_pieces(
    tx: &Transaction<'_>,
    source: &mut dyn PieceSource,
    (mapper, writer, models): (&mut RowMapper, &mut LineWriter<'_>, &mut ModelIds),
    limits: &BatchLimits,
) -> Result<Option<FileEnd>, Halt> {
    let (from, opened) = (source.resume_point(), Instant::now());
    loop {
        let piece = match source.next_piece() {
            Ok(Some(piece)) => piece,
            Ok(None) => return Ok(Some(FileEnd::ReadToEnd)),
            Err(error) => return Ok(Some(FileEnd::ReadFailed(error))),
        };
        mapper.map_piece(&piece, |row| writer.write(tx, row, models))?;
        let to = source.resume_point();
        let lines = to.lines.saturating_sub(from.lines);
        let bytes = to.offset.saturating_sub(from.offset);
        if limits.reached(lines, bytes, opened.elapsed()) {
            return Ok(None);
        }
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
