//! Opening the index: the data directory, the files it creates and their modes, the
//! read-only open while another handle holds the writer lock, the writer connection and
//! its settings, and errors without paths.

use std::ffi::OsString;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender, TryRecvError};
use std::sync::{Arc, Barrier};
use std::thread;
use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::limits::Limit;
use rusqlite::{Connection, ErrorCode, OpenFlags, OptionalExtension, ffi};
use tempfile::TempDir;

use super::{
    DbError, IndexDb, IndexWriter, READER_FLAGS, Setting, WRITER_FLAGS, open_reader_connection,
    open_writer_connection, reset_reader, set_up_reader, set_up_writer, settings,
};
#[cfg(unix)]
use crate::index::fsmode::ModeRepair;
use crate::index::fsmode::{DATABASE_FILE, DataDir, IndexFile, LOCK_FILE};
use crate::index::lock::{LockAttempt, WriterLock};
use crate::index::migrate::{SchemaError, migrate, schema_version};
use crate::index::pool::ReaderPool;
use crate::index::schema::{META_SCHEMA_VERSION_KEY, SCHEMA_VERSION};
use crate::testutil::{child_dir, retry_until_released, run_child, take_reader};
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
/// Every whole-number setting of a reader, as the design of the index gives it: the
/// busy timeout, foreign keys and secure delete of the writer, writes refused, a
/// 16 MiB page cache (negative: in KiB) and 256 MiB read through memory mapping.
const READER_SETTINGS: [(&str, i64); 6] = [
    ("busy_timeout", 5000),
    ("foreign_keys", 1),
    ("secure_delete", 1),
    ("query_only", 1),
    ("cache_size", -16_384),
    ("mmap_size", 268_435_456),
];
/// Statements that each change one whole-number setting of a reader, in the order of
/// [`READER_SETTINGS`], with the value each one sets.
const READER_SQL_CHANGES: [(&str, i64); 6] = [
    ("PRAGMA busy_timeout = 1000", 1000),
    ("PRAGMA foreign_keys = 0", 0),
    ("PRAGMA secure_delete = 0", 0),
    ("PRAGMA query_only = 0", 0),
    ("PRAGMA cache_size = -2000", -2000),
    ("PRAGMA mmap_size = 4096", 4096),
];
/// A limit on attached databases that lets a connection attach some.
const RAISED_ATTACH_LIMIT: i32 = 10;
/// Both settings that let SQLite read double-quoted text as a string.
const DOUBLE_QUOTED_STRINGS: [DbConfig; 2] = [
    DbConfig::SQLITE_DBCONFIG_DQS_DDL,
    DbConfig::SQLITE_DBCONFIG_DQS_DML,
];
/// Starts a transaction, which takes its snapshot at its first read.
const BEGIN_SQL: &str = "BEGIN";
/// The pragmas that a reader reads back, in order, after the attach limit and the
/// double-quoted strings, which it reads without SQL.
const VERIFIED_READER_PRAGMAS: [&str; 6] = [
    "busy_timeout",
    "foreign_keys",
    "secure_delete",
    "query_only",
    "cache_size",
    "mmap_size",
];
/// A statement that writes the database.
const WRITE_SQL: &str = "CREATE TABLE probe (x)";
/// `PRAGMA auto_vacuum` in full mode.
const FULL_AUTO_VACUUM: i64 = 1;
/// `PRAGMA auto_vacuum` in incremental mode.
const INCREMENTAL_AUTO_VACUUM: i64 = 2;
/// The reply of `PRAGMA journal_mode` in write-ahead log mode.
const WAL: &str = "wal";
/// The reply of `PRAGMA journal_mode` in the default rollback journal mode.
const ROLLBACK_JOURNAL: &str = "delete";
/// The rollback journal of the database file.
const JOURNAL_FILE: &str = "index.db-journal";
/// The write-ahead log of the database file.
const WAL_FILE: &str = "index.db-wal";
/// The shared memory file of the write-ahead log.
#[cfg(unix)]
const SHARED_MEMORY_FILE: &str = "index.db-shm";
/// A row that the writer commits and readers look for.
const PROBE: (&str, &str) = ("probe", "kept");
/// A row that the writer commits while a reader is out.
const LATER: (&str, &str) = ("later", "seen");
/// What stands for the mode of a file on a system without modes.
#[cfg(not(unix))]
const NO_MODE: u32 = 0;
/// Starts a transaction that writes far more pages than a cache of the smallest size
/// holds, and leaves it open.
const SPILLING_TRANSACTION: &str = "PRAGMA cache_size = 1;
    BEGIN IMMEDIATE;
    CREATE TABLE filler (body BLOB);
    WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 500)
    INSERT INTO filler SELECT zeroblob(1000) FROM n;";
/// Opens a database file without writing it.
const READ_ONLY_FLAGS: OpenFlags =
    OpenFlags::SQLITE_OPEN_READ_ONLY.union(OpenFlags::SQLITE_OPEN_NO_MUTEX);
/// Reads the schema, which needs a consistent database file.
const COUNT_SCHEMA_SQL: &str = "SELECT count(*) FROM sqlite_master";
const JOURNAL_MODE: &str = "journal_mode";
const SYNCHRONOUS: &str = "synchronous";
/// The pragmas that the writer reads back, in order, after the attach limit and the
/// double-quoted strings, which it reads without SQL.
const VERIFIED_PRAGMAS: [&str; 9] = [
    "busy_timeout",
    "foreign_keys",
    "secure_delete",
    "query_only",
    "cache_size",
    "mmap_size",
    "journal_size_limit",
    SYNCHRONOUS,
    JOURNAL_MODE,
];
/// How SQLite's message begins when a connection would attach more databases than
/// its limit allows.
const ATTACH_LIMIT_MESSAGE: &str = "too many attached databases";
/// How long a test waits for a value that a drop sends.
const DROP_TIMEOUT: Duration = Duration::from_secs(5);
/// Progress handler interval: large enough never to run during the test.
const PROBE_OPS: i32 = 1_000_000;
/// How many readers the index opens, as its design gives it.
const READERS: usize = 2;
/// How long a test waits for a value that a thread with a reader sends.
const READ_TIMEOUT: Duration = Duration::from_secs(5);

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

