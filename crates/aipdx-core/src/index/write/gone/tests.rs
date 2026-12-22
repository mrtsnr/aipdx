//! Tests of marking file rows gone and back: a migrated database in memory that
//! enforces foreign keys, and, on Unix, transcripts in a synthetic home directory
//! planned by the scan.

use std::sync::atomic::Ordering;

use rusqlite::types::Null;
use rusqlite::{Connection, params, params_from_iter};

use super::{MARK_BACK_SQL, MARK_GONE_SQL, Marked, SESSION_FLAG_SQL, mark_files};
use crate::index::write::WriteError;
use crate::index::write::tests::{indexed_db, refuse_commits_from, table};

/// Rows of the fixture, by status: three of found transcripts, one gone, one
/// superseded and one found transcript that no list names.
const OK: i64 = 1;
const PENDING: i64 = 2;
const PARTIAL: i64 = 3;
const GONE: i64 = 4;
const SUPERSEDED: i64 = 5;
const UNLISTED: i64 = 6;
/// An id that no file row has.
const MISSING: i64 = 999;
const STATUSES: [(i64, &str); 6] = [
    (OK, "ok"),
    (PENDING, "pending"),
    (PARTIAL, "partial"),
    (GONE, "gone"),
    (SUPERSEDED, "superseded"),
    (UNLISTED, "ok"),
];
/// What every file row of the fixture holds besides its status.
const FILE_DATA_SQL: &str = "UPDATE files SET size = 300, mtime_ns = 1700000000123456789, \
     file_key = '7:42', head_hash = 13, indexed_offset = 200, indexed_lines = 5, \
     anchor_hash = -11, bad_lines = 2, parser_version = 3, last_indexed_at = 1767369600000";
/// Every column of the file rows but the status.
const FILE_ROWS_SQL: &str = "SELECT id, source_id, rel_path, kind, generation, size, mtime_ns, \
     file_key, head_hash, indexed_offset, indexed_lines, anchor_hash, bad_lines, \
     parser_version, last_indexed_at FROM files ORDER BY id";
const STATUS_ROWS_SQL: &str = "SELECT id, status FROM files ORDER BY id";
const SESSION_ROWS_SQL: &str =
    "SELECT id, session_uuid, file_id, source_gone FROM sessions ORDER BY id";
const MESSAGE_ROWS_SQL: &str =
    "SELECT id, session_id, file_id, line_no, byte_offset FROM messages ORDER BY id";
const ADD_SESSION_SQL: &str =
    "INSERT INTO sessions (session_uuid, file_id, source_gone) VALUES (?1, ?2, ?3)";
const ADD_MESSAGE_SQL: &str = "INSERT INTO messages (session_id, file_id, line_no, \
     byte_offset, byte_len, type) VALUES (?1, ?2, 1, 0, 1, 'user')";

/// The file rows of [`STATUSES`], each the file of one session with one message, the
/// gone one flagged; and a session without a file.
fn marked_db() -> Connection {
    let paths: Vec<String> = STATUSES
        .iter()
        .map(|(id, _)| format!("{id}.jsonl"))
        .collect();
    let paths: Vec<&str> = paths.iter().map(String::as_str).collect();
    let conn = indexed_db(&paths);
    conn.execute(FILE_DATA_SQL, []).expect("file data");
    for (id, status) in STATUSES {
        conn.execute(
            "UPDATE files SET status = ?2 WHERE id = ?1",
            params![id, status],
        )
        .expect("status");
        conn.execute(
            ADD_SESSION_SQL,
            params![format!("session-{id}"), id, id == GONE],
        )
        .expect("session");
        conn.execute(ADD_MESSAGE_SQL, params![conn.last_insert_rowid(), id])
            .expect("message");
    }
    conn.execute(ADD_SESSION_SQL, params!["no-file", None::<i64>, false])
        .expect("session without a file");
    conn
}

/// The status of each file row of [`STATUSES`].
fn statuses(conn: &Connection) -> Vec<String> {
    table(conn, STATUS_ROWS_SQL)
}

/// The rows of `changed` with their new status, the others as in [`STATUSES`].
fn statuses_with(changed: &[(i64, &str)]) -> Vec<String> {
    STATUSES
        .iter()
        .map(|&(id, status)| {
            let status = changed
                .iter()
                .find(|(changed, _)| *changed == id)
                .map_or(status, |&(_, status)| status);
            format!("{id} '{status}'")
        })
        .collect()
}

/// Which sessions are flagged, the one without a file last.
fn flags(conn: &Connection) -> Vec<i64> {
    let mut statement = conn
        .prepare("SELECT source_gone FROM sessions ORDER BY id")
        .expect("query");
    statement
        .query_map([], |row| row.get(0))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("flags")
}

