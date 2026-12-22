//! Tests of an indexing pass. On every platform: the types a pass hands out. On Unix:
//! whole passes over synthetic transcripts in a temporary home directory, through
//! the real gate and reader, into a migrated database in memory that enforces foreign
//! keys, or into an index database on disk.

use super::Indexer;
use crate::index::write::{FileCounts, PassProgress, PassReport, RewriteCounts, WriteError};

/// Fails to compile unless `T` may move to another thread.
fn send<T: Send>() {}

/// Fails to compile unless `T` may move to and be shared between threads.
fn send_and_sync<T: Send + Sync>() {}

#[test]
fn pass_types_are_send() {
    send::<Indexer<'static>>();
    send_and_sync::<PassReport>();
    send_and_sync::<PassProgress>();
    send_and_sync::<FileCounts>();
    send_and_sync::<RewriteCounts>();
    send_and_sync::<WriteError>();
}

#[cfg(unix)]
mod on_disk {
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::symlink;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::{Duration, Instant, UNIX_EPOCH};

    use rusqlite::Connection;
    use serde_json::json;

    use crate::index::db::IndexDb;
    use crate::index::hash::xxh3;
    use crate::index::scan::tests::PassHome;
    use crate::index::scan::{DiscoveryCounts, RewriteReason, ScanCounts};
    use crate::index::write::batch::{BatchLimits, unix_now_ms};
    use crate::index::write::pass::Indexer;
    use crate::index::write::tests::{
        PARSE_ERROR_ROWS_SQL, VERSIONS_SQL, count, count_commits, dump_but_versions, empty_db,
        full_dump, refuse_commits_from, table,
    };
    use crate::index::write::{FileCounts, PassProgress, PassReport, RewriteCounts, WriteError};
    use crate::safefs::DEFAULT_MAX_FILE_BYTES;
    use crate::testutil::set_mode;
    use crate::transcript::{PARSER_VERSION, ParseCounters};

    /// The time every test pass reads from its clock.
    const NOW: i64 = 1_767_369_600_000;
    /// Modification times are this many seconds past the Unix epoch, plus an age:
    /// 2026-01-01T00:00:00Z. A larger age is a newer file.
    const BASE_SECS: u64 = 1_767_225_600;
    /// 2026-01-02T03:04:00Z and 2026-01-02T03:05:00Z in Unix milliseconds: the user
    /// and assistant lines of [`conversation`] are that many seconds later.
    const USER_TS: i64 = 1_767_323_040_000;
    const ASSISTANT_TS: i64 = 1_767_323_100_000;
    const MS_PER_SECOND: i64 = 1000;
    /// Limits that no write reaches: each transcript is written in one transaction.
    const ONE_BATCH: BatchLimits = BatchLimits {
        lines: u64::MAX,
        bytes: u64::MAX,
        age: Duration::MAX,
    };
    /// Limits that every piece reaches: a transaction commits after each piece the
    /// reader hands out, and the end of a file read to its end commits on its own.
    const EACH_PIECE: BatchLimits = BatchLimits {
        lines: 1,
        bytes: u64::MAX,
        age: Duration::MAX,
    };
    /// Most bytes the reader reads at once: a file longer than this is handed out in
    /// more than one piece.
    const READ_BLOCK: usize = 1 << 20;
    /// Bytes at the start of a file whose hash is its head hash, and before a resume
    /// point whose hash is its anchor.
    const HASH_WINDOW: usize = 4096;
    /// Project directories, and the working directories of their sessions.
    const ALPHA: &str = "-work-alpha";
    const ALPHA_CWD: &str = "/work/alpha";
    const BETA: &str = "-work-beta";
    const BETA_CWD: &str = "/work/beta";
    const MODEL: &str = "model-x";
    const VERSION: &str = "2.1.0";
    const CANARY: &str = "canary-5d1e-secret-value";
    /// Every column of the sources.
    const SOURCE_ROWS_SQL: &str =
        "SELECT id, root_path, origin, enabled, added_at, last_scan_at FROM sources ORDER BY id";
    /// The file and the flag of each session.
    const SESSION_FLAGS_SQL: &str =
        "SELECT session_uuid, file_id, source_gone FROM sessions ORDER BY id";
    const STATUS_ROWS_SQL: &str = "SELECT rel_path, status FROM files ORDER BY id";
    const LAST_SCANS_SQL: &str = "SELECT last_scan_at FROM sources ORDER BY id";
    const TITLES_SQL: &str = "SELECT title, title_source FROM sessions ORDER BY id";

    /// A home directory whose two roots, the default one and the one of older
    /// versions, hold only the transcripts that a test puts there, and a directory
    /// outside both roots to move transcripts to.
    struct Tree {
        home: PassHome,
        stash: PathBuf,
    }

    impl Tree {
        fn new() -> Self {
            let home = PassHome::new();
            for root in [home.default_root(), home.legacy_root()] {
                remove_transcripts(&root);
            }
            let stash = home
                .default_root()
                .parent()
                .expect("the home directory")
                .join("stash");
            fs::create_dir_all(&stash).expect("stash directory");
            Self { home, stash }
        }

        /// The transcript of the session numbered `session` in `project` of the
        /// default root.
        fn default_file(&self, project: &str, session: u32) -> PathBuf {
            transcript_in(&self.home.default_root(), project, session)
        }

        /// The transcript of the session numbered `session` in `project` of the root
        /// of older versions.
        fn legacy_file(&self, project: &str, session: u32) -> PathBuf {
            transcript_in(&self.home.legacy_root(), project, session)
        }

        /// Writes `text` to the file at `path`, modified `age` seconds past the base.
        fn put(&self, path: &Path, text: &str, age: u64) {
            self.home.write(path, text.as_bytes());
            set_age(path, age);
        }

        /// A path outside both roots.
        fn stashed(&self, name: &str) -> PathBuf {
            self.stash.join(name)
        }
    }

    /// Removes every transcript of the projects of `root`, keeping the directories.
    fn remove_transcripts(root: &Path) {
        let projects = fs::read_dir(root.join("projects")).expect("transcript directory");
        for project in projects {
            let files = fs::read_dir(project.expect("project").path()).expect("project");
            for file in files {
                fs::remove_file(file.expect("transcript").path()).expect("removed");
            }
        }
    }

    fn session_id(session: u32) -> String {
        format!("{session:08x}-0000-4000-8000-000000000000")
    }

    fn transcript_in(root: &Path, project: &str, session: u32) -> PathBuf {
        root.join("projects")
            .join(project)
            .join(format!("{}.jsonl", session_id(session)))
    }

    fn rel_path(project: &str, session: u32) -> String {
        format!("projects/{project}/{}.jsonl", session_id(session))
    }

    fn set_age(path: &Path, age: u64) {
        let file = fs::File::options()
            .write(true)
            .open(path)
            .expect("transcript");
        file.set_modified(UNIX_EPOCH + Duration::from_secs(BASE_SECS + age))
            .expect("modification time");
    }

    /// Adds `text` to the end of the file at `path`, modified `age` seconds past the
    /// base.
    fn append(path: &Path, text: &str, age: u64) {
        let mut file = fs::File::options()
            .append(true)
            .open(path)
            .expect("transcript");
        file.write_all(text.as_bytes()).expect("appended");
        set_age(path, age);
    }

    /// Writes `byte` in place of the first byte of the file at `path`.
    fn overwrite_first_byte(path: &Path, byte: u8) {
        let mut file = fs::File::options()
            .write(true)
            .open(path)
            .expect("transcript");
        file.write_all(&[byte]).expect("overwritten");
    }

    /// Cuts the file at `path` to `len` bytes.
    fn truncate(path: &Path, len: u64) {
        fs::File::options()
            .write(true)
            .open(path)
            .expect("transcript")
            .set_len(len)
            .expect("cut");
    }

    /// `lines`, each ended by a line feed.
    fn text_of(lines: &[String]) -> String {
        lines.iter().map(|line| format!("{line}\n")).collect()
    }

    fn user(cwd: &str, ts: &str) -> String {
        json!({"type": "user", "cwd": cwd, "timestamp": ts,
               "message": {"content": [{"type": "text", "text": "hello"}]}})
        .to_string()
    }

    fn assistant(ts: &str) -> String {
        json!({"type": "assistant", "timestamp": ts, "message": {"id": "m-1", "model": MODEL,
               "content": [{"type": "text", "text": "hi"}, {"type": "text", "text": "there"}]}})
        .to_string()
    }

    fn versioned_user(text: &str) -> String {
        json!({"type": "user", "version": VERSION, "message": {"content": text}}).to_string()
    }

    fn ai_title(text: &str) -> String {
        json!({"type": "ai-title", "aiTitle": text}).to_string()
    }

    fn custom_title(text: &str) -> String {
        json!({"type": "custom-title", "customTitle": text}).to_string()
    }

    fn unread_line() -> String {
        json!({"type": "file-history-snapshot"}).to_string()
    }

    /// A user line and an assistant line with two blocks, `second` seconds past
    /// [`USER_TS`] and [`ASSISTANT_TS`], a generated title, a line of a type that is
    /// not read and an empty line: three message rows, the title one of them with its
    /// text as its block, and four blocks.
    fn conversation(cwd: &str, second: u32, title: &str) -> String {
        let lines = [
            user(cwd, &format!("2026-01-02T03:04:{second:02}Z")),
            assistant(&format!("2026-01-02T03:05:{second:02}Z")),
            ai_title(title),
            unread_line(),
            String::new(),
        ];
        text_of(&lines)
    }

