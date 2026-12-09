//! Brings an index database to the current schema version.
//!
//! The schema version lives in the `meta` table under `schema_version`. A database
//! without any table is new (version 0). [`migrate`] runs every missing step of
//! [`MIGRATIONS`] in one `BEGIN IMMEDIATE` transaction and writes the version after
//! each step, so a failure leaves the database exactly as it was; a database that is
//! already current is only read. A database with a
//! newer version, with tables but no version, or with an unreadable version is
//! refused without any change.
//!
//! The steps run with foreign key enforcement off, as the SQLite procedure for
//! rebuilding a table requires: with enforcement on, dropping the old table deletes
//! the rows of every child table through their `ON DELETE` actions. SQLite ignores
//! `PRAGMA foreign_keys` inside a transaction, so the setting is turned off before
//! the transaction starts and the previous value comes back after it ends, on
//! success and on failure alike. Before the commit every foreign key is checked.
//!
//! Errors keep no SQLite message: a message can quote SQL text, a value or a path.
//! Only the error codes stay.

use std::error::Error;
use std::fmt;

use rusqlite::types::Value;
use rusqlite::{Connection, ErrorCode, OptionalExtension, TransactionBehavior};

use super::schema::{
    AUTO_VACUUM_INCREMENTAL, META_SCHEMA_VERSION_KEY, META_TABLE, MIGRATIONS, MIN_SQLITE_VERSION,
    Migration, SqliteVersion, parse_number,
};

const AUTO_VACUUM_PRAGMA: &str = "auto_vacuum";
const FOREIGN_KEYS_PRAGMA: &str = "foreign_keys";
const READ_FOREIGN_KEYS_SQL: &str = "PRAGMA foreign_keys";
const READ_AUTO_VACUUM_SQL: &str = "PRAGMA auto_vacuum";
const VACUUM_SQL: &str = "VACUUM";
const SQLITE_VERSION_SQL: &str = "SELECT sqlite_version()";
const COUNT_OBJECTS_SQL: &str = "SELECT count(*) FROM sqlite_master";
const COUNT_TABLE_SQL: &str =
    "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = ?1";
const READ_VERSION_SQL: &str = "SELECT value FROM meta WHERE key = ?1";
const WRITE_VERSION_SQL: &str = "INSERT INTO meta (key, value) VALUES (?1, ?2) \
     ON CONFLICT (key) DO UPDATE SET value = excluded.value";
const COUNT_FOREIGN_KEY_ERRORS_SQL: &str = "SELECT count(*) FROM pragma_foreign_key_check";

/// Why a database cannot be used with this schema.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SchemaError {
    /// The SQLite library is older than the schema needs; `found` is `None` when its
    /// version could not be read.
    SqliteTooOld {
        /// Version of the linked SQLite library.
        found: Option<SqliteVersion>,
    },
    /// The database was written by a newer build; it is left untouched.
    NewerSchema {
        /// Version recorded in the database.
        found: u32,
        /// Newest version this build knows.
        supported: u32,
    },
    /// The database has tables but no schema version, so it is not an index database.
    UnknownDatabase,
    /// The recorded schema version is not a positive whole number.
    InvalidVersion,
    /// A migration step left rows that point to missing rows.
    ForeignKeyViolation,
    /// SQLite reported an error.
    Database(DatabaseFailure),
}

/// Codes of a SQLite error, without its message.
///
/// The codes come from every error that SQLite reported, whether a statement failed
/// while it ran or already while it was prepared (a syntax error, a missing table or
/// column). The message, the SQL text and the position in it are dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DatabaseFailure {
    /// Primary result code; `None` when the error came from the rusqlite layer and
    /// not from SQLite (a value of an unexpected type, a query without rows).
    pub code: Option<ErrorCode>,
    /// Extended result code, which names the failed constraint for example.
    pub extended_code: Option<i32>,
}

/// Schema versions before and after [`migrate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MigrationOutcome {
    /// Version found in the database; 0 for a new database.
    pub from: u32,
    /// Version of the database now.
    pub to: u32,
}

impl MigrationOutcome {
    /// Whether any step ran.
    pub const fn changed(self) -> bool {
        self.from != self.to
    }
}

/// Checks the SQLite library and brings the database to the current schema version.
pub fn migrate(conn: &mut Connection) -> Result<MigrationOutcome, SchemaError> {
    run(conn, MIGRATIONS)
}

/// Checks that the linked SQLite library can run the schema and returns its version.
pub fn check_sqlite_version(conn: &Connection) -> Result<SqliteVersion, SchemaError> {
    let text: String = conn.query_row(SQLITE_VERSION_SQL, [], |row| row.get(0))?;
    match SqliteVersion::parse(&text) {
        Some(version) if version.is_supported() => Ok(version),
        found => Err(SchemaError::SqliteTooOld { found }),
    }
}

/// Reads the schema version of the database without changing it; 0 means a new,
/// empty database. Fails for a database that is not an index database.
pub fn schema_version(conn: &Connection) -> Result<u32, SchemaError> {
    let has_meta: i64 = conn.query_row(COUNT_TABLE_SQL, [META_TABLE], |row| row.get(0))?;
    if has_meta == 0 {
        let objects: i64 = conn.query_row(COUNT_OBJECTS_SQL, [], |row| row.get(0))?;
        return if objects == 0 {
            Ok(0)
        } else {
            Err(SchemaError::UnknownDatabase)
        };
    }
    let value: Option<Value> = conn
        .query_row(READ_VERSION_SQL, [META_SCHEMA_VERSION_KEY], |row| {
            row.get(0)
        })
        .optional()?;
    match value {
        None => Err(SchemaError::UnknownDatabase),
        Some(Value::Text(text)) => parse_version(&text).ok_or(SchemaError::InvalidVersion),
        Some(_) => Err(SchemaError::InvalidVersion),
    }
}

