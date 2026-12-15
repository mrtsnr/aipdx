//! Shared fixtures of the query tests: an index in a temporary directory, filled with
//! SQL through its writer and read through its pool of read-only connections, as the
//! application reads it.

use std::path::PathBuf;

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::ToSql;
use rusqlite::{Connection, OpenFlags, params};
use tempfile::TempDir;

use super::{QueryError, get_session, list_projects, list_sessions, stored_status};
use crate::dto::page::Cursor;
use crate::dto::project::ProjectListRequest;
use crate::dto::session::{SessionListRequest, SessionRequest};
use crate::index::db::{IndexDb, IndexWriter};
use crate::index::fsmode::DATABASE_FILE;
use crate::index::pool::{PooledReader, ReaderPool};
use crate::testutil::take_reader;

/// `origin` of the roots that the tests add.
const ROOT_ORIGIN: &str = "user";
const ADD_ROOT_SQL: &str =
    "INSERT INTO sources (root_path, origin, added_at) VALUES (?1, ?2, 0) RETURNING id";
const ADD_FILE_SQL: &str =
    "INSERT INTO files (source_id, rel_path, kind) VALUES (?1, ?2, 'main') RETURNING id";
const ADD_PROJECT_SQL: &str =
    "INSERT INTO projects (cwd, display_name) VALUES (?1, ?2) RETURNING id";
const ADD_SESSION_SQL: &str = "INSERT INTO sessions (session_uuid, agent_id, file_id, \
     project_id, cwd, title, first_ts, last_ts, source_gone) \
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) RETURNING id";
const SESSION_UUID_SQL: &str = "SELECT session_uuid FROM sessions WHERE id = ?1";
/// Reads the schema of a database.
const COUNT_SCHEMA_SQL: &str = "SELECT count(*) FROM sqlite_schema";

/// Asks SQLite for the plan of a statement instead of running it.
const EXPLAIN: &str = "EXPLAIN QUERY PLAN ";
/// The column of a plan step that says what the step does.
const PLAN_DETAIL_COLUMN: usize = 3;

/// A new index in a temporary directory, with its writer.
pub(super) struct TestIndex {
    writer: IndexWriter,
    db: IndexDb,
    /// Files added so far, which gives each a path of its own.
    files: u64,
    /// Sessions added so far, which gives each an id of its own.
    sessions: u64,
    // Declared last, so that the directory is removed after the index closes.
    _dir: TempDir,
}

/// A session row to add; the default is a main session without file, project, text or
/// time.
#[derive(Clone, Debug, Default)]
pub(super) struct NewSession {
    pub(super) agent_id: &'static str,
    pub(super) file_id: Option<i64>,
    pub(super) project_id: Option<i64>,
    pub(super) cwd: Option<String>,
    pub(super) title: Option<String>,
    pub(super) first_ts: Option<i64>,
    pub(super) last_ts: Option<i64>,
    pub(super) source_gone: bool,
}

impl TestIndex {
    pub(super) fn new() -> Self {
        let dir = TempDir::new().expect("temporary directory");
        let mut db = IndexDb::open(dir.path()).expect("open the index");
        let writer = db.take_writer().expect("the writer of a new index");
        Self {
            writer,
            db,
            files: 0,
            sessions: 0,
            _dir: dir,
        }
    }

    /// The writer connection, which commits each statement on its own.
    pub(super) fn writer(&mut self) -> &Connection {
        self.writer.connection()
    }

    /// A read-only connection of the pool.
    pub(super) fn reader(&self) -> PooledReader {
        take_reader(&self.db.reader_pool())
    }

    /// The path of the database file.
    pub(super) fn database_path(&self) -> PathBuf {
        self.db.data_dir().join(DATABASE_FILE)
    }

    /// A connection of its own to the database, outside the pool and without the
    /// settings of the index, which a test can give hooks. It has read the schema, so
    /// that SQLite prepares each statement of a query once, as on a reader of the pool.
    pub(super) fn own_connection(&self, flags: OpenFlags) -> Connection {
        let conn =
            Connection::open_with_flags(self.database_path(), flags).expect("open the database");
        conn.query_row(COUNT_SCHEMA_SQL, [], |_| Ok(()))
            .expect("read the schema");
        conn
    }

    /// Adds a transcript root with the path `path`.
    pub(super) fn add_root(&mut self, path: &str) -> i64 {
        self.writer()
            .query_row(ADD_ROOT_SQL, params![path, ROOT_ORIGIN], |row| row.get(0))
            .expect("add a root")
    }

