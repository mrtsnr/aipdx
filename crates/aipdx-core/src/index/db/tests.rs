//! Opening the index: the data directory, the files it creates and their modes, the
//! read-only open while another handle holds the writer lock, the writer connection and
//! its settings, and errors without paths.

use std::fs;
use std::path::PathBuf;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::limits::Limit;
use rusqlite::{Connection, ErrorCode};
use tempfile::TempDir;

use super::{
    DbError, IndexDb, IndexWriter, Setting, WRITER_FLAGS, open_writer_connection, settings,
};
#[cfg(unix)]
use crate::index::fsmode::ModeRepair;
use crate::index::fsmode::{DATABASE_FILE, DataDir, IndexFile, LOCK_FILE};
use crate::index::lock::{LockAttempt, WriterLock};
use crate::index::migrate::{migrate, schema_version};
use crate::index::schema::SCHEMA_VERSION;
use crate::testutil::{child_dir, retry_until_released, run_child};
#[cfg(unix)]
use crate::testutil::{mode_of, run_child_without_mask, set_mode};

/// Bytes of a file that stands where the data directory should be.
const CONTENT: &str = "not a directory";
/// Copies of [`CONTENT`] that fill more than the header of a database file.
const PAGE_OF_TEXT: usize = 64;
#[cfg(unix)]
const OWNER_ONLY_DIR: u32 = 0o700;
#[cfg(unix)]
const OWNER_ONLY_FILE: u32 = 0o600;
/// Mode of a file created without an explicit mode and without a creation mask.
#[cfg(unix)]
const UNMASKED_FILE: u32 = 0o666;
/// A common mode of a file that others may read.
#[cfg(unix)]
const READABLE_BY_ALL: u32 = 0o644;
/// A common mode of a directory that others may enter.
#[cfg(unix)]
const OPEN_DIR: u32 = 0o755;
/// Every whole-number setting of the writer, as the design of the index gives it: a
/// busy timeout of 5 s, foreign keys and secure delete on, writes allowed, a 64 MiB
/// page cache (negative: in KiB), no memory mapping, a 64 MiB journal size limit and
/// `synchronous=NORMAL`.
const WRITER_SETTINGS: [(&str, i64); 8] = [
    ("busy_timeout", 5000),
    ("foreign_keys", 1),
    ("secure_delete", 1),
    ("query_only", 0),
    ("cache_size", -65_536),
    ("mmap_size", 0),
    ("journal_size_limit", 67_108_864),
    ("synchronous", 1),
];
/// `PRAGMA auto_vacuum` in incremental mode.
const INCREMENTAL_AUTO_VACUUM: i64 = 2;
/// The reply of `PRAGMA journal_mode` in write-ahead log mode.
const WAL: &str = "wal";
/// How long a test waits for a value that a drop sends.
const DROP_TIMEOUT: Duration = Duration::from_secs(5);
/// Progress handler interval: large enough never to run during the test.
const PROBE_OPS: i32 = 1_000_000;

/// The writer of a new index in `root`; the lock stays held while it lives.
fn new_writer(root: &TempDir) -> IndexWriter {
    IndexDb::open(root.path())
        .expect("open the index")
        .take_writer()
        .expect("the writer of a new index")
}

fn pragma_integer(conn: &Connection, pragma: &str) -> i64 {
    conn.pragma_query_value(None, pragma, |row| row.get(0))
        .expect("read a pragma")
}

fn pragma_text(conn: &Connection, pragma: &str) -> String {
    conn.pragma_query_value(None, pragma, |row| row.get(0))
        .expect("read a pragma")
}

/// Sends whether the writer lock of `dir` is held by another handle when it is
/// dropped: a connection drops it while it closes.
struct LockProbe {
    dir: PathBuf,
    held: Sender<bool>,
}

impl LockProbe {
    /// The reply of a progress handler that lets every statement go on.
    fn interrupts(&self) -> bool {
        false
    }
}

