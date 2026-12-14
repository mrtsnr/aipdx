//! Tests of the classification of discovered transcripts: the decision for one file,
//! the lookup of the live rows and the plan of a pass on a database in memory, on
//! every platform; the whole pass on synthetic files in temporary directories.

use std::path::PathBuf;

use rusqlite::{Connection, params};

use super::{Decision, FileRow, FileStatus, LIVE_ROWS_SQL, decide, live_rows};
use crate::index::migrate::migrate;
use crate::index::scan::{
    DiscoveredFile, Discovery, DiscoveryCounts, FileJob, ListingState, Observed, ResumePoint,
    RewriteReason, ScanCounts, ScanError, ScanPlan, SourceDiscovery, Start, classify,
};
use crate::safefs::{FileKey, SafeFs, SafeFsError};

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
/// Sources the database holds, numbered from 1.
const SOURCES: i64 = 6;
/// Names of project directories: one listed whole, one seen but not listed whole, and
/// one no longer seen.
const LISTED: &str = "listed";
const UNLISTED: &str = "unlisted";
const VANISHED: &str = "vanished";
const SESSION: &str = "0a1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl";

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
fn shorter_file_without_anchor_is_shrunk() {
    // The length is checked before the anchor.
    let row = FileRow {
        anchor_hash: None,
        ..part_read()
    };
    let shorter = Observed {
        len: OFFSET - 1,
        ..observed()
    };
    assert_eq!(
        decide(&shorter, Some(&row)),
        Decision::Rewritten(RewriteReason::Shrunk)
    );
}

#[test]
fn offset_of_one_byte_is_resumed() {
    // A first line of a lone line feed: reading from the start would store it twice.
    let row = FileRow {
        indexed_offset: 1,
        indexed_lines: 1,
        ..part_read()
    };
    assert_eq!(decide(&observed(), Some(&row)), resume(&row, false));
}

#[test]
fn offset_past_the_stored_size_is_shrunk_not_unchanged() {
    let row = FileRow {
        indexed_offset: signed(LEN) + 1,
        ..read_whole()
    };
    assert_eq!(
        decide(&observed(), Some(&row)),
        Decision::Rewritten(RewriteReason::Shrunk)
    );
}

