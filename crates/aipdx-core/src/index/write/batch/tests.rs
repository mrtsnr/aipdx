//! Tests of writing a whole transcript and where its reading stopped. The transcripts
//! are synthetic and come from a made-up source in place of the reader; the database
//! is a migrated one in memory that enforces foreign keys.

use std::io;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::Ordering;
use std::time::Duration;

use rusqlite::Connection;
use serde_json::json;

use super::{
    BatchLimits, Committed, FileEnd, FileReport, FileWrite, Flow, PassWrite, PieceSource,
    WriteError, index_file, unix_now_ms,
};
use crate::index::hash::xxh3;
use crate::index::scan::{Chunk, FileState, Piece, ReadError, ResumePoint};
use crate::index::write::session::session_uuid_of;
use crate::index::write::tests::{
    FILE_ROWS_SQL, VERSIONS_SQL, count, count_commits, dump_but_versions, full_dump, indexed_db,
    refuse_commits_from, table,
};
use crate::safefs::FileKey;
use crate::transcript::{FIRST_LINE, PARSER_VERSION, ParseCounters};

const SESSION_ID: &str = "0b0c2c8e-1d2a-4f00-9a3b-5c6d7e8f9a0b";
const PATH: &str = "projects/p/0b0c2c8e-1d2a-4f00-9a3b-5c6d7e8f9a0b.jsonl";
/// The source row that [`indexed_db`] adds.
const SOURCE_ID: i64 = 1;
/// The time every test pass stores as when a file was last indexed.
const NOW: i64 = 1_767_369_600_000;
/// Device and inode of the made-up file, and its key as the index stores it.
const DEVICE: u64 = 7;
const INODE: u64 = 42;
const KEY: &str = "'7:42'";
const MTIME_NS: i64 = 1_767_369_601_000_000_000;
/// Bytes the hashes of a resume point are taken of, as the reader takes them.
const HASH_WINDOW: usize = 4096;
/// What a made-up source that panics says; no transcript text.
const SOURCE_PANIC: &str = "the made-up source panics";
/// A time earlier than any run of these tests: 2025-12-06T05:33:20Z.
const WRITTEN_BEFORE: i64 = 1_765_000_000_000;
/// The type of every column of every file row.
const FILE_TYPES_SQL: &str = "SELECT typeof(id), typeof(source_id), typeof(rel_path), \
     typeof(kind), typeof(generation), typeof(session_id), typeof(size), typeof(mtime_ns), \
     typeof(file_key), typeof(head_hash), typeof(indexed_offset), typeof(indexed_lines), \
     typeof(anchor_hash), typeof(bad_lines), typeof(status), typeof(parser_version), \
     typeof(last_indexed_at) FROM files ORDER BY id";
const SESSION_SQL: &str =
    "SELECT session_uuid, first_ts, last_ts, title, title_source FROM sessions ORDER BY id";
/// The project of each block, by the file and line of its message.
const BLOCK_PROJECTS_SQL: &str = "SELECT f.rel_path, m.line_no, p.cwd FROM content_blocks b \
     JOIN messages m ON m.id = b.message_id JOIN files f ON f.id = m.file_id \
     LEFT JOIN projects p ON p.id = b.project_id ORDER BY m.file_id, m.byte_offset";

fn fixed_clock() -> i64 {
    NOW
}

/// The lines of a transcript: a user line with a working directory, an assistant line
/// of a model, a line that is not JSON, a custom title and a user line with a text of
/// 5000 bytes, so that the two hashes of a resume point after it differ.
fn transcript() -> Vec<String> {
    vec![
        r#"{"type":"user","cwd":"/work","timestamp":"2026-01-02T16:00:01Z","message":{"content":"hi"}}"#.to_owned(),
        r#"{"type":"assistant","timestamp":"2026-01-02T16:00:03Z","message":{"model":"model-x","content":[{"type":"text","text":"yes"}]}}"#.to_owned(),
        "oops".to_owned(),
        r#"{"type":"custom-title","customTitle":"T"}"#.to_owned(),
        format!(
            r#"{{"type":"user","timestamp":"2026-01-02T16:00:02Z","message":{{"content":"{}"}}}}"#,
            "y".repeat(5000)
        ),
    ]
}

/// `lines`, each ended by a line feed, then `tail` without one.
fn text_of(lines: &[String], tail: &str) -> String {
    let mut text: String = lines.iter().map(|line| format!("{line}\n")).collect();
    text.push_str(tail);
    text
}

fn widen(count: usize) -> u64 {
    u64::try_from(count).expect("a small count")
}

/// A made-up reader of `text`: it hands out pieces of up to `per_piece` complete
/// lines, the lines whose index is in `oversized` as skipped lines, and after
/// `pieces_left` pieces it fails for good. Its offsets are shifted by `shift`; its
/// resume points carry the hashes that the reader takes.
struct FakeSource {
    text: Vec<u8>,
    shift: u64,
    pos: usize,
    lines: u64,
    per_piece: usize,
    oversized: Vec<u64>,
    pieces_left: Option<usize>,
    /// Whether it fails by panicking instead of with an error.
    panics: bool,
    state: FileState,
}

impl FakeSource {
    /// A source of `text`, read from its start.
    fn new(text: &str) -> Self {
        Self {
            text: text.as_bytes().to_vec(),
            shift: 0,
            pos: 0,
            lines: 0,
            per_piece: 2,
            oversized: Vec::new(),
            pieces_left: None,
            panics: false,
            state: FileState {
                len: widen(text.len()),
                modified_ns: Some(MTIME_NS),
                key: FileKey::made_up(DEVICE, INODE, None),
            },
        }
    }