/// Every row that a marking keeps as it was: the file rows but their status, the
/// sessions but their flag, and the messages.
fn kept(conn: &Connection) -> [Vec<String>; 3] {
    [
        table(conn, FILE_ROWS_SQL),
        table(
            conn,
            "SELECT id, session_uuid, file_id FROM sessions ORDER BY id",
        ),
        table(conn, MESSAGE_ROWS_SQL),
    ]
}

/// The whole of what a marking could change.
fn everything(conn: &Connection) -> [Vec<String>; 4] {
    [
        table(conn, FILE_ROWS_SQL),
        table(conn, STATUS_ROWS_SQL),
        table(conn, SESSION_ROWS_SQL),
        table(conn, MESSAGE_ROWS_SQL),
    ]
}

#[test]
fn gone_rows_are_marked_and_their_sessions_flagged() {
    let mut conn = marked_db();
    let before = kept(&conn);
    let marked = mark_files(&mut conn, &[OK, PENDING, PARTIAL, OK], &[]).expect("marked");
    assert_eq!(marked, Marked { gone: 3, back: 0 });
    assert_eq!(
        statuses(&conn),
        statuses_with(&[(OK, "gone"), (PENDING, "gone"), (PARTIAL, "gone")])
    );
    assert_eq!(flags(&conn), [1, 1, 1, 1, 0, 0, 0]);
    assert_eq!(kept(&conn), before);
}

#[test]
fn rows_gone_already_or_superseded_are_left_alone() {
    let mut conn = marked_db();
    let before = everything(&conn);
    let marked = mark_files(&mut conn, &[GONE, SUPERSEDED], &[]).expect("marked");
    assert_eq!(marked, Marked::default());
    assert_eq!(everything(&conn), before);
}

#[test]
fn rows_back_are_set_to_pending_and_their_sessions_unflagged() {
    let mut conn = marked_db();
    let before = kept(&conn);
    let marked = mark_files(&mut conn, &[], &[GONE, GONE]).expect("marked");
    assert_eq!(marked, Marked { gone: 0, back: 1 });
    assert_eq!(statuses(&conn), statuses_with(&[(GONE, "pending")]));
    assert_eq!(flags(&conn), [0; 7]);
    assert_eq!(kept(&conn), before);
}

#[test]
fn only_gone_rows_are_set_back_to_pending() {
    let mut conn = marked_db();
    conn.execute("UPDATE sessions SET source_gone = 1", [])
        .expect("every session flagged");
    let before = everything(&conn);
    let back = [OK, PENDING, PARTIAL, SUPERSEDED, UNLISTED];
    let marked = mark_files(&mut conn, &[], &back).expect("marked");
    assert_eq!(marked, Marked::default());
    assert_eq!(everything(&conn), before);
}

#[test]
fn empty_lists_open_no_transaction() {
    let mut conn = marked_db();
    let commits = refuse_commits_from(&mut conn, 1);
    let marked = mark_files(&mut conn, &[], &[]).expect("nothing to mark");
    assert_eq!(marked, Marked::default());
    assert_eq!(commits.load(Ordering::SeqCst), 0);
    assert!(conn.is_autocommit());
}

#[test]
fn marking_is_taken_back_as_a_whole() {
    let mut conn = marked_db();
    let before = everything(&conn);
    refuse_commits_from(&mut conn, 1);
    let refused = mark_files(&mut conn, &[OK, PENDING], &[GONE]);
    assert!(matches!(refused, Err(WriteError::Database(_))));
    assert!(conn.is_autocommit());
    assert_eq!(everything(&conn), before);
    let commits = refuse_commits_from(&mut conn, usize::MAX);
    let marked = mark_files(&mut conn, &[OK, PENDING], &[GONE]).expect("marked");
    assert_eq!(marked, Marked { gone: 2, back: 1 });
    assert_eq!(commits.load(Ordering::SeqCst), 1);
}

#[test]
fn session_flags_go_through_the_session_file_index() {
    let conn = marked_db();
    // Each parameter is bound to NULL: the plan does not depend on the values.
    let details = |sql: &str| -> Vec<String> {
        let mut statement = conn
            .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
            .expect("query plan");
        let unbound = vec![Null; statement.parameter_count()];
        statement
            .query_map(params_from_iter(unbound), |row| row.get(3))
            .expect("plan rows")
            .collect::<Result<_, _>>()
            .expect("plan details")
    };
    let sessions = details(SESSION_FLAG_SQL);
    assert!(
        sessions
            .iter()
            .any(|detail| detail.contains("sessions_file")),
        "{sessions:?}"
    );
    for plan in [sessions, details(MARK_GONE_SQL), details(MARK_BACK_SQL)] {
        assert!(!plan.is_empty());
        assert!(
            plan.iter().all(|detail| !detail.contains("SCAN")),
            "{plan:?}"
        );
    }
}