/// Every byte of a test file. The shortcuts that read a whole file are off limits in
/// the crate, tests included.
fn read_bytes(path: &Path) -> Vec<u8> {
    let mut bytes = Vec::new();
    fs::OpenOptions::new()
        .read(true)
        .open(path)
        .and_then(|mut file| file.read_to_end(&mut bytes))
        .expect("read a test file");
    bytes
}

/// Sends its name and whether the writer lock of `dir` is held by another handle when
/// it is dropped: a connection drops it while it closes.
struct LockProbe {
    dir: PathBuf,
    name: &'static str,
    held: Sender<(&'static str, bool)>,
}

impl LockProbe {
    /// The reply of a progress handler that lets every statement go on.
    fn interrupts(&self) -> bool {
        false
    }

    /// Whether another handle holds the writer lock; `None` when the directory is gone
    /// or the lock cannot be tried. A directory removed after the check but before the
    /// lock file is open can be created again, or, when its removal is under way, be
    /// left behind with an empty lock file in it.
    fn lock_is_held(&self) -> Option<bool> {
        if !self.dir.is_dir() {
            return None;
        }
        let dir = DataDir::prepare(&self.dir).ok()?.0;
        let attempt = WriterLock::try_acquire(&dir).ok()?.0;
        Some(matches!(attempt, LockAttempt::HeldElsewhere))
    }
}

impl Drop for LockProbe {
    fn drop(&mut self) {
        // A probe dropped after its test is over may find its directory gone and has
        // no one to tell, and the connection drops it in a function that cannot
        // unwind: a panic here would abort every test still running.
        if let Some(held) = self.lock_is_held() {
            self.held.send((self.name, held)).ok();
        }
    }
}

/// Takes the writer lock of `root` the way another handle would, without creating
/// any index file; `None` while another handle holds it.
fn try_to_hold_the_lock(root: &Path) -> Option<WriterLock> {
    let dir = DataDir::prepare(root)
        .expect("prepare the data directory")
        .0;
    match WriterLock::try_acquire(&dir).expect("try the lock").0 {
        LockAttempt::Acquired(lock) => Some(lock),
        LockAttempt::HeldElsewhere => None,
    }
}

/// Takes the free writer lock of a new directory the way another handle would.
fn hold_the_lock(root: &Path) -> WriterLock {
    try_to_hold_the_lock(root).expect("the lock of a new directory is free")
}

/// The value of `key` in the `meta` table; `None` when it has no such row.
fn meta_value(conn: &Connection, key: &str) -> Option<String> {
    conn.query_row("SELECT value FROM meta WHERE key = ?1", [key], |row| {
        row.get(0)
    })
    .optional()
    .expect("read the meta table")
}

/// Commits a row of the `meta` table.
fn write_meta(writer: &mut IndexWriter, (key, value): (&str, &str)) {
    writer
        .connection()
        .execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)",
            [key, value],
        )
        .expect("write a row");
}

/// The length and a digest of the bytes of a test file, which tell two contents apart
/// and keep a failure message short.
fn digest(path: &Path) -> (usize, u64) {
    let bytes = read_bytes(path);
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    (bytes.len(), hasher.finish())
}

/// What a data directory holds, as far as an open that writes nothing must keep it.
#[derive(Debug, PartialEq)]
struct IndexFiles {
    /// The name and the mode of every entry, sorted.
    entries: Vec<(OsString, u32)>,
    /// The length and a digest of the database file and of its write-ahead log. The
    /// shared memory file of the log is left out: every reader of the log writes to it.
    contents: [(usize, u64); 2],
}

/// The entries of the data directory `dir` and the content of its database files.
fn index_files(dir: &Path) -> IndexFiles {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .expect("list the directory")
        .map(|entry| {
            let path = entry.expect("an entry").path();
            let name = path.file_name().expect("a name").to_owned();
            (name, mode_or_none(&path))
        })
        .collect();
    entries.sort();
    let contents = [DATABASE_FILE, WAL_FILE].map(|name| digest(&dir.join(name)));
    IndexFiles { entries, contents }
}

#[cfg(unix)]
fn mode_or_none(path: &Path) -> u32 {
    mode_of(path)
}

#[cfg(not(unix))]
fn mode_or_none(_path: &Path) -> u32 {
    NO_MODE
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
    let reader = take_reader(&second.reader_pool());
    assert_eq!(schema_version(reader.connection()), Ok(SCHEMA_VERSION));
    drop(reader);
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
    let mut db = IndexDb::open(root.path()).expect("open the index");
    let mut writer = db.take_writer().expect("the writer");
    write_meta(&mut writer, PROBE);
    let before = index_files(root.path());

    run_child(module_path!(), "child_expects_read_only", root.path());

    assert_eq!(index_files(root.path()), before);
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
    check_both_readers(&db.reader_pool(), |conn| {
        assert_eq!(meta_value(conn, PROBE.0).as_deref(), Some(PROBE.1));
    });
}

#[test]
fn read_only_readers_see_what_the_writer_commits_and_change_no_file() {
    let root = TempDir::new().expect("temporary directory");
    let mut db = IndexDb::open(root.path()).expect("open the index");
    let mut writer = db.take_writer().expect("the writer");
    write_meta(&mut writer, PROBE);
    let before = index_files(root.path());

    let read_only = IndexDb::open(root.path()).expect("open it again");

    assert!(read_only.is_readonly());
    check_both_readers(&read_only.reader_pool(), |conn| {
        assert_eq!(meta_value(conn, PROBE.0).as_deref(), Some(PROBE.1));
    });
    assert_eq!(index_files(root.path()), before);
    let reader = take_reader(&read_only.reader_pool());
    write_meta(&mut writer, LATER);
    assert_eq!(
        meta_value(reader.connection(), LATER.0).as_deref(),
        Some(LATER.1)
    );
}

#[test]
fn read_only_open_refuses_a_newer_schema() {
    let root = TempDir::new().expect("temporary directory");
    let mut db = IndexDb::open(root.path()).expect("open the index");
    let mut writer = db.take_writer().expect("the writer");
    let newer = SCHEMA_VERSION + 1;
    writer
        .connection()
        .execute(
            "UPDATE meta SET value = ?1 WHERE key = ?2",
            (newer.to_string(), META_SCHEMA_VERSION_KEY),
        )
        .expect("record a newer version");

    let error = IndexDb::open(root.path()).err();

    let newer_schema = SchemaError::NewerSchema {
        found: newer,
        supported: SCHEMA_VERSION,
    };
    assert_eq!(error, Some(DbError::Schema(newer_schema)));
}