    /// A transcript of more than one piece: a line that names [`VERSION`] and a
    /// filler line that end exactly at [`READ_BLOCK`], then a line that is not JSON
    /// and another versioned line. Read in one go, the bad line takes the version.
    fn long_transcript() -> String {
        let first = format!("{}\n", versioned_user("start"));
        let empty_filler = format!("{}\n", versioned_user(""));
        let filler = versioned_user(&"y".repeat(READ_BLOCK - first.len() - empty_filler.len()));
        let text = format!("{first}{filler}\n");
        assert_eq!(text.len(), READ_BLOCK);
        format!("{text}oops\n{}\n", versioned_user("end"))
    }

    fn fixed_clock() -> i64 {
        NOW
    }

    /// Runs a pass over the roots of `tree` as resolved now, through a gate that
    /// refuses files larger than `max_file_bytes`.
    fn run_gated(
        tree: &Tree,
        conn: &mut Connection,
        (limits, max_file_bytes): (BatchLimits, u64),
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(&PassProgress),
    ) -> Result<PassReport, WriteError> {
        let roots = tree.home.accepted(None);
        let gate = tree
            .home
            .gate(&roots, None)
            .with_max_file_bytes(max_file_bytes);
        Indexer::with(conn, &gate, limits, fixed_clock).run(roots, cancel, progress)
    }

    fn run(
        tree: &Tree,
        conn: &mut Connection,
        limits: BatchLimits,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(&PassProgress),
    ) -> Result<PassReport, WriteError> {
        let gated = (limits, DEFAULT_MAX_FILE_BYTES);
        run_gated(tree, conn, gated, cancel, progress)
    }

    /// Runs a pass that writes each transcript in one transaction, uncancelled.
    fn run_whole(tree: &Tree, conn: &mut Connection) -> PassReport {
        run(tree, conn, ONE_BATCH, &AtomicBool::new(false), &mut |_| {}).expect("a pass")
    }

    /// Runs a pass that commits after each piece, uncancelled.
    fn run_pieces(tree: &Tree, conn: &mut Connection) -> PassReport {
        run(tree, conn, EACH_PIECE, &AtomicBool::new(false), &mut |_| {}).expect("a pass")
    }

    /// Every table that a pass fills but the versions of the parse errors: those of
    /// [`dump_but_versions`], then the sources and the flags of the sessions.
    fn pass_dump(conn: &Connection) -> Vec<Vec<String>> {
        let mut tables = dump_but_versions(conn);
        tables.push(table(conn, SOURCE_ROWS_SQL));
        tables.push(table(conn, SESSION_FLAGS_SQL));
        tables
    }

    /// The tables of a [`pass_dump`] that [`dump_but_versions`] holds.
    fn writer_tables(dump: &[Vec<String>]) -> Vec<Vec<String>> {
        dump[..dump.len() - 2].to_vec()
    }

    fn statuses(conn: &Connection) -> Vec<String> {
        table(conn, STATUS_ROWS_SQL)
    }

    fn status_of(conn: &Connection, rel_path: &str) -> String {
        conn.query_row(
            "SELECT status FROM files WHERE rel_path = ?1",
            [rel_path],
            |row| row.get(0),
        )
        .expect("a file row")
    }

    fn rows_of(conn: &Connection, rel_path: &str) -> i64 {
        conn.query_row(
            "SELECT count(*) FROM files WHERE rel_path = ?1",
            [rel_path],
            |row| row.get(0),
        )
        .expect("count")
    }