/// Applies `steps` (consecutive versions from 1) to the database.
pub(crate) fn run(
    conn: &mut Connection,
    steps: &[Migration],
) -> Result<MigrationOutcome, SchemaError> {
    check_sqlite_version(conn)?;
    let latest = steps.last().map_or(0, |step| step.version);
    let current = known_version(schema_version(conn)?, latest)?;
    if current == latest {
        return Ok(MigrationOutcome {
            from: current,
            to: latest,
        });
    }
    if current == 0 {
        set_auto_vacuum(conn)?;
    }
    // Outside any transaction: inside one, SQLite ignores the pragma.
    let enforced: bool = conn.query_row(READ_FOREIGN_KEYS_SQL, [], |row| row.get(0))?;
    conn.pragma_update(None, FOREIGN_KEYS_PRAGMA, false)?;
    let outcome = apply_steps(conn, steps, latest);
    let restored = conn.pragma_update(None, FOREIGN_KEYS_PRAGMA, enforced);
    let outcome = outcome?;
    restored?;
    Ok(outcome)
}

/// Runs the missing steps in one `BEGIN IMMEDIATE` transaction; any error rolls the
/// transaction back.
fn apply_steps(
    conn: &mut Connection,
    steps: &[Migration],
    latest: u32,
) -> Result<MigrationOutcome, SchemaError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Read again under the write lock: another process may have migrated meanwhile.
    let from = known_version(schema_version(&tx)?, latest)?;
    if from == latest {
        return Ok(MigrationOutcome { from, to: latest });
    }
    for step in steps.iter().filter(|step| step.version > from) {
        tx.execute_batch(step.sql)?;
        tx.execute(
            WRITE_VERSION_SQL,
            (META_SCHEMA_VERSION_KEY, step.version.to_string()),
        )?;
    }
    // Enforcement is off during the steps, so this is where a step that leaves rows
    // pointing to missing rows fails. It reads every row that has a foreign key.
    let dangling: i64 = tx.query_row(COUNT_FOREIGN_KEY_ERRORS_SQL, [], |row| row.get(0))?;
    if dangling != 0 {
        return Err(SchemaError::ForeignKeyViolation);
    }
    tx.commit()?;
    Ok(MigrationOutcome { from, to: latest })
}

/// Turns on incremental auto-vacuum in a database without tables. The setting takes
/// effect only before the first table exists and not inside a transaction; a
/// database that is already in WAL mode ignores it until it is rebuilt, which is
/// instant while it is empty.
fn set_auto_vacuum(conn: &Connection) -> Result<(), SchemaError> {
    conn.pragma_update(None, AUTO_VACUUM_PRAGMA, AUTO_VACUUM_INCREMENTAL)?;
    let mode: i64 = conn.query_row(READ_AUTO_VACUUM_SQL, [], |row| row.get(0))?;
    if mode != AUTO_VACUUM_INCREMENTAL {
        conn.execute_batch(VACUUM_SQL)?;
    }
    Ok(())
}

/// Refuses a version newer than the newest step.
fn known_version(version: u32, latest: u32) -> Result<u32, SchemaError> {
    if version > latest {
        return Err(SchemaError::NewerSchema {
            found: version,
            supported: latest,
        });
    }
    Ok(version)
}

/// Reads a positive version number written in ASCII digits only.
fn parse_version(text: &str) -> Option<u32> {
    parse_number(text).filter(|&version| version > 0)
}

impl From<rusqlite::Error> for SchemaError {
    fn from(error: rusqlite::Error) -> Self {
        let failure = match &error {
            rusqlite::Error::SqliteFailure(failure, _)
            | rusqlite::Error::SqlInputError { error: failure, .. } => Some(failure),
            _ => None,
        };
        Self::Database(DatabaseFailure {
            code: failure.map(|failure| failure.code),
            extended_code: failure.map(|failure| failure.extended_code),
        })
    }
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SqliteTooOld { found: Some(found) } => write!(
                f,
                "SQLite {found} is too old; the index needs {MIN_SQLITE_VERSION} or newer"
            ),
            Self::SqliteTooOld { found: None } => {
                f.write_str("the version of the SQLite library could not be read")
            }
            Self::NewerSchema { found, supported } => write!(
                f,
                "the index has schema version {found}, newer than the supported version {supported}"
            ),
            Self::UnknownDatabase => f.write_str("the database is not an index database"),
            Self::InvalidVersion => f.write_str("the schema version of the index is unreadable"),
            Self::ForeignKeyViolation => {
                f.write_str("a schema migration left rows that point to missing rows")
            }
            Self::Database(failure) => failure.fmt(f),
        }
    }
}

impl Error for SchemaError {}

impl fmt::Display for DatabaseFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (self.code, self.extended_code) {
            (Some(code), Some(extended)) => {
                write!(f, "database error {code:?} (extended code {extended})")
            }
            (Some(code), None) => write!(f, "database error {code:?}"),
            (None, _) => f.write_str("database error"),
        }
    }
}

#[cfg(test)]
mod tests;
