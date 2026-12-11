//! Migration framework: new database, repeated runs, refused databases, rollback on
//! failure and error texts without content.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::{Connection, ErrorCode};
use tempfile::TempDir;

use super::{
    CURRENT, DatabaseFailure, MigrationOutcome, SchemaError, Target, migrate, schema_version,
};
use crate::index::schema::{MIGRATIONS, Migration, SCHEMA_VERSION, TABLES};

const CANARY: &str = "canary-3d8b-transcript";
/// `PRAGMA auto_vacuum` value of incremental mode (0 none, 1 full, 2 incremental).
const INCREMENTAL_AUTO_VACUUM: i64 = 2;
const UNKNOWN_TABLE_SQL: &str =
    "CREATE TABLE notes (body TEXT); INSERT INTO notes VALUES ('kept');";
/// A step that creates a table and then fails on a missing table.
const FAILING_STEP_SQL: &str = "CREATE TABLE extra (x INTEGER); INSERT INTO missing VALUES (1);";
/// A later step that works and keeps the named objects of the schema.
const LATER_STEP_SQL: &str = "ALTER TABLE models ADD COLUMN note TEXT;";

/// A later step that changes what `ALTER TABLE` cannot change, the value set of
/// `files.status`, the way SQLite documents it: a new table, the rows copied, the old
/// table dropped, the new one renamed and its indexes created again. The argument is
/// the clause that picks the copied rows.
macro_rules! rebuild_files {
    ($rows:literal) => {
        concat!(
            "CREATE TABLE files_new (
  id              INTEGER PRIMARY KEY,
  source_id       INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
  rel_path        TEXT NOT NULL,
  kind            TEXT NOT NULL CHECK (kind IN ('main', 'agent', 'workflow', 'backup_copy')),
  generation      INTEGER NOT NULL DEFAULT 0,
  session_id      INTEGER REFERENCES sessions(id) ON DELETE SET NULL,
  size            INTEGER,
  mtime_ns        INTEGER,
  file_key        TEXT,
  head_hash       INTEGER,
  indexed_offset  INTEGER NOT NULL DEFAULT 0,
  indexed_lines   INTEGER NOT NULL DEFAULT 0,
  anchor_hash     INTEGER,
  bad_lines       INTEGER NOT NULL DEFAULT 0,
  status          TEXT NOT NULL DEFAULT 'pending'
                  CHECK (status IN ('ok', 'pending', 'partial', 'gone', 'superseded', 'held')),
  parser_version  INTEGER NOT NULL DEFAULT 0,
  last_indexed_at INTEGER
);
INSERT INTO files_new SELECT * FROM files ",
            $rows,
            ";
DROP TABLE files;
ALTER TABLE files_new RENAME TO files;
CREATE UNIQUE INDEX files_live ON files(source_id, rel_path) WHERE status <> 'superseded';
CREATE INDEX files_not_ok ON files(status) WHERE status <> 'ok';
CREATE INDEX files_path ON files(source_id, rel_path);
CREATE INDEX files_session ON files(session_id) WHERE session_id IS NOT NULL;"
        )
    };
}

/// The rebuild that copies every row.
const REBUILD_FILES_SQL: &str = rebuild_files!("");

/// The same rebuild that copies only finished files: the rows below the other files
/// lose their parent.
const REBUILD_FILES_DROPPING_ROWS_SQL: &str = rebuild_files!("WHERE status = 'ok'");

/// Rows below one transcript file: a session, a line, a block and a parse error.
const FILE_WITH_CHILDREN_SQL: &str = "
INSERT INTO sources (id, root_path, origin, added_at) VALUES (1, '/r', 'default', 0);
INSERT INTO files (id, source_id, rel_path, kind) VALUES (1, 1, 'a.jsonl', 'main');
INSERT INTO sessions (id, session_uuid, file_id) VALUES (1, 's', 1);
INSERT INTO files (id, source_id, rel_path, kind, session_id)
     VALUES (2, 1, 'a.orphaned-1.jsonl', 'backup_copy', 1);
INSERT INTO messages (id, session_id, file_id, line_no, byte_offset, byte_len, type)
     VALUES (1, 1, 1, 1, 0, 10, 'user');
INSERT INTO content_blocks (message_id, block_index, kind, session_id, text)
     VALUES (1, 0, 'text', 1, 'kept');
INSERT INTO parse_errors (file_id, byte_offset, category, line, column, code)
     VALUES (1, 10, 'syntax', 2, 1, 'invalid_json');
";

fn memory() -> Connection {
    Connection::open_in_memory().expect("in-memory database")
}

fn foreign_keys(conn: &Connection) -> bool {
    conn.query_row("PRAGMA foreign_keys", [], |row| row.get(0))
        .expect("pragma")
}

fn set_foreign_keys(conn: &Connection, on: bool) {
    conn.pragma_update(None, "foreign_keys", on)
        .expect("foreign keys");
}

fn count(conn: &Connection, table: &str) -> i64 {
    conn.query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
        row.get(0)
    })
    .expect("count")
}

/// A current database with a file and its children, foreign keys enforced.
fn file_with_children() -> Connection {
    let mut conn = memory();
    set_foreign_keys(&conn, true);
    migrate(&mut conn).expect("migration");
    conn.execute_batch(FILE_WITH_CHILDREN_SQL).expect("rows");
    conn
}

/// Row counts below the file of [`file_with_children`], and the session links.
fn children(conn: &Connection) -> (i64, i64, i64, Option<i64>, Option<i64>) {
    let (session_file, copy_session) = conn
        .query_row(
            "SELECT (SELECT file_id FROM sessions WHERE id = 1),
                    (SELECT session_id FROM files WHERE id = 2)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("links");
    (
        count(conn, "messages"),
        count(conn, "content_blocks"),
        count(conn, "parse_errors"),
        session_file,
        copy_session,
    )
}

/// Everything that tells two databases apart: the schema, SQLite's schema counter
/// and every `meta` row.
#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    objects: Vec<(String, String, Option<String>)>,
    cookie: i64,
    meta: Vec<(String, String)>,
}

fn snapshot(conn: &Connection) -> Snapshot {
    let mut stmt = conn
        .prepare("SELECT type, name, sql FROM sqlite_master ORDER BY type, name")
        .expect("prepare");
    let objects = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    let cookie: i64 = conn
        .query_row("PRAGMA schema_version", [], |row| row.get(0))
        .expect("schema cookie");
    let has_meta = objects_named(conn, "meta") > 0;
    let meta = if has_meta {
        let mut stmt = conn
            .prepare("SELECT key, value FROM meta ORDER BY key")
            .expect("prepare");
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows")
    } else {
        Vec::new()
    };
    Snapshot {
        objects,
        cookie,
        meta,
    }
}

fn objects_named(conn: &Connection, name: &str) -> i64 {
    conn.query_row(
        "SELECT count(*) FROM sqlite_master WHERE name = ?1",
        [name],
        |row| row.get(0),
    )
    .expect("count")
}

fn object_count(conn: &Connection) -> i64 {
    conn.query_row("SELECT count(*) FROM sqlite_master", [], |row| row.get(0))
        .expect("count")
}