#[test]
fn read_only_open_refuses_the_database_of_another_program_unchanged() {
    let root = TempDir::new().expect("temporary directory");
    let path = root.path().join(DATABASE_FILE);
    let conn = Connection::open(&path).expect("create a database");
    conn.execute_batch("CREATE TABLE notes (body TEXT)")
        .expect("create a table");
    drop(conn);
    let before = read_bytes(&path);
    let _lock = hold_the_lock(root.path());

    let error = IndexDb::open(root.path()).err();

    assert_eq!(error, Some(DbError::Schema(SchemaError::UnknownDatabase)));
    assert_eq!(read_bytes(&path), before);
}

#[test]
fn read_only_open_refuses_a_directory_in_place_of_the_database() {
    let root = TempDir::new().expect("temporary directory");
    fs::create_dir(root.path().join(DATABASE_FILE)).expect("create a directory");
    let _lock = hold_the_lock(root.path());

    let error = IndexDb::open(root.path()).err();

    assert_eq!(error, Some(DbError::NotARegularFile(IndexFile::Database)));
}

#[cfg(unix)]
#[test]
fn read_only_open_refuses_a_link_in_place_of_the_database() {
    let root = TempDir::new().expect("temporary directory");
    let elsewhere = TempDir::new().expect("temporary directory");
    let target = elsewhere.path().join(DATABASE_FILE);
    fs::write(&target, "").expect("create a database file");
    set_mode(&target, READABLE_BY_ALL);
    std::os::unix::fs::symlink(&target, root.path().join(DATABASE_FILE)).expect("link it");
    let _lock = hold_the_lock(root.path());

    let error = IndexDb::open(root.path()).err();

    assert_eq!(error, Some(DbError::NotARegularFile(IndexFile::Database)));
    assert_eq!(mode_of(&target), READABLE_BY_ALL);
    assert_eq!(fs::read_dir(elsewhere.path()).expect("list").count(), 1);
}

#[test]
fn read_only_open_creates_nothing() {
    let root = TempDir::new().expect("temporary directory");
    let _lock = hold_the_lock(root.path());

    let error = IndexDb::open(root.path()).err();

    assert_eq!(error, Some(DbError::Missing));
    let names: Vec<_> = fs::read_dir(root.path())
        .expect("list the directory")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    assert_eq!(names, [LOCK_FILE]);
}

#[test]
fn read_only_open_leaves_the_database_file_alone() {
    let root = TempDir::new().expect("temporary directory");
    let _lock = hold_the_lock(root.path());
    let path = root.path().join(DATABASE_FILE);
    // Empty: a writer would migrate it and switch it to write-ahead log mode.
    fs::write(&path, "").expect("create the database file");

    let error = IndexDb::open(root.path()).err();

    let not_ready = DbError::NotReady {
        found: 0,
        expected: SCHEMA_VERSION,
    };
    assert_eq!(error, Some(not_ready));
    assert_eq!(fs::metadata(&path).expect("metadata").len(), 0);
    let mut names: Vec<_> = fs::read_dir(root.path())
        .expect("list the directory")
        .map(|entry| entry.expect("an entry").file_name())
        .collect();
    names.sort();
    assert_eq!(names, [LOCK_FILE, DATABASE_FILE]);
}