#[test]
fn negative_or_unknown_stored_size_is_resumed() {
    for size in [Some(-signed(LEN)), None] {
        let row = FileRow {
            size,
            ..read_whole()
        };
        assert_eq!(
            decide(&observed(), Some(&row)),
            resume(&row, false),
            "{size:?}"
        );
    }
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

/// A database in memory with the current schema and [`SOURCES`] sources.
fn database() -> Connection {
    let mut conn = Connection::open_in_memory().expect("in-memory database");
    migrate(&mut conn).expect("migrated");
    for source in 1..=SOURCES {
        conn.execute(
            "INSERT INTO sources (id, root_path, origin, added_at) VALUES (?1, ?2, 'default', 0)",
            params![source, format!("/root-{source}")],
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

fn path_in(slug: &str, name: &str) -> String {
    format!("projects/{slug}/{name}")
}

/// A transcript found at a path below a root, with the observed size and identity.
fn found(rel_path: &str, modified_ns: Option<i64>) -> DiscoveredFile {
    DiscoveredFile {
        rel_path: rel_path.to_owned(),
        path: PathBuf::from("/made-up").join(rel_path),
        observed: Observed {
            modified_ns,
            ..observed()
        },
    }
}

/// The discovery of a root in a state, as discovery reports it: a listed transcript
/// directory saw the project directories [`LISTED`] and [`UNLISTED`] and listed the
/// first one whole; a missing or unlisted one saw none.
fn source(source_id: i64, state: ListingState, files: Vec<DiscoveredFile>) -> SourceDiscovery {
    let listed = matches!(state, ListingState::Complete | ListingState::Incomplete);
    let slugs = |names: &[&str]| -> Vec<String> {
        if listed {
            names.iter().map(|name| (*name).to_owned()).collect()
        } else {
            Vec::new()
        }
    };
    SourceDiscovery {
        source_id,
        state,
        files,
        seen_slugs: slugs(&[LISTED, UNLISTED]),
        unlisted_slugs: slugs(&[UNLISTED]),
        counts: DiscoveryCounts::default(),
    }
}

fn classified(conn: &Connection, sources: Vec<SourceDiscovery>) -> ScanPlan {
    classify(conn, &Discovery { sources }).expect("classified")
}

#[test]
fn gone_only_for_rows_of_fully_listed_directories() {
    let conn = database();
    let states = [
        ListingState::Complete,
        ListingState::Incomplete,
        ListingState::TranscriptDirMissing,
        ListingState::Unavailable(SafeFsError::PermissionDenied),
        ListingState::Unavailable(SafeFsError::Changed),
        ListingState::Unavailable(SafeFsError::NotFound),
    ];
    let mut expected = Vec::new();
    let mut sources = Vec::new();
    for (source_id, state) in (1..).zip(states) {
        let row_in =
            |slug: &str| insert_path(&conn, source_id, "main", "partial", &path_in(slug, SESSION));
        let (listed, unlisted, vanished) = (row_in(LISTED), row_in(UNLISTED), row_in(VANISHED));
        match state {
            // A project directory listed whole, or no longer in a transcript directory
            // listed whole.
            ListingState::Complete => expected.extend([listed, vanished]),
            // Only what a project directory listed whole lacks.
            ListingState::Incomplete => expected.push(listed),
            _ => {}
        }
        assert!(!expected.contains(&unlisted));
        sources.push(source(source_id, state, Vec::new()));
    }
    let changes = conn.total_changes();
    let plan = classified(&conn, sources);
    assert_eq!(conn.total_changes(), changes, "classifying writes nothing");
    assert_eq!(plan.gone, expected);
    assert_eq!(plan.counts.gone, 3);
    assert!(plan.jobs.is_empty());
}

#[test]
fn found_transcript_is_read_and_not_gone() {
    let conn = database();
    let rel_path = path_in(LISTED, SESSION);
    let id = insert(
        &conn,
        SOURCE,
        "main",
        "partial",
        &FileRow {
            rel_path: rel_path.clone(),
            ..part_read()
        },
    );
    let files = vec![found(&rel_path, Some(TIME))];
    let plan = classified(&conn, vec![source(SOURCE, ListingState::Complete, files)]);
    assert!(plan.gone.is_empty());
    let [job] = plan.jobs.as_slice() else {
        panic!("one job: {:?}", plan.jobs);
    };
    assert_eq!(job.file_id, Some(id));
    assert_eq!(job.source_id, SOURCE);
    assert_eq!(job.rel_path, rel_path);
    assert!(!job.revive);
    let Decision::Resume { from, .. } = resume(&part_read(), false) else {
        panic!("a resume point");
    };
    assert_eq!(job.start, Start::Resume(from));
}

#[test]
fn gone_rows_found_again_are_jobs_that_revive_them() {
    let conn = database();
    let from_start = path_in(LISTED, "start.jsonl");
    let from_point = path_in(LISTED, "point.jsonl");
    let start_id = insert_path(&conn, SOURCE, "main", "gone", &from_start);
    let point_row = FileRow {
        rel_path: from_point.clone(),
        ..part_read()
    };
    let point_id = insert(&conn, SOURCE, "main", "gone", &point_row);
    let files = vec![
        found(&from_start, Some(TIME)),
        found(&from_point, Some(TIME)),
    ];
    let plan = classified(&conn, vec![source(SOURCE, ListingState::Complete, files)]);
    let Decision::Resume { from, .. } = resume(&point_row, true) else {
        panic!("a resume point");
    };
    let jobs: Vec<(Option<i64>, Start, bool)> = plan
        .jobs
        .iter()
        .map(|job| (job.file_id, job.start, job.revive))
        .collect();
    assert_eq!(
        jobs,
        [
            (Some(point_id), Start::Resume(from), true),
            (Some(start_id), Start::Beginning, true),
        ]
    );
    assert!(plan.gone.is_empty());
    assert!(plan.revive_unread.is_empty());
}

/// Rows the decision counts as rewritten, each with its reason.
fn rewritten_rows() -> [(RewriteReason, FileRow); 4] {
    [
        (
            RewriteReason::KeyChanged,
            FileRow {
                file_key: Some(OTHER_KEY_TEXT.to_owned()),
                ..part_read()
            },
        ),
        (
            RewriteReason::Shrunk,
            FileRow {
                indexed_offset: signed(LEN) + 1,
                ..part_read()
            },
        ),
        (
            RewriteReason::MissingAnchor,
            FileRow {
                anchor_hash: None,
                ..part_read()
            },
        ),
        (
            RewriteReason::InvalidState,
            FileRow {
                indexed_lines: -1,
                ..part_read()
            },
        ),
    ]
}

/// The plan of a pass that finds the file of one row with a status, with a known or
/// an unknown modification time.
fn plan_of_one_found_row(status: &str, row: &FileRow, modified_ns: Option<i64>) -> (i64, ScanPlan) {
    let conn = database();
    let id = insert(&conn, SOURCE, "main", status, row);
    let files = vec![found(&row.rel_path, modified_ns)];
    let plan = classified(&conn, vec![source(SOURCE, ListingState::Complete, files)]);
    (id, plan)
}

#[test]
fn gone_row_found_again_but_rewritten_is_listed_to_revive_unread() {
    let mut cases = Vec::new();
    for (reason, row) in rewritten_rows() {
        cases.push((reason, row.clone(), None));
        // A row without a key cannot be another file, but the other reasons hold.
        if reason != RewriteReason::KeyChanged {
            let keyless = FileRow {
                file_key: None,
                ..row.clone()
            };
            cases.push((reason, keyless, Some(TIME)));
        }
        cases.push((reason, row, Some(TIME)));
    }
    for (reason, row, modified_ns) in cases {
        let case = format!("{reason:?} {:?} {modified_ns:?}", row.file_key);
        let (id, plan) = plan_of_one_found_row("gone", &row, modified_ns);
        assert!(plan.jobs.is_empty(), "{case}: {:?}", plan.jobs);
        assert_eq!(plan.revive_unread, [id], "{case}");
        assert!(plan.gone.is_empty(), "{case}");
        assert_eq!(plan.counts.rewritten.len(), 1, "{case}");
        assert_eq!(plan.counts.rewritten.get(&reason), Some(&1), "{case}");
    }
}

#[test]
fn rewritten_row_not_marked_gone_is_not_listed_to_revive() {
    for status in ["ok", "pending", "partial"] {
        for (reason, row) in rewritten_rows() {
            let (_, plan) = plan_of_one_found_row(status, &row, Some(TIME));
            assert!(plan.jobs.is_empty(), "{status} {reason:?}");
            assert!(plan.revive_unread.is_empty(), "{status} {reason:?}");
            assert_eq!(plan.counts.rewritten.get(&reason), Some(&1));
        }
    }
    // Nor an unchanged one.
    let (_, plan) = plan_of_one_found_row("ok", &read_whole(), Some(TIME));
    assert_eq!(plan.counts.unchanged, 1);
    assert!(plan.revive_unread.is_empty());
}

#[test]
fn gone_rows_listed_to_revive_unread_come_in_ascending_order_apart_from_jobs() {
    let conn = database();
    let row_at = |source_id: i64, slug: &str, row: FileRow| {
        let row = FileRow {
            rel_path: path_in(slug, SESSION),
            ..row
        };
        (insert(&conn, source_id, "main", "gone", &row), row.rel_path)
    };
    let rewritten = || rewritten_rows()[0].1.clone();
    // Ids rise against the order the plan meets the rows in: roots, then paths.
    let (later_path, path_b) = row_at(OTHER_SOURCE, VANISHED, rewritten());
    let (earlier_path, path_a) = row_at(OTHER_SOURCE, LISTED, rewritten());
    let (first_root, path_first) = row_at(SOURCE, LISTED, rewritten());
    // Read, so revived by its job.
    let (read, path_read) = row_at(SOURCE, UNLISTED, part_read());
    let plan = classified(
        &conn,
        vec![
            source(
                SOURCE,
                ListingState::Complete,
                vec![
                    found(&path_first, Some(TIME)),
                    found(&path_read, Some(TIME)),
                ],
            ),
            source(
                OTHER_SOURCE,
                ListingState::Complete,
                vec![found(&path_a, Some(TIME)), found(&path_b, Some(TIME))],
            ),
        ],
    );
    let jobs: Vec<(Option<i64>, bool)> = plan
        .jobs
        .iter()
        .map(|job| (job.file_id, job.revive))
        .collect();
    assert_eq!(jobs, [(Some(read), true)]);
    let mut expected = vec![later_path, earlier_path, first_root];
    expected.sort_unstable();
    assert_eq!(plan.revive_unread, expected);
}

#[test]
fn gone_row_still_missing_is_not_listed_again() {
    // Whatever the listing saw: a row whose file it did not list is neither gone again
    // nor revived.
    let states = [
        ListingState::Complete,
        ListingState::Incomplete,
        ListingState::TranscriptDirMissing,
        ListingState::Unavailable(SafeFsError::PermissionDenied),
        ListingState::Unavailable(SafeFsError::Changed),
    ];
    for state in states {
        let conn = database();
        for slug in [LISTED, UNLISTED, VANISHED] {
            insert_path(&conn, SOURCE, "main", "gone", &path_in(slug, SESSION));
        }
        let plan = classified(&conn, vec![source(SOURCE, state, Vec::new())]);
        assert!(plan.gone.is_empty(), "{state:?}");
        assert_eq!(plan.counts.gone, 0, "{state:?}");
        assert!(plan.revive_unread.is_empty(), "{state:?}");
        assert!(plan.jobs.is_empty(), "{state:?}");
    }
}

#[test]
fn row_outside_a_project_directory_is_never_gone() {
    let conn = database();
    let gone = insert_path(&conn, SOURCE, "main", "ok", &path_in(LISTED, SESSION));
    for rel_path in [
        format!("projects/{LISTED}/{VANISHED}/{SESSION}"),
        format!("elsewhere/{LISTED}/{SESSION}"),
        format!("projects/{LISTED}"),
        SESSION.to_owned(),
    ] {
        insert_path(&conn, SOURCE, "main", "ok", &rel_path);
    }
    let plan = classified(
        &conn,
        vec![source(SOURCE, ListingState::Complete, Vec::new())],
    );
    assert_eq!(plan.gone, [gone]);
}

#[test]
fn gone_rows_come_in_ascending_order() {
    let conn = database();
    // The rows of the second root are older.
    let mut expected: Vec<i64> = [OTHER_SOURCE, OTHER_SOURCE, SOURCE, SOURCE]
        .into_iter()
        .zip([LISTED, VANISHED, VANISHED, LISTED])
        .map(|(source_id, slug)| {
            insert_path(&conn, source_id, "main", "pending", &path_in(slug, SESSION))
        })
        .collect();
    expected.sort_unstable();
    let plan = classified(
        &conn,
        vec![
            source(SOURCE, ListingState::Complete, Vec::new()),
            source(OTHER_SOURCE, ListingState::Complete, Vec::new()),
        ],
    );
    assert_eq!(plan.gone, expected);
}

#[test]
fn jobs_come_newest_first() {
    let conn = database();
    // Out of path order, so that the order below comes from the sorting.
    let first_root = vec![
        found("projects/b/x.jsonl", Some(10)),
        found("projects/a/y.jsonl", Some(10)),
        found("projects/c/z.jsonl", None),
        found("projects/d/w.jsonl", Some(30)),
    ];
    let second_root = vec![
        found("projects/f/n.jsonl", None),
        found("projects/e/u.jsonl", Some(20)),
        found("projects/a/v.jsonl", Some(10)),
    ];
    // The order of the roots counts, not their numbers.
    let plan = classified(
        &conn,
        vec![
            source(OTHER_SOURCE, ListingState::Complete, first_root),
            source(SOURCE, ListingState::Complete, second_root),
        ],
    );
    let order: Vec<(i64, &str)> = plan
        .jobs
        .iter()
        .map(|job| (job.source_id, job.rel_path.as_str()))
        .collect();
    assert_eq!(
        order,
        [
            (OTHER_SOURCE, "projects/d/w.jsonl"),
            (SOURCE, "projects/e/u.jsonl"),
            (OTHER_SOURCE, "projects/a/y.jsonl"),
            (OTHER_SOURCE, "projects/b/x.jsonl"),
            (SOURCE, "projects/a/v.jsonl"),
            (OTHER_SOURCE, "projects/c/z.jsonl"),
            (SOURCE, "projects/f/n.jsonl"),
        ]
    );
    assert!(
        plan.jobs
            .iter()
            .all(|job| job.file_id.is_none() && job.start == Start::Beginning && !job.revive)
    );
}

#[test]
fn counts_add_up_over_the_sources() {
    let conn = database();
    let unchanged = path_in(LISTED, "unchanged.jsonl");
    let moved = path_in(LISTED, "moved.jsonl");
    let shrunk = path_in(LISTED, "shrunk.jsonl");
    let broken = path_in(LISTED, "broken.jsonl");
    let rows = [
        (SOURCE, &unchanged, read_whole()),
        (
            SOURCE,
            &moved,
            FileRow {
                file_key: Some(OTHER_KEY_TEXT.to_owned()),
                ..part_read()
            },
        ),
        (
            OTHER_SOURCE,
            &moved,
            FileRow {
                file_key: Some(OTHER_KEY_TEXT.to_owned()),
                ..part_read()
            },
        ),
        (
            OTHER_SOURCE,
            &shrunk,
            FileRow {
                indexed_offset: signed(LEN) + 1,
                ..part_read()
            },
        ),
        (
            OTHER_SOURCE,
            &broken,
            FileRow {
                indexed_lines: -1,
                ..part_read()
            },
        ),
    ];
    for (source_id, rel_path, row) in rows {
        let row = FileRow {
            rel_path: rel_path.clone(),
            ..row
        };
        let status = if row.status == FileStatus::Ok {
            "ok"
        } else {
            "partial"
        };
        insert(&conn, source_id, "main", status, &row);
    }
    let mut first = source(
        SOURCE,
        ListingState::Complete,
        vec![found(&unchanged, Some(TIME)), found(&moved, Some(TIME))],
    );
    first.counts = DiscoveryCounts {
        side_dirs: 1,
        backup_copies: 2,
        other_files: 3,
        links: 4,
        denied: 5,
        non_utf8: 6,
        vanished: 7,
        unlisted_transcript_dirs: 8,
        unlisted_project_dirs: 9,
    };
    let mut second = source(
        OTHER_SOURCE,
        ListingState::Complete,
        vec![
            found(&moved, Some(TIME)),
            found(&shrunk, Some(TIME)),
            found(&broken, Some(TIME)),
        ],
    );
    second.counts = DiscoveryCounts {
        side_dirs: 10,
        backup_copies: 20,
        other_files: 30,
        links: 40,
        denied: 50,
        non_utf8: 60,
        vanished: 70,
        unlisted_transcript_dirs: 80,
        unlisted_project_dirs: 90,
    };
    let plan = classified(&conn, vec![first, second]);
    assert!(plan.jobs.is_empty(), "{:?}", plan.jobs);
    assert_eq!(
        plan.counts,
        ScanCounts {
            unchanged: 1,
            rewritten: [
                (RewriteReason::KeyChanged, 2),
                (RewriteReason::Shrunk, 1),
                (RewriteReason::InvalidState, 1),
            ]
            .into_iter()
            .collect(),
            gone: 0,
            discovery: DiscoveryCounts {
                side_dirs: 11,
                backup_copies: 22,
                other_files: 33,
                links: 44,
                denied: 55,
                non_utf8: 66,
                vanished: 77,
                unlisted_transcript_dirs: 88,
                unlisted_project_dirs: 99,
            },
        }
    );
}

#[test]
fn rewritten_counts_print_in_the_order_of_the_reasons() {
    let reasons = [
        RewriteReason::KeyChanged,
        RewriteReason::Shrunk,
        RewriteReason::MissingAnchor,
        RewriteReason::AnchorMismatch,
        RewriteReason::HeadMismatch,
        RewriteReason::InvalidState,
    ];
    // Counted 1 to 6 in the order of the reasons, added the other way round.
    let mut counted: Vec<(RewriteReason, u64)> = reasons.into_iter().zip(1..).collect();
    counted.reverse();
    let mut counts = ScanCounts::default();
    counts.rewritten.extend(counted);
    let shown = format!("{counts:?}");
    let expected = "rewritten: {KeyChanged: 1, Shrunk: 2, MissingAnchor: 3, AnchorMismatch: 4, \
                    HeadMismatch: 5, InvalidState: 6}";
    assert!(shown.contains(expected), "{shown}");
}

#[test]
fn stored_value_of_another_type_stops_the_pass() {
    let conn = database();
    // The sound row of the first source is not planned either.
    insert(&conn, SOURCE, "main", "partial", &part_read());
    let odd_path = path_in(LISTED, SESSION);
    let odd = insert_path(&conn, OTHER_SOURCE, "main", "pending", &odd_path);
    // The schema does not limit the column to integers.
    conn.execute("UPDATE files SET size = 1.5 WHERE id = ?1", [odd])
        .expect("real size");
    let discovery = Discovery {
        sources: vec![
            source(
                SOURCE,
                ListingState::Complete,
                vec![found(REL_PATH, Some(TIME))],
            ),
            source(
                OTHER_SOURCE,
                ListingState::Complete,
                vec![found(&odd_path, Some(TIME))],
            ),
        ],
    };
    let error = classify(&conn, &discovery).expect_err("a real size");
    assert!(matches!(error, ScanError::Database(_)), "{error:?}");
}

#[test]
fn unreadable_index_is_a_database_error_without_sql_text() {
    // No schema: the table of the files is missing.
    let conn = Connection::open_in_memory().expect("in-memory database");
    let error = classify(
        &conn,
        &Discovery {
            sources: vec![source(SOURCE, ListingState::Complete, Vec::new())],
        },
    )
    .expect_err("no table");
    assert!(matches!(error, ScanError::Database(_)), "{error:?}");
    let shown = format!("{error} {error:?}");
    for word in ["files", "SELECT", "rel_path", "no such table"] {
        assert!(!shown.contains(word), "{shown}");
    }
}

fn job(start: Start) -> FileJob {
    let file = found(&path_in("secret-project", SESSION), Some(TIME));
    FileJob {
        source_id: SOURCE,
        file_id: Some(ROW_ID),
        rel_path: file.rel_path,
        path: PathBuf::from("/home/secret-user/.claude").join(SESSION),
        observed: file.observed,
        start,
        revive: false,
    }
}

#[test]
fn bytes_to_read_count_from_the_start_of_the_job() {
    let point = |offset| {
        Start::Resume(ResumePoint {
            offset,
            lines: LINES,
            anchor_hash: Some(ANCHOR),
            head_hash: Some(HEAD),
        })
    };
    assert_eq!(job(Start::Beginning).bytes_to_read(), LEN);
    assert_eq!(job(point(OFFSET)).bytes_to_read(), LEN - OFFSET);
    assert_eq!(job(point(LEN)).bytes_to_read(), 0);
    assert_eq!(job(point(LEN + 1)).bytes_to_read(), 0);
}

#[test]
fn file_job_prints_no_path() {
    let shown = format!("{:?}", job(Start::Beginning));
    assert!(
        !shown.contains("secret") && !shown.contains(SESSION),
        "{shown}"
    );
    assert!(shown.contains(&format!("{DEVICE}:{INODE}")), "{shown}");
}

#[test]
fn scan_types_are_send_and_sync() {
    fn send_and_sync<T: Send + Sync>() {}
    send_and_sync::<SafeFs>();
    send_and_sync::<Discovery>();
    send_and_sync::<ScanPlan>();
    send_and_sync::<FileJob>();
    send_and_sync::<ScanCounts>();
    send_and_sync::<ScanError>();
}

#[cfg(unix)]
mod on_disk {
    use std::fs::{self, OpenOptions};
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use super::super::super::tests::{CONTENT, Home, PROJECT, SESSION, make_root};
    use super::{SOURCE, database, insert};
    use crate::index::scan::classify::{FileRow, FileStatus};
    use crate::index::scan::{FileJob, Piece, RootState, ScanPlan, ScanRoot, Start, plan};
    use crate::safefs::SafeFs;

    const APPENDED: &[u8] = b"{\"type\":\"assistant\"}\n";
    /// Permissions that grant nobody access, and ones that give the owner all of it back.
    const NO_ACCESS: u32 = 0o000;
    const OWNER_ONLY: u32 = 0o700;

    /// A home with a default root holding one transcript, the gate of its accepted
    /// root under the number [`SOURCE`], and that root.
    fn pass_setup() -> (Home, SafeFs, Vec<ScanRoot>) {
        let home = Home::new();
        make_root(&home.default_root());
        let roots: Vec<ScanRoot> = home
            .resolve(None)
            .into_iter()
            .filter_map(|report| match report.state {
                RootState::Accepted(root) => Some(ScanRoot {
                    source_id: SOURCE,
                    root,
                }),
                _ => None,
            })
            .collect();
        let real_paths: Vec<PathBuf> = roots
            .iter()
            .map(|root| root.root.real_path().to_path_buf())
            .collect();
        let gate = SafeFs::new(&real_paths, home.deny(None)).expect("valid roots");
        (home, gate, roots)
    }

    fn transcript(home: &Home) -> PathBuf {
        home.default_root()
            .join("projects")
            .join(PROJECT)
            .join(SESSION)
    }

    fn only_job(plan: &ScanPlan) -> &FileJob {
        let [job] = plan.jobs.as_slice() else {
            panic!("one job: {plan:?}");
        };
        job
    }

    /// Reads a job to its end and returns the bytes handed out and the row an
    /// indexing pass would store for it.
    fn read(gate: &SafeFs, job: &FileJob) -> (Vec<u8>, FileRow) {
        let mut reader = job.open(gate).expect("opened");
        let mut bytes = Vec::new();
        while let Some(piece) = reader.next_piece().expect("read") {
            let Piece::Lines(chunk) = piece else {
                panic!("no long line");
            };
            bytes.extend_from_slice(chunk.bytes);
        }
        assert!(reader.at_end());
        let point = reader.resume_point();
        let state = reader.file_state();
        let signed = |value: u64| i64::try_from(value).expect("small value");
        let row = FileRow {
            id: 0,
            rel_path: job.rel_path.clone(),
            size: Some(signed(state.len)),
            mtime_ns: state.modified_ns,
            file_key: Some(state.key.to_string()),
            head_hash: point.head_hash,
            indexed_offset: signed(point.offset),
            indexed_lines: signed(point.lines),
            anchor_hash: point.anchor_hash,
            status: FileStatus::Ok,
        };
        (bytes, row)
    }

    #[test]
    fn new_transcript_is_a_job_from_the_beginning() {
        let (home, gate, roots) = pass_setup();
        let conn = database();
        let pass = plan(&gate, &conn, &roots).expect("planned");
        let job = only_job(&pass);
        assert_eq!(job.source_id, SOURCE);
        assert_eq!(job.file_id, None);
        assert_eq!(job.start, Start::Beginning);
        assert!(!job.revive);
        assert_eq!(job.rel_path, format!("projects/{PROJECT}/{SESSION}"));
        assert_eq!(job.path, transcript(&home));
        assert_eq!(
            job.bytes_to_read(),
            u64::try_from(CONTENT.len()).expect("small")
        );
        assert!(pass.gone.is_empty());
        assert_eq!(read(&gate, job).0, CONTENT);
    }

    #[test]
    fn indexed_transcript_is_unchanged_until_it_grows() {
        let (home, gate, roots) = pass_setup();
        let conn = database();
        let first = plan(&gate, &conn, &roots).expect("planned");
        let (_, row) = read(&gate, only_job(&first));
        let id = insert(&conn, SOURCE, "main", "ok", &row);

        let second = plan(&gate, &conn, &roots).expect("planned");
        assert!(second.jobs.is_empty(), "{second:?}");
        assert_eq!(second.counts.unchanged, 1);

        let mut file = OpenOptions::new()
            .append(true)
            .open(transcript(&home))
            .expect("transcript");
        file.write_all(APPENDED).expect("appended");
        let third = plan(&gate, &conn, &roots).expect("planned");
        let job = only_job(&third);
        assert_eq!(job.file_id, Some(id));
        assert!(
            matches!(job.start, Start::Resume(point) if i64::try_from(point.offset) == Ok(row.indexed_offset)),
            "{job:?}"
        );
        assert_eq!(read(&gate, job).0, APPENDED);
    }

    #[test]
    fn removed_transcript_is_gone() {
        let (home, gate, roots) = pass_setup();
        let conn = database();
        let first = plan(&gate, &conn, &roots).expect("planned");
        let (_, row) = read(&gate, only_job(&first));
        let id = insert(&conn, SOURCE, "main", "ok", &row);
        fs::remove_file(transcript(&home)).expect("removed");
        let pass = plan(&gate, &conn, &roots).expect("planned");
        assert!(pass.jobs.is_empty());
        assert_eq!(pass.gone, [id]);
    }

    #[test]
    fn transcript_of_an_unreadable_project_directory_is_not_gone() {
        let (home, gate, roots) = pass_setup();
        let conn = database();
        let first = plan(&gate, &conn, &roots).expect("planned");
        let (_, row) = read(&gate, only_job(&first));
        insert(&conn, SOURCE, "main", "ok", &row);
        let project = home.default_root().join("projects").join(PROJECT);
        fs::set_permissions(&project, fs::Permissions::from_mode(NO_ACCESS)).expect("chmod");
        let applies = fs::read_dir(&project).is_err();
        let pass = plan(&gate, &conn, &roots);
        fs::set_permissions(&project, fs::Permissions::from_mode(OWNER_ONLY)).expect("chmod back");
        let pass = pass.expect("planned");
        if applies {
            assert!(pass.jobs.is_empty());
            assert!(pass.gone.is_empty(), "{pass:?}");
        }
    }
}

/// Pairs of project directory names that are not the same name: the first begins the
/// second, the second begins the first, they differ in case only, in a separator only,
/// by a trailing slash, by being empty, or the first ends the second.
const OTHER_NAMES: [(&str, &str); 8] = [
    ("app", "app-2"),
    ("app-2", "app"),
    ("App", "app"),
    ("app", "APP"),
    ("app_2", "app-2"),
    ("app/", "app"),
    ("", "app"),
    ("app", "my-app"),
];
/// Names of project directories that a row lies in, as discovery lists them.
const SAME_NAMES: [&str; 4] = ["app", "app-2", "App", "-home-user-app"];

/// The discovery of [`SOURCE`] in `state` that saw the project directories `seen` and
/// did not list those of `unlisted` whole; no transcript was found.
fn seen_in(state: ListingState, seen: &[&str], unlisted: &[&str]) -> SourceDiscovery {
    let owned = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
    SourceDiscovery {
        seen_slugs: owned(seen),
        unlisted_slugs: owned(unlisted),
        ..source(SOURCE, state, Vec::new())
    }
}

#[test]
fn project_directories_listed_whole_match_by_their_whole_name() {
    // A transcript directory listed in part: only a project directory listed whole
    // can lose a row, and none of these is the one of the row.
    for (seen, other) in OTHER_NAMES {
        let conn = database();
        insert_path(&conn, SOURCE, "main", "partial", &path_in(other, SESSION));
        let plan = classified(&conn, vec![seen_in(ListingState::Incomplete, &[seen], &[])]);
        assert!(
            plan.gone.is_empty(),
            "row in {other:?}, {seen:?} listed whole"
        );
    }
    for name in SAME_NAMES {
        let conn = database();
        let id = insert_path(&conn, SOURCE, "main", "partial", &path_in(name, SESSION));
        let plan = classified(&conn, vec![seen_in(ListingState::Incomplete, &[name], &[])]);
        assert_eq!(plan.gone, [id], "row in {name:?}, listed whole");
    }
}

#[test]
fn project_directories_not_listed_whole_match_by_their_whole_name() {
    // A transcript directory listed whole: a row is kept only in a project directory
    // not listed whole, and none of these is the one of the row.
    for (unlisted, other) in OTHER_NAMES {
        let conn = database();
        let id = insert_path(&conn, SOURCE, "main", "partial", &path_in(other, SESSION));
        let listing = seen_in(ListingState::Complete, &[unlisted, other], &[unlisted]);
        let plan = classified(&conn, vec![listing]);
        assert_eq!(
            plan.gone,
            [id],
            "row in {other:?}, {unlisted:?} not listed whole"
        );
    }
    for name in SAME_NAMES {
        let conn = database();
        insert_path(&conn, SOURCE, "main", "partial", &path_in(name, SESSION));
        let plan = classified(
            &conn,
            vec![seen_in(ListingState::Complete, &[name], &[name])],
        );
        assert!(plan.gone.is_empty(), "row in {name:?}, not listed whole");
    }
}

#[test]
fn another_device_number_is_another_file() {
    // The inode number of the observed file under another device number, as after
    // a mount that numbered the file system anew.
    let other_device = format!("{}:{INODE}", DEVICE + 1);
    for row in [part_read(), read_whole(), not_read()] {
        let row = FileRow {
            file_key: Some(other_device.clone()),
            ..row
        };
        assert_eq!(
            decide(&observed(), Some(&row)),
            Decision::Rewritten(RewriteReason::KeyChanged),
            "{row:?}"
        );
    }
    // The same device and inode numbers are the same file.
    assert_eq!(read_whole().file_key.as_deref(), Some(KEY_TEXT));
    assert_eq!(
        decide(&observed(), Some(&read_whole())),
        Decision::Unchanged
    );
}