fn stored_version(conn: &Connection) -> String {
    conn.query_row(
        "SELECT value FROM meta WHERE key = 'schema_version'",
        [],
        |row| row.get(0),
    )
    .expect("version row")
}

fn with_step(sql: &'static str) -> Vec<Migration> {
    let mut steps = MIGRATIONS.to_vec();
    steps.push(Migration {
        version: SCHEMA_VERSION + 1,
        sql,
    });
    steps
}

/// Runs `steps`; a database at their last version has the objects of this build.
fn run(conn: &mut Connection, steps: &[Migration]) -> Result<MigrationOutcome, SchemaError> {
    super::run(conn, Target { steps, ..CURRENT })
}

#[test]
fn a_new_database_gets_the_current_schema() {
    let mut conn = memory();
    assert_eq!(schema_version(&conn), Ok(0));
    let outcome = migrate(&mut conn).expect("migration");
    assert_eq!(
        outcome,
        MigrationOutcome {
            from: 0,
            to: SCHEMA_VERSION
        }
    );
    assert!(outcome.changed());
    assert_eq!(schema_version(&conn), Ok(SCHEMA_VERSION));
    assert_eq!(stored_version(&conn), SCHEMA_VERSION.to_string());
    // Only the version is written; the other settings belong to their writers.
    let rows: i64 = conn
        .query_row("SELECT count(*) FROM meta", [], |row| row.get(0))
        .expect("count");
    assert_eq!(rows, 1);
}

#[test]
fn a_second_run_changes_nothing() {
    let mut conn = memory();
    migrate(&mut conn).expect("first run");
    conn.execute("INSERT INTO models (raw_name) VALUES ('m')", [])
        .expect("row");
    let before = snapshot(&conn);
    let changes_before = conn.total_changes();
    let outcome = migrate(&mut conn).expect("second run");
    assert_eq!(
        outcome,
        MigrationOutcome {
            from: SCHEMA_VERSION,
            to: SCHEMA_VERSION
        }
    );
    assert!(!outcome.changed());
    assert_eq!(snapshot(&conn), before);
    assert_eq!(conn.total_changes(), changes_before);
}

#[test]
fn a_reopened_file_database_is_already_current() {
    let dir = TempDir::new().expect("temporary directory");
    let path = dir.path().join("index.db");
    let before = {
        let mut conn = Connection::open(&path).expect("open");
        migrate(&mut conn).expect("first run");
        snapshot(&conn)
    };
    let mut conn = Connection::open(&path).expect("reopen");
    let mode: i64 = conn
        .query_row("PRAGMA auto_vacuum", [], |row| row.get(0))
        .expect("pragma");
    assert_eq!(mode, INCREMENTAL_AUTO_VACUUM);
    assert!(!migrate(&mut conn).expect("second run").changed());
    assert_eq!(snapshot(&conn), before);
}