    /// Adds a main transcript file below the root `root_id`.
    pub(super) fn add_file(&mut self, root_id: i64) -> i64 {
        self.files += 1;
        let rel_path = format!("projects/p/{}.jsonl", self.files);
        self.writer()
            .query_row(ADD_FILE_SQL, params![root_id, rel_path], |row| row.get(0))
            .expect("add a file")
    }

    /// Adds a project of the working directory `cwd`.
    pub(super) fn add_project(&mut self, cwd: &str, display_name: &str) -> i64 {
        self.writer()
            .query_row(ADD_PROJECT_SQL, params![cwd, display_name], |row| {
                row.get(0)
            })
            .expect("add a project")
    }

    /// Adds a session with an id of its own and returns its row id.
    pub(super) fn add_session(&mut self, session: &NewSession) -> i64 {
        self.sessions += 1;
        let uuid = format!("00000000-0000-4000-8000-{:012x}", self.sessions);
        self.writer()
            .query_row(
                ADD_SESSION_SQL,
                params![
                    uuid,
                    session.agent_id,
                    session.file_id,
                    session.project_id,
                    session.cwd,
                    session.title,
                    session.first_ts,
                    session.last_ts,
                    session.source_gone,
                ],
                |row| row.get(0),
            )
            .expect("add a session")
    }

    /// The session id of the session row `id`.
    pub(super) fn uuid(&mut self, id: i64) -> String {
        self.writer()
            .query_row(SESSION_UUID_SQL, [id], |row| row.get(0))
            .expect("the id of a session")
    }
}

/// Makes `writer` run `sql` while SQLite prepares a statement of `conn`: at the `nth`
/// call of the authorizer of `conn` for which `when` holds. A query prepares each of its
/// statements right before it runs it, so `sql` commits between two statements of one
/// query.
pub(super) fn write_while_preparing(
    conn: &mut Connection,
    writer: Connection,
    when: fn(&AuthAction<'_>) -> bool,
    nth: usize,
    sql: &'static str,
) {
    let mut seen = 0;
    conn.authorizer(Some(move |context: AuthContext<'_>| {
        if when(&context.action) {
            seen += 1;
            if seen == nth {
                writer
                    .execute_batch(sql)
                    .expect("write between two statements");
            }
        }
        Authorization::Allow
    }))
    .expect("watch the statements");
}

/// The steps of the plan that the bundled SQLite makes for `sql` with `params`, read
/// through a reader of a new index, which has no statistics, as the application's has
/// none either. `EXPLAIN` plans with the schema that the reader read last, without
/// checking it, so a test that changes the schema of the index after the reader read it
/// must make the reader read again before it asks for a plan.
pub(super) fn query_plan(sql: &str, params: &[(&str, &dyn ToSql)]) -> Vec<String> {
    let index = TestIndex::new();
    let reader = index.reader();
    let mut statement = reader
        .connection()
        .prepare(&format!("{EXPLAIN}{sql}"))
        .expect("prepare the plan");
    statement
        .query_map(params, |row| row.get(PLAN_DETAIL_COLUMN))
        .expect("ask for the plan")
        .collect::<Result<_, _>>()
        .expect("read the plan")
}

#[test]
fn reader_pool_is_send_and_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ReaderPool>();
}

#[test]
fn the_fixture_reads_what_its_writer_committed() {
    let mut index = TestIndex::new();
    index.add_root("/roots/one");
    let reader = index.reader();
    let roots: i64 = reader
        .connection()
        .query_row("SELECT count(*) FROM sources", [], |row| row.get(0))
        .expect("count the roots");
    assert_eq!(roots, 1);
}

