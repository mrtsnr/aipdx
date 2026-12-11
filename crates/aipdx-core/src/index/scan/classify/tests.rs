//! Tests of the classification of discovered transcripts: the decision for one file
//! and the lookup of the live rows on a database in memory, on every platform.

use rusqlite::{Connection, params};

use super::{Decision, FileRow, FileStatus, LIVE_ROWS_SQL, decide, live_rows};
use crate::index::migrate::migrate;
use crate::index::scan::{Observed, ResumePoint, RewriteReason};
use crate::safefs::FileKey;

/// Identity of the made-up file, and the text the index keeps of it.
const DEVICE: u64 = 7;
const INODE: u64 = 42;
const KEY_TEXT: &str = "7:42";
const OTHER_KEY_TEXT: &str = "7:43";
/// Size and modification time the listing saw.
const LEN: u64 = 300;
const TIME: i64 = 1_700_000_000_123_456_789;
/// A resume point inside the file.
const OFFSET: u64 = 200;
const LINES: u64 = 5;
const ANCHOR: i64 = -11;
const HEAD: i64 = 13;
const ROW_ID: i64 = 9;
const REL_PATH: &str = "projects/-home-user-app/0a1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl";
/// Number of the source of the rows, and of another source.
const SOURCE: i64 = 1;
const OTHER_SOURCE: i64 = 2;

fn observed() -> Observed {
    Observed {
        len: LEN,
        modified_ns: Some(TIME),
        key: FileKey::made_up(DEVICE, INODE, None),
    }
}

fn signed(value: u64) -> i64 {
    i64::try_from(value).expect("small value")
}

/// The row of a file read part of the way: no size or time yet.
fn part_read() -> FileRow {
    FileRow {
        id: ROW_ID,
        rel_path: REL_PATH.to_owned(),
        size: None,
        mtime_ns: None,
        file_key: Some(KEY_TEXT.to_owned()),
        head_hash: Some(HEAD),
        indexed_offset: signed(OFFSET),
        indexed_lines: signed(LINES),
        anchor_hash: Some(ANCHOR),
        status: FileStatus::Partial,
    }
}

/// The row of the observed file read to its end.
fn read_whole() -> FileRow {
    FileRow {
        size: Some(signed(LEN)),
        mtime_ns: Some(TIME),
        indexed_offset: signed(LEN),
        status: FileStatus::Ok,
        ..part_read()
    }
}

/// The row of a file nothing of which was read.
fn not_read() -> FileRow {
    FileRow {
        file_key: None,
        head_hash: None,
        indexed_offset: 0,
        indexed_lines: 0,
        anchor_hash: None,
        status: FileStatus::Pending,
        ..part_read()
    }
}

/// Reading on from the resume point of a row.
fn resume(row: &FileRow, revive: bool) -> Decision {
    Decision::Resume {
        from: ResumePoint {
            offset: u64::try_from(row.indexed_offset).expect("not negative"),
            lines: u64::try_from(row.indexed_lines).expect("not negative"),
            anchor_hash: row.anchor_hash,
            head_hash: row.head_hash,
        },
        revive,
    }
}

#[test]
fn no_row_is_new() {
    assert_eq!(decide(&observed(), None), Decision::New);
}

#[test]
fn same_key_size_time_ok_and_complete_is_unchanged() {
    assert_eq!(
        decide(&observed(), Some(&read_whole())),
        Decision::Unchanged
    );
}

#[test]
fn ok_row_with_unread_tail_is_resumed() {
    // An unfinished last line: read to its end, but the offset stops before it.
    let row = FileRow {
        indexed_offset: signed(OFFSET),
        ..read_whole()
    };
    assert_eq!(decide(&observed(), Some(&row)), resume(&row, false));
}

#[test]
fn partial_row_without_size_is_resumed() {
    let row = part_read();
    assert_eq!(
        decide(&observed(), Some(&row)),
        Decision::Resume {
            from: ResumePoint {
                offset: OFFSET,
                lines: LINES,
                anchor_hash: Some(ANCHOR),
                head_hash: Some(HEAD),
            },
            revive: false,
        }
    );
}

#[test]
fn row_read_whole_but_not_marked_so_is_resumed() {
    for status in [FileStatus::Pending, FileStatus::Partial] {
        let row = FileRow {
            status,
            ..read_whole()
        };
        assert_eq!(decide(&observed(), Some(&row)), resume(&row, false));
    }
}

#[test]
fn row_with_another_stored_size_is_resumed() {
    let row = FileRow {
        size: Some(signed(LEN) + 1),
        ..read_whole()
    };
    assert_eq!(decide(&observed(), Some(&row)), resume(&row, false));
}

#[test]
fn pending_row_at_zero_starts_over() {
    assert_eq!(
        decide(&observed(), Some(&not_read())),
        Decision::Beginning { revive: false }
    );
    // Nothing read of an empty file: read it, so that its end gets written.
    let empty = Observed {
        len: 0,
        ..observed()
    };
    assert_eq!(
        decide(&empty, Some(&not_read())),
        Decision::Beginning { revive: false }
    );
}