impl Drop for LockProbe {
    fn drop(&mut self) {
        let dir = DataDir::prepare(&self.dir).expect("prepare").0;
        let attempt = WriterLock::try_acquire(&dir).expect("try the lock").0;
        let held = matches!(attempt, LockAttempt::HeldElsewhere);
        self.held.send(held).expect("send the probe result");
    }
}

/// Takes the writer lock of `root` the way another handle would, without creating
/// any index file.
fn hold_the_lock(root: &TempDir) -> WriterLock {
    let dir = DataDir::prepare(root.path())
        .expect("prepare the data directory")
        .0;
    match WriterLock::try_acquire(&dir).expect("try the lock").0 {
        LockAttempt::Acquired(lock) => lock,
        LockAttempt::HeldElsewhere => panic!("the lock of a new directory is free"),
    }
}

#[cfg(unix)]
#[test]
fn creates_owner_only_files_in_a_fresh_process() {
    let root = TempDir::new().expect("temporary directory");
    run_child_without_mask(
        module_path!(),
        "child_creates_owner_only_files",
        root.path(),
    );
}

/// Runs only in the process started by the test above, whose creation mask removes
/// nothing: every mode seen here is the one the code asked for.
#[cfg(unix)]
#[test]
#[ignore = "runs only as the child process of another test"]
fn child_creates_owner_only_files() {
    let Some(root) = child_dir() else {
        return;
    };
    let probe = root.join("probe");
    fs::write(&probe, CONTENT).expect("write a probe file");
    assert_eq!(
        mode_of(&probe),
        UNMASKED_FILE,
        "the creation mask is not empty"
    );
    let parent = root.join("parent");
    let data = parent.join("data");

    let mut db = IndexDb::open(&data).expect("open the index");
    let mut writer = db.take_writer().expect("the writer");
    // The first read in write-ahead log mode creates the log files, with the mode of
    // the database file.
    assert_eq!(schema_version(writer.connection()), Ok(SCHEMA_VERSION));

    assert_eq!(mode_of(&data.join("index.db-wal")), OWNER_ONLY_FILE);
    assert_eq!(mode_of(&data.join("index.db-shm")), OWNER_ONLY_FILE);
    assert_eq!(mode_of(&parent), OWNER_ONLY_DIR);
    assert_eq!(mode_of(&data), OWNER_ONLY_DIR);
    assert_eq!(mode_of(&data.join(DATABASE_FILE)), OWNER_ONLY_FILE);
    assert_eq!(mode_of(&data.join(LOCK_FILE)), OWNER_ONLY_FILE);
    assert_eq!(db.mode_repairs(), []);
    assert!(!db.is_readonly());
}

#[test]
fn second_open_is_read_only() {
    let root = TempDir::new().expect("temporary directory");

    let mut first = IndexDb::open(root.path()).expect("open the index");
    let mut second = IndexDb::open(root.path()).expect("open it again");

    assert!(!first.is_readonly());
    assert!(second.is_readonly());
    assert!(second.take_writer().is_none());
    assert!(first.take_writer().is_some());
    assert!(first.take_writer().is_none(), "the writer is taken once");
}

#[test]
fn dropping_the_index_releases_the_writer_lock() {
    let root = TempDir::new().expect("temporary directory");
    let first = IndexDb::open(root.path()).expect("open the index");
    assert!(!first.is_readonly());

    drop(first);

    retry_until_released(|| {
        let db = IndexDb::open(root.path()).expect("open it again");
        (!db.is_readonly()).then_some(db)
    });
}

#[test]
fn another_process_opens_read_only() {
    let root = TempDir::new().expect("temporary directory");
    let db = IndexDb::open(root.path()).expect("open the index");
    assert!(!db.is_readonly());

    run_child(module_path!(), "child_expects_read_only", root.path());
}

/// Runs only in the process started by the test above, which holds the writer lock.
#[test]
#[ignore = "runs only as the child process of another test"]
fn child_expects_read_only() {
    let Some(root) = child_dir() else {
        return;
    };

    let db = IndexDb::open(&root).expect("open the index");

    assert!(db.is_readonly());
}