#[cfg(unix)]
#[test]
fn read_only_open_changes_no_index_file_mode() {
    let root = TempDir::new().expect("temporary directory");
    let mut writing = IndexDb::open(root.path()).expect("create the index");
    write_meta(writing.writer.as_mut().expect("the writer"), PROBE);
    // The writer, which used the log, closes last and removes the log files.
    drop(writing);
    let wal = root.path().join(WAL_FILE);
    let shared_memory = root.path().join(SHARED_MEMORY_FILE);
    assert!(!wal.exists() && !shared_memory.exists());
    let _lock = retry_until_released(|| try_to_hold_the_lock(root.path()));
    let database = root.path().join(DATABASE_FILE);
    let lock_file = root.path().join(LOCK_FILE);
    set_mode(&database, READABLE_BY_ALL);
    set_mode(&lock_file, READABLE_BY_ALL);
    set_mode(root.path(), OPEN_DIR);

    let db = IndexDb::open(root.path()).expect("open the index");

    assert!(db.is_readonly());
    assert_eq!(mode_of(&database), READABLE_BY_ALL);
    // SQLite creates the log files that its readers need with the mode of the database.
    assert_eq!(mode_of(&wal), READABLE_BY_ALL);
    assert_eq!(mode_of(&shared_memory), READABLE_BY_ALL);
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
    let base = canonical_root(&root);
    let missing = base.join(DATABASE_FILE);
    let absent = root.path().join("absent");
    let unready = root.path().join("unready");
    fs::create_dir(&absent).expect("create the directory");
    fs::create_dir(&unready).expect("create the directory");
    fs::write(unready.join(DATABASE_FILE), "").expect("create the database file");
    let _locks = [hold_the_lock(&absent), hold_the_lock(&unready)];

    let errors = [
        IndexDb::open(&file).err(),
        IndexDb::open(&below_a_file).err(),
        IndexDb::open(&blocked).err(),
        IndexDb::open(&no_lock).err(),
        IndexDb::open(&not_a_database).err(),
        open_writer_connection(&missing).err(),
        IndexDb::open(&absent).err(),
        IndexDb::open(&unready).err(),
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
    assert_eq!(errors[6], Some(DbError::Missing));
    assert!(matches!(errors[7], Some(DbError::NotReady { .. })));
    // The error that SQLite reports through rusqlite names the path.
    let raw = Connection::open_with_flags(&missing, WRITER_FLAGS).expect_err("missing file");
    assert!(
        raw.to_string().contains(base.to_string_lossy().as_ref()),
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

/// Checks the settings that every connection has, and the whole-number `settings`.
fn assert_settings(conn: &Connection, settings: &[(&str, i64)]) {
    let attached = conn.limit(Limit::SQLITE_LIMIT_ATTACHED).expect("limit");
    assert_eq!(attached, 0, "no attached database");
    for config in DOUBLE_QUOTED_STRINGS {
        assert!(!conn.db_config(config).expect("read"), "{config:?}");
    }
    for (pragma, value) in settings {
        assert_eq!(pragma_integer(conn, pragma), *value, "{pragma}");
    }
}

/// Takes both readers of `pool` at once and runs `check` on each. Fails, instead of
/// waiting for ever, when the pool hands out fewer at once.
fn check_both_readers(pool: &ReaderPool, check: impl Fn(&Connection)) {
    let readers = [take_reader(pool), take_reader(pool)];
    for reader in &readers {
        check(reader.connection());
    }
}

#[test]
fn writer_has_every_setting() {
    let root = TempDir::new().expect("temporary directory");
    let mut writer = new_writer(&root);
    let conn = writer.connection();

    assert_settings(conn, &WRITER_SETTINGS);
    assert_eq!(pragma_text(conn, "journal_mode"), WAL);
}

#[test]
fn every_reader_has_every_setting() {
    let root = TempDir::new().expect("temporary directory");

    let db = IndexDb::open(root.path()).expect("open the index");

    check_both_readers(&db.reader_pool(), |conn| {
        assert_settings(conn, &READER_SETTINGS);
    });
}

/// Changes every setting of a reader that its holder can change through `&Connection`,
/// and checks that each change took.
fn undo_reader_settings(conn: &Connection) {
    for (sql, _) in READER_SQL_CHANGES {
        conn.execute_batch(sql).expect("change a setting");
    }
    conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, RAISED_ATTACH_LIMIT)
        .expect("raise the limit");
    for config in DOUBLE_QUOTED_STRINGS {
        conn.set_db_config(config, true).expect("allow them");
    }
    for ((pragma, value), (_, changed)) in READER_SETTINGS.iter().zip(READER_SQL_CHANGES) {
        assert_eq!(
            pragma_integer(conn, pragma),
            changed,
            "{pragma} from {value}"
        );
    }
    let attached = conn.limit(Limit::SQLITE_LIMIT_ATTACHED).expect("limit");
    assert_eq!(attached, RAISED_ATTACH_LIMIT);
    for config in DOUBLE_QUOTED_STRINGS {
        assert!(conn.db_config(config).expect("read"), "{config:?}");
    }
}

#[test]
fn a_returned_reader_gets_every_setting_back() {
    let root = TempDir::new().expect("temporary directory");
    let db = IndexDb::open(root.path()).expect("open the index");
    let pool = db.reader_pool();
    let reader = take_reader(&pool);
    undo_reader_settings(reader.connection());

    drop(reader);

    check_both_readers(&pool, |conn| assert_settings(conn, &READER_SETTINGS));
}

#[test]
fn a_reader_left_inside_a_transaction_comes_back_without_it() {
    let root = TempDir::new().expect("temporary directory");
    let mut db = IndexDb::open(root.path()).expect("open the index");
    let mut writer = db.take_writer().expect("the writer");
    let pool = db.reader_pool();
    let reader = take_reader(&pool);
    reader
        .connection()
        .execute_batch(BEGIN_SQL)
        .expect("begin a transaction");
    // The first read fixes what the transaction sees.
    assert_eq!(meta_value(reader.connection(), LATER.0), None);

    drop(reader);
    write_meta(&mut writer, LATER);

    check_both_readers(&pool, |conn| {
        assert!(conn.is_autocommit(), "a transaction is open");
        assert_eq!(meta_value(conn, LATER.0).as_deref(), Some(LATER.1));
        conn.unchecked_transaction().expect("begin a transaction");
    });
}

/// Checks that `result` is SQLite's refusal to write.
fn assert_refused_write(result: rusqlite::Result<()>) {
    assert!(
        matches!(&result, Err(rusqlite::Error::SqliteFailure(failure, _))
            if failure.code == ErrorCode::ReadOnly),
        "{result:?}"
    );
}

#[test]
fn readers_cannot_write() {
    let root = TempDir::new().expect("temporary directory");
    let db = IndexDb::open(root.path()).expect("open the index");

    let reader = take_reader(&db.reader_pool());

    assert_refused_write(reader.connection().execute_batch(WRITE_SQL));
}

#[test]
fn query_only_alone_stops_writes() {
    let root = TempDir::new().expect("temporary directory");
    let path = canonical_root(&root).join(DATABASE_FILE);
    fs::write(&path, "").expect("create the database file");
    let conn = open_writer_connection(&path).expect("open the file for writing");

    settings::apply_reader(&conn).expect("apply the settings of a reader");

    assert_refused_write(conn.execute_batch(WRITE_SQL));
}

#[test]
fn read_only_flag_alone_stops_writes() {
    let root = TempDir::new().expect("temporary directory");
    let path = canonical_root(&root).join(DATABASE_FILE);
    fs::write(&path, "").expect("create the database file");
    let conn = open_reader_connection(&path).expect("open the file");

    conn.pragma_update(None, "query_only", false)
        .expect("allow writes");

    assert_refused_write(conn.execute_batch(WRITE_SQL));
}

#[test]
fn reader_flags_are_read_only_without_mutex_or_links() {
    let expected = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;

    assert_eq!(READER_FLAGS, expected);
}

#[test]
fn no_connection_can_open_another_database() {
    let root = TempDir::new().expect("temporary directory");
    let outside = TempDir::new().expect("temporary directory");
    let copy = outside.path().join("copy.db");
    let copy_path = copy.to_str().expect("a UTF-8 path");
    let mut db = IndexDb::open(root.path()).expect("open the index");
    let mut writer = db.take_writer().expect("the writer");
    let reader = take_reader(&db.reader_pool());

    for conn in [&*writer.connection(), reader.connection()] {
        // A database in memory needs no file: only the limit can refuse to attach it.
        let attach = conn.execute("ATTACH DATABASE ':memory:' AS other", []);
        let vacuum = conn.execute("VACUUM INTO ?1", [copy_path]);

        for result in [attach, vacuum] {
            assert!(
                matches!(&result, Err(rusqlite::Error::SqliteFailure(failure, Some(message)))
                    if failure.extended_code == ffi::SQLITE_ERROR
                        && message.starts_with(ATTACH_LIMIT_MESSAGE)),
                "{result:?}"
            );
        }
    }
    assert!(!copy.exists());
}

#[test]
fn double_quoted_strings_are_not_literals() {
    let root = TempDir::new().expect("temporary directory");
    let mut db = IndexDb::open(root.path()).expect("open the index");
    let mut writer = db.take_writer().expect("the writer");
    let reader = take_reader(&db.reader_pool());

    for conn in [&*writer.connection(), reader.connection()] {
        let select = conn.query_row("SELECT \"no_such_column\"", [], |row| {
            row.get::<_, String>(0)
        });
        assert!(select.is_err(), "{select:?}");
    }
    let create = writer
        .connection()
        .execute_batch("CREATE TABLE probe (x CHECK (x <> \"no_such_column\"))");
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
    assert_verify_finds(Setting::DatabaseLimit, attach_in_memory);
    for config in DOUBLE_QUOTED_STRINGS {
        assert_verify_finds(Setting::DoubleQuotedStrings, |conn| {
            conn.set_db_config(config, true).expect("allow them");
        });
    }
    assert_verify_finds(Setting::BusyTimeout, |conn| {
        conn.busy_timeout(Duration::from_secs(1))
            .expect("set the timeout");
    });
}

/// Attaches a database in memory, with the limit raised for it and set back after.
fn attach_in_memory(conn: &Connection) {
    conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 1)
        .expect("raise the limit");
    conn.execute_batch("ATTACH DATABASE ':memory:' AS other")
        .expect("attach a database");
    conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, 0)
        .expect("set the limit back");
}