#[test]
fn a_new_database_already_in_wal_mode_gets_incremental_auto_vacuum() {
    let dir = TempDir::new().expect("temporary directory");
    let path = dir.path().join("index.db");
    let mut conn = Connection::open(&path).expect("open");
    let journal: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .expect("wal");
    assert_eq!(journal, "wal");
    migrate(&mut conn).expect("migration");
    drop(conn);
    let conn = Connection::open(&path).expect("reopen");
    let (mode, journal): (i64, String) = conn
        .query_row(
            "SELECT auto_vacuum, journal_mode FROM pragma_auto_vacuum, pragma_journal_mode",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .expect("pragmas");
    assert_eq!(mode, INCREMENTAL_AUTO_VACUUM);
    assert_eq!(journal, "wal");
    assert_eq!(schema_version(&conn), Ok(SCHEMA_VERSION));
}

#[test]
fn a_newer_database_is_refused_untouched() {
    let mut conn = memory();
    migrate(&mut conn).expect("migration");
    let newer = SCHEMA_VERSION + 1;
    conn.execute(
        "UPDATE meta SET value = ?1 WHERE key = 'schema_version'",
        [newer.to_string()],
    )
    .expect("pretend a newer build wrote it");
    conn.execute("CREATE TABLE later_table (x)", [])
        .expect("newer table");
    let before = snapshot(&conn);
    assert_eq!(
        migrate(&mut conn),
        Err(SchemaError::NewerSchema {
            found: newer,
            supported: SCHEMA_VERSION
        })
    );
    assert_eq!(snapshot(&conn), before);
    assert_eq!(schema_version(&conn), Ok(newer));
}

#[test]
fn a_database_of_another_program_is_refused_untouched() {
    let mut conn = memory();
    conn.execute_batch(UNKNOWN_TABLE_SQL)
        .expect("foreign table");
    let before = snapshot(&conn);
    assert_eq!(migrate(&mut conn), Err(SchemaError::UnknownDatabase));
    assert_eq!(snapshot(&conn), before);
    assert_eq!(objects_named(&conn, "meta"), 0);
}

#[test]
fn a_database_with_only_a_view_is_refused_untouched() {
    let mut conn = memory();
    conn.execute_batch("CREATE VIEW notes AS SELECT 1 AS body;")
        .expect("view");
    let before = snapshot(&conn);
    assert_eq!(migrate(&mut conn), Err(SchemaError::UnknownDatabase));
    assert_eq!(snapshot(&conn), before);
}

#[test]
fn a_version_stored_as_a_number_is_refused_untouched() {
    let mut conn = memory();
    migrate(&mut conn).expect("migration");
    // A `meta` table without a declared type keeps the number as a number.
    conn.execute_batch(
        "DROP TABLE meta;
         CREATE TABLE meta (key TEXT PRIMARY KEY, value) WITHOUT ROWID;
         INSERT INTO meta VALUES ('schema_version', 1);",
    )
    .expect("numeric version");
    let before = snapshot_without_meta(&conn);
    assert_eq!(migrate(&mut conn), Err(SchemaError::InvalidVersion));
    assert_eq!(snapshot_without_meta(&conn), before);
}

#[test]
fn a_meta_table_without_a_version_is_refused() {
    let mut conn = memory();
    conn.execute_batch(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;",
    )
    .expect("meta only");
    let before = snapshot(&conn);
    assert_eq!(migrate(&mut conn), Err(SchemaError::UnknownDatabase));
    assert_eq!(snapshot(&conn), before);
}

#[test]
fn an_unreadable_version_is_refused_untouched() {
    let values = [
        "",
        "0",
        "-1",
        "+1",
        " 1",
        "1 ",
        "1.0",
        "abc",
        "99999999999",
        "01",
        "001",
    ];
    for value in values {
        let mut conn = memory();
        migrate(&mut conn).expect("migration");
        conn.execute(
            "UPDATE meta SET value = ?1 WHERE key = 'schema_version'",
            [value],
        )
        .expect("bad version");
        let before = snapshot(&conn);
        assert_eq!(
            migrate(&mut conn),
            Err(SchemaError::InvalidVersion),
            "{value:?}"
        );
        assert_eq!(snapshot(&conn), before);
    }
    let mut conn = memory();
    migrate(&mut conn).expect("migration");
    conn.execute(
        "UPDATE meta SET value = CAST(x'01' AS BLOB) WHERE key = 'schema_version'",
        [],
    )
    .expect("blob version");
    assert_eq!(migrate(&mut conn), Err(SchemaError::InvalidVersion));
}

#[test]
fn a_current_database_without_all_its_tables_is_refused_untouched() {
    let cases = [
        // Only the version row: nothing else of the schema.
        "DROP TABLE content_blocks; DROP TABLE messages; DROP TABLE sessions; \
         DROP TABLE models; DROP TABLE projects; DROP TABLE parse_errors; \
         DROP TABLE files; DROP TABLE sources;",
        "DROP TABLE content_blocks; DROP TABLE messages; DROP TABLE sessions;",
        "DROP TABLE parse_errors;",
    ];
    for sql in cases {
        let mut conn = memory();
        migrate(&mut conn).expect("migration");
        conn.execute_batch(sql).expect("drop tables");
        let before = snapshot(&conn);
        assert_eq!(
            migrate(&mut conn),
            Err(SchemaError::UnknownDatabase),
            "{sql}"
        );
        assert_eq!(snapshot(&conn), before, "{sql}");
    }
}

#[test]
fn a_current_database_without_all_its_indexes_is_refused_untouched() {
    let cases = [
        // Without it a path can have two live rows.
        "DROP INDEX files_live;",
        "DROP INDEX content_blocks_doc;",
        "DROP INDEX files_live; DROP INDEX content_blocks_doc;",
        "DROP INDEX messages_api_msg;",
    ];
    for sql in cases {
        let mut conn = memory();
        migrate(&mut conn).expect("migration");
        conn.execute_batch(sql).expect("drop indexes");
        let before = snapshot(&conn);
        assert_eq!(
            migrate(&mut conn),
            Err(SchemaError::UnknownDatabase),
            "{sql}"
        );
        assert_eq!(snapshot(&conn), before, "{sql}");
    }
}

#[test]
fn a_database_with_only_the_names_of_the_tables_is_refused_untouched() {
    let mut conn = memory();
    let mut sql = String::from(
        "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;
         INSERT INTO meta VALUES ('schema_version', '1');",
    );
    for table in TABLES.iter().filter(|&&table| table != "meta") {
        sql.push_str(&format!("CREATE TABLE {table} (x);"));
    }
    conn.execute_batch(&sql)
        .expect("tables with the names only");
    let before = snapshot(&conn);
    assert_eq!(migrate(&mut conn), Err(SchemaError::UnknownDatabase));
    assert_eq!(snapshot(&conn), before);
}

#[test]
fn an_object_of_another_kind_cannot_stand_in_for_one_of_the_schema() {
    let cases = [
        // A view with the columns of the table.
        "DROP TABLE models; CREATE VIEW models AS SELECT 1 AS id, 'm' AS raw_name;",
        "DROP INDEX files_not_ok; CREATE TABLE files_not_ok (status TEXT);",
        "DROP INDEX files_not_ok; CREATE VIEW files_not_ok AS SELECT status FROM files;",
    ];
    for sql in cases {
        let mut conn = memory();
        migrate(&mut conn).expect("migration");
        conn.execute_batch(sql).expect("stand-in object");
        let before = snapshot(&conn);
        assert_eq!(
            migrate(&mut conn),
            Err(SchemaError::UnknownDatabase),
            "{sql}"
        );
        assert_eq!(snapshot(&conn), before, "{sql}");
        assert_eq!(schema_version(&conn), Ok(SCHEMA_VERSION), "{sql}");
    }
}

#[test]
fn a_current_database_with_objects_outside_the_schema_is_refused_untouched() {
    let cases = [
        "CREATE TABLE notes (body TEXT);",
        "CREATE VIEW recent AS SELECT id FROM sessions;",
        "CREATE INDEX models_by_name ON models (raw_name);",
        // Would empty `files` behind the back of every writer.
        "CREATE TRIGGER files_cleanup AFTER INSERT ON sessions BEGIN DELETE FROM files; END;",
    ];
    for sql in cases {
        let mut conn = memory();
        migrate(&mut conn).expect("migration");
        conn.execute_batch(sql).expect("extra object");
        let before = snapshot(&conn);
        assert_eq!(
            migrate(&mut conn),
            Err(SchemaError::UnknownDatabase),
            "{sql}"
        );
        assert_eq!(snapshot(&conn), before, "{sql}");
    }
}

#[test]
fn a_unique_index_with_another_definition_is_refused_untouched() {
    let live = "DROP INDEX files_live; ";
    let cases = [
        // Not unique: a path can have two live rows.
        "CREATE INDEX files_live ON files(source_id, rel_path) WHERE status <> 'superseded';",
        // One column more: two live rows of a path differ in it.
        "CREATE UNIQUE INDEX files_live ON files(source_id, rel_path, generation) \
         WHERE status <> 'superseded';",
        "CREATE UNIQUE INDEX files_live ON files(rel_path, source_id) WHERE status <> 'superseded';",
        "CREATE UNIQUE INDEX files_live ON files(source_id, rel_path);",
        "CREATE UNIQUE INDEX files_live ON sessions(session_uuid) WHERE agent_id = '';",
        // The same columns and flags on another table, which gained columns of the
        // same names.
        "ALTER TABLE sessions ADD COLUMN source_id INTEGER; \
         ALTER TABLE sessions ADD COLUMN rel_path TEXT; \
         CREATE UNIQUE INDEX files_live ON sessions(source_id, rel_path) WHERE source_id > 0;",
    ];
    let mut sql: Vec<String> = cases.iter().map(|case| format!("{live}{case}")).collect();
    sql.push(
        "DROP INDEX content_blocks_doc; \
         CREATE INDEX content_blocks_doc ON content_blocks(doc_id) WHERE doc_id IS NOT NULL;"
            .to_owned(),
    );
    for sql in sql {
        let mut conn = memory();
        migrate(&mut conn).expect("migration");
        conn.execute_batch(&sql).expect("index defined otherwise");
        let before = snapshot(&conn);
        assert_eq!(
            migrate(&mut conn),
            Err(SchemaError::UnknownDatabase),
            "{sql}"
        );
        assert_eq!(snapshot(&conn), before, "{sql}");
    }
}

#[test]
fn the_collation_of_a_unique_index_is_compared() {
    let refused = [
        // `A.jsonl` and `a.jsonl` could not both be live.
        "DROP INDEX files_live; CREATE UNIQUE INDEX files_live \
         ON files(source_id, rel_path COLLATE NOCASE) WHERE status <> 'superseded';",
        "DROP INDEX files_live; CREATE UNIQUE INDEX files_live \
         ON files(source_id COLLATE RTRIM, rel_path) WHERE status <> 'superseded';",
        "DROP INDEX content_blocks_doc; CREATE UNIQUE INDEX content_blocks_doc \
         ON content_blocks(doc_id COLLATE NOCASE) WHERE doc_id IS NOT NULL;",
    ];
    for sql in refused {
        let mut conn = memory();
        migrate(&mut conn).expect("migration");
        conn.execute_batch(sql)
            .expect("index with another collation");
        let before = snapshot(&conn);
        assert_eq!(
            migrate(&mut conn),
            Err(SchemaError::UnknownDatabase),
            "{sql}"
        );
        assert_eq!(snapshot(&conn), before, "{sql}");
    }
    // The collation of the schema, named in another letter case.
    let mut conn = memory();
    migrate(&mut conn).expect("migration");
    conn.execute_batch(
        "DROP INDEX files_live; CREATE UNIQUE INDEX files_live \
         ON files(source_id COLLATE binary, rel_path COLLATE Binary) WHERE status <> 'superseded';",
    )
    .expect("index with the collation named in lower case");
    assert_eq!(
        migrate(&mut conn),
        Ok(MigrationOutcome {
            from: SCHEMA_VERSION,
            to: SCHEMA_VERSION
        })
    );
}

#[test]
fn sqlite_objects_of_maintenance_keep_a_database_current() {
    let dir = TempDir::new().expect("temporary directory");
    let path = dir.path().join("index.db");
    let mut conn = Connection::open(&path).expect("open");
    migrate(&mut conn).expect("migration");
    conn.execute_batch(FILE_WITH_CHILDREN_SQL).expect("rows");
    let current = Ok(MigrationOutcome {
        from: SCHEMA_VERSION,
        to: SCHEMA_VERSION,
    });
    for sql in [
        "ANALYZE;",
        "PRAGMA optimize;",
        "VACUUM;",
        "PRAGMA incremental_vacuum;",
        // The counter table of `AUTOINCREMENT` stays after its table is gone.
        "CREATE TABLE counted (id INTEGER PRIMARY KEY AUTOINCREMENT); \
         INSERT INTO counted DEFAULT VALUES; DROP TABLE counted;",
    ] {
        conn.execute_batch(sql).expect("maintenance");
        assert_eq!(migrate(&mut conn), current, "{sql}");
    }
    let stats: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE name LIKE 'sqlite\\_stat%' ESCAPE '\\'",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert!(stats > 0, "ANALYZE left its tables");
    assert_eq!(objects_named(&conn, "sqlite_sequence"), 1);
    drop(conn);
    let mut fresh = Connection::open(&path).expect("reopen");
    assert_eq!(migrate(&mut fresh), current);
}

/// Objects under names that SQLite keeps for its own objects.
const RESERVED_NAME_OBJECTS: [&str; 5] = [
    // Would empty `files` behind the back of every writer.
    "CREATE TRIGGER sqlite_cleanup AFTER INSERT ON sessions BEGIN DELETE FROM files; END;",
    "CREATE VIEW sqlite_recent AS SELECT id FROM sessions;",
    "CREATE INDEX sqlite_models ON models (raw_name);",
    "CREATE TABLE sqlite_notes (body TEXT);",
    "CREATE TRIGGER SQLITE_STAT1 AFTER INSERT ON models BEGIN DELETE FROM sources; END;",
];

#[test]
fn objects_under_names_that_sqlite_keeps_are_refused_untouched() {
    for sql in RESERVED_NAME_OBJECTS {
        let dir = TempDir::new().expect("temporary directory");
        let path = dir.path().join("index.db");
        let mut conn = Connection::open(&path).expect("open");
        migrate(&mut conn).expect("migration");
        // A statement cannot create the name, but a file written while the schema
        // was writable can hold it.
        assert!(conn.execute_batch(sql).is_err(), "{sql}");
        conn.execute_batch("PRAGMA writable_schema = ON;")
            .expect("writable schema");
        conn.execute_batch(sql)
            .expect("object under a reserved name");
        conn.execute_batch("PRAGMA writable_schema = OFF;")
            .expect("protected schema");
        drop(conn);
        let mut fresh = Connection::open(&path).expect("reopen");
        let before = snapshot(&fresh);
        assert_eq!(
            migrate(&mut fresh),
            Err(SchemaError::UnknownDatabase),
            "{sql}"
        );
        assert_eq!(snapshot(&fresh), before, "{sql}");
    }
}

/// Temporary objects named like objects of the schema: tables, a view and an index,
/// in the case of the schema and in other cases, which SQLite takes for the same name.
/// A table with the indexed columns of `files` or `content_blocks` would take the
/// indexes of a new database if the check missed it.
const TEMPORARY_CLASHES: [&str; 10] = [
    "CREATE TEMP TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    "CREATE TEMP TABLE sessions (x);",
    "CREATE TEMP VIEW files AS SELECT 1 AS id;",
    "CREATE TEMP TABLE scratch (x); CREATE INDEX temp.files_live ON scratch (x);",
    "CREATE TEMP TABLE content_blocks_doc (x);",
    "CREATE TEMP TABLE FILES (id, source_id, rel_path, status, session_id);",
    "CREATE TEMP TABLE Content_Blocks (session_id, text_hash, doc_id, ts, id, fts_state, \
     tool_name);",
    "CREATE TEMP TABLE Meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);",
    "CREATE TEMP TABLE mEtA (x);",
    "CREATE TEMP TABLE scratch (x); CREATE INDEX temp.Files_Live ON scratch (x);",
];

#[test]
fn a_temporary_object_named_like_the_schema_is_refused_untouched() {
    for existing in [false, true] {
        for sql in TEMPORARY_CLASHES {
            let dir = TempDir::new().expect("temporary directory");
            let path = dir.path().join("index.db");
            let mut conn = Connection::open(&path).expect("open");
            if existing {
                migrate(&mut conn).expect("current database");
            }
            let before = snapshot_without_meta(&conn);
            conn.execute_batch(sql).expect("temporary object");
            assert_eq!(
                migrate(&mut conn),
                Err(SchemaError::TemporaryObjectClash),
                "{sql}"
            );
            assert_eq!(snapshot_without_meta(&conn), before, "{sql}");
            drop(conn);
            let mut fresh = Connection::open(&path).expect("reopen");
            let expected = if existing { SCHEMA_VERSION } else { 0 };
            assert_eq!(schema_version(&fresh), Ok(expected), "{sql}");
            assert_eq!(snapshot_without_meta(&fresh), before, "{sql}");
            assert!(migrate(&mut fresh).is_ok(), "{sql}");
        }
    }
}

#[test]
fn a_temporary_trigger_on_a_table_of_the_schema_is_refused_untouched() {
    for sql in [
        "CREATE TEMP TRIGGER keep_rows BEFORE DELETE ON main.files BEGIN SELECT 1; END;",
        "CREATE TEMP TRIGGER on_insert AFTER INSERT ON main.Sessions BEGIN SELECT 1; END;",
    ] {
        let dir = TempDir::new().expect("temporary directory");
        let path = dir.path().join("index.db");
        let mut conn = Connection::open(&path).expect("open");
        migrate(&mut conn).expect("current database");
        let before = snapshot(&conn);
        conn.execute_batch(sql).expect("temporary trigger");
        assert_eq!(
            migrate(&mut conn),
            Err(SchemaError::TemporaryObjectClash),
            "{sql}"
        );
        drop(conn);
        let mut fresh = Connection::open(&path).expect("reopen");
        assert_eq!(snapshot(&fresh), before, "{sql}");
        assert!(migrate(&mut fresh).is_ok(), "{sql}");
    }
}

#[test]
fn temporary_objects_under_other_names_are_left_alone() {
    let others = "CREATE TEMP TABLE scratch (x); \
         CREATE INDEX temp.scratch_x ON scratch (x); \
         CREATE TEMP VIEW recent AS SELECT x FROM scratch; \
         CREATE TEMP TRIGGER scratch_log AFTER INSERT ON scratch BEGIN SELECT 1; END;";
    for existing in [false, true] {
        let mut conn = memory();
        if existing {
            migrate(&mut conn).expect("current database");
        }
        conn.execute_batch(others).expect("temporary objects");
        assert!(migrate(&mut conn).is_ok(), "existing {existing}");
        assert_eq!(schema_version(&conn), Ok(SCHEMA_VERSION));
    }
}

#[test]
fn names_of_the_main_database_match_in_any_letter_case() {
    // An index of the schema created again under its name in capitals.
    let mut conn = memory();
    migrate(&mut conn).expect("migration");
    conn.execute_batch(
        "DROP INDEX files_live; \
         CREATE UNIQUE INDEX FILES_LIVE ON files(source_id, rel_path) WHERE status <> 'superseded';",
    )
    .expect("index in capitals");
    assert_eq!(
        migrate(&mut conn),
        Ok(MigrationOutcome {
            from: SCHEMA_VERSION,
            to: SCHEMA_VERSION
        })
    );

    // A `meta` table and columns in capitals hold the version as well.
    let conn = memory();
    conn.execute_batch(
        "CREATE TABLE META (KEY TEXT PRIMARY KEY, VALUE TEXT NOT NULL) WITHOUT ROWID; \
         INSERT INTO META VALUES ('schema_version', '1');",
    )
    .expect("meta in capitals");
    assert_eq!(schema_version(&conn), Ok(1));
}

#[test]
fn the_schema_version_is_read_from_the_main_database() {
    for existing in [false, true] {
        let mut conn = memory();
        let expected = if existing {
            migrate(&mut conn).expect("migration");
            SCHEMA_VERSION
        } else {
            0
        };
        for sql in [
            "CREATE TEMP TABLE meta (key TEXT, value TEXT); \
             INSERT INTO temp.meta VALUES ('schema_version', '7');",
            "CREATE TEMP TABLE meta (k TEXT, v TEXT);",
        ] {
            conn.execute_batch(sql).expect("temporary meta table");
            assert_eq!(schema_version(&conn), Ok(expected), "{sql}");
            conn.execute_batch("DROP TABLE temp.meta;").expect("drop");
        }
    }
}

#[test]
fn the_schema_version_is_read_in_one_read_transaction() {
    let dir = TempDir::new().expect("temporary directory");
    let path = dir.path().join("index.db");
    // In WAL mode another connection can commit while this one reads, and a read
    // transaction keeps the state that it started with.
    let mut reader = new_file(&path, true);
    let mut other = Some(Connection::open(&path).expect("open again"));
    let migrated = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&migrated);
    let mut queries = 0;
    // SQLite asks the authorizer about every statement while it prepares it. Before
    // the second query, after the first one has read the empty database, the other
    // connection creates the schema and commits.
    reader
        .authorizer(Some(move |context: AuthContext<'_>| {
            if matches!(context.action, AuthAction::Select) {
                queries += 1;
                if queries == 2
                    && let Some(mut other) = other.take()
                {
                    migrate(&mut other).expect("the other connection migrates");
                    flag.store(true, Ordering::SeqCst);
                }
            }
            Authorization::Allow
        }))
        .expect("authorizer");
    // Read query by query, the database would have no `meta` table at the first read
    // and tables at the second, which is how the database of another program looks.
    assert_eq!(schema_version(&reader), Ok(0));
    assert!(
        migrated.load(Ordering::SeqCst),
        "the other connection committed between the reads"
    );
    assert_eq!(schema_version(&reader), Ok(SCHEMA_VERSION));
}