#[test]
fn read_only_open_creates_nothing() {
    let root = TempDir::new().expect("temporary directory");
    let _lock = hold_the_lock(&root);

    let db = IndexDb::open(root.path()).expect("open the index");

    assert!(db.is_readonly());
    let names: Vec<_> = fs::read_dir(root.path())
        .expect("list the directory")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(names, [LOCK_FILE]);
}

#[cfg(unix)]
#[test]
fn read_only_open_changes_no_index_file_mode() {
    let root = TempDir::new().expect("temporary directory");
    let _lock = hold_the_lock(&root);
    let database = root.path().join(DATABASE_FILE);
    let lock_file = root.path().join(LOCK_FILE);
    fs::write(&database, CONTENT).expect("write the database file");
    set_mode(&database, READABLE_BY_ALL);
    set_mode(&lock_file, READABLE_BY_ALL);
    set_mode(root.path(), OPEN_DIR);

    let db = IndexDb::open(root.path()).expect("open the index");

    assert!(db.is_readonly());
    assert_eq!(mode_of(&database), READABLE_BY_ALL);
    // The lock file has to be opened to try the lock; it and its directory are set.
    assert_eq!(mode_of(&lock_file), OWNER_ONLY_FILE);
    assert_eq!(mode_of(root.path()), OWNER_ONLY_DIR);
    assert_eq!(
        db.mode_repairs(),
        [
            ModeRepair {
                file: IndexFile::DataDir,
                previous_mode: OPEN_DIR,
            },
            ModeRepair {
                file: IndexFile::Lock,
                previous_mode: READABLE_BY_ALL,
            },
        ]
    );
}

#[cfg(unix)]
#[test]
fn reports_every_mode_it_replaced() {
    let root = TempDir::new().expect("temporary directory");
    let data = root.path().join("data");
    fs::create_dir(&data).expect("create the directory");
    for name in [LOCK_FILE, DATABASE_FILE, "index.db-wal"] {
        let path = data.join(name);
        // Empty: a new database, which the writer then opens.
        fs::write(&path, "").expect("write a file of the index");
        set_mode(&path, READABLE_BY_ALL);
    }
    set_mode(&data, OPEN_DIR);
    let expected = [
        (IndexFile::DataDir, OPEN_DIR),
        (IndexFile::Lock, READABLE_BY_ALL),
        (IndexFile::Database, READABLE_BY_ALL),
        (IndexFile::Wal, READABLE_BY_ALL),
    ];

    let db = IndexDb::open(&data).expect("open the index");

    assert!(!db.is_readonly());
    let repairs = db.mode_repairs();
    assert_eq!(repairs.len(), expected.len(), "{repairs:?}");
    for (file, previous_mode) in expected {
        let repair = ModeRepair {
            file,
            previous_mode,
        };
        assert!(repairs.contains(&repair), "{repair:?} in {repairs:?}");
    }
}

#[cfg(unix)]
#[test]
fn resolves_a_linked_data_directory() {
    let root = TempDir::new().expect("temporary directory");
    let real = root.path().join("real");
    fs::create_dir(&real).expect("create the directory");
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&real, &link).expect("link the directory");

    let mut db = IndexDb::open(&link).expect("open the index");

    assert_eq!(db.data_dir(), fs::canonicalize(&real).expect("resolve"));
    assert!(real.join(DATABASE_FILE).is_file());
    // SQLite refuses a link in any component, so the writer opened the resolved path.
    assert!(db.take_writer().is_some());
}