/// A reader that comes back with a database still attached cannot be set up again,
/// so the pool closes it.
#[test]
fn a_returned_reader_with_a_database_attached_fails_its_reset() {
    let root = TempDir::new().expect("temporary directory");
    let db = IndexDb::open(root.path()).expect("open the index");
    let reader = take_reader(&db.reader_pool());
    assert_eq!(reset_reader(reader.connection()), Ok(()));

    attach_in_memory(reader.connection());

    let reset = reset_reader(reader.connection());
    assert_eq!(reset, Err(DbError::Setting(Setting::DatabaseLimit)));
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

/// What setting up a writer asks SQLite to do, as its authorizer sees it.
#[derive(Debug, PartialEq)]
enum SetUpStep {
    /// A pragma, with the value it sets or `None` when it only reads.
    Pragma(String, Option<String>),
    /// A new table of the migration.
    Table,
}

/// Sets up a writer on a new database file and returns its steps in order.
fn set_up_steps() -> Vec<SetUpStep> {
    let root = TempDir::new().expect("temporary directory");
    let path = canonical_root(&root).join(DATABASE_FILE);
    fs::write(&path, "").expect("create the database file");
    let mut conn = open_writer_connection(&path).expect("open the file");
    let (sender, steps) = mpsc::channel();
    let record = move |context: AuthContext<'_>| {
        let step = match context.action {
            AuthAction::Pragma {
                pragma_name,
                pragma_value,
            } => Some(SetUpStep::Pragma(
                pragma_name.to_owned(),
                pragma_value.map(str::to_lowercase),
            )),
            AuthAction::CreateTable { .. } => Some(SetUpStep::Table),
            _ => None,
        };
        if let Some(step) = step {
            sender.send(step).expect("record a step");
        }
        Authorization::Allow
    };
    conn.authorizer(Some(record)).expect("watch the statements");

    set_up_writer(&mut conn).expect("set up the writer");

    steps.try_iter().collect()
}

/// The migration runs with full synchronization in rollback journal mode; only then
/// the writer switches to write-ahead log mode and `synchronous=NORMAL`, and reads
/// every setting back after the last change.
#[test]
fn the_writer_set_up_reads_every_setting_back_after_the_last_change() {
    let steps = set_up_steps();

    let last_table = steps.iter().rposition(|step| *step == SetUpStep::Table);
    let switch = steps
        .iter()
        .position(|step| *step == SetUpStep::Pragma(JOURNAL_MODE.to_owned(), Some(WAL.to_owned())));
    let normal = steps
        .iter()
        .position(|step| matches!(step, SetUpStep::Pragma(name, Some(_)) if name == SYNCHRONOUS));
    assert!(last_table.is_some(), "{steps:?}");
    assert!(last_table < switch && switch < normal, "{steps:?}");
    let normal = normal.expect("synchronous is set");
    let reads: Vec<_> = VERIFIED_PRAGMAS
        .iter()
        .map(|name| SetUpStep::Pragma((*name).to_owned(), None))
        .collect();
    assert_eq!(steps[normal + 1..], reads);
}

/// Sets up a reader on a new database file and returns its steps in order.
fn reader_set_up_steps() -> Vec<SetUpStep> {
    reader_steps(set_up_reader)
}

/// Runs `set_up` on a new read-only connection and returns its steps in order.
fn reader_steps(set_up: fn(&Connection) -> Result<(), DbError>) -> Vec<SetUpStep> {
    let root = TempDir::new().expect("temporary directory");
    let path = canonical_root(&root).join(DATABASE_FILE);
    fs::write(&path, "").expect("create the database file");
    let mut conn = open_reader_connection(&path).expect("open the file");
    let (sender, steps) = mpsc::channel();
    conn.authorizer(Some(move |context: AuthContext<'_>| {
        if let AuthAction::Pragma {
            pragma_name,
            pragma_value,
        } = context.action
        {
            let step = SetUpStep::Pragma(pragma_name.to_owned(), pragma_value.map(str::to_owned));
            sender.send(step).expect("record a step");
        }
        Authorization::Allow
    }))
    .expect("watch the statements");

    set_up(&conn).expect("set up the reader");

    steps.try_iter().collect()
}

/// A reader reads every setting back after the last one it sets.
#[test]
fn the_reader_set_up_reads_every_setting_back_after_the_last_change() {
    let steps = reader_set_up_steps();

    let last_change = steps
        .iter()
        .rposition(|step| matches!(step, SetUpStep::Pragma(_, Some(_))))
        .expect("the reader sets pragmas");
    let reads: Vec<_> = VERIFIED_READER_PRAGMAS
        .iter()
        .map(|name| SetUpStep::Pragma((*name).to_owned(), None))
        .collect();
    assert_eq!(steps[last_change + 1..], reads, "{steps:?}");
}