#[test]
fn a_meta_table_with_other_columns_is_refused_untouched() {
    for sql in [
        "CREATE TABLE meta (k TEXT, v TEXT);",
        "CREATE TABLE meta (key TEXT, val TEXT); INSERT INTO meta VALUES ('schema_version', '1');",
    ] {
        let mut conn = memory();
        conn.execute_batch(sql).expect("foreign meta table");
        let before = snapshot_without_meta(&conn);
        assert_eq!(
            migrate(&mut conn),
            Err(SchemaError::UnknownDatabase),
            "{sql}"
        );
        assert_eq!(snapshot_without_meta(&conn), before, "{sql}");
    }
}

/// The schema and its counter, for a `meta` table that the snapshot cannot read.
fn snapshot_without_meta(conn: &Connection) -> (Vec<(String, Option<String>)>, i64) {
    let mut stmt = conn
        .prepare("SELECT name, sql FROM sqlite_master ORDER BY name")
        .expect("prepare");
    let objects = stmt
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("rows");
    let cookie = conn
        .query_row("PRAGMA schema_version", [], |row| row.get(0))
        .expect("schema cookie");
    (objects, cookie)
}

#[test]
fn a_failing_step_on_a_new_database_leaves_it_empty() {
    let mut conn = memory();
    let result = run(&mut conn, &with_step(FAILING_STEP_SQL));
    assert!(
        matches!(result, Err(SchemaError::Database(_))),
        "{result:?}"
    );
    assert_eq!(object_count(&conn), 0, "no table of any step may remain");
    assert_eq!(schema_version(&conn), Ok(0));
}

