//! The settings of the index connections: applied right after a connection opens,
//! before any other statement, and read back before the connection is used. A setting
//! that reads back otherwise fails the open. A reader gets them again, and reads them
//! back again, each time it comes back to its pool.
//!
//! No connection may attach another database: SQL put together at run time could
//! otherwise open any file. The connection layer sets the limit in one place and
//! never lifts it. SQLite also runs `VACUUM` by attaching a database, so no index
//! connection can run it; the open refuses the one kind of database that would need
//! it.

use std::time::Duration;

use rusqlite::config::DbConfig;
use rusqlite::limits::Limit;
use rusqlite::types::FromSql;
use rusqlite::{Connection, ToSql};

use super::error::{DbError, Setting};
use crate::index::migrate;
use crate::index::schema::AUTO_VACUUM_INCREMENTAL;

/// How many databases a connection may attach.
const ATTACHED_LIMIT: i32 = 0;
/// Where the first attached database of a connection would be in its list of
/// databases, after `main` and `temp`.
const FIRST_ATTACHED_DATABASE: usize = 2;
/// How long a statement waits for a lock held by another connection, in milliseconds.
const BUSY_TIMEOUT_MS: u32 = 5000;
/// A pragma value that turns a setting on.
const ON: i64 = 1;
const KIB_PER_MIB: i64 = 1024;
const BYTES_PER_MIB: i64 = 1024 * KIB_PER_MIB;
/// Page cache of the writer; a negative `cache_size` counts KiB, not pages.
const WRITER_CACHE_SIZE: i64 = -64 * KIB_PER_MIB;
/// The writer reads nothing through memory mapping.
const WRITER_MMAP_SIZE: i64 = 0;
/// Page cache of a reader, in KiB as the sign says.
const READER_CACHE_SIZE: i64 = -16 * KIB_PER_MIB;
/// How much of the database file a reader reads through memory mapping, in bytes.
const READER_MMAP_SIZE: i64 = 256 * BYTES_PER_MIB;
/// Size in bytes the journal is cut back to after a transaction.
const JOURNAL_SIZE_LIMIT: i64 = 64 * BYTES_PER_MIB;
/// `synchronous=NORMAL`: safe against power loss in WAL mode.
const SYNCHRONOUS_NORMAL: i64 = 1;
/// The reply of `journal_mode` in write-ahead log mode.
const WAL_MODE: &str = "wal";
/// The schema version of a database without any table, index, view or trigger.
const EMPTY_SCHEMA_VERSION: u32 = 0;

const BUSY_TIMEOUT_PRAGMA: &str = "busy_timeout";
const FOREIGN_KEYS_PRAGMA: &str = "foreign_keys";
const SECURE_DELETE_PRAGMA: &str = "secure_delete";
const QUERY_ONLY_PRAGMA: &str = "query_only";
const CACHE_SIZE_PRAGMA: &str = "cache_size";
const MMAP_SIZE_PRAGMA: &str = "mmap_size";
const JOURNAL_SIZE_LIMIT_PRAGMA: &str = "journal_size_limit";
const JOURNAL_MODE_PRAGMA: &str = "journal_mode";
const AUTO_VACUUM_PRAGMA: &str = "auto_vacuum";
const SYNCHRONOUS_PRAGMA: &str = "synchronous";

/// Both settings that let SQLite read double-quoted text as a string: in schema
/// statements and in other statements.
const DOUBLE_QUOTED_STRINGS: [DbConfig; 2] = [
    DbConfig::SQLITE_DBCONFIG_DQS_DDL,
    DbConfig::SQLITE_DBCONFIG_DQS_DML,
];

/// The settings that differ from one kind of connection to another.
struct Profile {
    query_only: bool,
    cache_size: i64,
    mmap_size: i64,
}

const WRITER: Profile = Profile {
    query_only: false,
    cache_size: WRITER_CACHE_SIZE,
    mmap_size: WRITER_MMAP_SIZE,
};

/// A reader refuses to write, also on a connection opened for writing by mistake.
const READER: Profile = Profile {
    query_only: true,
    cache_size: READER_CACHE_SIZE,
    mmap_size: READER_MMAP_SIZE,
};

/// Applies the settings of a reader. Its journal mode is the one of the database file,
/// which only the writer sets: a reader neither sets nor checks it.
pub(crate) fn apply_reader(conn: &Connection) -> Result<(), DbError> {
    apply(conn, &READER)
}

/// Reads every setting of a reader back; the first that differs fails.
pub(crate) fn verify_reader(conn: &Connection) -> Result<(), DbError> {
    verify(conn, &READER)
}

/// Applies the settings of the writer that hold in any journal mode.
pub(crate) fn apply_writer(conn: &Connection) -> Result<(), DbError> {
    apply(conn, &WRITER)?;
    let limit: i64 = set_and_read(conn, JOURNAL_SIZE_LIMIT_PRAGMA, JOURNAL_SIZE_LIMIT)?;
    expect(limit, JOURNAL_SIZE_LIMIT, Setting::JournalSizeLimit)
}

/// Switches the writer to write-ahead log mode, then to `synchronous=NORMAL`. Runs
/// after the migration: the switch writes the first page of a new database, which
/// fixes its auto-vacuum mode, and the migration runs with full synchronization.
pub(crate) fn enable_wal(conn: &Connection) -> Result<(), DbError> {
    let mode: String = set_and_read(conn, JOURNAL_MODE_PRAGMA, WAL_MODE)?;
    expect(mode.as_str(), WAL_MODE, Setting::JournalMode)?;
    conn.pragma_update(None, SYNCHRONOUS_PRAGMA, SYNCHRONOUS_NORMAL)?;
    Ok(())
}