#[test]
fn errors_name_no_path() {
    let root = TempDir::new().expect("temporary directory");
    let file = root.path().join("data");
    fs::write(&file, CONTENT).expect("write a file");
    let below_a_file = file.join("data");
    let blocked = root.path().join("blocked");
    fs::create_dir_all(blocked.join(DATABASE_FILE)).expect("a directory as database");
    let no_lock = root.path().join("no-lock");
    fs::create_dir_all(no_lock.join(LOCK_FILE)).expect("a directory as lock file");
    let not_a_database = root.path().join("not-a-database");
    fs::create_dir(&not_a_database).expect("create the directory");
    fs::write(
        not_a_database.join(DATABASE_FILE),
        CONTENT.repeat(PAGE_OF_TEXT),
    )
    .expect("write the database file");
    let missing = root.path().join(DATABASE_FILE);

    let errors = [
        IndexDb::open(&file).err(),
        IndexDb::open(&below_a_file).err(),
        IndexDb::open(&blocked).err(),
        IndexDb::open(&no_lock).err(),
        IndexDb::open(&not_a_database).err(),
        open_writer_connection(&missing).err(),
    ];

    assert_eq!(errors[0], Some(DbError::NotADirectory));
    assert!(matches!(errors[1], Some(DbError::DataDir(_))));
    assert!(matches!(
        errors[2],
        Some(DbError::NotARegularFile(IndexFile::Database) | DbError::File(IndexFile::Database, _))
    ));
    assert!(matches!(errors[3], Some(DbError::File(IndexFile::Lock, _))));
    assert!(matches!(errors[4], Some(DbError::Database(_))));
    assert!(matches!(errors[5], Some(DbError::Database(_))));
    // The error that SQLite reports through rusqlite names the path.
    let raw = Connection::open_with_flags(&missing, WRITER_FLAGS).expect_err("missing file");
    assert!(
        raw.to_string()
            .contains(root.path().to_string_lossy().as_ref()),
        "{raw}"
    );
    let root_text = root.path().to_string_lossy();
    for error in errors.into_iter().flatten() {
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains(root_text.as_ref()), "{text}");
            assert!(!text.contains('/') && !text.contains('\\'), "{text}");
        }
    }
}

#[test]
fn writer_has_every_setting() {
    let root = TempDir::new().expect("temporary directory");
    let mut writer = new_writer(&root);
    let conn = writer.connection();

    let attached = conn.limit(Limit::SQLITE_LIMIT_ATTACHED).expect("limit");
    assert_eq!(attached, 0, "no attached database");
    for config in [
        DbConfig::SQLITE_DBCONFIG_DQS_DDL,
        DbConfig::SQLITE_DBCONFIG_DQS_DML,
    ] {
        assert!(!conn.db_config(config).expect("read"), "{config:?}");
    }
    for (pragma, value) in WRITER_SETTINGS {
        assert_eq!(pragma_integer(conn, pragma), value, "{pragma}");
    }
    assert_eq!(pragma_text(conn, "journal_mode"), WAL);
}

#[test]
fn no_connection_can_open_another_database() {
    let root = TempDir::new().expect("temporary directory");
    let outside = TempDir::new().expect("temporary directory");
    let other = outside.path().join("other.db");
    let copy = outside.path().join("copy.db");
    let mut writer = new_writer(&root);
    let conn = writer.connection();

    let other_path = other.to_str().expect("a UTF-8 path");
    let copy_path = copy.to_str().expect("a UTF-8 path");
    let attach = conn.execute("ATTACH DATABASE ?1 AS other", [other_path]);
    let vacuum = conn.execute("VACUUM INTO ?1", [copy_path]);

    assert!(attach.is_err(), "{attach:?}");
    assert!(vacuum.is_err(), "{vacuum:?}");
    assert!(!other.exists());
    assert!(!copy.exists());
}

#[test]
fn double_quoted_strings_are_not_literals() {
    let root = TempDir::new().expect("temporary directory");
    let mut writer = new_writer(&root);
    let conn = writer.connection();

    let select = conn.query_row("SELECT \"no_such_column\"", [], |row| {
        row.get::<_, String>(0)
    });
    let create = conn.execute_batch("CREATE TABLE probe (x CHECK (x <> \"no_such_column\"))");

    assert!(select.is_err(), "{select:?}");
    assert!(create.is_err(), "{create:?}");
}