#[test]
fn a_failing_step_on_a_current_database_keeps_it_current() {
    let mut conn = memory();
    migrate(&mut conn).expect("migration");
    conn.execute("INSERT INTO models (raw_name) VALUES ('m')", [])
        .expect("row");
    let before = snapshot(&conn);
    let result = run(&mut conn, &with_step(FAILING_STEP_SQL));
    assert!(
        matches!(result, Err(SchemaError::Database(_))),
        "{result:?}"
    );
    assert_eq!(snapshot(&conn), before);
    assert_eq!(objects_named(&conn, "extra"), 0);
}

#[test]
fn a_working_later_step_is_applied_once() {
    let mut conn = memory();
    migrate(&mut conn).expect("migration");
    let steps = with_step(LATER_STEP_SQL);
    let outcome = run(&mut conn, &steps).expect("later step");
    assert_eq!(
        outcome,
        MigrationOutcome {
            from: SCHEMA_VERSION,
            to: SCHEMA_VERSION + 1
        }
    );
    assert_eq!(stored_version(&conn), (SCHEMA_VERSION + 1).to_string());
    assert!(!run(&mut conn, &steps).expect("again").changed());
}

#[test]
fn a_step_whose_result_differs_from_the_schema_is_rolled_back() {
    for sql in [
        "CREATE TABLE extra (x INTEGER);",
        "DROP INDEX messages_uuid;",
        "DROP INDEX files_live; \
         CREATE INDEX files_live ON files(source_id, rel_path) WHERE status <> 'superseded';",
    ] {
        let dir = TempDir::new().expect("temporary directory");
        let path = dir.path().join("index.db");
        let mut conn = Connection::open(&path).expect("open");
        migrate(&mut conn).expect("migration");
        let before = snapshot(&conn);
        assert_eq!(
            run(&mut conn, &with_step(sql)),
            Err(SchemaError::UnknownDatabase),
            "{sql}"
        );
        drop(conn);
        let mut fresh = Connection::open(&path).expect("reopen");
        assert_eq!(snapshot(&fresh), before, "{sql}");
        assert!(!migrate(&mut fresh).expect("still current").changed());
    }
}