/// A reader that comes back to the pool goes through the whole set-up of a new reader.
#[test]
fn a_returned_reader_is_set_up_again_as_a_new_one() {
    let steps = reader_steps(reset_reader);

    assert_eq!(steps, reader_set_up_steps());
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
    let path = canonical_root(&root).join(DATABASE_FILE);

    let error = open_writer_connection(&path).err();

    assert!(
        matches!(error, Some(DbError::Database(failure)) if failure.code == Some(ErrorCode::CannotOpen)),
        "{error:?}"
    );
    assert!(!path.exists());
}

/// The bundled SQLite reads a name that begins with `file:` as a URI whatever the
/// flags say, so no open can tell the URI flag apart: the flags are pinned as a set.
#[test]
fn writer_flags_are_read_write_without_mutex_or_links() {
    let expected = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;

    assert_eq!(WRITER_FLAGS, expected);
}

#[test]
fn the_writer_moves_to_another_thread() {
    let root = TempDir::new().expect("temporary directory");
    let mut writer = new_writer(&root);

    let version = thread::spawn(move || schema_version(writer.connection()))
        .join()
        .expect("the thread ends");

    assert_eq!(version, Ok(SCHEMA_VERSION));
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
    let base = canonical_root(&root);
    let real = base.join("real");
    fs::create_dir(&real).expect("create the directory");
    fs::write(real.join(DATABASE_FILE), "").expect("create the database file");
    let link = base.join("link");
    std::os::unix::fs::symlink(&real, &link).expect("link the directory");

    let error = open_writer_connection(&link.join(DATABASE_FILE)).err();

    assert!(
        matches!(
            error,
            Some(DbError::Database(failure))
                if failure.extended_code == Some(ffi::SQLITE_CANTOPEN_SYMLINK)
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

/// A connection to the database file in `base` whose progress handler reports, under
/// `name`, whether the writer lock of `root` is still held when the connection closes.
fn probed(
    open: fn(&Path) -> Result<Connection, DbError>,
    base: &Path,
    root: &TempDir,
    name: &'static str,
    held: &Sender<(&'static str, bool)>,
) -> Connection {
    let mut conn = open(&base.join(DATABASE_FILE)).expect("open the file");
    let probe = LockProbe {
        dir: root.path().to_path_buf(),
        name,
        held: held.clone(),
    };
    conn.progress_handler(PROBE_OPS, Some(move || probe.interrupts()))
        .expect("set a progress handler");
    conn
}

/// The fields of the index close its connections, the readers first, before they
/// release the lock.
#[test]
fn the_connections_of_the_index_close_before_its_lock_is_released() {
    let root = TempDir::new().expect("temporary directory");
    let base = canonical_root(&root);
    fs::write(base.join(DATABASE_FILE), "").expect("create the database file");
    let lock = hold_the_lock(root.path());
    // The writer holds a share of the lock of another directory, so that only the
    // order of the fields of the index decides when the lock of `root` is released.
    let other = TempDir::new().expect("temporary directory");
    let writer_lock = hold_the_lock(other.path());
    let (held, reports) = mpsc::channel();
    let reader = probed(open_reader_connection, &base, &root, "reader", &held);
    let conn = probed(open_writer_connection, &base, &root, "writer", &held);
    let db = IndexDb {
        readers: ReaderPool::new(vec![reader], reset_reader, None),
        writer: Some(IndexWriter {
            conn,
            _lock: Arc::new(writer_lock),
        }),
        dir: DataDir::prepare(&base).expect("prepare").0,
        repairs: Vec::new(),
        lock: Some(Arc::new(lock)),
    };

    drop(db);

    let reports: Vec<_> = reports.try_iter().collect();
    assert_eq!(reports, [("reader", true), ("writer", true)]);
}

/// A pool keeps its connections and its share of the lock while a handle or a reader
/// of it lives, and closes the connections before it releases the lock.
#[test]
fn the_connections_of_a_reader_pool_close_before_its_share_of_the_lock_is_released() {
    let root = TempDir::new().expect("temporary directory");
    let base = canonical_root(&root);
    fs::write(base.join(DATABASE_FILE), "").expect("create the database file");
    let lock = hold_the_lock(root.path());
    let (held, reports) = mpsc::channel();
    let reader = probed(open_reader_connection, &base, &root, "reader", &held);
    let pool = ReaderPool::new(vec![reader], reset_reader, Some(Arc::new(lock)));
    let taken = take_reader(&pool);

    drop(pool);
    assert_eq!(reports.try_recv(), Err(TryRecvError::Empty));
    drop(taken);

    let reports: Vec<_> = reports.try_iter().collect();
    assert_eq!(reports, [("reader", true)]);
    retry_until_released(|| try_to_hold_the_lock(root.path()));
}

#[test]
fn the_reader_pool_keeps_the_writer_lock_until_its_last_handle_and_reader_are_dropped() {
    let root = TempDir::new().expect("temporary directory");
    let mut db = IndexDb::open(root.path()).expect("open the index");
    let pool = db.reader_pool();
    let reader = take_reader(&pool);
    drop(db.take_writer());
    drop(db);

    let again = IndexDb::open(root.path()).expect("open it again");
    assert!(again.is_readonly(), "a handle of the pool holds the lock");
    drop((again, pool));
    let again = IndexDb::open(root.path()).expect("open it again");
    assert!(again.is_readonly(), "a reader of the pool holds the lock");
    drop((again, reader));

    retry_until_released(|| {
        let db = IndexDb::open(root.path()).expect("open it again");
        (!db.is_readonly()).then_some(db)
    });
}

/// Threads that share the index through clones of its reader pool read at once, both
/// while the index lives and after it is dropped.
#[test]
fn threads_read_at_once_through_clones_of_the_reader_pool() {
    let root = TempDir::new().expect("temporary directory");
    let mut db = IndexDb::open(root.path()).expect("open the index");
    let mut writer = db.take_writer().expect("the writer");
    write_meta(&mut writer, PROBE);
    let pool = db.reader_pool();

    read_in_threads_at_once(&pool);
    drop(db);
    read_in_threads_at_once(&pool);
}

/// Each of [`READERS`] threads takes a reader from a clone of `pool` and reads the
/// probe row once every thread holds one. Fails, instead of waiting for ever, when
/// they cannot hold their readers at once.
fn read_in_threads_at_once(pool: &ReaderPool) {
    let all_held = Arc::new(Barrier::new(READERS));
    let (sender, values) = mpsc::channel();
    for _ in 0..READERS {
        let (pool, all_held, sender) = (pool.clone(), Arc::clone(&all_held), sender.clone());
        thread::spawn(move || {
            let reader = pool.get().expect("a reader");
            all_held.wait();
            sender.send(meta_value(reader.connection(), PROBE.0)).ok();
        });
    }
    for _ in 0..READERS {
        let value = values.recv_timeout(READ_TIMEOUT);
        assert_eq!(value, Ok(Some(PROBE.1.to_owned())));
    }
}

#[test]
fn the_connection_closes_before_the_lock_is_released() {
    let root = TempDir::new().expect("temporary directory");
    // The writer alone holds the lock once the index is dropped.
    let mut writer = new_writer(&root);
    let (held, result) = mpsc::channel();
    let probe = LockProbe {
        dir: root.path().to_path_buf(),
        name: "writer",
        held,
    };
    writer
        .connection()
        .progress_handler(PROBE_OPS, Some(move || probe.interrupts()))
        .expect("set a progress handler");

    drop(writer);

    assert_eq!(result.recv_timeout(DROP_TIMEOUT), Ok(("writer", true)));
}

/// A connection in memory that drops a probe of the writer lock of `dir` while it
/// closes, in a function that cannot unwind.
fn closing_with_a_probe(dir: &Path, held: Sender<(&'static str, bool)>) -> Connection {
    let mut conn = Connection::open_in_memory().expect("open a connection");
    let probe = LockProbe {
        dir: dir.to_path_buf(),
        name: "probe",
        held,
    };
    conn.progress_handler(PROBE_OPS, Some(move || probe.interrupts()))
        .expect("set a progress handler");
    conn
}

/// A probe dropped after its directory is gone tells no one, creates nothing and does
/// not panic.
#[test]
fn a_lock_probe_dropped_after_its_directory_is_gone_does_nothing() {
    let root = TempDir::new().expect("temporary directory");
    let dir = root.path().to_path_buf();
    let (held, reports) = mpsc::channel();
    let conn = closing_with_a_probe(&dir, held);
    root.close().expect("remove the temporary directory");

    drop(conn);

    assert!(!dir.exists(), "the probe created the directory again");
    assert_eq!(reports.try_recv(), Err(TryRecvError::Disconnected));
}

/// A probe that cannot try the lock, as when its directory goes away between its
/// steps, tells no one and does not panic.
#[test]
fn a_lock_probe_that_cannot_try_the_lock_does_nothing() {
    let root = TempDir::new().expect("temporary directory");
    fs::create_dir(root.path().join(LOCK_FILE)).expect("a directory where the lock file goes");
    let (held, reports) = mpsc::channel();
    let conn = closing_with_a_probe(root.path(), held);

    drop(conn);

    assert_eq!(reports.try_recv(), Err(TryRecvError::Disconnected));
}

/// A probe that cannot prepare its directory tells no one and does not panic. The
/// directory of a process in the process file system exists, but no one may change
/// its mode to the owner-only one that preparing asks for.
#[test]
#[cfg(target_os = "linux")]
fn a_lock_probe_that_cannot_prepare_its_directory_does_nothing() {
    let (held, reports) = mpsc::channel();
    let conn = closing_with_a_probe(Path::new("/proc/self"), held);

    drop(conn);

    assert_eq!(reports.try_recv(), Err(TryRecvError::Disconnected));
}

/// A probe whose test no longer listens does not panic when it reports.
#[test]
fn a_lock_probe_with_no_one_listening_does_not_panic() {
    let root = TempDir::new().expect("temporary directory");
    let (held, reports) = mpsc::channel();
    let conn = closing_with_a_probe(root.path(), held);
    drop(reports);

    drop(conn);
}

/// A probe dropped while no other handle holds the lock reports it free.
#[test]
fn a_lock_probe_reports_a_free_lock() {
    let root = TempDir::new().expect("temporary directory");
    let (held, reports) = mpsc::channel();
    let conn = closing_with_a_probe(root.path(), held);

    drop(conn);

    assert_eq!(reports.try_recv(), Ok(("probe", false)));
}

/// Statements of another program that write the first page of a database without
/// any table, index, view or trigger, which fixes its auto-vacuum mode.
const FIRST_PAGE_WRITERS: [&str; 2] = ["PRAGMA journal_mode = WAL", "PRAGMA user_version = 1"];

#[test]
fn refuses_an_empty_database_another_program_wrote() {
    for sql in FIRST_PAGE_WRITERS {
        let root = TempDir::new().expect("temporary directory");
        let path = root.path().join(DATABASE_FILE);
        let conn = Connection::open(&path).expect("create a database");
        conn.execute_batch(sql).expect("write the first page");
        assert_eq!(pragma_integer(&conn, "auto_vacuum"), 0, "{sql}");
        drop(conn);
        let before = read_bytes(&path);

        let error = IndexDb::open(root.path()).err();

        assert_eq!(error, Some(DbError::EmptyDatabaseOfAnotherProgram), "{sql}");
        assert_eq!(read_bytes(&path), before, "{sql}");
    }
}

#[test]
fn refuses_an_empty_database_with_a_log_another_program_left_unchanged() {
    let root = TempDir::new().expect("temporary directory");
    let path = root.path().join(DATABASE_FILE);
    let log = root.path().join(WAL_FILE);
    let conn = Connection::open(&path).expect("create a database");
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA user_version = 1")
        .expect("write a page to the log");
    // The other program stops without copying its log into the database file.
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .expect("keep the log");
    drop(conn);
    let before = (read_bytes(&path), read_bytes(&log));

    let error = IndexDb::open(root.path()).err();

    assert_eq!(error, Some(DbError::EmptyDatabaseOfAnotherProgram));
    assert_eq!((read_bytes(&path), read_bytes(&log)), before);
}

#[test]
fn migrates_an_empty_database_whose_auto_vacuum_mode_can_change() {
    let root = TempDir::new().expect("temporary directory");
    let conn = Connection::open(root.path().join(DATABASE_FILE)).expect("create a database");
    conn.execute_batch("PRAGMA auto_vacuum = FULL; PRAGMA user_version = 1")
        .expect("write the first page");
    assert_eq!(pragma_integer(&conn, "auto_vacuum"), FULL_AUTO_VACUUM);
    drop(conn);

    let mut writer = new_writer(&root);

    let conn = writer.connection();
    assert_eq!(schema_version(conn), Ok(SCHEMA_VERSION));
    assert_eq!(pragma_integer(conn, "auto_vacuum"), INCREMENTAL_AUTO_VACUUM);
}

#[test]
fn refuses_the_database_of_another_program_unchanged() {
    let root = TempDir::new().expect("temporary directory");
    let path = root.path().join(DATABASE_FILE);
    let conn = Connection::open(&path).expect("create a database");
    conn.execute_batch("CREATE TABLE notes (body TEXT)")
        .expect("create a table");
    drop(conn);
    let before = read_bytes(&path);

    let error = IndexDb::open(root.path()).err();

    assert_eq!(
        error,
        Some(DbError::Schema(SchemaError::UnknownDatabase)),
        "{error:?}"
    );
    assert_eq!(read_bytes(&path), before);
}

/// The temporary directory `root` as the index resolves a data directory: without
/// links on Unix, where a writer connection refuses a link in any component of the
/// path (the temporary directory of macOS is below one), and as it is elsewhere.
fn canonical_root(root: &TempDir) -> PathBuf {
    if cfg!(unix) {
        fs::canonicalize(root.path()).expect("resolve the temporary directory")
    } else {
        root.path().to_path_buf()
    }
}

/// Opens the index in `root` and checks that it is writable, at the current schema
/// and in write-ahead log mode.
fn assert_opens_and_migrates(root: &Path) {
    let mut db = IndexDb::open(root).expect("open the index");
    let mut writer = db.take_writer().expect("the writer");
    let conn = writer.connection();
    assert_eq!(schema_version(conn), Ok(SCHEMA_VERSION));
    assert_eq!(pragma_integer(conn, "auto_vacuum"), INCREMENTAL_AUTO_VACUUM);
    assert_eq!(pragma_text(conn, "journal_mode"), WAL);
}

/// Leaves the database file in `root` as an open of the index that stopped right
/// before the migration leaves it.
fn stop_before_the_migration(root: &Path) -> Connection {
    let conn = open_writer_connection(&root.join(DATABASE_FILE)).expect("open the file");
    settings::apply_writer(&conn).expect("apply the settings");
    settings::require_incremental_auto_vacuum(&conn).expect("set the auto-vacuum mode");
    conn
}

#[test]
fn opens_an_empty_database_file() {
    let root = TempDir::new().expect("temporary directory");
    fs::write(root.path().join(DATABASE_FILE), "").expect("create the database file");

    assert_opens_and_migrates(root.path());
}

#[test]
fn opens_after_a_first_open_stopped_before_the_migration() {
    let root = TempDir::new().expect("temporary directory");
    let base = canonical_root(&root);
    let path = base.join(DATABASE_FILE);
    fs::write(&path, "").expect("create the database file");
    drop(stop_before_the_migration(&base));
    // The auto-vacuum setting wrote the first page: SQLite has fixed the mode.
    let written = fs::metadata(&path).expect("metadata").len();
    assert!(written > 0, "{written}");

    assert_opens_and_migrates(&base);
}

#[test]
fn opens_after_a_first_open_stopped_inside_the_migration() {
    let root = TempDir::new().expect("temporary directory");
    let base = canonical_root(&root);
    let path = base.join(DATABASE_FILE);
    fs::write(&path, "").expect("create the database file");
    let conn = stop_before_the_migration(&base);
    let before = read_bytes(&path);
    // A transaction that writes more pages than its cache holds, so that SQLite
    // writes the database file before the commit: a copy taken now is what a process
    // that stops here leaves, with a journal to roll back.
    conn.execute_batch(SPILLING_TRANSACTION)
        .expect("write without a commit");
    let crashed = TempDir::new().expect("temporary directory");
    let copied = canonical_root(&crashed);
    for name in [DATABASE_FILE, JOURNAL_FILE] {
        fs::copy(base.join(name), copied.join(name)).expect("copy a file");
    }
    conn.execute_batch("ROLLBACK").expect("roll back");
    // Pages of the transaction reached the copied file, and SQLite finds a journal it
    // has to roll back first, which a read-only connection cannot do.
    let copy = read_bytes(&copied.join(DATABASE_FILE));
    assert!(copy.len() > before.len(), "{} {}", copy.len(), before.len());
    let probe = Connection::open_with_flags(copied.join(DATABASE_FILE), READ_ONLY_FLAGS)
        .expect("open the copy read-only");
    let read = probe.query_row(COUNT_SCHEMA_SQL, [], |row| row.get::<_, i64>(0));
    assert!(
        matches!(&read, Err(rusqlite::Error::SqliteFailure(failure, _))
            if failure.extended_code == ffi::SQLITE_READONLY_ROLLBACK),
        "{read:?}"
    );
    drop(probe);

    assert_opens_and_migrates(&copied);
    assert!(!copied.join(JOURNAL_FILE).exists());
}

#[test]
fn opens_after_a_first_open_stopped_before_the_log_mode_switch() {
    let root = TempDir::new().expect("temporary directory");
    let base = canonical_root(&root);
    fs::write(base.join(DATABASE_FILE), "").expect("create the database file");
    let mut conn = stop_before_the_migration(&base);
    migrate(&mut conn).expect("migrate");
    assert_eq!(pragma_text(&conn, "journal_mode"), ROLLBACK_JOURNAL);
    drop(conn);

    assert_opens_and_migrates(&base);
}

/// The sources of the connection layer of the index.
const CONNECTION_SOURCES: [&str; 4] = [
    include_str!("../db.rs"),
    include_str!("settings.rs"),
    include_str!("error.rs"),
    include_str!("../pool.rs"),
];
/// A call that changes a limit of a connection, such as the one on attached databases.
const SET_LIMIT_CALL: &str = ".set_limit(";

/// The limit on attached databases is set once, before any statement, and nothing in
/// the connection layer raises it again.
#[test]
fn the_connection_layer_sets_a_limit_in_one_place() {
    let calls: usize = CONNECTION_SOURCES
        .iter()
        .map(|source| source.matches(SET_LIMIT_CALL).count())
        .sum();

    assert_eq!(calls, 1);
}