#[test]
fn failed_queries_print_no_statement_path_or_text() {
    // A database without the tables of the index: every query fails as SQLite
    // prepares it, with a message that quotes the statement.
    let conn = Connection::open_in_memory().expect("a database in memory");
    let projects = list_projects(&conn, &ProjectListRequest { root_id: None });
    let sessions = list_sessions(
        &conn,
        &SessionListRequest {
            project_id: None,
            root_id: None,
            cursor: None,
            limit: 1,
        },
    );
    let status = stored_status(&conn);
    let refused_cursor = list_sessions(
        &conn,
        &SessionListRequest {
            project_id: None,
            root_id: None,
            cursor: Some(Cursor::new("/home/canary/projects SELECT".to_owned())),
            limit: 1,
        },
    );
    let session = get_session(
        &conn,
        &SessionRequest {
            id: "00000000-0000-4000-8000-00000000ca1a".to_owned(),
            agent_id: Some("canary".to_owned()),
            cursor: Some(Cursor::new("/home/canary/projects SELECT".to_owned())),
            limit: 1,
        },
    );
    let errors = [
        projects.expect_err("no table"),
        sessions.expect_err("no table"),
        status.expect_err("no table"),
        refused_cursor.expect_err("a cursor that is not one"),
        session.expect_err("no table"),
    ];
    assert!(
        matches!(errors[0], QueryError::Database(_)),
        "{:?}",
        errors[0]
    );
    assert!(
        matches!(errors[1], QueryError::Database(_)),
        "{:?}",
        errors[1]
    );
    assert!(
        matches!(errors[2], QueryError::Database(_)),
        "{:?}",
        errors[2]
    );
    assert_eq!(errors[3], QueryError::InvalidCursor);
    assert!(
        matches!(errors[4], QueryError::Database(_)),
        "{:?}",
        errors[4]
    );
    for error in errors {
        for output in [
            format!("{error:?}"),
            format!("{error:#?}"),
            error.to_string(),
        ] {
            for quoted in [
                "canary", "ca1a", "/", "SELECT", "sessions", "projects", "sources", "messages",
                "no such",
            ] {
                assert!(!output.contains(quoted), "{output}");
            }
        }
    }
}

/// Synthetic transcripts in a temporary home directory, indexed by a real pass through
/// the file gate into an index database on disk, then read back through the queries.
#[cfg(unix)]
mod indexed {
    use std::fs;
    use std::path::Path;
    use std::sync::atomic::AtomicBool;

    use serde_json::{Value, json};

    use crate::dto::project::ProjectListRequest;
    use crate::dto::session::{SessionListRequest, SessionRequest};
    use crate::index::db::IndexDb;
    use crate::index::query::{get_session, list_projects, list_sessions, stored_status};
    use crate::index::scan::tests::PassHome;
    use crate::index::write::Indexer;
    use crate::testutil::take_reader;

    /// Session ids, in the names of their transcripts.
    const ALPHA_SESSION: &str = "aaaaaaaa-0000-4000-8000-000000000001";
    const BETA_SESSION: &str = "bbbbbbbb-0000-4000-8000-000000000002";
    const LEGACY_SESSION: &str = "cccccccc-0000-4000-8000-000000000003";
    /// Project directories, and the working directories of their sessions.
    const ALPHA: &str = "-work-alpha";
    const ALPHA_CWD: &str = "/work/alpha";
    const BETA: &str = "-work-beta";
    const BETA_CWD: &str = "/work/beta";
    /// 2026-01-02T03:04:00Z in Unix milliseconds; the lines are seconds after it.
    const BASE_TS: i64 = 1_767_323_040_000;
    const MS_PER_SECOND: i64 = 1000;
    /// Fits every session on one page.
    const WHOLE_PAGE: u32 = 200;

    /// The time of the line `second` seconds after [`BASE_TS`], as a transcript writes it,
    /// and in Unix milliseconds.
    fn at(second: u32) -> (String, i64) {
        let minutes = second / 60;
        let text = format!("2026-01-02T03:{:02}:{:02}Z", 4 + minutes, second % 60);
        (text, BASE_TS + i64::from(second) * MS_PER_SECOND)
    }

    fn user(cwd: &str, second: Option<u32>, extra: Value, content: Value) -> Value {
        let mut line = json!({"type": "user", "cwd": cwd, "message": {"content": content}});
        if let Some(second) = second {
            line["timestamp"] = json!(at(second).0);
        }
        for (key, value) in extra.as_object().expect("an object") {
            line[key] = value.clone();
        }
        line
    }

    fn assistant(cwd: &str, second: u32, content: Value) -> Value {
        json!({"type": "assistant", "cwd": cwd, "timestamp": at(second).0,
               "message": {"id": "m-1", "model": "model-x", "content": content}})
    }

