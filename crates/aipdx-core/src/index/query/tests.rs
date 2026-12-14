//! Shared fixtures of the query tests: an index in a temporary directory, filled with
//! SQL through its writer and read through its pool of read-only connections, as the
//! application reads it.

use rusqlite::types::ToSql;
use rusqlite::{Connection, params};
use tempfile::TempDir;

use crate::index::db::{IndexDb, IndexWriter};
use crate::index::pool::PooledReader;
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

/// The steps of the plan that the bundled SQLite makes for `sql` with `params`, read
/// through a reader of a new index, which has no statistics, as the application's has
/// none either.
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