#[test]
fn changed_key_is_a_rewrite() {
    let key_changed = Decision::Rewritten(RewriteReason::KeyChanged);
    for row in [part_read(), read_whole(), not_read()] {
        let row = FileRow {
            file_key: Some(OTHER_KEY_TEXT.to_owned()),
            ..row
        };
        assert_eq!(decide(&observed(), Some(&row)), key_changed);
    }
    // Checked before the length: a shorter file under another key is another file.
    let shorter = Observed {
        len: OFFSET - 1,
        ..observed()
    };
    let row = FileRow {
        file_key: Some(OTHER_KEY_TEXT.to_owned()),
        ..part_read()
    };
    assert_eq!(decide(&shorter, Some(&row)), key_changed);
}

#[test]
fn row_without_key_skips_the_key_check() {
    let row = FileRow {
        file_key: None,
        ..part_read()
    };
    assert_eq!(decide(&observed(), Some(&row)), resume(&row, false));
}

#[test]
fn shorter_file_than_the_offset_is_a_rewrite() {
    let row = part_read();
    let shorter = Observed {
        len: OFFSET - 1,
        ..observed()
    };
    assert_eq!(
        decide(&shorter, Some(&row)),
        Decision::Rewritten(RewriteReason::Shrunk)
    );
    // As long as the offset: nothing new to read, but the hashes are checked.
    let as_long = Observed {
        len: OFFSET,
        ..observed()
    };
    assert_eq!(decide(&as_long, Some(&row)), resume(&row, false));
}

#[test]
fn gone_row_found_again_is_revived() {
    let gone = |row: FileRow| FileRow {
        status: FileStatus::Gone,
        ..row
    };
    let row = gone(part_read());
    assert_eq!(decide(&observed(), Some(&row)), resume(&row, true));
    // Even with the size and time stored when it was read whole: not unchanged.
    let row = gone(read_whole());
    assert_eq!(decide(&observed(), Some(&row)), resume(&row, true));
    assert_eq!(
        decide(&observed(), Some(&gone(not_read()))),
        Decision::Beginning { revive: true }
    );
}

#[test]
fn same_size_new_time_is_resumed_for_checking() {
    for time in [TIME - 1, TIME + 1] {
        let row = FileRow {
            mtime_ns: Some(time),
            ..read_whole()
        };
        assert_eq!(decide(&observed(), Some(&row)), resume(&row, false));
    }
}

#[test]
fn unknown_time_is_resumed_for_checking() {
    let timeless = Observed {
        modified_ns: None,
        ..observed()
    };
    // Unknown on both sides is no proof that the file did not change.
    let row = FileRow {
        mtime_ns: None,
        ..read_whole()
    };
    assert_eq!(decide(&timeless, Some(&row)), resume(&row, false));
    assert_eq!(decide(&timeless, Some(&read_whole())), resume(&row, false));
}

#[test]
fn row_without_anchor_past_zero_is_a_rewrite() {
    let row = FileRow {
        anchor_hash: None,
        ..part_read()
    };
    assert_eq!(
        decide(&observed(), Some(&row)),
        Decision::Rewritten(RewriteReason::MissingAnchor)
    );
    // Without a head hash, the anchor alone is checked.
    let row = FileRow {
        head_hash: None,
        ..part_read()
    };
    assert_eq!(decide(&observed(), Some(&row)), resume(&row, false));
}

#[test]
fn negative_offset_is_invalid_state() {
    let invalid = Decision::Rewritten(RewriteReason::InvalidState);
    let negative_offset = FileRow {
        indexed_offset: -1,
        ..part_read()
    };
    let negative_lines = FileRow {
        indexed_lines: -1,
        ..part_read()
    };
    // Checked before the key.
    let negative_with_another_key = FileRow {
        file_key: Some(OTHER_KEY_TEXT.to_owned()),
        ..negative_offset.clone()
    };
    for row in [negative_offset, negative_lines, negative_with_another_key] {
        assert_eq!(decide(&observed(), Some(&row)), invalid);
    }
}

/// A database in memory with the current schema and two sources.
fn database() -> Connection {
    let mut conn = Connection::open_in_memory().expect("in-memory database");
    migrate(&mut conn).expect("migrated");
    for (source, root) in [(SOURCE, "/home/user/.claude"), (OTHER_SOURCE, "/other")] {
        conn.execute(
            "INSERT INTO sources (id, root_path, origin, added_at) VALUES (?1, ?2, 'default', 0)",
            params![source, root],
        )
        .expect("source row");
    }
    conn
}

