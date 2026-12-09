//! Migration framework: new database, repeated runs, refused databases, rollback on
//! failure and error texts without content.

use std::path::Path;

use rusqlite::{Connection, ErrorCode};
use tempfile::TempDir;

use super::{DatabaseFailure, MigrationOutcome, SchemaError, migrate, run, schema_version};
use crate::index::schema::{MIGRATIONS, Migration, SCHEMA_VERSION};

const CANARY: &str = "canary-3d8b-transcript";
const UNKNOWN_TABLE_SQL: &str =
    "CREATE TABLE notes (body TEXT); INSERT INTO notes VALUES ('kept');";
/// A step that creates a table and then fails on a missing table.
const FAILING_STEP_SQL: &str = "CREATE TABLE extra (x INTEGER); INSERT INTO missing VALUES (1);";

fn memory() -> Connection {
    Connection::open_in_memory().expect("in-memory database")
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
    assert_eq!(mode, crate::index::schema::AUTO_VACUUM_INCREMENTAL);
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
    assert_eq!(mode, crate::index::schema::AUTO_VACUUM_INCREMENTAL);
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
    let values = ["", "0", "-1", "+1", " 1", "1 ", "1.0", "abc", "99999999999"];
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
    let steps = with_step("CREATE TABLE extra (x INTEGER);");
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
            "database error",
        ]
    );
    assert!(std::error::Error::source(&errors[0]).is_none());
}

#[test]
fn the_linked_sqlite_is_supported() {
    let conn = memory();
    let version = super::check_sqlite_version(&conn).expect("supported SQLite");
    assert!(version >= crate::index::schema::MIN_SQLITE_VERSION);
}