#[test]
fn a_new_database_whose_steps_miss_objects_stays_empty() {
    // The only step creates `meta`; the database would be recorded as current
    // without any other object of the schema.
    let steps = [Migration {
        version: SCHEMA_VERSION,
        sql: "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;",
    }];
    let mut conn = memory();
    assert_eq!(run(&mut conn, &steps), Err(SchemaError::UnknownDatabase));
    assert_eq!(object_count(&conn), 0);
    assert_eq!(schema_version(&conn), Ok(0));
}

#[test]
fn a_step_that_leaves_dangling_rows_is_rolled_back() {
    let mut conn = memory();
    migrate(&mut conn).expect("migration");
    // Foreign keys are off on this connection, so only the final check sees it.
    conn.pragma_update(None, "foreign_keys", false)
        .expect("foreign keys off");
    let before = snapshot(&conn);
    let dangling = "INSERT INTO files (source_id, rel_path, kind) VALUES (42, 'a', 'main');";
    assert_eq!(
        run(&mut conn, &with_step(dangling)),
        Err(SchemaError::ForeignKeyViolation)
    );
    assert_eq!(snapshot(&conn), before);
    let files: i64 = conn
        .query_row("SELECT count(*) FROM files", [], |row| row.get(0))
        .expect("count");
    assert_eq!(files, 0);
}

#[test]
fn a_table_rebuild_keeps_the_child_rows() {
    let mut conn = file_with_children();
    let before = children(&conn);
    assert_eq!(before, (1, 1, 1, Some(1), Some(1)));
    let outcome = run(&mut conn, &with_step(REBUILD_FILES_SQL)).expect("rebuild");
    assert_eq!(outcome.to, SCHEMA_VERSION + 1);
    assert_eq!(children(&conn), before);
    assert!(foreign_keys(&conn), "enforcement is back on");
    conn.execute(
        "INSERT INTO files (source_id, rel_path, kind, status) VALUES (1, 'b.jsonl', 'main', 'held')",
        [],
    )
    .expect("the new status value");
    assert_eq!(
        count(&conn, "pragma_foreign_key_check"),
        0,
        "no row points to a missing row"
    );
}

#[test]
fn a_table_rebuild_that_orphans_rows_is_rolled_back() {
    let mut conn = file_with_children();
    let before = (snapshot(&conn), children(&conn), count(&conn, "files"));
    assert_eq!(
        run(&mut conn, &with_step(REBUILD_FILES_DROPPING_ROWS_SQL)),
        Err(SchemaError::ForeignKeyViolation)
    );
    assert_eq!(
        (snapshot(&conn), children(&conn), count(&conn, "files")),
        before
    );
    assert!(foreign_keys(&conn), "enforcement is back on");
}

#[test]
fn foreign_key_enforcement_comes_back_after_every_run() {
    let later_steps = [
        LATER_STEP_SQL,
        FAILING_STEP_SQL,
        REBUILD_FILES_DROPPING_ROWS_SQL,
    ];
    for enforced in [true, false] {
        let mut conn = memory();
        set_foreign_keys(&conn, enforced);
        migrate(&mut conn).expect("new database");
        assert_eq!(foreign_keys(&conn), enforced, "after creating the schema");
        conn.execute_batch(FILE_WITH_CHILDREN_SQL).expect("rows");
        for sql in later_steps {
            let result = run(&mut conn, &with_step(sql));
            assert_eq!(foreign_keys(&conn), enforced, "{sql} -> {result:?}");
        }
        let mut new = memory();
        set_foreign_keys(&new, enforced);
        assert!(run(&mut new, &with_step(FAILING_STEP_SQL)).is_err());
        assert_eq!(
            foreign_keys(&new),
            enforced,
            "after a failure on a new database"
        );
    }
}

#[test]
fn a_call_inside_the_callers_transaction_changes_nothing() {
    for existing in [false, true] {
        let mut conn = memory();
        if existing {
            migrate(&mut conn).expect("current database");
        }
        let before = snapshot_without_meta(&conn);
        conn.execute_batch("BEGIN;").expect("caller's transaction");
        assert_eq!(
            migrate(&mut conn),
            Err(GENERIC_ERROR),
            "existing {existing}"
        );
        assert!(!conn.is_autocommit(), "the caller's transaction stays open");
        assert_eq!(snapshot_without_meta(&conn), before);
        conn.execute_batch("ROLLBACK;").expect("caller ends it");
    }
}

#[test]
fn a_locked_database_is_reported_without_changes() {
    let dir = TempDir::new().expect("temporary directory");
    let path = dir.path().join("index.db");
    let mut holder = Connection::open(&path).expect("open");
    migrate(&mut holder).expect("migration");
    let lock = holder
        .transaction_with_behavior(rusqlite::TransactionBehavior::Exclusive)
        .expect("exclusive lock");
    let mut other = Connection::open(&path).expect("open again");
    other
        .busy_timeout(std::time::Duration::ZERO)
        .expect("no wait");
    let result = migrate(&mut other);
    assert!(
        matches!(
            result,
            Err(SchemaError::Database(DatabaseFailure {
                code: Some(ErrorCode::DatabaseBusy),
                ..
            }))
        ),
        "{result:?}"
    );
    drop(lock);
    assert!(!migrate(&mut other).expect("after the lock").changed());
}

/// Opens a new database file; in WAL mode when asked, with incremental auto-vacuum
/// already set so that a migration needs no `VACUUM`.
fn new_file(path: &Path, wal: bool) -> Connection {
    let conn = Connection::open(path).expect("open");
    if wal {
        conn.pragma_update(None, "auto_vacuum", "incremental")
            .expect("auto-vacuum");
        let journal: String = conn
            .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
            .expect("wal");
        assert_eq!(journal, "wal");
    }
    conn
}

/// Another process has started a migration and holds the write lock when this one
/// migrates; see [`migrate_after_another_process_commits`].
fn migrate_while_another_process_migrates(
    wal: bool,
    existing: bool,
) -> Result<MigrationOutcome, SchemaError> {
    if existing {
        let steps = with_step(LATER_STEP_SQL);
        return migrate_after_another_process_commits(wal, true, &steps, LATER_STEP_SQL);
    }
    migrate_after_another_process_commits(wal, false, MIGRATIONS, MIGRATIONS[0].sql)
}