/// Adds a row with every column of `row` and returns its id.
fn insert(conn: &Connection, source: i64, kind: &str, status: &str, row: &FileRow) -> i64 {
    conn.execute(
        "INSERT INTO files (source_id, rel_path, kind, size, mtime_ns, file_key, head_hash, \
         indexed_offset, indexed_lines, anchor_hash, status) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            source,
            row.rel_path,
            kind,
            row.size,
            row.mtime_ns,
            row.file_key,
            row.head_hash,
            row.indexed_offset,
            row.indexed_lines,
            row.anchor_hash,
            status,
        ],
    )
    .expect("file row");
    conn.last_insert_rowid()
}

/// Adds a row of a file nothing of which was read and returns its id.
fn insert_path(conn: &Connection, source: i64, kind: &str, status: &str, rel_path: &str) -> i64 {
    let row = FileRow {
        rel_path: rel_path.to_owned(),
        ..not_read()
    };
    insert(conn, source, kind, status, &row)
}

/// The paths and ids of the loaded rows, sorted.
fn loaded(conn: &Connection, source: i64) -> Vec<(String, i64)> {
    let mut rows: Vec<(String, i64)> = live_rows(conn, source)
        .expect("rows")
        .into_iter()
        .map(|(rel_path, row)| {
            assert_eq!(rel_path, row.rel_path);
            (rel_path, row.id)
        })
        .collect();
    rows.sort_unstable();
    rows
}

#[test]
fn loads_live_main_rows_of_one_source_only() {
    let conn = database();
    let whole = read_whole();
    let whole_id = insert(&conn, SOURCE, "main", "ok", &whole);
    let part = FileRow {
        rel_path: "projects/p/part.jsonl".to_owned(),
        ..part_read()
    };
    let part_id = insert(&conn, SOURCE, "main", "partial", &part);
    let pending = insert_path(&conn, SOURCE, "main", "pending", "projects/p/pending.jsonl");
    let gone = insert_path(&conn, SOURCE, "main", "gone", "projects/p/gone.jsonl");
    // Left out: an older generation, a subagent transcript, a backup copy and the rows
    // of another source.
    insert_path(&conn, SOURCE, "main", "superseded", "projects/p/old.jsonl");
    insert_path(&conn, SOURCE, "agent", "ok", "projects/p/agent.jsonl");
    insert_path(&conn, SOURCE, "backup_copy", "ok", "projects/p/copy.jsonl");
    insert_path(&conn, OTHER_SOURCE, "main", "ok", "projects/p/other.jsonl");

    let mut expected = vec![
        (REL_PATH.to_owned(), whole_id),
        ("projects/p/part.jsonl".to_owned(), part_id),
        ("projects/p/pending.jsonl".to_owned(), pending),
        ("projects/p/gone.jsonl".to_owned(), gone),
    ];
    expected.sort_unstable();
    assert_eq!(loaded(&conn, SOURCE), expected);

    let rows = live_rows(&conn, SOURCE).expect("rows");
    assert_eq!(
        rows[REL_PATH],
        FileRow {
            id: whole_id,
            ..whole
        }
    );
    assert_eq!(
        rows["projects/p/part.jsonl"],
        FileRow {
            id: part_id,
            ..part
        }
    );
    let statuses = |rel_path: &str| rows[rel_path].status;
    assert_eq!(statuses("projects/p/pending.jsonl"), FileStatus::Pending);
    assert_eq!(statuses("projects/p/gone.jsonl"), FileStatus::Gone);
}

#[test]
fn live_row_of_a_rewritten_path_is_the_newest_generation() {
    let conn = database();
    insert_path(&conn, SOURCE, "main", "superseded", REL_PATH);
    let live = insert_path(&conn, SOURCE, "main", "pending", REL_PATH);
    assert_eq!(loaded(&conn, SOURCE), [(REL_PATH.to_owned(), live)]);
}

#[test]
fn live_rows_query_uses_an_index() {
    let conn = database();
    let mut statement = conn
        .prepare(&format!("EXPLAIN QUERY PLAN {LIVE_ROWS_SQL}"))
        .expect("query plan");
    let details: Vec<String> = statement
        .query_map([SOURCE], |row| row.get(3))
        .expect("plan rows")
        .collect::<Result<_, _>>()
        .expect("plan details");
    assert!(!details.is_empty());
    assert!(
        details.iter().all(|detail| !detail.contains("SCAN files")),
        "{details:?}"
    );
    assert!(
        details.iter().any(|detail| detail.contains("USING INDEX")),
        "{details:?}"
    );
}

#[test]
fn status_outside_the_live_ones_is_refused() {
    let conn = database();
    let status = conn.query_row("SELECT 'superseded'", [], |row| row.get::<_, FileStatus>(0));
    assert!(status.is_err());
    for (text, expected) in [
        ("ok", FileStatus::Ok),
        ("pending", FileStatus::Pending),
        ("partial", FileStatus::Partial),
        ("gone", FileStatus::Gone),
    ] {
        let status: FileStatus = conn
            .query_row("SELECT ?1", [text], |row| row.get(0))
            .expect("status");
        assert_eq!(status, expected);
    }
}