    /// The lines of the session of alpha, in file order: a user line of a reminder
    /// alone, a line without a time, lines marked as added by Claude Code and as shown
    /// in the transcript only, a thinking block, text with a reminder inside and a tool
    /// call, its failed result, two title records, a line of a side chain, a compaction
    /// summary and a line of a type that is not read.
    fn alpha_lines() -> Vec<Value> {
        let none = json!({});
        vec![
            user(
                ALPHA_CWD,
                Some(1),
                none.clone(),
                json!([{"type": "text", "text": "<system-reminder>injected</system-reminder>"}]),
            ),
            user(ALPHA_CWD, None, none.clone(), json!("no time")),
            user(
                ALPHA_CWD,
                Some(2),
                json!({"isMeta": true}),
                json!("meta note"),
            ),
            user(
                ALPHA_CWD,
                Some(3),
                json!({"isVisibleInTranscriptOnly": true}),
                json!("visible note"),
            ),
            assistant(
                ALPHA_CWD,
                4,
                json!([
                    {"type": "thinking", "thinking": "a thought"},
                    {"type": "text",
                     "text": "answer <system-reminder>injected</system-reminder> end"},
                    {"type": "tool_use", "id": "t-1", "name": "Bash",
                     "input": {"command": "ls -la"}},
                ]),
            ),
            user(
                ALPHA_CWD,
                Some(5),
                none.clone(),
                json!([{"type": "tool_result", "tool_use_id": "t-1", "content": "ok",
                        "is_error": true}]),
            ),
            json!({"type": "ai-title", "aiTitle": "AI title"}),
            json!({"type": "custom-title", "customTitle": "Custom title"}),
            user(
                ALPHA_CWD,
                Some(6),
                json!({"isSidechain": true}),
                json!("side"),
            ),
            user(
                ALPHA_CWD,
                Some(7),
                json!({"isCompactSummary": true}),
                json!("summary"),
            ),
            json!({"type": "file-history-snapshot"}),
        ]
    }

    /// The view of the session of alpha, without the row ids of its messages.
    fn alpha_messages() -> Value {
        let block = |kind: &str, text: Value| {
            json!({"index": 0, "kind": kind, "text": text, "truncated": false,
                   "tool_name": null, "is_error": null})
        };
        let message = |second: Option<u32>, flags: [bool; 3], blocks: Value| {
            json!({"role": "user", "ts": second.map(|second| at(second).1),
                   "is_sidechain": flags[0], "is_meta": flags[1], "is_compact_summary": flags[2],
                   "blocks": blocks})
        };
        let plain = [false; 3];
        let mut answer = message(
            Some(4),
            plain,
            json!([
                {"index": 0, "kind": "thinking", "text": null, "truncated": false,
                 "tool_name": null, "is_error": null},
                {"index": 1, "kind": "text", "text": "answer  end", "truncated": false,
                 "tool_name": null, "is_error": null},
                {"index": 2, "kind": "tool_use", "text": "command: ls -la", "truncated": false,
                 "tool_name": "Bash", "is_error": null},
            ]),
        );
        answer["role"] = json!("assistant");
        json!([
            message(None, plain, json!([block("text", json!("no time"))])),
            // A user line of a reminder alone keeps an empty text block, and is not marked
            // as added by Claude Code: the index takes that mark from `isMeta` only.
            message(Some(1), plain, json!([block("text", Value::Null)])),
            message(
                Some(2),
                [false, true, false],
                json!([block("text", json!("meta note"))])
            ),
            // A line shown in the transcript only is not marked either.
            message(
                Some(3),
                plain,
                json!([block("text", json!("visible note"))])
            ),
            answer,
            message(
                Some(5),
                plain,
                json!([{"index": 0, "kind": "tool_result", "text": "ok", "truncated": false,
                        "tool_name": null, "is_error": true}]),
            ),
            message(
                Some(6),
                [true, false, false],
                json!([block("text", json!("side"))])
            ),
            message(
                Some(7),
                [false, false, true],
                json!([block("text", json!("summary"))])
            ),
        ])
    }

    /// Writes `lines` as the transcript of `session` in the project directory `project`
    /// of `root`.
    fn put(home: &PassHome, root: &Path, project: &str, session: &str, lines: &[Value]) {
        let text: String = lines.iter().map(|line| format!("{line}\n")).collect();
        let path = root
            .join("projects")
            .join(project)
            .join(format!("{session}.jsonl"));
        home.write(&path, text.as_bytes());
    }

    /// Removes the transcripts that a new home holds, keeping the directories.
    fn remove_transcripts(root: &Path) {
        for project in fs::read_dir(root.join("projects")).expect("transcript directory") {
            for file in fs::read_dir(project.expect("project").path()).expect("project") {
                fs::remove_file(file.expect("transcript").path()).expect("removed");
            }
        }
    }

    /// `value` without the row ids of the messages of its page.
    fn without_message_ids(pages: &[Value]) -> Value {
        let mut messages = Vec::new();
        for page in pages {
            for message in page["page"]["items"].as_array().expect("messages") {
                let mut message = message.clone();
                message.as_object_mut().expect("an object").remove("id");
                messages.push(message);
            }
        }
        Value::Array(messages)
    }