/// Statements that each undo one setting of the writer.
const SQL_CHANGES: [(&str, Setting); 8] = [
    ("PRAGMA foreign_keys = 0", Setting::ForeignKeys),
    ("PRAGMA secure_delete = 0", Setting::SecureDelete),
    ("PRAGMA query_only = 1", Setting::QueryOnly),
    ("PRAGMA cache_size = -2000", Setting::CacheSize),
    ("PRAGMA mmap_size = 4096", Setting::MmapSize),
    ("PRAGMA journal_size_limit = -1", Setting::JournalSizeLimit),
    ("PRAGMA synchronous = 2", Setting::Synchronous),
    ("PRAGMA journal_mode = DELETE", Setting::JournalMode),
];

#[test]
fn verify_names_the_setting_that_differs() {
    for (sql, setting) in SQL_CHANGES {
        assert_verify_finds(setting, |conn| {
            conn.execute_batch(sql).expect("change a setting");
        });
    }
    assert_verify_finds(Setting::DatabaseLimit, |conn| {
        conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 1)
            .expect("set the limit");
    });
    for config in [
        DbConfig::SQLITE_DBCONFIG_DQS_DDL,
        DbConfig::SQLITE_DBCONFIG_DQS_DML,
    ] {
        assert_verify_finds(Setting::DoubleQuotedStrings, |conn| {
            conn.set_db_config(config, true).expect("allow them");
        });
    }
    assert_verify_finds(Setting::BusyTimeout, |conn| {
        conn.busy_timeout(Duration::from_secs(1))
            .expect("set the timeout");
    });
}

/// Undoes one setting of a new writer through `change` and checks that verifying the
/// writer names `setting`.
fn assert_verify_finds(setting: Setting, change: impl FnOnce(&Connection)) {
    let root = TempDir::new().expect("temporary directory");
    let mut writer = new_writer(&root);
    let conn = writer.connection();
    assert_eq!(settings::verify_writer(conn), Ok(()));

    change(conn);

    assert_eq!(
        settings::verify_writer(conn),
        Err(DbError::Setting(setting)),
        "{setting:?}"
    );
}

#[test]
fn a_wal_reply_other_than_wal_fails() {
    let conn = Connection::open_in_memory().expect("in-memory database");

    let result = settings::enable_wal(&conn);

    assert_eq!(result, Err(DbError::Setting(Setting::JournalMode)));
}

#[test]
fn migrates_before_switching_to_wal() {
    let root = TempDir::new().expect("temporary directory");
    let outside = TempDir::new().expect("temporary directory");
    let mut reference = Connection::open(outside.path().join(DATABASE_FILE)).expect("create");
    migrate(&mut reference).expect("migrate in rollback mode");

    let mut writer = new_writer(&root);

    let conn = writer.connection();
    assert_eq!(schema_version(conn), Ok(SCHEMA_VERSION));
    assert_eq!(pragma_integer(conn, "auto_vacuum"), INCREMENTAL_AUTO_VACUUM);
    assert_eq!(pragma_text(conn, "journal_mode"), WAL);
    // A `VACUUM` adds one to the schema cookie: the cookie of a database migrated in
    // rollback mode shows that the new database needed none.
    assert_eq!(
        pragma_integer(conn, "schema_version"),
        pragma_integer(&reference, "schema_version")
    );
}

#[test]
fn reopens_a_current_database() {
    let root = TempDir::new().expect("temporary directory");
    let mut writer = new_writer(&root);
    writer
        .connection()
        .execute("INSERT INTO meta (key, value) VALUES ('probe', 'kept')", [])
        .expect("write a row");
    drop(writer);

    let mut db = retry_until_released(|| {
        let db = IndexDb::open(root.path()).expect("open it again");
        (!db.is_readonly()).then_some(db)
    });

    let mut writer = db.take_writer().expect("the writer");
    let conn = writer.connection();
    assert_eq!(schema_version(conn), Ok(SCHEMA_VERSION));
    let kept: String = conn
        .query_row("SELECT value FROM meta WHERE key = 'probe'", [], |row| {
            row.get(0)
        })
        .expect("the row is kept");
    assert_eq!(kept, "kept");
    assert_eq!(settings::verify_writer(conn), Ok(()));
}