#[test]
fn session_flags_follow_the_file_of_each_session_only() {
    let mut conn = marked_db();
    // Sessions near those of the marked rows: the same session id with another file
    // or none, and two sessions of one project.
    conn.execute_batch(&format!(
        "INSERT INTO projects (cwd, display_name) VALUES ('/work', 'work'); \
         UPDATE sessions SET project_id = last_insert_rowid() WHERE file_id IN ({OK}, {PENDING}); \
         INSERT INTO sessions (session_uuid, agent_id, file_id, source_gone) VALUES \
         ('session-{OK}', 'agent-a', {UNLISTED}, 0), ('session-{OK}', 'agent-b', NULL, 0), \
         ('session-{GONE}', 'agent-c', {UNLISTED}, 1), ('session-{GONE}', 'agent-d', NULL, 1);"
    ))
    .expect("nearby sessions");
    let marked = mark_files(&mut conn, &[OK], &[]).expect("marked gone");
    assert_eq!(marked, Marked { gone: 1, back: 0 });
    assert_eq!(flags(&conn), [1, 0, 0, 1, 0, 0, 0, 0, 0, 1, 1]);
    let marked = mark_files(&mut conn, &[], &[GONE]).expect("marked back");
    assert_eq!(marked, Marked { gone: 0, back: 1 });
    assert_eq!(flags(&conn), [1, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1]);
}

#[test]
fn rows_that_stay_do_not_end_the_marking_of_the_rows_after_them() {
    let mut conn = marked_db();
    let gone = [GONE, SUPERSEDED, MISSING, OK, PENDING];
    let back = [PARTIAL, MISSING, SUPERSEDED, GONE];
    let marked = mark_files(&mut conn, &gone, &back).expect("marked");
    assert_eq!(marked, Marked { gone: 2, back: 1 });
    assert_eq!(
        statuses(&conn),
        statuses_with(&[(OK, "gone"), (PENDING, "gone"), (GONE, "pending")])
    );
    assert_eq!(flags(&conn), [1, 1, 0, 0, 0, 0, 0]);
}

#[test]
fn a_row_in_both_lists_ends_pending_and_is_counted_in_both() {
    let mut conn = marked_db();
    let marked = mark_files(&mut conn, &[OK], &[OK]).expect("marked");
    assert_eq!(marked, Marked { gone: 1, back: 1 });
    assert_eq!(statuses(&conn), statuses_with(&[(OK, "pending")]));
    assert_eq!(flags(&conn), [0, 0, 0, 1, 0, 0, 0]);
}

#[test]
fn ids_of_no_row_are_ignored() {
    let mut conn = marked_db();
    let before = everything(&conn);
    let unknown = [MISSING, 0, -1, i64::MAX, i64::MIN];
    let marked = mark_files(&mut conn, &unknown, &unknown).expect("nothing to mark");
    assert_eq!(marked, Marked::default());
    assert_eq!(everything(&conn), before);
}

#[test]
fn every_session_of_a_marked_file_is_flagged_and_unflagged() {
    let mut conn = marked_db();
    // Two more sessions of the file of the first row, each of a subagent.
    conn.execute_batch(&format!(
        "INSERT INTO sessions (session_uuid, agent_id, file_id) VALUES \
         ('session-{OK}', 'agent-a', {OK}), ('session-{OK}', 'agent-b', {OK});"
    ))
    .expect("more sessions of one file");
    mark_files(&mut conn, &[OK], &[]).expect("marked gone");
    assert_eq!(flags(&conn), [1, 0, 0, 1, 0, 0, 0, 1, 1]);
    mark_files(&mut conn, &[], &[OK]).expect("marked back");
    assert_eq!(flags(&conn), [0, 0, 0, 1, 0, 0, 0, 0, 0]);
}

#[cfg(unix)]
mod planned {
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    use rusqlite::{Connection, params};

    use super::{ADD_MESSAGE_SQL, ADD_SESSION_SQL, MESSAGE_ROWS_SQL};
    use crate::index::scan::tests::PassHome;
    use crate::index::scan::{RewriteReason, plan};
    use crate::index::write::gone::{Marked, mark_files};
    use crate::index::write::sources::register_sources;
    use crate::index::write::tests::{indexed_db, table};