    /// The id of the file row of `rel_path`, and the flag of its session.
    fn row_and_flag(conn: &Connection, rel_path: &str) -> (i64, i64) {
        conn.query_row(
            "SELECT f.id, s.source_gone FROM files f JOIN sessions s ON s.file_id = f.id \
             WHERE f.rel_path = ?1",
            [rel_path],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("a file row and its session")
    }

    fn messages_of(conn: &Connection, rel_path: &str) -> i64 {
        conn.query_row(
            "SELECT count(*) FROM messages m JOIN files f ON f.id = m.file_id \
             WHERE f.rel_path = ?1",
            [rel_path],
            |row| row.get(0),
        )
        .expect("count")
    }

    fn real(path: &Path) -> String {
        path.to_str().expect("a text path").to_owned()
    }

    fn bytes(text: &str) -> u64 {
        u64::try_from(text.len()).expect("a length")
    }

    /// Two transcripts in the default root and one in the root of older versions,
    /// newest first: sessions 1, 2 and 3. Returns their bytes.
    fn three_conversations(tree: &Tree) -> u64 {
        let texts = [
            (
                tree.default_file(ALPHA, 1),
                conversation(ALPHA_CWD, 1, "Title 1"),
                30,
            ),
            (
                tree.default_file(ALPHA, 2),
                conversation(ALPHA_CWD, 2, "Title 2"),
                20,
            ),
            (
                tree.legacy_file(BETA, 3),
                conversation(BETA_CWD, 3, "Title 3"),
                10,
            ),
        ];
        texts
            .iter()
            .map(|(path, text, age)| {
                tree.put(path, text, *age);
                bytes(text)
            })
            .sum()
    }

    /// The report of the first pass over [`three_conversations`] of `bytes` bytes.
    fn three_conversations_read(bytes: u64) -> PassReport {
        PassReport {
            files: FileCounts {
                read_to_end: 3,
                ..FileCounts::default()
            },
            lines: ParseCounters {
                read: 9,
                unread: 3,
                blank: 3,
                ..ParseCounters::default()
            },
            messages: 9,
            blocks: 12,
            bytes_read: bytes,
            lines_read: 15,
            commits: 3,
            ..PassReport::default()
        }
    }

    /// The row of session `n` of [`three_conversations`] in the working directory
    /// `cwd`, as [`indexes_a_synthetic_tree_into_the_expected_rows`] reads it.
    fn conversation_session(n: u32, cwd: &str) -> String {
        let second = i64::from(n) * MS_PER_SECOND;
        format!(
            "'{}' 'Title {n}' 'ai' {} {} '{cwd}' 0",
            session_id(n),
            USER_TS + second,
            ASSISTANT_TS + second
        )
    }

    #[test]
    fn indexes_a_synthetic_tree_into_the_expected_rows() {
        let tree = Tree::new();
        let bytes = three_conversations(&tree);
        let mut conn = empty_db();
        let report = run_whole(&tree, &mut conn);
        assert_eq!(report, three_conversations_read(bytes));
        assert_eq!(
            table(
                &conn,
                "SELECT root_path, origin, added_at, last_scan_at FROM sources"
            ),
            [
                format!(
                    "'{}' 'default' {NOW} {NOW}",
                    real(&tree.home.default_root())
                ),
                format!(
                    "'{}' 'xdg_legacy' {NOW} {NOW}",
                    real(&tree.home.legacy_root())
                ),
            ]
        );
        assert_eq!(
            statuses(&conn),
            [
                format!("'{}' 'ok'", rel_path(ALPHA, 1)),
                format!("'{}' 'ok'", rel_path(ALPHA, 2)),
                format!("'{}' 'ok'", rel_path(BETA, 3)),
            ]
        );
        let sessions = "SELECT s.session_uuid, s.title, s.title_source, s.first_ts, \
                        s.last_ts, p.cwd, s.source_gone FROM sessions s \
                        JOIN projects p ON p.id = s.project_id ORDER BY s.id";
        assert_eq!(
            table(&conn, sessions),
            [
                conversation_session(1, ALPHA_CWD),
                conversation_session(2, ALPHA_CWD),
                conversation_session(3, BETA_CWD)
            ]
        );
        assert_eq!(
            table(&conn, "SELECT cwd, display_name FROM projects ORDER BY id"),
            ["'/work/alpha' 'alpha'", "'/work/beta' 'beta'"]
        );
        assert_eq!(table(&conn, "SELECT raw_name FROM models"), ["'model-x'"]);
        let rows = (count(&conn, "messages"), count(&conn, "content_blocks"));
        assert_eq!(rows, (9, 12));
        assert!(table(&conn, "PRAGMA foreign_key_check").is_empty());
        assert_eq!(table(&conn, "PRAGMA integrity_check"), ["'ok'"]);
        let first = full_dump(&conn);
        let again = run_whole(&tree, &mut conn);
        let plan = ScanCounts {
            unchanged: 3,
            ..ScanCounts::default()
        };
        assert_eq!(
            again,
            PassReport {
                plan,
                ..PassReport::default()
            }
        );
        assert_eq!(full_dump(&conn), first);
    }

    #[test]
    fn indexes_into_an_index_database_on_disk() {
        let tree = Tree::new();
        let bytes = three_conversations(&tree);
        let data = tempfile::tempdir().expect("data directory");
        let mut db = IndexDb::open(data.path()).expect("the index");
        let mut writer = db.take_writer().expect("the writer");
        let conn = writer.connection();
        let report = run_whole(&tree, conn);
        assert_eq!(report, three_conversations_read(bytes));
        let counts = ["sources", "files", "sessions", "messages", "content_blocks"]
            .map(|name| count(conn, name));
        assert_eq!(counts, [2, 3, 3, 9, 12]);
        assert!(table(conn, "PRAGMA foreign_key_check").is_empty());
    }

    #[test]
    fn interim_commit_writes_no_size_or_time() {
        let tree = Tree::new();
        let line = format!("{}\n", user(ALPHA_CWD, "2026-01-02T03:04:05Z"));
        assert!(line.len() < HASH_WINDOW);
        let path = tree.default_file(ALPHA, 1);
        tree.put(&path, &format!("{line}{{\"type\":\"us"), 10);
        let mut conn = empty_db();
        let cancel = AtomicBool::new(false);
        let mut told = 0;
        let report = run(&tree, &mut conn, EACH_PIECE, &cancel, &mut |_| {
            told += 1;
            // The first notice comes after the plan; the second, after the first commit.
            if told == 2 {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .expect("a pass");
        assert!(report.cancelled);
        assert_eq!(report.files.left_partial, 1);
        let rows = "SELECT status, size, mtime_ns, indexed_offset, indexed_lines, anchor_hash, \
                    head_hash FROM files";
        let hash = xxh3(line.as_bytes());
        assert_eq!(
            table(&conn, rows),
            [format!(
                "'partial' NULL NULL {} 1 {hash} {hash}",
                line.len()
            )]
        );
        assert_eq!(table(&conn, LAST_SCANS_SQL), ["NULL", "NULL"]);
    }

    #[test]
    fn small_file_resumes_across_three_passes() {
        let tree = Tree::new();
        let path = tree.default_file(ALPHA, 1);
        let parts = [
            text_of(&[user(ALPHA_CWD, "2026-01-02T03:04:01Z"), ai_title("a")]),
            text_of(&["oops".to_owned(), user(ALPHA_CWD, "2026-01-02T03:04:02Z")]),
            text_of(&[assistant("2026-01-02T03:04:03Z")]),
        ];
        let mut conn = empty_db();
        let mut written = String::new();
        for (age, part) in (1..).zip(&parts) {
            if written.is_empty() {
                tree.put(&path, part, age);
            } else {
                append(&path, part, age);
            }
            written.push_str(part);
            let mut told = Vec::new();
            let never = AtomicBool::new(false);
            let report = run(&tree, &mut conn, EACH_PIECE, &never, &mut |now| {
                told.push(*now)
            })
            .expect("a pass");
            // The plan counts the bytes from where the last pass stopped.
            assert_eq!(told[0].bytes_total, bytes(part), "{age}");
            assert_eq!(report.bytes_read, bytes(part), "{age}");
            assert_eq!(report.files.rewritten, RewriteCounts::default(), "{age}");
            assert_eq!(report.files.read_to_end, 1, "{age}");
            assert_eq!(report.bad_lines, u64::from(age == 2), "{age}");
        }
        assert!(written.len() < HASH_WINDOW);
        let lines = "SELECT line_no, byte_offset FROM messages ORDER BY byte_offset";
        let second = parts[0].find('\n').expect("a line feed") + 1;
        let fourth = parts[0].len() + "oops\n".len();
        let fifth = parts[0].len() + parts[1].len();
        assert_eq!(
            table(&conn, lines),
            [
                "1 0".to_owned(),
                format!("2 {second}"),
                format!("4 {fourth}"),
                format!("5 {fifth}")
            ]
        );
        let file = "SELECT status, size, indexed_offset, indexed_lines, bad_lines FROM files";
        assert_eq!(
            table(&conn, file),
            [format!("'ok' {0} {0} 5 1", written.len())]
        );
        assert_eq!(count(&conn, "parse_errors"), 1);
    }

    /// Sessions 1 and 2 in the default root, then the longer session 3 in the root of
    /// older versions, newest first. Written a piece at a time, a pass commits the
    /// sources, two transactions for each of sessions 1 and 2, three for session 3,
    /// whose bad line is in its second piece, and the end of the scan.
    fn resumable_tree() -> Tree {
        let tree = Tree::new();
        let short = |second: u32| {
            text_of(&[
                user(ALPHA_CWD, "2026-01-02T03:04:05Z"),
                assistant(&format!("2026-01-02T03:04:{second:02}Z")),
            ])
        };
        tree.put(&tree.default_file(ALPHA, 1), &short(6), 30);
        tree.put(&tree.default_file(ALPHA, 2), &short(7), 20);
        tree.put(&tree.legacy_file(BETA, 3), &long_transcript(), 10);
        tree
    }

    /// Commits of an uncancelled pass over [`resumable_tree`] that commits after each
    /// piece.
    const RESUMABLE_COMMITS: usize = 9;
    /// The status of each file row after a pass over [`resumable_tree`] cancelled
    /// once the database committed as many transactions as the place in this list,
    /// from 1, up to the last commit after which a cancel still stops the pass.
    const CANCELLED_AT: [&[&str]; 7] = [
        &[],
        &["partial"],
        &["ok"],
        &["ok", "partial"],
        &["ok", "ok"],
        &["ok", "ok", "partial"],
        &["ok", "ok", "partial"],
    ];
    /// The commit after which session 3 stays partly read before its bad line.
    const BEFORE_THE_BAD_LINE: usize = 6;

    /// The only parse error of [`resumable_tree`], with `version` as stored.
    fn bad_line_version(version: &str) -> Vec<String> {
        vec![format!("{READ_BLOCK} {version}")]
    }

    /// The tables and the versions of the parse errors after an uncancelled pass over
    /// `tree` that commits after each piece.
    fn uninterrupted(tree: &Tree) -> (Vec<Vec<String>>, Vec<String>) {
        let mut conn = empty_db();
        let commits = count_commits(&mut conn, false);
        run_pieces(tree, &mut conn);
        assert_eq!(commits.load(Ordering::SeqCst), RESUMABLE_COMMITS);
        (pass_dump(&conn), table(&conn, VERSIONS_SQL))
    }

    /// A pass over `tree` that commits after each piece, cancelled once the database
    /// committed `commits` transactions; no transaction commits after that.
    fn cancelled_at(tree: &Tree, commits: usize) -> (Connection, PassReport) {
        let mut conn = empty_db();
        let counted = count_commits(&mut conn, false);
        let cancel = AtomicBool::new(false);
        let report = run(tree, &mut conn, EACH_PIECE, &cancel, &mut |_| {
            if counted.load(Ordering::SeqCst) >= commits {
                cancel.store(true, Ordering::Relaxed);
            }
        })
        .expect("a pass");
        assert_eq!(counted.load(Ordering::SeqCst), commits, "{commits}");
        (conn, report)
    }

    #[test]
    fn cancelled_pass_resumes_to_the_same_rows() {
        let tree = resumable_tree();
        let (whole, versions) = uninterrupted(&tree);
        assert_eq!(versions, bad_line_version(&format!("'{VERSION}'")));
        for (commits, expected) in (1..).zip(CANCELLED_AT) {
            let (mut conn, report) = cancelled_at(&tree, commits);
            assert!(report.cancelled, "{commits}");
            let expected: Vec<String> = expected.iter().map(|s| format!("'{s}'")).collect();
            let kept = table(&conn, "SELECT status FROM files ORDER BY id");
            assert_eq!(kept, expected, "{commits}");
            let partly = u64::from(expected.last().is_some_and(|s| s == "'partial'"));
            assert_eq!(report.files.left_partial, partly, "{commits}");
            assert_eq!(table(&conn, LAST_SCANS_SQL), ["NULL", "NULL"], "{commits}");
            let resumed = run_pieces(&tree, &mut conn);
            assert!(!resumed.cancelled, "{commits}");
            assert_eq!(pass_dump(&conn), whole, "{commits}");
            // A read resumed before the bad line gives it no version: the line that
            // names one is before the resume point.
            let version = if commits == BEFORE_THE_BAD_LINE {
                "NULL".to_owned()
            } else {
                format!("'{VERSION}'")
            };
            let stored = table(&conn, VERSIONS_SQL);
            assert_eq!(stored, bad_line_version(&version), "{commits}");
        }
    }

    #[test]
    fn lost_commit_leaves_rows_and_cursor_together() {
        let tree = resumable_tree();
        let (whole, _) = uninterrupted(&tree);
        for lost in 1..=RESUMABLE_COMMITS {
            let mut conn = empty_db();
            let counted = refuse_commits_from(&mut conn, lost);
            let result = run(
                &tree,
                &mut conn,
                EACH_PIECE,
                &AtomicBool::new(false),
                &mut |_| {},
            );
            assert!(matches!(result, Err(WriteError::Database(_))), "{lost}");
            assert_eq!(counted.load(Ordering::SeqCst), lost, "{lost}");
            match lost {
                1 => assert_eq!(count(&conn, "sources"), 0),
                RESUMABLE_COMMITS => {
                    assert_eq!(dump_but_versions(&conn), writer_tables(&whole));
                    assert_eq!(table(&conn, LAST_SCANS_SQL), ["NULL", "NULL"]);
                }
                _ => {
                    let (before, _) = cancelled_at(&tree, lost - 1);
                    assert_eq!(pass_dump(&conn), pass_dump(&before), "{lost}");
                }
            }
            count_commits(&mut conn, false);
            run_pieces(&tree, &mut conn);
            assert_eq!(pass_dump(&conn), whole, "{lost}");
            let version = if lost == BEFORE_THE_BAD_LINE + 1 {
                "NULL".to_owned()
            } else {
                format!("'{VERSION}'")
            };
            let stored = table(&conn, VERSIONS_SQL);
            assert_eq!(stored, bad_line_version(&version), "{lost}");
        }
    }

    #[test]
    fn title_prefers_custom_then_last_ai() {
        let tree = Tree::new();
        let path = tree.default_file(ALPHA, 1);
        let first = text_of(&[
            user(ALPHA_CWD, "2026-01-02T03:04:05Z"),
            ai_title("first"),
            ai_title("second"),
        ]);
        let rest = text_of(&[custom_title("mine"), ai_title("third")]);
        tree.put(&path, &first, 1);
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        assert_eq!(table(&conn, TITLES_SQL), ["'second' 'ai'"]);
        append(&path, &rest, 2);
        run_whole(&tree, &mut conn);
        assert_eq!(table(&conn, TITLES_SQL), ["'mine' 'custom'"]);
        // A later pass that reads generated titles only keeps the custom one.
        append(&path, &text_of(&[ai_title("fourth")]), 3);
        run_whole(&tree, &mut conn);
        assert_eq!(table(&conn, TITLES_SQL), ["'mine' 'custom'"]);
        let mut in_one_go = empty_db();
        run_whole(&tree, &mut in_one_go);
        assert_eq!(table(&in_one_go, TITLES_SQL), ["'mine' 'custom'"]);
    }

    #[test]
    fn project_is_the_first_cwd_and_slugs_do_not_merge() {
        let tree = Tree::new();
        let slug = "-a-b-c";
        let first = text_of(&[
            user("/a/b-c", "2026-01-02T03:04:05Z"),
            user("/x", "2026-01-02T03:04:06Z"),
        ]);
        tree.put(&tree.default_file(slug, 1), &first, 2);
        let second = text_of(&[user("/a/b/c", "2026-01-02T03:04:07Z")]);
        tree.put(&tree.default_file(slug, 2), &second, 1);
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        assert_eq!(
            table(&conn, "SELECT cwd FROM projects ORDER BY id"),
            ["'/a/b-c'", "'/a/b/c'"]
        );
        let projects = "SELECT s.session_uuid, p.cwd FROM sessions s \
                        JOIN projects p ON p.id = s.project_id ORDER BY s.id";
        assert_eq!(
            table(&conn, projects),
            [
                format!("'{}' '/a/b-c'", session_id(1)),
                format!("'{}' '/a/b/c'", session_id(2))
            ]
        );
        // A later pass that reads another directory keeps the project.
        let later = text_of(&[user("/y", "2026-01-02T03:04:08Z")]);
        append(&tree.default_file(slug, 1), &later, 3);
        run_whole(&tree, &mut conn);
        let first = format!("'{}' '/a/b-c'", session_id(1));
        assert_eq!(table(&conn, projects)[0], first);
    }

    /// Each table of `conn` with each of its columns.
    fn columns(conn: &Connection) -> Vec<(String, String)> {
        let names = "SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name";
        let mut columns = Vec::new();
        for quoted in table(conn, names) {
            let name = quoted.trim_matches('\'').to_owned();
            let info = format!("SELECT name FROM pragma_table_info('{name}')");
            for column in table(conn, &info) {
                columns.push((name.clone(), column.trim_matches('\'').to_owned()));
            }
        }
        columns
    }

    /// Whether any value of any column of any table, read as text, holds `needle`.
    fn stored_anywhere(conn: &Connection, needle: &str) -> bool {
        columns(conn).iter().any(|(name, column)| {
            let sql = format!(
                "SELECT count(*) FROM \"{name}\" WHERE instr(CAST(\"{column}\" AS TEXT), ?1) > 0"
            );
            conn.query_row(&sql, [needle], |row| row.get::<_, i64>(0))
                .expect("count")
                > 0
        })
    }

    #[test]
    fn bad_line_goes_to_parse_errors_without_text() {
        let tree = Tree::new();
        let good = format!("{}\n", user(ALPHA_CWD, "2026-01-02T03:04:05Z"));
        let bad = format!("oops {CANARY}\n");
        tree.put(&tree.default_file(ALPHA, 1), &format!("{good}{bad}"), 1);
        let mut conn = empty_db();
        let report = run_whole(&tree, &mut conn);
        assert_eq!((report.bad_lines, report.parse_errors), (1, 1));
        let expected = format!(
            "'{}' {} 'syntax' 2 1 'invalid_json' NULL",
            rel_path(ALPHA, 1),
            good.len()
        );
        assert_eq!(table(&conn, PARSE_ERROR_ROWS_SQL), [expected]);
        assert_eq!(table(&conn, "SELECT bad_lines FROM files"), ["1"]);
        assert!(stored_anywhere(&conn, ALPHA_CWD));
        assert!(stored_anywhere(&conn, &rel_path(ALPHA, 1)));
        assert!(!stored_anywhere(&conn, CANARY));
    }

    #[test]
    fn last_scan_at_is_set_after_a_finished_pass_only() {
        let tree = resumable_tree();
        let mut finished = empty_db();
        run_pieces(&tree, &mut finished);
        let stamped = [NOW.to_string(), NOW.to_string()];
        assert_eq!(table(&finished, LAST_SCANS_SQL), stamped);
        for commits in 1..RESUMABLE_COMMITS - 1 {
            let (conn, _) = cancelled_at(&tree, commits);
            assert_eq!(table(&conn, LAST_SCANS_SQL), ["NULL", "NULL"], "{commits}");
        }
        // The last commit of the last transcript is lost: everything before it stays
        // committed, and nothing is stamped.
        let mut failed = empty_db();
        refuse_commits_from(&mut failed, RESUMABLE_COMMITS - 1);
        let result = run(
            &tree,
            &mut failed,
            EACH_PIECE,
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(matches!(result, Err(WriteError::Database(_))));
        assert_eq!(table(&failed, LAST_SCANS_SQL), ["NULL", "NULL"]);
        assert_eq!(count(&failed, "files"), 3);
    }

    #[test]
    fn listed_away_file_is_marked_gone_and_its_session_flagged() {
        let tree = Tree::new();
        three_conversations(&tree);
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        let away = rel_path(ALPHA, 2);
        let (file_id, _) = row_and_flag(&conn, &away);
        fs::remove_file(tree.default_file(ALPHA, 2)).expect("removed");
        let report = run_whole(&tree, &mut conn);
        let plan = ScanCounts {
            unchanged: 2,
            gone: 1,
            ..ScanCounts::default()
        };
        let files = FileCounts {
            marked_gone: 1,
            ..FileCounts::default()
        };
        let expected = PassReport {
            plan,
            files,
            ..PassReport::default()
        };
        assert_eq!(report, expected);
        assert_eq!(row_and_flag(&conn, &away), (file_id, 1));
        assert_eq!(status_of(&conn, &away), "gone");
        assert_eq!(messages_of(&conn, &away), 3);
        assert_eq!(row_and_flag(&conn, &rel_path(ALPHA, 1)).1, 0);
        let stamped = [NOW.to_string(), NOW.to_string()];
        assert_eq!(table(&conn, LAST_SCANS_SQL), stamped);
    }

    #[test]
    fn file_removed_before_opening_is_gone() {
        let tree = Tree::new();
        let newest = tree.default_file(ALPHA, 1);
        let known = tree.default_file(ALPHA, 2);
        let unknown = tree.default_file(ALPHA, 3);
        tree.put(&known, &conversation(ALPHA_CWD, 2, "Two"), 20);
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        append(&known, &text_of(&[ai_title("Later")]), 21);
        tree.put(&newest, &conversation(ALPHA_CWD, 1, "One"), 30);
        tree.put(&unknown, &conversation(ALPHA_CWD, 3, "Three"), 10);
        // Both are planned, then removed before they are opened.
        let report = run(
            &tree,
            &mut conn,
            ONE_BATCH,
            &AtomicBool::new(false),
            &mut |_| {
                for path in [&known, &unknown] {
                    if path.exists() {
                        fs::remove_file(path).expect("removed");
                    }
                }
            },
        )
        .expect("a pass");
        let files = FileCounts {
            read_to_end: 1,
            marked_gone: 1,
            vanished_before_reading: 1,
            ..FileCounts::default()
        };
        assert_eq!(report.files, files);
        let known = rel_path(ALPHA, 2);
        assert_eq!(status_of(&conn, &known), "gone");
        assert_eq!(row_and_flag(&conn, &known).1, 1);
        assert_eq!(messages_of(&conn, &known), 3);
        assert_eq!(rows_of(&conn, &rel_path(ALPHA, 3)), 0);
    }

    #[test]
    fn a_gone_row_counts_once() {
        let tree = Tree::new();
        let newest = tree.default_file(ALPHA, 1);
        let back = tree.default_file(ALPHA, 2);
        tree.put(&back, &conversation(ALPHA_CWD, 2, "Two"), 20);
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        let stashed = tree.stashed("two.jsonl");
        fs::rename(&back, &stashed).expect("moved away");
        let listed_away = run_whole(&tree, &mut conn);
        assert_eq!(listed_away.files.marked_gone, 1);
        // Back under its path, planned to be read again, then gone again before it is
        // opened: its row is gone already and counts once, as vanished.
        fs::rename(&stashed, &back).expect("moved back");
        tree.put(&newest, &conversation(ALPHA_CWD, 1, "One"), 30);
        let report = run(
            &tree,
            &mut conn,
            ONE_BATCH,
            &AtomicBool::new(false),
            &mut |_| {
                if back.exists() {
                    fs::remove_file(&back).expect("removed");
                }
            },
        )
        .expect("a pass");
        let files = FileCounts {
            read_to_end: 1,
            vanished_before_reading: 1,
            ..FileCounts::default()
        };
        assert_eq!(report.files, files);
        let rel = rel_path(ALPHA, 2);
        assert_eq!(status_of(&conn, &rel), "gone");
        assert_eq!(row_and_flag(&conn, &rel).1, 1);
    }

    /// A transcript of session 2 read in a first pass, then moved outside the roots
    /// and marked gone by a second pass. Returns the database, the transcript path,
    /// where it was moved to and the id of its row.
    fn gone_transcript(tree: &Tree) -> (Connection, PathBuf, PathBuf, i64) {
        let path = tree.default_file(ALPHA, 2);
        tree.put(&path, &conversation(ALPHA_CWD, 2, "Two"), 20);
        let mut conn = empty_db();
        run_whole(tree, &mut conn);
        let stashed = tree.stashed("two.jsonl");
        fs::rename(&path, &stashed).expect("moved away");
        run_whole(tree, &mut conn);
        let rel = rel_path(ALPHA, 2);
        let (file_id, flag) = row_and_flag(&conn, &rel);
        assert_eq!((status_of(&conn, &rel), flag), ("gone".to_owned(), 1));
        (conn, path, stashed, file_id)
    }

    #[test]
    fn gone_file_that_comes_back_is_revived() {
        let tree = Tree::new();
        let (mut conn, path, stashed, file_id) = gone_transcript(&tree);
        fs::rename(&stashed, &path).expect("moved back");
        let report = run_whole(&tree, &mut conn);
        let files = FileCounts {
            read_to_end: 1,
            revived: 1,
            ..FileCounts::default()
        };
        assert_eq!(report.files, files);
        let rel = rel_path(ALPHA, 2);
        assert_eq!(row_and_flag(&conn, &rel), (file_id, 0));
        assert_eq!(status_of(&conn, &rel), "ok");
        assert_eq!(messages_of(&conn, &rel), 3);
    }

    #[test]
    fn revived_file_that_cannot_be_read_is_pending() {
        let tree = Tree::new();
        let (mut conn, path, stashed, file_id) = gone_transcript(&tree);
        fs::rename(&stashed, &path).expect("moved back");
        let tiny = (ONE_BATCH, 1);
        let report = run_gated(&tree, &mut conn, tiny, &AtomicBool::new(false), &mut |_| {})
            .expect("a pass");
        let files = FileCounts {
            revived: 1,
            too_large: 1,
            ..FileCounts::default()
        };
        assert_eq!(report.files, files);
        let rel = rel_path(ALPHA, 2);
        assert_eq!(row_and_flag(&conn, &rel), (file_id, 0));
        assert_eq!(status_of(&conn, &rel), "pending");
        assert_eq!(messages_of(&conn, &rel), 3);
    }

    #[test]
    fn gone_row_back_as_another_file_is_pending() {
        let tree = Tree::new();
        let (mut conn, path, _, file_id) = gone_transcript(&tree);
        // The old file still exists outside the roots, so the new one is another.
        tree.put(&path, &conversation(ALPHA_CWD, 2, "Other"), 40);
        let report = run_whole(&tree, &mut conn);
        let plan = ScanCounts {
            rewritten: [(RewriteReason::KeyChanged, 1)].into(),
            ..ScanCounts::default()
        };
        let files = FileCounts {
            revived: 1,
            rewritten: RewriteCounts {
                key_changed: 1,
                ..RewriteCounts::default()
            },
            ..FileCounts::default()
        };
        let expected = PassReport {
            plan,
            files,
            ..PassReport::default()
        };
        assert_eq!(report, expected);
        let rel = rel_path(ALPHA, 2);
        assert_eq!(row_and_flag(&conn, &rel), (file_id, 0));
        assert_eq!(status_of(&conn, &rel), "pending");
        assert_eq!(table(&conn, TITLES_SQL), ["'Two' 'ai'"]);
    }

    /// Session 2 read in a first pass from `text`, then grown, so that the next pass
    /// reads on from where the first stopped, and session 1, newer, read before it.
    /// Returns the database and the transcript of session 2.
    fn grown_after_a_pass(tree: &Tree, text: &str) -> (Connection, PathBuf) {
        let grown = tree.default_file(ALPHA, 2);
        tree.put(&grown, text, 20);
        let mut conn = empty_db();
        run_whole(tree, &mut conn);
        append(&grown, &text_of(&[ai_title("Later")]), 21);
        let newest = tree.default_file(ALPHA, 1);
        tree.put(&newest, &conversation(ALPHA_CWD, 1, "One"), 30);
        (conn, grown)
    }

    /// Asserts that the row of session 2 kept its status, flag, messages and title,
    /// and that the pass counted nothing gone.
    fn kept_as_it_was(conn: &Connection, report: &PassReport) {
        let rel = rel_path(ALPHA, 2);
        assert_eq!(status_of(conn, &rel), "ok");
        assert_eq!(row_and_flag(conn, &rel).1, 0);
        assert_eq!(messages_of(conn, &rel), 3);
        assert_eq!(table(conn, TITLES_SQL)[0], "'Two' 'ai'");
        let gone = (
            report.files.marked_gone,
            report.files.vanished_before_reading,
        );
        assert_eq!(gone, (0, 0));
        let superseded = "SELECT count(*) FROM files WHERE status = 'superseded'";
        assert_eq!(table(conn, superseded), ["0"]);
    }

    /// Stores 0 as the parser version of every file row, the value of the rows indexed
    /// before versions were stored.
    fn clear_parser_versions(conn: &Connection) {
        conn.execute("UPDATE files SET parser_version = 0", [])
            .expect("versions");
    }

    fn parser_version_of(conn: &Connection, rel_path: &str) -> u32 {
        conn.query_row(
            "SELECT parser_version FROM files WHERE rel_path = ?1",
            [rel_path],
            |row| row.get(0),
        )
        .expect("a file row")
    }

    #[test]
    fn only_transcripts_first_read_by_a_pass_get_its_parser_version() {
        let tree = Tree::new();
        let (grown, left_alone, new) = (1, 2, 3);
        for session in [grown, left_alone] {
            let text = conversation(ALPHA_CWD, session, "Old");
            tree.put(&tree.default_file(ALPHA, session), &text, 10);
        }
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        for session in [grown, left_alone] {
            let stored = parser_version_of(&conn, &rel_path(ALPHA, session));
            assert_eq!(stored, PARSER_VERSION, "{session}");
        }
        clear_parser_versions(&conn);
        let more = text_of(&[ai_title("Later")]);
        append(&tree.default_file(ALPHA, grown), &more, 20);
        let text = conversation(ALPHA_CWD, new, "New");
        tree.put(&tree.default_file(ALPHA, new), &text, 30);
        let report = run_whole(&tree, &mut conn);
        assert_eq!((report.files.read_to_end, report.plan.unchanged), (2, 1));
        assert_eq!(messages_of(&conn, &rel_path(ALPHA, grown)), 4);
        let versions = [grown, left_alone, new]
            .map(|session| parser_version_of(&conn, &rel_path(ALPHA, session)));
        assert_eq!(versions, [0, 0, PARSER_VERSION]);
    }

    #[test]
    fn a_rewritten_transcript_keeps_the_parser_version_of_its_kept_rows() {
        let two = conversation(ALPHA_CWD, 2, "Two");
        let shrunk = RewriteCounts {
            shrunk: 1,
            ..RewriteCounts::default()
        };
        let changed_in_place = RewriteCounts {
            anchor_mismatch: 1,
            ..RewriteCounts::default()
        };
        for (cut, rewritten) in [(true, shrunk), (false, changed_in_place)] {
            let tree = Tree::new();
            let (mut conn, path) = grown_after_a_pass(&tree, &two);
            clear_parser_versions(&conn);
            if cut {
                truncate(&path, bytes(&two) - 1);
            } else {
                overwrite_first_byte(&path, b' ');
            }
            let report = run_whole(&tree, &mut conn);
            assert_eq!(report.files.rewritten, rewritten);
            kept_as_it_was(&conn, &report);
            assert_eq!(parser_version_of(&conn, &rel_path(ALPHA, 2)), 0);
        }
    }

    #[test]
    fn a_revived_transcript_keeps_its_parser_version_unless_nothing_of_it_was_read() {
        let tree = Tree::new();
        let (mut conn, path, stashed, file_id) = gone_transcript(&tree);
        clear_parser_versions(&conn);
        fs::rename(&stashed, &path).expect("moved back");
        append(&path, &text_of(&[ai_title("Later")]), 30);
        let report = run_whole(&tree, &mut conn);
        assert_eq!((report.files.revived, report.files.read_to_end), (1, 1));
        let rel = rel_path(ALPHA, 2);
        assert_eq!(row_and_flag(&conn, &rel), (file_id, 0));
        assert_eq!(messages_of(&conn, &rel), 4);
        assert_eq!(parser_version_of(&conn, &rel), 0);
        // Empty until it went away, so that no row of it came from another version.
        let empty = tree.default_file(BETA, 3);
        tree.put(&empty, "", 40);
        run_whole(&tree, &mut conn);
        let away = tree.stashed("three.jsonl");
        fs::rename(&empty, &away).expect("moved away");
        run_whole(&tree, &mut conn);
        clear_parser_versions(&conn);
        fs::rename(&away, &empty).expect("moved back");
        append(&empty, &conversation(BETA_CWD, 3, "Three"), 50);
        let report = run_whole(&tree, &mut conn);
        assert_eq!((report.files.revived, report.files.read_to_end), (1, 1));
        let rel = rel_path(BETA, 3);
        assert_eq!((rows_of(&conn, &rel), messages_of(&conn, &rel)), (1, 3));
        assert_eq!(parser_version_of(&conn, &rel), PARSER_VERSION);
    }

    #[test]
    fn refused_changed_and_rewritten_files_are_not_gone() {
        let two = conversation(ALPHA_CWD, 2, "Two");
        // Larger than the gate takes, as the newer transcript is too.
        let tree = Tree::new();
        let (mut conn, _) = grown_after_a_pass(&tree, &two);
        let tiny = (ONE_BATCH, 1);
        let report = run_gated(&tree, &mut conn, tiny, &AtomicBool::new(false), &mut |_| {})
            .expect("a pass");
        assert_eq!(report.files.too_large, 2);
        kept_as_it_was(&conn, &report);
        // Another file put under the path after it was listed.
        let tree = Tree::new();
        let (mut conn, grown) = grown_after_a_pass(&tree, &two);
        let other = tree.stashed("other.jsonl");
        tree.put(&other, &conversation(ALPHA_CWD, 2, "Other"), 50);
        let report = run(
            &tree,
            &mut conn,
            ONE_BATCH,
            &AtomicBool::new(false),
            &mut |_| {
                if other.exists() {
                    fs::rename(&other, &grown).expect("replaced");
                }
            },
        )
        .expect("a pass");
        assert_eq!((report.files.changed, report.files.read_to_end), (1, 1));
        kept_as_it_was(&conn, &report);
        // Its first byte changed in place after it was listed, outside the bytes
        // just before the resume point.
        let tree = Tree::new();
        let padding = text_of(&vec![unread_line(); 300]);
        let long = format!("{two}{padding}");
        assert!(long.len() > 2 * HASH_WINDOW);
        let (mut conn, grown) = grown_after_a_pass(&tree, &long);
        let report = run(
            &tree,
            &mut conn,
            ONE_BATCH,
            &AtomicBool::new(false),
            &mut |_| {
                overwrite_first_byte(&grown, b' ');
            },
        )
        .expect("a pass");
        let rewritten = RewriteCounts {
            head_mismatch: 1,
            ..RewriteCounts::default()
        };
        assert_eq!(report.files.rewritten, rewritten);
        assert_eq!(report.files.read_to_end, 1);
        kept_as_it_was(&conn, &report);
    }

    #[test]
    fn a_read_failure_mid_file_does_not_stop_the_pass() {
        let tree = Tree::new();
        let long = tree.default_file(ALPHA, 1);
        tree.put(&long, &long_transcript(), 30);
        let older = tree.default_file(ALPHA, 2);
        tree.put(&older, &conversation(ALPHA_CWD, 2, "Two"), 20);
        let mut conn = empty_db();
        let mut told = 0;
        let report = run(
            &tree,
            &mut conn,
            EACH_PIECE,
            &AtomicBool::new(false),
            &mut |_| {
                told += 1;
                // After the first commit of the long transcript, before its second piece.
                if told == 2 {
                    truncate(&long, 1);
                }
            },
        )
        .expect("a pass");
        let ends = (report.files.read_failed, report.files.read_to_end);
        assert_eq!(ends, (1, 1));
        assert!(!report.cancelled);
        assert_eq!(
            statuses(&conn),
            [
                format!("'{}' 'partial'", rel_path(ALPHA, 1)),
                format!("'{}' 'ok'", rel_path(ALPHA, 2))
            ]
        );
        let stamped = [NOW.to_string(), NOW.to_string()];
        assert_eq!(table(&conn, LAST_SCANS_SQL), stamped);
    }

    #[test]
    fn a_position_past_the_integer_range_does_not_stop_the_pass() {
        let tree = Tree::new();
        let (newest, older) = (tree.default_file(ALPHA, 1), tree.default_file(ALPHA, 2));
        tree.put(&newest, &conversation(ALPHA_CWD, 1, "One"), 20);
        tree.put(&older, &conversation(ALPHA_CWD, 2, "Two"), 10);
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        // The next line of the newest transcript gets a number past the integer range.
        let last_line = "UPDATE files SET indexed_lines = ?2 WHERE rel_path = ?1";
        conn.execute(last_line, rusqlite::params![rel_path(ALPHA, 1), i64::MAX])
            .expect("the last line number");
        let before = table(&conn, STATUS_ROWS_SQL);
        append(&newest, &text_of(&[ai_title("Later")]), 21);
        append(&older, &text_of(&[ai_title("Later")]), 11);
        conn.execute("UPDATE sources SET last_scan_at = NULL", [])
            .expect("unstamped");
        let report = run_whole(&tree, &mut conn);
        let ends = (report.files.out_of_range, report.files.read_to_end);
        assert_eq!((ends, report.cancelled), ((1, 1), false));
        assert_eq!(table(&conn, STATUS_ROWS_SQL), before);
        let titles = table(&conn, TITLES_SQL);
        assert_eq!(titles, ["'One' 'ai'", "'Later' 'ai'"]);
        let stamped = [NOW.to_string(), NOW.to_string()];
        assert_eq!(table(&conn, LAST_SCANS_SQL), stamped);
    }

    #[test]
    fn jobs_run_newest_first() {
        let tree = Tree::new();
        // Neither the order of the paths nor that of the roots is the order of time.
        let files = [
            (tree.default_file(ALPHA, 1), 10),
            (tree.legacy_file(BETA, 2), 30),
            (tree.default_file(ALPHA, 3), 20),
            (tree.legacy_file(BETA, 4), 40),
        ];
        for (path, age) in &files {
            tree.put(path, &conversation(ALPHA_CWD, 1, "T"), *age);
        }
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        let order = table(&conn, "SELECT rel_path FROM files ORDER BY id");
        let expected = [(BETA, 4), (BETA, 2), (ALPHA, 3), (ALPHA, 1)]
            .map(|(project, session)| format!("'{}'", rel_path(project, session)));
        assert_eq!(order, expected);
    }

    #[test]
    fn progress_counts_each_committed_piece() {
        let tree = Tree::new();
        let text = long_transcript();
        tree.put(&tree.default_file(ALPHA, 1), &text, 1);
        let total = bytes(&text);
        let block = u64::try_from(READ_BLOCK).expect("a length");
        let mut conn = empty_db();
        let mut told = Vec::new();
        let never = AtomicBool::new(false);
        run(&tree, &mut conn, EACH_PIECE, &never, &mut |now| {
            told.push(*now)
        })
        .expect("a pass");
        let at = |files_done, bytes_done, bad_lines| PassProgress {
            files_done,
            files_total: 1,
            bytes_done,
            bytes_total: total,
            bad_lines,
        };
        let expected = [
            at(0, 0, 0),
            at(0, block, 0),
            at(0, total, 1),
            at(0, total, 1),
            at(1, total, 1),
        ];
        assert_eq!(told, expected);
    }

    #[test]
    fn a_root_given_twice_is_left_out_of_the_pass() {
        let tree = Tree::new();
        three_conversations(&tree);
        let mut roots = tree.home.accepted(None);
        let gate = tree.home.gate(&roots, None);
        roots.extend(tree.home.accepted(None));
        let mut conn = empty_db();
        let never = AtomicBool::new(false);
        let report = Indexer::with(&mut conn, &gate, ONE_BATCH, fixed_clock)
            .run(roots, &never, &mut |_| {})
            .expect("a pass");
        assert_eq!(report.roots_left_out, 2);
        assert_eq!(report.files.read_to_end, 3);
        assert_eq!((count(&conn, "sources"), count(&conn, "files")), (2, 3));
    }

    #[test]
    fn progress_counts_up_to_the_planned_totals() {
        let tree = Tree::new();
        let newest = tree.default_file(ALPHA, 1);
        let older = tree.default_file(ALPHA, 2);
        let first = format!("{}oops\n", conversation(ALPHA_CWD, 1, "One"));
        let second = conversation(ALPHA_CWD, 2, "Two");
        tree.put(&newest, &first, 30);
        tree.put(&older, &second, 20);
        let (a, b) = (bytes(&first), bytes(&second));
        let mut conn = empty_db();
        let mut told = Vec::new();
        let report = run(
            &tree,
            &mut conn,
            EACH_PIECE,
            &AtomicBool::new(false),
            &mut |now| {
                told.push(*now);
                // The older transcript grows past what the plan counted for it.
                if told.len() == 2 {
                    append(&older, &text_of(&[ai_title("More")]), 25);
                }
            },
        )
        .expect("a pass");
        let at = |files_done, bytes_done, bad_lines| PassProgress {
            files_done,
            files_total: 2,
            bytes_done,
            bytes_total: a + b,
            bad_lines,
        };
        let expected = [
            at(0, 0, 0),
            at(0, a, 1),
            at(0, a, 1),
            at(1, a, 1),
            at(1, a + b, 1),
            at(1, a + b, 1),
            at(2, a + b, 1),
        ];
        assert_eq!(told, expected);
        assert!(report.bytes_read > a + b);
        assert_eq!(report.bad_lines, 1);
    }

    #[test]
    fn progress_totals_count_the_planned_transcripts_only() {
        let tree = Tree::new();
        let (grown, unchanged) = (tree.default_file(ALPHA, 2), tree.default_file(ALPHA, 3));
        tree.put(&grown, &conversation(ALPHA_CWD, 2, "Two"), 20);
        tree.put(&unchanged, &conversation(ALPHA_CWD, 3, "Three"), 10);
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        let more = text_of(&[ai_title("Later")]);
        append(&grown, &more, 21);
        let new = conversation(ALPHA_CWD, 1, "One");
        tree.put(&tree.default_file(ALPHA, 1), &new, 30);
        let mut told = Vec::new();
        let never = AtomicBool::new(false);
        let report = run(&tree, &mut conn, ONE_BATCH, &never, &mut |now| {
            told.push(*now)
        })
        .expect("a pass");
        assert_eq!(report.plan.unchanged, 1);
        let planned = bytes(&new) + bytes(&more);
        let first = PassProgress {
            files_total: 2,
            bytes_total: planned,
            ..PassProgress::default()
        };
        assert_eq!(told.first(), Some(&first));
        let last = PassProgress {
            files_done: 2,
            bytes_done: planned,
            ..first
        };
        assert_eq!(told.last(), Some(&last));
    }

    #[test]
    fn a_transcript_that_cannot_be_opened_is_done_with_too() {
        let tree = Tree::new();
        let large = format!(
            "{}{}",
            conversation(ALPHA_CWD, 1, "One"),
            text_of(&vec![unread_line(); 30])
        );
        let small = conversation(ALPHA_CWD, 2, "Two");
        assert!(small.len() < large.len());
        tree.put(&tree.default_file(ALPHA, 1), &large, 20);
        tree.put(&tree.default_file(ALPHA, 2), &small, 10);
        let (a, b) = (bytes(&large), bytes(&small));
        let mut conn = empty_db();
        let mut told = Vec::new();
        let never = AtomicBool::new(false);
        let gated = (ONE_BATCH, b);
        let report =
            run_gated(&tree, &mut conn, gated, &never, &mut |now| told.push(*now)).expect("a pass");
        assert_eq!((report.files.too_large, report.files.read_to_end), (1, 1));
        let at = |files_done, bytes_done| PassProgress {
            files_done,
            files_total: 2,
            bytes_done,
            bytes_total: a + b,
            bad_lines: 0,
        };
        let expected = [at(0, 0), at(1, a), at(1, a + b), at(2, a + b)];
        assert_eq!(told, expected);
    }

    #[test]
    fn a_cancel_before_the_pass_reads_nothing() {
        let tree = Tree::new();
        three_conversations(&tree);
        let mut conn = empty_db();
        let mut told = 0;
        let cancel = AtomicBool::new(true);
        let report = run(&tree, &mut conn, ONE_BATCH, &cancel, &mut |_| told += 1).expect("a pass");
        let expected = PassReport {
            cancelled: true,
            ..PassReport::default()
        };
        assert_eq!(report, expected);
        assert_eq!(told, 0);
        assert_eq!((count(&conn, "sources"), count(&conn, "files")), (2, 0));
        assert_eq!(table(&conn, LAST_SCANS_SQL), ["NULL", "NULL"]);
    }

    #[test]
    fn a_cancel_after_planning_still_marks_the_rows_and_reads_nothing() {
        let tree = Tree::new();
        let (mut conn, path, _, back_id) = gone_transcript(&tree);
        let away = tree.default_file(ALPHA, 3);
        tree.put(&away, &conversation(ALPHA_CWD, 3, "Three"), 10);
        run_whole(&tree, &mut conn);
        fs::remove_file(&away).expect("removed");
        // The old file still exists outside the roots, so the new one is another.
        tree.put(&path, &conversation(ALPHA_CWD, 2, "Other"), 40);
        tree.put(
            &tree.default_file(ALPHA, 1),
            &conversation(ALPHA_CWD, 1, "One"),
            50,
        );
        conn.execute("UPDATE sources SET last_scan_at = NULL", [])
            .expect("unstamped");
        let cancel = AtomicBool::new(false);
        let mut told = 0;
        let report = run(&tree, &mut conn, ONE_BATCH, &cancel, &mut |_| {
            told += 1;
            cancel.store(true, Ordering::Relaxed);
        })
        .expect("a pass");
        let files = FileCounts {
            marked_gone: 1,
            revived: 1,
            rewritten: RewriteCounts {
                key_changed: 1,
                ..RewriteCounts::default()
            },
            ..FileCounts::default()
        };
        assert_eq!((report.files, report.cancelled, told), (files, true, 1));
        let gone = rel_path(ALPHA, 3);
        assert_eq!(status_of(&conn, &gone), "gone");
        assert_eq!(row_and_flag(&conn, &gone).1, 1);
        assert_eq!(row_and_flag(&conn, &rel_path(ALPHA, 2)), (back_id, 0));
        assert_eq!(status_of(&conn, &rel_path(ALPHA, 2)), "pending");
        assert_eq!(rows_of(&conn, &rel_path(ALPHA, 1)), 0);
        assert_eq!(table(&conn, LAST_SCANS_SQL), ["NULL", "NULL"]);
    }

    /// Permissions that grant nobody access, and ones that give the owner all of it back.
    const NO_ACCESS: u32 = 0o000;
    const OWNER_ONLY: u32 = 0o700;

    /// Runs `pass` while the directories `dirs` grant nobody access, then gives their
    /// owner all of it back. `None` where permissions do not keep the owner out, as
    /// for a superuser.
    fn while_unreadable<T>(dirs: &[PathBuf], pass: impl FnOnce() -> T) -> Option<T> {
        for dir in dirs {
            set_mode(dir, NO_ACCESS);
        }
        let applies = dirs.iter().all(|dir| fs::read_dir(dir).is_err());
        let done = pass();
        for dir in dirs {
            set_mode(dir, OWNER_ONLY);
        }
        applies.then_some(done)
    }

    /// The directory of the file at `path`.
    fn dir_of(path: &Path) -> PathBuf {
        path.parent().expect("a directory").to_path_buf()
    }

    /// The report of a pass that left `unchanged` transcripts alone, read nothing,
    /// and did not list whole the transcript directories and project directories
    /// counted in `unlisted`.
    fn unlisted_report(unchanged: u64, (transcript_dirs, project_dirs): (u64, u64)) -> PassReport {
        let discovery = DiscoveryCounts {
            unlisted_transcript_dirs: transcript_dirs,
            unlisted_project_dirs: project_dirs,
            ..DiscoveryCounts::default()
        };
        let plan = ScanCounts {
            unchanged,
            discovery,
            ..ScanCounts::default()
        };
        PassReport {
            plan,
            ..PassReport::default()
        }
    }

    /// Clears the scan stamps of the sources, so that a pass shows whether it stamps
    /// them although every test pass reads the same time from its clock.
    const CLEAR_STAMPS_SQL: &str = "UPDATE sources SET last_scan_at = NULL";

    /// Clears the scan stamps of the sources, then runs `pass`. Returns its report and
    /// the [`pass_dump`] after it, which holds the stamps the pass wrote.
    fn unstamped_pass(
        conn: &mut Connection,
        pass: impl FnOnce(&mut Connection) -> PassReport,
    ) -> (PassReport, Vec<Vec<String>>) {
        conn.execute(CLEAR_STAMPS_SQL, []).expect("stamps cleared");
        let report = pass(conn);
        (report, pass_dump(conn))
    }

    #[test]
    fn an_unreadable_project_directory_counts_in_each_report_and_loses_no_row() {
        let tree = Tree::new();
        three_conversations(&tree);
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        let before = pass_dump(&conn);
        let alpha = [dir_of(&tree.default_file(ALPHA, 1))];
        let Some(passes) = while_unreadable(&alpha, || {
            [
                unstamped_pass(&mut conn, |conn| run_whole(&tree, conn)),
                unstamped_pass(&mut conn, |conn| run_whole(&tree, conn)),
            ]
        }) else {
            return;
        };
        // Neither of its transcripts is marked gone, and each pass stamps the sources
        // again.
        for (_, after) in &passes {
            assert_eq!(after, &before);
        }
        // Counted once in each pass, not once more in the second.
        let unlisted = unlisted_report(1, (0, 1));
        assert_eq!(
            passes.map(|(report, _)| report),
            [unlisted.clone(), unlisted]
        );
        assert_eq!(run_whole(&tree, &mut conn), unlisted_report(3, (0, 0)));
    }

    #[test]
    fn a_transcript_directory_not_listed_counts_once_for_its_root() {
        let tree = Tree::new();
        three_conversations(&tree);
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        let before = pass_dump(&conn);
        let legacy = tree.home.legacy_root().join("projects");
        let default = tree.home.default_root().join("projects");
        // The second root cannot be listed: unreadable, then not a directory.
        if let Some(report) = while_unreadable(std::slice::from_ref(&legacy), || {
            run_whole(&tree, &mut conn)
        }) {
            assert_eq!(report, unlisted_report(2, (1, 0)));
        }
        let moved = tree.stashed("projects");
        fs::rename(&legacy, &moved).expect("moved away");
        tree.put(&legacy, "", 0);
        assert_eq!(run_whole(&tree, &mut conn), unlisted_report(2, (1, 0)));
        // Neither root can be listed.
        if let Some(report) = while_unreadable(&[default], || run_whole(&tree, &mut conn)) {
            assert_eq!(report, unlisted_report(0, (2, 0)));
        }
        fs::remove_file(&legacy).expect("removed");
        fs::rename(&moved, &legacy).expect("moved back");
        assert_eq!(pass_dump(&conn), before);
        assert_eq!(run_whole(&tree, &mut conn), unlisted_report(3, (0, 0)));
    }

    #[test]
    fn a_transcript_directory_behind_a_dangling_link_counts_and_loses_no_row() {
        let tree = Tree::new();
        let bytes = three_conversations(&tree);
        // The transcript directory of the default root moved to a drive, linked to.
        let projects = tree.home.default_root().join("projects");
        let drive = tree.stashed("drive");
        fs::rename(&projects, &drive).expect("moved");
        symlink(&drive, &projects).expect("link");
        let mut conn = empty_db();
        assert_eq!(run_whole(&tree, &mut conn), three_conversations_read(bytes));
        let before = pass_dump(&conn);
        // The drive not mounted, over two passes: no row changes, the sources are
        // stamped again, and the transcript directory behind the link counts.
        let unmounted = tree.stashed("unmounted");
        fs::rename(&drive, &unmounted).expect("unmounted");
        let passes = [
            unstamped_pass(&mut conn, |conn| run_whole(&tree, conn)),
            unstamped_pass(&mut conn, |conn| run_whole(&tree, conn)),
        ];
        for (_, after) in &passes {
            assert_eq!(after, &before);
        }
        let unlisted = unlisted_report(1, (1, 0));
        assert_eq!(
            passes.map(|(report, _)| report),
            [unlisted.clone(), unlisted]
        );
        // Mounted again, every transcript is seen.
        fs::rename(&unmounted, &drive).expect("mounted");
        assert_eq!(run_whole(&tree, &mut conn), unlisted_report(3, (0, 0)));
    }

    #[test]
    fn a_transcript_directory_removed_after_acceptance_counts_once_and_loses_no_row() {
        let tree = Tree::new();
        three_conversations(&tree);
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        let before = pass_dump(&conn);
        let roots = tree.home.accepted(None);
        let gate = tree.home.gate(&roots, None);
        let projects = tree.home.default_root().join("projects");
        let moved = tree.stashed("projects");
        fs::rename(&projects, &moved).expect("moved away");
        // A pass over the roots accepted before, then two over roots resolved again,
        // whose default root holds no transcript directory: no row changes, and the
        // sources are stamped again.
        let never = AtomicBool::new(false);
        let passes = [
            unstamped_pass(&mut conn, |conn| {
                Indexer::with(conn, &gate, ONE_BATCH, fixed_clock)
                    .run(roots, &never, &mut |_| {})
                    .expect("a pass")
            }),
            unstamped_pass(&mut conn, |conn| run_whole(&tree, conn)),
            unstamped_pass(&mut conn, |conn| run_whole(&tree, conn)),
        ];
        for (_, after) in &passes {
            assert_eq!(after, &before);
        }
        assert_eq!(
            passes.map(|(report, _)| report),
            [
                unlisted_report(1, (1, 0)),
                unlisted_report(1, (0, 0)),
                unlisted_report(1, (0, 0)),
            ]
        );
        fs::rename(&moved, &projects).expect("moved back");
        assert_eq!(run_whole(&tree, &mut conn), unlisted_report(3, (0, 0)));
    }

    #[test]
    fn a_cancelled_pass_counts_the_unlisted_directories_once_it_planned() {
        let tree = Tree::new();
        three_conversations(&tree);
        // A linked project directory leaves the transcript directory of the default root
        // listed in part, and the project directory of the other root cannot be listed.
        let projects = tree.home.default_root().join("projects");
        symlink(&tree.stash, projects.join("-home-user-linked")).expect("link");
        let beta = [dir_of(&tree.legacy_file(BETA, 3))];
        let before_planning = while_unreadable(&beta, || {
            let cancel = AtomicBool::new(true);
            run(&tree, &mut empty_db(), ONE_BATCH, &cancel, &mut |_| {}).expect("a pass")
        });
        let after_planning = while_unreadable(&beta, || {
            let cancel = AtomicBool::new(false);
            run(&tree, &mut empty_db(), ONE_BATCH, &cancel, &mut |_| {
                cancel.store(true, Ordering::Relaxed);
            })
            .expect("a pass")
        });
        let (Some(before_planning), Some(after_planning)) = (before_planning, after_planning)
        else {
            return;
        };
        let cancelled = PassReport {
            cancelled: true,
            ..PassReport::default()
        };
        assert_eq!(before_planning, cancelled);
        let mut planned = PassReport {
            cancelled: true,
            ..unlisted_report(0, (1, 1))
        };
        planned.plan.discovery.links = 1;
        assert_eq!(after_planning, planned);
    }

    #[test]
    fn a_report_of_unlisted_directories_prints_no_name() {
        let tree = Tree::new();
        let slug = format!("-{CANARY}");
        let path = tree.default_file(&slug, 1);
        tree.put(&path, &conversation(ALPHA_CWD, 1, "One"), 1);
        let Some(report) = while_unreadable(&[dir_of(&path)], || run_whole(&tree, &mut empty_db()))
        else {
            return;
        };
        assert_eq!(report, unlisted_report(0, (0, 1)));
        let printed = [format!("{report:?}"), format!("{report:#?}")];
        for text in &printed {
            for secret in [CANARY, "/", "projects"] {
                assert!(!text.contains(secret), "{secret}");
            }
        }
    }

    #[test]
    fn a_pass_over_known_transcripts_commits_only_what_it_writes() {
        let tree = Tree::new();
        let (first, second) = (tree.default_file(ALPHA, 1), tree.legacy_file(BETA, 2));
        tree.put(&first, &conversation(ALPHA_CWD, 1, "One"), 20);
        tree.put(&second, &conversation(BETA_CWD, 2, "Two"), 10);
        let mut conn = empty_db();
        run_whole(&tree, &mut conn);
        append(&first, &text_of(&[ai_title("Later")]), 21);
        append(&second, &text_of(&[ai_title("Later")]), 11);
        let commits = count_commits(&mut conn, false);
        let report = run_whole(&tree, &mut conn);
        assert_eq!((report.files.read_to_end, report.commits), (2, 2));
        // The sources, one transaction for each transcript, and the end of the scan.
        assert_eq!(commits.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn same_session_in_two_roots_shares_one_session_row() {
        let tree = Tree::new();
        let old = conversation(ALPHA_CWD, 1, "Old");
        tree.put(&tree.default_file(ALPHA, 1), &old, 10);
        let new = conversation(ALPHA_CWD, 2, "New");
        tree.put(&tree.legacy_file(ALPHA, 1), &new, 20);
        let mut conn = empty_db();
        let report = run_whole(&tree, &mut conn);
        assert_eq!(report.files.read_to_end, 2);
        let newest: i64 = conn
            .query_row(
                "SELECT f.id FROM files f JOIN sources s ON s.id = f.source_id \
                 WHERE s.origin = 'xdg_legacy'",
                [],
                |row| row.get(0),
            )
            .expect("the newest file");
        let flags = [format!("'{}' {newest} 0", session_id(1))];
        assert_eq!(table(&conn, SESSION_FLAGS_SQL), flags);
        let per_file = "SELECT file_id, count(*) FROM messages GROUP BY file_id ORDER BY file_id";
        assert_eq!(table(&conn, per_file), ["1 3", "2 3"]);
    }

    #[test]
    fn errors_and_reports_print_no_path_or_text() {
        let tree = Tree::new();
        let slug = format!("-{CANARY}");
        let line = json!({"type": "user", "cwd": "/w", "message": {"content": CANARY}});
        tree.put(
            &tree.default_file(&slug, 1),
            &format!("{line}\n{CANARY}\n"),
            1,
        );
        let mut conn = empty_db();
        let mut printed = Vec::new();
        let report = run(
            &tree,
            &mut conn,
            EACH_PIECE,
            &AtomicBool::new(false),
            &mut |now| {
                printed.push(format!("{now:?}"));
            },
        )
        .expect("a pass");
        assert_eq!(report.bad_lines, 1);
        printed.push(format!("{report:?}"));
        let mut failed = empty_db();
        refuse_commits_from(&mut failed, 2);
        let error = run(
            &tree,
            &mut failed,
            EACH_PIECE,
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .expect_err("a refused commit");
        let unsupported = WriteError::Unsupported;
        printed.extend([
            format!("{error:?}"),
            error.to_string(),
            format!("{unsupported:?}"),
            unsupported.to_string(),
        ]);
        let session = session_id(1);
        for text in &printed {
            for secret in [CANARY, &session, "/", "jsonl", "SELECT", "INSERT"] {
                assert!(!text.contains(secret), "{secret}");
            }
        }
    }

    /// Lines after which a batch commits with the default limits.
    const DEFAULT_BATCH_LINES: usize = 5000;
    /// Lines of the transcript of the public indexer, and the bytes of the text of
    /// each: a read block holds more lines than a batch commits after.
    const SHORT_LINES: usize = 12_500;
    const SHORT_TEXT: usize = 100;
    /// Longest a test waits for the clock of the system to move on.
    const CLOCK_WAIT: Duration = Duration::from_secs(1);

    #[test]
    fn the_public_indexer_commits_in_batches_and_stamps_the_end_of_the_scan() {
        let tree = Tree::new();
        let line = json!({"type": "user", "cwd": ALPHA_CWD, "timestamp": "2026-01-02T03:04:05Z",
                          "message": {"content": "y".repeat(SHORT_TEXT)}})
        .to_string();
        assert!(READ_BLOCK / (line.len() + 1) > DEFAULT_BATCH_LINES);
        tree.put(
            &tree.default_file(ALPHA, 1),
            &text_of(&vec![line; SHORT_LINES]),
            10,
        );
        let mut conn = empty_db();
        let roots = tree.home.accepted(None);
        let gate = tree.home.gate(&roots, None);
        // Progress is told last when the pass is done with the transcript, before it
        // stamps the sources; the clock has moved past that time when it returns.
        let mut told_last = None;
        let report = Indexer::new(&mut conn, &gate)
            .run(roots, &AtomicBool::new(false), &mut |_| {
                told_last = Some(read_clock_then_wait());
            })
            .expect("a pass");
        // Two read blocks of more lines than a batch, then the rest.
        assert!(report.commits >= 3, "{}", report.commits);
        // The sources are added at the start of the pass and stamped at its end, by
        // the clock of the system.
        let told_last = told_last.expect("progress was told");
        let mut times = conn
            .prepare("SELECT added_at, last_scan_at FROM sources ORDER BY id")
            .expect("query");
        let times: Vec<(i64, i64)> = times
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("rows")
            .collect::<Result<_, _>>()
            .expect("times");
        assert_eq!(times.len(), 2);
        for (added_at, last_scan_at) in times {
            assert!(
                added_at <= told_last && told_last < last_scan_at,
                "{added_at} {told_last} {last_scan_at}"
            );
        }
    }

    /// Reads the clock of the system, then waits, with no sleep, until it has moved
    /// past the time read, so that any later reading of it is later.
    fn read_clock_then_wait() -> i64 {
        let read = unix_now_ms();
        let waiting = Instant::now();
        while unix_now_ms() <= read {
            assert!(waiting.elapsed() < CLOCK_WAIT, "the clock stands still");
            std::hint::spin_loop();
        }
        read
    }
}