/// Another process holds the write lock of a new database (of a current one when
/// `existing`) and has run `work` when this one runs `steps`. The busy handler of the
/// migrating connection lets the other process record the last version of `steps`
/// and commit first, so the order of events is fixed. On a new database the wait
/// comes at the first write (setting auto-vacuum), on an existing one at `BEGIN`.
fn migrate_after_another_process_commits(
    wal: bool,
    existing: bool,
    steps: &[Migration],
    work: &str,
) -> Result<MigrationOutcome, SchemaError> {
    let dir = TempDir::new().expect("temporary directory");
    let path = dir.path().join("index.db");
    let mut holder = new_file(&path, wal);
    if existing {
        migrate(&mut holder).expect("current database");
    }
    let version = steps.last().expect("steps").version.to_string();
    holder
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("write lock");
    holder.execute_batch(work).expect("schema change");
    let mut holder = Some(holder);
    let finished = Arc::new(AtomicBool::new(false));
    let mut conn = Connection::open(&path).expect("open again");
    let flag = Arc::clone(&finished);
    conn.busy_handler(Some(move |_attempt| {
        // Only the first wait lets the other process finish; any later one fails.
        holder.take().is_some_and(|other| {
            other
                .execute(
                    "INSERT INTO meta (key, value) VALUES ('schema_version', ?1) \
                     ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                    [&version],
                )
                .expect("version");
            other
                .execute_batch("COMMIT;")
                .expect("other process commits");
            flag.store(true, Ordering::SeqCst);
            true
        })
    }))
    .expect("busy handler");
    let result = run(&mut conn, steps);
    assert!(
        finished.load(Ordering::SeqCst),
        "the migration waited for the lock"
    );
    result
}

#[test]
fn a_migration_that_waited_for_the_lock_finds_the_work_done() {
    for wal in [false, true] {
        for existing in [false, true] {
            let latest = if existing {
                SCHEMA_VERSION + 1
            } else {
                SCHEMA_VERSION
            };
            assert_eq!(
                migrate_while_another_process_migrates(wal, existing),
                Ok(MigrationOutcome {
                    from: latest,
                    to: latest
                }),
                "WAL {wal}, existing {existing}"
            );
        }
    }
}

#[test]
fn a_migration_that_waited_for_the_lock_checks_the_objects_it_finds() {
    // The other process records the current version but creates only `meta`.
    let meta_only = "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL) WITHOUT ROWID;";
    for wal in [false, true] {
        assert_eq!(
            migrate_after_another_process_commits(wal, false, MIGRATIONS, meta_only),
            Err(SchemaError::UnknownDatabase),
            "WAL {wal}"
        );
    }
}

#[test]
fn a_failed_auto_vacuum_setup_creates_nothing() {
    let dir = TempDir::new().expect("temporary directory");
    let path = dir.path().join("index.db");
    // In WAL mode the setting needs a `VACUUM`, which waits for the write lock.
    let mut conn = Connection::open(&path).expect("open");
    let journal: String = conn
        .query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))
        .expect("wal");
    assert_eq!(journal, "wal");
    let holder = Connection::open(&path).expect("open again");
    holder
        .execute_batch("BEGIN IMMEDIATE;")
        .expect("write lock");
    let mut holder = Some(holder);
    let waited = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&waited);
    // The first wait fails, and the lock is free for anything that would come after.
    conn.busy_handler(Some(move |_attempt| {
        if let Some(other) = holder.take() {
            other.execute_batch("ROLLBACK;").expect("release");
            flag.store(true, Ordering::SeqCst);
        }
        false
    }))
    .expect("busy handler");
    let result = migrate(&mut conn);
    assert!(
        waited.load(Ordering::SeqCst),
        "the setup waited for the lock"
    );
    assert!(
        matches!(
            result,
            Err(SchemaError::Database(DatabaseFailure {
                code: Some(ErrorCode::DatabaseBusy),
                ..
            }))
        ),
        "{result:?}"
    );
    assert_eq!(object_count(&conn), 0);
    assert_eq!(schema_version(&conn), Ok(0));
}

/// Bounded so that the test stays quick; each round is a fresh file.
const CONCURRENT_ROUNDS: usize = 4;

#[test]
fn two_connections_migrating_at_once_create_the_schema_once() {
    for wal in [false, true] {
        for _ in 0..CONCURRENT_ROUNDS {
            let dir = TempDir::new().expect("temporary directory");
            let path = dir.path().join("index.db");
            drop(new_file(&path, wal));
            let start = Arc::new(std::sync::Barrier::new(2));
            let workers: Vec<_> = (0..2)
                .map(|_| {
                    let (path, start) = (path.clone(), Arc::clone(&start));
                    thread::spawn(move || {
                        let mut conn = Connection::open(path).expect("open");
                        start.wait();
                        migrate(&mut conn)
                    })
                })
                .collect();
            let mut changed: Vec<bool> = workers
                .into_iter()
                .map(|worker| worker.join().expect("thread").expect("migration").changed())
                .collect();
            changed.sort_unstable();
            assert_eq!(changed, [false, true], "WAL {wal}");
            let conn = Connection::open(&path).expect("reopen");
            assert_eq!(schema_version(&conn), Ok(SCHEMA_VERSION));
        }
    }
}

#[test]
fn a_current_database_is_only_read() {
    let dir = TempDir::new().expect("temporary directory");
    let path = dir.path().join("index.db");
    let mut writer = Connection::open(&path).expect("open");
    migrate(&mut writer).expect("migration");
    // Another connection holds the write lock; reading stays possible.
    let lock = writer
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .expect("write lock");
    let mut other = Connection::open(&path).expect("open again");
    other
        .busy_timeout(std::time::Duration::ZERO)
        .expect("no wait");
    assert!(!migrate(&mut other).expect("read only").changed());
    drop(lock);
}

fn assert_no_canary(error: &SchemaError) {
    for text in [error.to_string(), format!("{error:?}")] {
        assert!(!text.contains(CANARY), "leaked: {text}");
    }
}

#[test]
fn errors_keep_no_sql_value_or_message() {
    let mut conn = memory();
    migrate(&mut conn).expect("migration");
    // The SQLite messages do carry the canary; the error must drop them.
    let raw = conn
        .execute_batch(&format!("INSERT INTO {CANARY} VALUES (1);"))
        .expect_err("missing table");
    assert!(raw.to_string().contains(CANARY));
    let leaky_steps: [&'static str; 2] = [
        "INSERT INTO \"canary-3d8b-transcript\" VALUES (1);",
        "INSERT INTO sources (root_path, origin, added_at) VALUES ('canary-3d8b-transcript', 'x', 0);",
    ];
    for sql in leaky_steps {
        let error = run(&mut conn, &with_step(sql)).expect_err("failing step");
        assert!(matches!(error, SchemaError::Database(_)), "{error:?}");
        assert_no_canary(&error);
    }
    let check = run(&mut conn, &with_step(leaky_steps[1])).expect_err("check");
    assert_eq!(
        check,
        SchemaError::Database(DatabaseFailure {
            code: Some(ErrorCode::ConstraintViolation),
            extended_code: Some(rusqlite::ffi::SQLITE_CONSTRAINT_CHECK),
        })
    );
}