    #[test]
    fn indexed_transcripts_read_back_through_the_queries() {
        let home = PassHome::new();
        let (default_root, legacy_root) = (home.default_root(), home.legacy_root());
        for root in [&default_root, &legacy_root] {
            remove_transcripts(root);
        }
        put(&home, &default_root, ALPHA, ALPHA_SESSION, &alpha_lines());
        let beta_lines = [
            user(BETA_CWD, Some(60), json!({}), json!("beta question")),
            assistant(
                BETA_CWD,
                61,
                json!([{"type": "text", "text": "beta answer"}]),
            ),
            json!({"type": "ai-title", "aiTitle": "Beta title"}),
        ];
        put(&home, &default_root, BETA, BETA_SESSION, &beta_lines);
        let legacy_lines = [user(BETA_CWD, Some(120), json!({}), json!("legacy"))];
        put(&home, &legacy_root, BETA, LEGACY_SESSION, &legacy_lines);

        let data = tempfile::tempdir().expect("data directory");
        let mut db = IndexDb::open(data.path()).expect("the index");
        let mut writer = db.take_writer().expect("the writer");
        let roots = home.accepted(None);
        let gate = home.gate(&roots, None);
        let report = Indexer::new(writer.connection(), &gate)
            .run(roots, &AtomicBool::new(false), &mut |_| {})
            .expect("a pass");
        assert_eq!(report.files.read_to_end, 3);

        let reader = take_reader(&db.reader_pool());
        let conn = reader.connection();
        let stored = stored_status(conn).expect("the stored status");
        let root_of = |path: &Path| {
            let path = path.to_str().expect("a text path");
            let root = stored
                .roots
                .iter()
                .find(|root| serde_json::to_value(&root.display_path).expect("serializes") == path)
                .expect("a stored root");
            serde_json::to_value(root).expect("serializes")
        };
        let (default_ref, legacy_ref) = (root_of(&default_root), root_of(&legacy_root));

        let projects =
            list_projects(conn, &ProjectListRequest { root_id: None }).expect("projects");
        let projects = serde_json::to_value(&projects).expect("serializes");
        let alpha_id = projects[2]["id"].clone();
        let beta_id = projects[0]["id"].clone();
        assert_ne!(alpha_id, beta_id);
        assert_eq!(
            projects,
            json!([
                {"id": beta_id, "cwd": BETA_CWD, "display_name": "beta", "root": legacy_ref,
                 "session_count": 1, "last_ts": at(120).1, "source_gone_count": 0},
                {"id": beta_id, "cwd": BETA_CWD, "display_name": "beta", "root": default_ref,
                 "session_count": 1, "last_ts": at(61).1, "source_gone_count": 0},
                {"id": alpha_id, "cwd": ALPHA_CWD, "display_name": "alpha",
                 "root": default_ref, "session_count": 1, "last_ts": at(7).1,
                 "source_gone_count": 0},
            ])
        );

        let sessions = list_sessions(
            conn,
            &SessionListRequest {
                project_id: None,
                root_id: None,
                cursor: None,
                limit: WHOLE_PAGE,
            },
        )
        .expect("sessions");
        assert_eq!(
            serde_json::to_value(&sessions).expect("serializes"),
            json!({
                "items": [
                    {"id": LEGACY_SESSION, "project_id": beta_id, "title": null,
                     "cwd": BETA_CWD, "first_ts": at(120).1, "last_ts": at(120).1,
                     "source_gone": false},
                    {"id": BETA_SESSION, "project_id": beta_id, "title": "Beta title",
                     "cwd": BETA_CWD, "first_ts": at(60).1, "last_ts": at(61).1,
                     "source_gone": false},
                    {"id": ALPHA_SESSION, "project_id": alpha_id, "title": "Custom title",
                     "cwd": ALPHA_CWD, "first_ts": at(1).1, "last_ts": at(7).1,
                     "source_gone": false},
                ],
                "next_cursor": null,
            })
        );

        for limit in [WHOLE_PAGE, 3, 1] {
            let mut pages = Vec::new();
            let mut cursor = None;
            loop {
                let request = SessionRequest {
                    id: ALPHA_SESSION.to_owned(),
                    agent_id: None,
                    cursor,
                    limit,
                };
                let view = get_session(conn, &request).expect("a page");
                cursor = view.page.next_cursor.clone();
                pages.push(serde_json::to_value(&view).expect("serializes"));
                if cursor.is_none() {
                    break;
                }
            }
            for page in &pages {
                assert_eq!(
                    page["header"],
                    json!({"id": ALPHA_SESSION, "project_id": alpha_id, "title": "Custom title",
                           "cwd": ALPHA_CWD, "first_ts": at(1).1, "last_ts": at(7).1,
                           "source_gone": false}),
                    "limit {limit}"
                );
            }
            assert_eq!(
                without_message_ids(&pages),
                alpha_messages(),
                "limit {limit}"
            );
        }
    }
}