#[test]
fn writer_never_creates_the_database_file() {
    let root = TempDir::new().expect("temporary directory");
    let path = root.path().join(DATABASE_FILE);

    let error = open_writer_connection(&path).err();

    assert!(
        matches!(error, Some(DbError::Database(failure)) if failure.code == Some(ErrorCode::CannotOpen)),
        "{error:?}"
    );
    assert!(!path.exists());
}

#[test]
fn refuses_a_database_file_that_is_not_a_database() {
    let root = TempDir::new().expect("temporary directory");
    let path = root.path().join(DATABASE_FILE);
    let content = CONTENT.repeat(PAGE_OF_TEXT);
    fs::write(&path, &content).expect("write the database file");

    let error = IndexDb::open(root.path()).err();

    assert!(
        matches!(error, Some(DbError::Database(failure)) if failure.code == Some(ErrorCode::NotADatabase)),
        "{error:?}"
    );
    assert_eq!(fs::read_to_string(&path).expect("read the file"), content);
}

#[cfg(unix)]
#[test]
fn refuses_a_path_through_a_link() {
    let root = TempDir::new().expect("temporary directory");
    let real = root.path().join("real");
    fs::create_dir(&real).expect("create the directory");
    fs::write(real.join(DATABASE_FILE), "").expect("create the database file");
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&real, &link).expect("link the directory");

    let error = open_writer_connection(&link.join(DATABASE_FILE)).err();

    assert!(
        matches!(
            error,
            Some(DbError::Database(failure))
                if failure.extended_code == Some(rusqlite::ffi::SQLITE_CANTOPEN_SYMLINK)
        ),
        "{error:?}"
    );
}

#[test]
fn the_writer_keeps_the_lock_after_the_index_is_dropped() {
    let root = TempDir::new().expect("temporary directory");
    let writer = new_writer(&root);

    let second = IndexDb::open(root.path()).expect("open it again");
    assert!(second.is_readonly(), "the writer still holds the lock");
    drop(second);
    drop(writer);

    retry_until_released(|| {
        let db = IndexDb::open(root.path()).expect("open it again");
        (!db.is_readonly()).then_some(db)
    });
}

#[test]
fn the_connection_closes_before_the_lock_is_released() {
    let root = TempDir::new().expect("temporary directory");
    // The writer alone holds the lock once the index is dropped.
    let mut writer = new_writer(&root);
    let (held, result) = mpsc::channel();
    let probe = LockProbe {
        dir: root.path().to_path_buf(),
        held,
    };
    writer
        .connection()
        .progress_handler(PROBE_OPS, Some(move || probe.interrupts()))
        .expect("set a progress handler");

    drop(writer);

    assert_eq!(result.recv_timeout(DROP_TIMEOUT), Ok(true));
}

/// Statements of another program that write the first page of a database without
/// tables, which fixes its auto-vacuum mode.
const FIRST_PAGE_WRITERS: [&str; 2] = ["PRAGMA journal_mode = WAL", "PRAGMA user_version = 1"];

#[test]
fn migrates_an_empty_database_another_program_wrote() {
    for sql in FIRST_PAGE_WRITERS {
        let root = TempDir::new().expect("temporary directory");
        let path = root.path().join(DATABASE_FILE);
        let conn = Connection::open(&path).expect("create a database");
        conn.execute_batch(sql).expect("write the first page");
        assert_eq!(pragma_integer(&conn, "auto_vacuum"), 0, "{sql}");
        drop(conn);

        let mut writer = new_writer(&root);

        let conn = writer.connection();
        assert_eq!(schema_version(conn), Ok(SCHEMA_VERSION), "{sql}");
        assert_eq!(
            pragma_integer(conn, "auto_vacuum"),
            INCREMENTAL_AUTO_VACUUM,
            "{sql}"
        );
        assert_eq!(settings::verify_writer(conn), Ok(()), "{sql}");
    }
}