    const NOW: i64 = 1_767_369_600_000;
    /// A project directory that holds the transcripts of the test.
    const PROJECT: &str = "-home-user-marks";
    /// The transcripts: removed, shorter than what was read of it, and back as
    /// another file while its row is gone.
    const REMOVED: &str = "1b1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl";
    const SHRUNK: &str = "2c1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl";
    const BACK: &str = "3d1b2c3d-4e5f-6789-abcd-ef0123456789.jsonl";
    const CONTENT: &[u8] = b"{\"type\":\"user\"}\n";
    /// Past the end of [`CONTENT`].
    const READ_PAST: i64 = 1000;
    /// Identity of no file the test makes.
    const OTHER_KEY: &str = "0:0";
    const ADD_FILE_SQL: &str = "INSERT INTO files (source_id, rel_path, kind, file_key, \
         indexed_offset, indexed_lines, anchor_hash, status) \
         VALUES (?1, ?2, 'main', ?3, ?4, 1, 5, ?5)";
    const FILE_ROWS_SQL: &str = "SELECT id, rel_path, size, mtime_ns, file_key, head_hash, \
         indexed_offset, indexed_lines, anchor_hash, bad_lines, status FROM files ORDER BY id";

    fn rel_path(name: &str) -> String {
        format!("projects/{PROJECT}/{name}")
    }

    fn path_in(root: &Path, name: &str) -> PathBuf {
        root.join("projects").join(PROJECT).join(name)
    }

    /// Adds the file row of `name` with what was read of it, and a session it is the
    /// file of, with one message.
    fn add_row(
        conn: &Connection,
        source_id: i64,
        name: &str,
        row: (Option<&str>, i64, &str),
    ) -> i64 {
        let (file_key, offset, status) = row;
        conn.execute(
            ADD_FILE_SQL,
            params![source_id, rel_path(name), file_key, offset, status],
        )
        .expect("file row");
        let file_id = conn.last_insert_rowid();
        conn.execute(ADD_SESSION_SQL, params![name, file_id, status == "gone"])
            .expect("session");
        conn.execute(ADD_MESSAGE_SQL, params![conn.last_insert_rowid(), file_id])
            .expect("message");
        file_id
    }

    fn row_of(conn: &Connection, file_id: i64) -> (String, i64) {
        conn.query_row(
            "SELECT f.status, s.source_gone FROM files f JOIN sessions s ON s.file_id = f.id \
             WHERE f.id = ?1",
            [file_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("file and session")
    }

    #[test]
    fn planned_marking_leaves_rewritten_transcripts_alone() {
        let home = PassHome::new();
        let root = home.default_root();
        home.write(&path_in(&root, SHRUNK), CONTENT);
        home.write(&path_in(&root, BACK), CONTENT);
        let mut conn = indexed_db(&[]);
        let accepted = home.accepted(None);
        let gate = home.gate(&accepted, None);
        let registered = register_sources(&mut conn, accepted, NOW).expect("registered");
        let source_id = registered.roots[0].source_id;
        let removed = add_row(&conn, source_id, REMOVED, (None, 0, "ok"));
        let shrunk = add_row(&conn, source_id, SHRUNK, (None, READ_PAST, "ok"));
        let back = add_row(&conn, source_id, BACK, (Some(OTHER_KEY), 0, "gone"));
        let planned = plan(&gate, &conn, &registered.roots).expect("planned");
        assert_eq!(planned.gone, [removed]);
        assert_eq!(planned.revive_unread, [back]);
        let rewritten =
            BTreeMap::from([(RewriteReason::KeyChanged, 1), (RewriteReason::Shrunk, 1)]);
        assert_eq!(planned.counts.rewritten, rewritten);
        let shrunk_row = |conn: &Connection| {
            table(conn, FILE_ROWS_SQL)
                .into_iter()
                .find(|row| row.starts_with(&format!("{shrunk} ")))
        };
        let (shrunk_before, messages) = (shrunk_row(&conn), table(&conn, MESSAGE_ROWS_SQL));
        let marked = mark_files(&mut conn, &planned.gone, &planned.revive_unread).expect("marked");
        assert_eq!(marked, Marked { gone: 1, back: 1 });
        assert_eq!(row_of(&conn, removed), ("gone".to_owned(), 1));
        assert_eq!(row_of(&conn, shrunk), ("ok".to_owned(), 0));
        assert_eq!(row_of(&conn, back), ("pending".to_owned(), 0));
        assert!(shrunk_before.is_some());
        assert_eq!(shrunk_row(&conn), shrunk_before);
        assert_eq!(table(&conn, MESSAGE_ROWS_SQL), messages);
    }
}