/// The codes of a generic SQLite error (`SQLITE_ERROR`).
const GENERIC_ERROR: SchemaError = SchemaError::Database(DatabaseFailure {
    code: Some(ErrorCode::Unknown),
    extended_code: Some(rusqlite::ffi::SQLITE_ERROR),
});

#[test]
fn errors_found_while_preparing_keep_their_codes() {
    let mut conn = memory();
    migrate(&mut conn).expect("migration");
    let steps: [&'static str; 3] = [
        "CREATE TABL \"canary-3d8b-transcript\" (x);",
        // Brackets: an unknown double-quoted name would be read as a string.
        "SELECT [canary-3d8b-transcript] FROM meta;",
        "CREATE TABLE meta (\"canary-3d8b-transcript\");",
    ];
    for sql in steps {
        // rusqlite reports these with the SQL text and the position in it.
        let raw = conn.execute_batch(sql).expect_err("invalid statement");
        assert!(
            matches!(raw, rusqlite::Error::SqlInputError { .. }),
            "{sql}: {raw:?}"
        );
        let error = run(&mut conn, &with_step(sql)).expect_err("failing step");
        assert_eq!(error, GENERIC_ERROR, "{sql}");
        assert_no_canary(&error);
    }
    assert_eq!(schema_version(&conn), Ok(SCHEMA_VERSION));
}

#[test]
fn errors_of_the_rusqlite_layer_have_no_code_and_no_content() {
    let canary_error = || Box::new(std::io::Error::other(CANARY));
    let errors = [
        rusqlite::Error::QueryReturnedNoRows,
        rusqlite::Error::ExecuteReturnedResults,
        rusqlite::Error::InvalidColumnName(CANARY.to_owned()),
        rusqlite::Error::InvalidParameterName(CANARY.to_owned()),
        rusqlite::Error::InvalidPath(Path::new(CANARY).to_path_buf()),
        rusqlite::Error::InvalidColumnType(0, CANARY.to_owned(), rusqlite::types::Type::Text),
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, canary_error()),
        rusqlite::Error::ToSqlConversionFailure(canary_error()),
        rusqlite::Error::NulError(
            std::ffi::CString::new(format!("{CANARY}\0")).expect_err("inner nul"),
        ),
    ];
    for raw in errors {
        let error = SchemaError::from(raw);
        assert_eq!(
            error,
            SchemaError::Database(DatabaseFailure {
                code: None,
                extended_code: None
            })
        );
        assert_no_canary(&error);
    }
    let failure = rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE),
        Some(format!("UNIQUE constraint failed: {CANARY}")),
    );
    let error = SchemaError::from(failure);
    assert_eq!(
        error,
        SchemaError::Database(DatabaseFailure {
            code: Some(ErrorCode::ConstraintViolation),
            extended_code: Some(rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE),
        })
    );
    assert_no_canary(&error);
}

#[test]
fn sqlite_errors_keep_only_their_codes() {
    let dir = TempDir::new().expect("temporary directory");
    let missing = dir.path().join(CANARY).join("index.db");
    let open_error = || Connection::open(&missing).expect_err("no such directory");
    let input_error = || {
        memory()
            .execute_batch(&format!("SELECT [{CANARY}];"))
            .expect_err("no such column")
    };
    let raw = open_error();
    assert!(raw.to_string().contains(CANARY), "{raw}");
    let cases = [
        (open_error(), open_error(), ErrorCode::CannotOpen),
        (input_error(), input_error(), ErrorCode::Unknown),
    ];
    for (raw, again, code) in cases {
        let failure = DatabaseFailure::from(raw);
        assert_eq!(failure.code, Some(code));
        assert!(failure.extended_code.is_some());
        assert_eq!(SchemaError::from(again), SchemaError::Database(failure));
        for text in [failure.to_string(), format!("{failure:?}")] {
            assert!(!text.contains(CANARY), "{text}");
        }
    }
}

#[test]
fn a_file_that_is_not_a_database_is_reported_without_its_path() {
    let dir = TempDir::new().expect("temporary directory");
    let folder = dir.path().join(CANARY);
    std::fs::create_dir(&folder).expect("folder");
    let path = folder.join("index.db");
    std::fs::write(&path, [CANARY.as_bytes(); 128].concat()).expect("garbage file");
    let error = open_and_migrate(&path).expect_err("not a database");
    assert_eq!(
        error,
        SchemaError::Database(DatabaseFailure {
            code: Some(ErrorCode::NotADatabase),
            extended_code: Some(rusqlite::ffi::SQLITE_NOTADB),
        })
    );
    assert_no_canary(&error);
    assert_eq!(
        std::fs::read_to_string(&path).expect("file kept"),
        CANARY.repeat(128)
    );
}

fn open_and_migrate(path: &Path) -> Result<MigrationOutcome, SchemaError> {
    let mut conn = Connection::open(path)?;
    migrate(&mut conn)
}

#[test]
fn every_error_text_is_fixed() {
    let errors = [
        SchemaError::SqliteTooOld { found: None },
        SchemaError::SqliteTooOld {
            found: crate::index::schema::SqliteVersion::parse("3.44.2"),
        },
        SchemaError::NewerSchema {
            found: 9,
            supported: 1,
        },
        SchemaError::UnknownDatabase,
        SchemaError::InvalidVersion,
        SchemaError::ForeignKeyViolation,
        SchemaError::TemporaryObjectClash,
        SchemaError::Database(DatabaseFailure {
            code: None,
            extended_code: None,
        }),
    ];
    let texts: Vec<String> = errors.iter().map(ToString::to_string).collect();
    assert_eq!(
        texts,
        [
            "the version of the SQLite library could not be read",
            "SQLite 3.44.2 is too old; the index needs 3.45.0 or newer",
            "the index has schema version 9, newer than the supported version 1",
            "the database is not an index database",
            "the schema version of the index is unreadable",
            "a schema migration left rows that point to missing rows",
            "a temporary object of the connection has the name of an index schema object",
            "database error",
        ]
    );
    assert!(std::error::Error::source(&errors[0]).is_none());
}

#[test]
fn migrating_checks_the_sqlite_version_first() {
    let linked = super::check_sqlite_version(&memory()).expect("supported SQLite");
    let newer = crate::index::schema::SqliteVersion {
        major: linked.major + 1,
        minor: 0,
        patch: 0,
    };
    let mut conn = memory();
    let result = super::run(
        &mut conn,
        Target {
            min_sqlite: newer,
            ..CURRENT
        },
    );
    assert_eq!(
        result,
        Err(SchemaError::SqliteTooOld {
            found: Some(linked)
        })
    );
    assert_eq!(object_count(&conn), 0, "nothing is created");
    let exact = Target {
        min_sqlite: linked,
        ..CURRENT
    };
    assert!(
        super::run(&mut conn, exact)
            .expect("the linked release")
            .changed()
    );
}

#[test]
fn the_linked_sqlite_is_supported() {
    let conn = memory();
    let version = super::check_sqlite_version(&conn).expect("supported SQLite");
    assert!(version >= crate::index::schema::MIN_SQLITE_VERSION);
}