/// Gives a database without any table, index, view or trigger the incremental
/// auto-vacuum mode before the migration, and fails with
/// [`DbError::EmptyDatabaseOfAnotherProgram`] when SQLite has fixed another mode in it
/// already.
///
/// SQLite fixes the mode when it first writes the first page of the file; afterwards
/// only `VACUUM` changes it, and SQLite runs `VACUUM` by attaching a database, which
/// no index connection may do. Here, on a new file, the setting writes the first page
/// with the incremental mode, so no open of the index leaves a file that fails: only
/// another program does, one that switched the file to write-ahead log mode, say. In
/// such a file the setting changes nothing, and the connection keeps the log of the
/// other program out of the file when it closes.
pub(crate) fn require_incremental_auto_vacuum(conn: &Connection) -> Result<(), DbError> {
    if migrate::schema_version(conn)? != EMPTY_SCHEMA_VERSION {
        return Ok(());
    }
    conn.pragma_update(None, AUTO_VACUUM_PRAGMA, AUTO_VACUUM_INCREMENTAL)?;
    if read::<i64>(conn, AUTO_VACUUM_PRAGMA)? == AUTO_VACUUM_INCREMENTAL {
        return Ok(());
    }
    conn.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    Err(DbError::EmptyDatabaseOfAnotherProgram)
}

/// Reads every setting of the writer back; the first that differs fails.
pub(crate) fn verify_writer(conn: &Connection) -> Result<(), DbError> {
    verify(conn, &WRITER)?;
    let writer_only = [
        (
            JOURNAL_SIZE_LIMIT_PRAGMA,
            JOURNAL_SIZE_LIMIT,
            Setting::JournalSizeLimit,
        ),
        (SYNCHRONOUS_PRAGMA, SYNCHRONOUS_NORMAL, Setting::Synchronous),
    ];
    for (pragma, value, setting) in writer_only {
        expect(read::<i64>(conn, pragma)?, value, setting)?;
    }
    let mode: String = read(conn, JOURNAL_MODE_PRAGMA)?;
    expect(mode.as_str(), WAL_MODE, Setting::JournalMode)
}

/// Applies the settings every connection has, the limit on attached databases first.
fn apply(conn: &Connection, profile: &Profile) -> Result<(), DbError> {
    // The only place in the crate that sets a limit of a connection.
    conn.set_limit(Limit::SQLITE_LIMIT_ATTACHED, ATTACHED_LIMIT)?;
    for config in DOUBLE_QUOTED_STRINGS {
        conn.set_db_config(config, false)?;
    }
    conn.busy_timeout(Duration::from_millis(u64::from(BUSY_TIMEOUT_MS)))?;
    conn.pragma_update(None, FOREIGN_KEYS_PRAGMA, ON)?;
    let secure_delete: i64 = set_and_read(conn, SECURE_DELETE_PRAGMA, ON)?;
    expect(secure_delete, ON, Setting::SecureDelete)?;
    conn.pragma_update(None, QUERY_ONLY_PRAGMA, profile.query_only)?;
    conn.pragma_update(None, CACHE_SIZE_PRAGMA, profile.cache_size)?;
    let mmap_size: i64 = set_and_read(conn, MMAP_SIZE_PRAGMA, profile.mmap_size)?;
    expect(mmap_size, profile.mmap_size, Setting::MmapSize)
}

/// Reads back the settings every connection has, and checks that no database is
/// attached: a reader that comes back from a holder who raised the limit and attached
/// one keeps it after the limit is set again.
fn verify(conn: &Connection, profile: &Profile) -> Result<(), DbError> {
    let limit = conn.limit(Limit::SQLITE_LIMIT_ATTACHED)?;
    expect(limit, ATTACHED_LIMIT, Setting::DatabaseLimit)?;
    let attached = conn.db_name(FIRST_ATTACHED_DATABASE).is_ok();
    expect(attached, false, Setting::DatabaseLimit)?;
    for config in DOUBLE_QUOTED_STRINGS {
        expect(conn.db_config(config)?, false, Setting::DoubleQuotedStrings)?;
    }
    let settings = [
        (
            BUSY_TIMEOUT_PRAGMA,
            i64::from(BUSY_TIMEOUT_MS),
            Setting::BusyTimeout,
        ),
        (FOREIGN_KEYS_PRAGMA, ON, Setting::ForeignKeys),
        (SECURE_DELETE_PRAGMA, ON, Setting::SecureDelete),
        (
            QUERY_ONLY_PRAGMA,
            i64::from(profile.query_only),
            Setting::QueryOnly,
        ),
        (CACHE_SIZE_PRAGMA, profile.cache_size, Setting::CacheSize),
        (MMAP_SIZE_PRAGMA, profile.mmap_size, Setting::MmapSize),
    ];
    for (pragma, value, setting) in settings {
        expect(read::<i64>(conn, pragma)?, value, setting)?;
    }
    Ok(())
}

/// Sets a pragma that replies with its new value, and reads that reply.
fn set_and_read<T: FromSql>(
    conn: &Connection,
    pragma: &str,
    value: impl ToSql,
) -> Result<T, DbError> {
    Ok(conn.pragma_update_and_check(None, pragma, value, |row| row.get(0))?)
}

/// Reads the value of a pragma.
fn read<T: FromSql>(conn: &Connection, pragma: &str) -> Result<T, DbError> {
    Ok(conn.pragma_query_value(None, pragma, |row| row.get(0))?)
}

/// Fails with `setting` unless `found` is `expected`.
fn expect<T: PartialEq>(found: T, expected: T, setting: Setting) -> Result<(), DbError> {
    if found == expected {
        Ok(())
    } else {
        Err(DbError::Setting(setting))
    }
}
