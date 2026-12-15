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