    /// A source of `text` read on from the point stored for the file row `file_id`.
    fn resumed(text: &str, conn: &Connection, file_id: i64) -> Self {
        let (offset, lines): (i64, i64) = conn
            .query_row(
                "SELECT indexed_offset, indexed_lines FROM files WHERE id = ?1",
                [file_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .expect("stored point");
        let mut source = Self::new(text);
        source.pos = usize::try_from(offset).expect("small offset");
        source.lines = u64::try_from(lines).expect("small count");
        source
    }

    /// The same source, failing after `pieces` pieces.
    fn failing_after(mut self, pieces: usize) -> Self {
        self.pieces_left = Some(pieces);
        self
    }

    fn line_end(&self, from: usize) -> Option<usize> {
        let found = self.text[from..].iter().position(|byte| *byte == b'\n');
        found.map(|index| from + index + 1)
    }
}

impl PieceSource for FakeSource {
    fn next_piece(&mut self) -> Result<Option<Piece<'_>>, ReadError> {
        if self.pieces_left == Some(0) {
            assert!(!self.panics, "{SOURCE_PANIC}");
            return Err(ReadError::Io(io::ErrorKind::TimedOut));
        }
        let Some(mut end) = self.line_end(self.pos) else {
            return Ok(None);
        };
        self.pieces_left = self.pieces_left.map(|left| left - 1);
        let (start, first_line) = (self.pos, self.lines + FIRST_LINE);
        let skipped = self.oversized.contains(&self.lines);
        self.lines += 1;
        let mut taken = 1;
        while !skipped && taken < self.per_piece && !self.oversized.contains(&self.lines) {
            let Some(next) = self.line_end(end) else {
                break;
            };
            end = next;
            self.lines += 1;
            taken += 1;
        }
        self.pos = end;
        let offset = self.shift + widen(start);
        Ok(Some(if skipped {
            Piece::Oversized {
                offset,
                line: first_line,
            }
        } else {
            Piece::Lines(Chunk {
                bytes: &self.text[start..end],
                offset,
                first_line,
            })
        }))
    }

    fn resume_point(&self) -> ResumePoint {
        let read = &self.text[..self.pos];
        let hash = |bytes: &[u8]| (self.pos > 0).then(|| xxh3(bytes));
        ResumePoint {
            offset: self.shift + widen(self.pos),
            lines: self.lines,
            anchor_hash: hash(&read[read.len().saturating_sub(HASH_WINDOW)..]),
            head_hash: hash(&read[..read.len().min(HASH_WINDOW)]),
        }
    }

    fn file_state(&self) -> FileState {
        self.state
    }
}

/// Limits that no write reaches: a file is written in one transaction.
const ONE_BATCH: BatchLimits = BatchLimits {
    lines: u64::MAX,
    bytes: u64::MAX,
    age: Duration::MAX,
};

/// A pass that writes each file in one transaction.
fn pass() -> PassWrite {
    PassWrite::new(ONE_BATCH, fixed_clock)
}

/// Writes `source` as the main transcript `path` of the source of [`indexed_db`].
fn write_at(
    conn: &mut Connection,
    source: &mut FakeSource,
    path: &str,
    pass: &mut PassWrite,
) -> Result<FileReport, WriteError> {
    let file = FileWrite::main(SOURCE_ID, path).expect("a main transcript path");
    index_file(conn, source, &file, pass, &mut |_| Flow::Continue)
}

/// Writes `source` as the transcript [`PATH`] in a pass of its own.
fn write(conn: &mut Connection, source: &mut FakeSource) -> FileReport {
    write_at(conn, source, PATH, &mut pass()).expect("written")
}

#[test]
fn final_commit_writes_size_time_and_key_from_the_opening() {
    let tail = r#"{"type":"user""#;
    let text = text_of(&transcript(), tail);
    let mut conn = indexed_db(&[]);
    let report = write(&mut conn, &mut FakeSource::new(&text));
    let (offset, len) = (text.len() - tail.len(), text.len());
    let read = &text.as_bytes()[..offset];
    let head = xxh3(&read[..HASH_WINDOW]);
    let anchor = xxh3(&read[offset - HASH_WINDOW..]);
    assert_ne!(head, anchor);
    assert_eq!(
        table(&conn, FILE_ROWS_SQL),
        [format!(
            "1 '{PATH}' 'main' 'ok' {len} {MTIME_NS} {KEY} {head} {offset} 5 {anchor} 1 {NOW}"
        )]
    );
    assert_eq!(report.end, FileEnd::ReadToEnd);
    assert_eq!((report.file_id, report.commits), (Some(1), 1));
    assert_eq!((report.bytes_read, report.lines_read), (widen(offset), 5));
    let rows = report.rows;
    let counts = (rows.messages, rows.blocks, rows.bad_lines, rows.issues_kept);
    assert_eq!(counts, (4, 4, 1, 1));
    // The session is the one that the path names; its times and its title went into
    // the transaction before the commit.
    assert_eq!(
        table(&conn, SESSION_SQL),
        [format!(
            "'{SESSION_ID}' 1767369601000 1767369603000 'T' 'custom'"
        )]
    );
}

#[test]
fn unfinished_last_line_leaves_offset_below_size() {
    let tail = r#"{"type":"user","message":{"content":"half"#;
    let text = text_of(&transcript()[..2], tail);
    let mut conn = indexed_db(&[]);
    let report = write(&mut conn, &mut FakeSource::new(&text));
    let stored = "SELECT status, indexed_offset, size, indexed_lines FROM files";
    let offset = text.len() - tail.len();
    assert_eq!(
        table(&conn, stored),
        [format!("'ok' {offset} {} 2", text.len())]
    );
    assert_eq!(report.rows.messages, 2);
    assert_eq!(count(&conn, "messages"), 2);
}

#[test]
fn empty_transcript_gets_an_ok_row_and_no_session() {
    for text in ["", r#"{"type":"user","cwd":"/work""#] {
        let mut conn = indexed_db(&[]);
        let report = write(&mut conn, &mut FakeSource::new(text));
        let len = text.len();
        assert_eq!(
            table(&conn, FILE_ROWS_SQL),
            [format!(
                "1 '{PATH}' 'main' 'ok' {len} {MTIME_NS} {KEY} NULL 0 0 NULL 0 {NOW}"
            )]
        );
        for table in ["sessions", "messages", "projects", "parse_errors"] {
            assert_eq!(count(&conn, table), 0, "{table}");
        }
        assert_eq!(report.end, FileEnd::ReadToEnd);
        assert_eq!((report.file_id, report.lines_read), (Some(1), 0));
    }
}

#[test]
fn a_known_transcript_keeps_its_row() {
    let mut conn = indexed_db(&["projects/p/other.jsonl"]);
    conn.execute(
        "INSERT INTO files (source_id, rel_path, kind, status) VALUES (1, ?1, 'main', 'gone')",
        [PATH],
    )
    .expect("known row");
    let text = text_of(&transcript()[..1], "");
    let report = write(&mut conn, &mut FakeSource::new(&text));
    assert_eq!(report.file_id, Some(2));
    let rows = "SELECT id, rel_path, status FROM files ORDER BY id";
    assert_eq!(
        table(&conn, rows),
        [
            "1 'projects/p/other.jsonl' 'pending'".to_owned(),
            format!("2 '{PATH}' 'ok'")
        ]
    );
}

#[test]
fn read_error_mid_file_keeps_what_was_read() {
    let text = text_of(&transcript(), "");
    let mut conn = indexed_db(&[]);
    let report = write(&mut conn, &mut FakeSource::new(&text).failing_after(1));
    let failed = ReadError::Io(io::ErrorKind::TimedOut);
    assert_eq!(report.end, FileEnd::ReadFailed(failed));
    assert_eq!((report.commits, report.lines_read), (1, 2));
    let offset = transcript()[0].len() + transcript()[1].len() + 2;
    let hash = xxh3(&text.as_bytes()[..offset]);
    assert_eq!(
        table(&conn, FILE_ROWS_SQL),
        [format!(
            "1 '{PATH}' 'main' 'partial' NULL NULL {KEY} {hash} {offset} 2 {hash} 0 {NOW}"
        )]
    );
    assert_eq!(count(&conn, "messages"), 2);
    // The times of the session went into the transaction before its commit.
    assert_eq!(
        table(&conn, SESSION_SQL),
        [format!(
            "'{SESSION_ID}' 1767369601000 1767369603000 NULL NULL"
        )]
    );
}

#[test]
fn lost_commit_leaves_rows_and_cursor_together() {
    let text = text_of(&transcript(), "");
    let whole = {
        let mut conn = indexed_db(&[]);
        write(&mut conn, &mut FakeSource::new(&text));
        full_dump(&conn)
    };
    let mut conn = indexed_db(&[]);
    let mut pass = pass();
    let mut first = FakeSource::new(&text).failing_after(1);
    write_at(&mut conn, &mut first, PATH, &mut pass).expect("first part");
    let before = full_dump(&conn);
    // The one commit of the rest of the file is taken back.
    let refused = count_commits(&mut conn, true);
    let mut rest = FakeSource::resumed(&text, &conn, 1);
    let result = write_at(&mut conn, &mut rest, PATH, &mut pass);
    assert!(matches!(result, Err(WriteError::Database(_))));
    assert_eq!(refused.load(Ordering::SeqCst), 1);
    assert_eq!(full_dump(&conn), before);
    // Written again, the rest goes in with one commit and ends as a write in one go.
    let kept = count_commits(&mut conn, false);
    let mut rest = FakeSource::resumed(&text, &conn, 1);
    write_at(&mut conn, &mut rest, PATH, &mut pass).expect("written");
    assert_eq!(kept.load(Ordering::SeqCst), 1);
    assert_eq!(full_dump(&conn), whole);
}

#[test]
fn a_read_from_a_stored_position_gives_earlier_parse_errors_no_version() {
    // A line that names a version, a user line, then two bad lines around a user line;
    // reading stops after the first two lines.
    let lines = [
        r#"{"type":"user","version":"2.1.0"}"#,
        r#"{"type":"user","uuid":"u-2"}"#,
        "oops",
        r#"{"type":"user","uuid":"u-4"}"#,
        "oops again",
    ]
    .map(str::to_owned);
    let text = text_of(&lines, "");
    let (bad, worse) = (lines[..2].concat().len() + 2, lines[..4].concat().len() + 4);
    let mut conn = indexed_db(&[]);
    write(&mut conn, &mut FakeSource::new(&text));
    let in_one_go = dump_but_versions(&conn);
    assert_eq!(
        table(&conn, VERSIONS_SQL),
        [format!("{bad} '2.1.0'"), format!("{worse} '2.1.0'")]
    );
    // The rest read after a read error, or written again after its commit was taken
    // back: the same rows, but the bad lines before the first line of the read that
    // names a version get none.
    for refuse_first in [false, true] {
        let mut conn = indexed_db(&[]);
        let mut pass = pass();
        let mut first = FakeSource::new(&text).failing_after(1);
        write_at(&mut conn, &mut first, PATH, &mut pass).expect("first part");
        if refuse_first {
            count_commits(&mut conn, true);
            let mut rest = FakeSource::resumed(&text, &conn, 1);
            assert!(write_at(&mut conn, &mut rest, PATH, &mut pass).is_err());
            conn.commit_hook(None::<fn() -> bool>).expect("no hook");
        }
        let mut rest = FakeSource::resumed(&text, &conn, 1);
        write_at(&mut conn, &mut rest, PATH, &mut pass).expect("rest");
        assert_eq!(dump_but_versions(&conn), in_one_go, "{refuse_first}");
        assert_eq!(
            table(&conn, VERSIONS_SQL),
            [format!("{bad} NULL"), format!("{worse} NULL")],
            "{refuse_first}"
        );
    }
}

#[test]
fn a_failed_commit_forgets_new_model_ids() {
    let text = text_of(&transcript(), "");
    let mut conn = indexed_db(&[]);
    let mut pass = pass();
    conn.commit_hook(Some(|| true)).expect("hook");
    let lost = write_at(&mut conn, &mut FakeSource::new(&text), PATH, &mut pass);
    assert!(matches!(lost, Err(WriteError::Database(_))));
    assert_eq!(count(&conn, "models"), 0);
    conn.commit_hook(None::<fn() -> bool>).expect("no hook");
    let report = write_at(&mut conn, &mut FakeSource::new(&text), PATH, &mut pass);
    assert_eq!(report.map(|report| report.rows.messages), Ok(4));
    let models = "SELECT d.raw_name FROM messages m JOIN models d ON d.id = m.model_id";
    assert_eq!(table(&conn, models), ["'model-x'"]);
}

#[test]
fn a_panic_mid_write_takes_the_transaction_back_and_forgets_new_model_ids() {
    let model = |name: &str| {
        json!({"type": "assistant", "message": {"model": name, "content": "x"}}).to_string()
    };
    let other = "projects/q/0b0c2c8e-1d2a-4f00-9a3b-5c6d7e8f9a0c.jsonl";
    let text = text_of(&[model("model-z"), model("model-z")], "");
    let mut conn = indexed_db(&[]);
    let mut pass = pass();
    let before = full_dump(&conn);
    // The first line, of a new model, is written; reading the second panics.
    let mut source = FakeSource::new(&text).failing_after(1);
    (source.per_piece, source.panics) = (1, true);
    let caught = panic::catch_unwind(AssertUnwindSafe(|| {
        write_at(&mut conn, &mut source, PATH, &mut pass)
    }));
    assert!(caught.is_err());
    assert!(conn.is_autocommit());
    assert_eq!(full_dump(&conn), before);
    // Another model takes the id that the panic took back, then the first is written.
    let mut another = FakeSource::new(&text_of(&[model("model-y")], ""));
    write_at(&mut conn, &mut another, other, &mut pass).expect("another model");
    write_at(&mut conn, &mut FakeSource::new(&text), PATH, &mut pass).expect("written");
    let models = "SELECT f.rel_path, d.raw_name FROM messages m JOIN files f ON f.id = \
         m.file_id JOIN models d ON d.id = m.model_id ORDER BY m.id";
    assert_eq!(
        table(&conn, models),
        [
            format!("'{other}' 'model-y'"),
            format!("'{PATH}' 'model-z'"),
            format!("'{PATH}' 'model-z'"),
        ]
    );
}

#[test]
fn positions_past_the_integer_range_roll_the_batch_back() {
    let last = u64::try_from(i64::MAX).expect("positive");
    let first = widen(transcript()[0].len());
    // The first line starts in range, the last one at the largest position; then the
    // second line, or only the end of the first, is past it.
    for (lines, shift) in [(5, last - first), (1, last - first), (1, last)] {
        let text = text_of(&transcript()[..lines], "");
        let mut conn = indexed_db(&[]);
        let mut source = FakeSource::new(&text);
        source.shift = shift;
        let report = write(&mut conn, &mut source);
        assert_eq!(report, FileReport::rolled_back(FileEnd::OutOfRange));
        let read = (report.bytes_read, report.lines_read, report.oversized_lines);
        assert_eq!((report.file_id, report.commits, read), (None, 0, (0, 0, 0)));
        assert_eq!(report.rows.messages + report.unparsed_times, 0);
        assert_eq!(report.parsed, ParseCounters::default());
        for table in ["files", "sessions", "messages", "content_blocks", "models"] {
            assert_eq!(count(&conn, table), 0, "{table}");
        }
    }
    // A file written before keeps what it had.
    let text = text_of(&transcript(), "");
    let mut conn = indexed_db(&[]);
    write(&mut conn, &mut FakeSource::new(&text).failing_after(1));
    let before = full_dump(&conn);
    let mut source = FakeSource::resumed(&text, &conn, 1);
    source.shift = last;
    let report = write(&mut conn, &mut source);
    assert_eq!(report.end, FileEnd::OutOfRange);
    assert_eq!(full_dump(&conn), before);
}

#[test]
fn bad_lines_add_up_across_files_reads() {
    let lines = ["bad", "bad", r#"{"type":"user"}"#, "bad", "bad", "bad"].map(str::to_owned);
    let text = text_of(&lines, "");
    let mut conn = indexed_db(&[]);
    let first = write(&mut conn, &mut FakeSource::new(&text).failing_after(2));
    assert_eq!(first.rows.bad_lines, 3);
    let mut rest = FakeSource::resumed(&text, &conn, 1);
    let second = write(&mut conn, &mut rest);
    assert_eq!(second.rows.bad_lines, 2);
    let stored = "SELECT bad_lines, indexed_lines FROM files";
    assert_eq!(table(&conn, stored), ["5 6"]);
    assert_eq!(count(&conn, "parse_errors"), 5);
}

#[test]
fn a_resumed_read_reports_only_the_bytes_and_lines_it_read() {
    let lines = transcript();
    let text = text_of(&lines, "");
    let sizes: Vec<u64> = lines.iter().map(|line| widen(line.len()) + 1).collect();
    let mut conn = indexed_db(&[]);
    let first = write(&mut conn, &mut FakeSource::new(&text).failing_after(1));
    assert_eq!(
        (first.bytes_read, first.lines_read),
        (sizes[0] + sizes[1], 2)
    );
    // Lines 3 and 4, then a read error; then line 5.
    let mut middle = FakeSource::resumed(&text, &conn, 1).failing_after(1);
    let second = write(&mut conn, &mut middle);
    assert_eq!(
        (second.bytes_read, second.lines_read),
        (sizes[2] + sizes[3], 2)
    );
    let mut last = FakeSource::resumed(&text, &conn, 1);
    let third = write(&mut conn, &mut last);
    assert_eq!((third.bytes_read, third.lines_read), (sizes[4], 1));
    assert_eq!(third.end, FileEnd::ReadToEnd);
}

#[test]
fn bad_lines_count_every_bad_line_past_the_parse_error_limit_and_again_when_read_again() {
    let mut lines = vec!["bad".to_owned(); 105];
    lines.push(r#"{"type":"user"}"#.to_owned());
    let text = text_of(&lines, "");
    let mut conn = indexed_db(&[]);
    let report = write(&mut conn, &mut FakeSource::new(&text));
    assert_eq!((report.rows.bad_lines, report.rows.issues_kept), (105, 100));
    let stored = "SELECT bad_lines FROM files";
    assert_eq!(table(&conn, stored), ["105"]);
    assert_eq!(count(&conn, "parse_errors"), 100);
    // Read again from its start, the file counts its bad lines again; it keeps no
    // more parse errors.
    write(&mut conn, &mut FakeSource::new(&text));
    assert_eq!(table(&conn, stored), ["210"]);
    assert_eq!(count(&conn, "parse_errors"), 100);
}

#[test]
fn files_row_holds_only_integers_and_text() {
    let text = text_of(&transcript(), "");
    let mut conn = indexed_db(&[]);
    write(&mut conn, &mut FakeSource::new(&text));
    let other = "projects/q/0b0c2c8e-1d2a-4f00-9a3b-5c6d7e8f9a0c.jsonl";
    let mut failing = FakeSource::new(&text).failing_after(1);
    write_at(&mut conn, &mut failing, other, &mut pass()).expect("written");
    let int = "'integer'";
    let read_whole = format!(
        "{int} {int} 'text' 'text' {int} 'null' {int} {int} 'text' {int} {int} {int} {int} \
         {int} 'text' {int} {int}"
    );
    let read_in_part = format!(
        "{int} {int} 'text' 'text' {int} 'null' 'null' 'null' 'text' {int} {int} {int} {int} \
         {int} 'text' {int} {int}"
    );
    assert_eq!(table(&conn, FILE_TYPES_SQL), [read_whole, read_in_part]);
}

#[test]
fn rows_are_written_once_when_a_file_is_read_again_from_the_start() {
    let lines = transcript();
    let good = [&lines[..2], &lines[3..]].concat();
    let text = text_of(&good, "");
    let mut conn = indexed_db(&[]);
    write(&mut conn, &mut FakeSource::new(&text));
    let once = full_dump(&conn);
    let again = write(&mut conn, &mut FakeSource::new(&text));
    assert_eq!(full_dump(&conn), once);
    assert_eq!(again.rows.messages + again.rows.blocks, 0);
    assert_eq!(again.file_id, Some(1));
}

#[test]
fn files_of_one_session_are_written_one_after_the_other() {
    let first = format!("projects/a/{SESSION_ID}.jsonl");
    let second = format!("projects/b/{SESSION_ID}.jsonl");
    let plain = r#"{"type":"user","message":{"content":[{"type":"text","text":"a"}]}}"#;
    let with_cwd =
        r#"{"type":"user","cwd":"/work","message":{"content":[{"type":"text","text":"b"}]}}"#;
    let mut conn = indexed_db(&[]);
    let mut pass = pass();
    let early = text_of(&[plain.to_owned()], "");
    write_at(&mut conn, &mut FakeSource::new(&early), &first, &mut pass).expect("first");
    let other = text_of(&[with_cwd.to_owned()], "");
    write_at(&mut conn, &mut FakeSource::new(&other), &second, &mut pass).expect("second");
    // The first file grows and is read on: its new block gets the project that the
    // second file gave the session.
    let grown = text_of(&[plain.to_owned(), plain.to_owned()], "");
    let mut rest = FakeSource::resumed(&grown, &conn, 1);
    write_at(&mut conn, &mut rest, &first, &mut pass).expect("first again");
    assert_eq!(
        table(&conn, BLOCK_PROJECTS_SQL),
        [
            format!("'{first}' 1 '/work'"),
            format!("'{first}' 2 '/work'"),
            format!("'{second}' 1 '/work'"),
        ]
    );
    assert_eq!(count(&conn, "sessions"), 1);
}

#[test]
fn a_new_generation_of_a_transcript_gets_its_own_row_and_titles_in_write_order() {
    let title = |kind: &str, key: &str, text: &str| json!({"type": kind, key: text}).to_string();
    let custom = |text: &str| title("custom-title", "customTitle", text);
    let ai = |text: &str| title("ai-title", "aiTitle", text);
    let generations = [
        (vec![custom("Old"), ai("First")], "'Old' 'custom'"),
        (vec![ai("Second")], "'Old' 'custom'"),
        (vec![ai("Third"), custom("New")], "'New' 'custom'"),
    ];
    let mut conn = indexed_db(&[]);
    let mut pass = pass();
    for (generation, (lines, expected)) in (1..).zip(generations) {
        let text = text_of(&lines, "");
        let report = write_at(&mut conn, &mut FakeSource::new(&text), PATH, &mut pass);
        assert_eq!(report.map(|report| report.file_id), Ok(Some(generation)));
        let titles = "SELECT title, title_source FROM sessions";
        assert_eq!(table(&conn, titles), [expected], "generation {generation}");
        // The next generation is a rewrite: its old row is set aside.
        conn.execute("UPDATE files SET status = 'superseded'", [])
            .expect("superseded");
    }
    assert_eq!(count(&conn, "messages"), 5);
}

#[test]
fn the_report_carries_what_the_committed_lines_held() {
    let text_item = json!({"type": "text", "text": "a"});
    let items = vec![text_item; 4097];
    let result = json!({"type": "tool_result", "tool_use_id": "t", "content": items});
    let lines = [
        json!({"type": "user", "message": {"content": items}}),
        json!({"type": "user", "message": {"content": [result]}}),
        json!({"type": "user", "timestamp": "not a time"}),
        json!({"type": "user"}),
    ]
    .map(|line| line.to_string());
    let text = text_of(&lines, "");
    let mut conn = indexed_db(&[]);
    let mut source = FakeSource::new(&text);
    source.oversized = vec![3];
    let report = write(&mut conn, &mut source);
    let parsed = ParseCounters {
        read: 3,
        dropped_blocks: 1,
        dropped_result_items: 1,
        ..ParseCounters::default()
    };
    assert_eq!(report.parsed, parsed);
    assert_eq!((report.oversized_lines, report.unparsed_times), (1, 1));
    assert_eq!((report.rows.bad_lines, report.lines_read), (1, 4));
}

#[test]
fn bad_lines_are_the_lines_not_parsed_and_the_lines_skipped() {
    let user = r#"{"type":"user"}"#;
    let lines = [user, "oops", "a line too long to read", user].map(str::to_owned);
    let text = text_of(&lines, "");
    let mut conn = indexed_db(&[]);
    let mut source = FakeSource::new(&text);
    source.oversized = vec![2];
    let report = write(&mut conn, &mut source);
    assert_eq!((report.parsed.issues, report.oversized_lines), (1, 1));
    assert_eq!((report.rows.bad_lines, report.rows.issues_kept), (2, 2));
    let kept = "SELECT category, line FROM parse_errors ORDER BY byte_offset";
    assert_eq!(table(&conn, kept), ["'syntax' 2", "'io' 3"]);
}

/// A pass whose transactions commit at `limits`.
fn pass_in(limits: BatchLimits) -> PassWrite {
    PassWrite::new(limits, fixed_clock)
}

/// Writes `source` as [`PATH`] and stops after the commit numbered `stop_after`,
/// counting from 1; returns the report and what the write was told after each commit.
fn write_stopping(
    conn: &mut Connection,
    source: &mut FakeSource,
    pass: &mut PassWrite,
    stop_after: usize,
) -> (FileReport, Vec<Committed>) {
    let file = FileWrite::main(SOURCE_ID, PATH).expect("a main transcript path");
    let mut told = Vec::new();
    let report = index_file(conn, source, &file, pass, &mut |committed| {
        told.push(*committed);
        if told.len() == stop_after {
            Flow::Stop
        } else {
            Flow::Continue
        }
    });
    (report.expect("written"), told)
}

/// The same transcript, in pieces of `per_piece` lines.
fn in_pieces(text: &str, per_piece: usize) -> FakeSource {
    let mut source = FakeSource::new(text);
    source.per_piece = per_piece;
    source
}

#[test]
fn limits_default_to_5000_lines_8_mib_or_250_ms() {
    let mib = 1024 * 1024;
    let limits = BatchLimits {
        lines: 5000,
        bytes: 8 * mib,
        age: Duration::from_millis(250),
    };
    assert_eq!(BatchLimits::DEFAULT, limits);
}

#[test]
fn batch_closes_at_each_limit() {
    let lines = transcript();
    let text = text_of(&lines, "");
    let whole = {
        let mut conn = indexed_db(&[]);
        write(&mut conn, &mut FakeSource::new(&text));
        full_dump(&conn)
    };
    let first_two = widen(lines[0].len() + lines[1].len() + 2);
    let by_lines = BatchLimits {
        lines: 2,
        ..ONE_BATCH
    };
    let by_bytes = BatchLimits {
        bytes: first_two,
        ..ONE_BATCH
    };
    let by_age = BatchLimits {
        age: Duration::ZERO,
        ..ONE_BATCH
    };
    // Limits, lines per piece and the lines before the read position of each commit:
    // after lines 2 and 4, then at the end; after lines 2 and 5, then at the end; after
    // each piece of two lines, then at the end.
    let cases = [
        (by_lines, 1, vec![2, 4, 5]),
        (by_bytes, 1, vec![2, 5, 5]),
        (by_age, 2, vec![2, 4, 5, 5]),
        (ONE_BATCH, 1, vec![5]),
    ];
    for (limits, per_piece, positions) in cases {
        let mut conn = indexed_db(&[]);
        let counted = count_commits(&mut conn, false);
        let mut source = in_pieces(&text, per_piece);
        let (report, told) =
            write_stopping(&mut conn, &mut source, &mut pass_in(limits), usize::MAX);
        let told: Vec<u64> = told.iter().map(|committed| committed.lines).collect();
        assert_eq!(told, positions, "{limits:?}");
        let commits = widen(positions.len());
        assert_eq!(report.commits, commits, "{limits:?}");
        let counted = widen(counted.load(Ordering::SeqCst));
        assert_eq!(counted, commits, "{limits:?}");
        assert_eq!(report.lines_read, 5, "{limits:?}");
        assert_eq!(full_dump(&conn), whole, "{limits:?}");
    }
}

#[test]
fn a_lost_commit_keeps_the_batches_before_it_and_their_read_position() {
    let text = text_of(&transcript(), "");
    let batches = BatchLimits {
        lines: 2,
        ..ONE_BATCH
    };
    let whole = {
        let mut conn = indexed_db(&[]);
        write(&mut conn, &mut FakeSource::new(&text));
        full_dump(&conn)
    };
    // What the caller is told of the two commits before the end: lines 1 and 2, then
    // lines 3 and 4, of which the third is bad.
    let lines = transcript();
    let second = lines[..4].iter().map(|line| widen(line.len()) + 1).sum();
    let first = widen(lines[0].len() + lines[1].len() + 2);
    let told_before = [(first, 2, 0), (second, 4, 1)].map(|(offset, lines, bad_lines)| Committed {
        offset,
        lines,
        bytes_read: offset,
        bad_lines,
        at_end: false,
    });
    let file = FileWrite::main(SOURCE_ID, PATH).expect("a main transcript path");
    // Pieces of two lines: commits after the first and the second piece, then at the
    // end. Each one in turn is refused; the caller is told only of those before it.
    for lost in 1..=3 {
        // The batches before it, as a read that failed after their pieces commits them.
        let mut conn = indexed_db(&[]);
        if lost > 1 {
            write(
                &mut conn,
                &mut FakeSource::new(&text).failing_after(lost - 1),
            );
        }
        let before = full_dump(&conn);
        let mut conn = indexed_db(&[]);
        let mut pass = pass_in(batches);
        let counted = refuse_commits_from(&mut conn, lost);
        let mut told = Vec::new();
        let mut note = |committed: &Committed| {
            told.push(*committed);
            Flow::Continue
        };
        let mut source = FakeSource::new(&text);
        let lost_write = index_file(&mut conn, &mut source, &file, &mut pass, &mut note);
        assert!(matches!(lost_write, Err(WriteError::Database(_))), "{lost}");
        assert_eq!(counted.load(Ordering::SeqCst), lost);
        assert_eq!(told, told_before[..lost - 1], "{lost}");
        assert!(conn.is_autocommit());
        assert_eq!(full_dump(&conn), before, "{lost}");
        // Written on from the stored position, the file ends as a write in one go.
        conn.commit_hook(None::<fn() -> bool>).expect("no hook");
        let mut rest = if lost == 1 {
            FakeSource::new(&text)
        } else {
            FakeSource::resumed(&text, &conn, 1)
        };
        write_at(&mut conn, &mut rest, PATH, &mut pass).expect("rest");
        assert_eq!(full_dump(&conn), whole, "{lost}");
    }
}

#[test]
fn a_refused_batch_forgets_the_model_ids_of_the_pass() {
    let model = |name: &str| {
        json!({"type": "assistant", "message": {"model": name, "content": "x"}}).to_string()
    };
    let other = "projects/q/0b0c2c8e-1d2a-4f00-9a3b-5c6d7e8f9a0c.jsonl";
    let text = text_of(&[model("model-a"), model("model-b"), model("model-a")], "");
    let mut conn = indexed_db(&[]);
    let mut pass = pass_in(BatchLimits {
        lines: 1,
        ..ONE_BATCH
    });
    // The batch of the first line commits; that of the second, which adds a model, is
    // refused.
    refuse_commits_from(&mut conn, 2);
    let refused = write_at(&mut conn, &mut in_pieces(&text, 1), PATH, &mut pass);
    assert!(matches!(refused, Err(WriteError::Database(_))));
    conn.commit_hook(None::<fn() -> bool>).expect("no hook");
    assert_eq!(table(&conn, "SELECT raw_name FROM models"), ["'model-a'"]);
    // Another model takes the id that the refusal took back; then the file is written
    // on, and the model of the first commit is found again.
    let mut another = FakeSource::new(&text_of(&[model("model-c")], ""));
    write_at(&mut conn, &mut another, other, &mut pass).expect("another model");
    let mut rest = FakeSource::resumed(&text, &conn, 1);
    write_at(&mut conn, &mut rest, PATH, &mut pass).expect("rest");
    let models = "SELECT f.rel_path, d.raw_name FROM messages m JOIN files f ON f.id = \
         m.file_id JOIN models d ON d.id = m.model_id ORDER BY m.id";
    assert_eq!(
        table(&conn, models),
        [
            format!("'{PATH}' 'model-a'"),
            format!("'{other}' 'model-c'"),
            format!("'{PATH}' 'model-b'"),
            format!("'{PATH}' 'model-a'"),
        ]
    );
    assert_eq!(count(&conn, "models"), 3);
}

#[test]
fn each_commit_adds_only_the_bad_lines_of_its_batch() {
    let lines = ["bad", "bad", r#"{"type":"user"}"#, "bad"].map(str::to_owned);
    let text = text_of(&lines, "");
    let mut conn = indexed_db(&[]);
    let mut pass = pass_in(BatchLimits {
        lines: 1,
        ..ONE_BATCH
    });
    let report = write_at(&mut conn, &mut in_pieces(&text, 1), PATH, &mut pass);
    let report = report.expect("written");
    let rows = report.rows;
    assert_eq!(
        (report.commits, rows.bad_lines, rows.issues_kept),
        (5, 3, 3)
    );
    let stored = "SELECT bad_lines, indexed_lines, status FROM files";
    assert_eq!(table(&conn, stored), ["3 4 'ok'"]);
    assert_eq!(count(&conn, "parse_errors"), 3);
}

#[test]
fn a_position_past_the_integer_range_keeps_the_commits_before_it() {
    let late = r#"{"type":"user","timestamp":"not a time"}"#;
    let lines = [late, "bad", r#"{"type":"user"}"#, late].map(str::to_owned);
    let text = text_of(&lines, "");
    // The last line ends one past the largest position; the third is too long.
    let last = u64::try_from(i64::MAX).expect("positive");
    let source = || {
        let mut source = FakeSource::new(&text);
        (source.shift, source.oversized) = (last - widen(text.len()) + 1, vec![2]);
        source
    };
    // The first piece, of two lines, committed as a read that failed after it.
    let mut conn = indexed_db(&[]);
    let first = write(&mut conn, &mut source().failing_after(1));
    let committed = full_dump(&conn);
    // In batches of two lines, the second batch goes past the range.
    let mut conn = indexed_db(&[]);
    let mut pass = pass_in(BatchLimits {
        lines: 2,
        ..ONE_BATCH
    });
    let report = write_at(&mut conn, &mut source(), PATH, &mut pass).expect("written");
    let read = (report.commits, report.lines_read, report.oversized_lines);
    assert_eq!(read, (1, 2, 0));
    assert_eq!((report.unparsed_times, report.rows.bad_lines), (1, 1));
    assert_eq!(
        report,
        FileReport {
            end: FileEnd::OutOfRange,
            ..first
        }
    );
    assert_eq!(full_dump(&conn), committed);
    assert!(conn.is_autocommit());
}

#[test]
fn interim_commit_writes_no_size_or_time() {
    let lines = transcript();
    let text = text_of(&lines, "");
    let mut conn = indexed_db(&[]);
    let mut source = FakeSource::new(&text);
    let mut pass = pass_in(BatchLimits {
        lines: 2,
        ..ONE_BATCH
    });
    let (report, told) = write_stopping(&mut conn, &mut source, &mut pass, 1);
    let offset = lines[0].len() + lines[1].len() + 2;
    let hash = xxh3(&text.as_bytes()[..offset]);
    assert_eq!(
        table(&conn, FILE_ROWS_SQL),
        [format!(
            "1 '{PATH}' 'main' 'partial' NULL NULL {KEY} {hash} {offset} 2 {hash} 0 {NOW}"
        )]
    );
    // The times of the session went into the transaction before its commit.
    assert_eq!(
        table(&conn, SESSION_SQL),
        [format!(
            "'{SESSION_ID}' 1767369601000 1767369603000 NULL NULL"
        )]
    );
    assert_eq!(report.end, FileEnd::Stopped);
    assert_eq!((report.commits, report.lines_read), (1, 2));
    assert_eq!(told.len(), 1);
    // Nothing past the commit was read, and no transaction is left open.
    assert_eq!(source.pos, offset);
    assert!(conn.is_autocommit());
}

#[test]
fn small_file_keeps_its_head_hash_in_every_commit() {
    let lines = &transcript()[..4];
    let text = text_of(lines, "");
    assert!(text.len() < HASH_WINDOW);
    let stored = "SELECT indexed_offset, head_hash, anchor_hash, status FROM files";
    // A commit after each line, then one at the end; the write stops after each of the
    // first four in turn.
    for stop_after in 1..=4 {
        let mut conn = indexed_db(&[]);
        let mut pass = pass_in(BatchLimits {
            lines: 1,
            ..ONE_BATCH
        });
        let mut source = in_pieces(&text, 1);
        write_stopping(&mut conn, &mut source, &mut pass, stop_after);
        let offset: usize = lines[..stop_after].iter().map(|line| line.len() + 1).sum();
        let hash = xxh3(&text.as_bytes()[..offset]);
        assert_eq!(
            table(&conn, stored),
            [format!("{offset} {hash} {hash} 'partial'")],
            "{stop_after}"
        );
    }
}

#[test]
fn stopped_transcript_resumes_to_the_same_rows() {
    let text = text_of(&transcript(), "");
    let whole = {
        let mut conn = indexed_db(&[]);
        write(&mut conn, &mut FakeSource::new(&text));
        full_dump(&conn)
    };
    let batches = BatchLimits {
        lines: 1,
        ..ONE_BATCH
    };
    // A commit after each of the five lines, then one at the end. The write stops after
    // each commit before the end in turn; a second write goes on from where it stopped.
    for stop_after in 1..=5 {
        let mut conn = indexed_db(&[]);
        let mut pass = pass_in(batches);
        let mut source = in_pieces(&text, 1);
        let (first, _) = write_stopping(&mut conn, &mut source, &mut pass, stop_after);
        assert_eq!(first.end, FileEnd::Stopped, "{stop_after}");
        assert_eq!(first.commits, widen(stop_after));
        let mut rest = FakeSource::resumed(&text, &conn, 1);
        rest.per_piece = 1;
        let (second, _) = write_stopping(&mut conn, &mut rest, &mut pass, usize::MAX);
        assert_eq!(second.end, FileEnd::ReadToEnd, "{stop_after}");
        assert_eq!(first.lines_read + second.lines_read, 5);
        assert_eq!(first.rows.messages + second.rows.messages, 4);
        assert_eq!(full_dump(&conn), whole, "{stop_after}");
    }
}

#[test]
fn a_stopped_transcript_read_on_gives_earlier_parse_errors_no_version() {
    // A line that names a version, a user line, then two bad lines around a user line.
    let lines = [
        r#"{"type":"user","version":"2.1.0"}"#,
        r#"{"type":"user","uuid":"u-2"}"#,
        "oops",
        r#"{"type":"user","uuid":"u-4"}"#,
        "oops again",
    ]
    .map(str::to_owned);
    let text = text_of(&lines, "");
    let (bad, worse) = (lines[..2].concat().len() + 2, lines[..4].concat().len() + 4);
    let mut conn = indexed_db(&[]);
    write(&mut conn, &mut FakeSource::new(&text));
    let in_one_go = dump_but_versions(&conn);
    let named = "'2.1.0'";
    // Where the write stops, after each of the five lines, and the version that each
    // bad line gets. A bad line read before the stop gets the version named before it;
    // one read after the stop gets none, as the read that goes on names no version.
    let cases = [
        (1, "NULL", "NULL"),
        (2, "NULL", "NULL"),
        (3, named, "NULL"),
        (4, named, "NULL"),
        (5, named, named),
    ];
    for (stop_after, first, second) in cases {
        let mut conn = indexed_db(&[]);
        let mut pass = pass_in(BatchLimits {
            lines: 1,
            ..ONE_BATCH
        });
        write_stopping(&mut conn, &mut in_pieces(&text, 1), &mut pass, stop_after);
        let mut rest = FakeSource::resumed(&text, &conn, 1);
        write_stopping(&mut conn, &mut rest, &mut pass, usize::MAX);
        assert_eq!(dump_but_versions(&conn), in_one_go, "{stop_after}");
        assert_eq!(
            table(&conn, VERSIONS_SQL),
            [format!("{bad} {first}"), format!("{worse} {second}")],
            "{stop_after}"
        );
    }
}

#[test]
fn commits_are_reported_in_order() {
    let lines = transcript();
    let text = text_of(&lines, "");
    let ends: Vec<u64> = lines
        .iter()
        .scan(0, |end, line| {
            *end += widen(line.len()) + 1;
            Some(*end)
        })
        .collect();
    let mut conn = indexed_db(&[]);
    let counted = count_commits(&mut conn, false);
    let file = FileWrite::main(SOURCE_ID, PATH).expect("a main transcript path");
    let mut pass = pass_in(BatchLimits {
        lines: 2,
        ..ONE_BATCH
    });
    // Each notice comes with the number of commits made by then; the first write stops
    // after its first commit, a second one goes on to the end.
    let mut told = Vec::new();
    let mut note = |committed: &Committed| {
        told.push((counted.load(Ordering::SeqCst), *committed));
        if told.len() == 1 {
            Flow::Stop
        } else {
            Flow::Continue
        }
    };
    let first = index_file(
        &mut conn,
        &mut in_pieces(&text, 1),
        &file,
        &mut pass,
        &mut note,
    );
    let mut rest = FakeSource::resumed(&text, &conn, 1);
    rest.per_piece = 1;
    let second = index_file(&mut conn, &mut rest, &file, &mut pass, &mut note);
    let commits = (
        first.map(|report| report.commits),
        second.map(|r| r.commits),
    );
    assert_eq!(commits, (Ok(1), Ok(2)));
    let commit = |lines: usize, from: u64, bad_lines: u64, at_end: bool| Committed {
        offset: ends[lines - 1],
        lines: widen(lines),
        bytes_read: ends[lines - 1] - from,
        bad_lines,
        at_end,
    };
    assert_eq!(
        told,
        [
            (1, commit(2, 0, 0, false)),
            (2, commit(4, ends[1], 1, false)),
            (3, commit(5, ends[1], 1, true)),
        ]
    );
}

#[test]
fn a_stop_after_the_last_commit_changes_nothing() {
    let text = text_of(&transcript(), "");
    let mut conn = indexed_db(&[]);
    let mut source = FakeSource::new(&text);
    let (report, told) = write_stopping(&mut conn, &mut source, &mut pass(), 1);
    assert_eq!((report.end, report.commits), (FileEnd::ReadToEnd, 1));
    assert!(told[0].at_end);
    let mut conn = indexed_db(&[]);
    let mut failing = FakeSource::new(&text).failing_after(1);
    let (report, told) = write_stopping(&mut conn, &mut failing, &mut pass(), 1);
    let failed = ReadError::Io(io::ErrorKind::TimedOut);
    assert_eq!(report.end, FileEnd::ReadFailed(failed));
    assert!(!told[0].at_end);
}

#[test]
fn session_ids_come_from_main_transcript_paths() {
    let upper = SESSION_ID.to_uppercase();
    assert_eq!(session_uuid_of(PATH), Some(SESSION_ID));
    let found = format!("projects/p/{upper}.jsonl");
    assert_eq!(session_uuid_of(&found), Some(upper.as_str()));
    for path in [
        format!("projects/{SESSION_ID}.jsonl"),
        format!("projects/p/q/{SESSION_ID}.jsonl"),
        format!("other/p/{SESSION_ID}.jsonl"),
        format!("projects/p/{SESSION_ID}.json"),
        format!("projects//{SESSION_ID}.jsonl"),
        "projects/p/.jsonl".to_owned(),
        String::new(),
    ] {
        assert_eq!(session_uuid_of(&path), None, "{path}");
        assert!(FileWrite::main(SOURCE_ID, &path).is_none(), "{path}");
    }
}

#[test]
fn now_is_later_than_when_this_test_was_written() {
    assert!(unix_now_ms() > WRITTEN_BEFORE);
}

/// A main transcript other than [`PATH`].
const OTHER_PATH: &str = "projects/q/0b0c2c8e-1d2a-4f00-9a3b-5c6d7e8f9a0c.jsonl";
/// A time a minute after [`NOW`], for a later pass.
const LATER: i64 = NOW + 60_000;

fn later_clock() -> i64 {
    LATER
}

#[test]
fn a_progress_update_writes_only_its_row_with_the_new_file_state_and_time() {
    let text = text_of(&transcript(), "");
    let mut conn = indexed_db(&[]);
    write(&mut conn, &mut FakeSource::new(&text));
    let mut other = FakeSource::new(&text);
    write_at(&mut conn, &mut other, OTHER_PATH, &mut pass()).expect("other file");
    let other_row = table(&conn, FILE_ROWS_SQL)[1].clone();
    // A later pass finds the first file grown and under another key, and fails to
    // read it on before its first piece: the point read to stays, while the status,
    // key, size, modification time and time of the row are written anew.
    let grown = format!("{text}{}\n", transcript()[0]);
    let mut again = FakeSource::resumed(&grown, &conn, 1).failing_after(0);
    again.state.key = FileKey::made_up(DEVICE, INODE + 1, None);
    let mut later = PassWrite::new(ONE_BATCH, later_clock);
    write_at(&mut conn, &mut again, PATH, &mut later).expect("written");
    let read = text.as_bytes();
    let offset = read.len();
    let head = xxh3(&read[..HASH_WINDOW]);
    let anchor = xxh3(&read[offset - HASH_WINDOW..]);
    let first_row = format!(
        "1 '{PATH}' 'main' 'partial' NULL NULL '7:43' {head} {offset} 5 {anchor} 1 {LATER}"
    );
    assert_eq!(table(&conn, FILE_ROWS_SQL), [first_row, other_row]);
}

/// The parser version of a row indexed before versions were stored.
const NO_VERSION: u32 = 0;
/// A parser version other than the one that runs and than [`NO_VERSION`].
const OTHER_VERSION: u32 = PARSER_VERSION + 1;
const PARSER_VERSIONS_SQL: &str = "SELECT parser_version FROM files ORDER BY id";

/// Stores `version` for every file row, as if another version had opened them.
fn set_parser_version(conn: &Connection, version: u32) {
    conn.execute("UPDATE files SET parser_version = ?1", [version])
        .expect("version");
}

#[test]
fn a_new_file_row_gets_the_version_of_the_running_parser() {
    assert_ne!(PARSER_VERSION, NO_VERSION);
    let text = text_of(&transcript(), "");
    // Already in the first of several commits.
    let mut conn = indexed_db(&[]);
    let mut each_piece = pass_in(BatchLimits {
        lines: 1,
        ..ONE_BATCH
    });
    let (report, _) = write_stopping(&mut conn, &mut FakeSource::new(&text), &mut each_piece, 1);
    assert_eq!((report.end, report.commits), (FileEnd::Stopped, 1));
    let running = [PARSER_VERSION.to_string()];
    assert_eq!(table(&conn, PARSER_VERSIONS_SQL), running);
    // And once the rest is read, in the same pass or in one go.
    let mut rest = FakeSource::resumed(&text, &conn, 1);
    write_at(&mut conn, &mut rest, PATH, &mut each_piece).expect("rest");
    assert_eq!(table(&conn, PARSER_VERSIONS_SQL), running);
    let mut conn = indexed_db(&[]);
    write(&mut conn, &mut FakeSource::new(&text));
    assert_eq!(table(&conn, PARSER_VERSIONS_SQL), running);
}

#[test]
fn reading_on_keeps_the_version_that_read_the_first_bytes() {
    let lines = transcript();
    let text = text_of(&lines, "");
    for version in [NO_VERSION, PARSER_VERSION, OTHER_VERSION] {
        let mut conn = indexed_db(&[]);
        write(&mut conn, &mut FakeSource::new(&text_of(&lines[..2], "")));
        set_parser_version(&conn, version);
        let mut rest = FakeSource::resumed(&text, &conn, 1);
        let report = write(&mut conn, &mut rest);
        assert_eq!((report.file_id, report.lines_read), (Some(1), 3));
        let kept = [version.to_string()];
        assert_eq!(table(&conn, PARSER_VERSIONS_SQL), kept);
        // Read again from its start, it keeps its stored rows, and so their version.
        let messages = count(&conn, "messages");
        write(&mut conn, &mut FakeSource::new(&text));
        assert_eq!(count(&conn, "messages"), messages);
        assert_eq!(table(&conn, PARSER_VERSIONS_SQL), kept);
    }
}

#[test]
fn a_very_short_first_line_already_fixes_the_version() {
    let rest = text_of(&transcript(), "");
    // Bytes of the first line without its line feed: a line that is not JSON, an
    // object without a type and a user line filled up with spaces.
    for (line, width) in [("x", 1), ("{}", 2), (r#"{"type":"user"}"#, 63)] {
        let first = format!("{line:<width$}\n");
        for version in [NO_VERSION, OTHER_VERSION] {
            let mut conn = indexed_db(&[]);
            write(&mut conn, &mut FakeSource::new(&first));
            let offset = "SELECT indexed_offset FROM files";
            assert_eq!(table(&conn, offset), [(width + 1).to_string()]);
            set_parser_version(&conn, version);
            let grown = format!("{first}{rest}");
            let mut more = FakeSource::resumed(&grown, &conn, 1);
            let report = write(&mut conn, &mut more);
            assert_eq!((report.file_id, report.lines_read), (Some(1), 5));
            assert_eq!(
                table(&conn, PARSER_VERSIONS_SQL),
                [version.to_string()],
                "{width}"
            );
        }
    }
}

#[test]
fn the_generation_of_a_file_row_stays_0() {
    let lines = transcript();
    let text = text_of(&lines, "");
    let generations = "SELECT generation FROM files";
    // The first write reads nothing, or the first two lines; the second one the rest.
    for before in [String::new(), text_of(&lines[..2], "")] {
        let mut conn = indexed_db(&[]);
        write(&mut conn, &mut FakeSource::new(&before));
        assert_eq!(table(&conn, generations), ["0"]);
        let mut rest = FakeSource::resumed(&text, &conn, 1);
        assert_eq!(write(&mut conn, &mut rest).file_id, Some(1));
        assert_eq!(table(&conn, generations), ["0"]);
    }
}

#[test]
fn a_row_of_which_nothing_was_read_takes_the_version_that_starts_to_read_it() {
    let text = text_of(&transcript(), "");
    // The row was opened while the transcript was empty or its first line unfinished,
    // before versions were stored or by another version: neither read any of its bytes.
    let (empty, unfinished) = ("", &text[..9]);
    for (before, version) in [
        (empty, NO_VERSION),
        (empty, OTHER_VERSION),
        (unfinished, NO_VERSION),
        (unfinished, OTHER_VERSION),
    ] {
        let mut conn = indexed_db(&[]);
        write(&mut conn, &mut FakeSource::new(before));
        assert_eq!(table(&conn, "SELECT indexed_offset FROM files"), ["0"]);
        set_parser_version(&conn, version);
        // A write that is taken back leaves the version too.
        count_commits(&mut conn, true);
        let refused = write_at(&mut conn, &mut FakeSource::new(&text), PATH, &mut pass());
        assert!(matches!(refused, Err(WriteError::Database(_))));
        assert_eq!(table(&conn, PARSER_VERSIONS_SQL), [version.to_string()]);
        conn.commit_hook(None::<fn() -> bool>).expect("no hook");
        let report = write(&mut conn, &mut FakeSource::new(&text));
        assert_eq!((report.file_id, report.lines_read), (Some(1), 5));
        assert_eq!(
            table(&conn, PARSER_VERSIONS_SQL),
            [PARSER_VERSION.to_string()]
        );
    }
}

#[test]
fn a_new_row_for_a_superseded_transcript_gets_the_running_version_and_the_old_one_keeps_its_own() {
    let text = text_of(&transcript(), "");
    let mut conn = indexed_db(&[]);
    write(&mut conn, &mut FakeSource::new(&text));
    set_parser_version(&conn, NO_VERSION);
    conn.execute("UPDATE files SET status = 'superseded'", [])
        .expect("superseded");
    let report = write(&mut conn, &mut FakeSource::new(&text));
    assert_eq!(report.file_id, Some(2));
    assert_eq!(
        table(&conn, PARSER_VERSIONS_SQL),
        [NO_VERSION.to_string(), PARSER_VERSION.to_string()]
    );
}

/// A write into an index database on disk, whose write lock another connection can
/// try to take.
#[cfg(unix)]
mod on_disk {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use rusqlite::{Connection, ErrorCode, TransactionBehavior};

    use super::{FakeSource, ONE_BATCH, PATH, SOURCE_ID, in_pieces, pass_in, text_of, transcript};
    use crate::index::db::IndexDb;
    use crate::index::fsmode::DATABASE_FILE;
    use crate::index::scan::{FileState, Piece, ReadError, ResumePoint};
    use crate::index::write::batch::{BatchLimits, FileWrite, Flow, PieceSource, index_file};

    const ADD_SOURCE_SQL: &str =
        "INSERT INTO sources (root_path, origin, added_at) VALUES ('/root', 'default', 0)";
    /// Limits that every line reaches: a transaction commits after each line.
    const EACH_LINE: BatchLimits = BatchLimits {
        lines: 1,
        ..ONE_BATCH
    };
    /// The first statement of a batch whose file row is known: a read.
    const FIRST_STATEMENT_SQL: &str = "SELECT count(*) FROM parse_errors WHERE file_id = 1";

    /// Whether `other` takes the write lock of its database at once, as another writer
    /// would; it gives the lock back at once.
    fn write_lock_is_free(other: &Connection) -> bool {
        match other.execute_batch("BEGIN IMMEDIATE") {
            Ok(()) => {
                other.execute_batch("ROLLBACK").expect("given back");
                true
            }
            Err(error) => {
                assert_eq!(error.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
                false
            }
        }
    }

    /// A made-up source that, before each piece, notes whether another connection could
    /// take the write lock, and how many rows the writer had changed by then in its open
    /// transaction.
    struct Contended {
        inner: FakeSource,
        other: Connection,
        changed: Arc<AtomicUsize>,
        tries: Vec<(bool, usize)>,
    }

    impl PieceSource for Contended {
        fn next_piece(&mut self) -> Result<Option<Piece<'_>>, ReadError> {
            let free = write_lock_is_free(&self.other);
            self.tries.push((free, self.changed.load(Ordering::SeqCst)));
            self.inner.next_piece()
        }

        fn resume_point(&self) -> ResumePoint {
            self.inner.resume_point()
        }

        fn file_state(&self) -> FileState {
            self.inner.file_state()
        }
    }

    #[test]
    fn each_batch_takes_the_write_lock_when_it_begins() {
        let data = tempfile::tempdir().expect("data directory");
        let mut db = IndexDb::open(data.path()).expect("the index");
        let other = Connection::open(db.data_dir().join(DATABASE_FILE)).expect("another one");
        other.busy_timeout(Duration::ZERO).expect("no waiting");
        let mut writer = db.take_writer().expect("the writer");
        let conn = writer.connection();
        conn.execute(ADD_SOURCE_SQL, []).expect("source");
        // The other connection tells the two beginnings apart: a transaction that has
        // only read leaves the write lock free, an immediate one holds it from the start.
        let read_only = conn
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .expect("deferred");
        let stored: i64 = read_only
            .query_row(FIRST_STATEMENT_SQL, [], |row| row.get(0))
            .expect("read");
        assert_eq!(stored, 0);
        assert!(write_lock_is_free(&other));
        drop(read_only);
        let immediate = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .expect("immediate");
        assert!(!write_lock_is_free(&other));
        drop(immediate);
        // Rows changed in the open transaction: counted by each change, cleared by each
        // commit.
        let changed = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&changed);
        conn.update_hook(Some(move |_, _: &str, _: &str, _| {
            counted.fetch_add(1, Ordering::SeqCst);
        }))
        .expect("update hook");
        let cleared = Arc::clone(&changed);
        conn.commit_hook(Some(move || {
            cleared.store(0, Ordering::SeqCst);
            false
        }))
        .expect("commit hook");
        // Three lines, each in a batch of its own, and the end of the file in a fourth.
        let mut source = Contended {
            inner: in_pieces(&text_of(&transcript()[..3], ""), 1),
            other,
            changed,
            tries: Vec::new(),
        };
        let file = FileWrite::main(SOURCE_ID, PATH).expect("a main transcript path");
        let mut pass = pass_in(EACH_LINE);
        let report = index_file(conn, &mut source, &file, &mut pass, &mut |_| Flow::Continue);
        assert_eq!(report.map(|report| report.commits), Ok(4));
        // No try took the lock. By its first piece, the first batch had written the
        // file row and each later batch had changed no row yet, so no write that
        // changed a row took the lock a later batch held. Not seen: a deferred batch
        // whose first statement writes without changing a row. The zeros also need
        // the file row to be written in the first batch only: a later batch writing
        // it again fails here even with the lock taken when it began.
        let tries = [(false, 1), (false, 0), (false, 0), (false, 0)];
        assert_eq!(source.tries, tries);
    }
}
