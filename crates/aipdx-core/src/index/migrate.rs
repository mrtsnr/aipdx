//! Brings an index database to the current schema version.
//!
//! The schema version lives in the `meta` table under `schema_version`. A database
//! without any table is new (version 0). [`migrate`] runs every missing step of
//! [`MIGRATIONS`] in one `BEGIN IMMEDIATE` transaction and writes the version after
//! each step, so a failure leaves the database exactly as it was; a database that is
//! already current is only read. A database with a newer version, with tables but
//! no version, with an unreadable version, or at the current version with named
//! objects other than those of [`SCHEMA_OBJECTS`] (one missing, one of another kind
//! under its name, or one that the list lacks) or with a unique index of
//! [`UNIQUE_INDEXES`] defined otherwise is refused without any change.
//!
//! The steps run with foreign key enforcement off, as the SQLite procedure for
//! rebuilding a table requires: with enforcement on, dropping the old table deletes
//! the rows of every child table through their `ON DELETE` actions. SQLite ignores
//! `PRAGMA foreign_keys` inside a transaction, so the setting is turned off before
//! the transaction starts and the previous value comes back after it ends, on
//! success and on failure alike. Before the commit every foreign key is checked, and
//! the database must have exactly the objects of the schema again: a result that
//! differs is rolled back as [`SchemaError::UnknownDatabase`], whatever led the steps
//! astray.
//!
//! Every statement of the framework names the `main` database, and a connection with
//! a temporary object named like an object of the schema is refused before anything
//! is read or written: the scripts name their tables without a database, and SQLite
//! looks a bare name up in the temporary database first. So is a connection with a
//! temporary trigger on a table of the schema, which would fire inside the steps.
//! SQLite matches names without regard to the case of ASCII letters, and so does every
//! name comparison here.
//!
//! Errors keep no SQLite message: a message can quote SQL text, a value or a path.
//! Only the error codes stay.

use std::error::Error;
use std::fmt;

use rusqlite::types::Value;
use rusqlite::{Connection, ErrorCode, OptionalExtension, TransactionBehavior};

use super::schema::{
    AUTO_VACUUM_INCREMENTAL, INDEX_KEY_COLLATION, META_SCHEMA_VERSION_KEY, META_TABLE, MIGRATIONS,
    MIN_SQLITE_VERSION, Migration, ObjectGroup, ObjectKind, SCHEMA_OBJECTS, SqliteVersion,
    UNIQUE_INDEXES, UniqueIndex, parse_number,
};

// Every statement names the `main` database: an unqualified name finds a temporary
// object of the same name first.
const MAIN_DATABASE: &str = "main";
const AUTO_VACUUM_PRAGMA: &str = "auto_vacuum";
const FOREIGN_KEYS_PRAGMA: &str = "foreign_keys";
const READ_FOREIGN_KEYS_SQL: &str = "PRAGMA foreign_keys";
const READ_AUTO_VACUUM_SQL: &str = "PRAGMA main.auto_vacuum";
const VACUUM_SQL: &str = "VACUUM main";
const SQLITE_VERSION_SQL: &str = "SELECT sqlite_version()";
const COUNT_OBJECTS_SQL: &str = "SELECT count(*) FROM main.sqlite_master";
// SQLite matches the names of objects and columns without regard to ASCII case, so
// every comparison of a name uses `NOCASE`, which folds ASCII letters only as well.
const COUNT_OBJECT_SQL: &str =
    "SELECT count(*) FROM main.sqlite_master WHERE type = ?1 AND name = ?2 COLLATE NOCASE";
/// Every object with whether it has no SQL text: SQLite keeps none for the automatic
/// index of a `UNIQUE` or `PRIMARY KEY` constraint.
const LIST_OBJECTS_SQL: &str = "SELECT type, name, sql IS NULL FROM main.sqlite_master";
/// Tables that SQLite creates on its own: the counters of `AUTOINCREMENT` and the
/// statistics of `ANALYZE`. Other names that start with `sqlite_` are not left out:
/// SQLite refuses them in a statement, but a file can hold one (written while
/// `writable_schema` was on), and SQLite loads it like any other object.
const SQLITE_TABLES: [&str; 5] = [
    "sqlite_sequence",
    "sqlite_stat1",
    "sqlite_stat2",
    "sqlite_stat3",
    "sqlite_stat4",
];
const INDEX_FLAGS_SQL: &str = "SELECT \"unique\", partial FROM pragma_index_list(?1, 'main') \
     WHERE name = ?2 COLLATE NOCASE";
/// The key columns of an index in order, each with the collation that compares it.
const INDEX_KEYS_SQL: &str =
    "SELECT name, coll FROM pragma_index_xinfo(?1, 'main') WHERE key = 1 ORDER BY seqno";
const COUNT_TEMPORARY_OBJECT_SQL: &str = "SELECT count(*) FROM temp.sqlite_master \
     WHERE name = ?1 COLLATE NOCASE OR (type = 'trigger' AND tbl_name = ?1 COLLATE NOCASE)";
const COUNT_META_COLUMNS_SQL: &str = "SELECT count(*) FROM pragma_table_info(?1, 'main') \
     WHERE name COLLATE NOCASE IN ('key', 'value')";
/// Both columns of the `meta` table.
const META_COLUMNS: i64 = 2;
const READ_VERSION_SQL: &str = "SELECT value FROM main.meta WHERE key = ?1";
const WRITE_VERSION_SQL: &str = "INSERT INTO main.meta (key, value) VALUES (?1, ?2) \
     ON CONFLICT (key) DO UPDATE SET value = excluded.value";
const COUNT_FOREIGN_KEY_ERRORS_SQL: &str =
    "SELECT count(*) FROM pragma_foreign_key_check(NULL, 'main')";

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
    /// The database is not an index database: it has tables but no readable `meta`
    /// table or no schema version, or it lacks a table, an index, a view or a
    /// trigger of its schema version, has one under the name of another kind, has
    /// one that its schema version does not list, or has a unique index of the
    /// schema with another table, other columns, another collation or other flags.
    UnknownDatabase,
    /// The recorded schema version is not a positive whole number.
    InvalidVersion,
    /// A migration step left rows that point to missing rows.
    ForeignKeyViolation,
    /// The connection has a temporary table, index, view or trigger with the name of
    /// an object of the schema, or a temporary trigger on a table of the schema. The
    /// migration scripts name their tables without a database, so they would reach the
    /// temporary object instead, and such a trigger would fire on their writes; nothing
    /// is changed.
    TemporaryObjectClash,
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

/// The schema history that [`run`] brings a database through.
#[derive(Clone, Copy)]
pub(crate) struct Target<'a> {
    /// Every step in order, versions consecutive from 1.
    pub(crate) steps: &'a [Migration],
    /// Named objects that a database at the last version has, and no others.
    pub(crate) objects: &'a [ObjectGroup],
    /// Unique indexes among `objects` whose definition is checked as well.
    pub(crate) unique_indexes: &'a [UniqueIndex],
    /// Oldest SQLite release that runs the steps.
    pub(crate) min_sqlite: SqliteVersion,
}

/// The schema of this build.
pub(crate) const CURRENT: Target<'static> = Target {
    steps: MIGRATIONS,
    objects: &SCHEMA_OBJECTS,
    unique_indexes: &UNIQUE_INDEXES,
    min_sqlite: MIN_SQLITE_VERSION,
};

/// Checks the SQLite library and brings the database to the current schema version.
///
/// What the call expects of the connection; it checks none of it beyond what is said
/// here:
/// - No transaction is open. Inside the caller's transaction the call fails with a
///   database error, changes nothing and leaves that transaction open.
/// - The busy timeout is the caller's setting (rusqlite opens connections with 5
///   seconds). Two connections that migrate one file at once wait for each other up
///   to that timeout. With a timeout of zero a call that meets the other one's lock
///   fails with `DatabaseBusy` (in a close race without WAL both calls can), changes
///   nothing and may be made again.
/// - Foreign key enforcement is the caller's setting as well: the steps run with it
///   off, and the connection gets its previous value back afterwards, on success and
///   on failure. A connection with enforcement off still has it off afterwards.
/// - No temporary table, index, view or trigger has the name of an object of the
///   schema in any letter case (`FILES` is `files` to SQLite), and no temporary
///   trigger fires on a table of the schema; otherwise the call fails with
///   [`SchemaError::TemporaryObjectClash`]. Temporary objects under other names, a
///   temporary view or a trigger on a temporary table among them, are left alone:
///   the steps neither read nor write them.
/// - Only the `main` database is read and migrated; attached databases are ignored.
/// - A database without tables whose first page is written already (one in WAL mode,
///   for example) is rebuilt with `VACUUM` to take its auto-vacuum mode. SQLite runs
///   `VACUUM` by attaching a database, so on a connection that may attach none the
///   call fails there with a database error and changes nothing.
pub fn migrate(conn: &mut Connection) -> Result<MigrationOutcome, SchemaError> {
    run(conn, CURRENT)
}

/// Checks that the linked SQLite library can run the schema and returns its version.
pub fn check_sqlite_version(conn: &Connection) -> Result<SqliteVersion, SchemaError> {
    require_sqlite(conn, MIN_SQLITE_VERSION)
}

/// Reads the schema version of the database without changing it; 0 means a new,
/// empty database. Fails for a database that is not an index database.
///
/// The reads share one read transaction (the caller's, when it has one open): read
/// one by one, a migration that another connection commits in between could make a
/// new database look like the database of another program.
pub fn schema_version(conn: &Connection) -> Result<u32, SchemaError> {
    if conn.is_autocommit() {
        let snapshot = conn.unchecked_transaction()?;
        return read_schema_version(&snapshot);
    }
    read_schema_version(conn)
}

fn read_schema_version(conn: &Connection) -> Result<u32, SchemaError> {
    if !has_object(conn, ObjectKind::Table, META_TABLE)? {
        let objects: i64 = conn.query_row(COUNT_OBJECTS_SQL, [], |row| row.get(0))?;
        return if objects == 0 {
            Ok(0)
        } else {
            Err(SchemaError::UnknownDatabase)
        };
    }
    let columns: i64 = conn.query_row(COUNT_META_COLUMNS_SQL, [META_TABLE], |row| row.get(0))?;
    if columns != META_COLUMNS {
        return Err(SchemaError::UnknownDatabase);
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

/// Brings the database to the last version of `target`.
pub(crate) fn run(
    conn: &mut Connection,
    target: Target<'_>,
) -> Result<MigrationOutcome, SchemaError> {
    require_sqlite(conn, target.min_sqlite)?;
    refuse_temporary_clashes(conn, target.objects)?;
    let latest = target.steps.last().map_or(0, |step| step.version);
    let current = current_version(conn, target, latest)?;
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
    let outcome = apply_steps(conn, target);
    let restored = conn.pragma_update(None, FOREIGN_KEYS_PRAGMA, enforced);
    let outcome = outcome?;
    restored?;
    Ok(outcome)
}

/// Runs the missing steps in one `BEGIN IMMEDIATE` transaction and checks the result
/// before the commit; any error rolls the transaction back.
fn apply_steps(conn: &mut Connection, target: Target<'_>) -> Result<MigrationOutcome, SchemaError> {
    let latest = target.steps.last().map_or(0, |step| step.version);
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Read again under the write lock: another process may have migrated meanwhile.
    let from = known_version(schema_version(&tx)?, latest)?;
    if from == latest {
        require_schema(&tx, target)?;
        return Ok(MigrationOutcome { from, to: latest });
    }
    for step in target.steps.iter().filter(|step| step.version > from) {
        tx.execute_batch(step.sql)?;
        tx.execute(
            WRITE_VERSION_SQL,
            (META_SCHEMA_VERSION_KEY, step.version.to_string()),
        )?;
    }
    require_schema(&tx, target)?;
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
/// effect only before the first table exists, and a database that is already in WAL
/// mode ignores it until it is rebuilt, which is instant while it is empty. It runs
/// before the migration transaction so that the rebuild can happen.
fn set_auto_vacuum(conn: &Connection) -> Result<(), SchemaError> {
    conn.pragma_update(
        Some(MAIN_DATABASE),
        AUTO_VACUUM_PRAGMA,
        AUTO_VACUUM_INCREMENTAL,
    )?;
    let mode: i64 = conn.query_row(READ_AUTO_VACUUM_SQL, [], |row| row.get(0))?;
    if mode != AUTO_VACUUM_INCREMENTAL {
        conn.execute_batch(VACUUM_SQL)?;
    }
    Ok(())
}

/// Reads the version and, for a database at the last version, checks its objects, all
/// in one read transaction that takes no write lock.
fn current_version(
    conn: &mut Connection,
    target: Target<'_>,
    latest: u32,
) -> Result<u32, SchemaError> {
    let snapshot = conn.transaction()?;
    let version = known_version(schema_version(&snapshot)?, latest)?;
    if version == latest {
        require_schema(&snapshot, target)?;
    }
    Ok(version)
}

/// Refuses a SQLite library older than `min`.
fn require_sqlite(conn: &Connection, min: SqliteVersion) -> Result<SqliteVersion, SchemaError> {
    let text: String = conn.query_row(SQLITE_VERSION_SQL, [], |row| row.get(0))?;
    match SqliteVersion::parse(&text) {
        Some(version) if version >= min => Ok(version),
        found => Err(SchemaError::SqliteTooOld { found }),
    }
}

/// Refuses a connection with a temporary object named like one of `objects` or a
/// temporary trigger on one of them.
fn refuse_temporary_clashes(conn: &Connection, objects: &[ObjectGroup]) -> Result<(), SchemaError> {
    for &(_, names) in objects {
        for &name in names {
            let found: i64 =
                conn.query_row(COUNT_TEMPORARY_OBJECT_SQL, [name], |row| row.get(0))?;
            if found != 0 {
                return Err(SchemaError::TemporaryObjectClash);
            }
        }
    }
    Ok(())
}

/// Refuses a database at the last version of `target` whose named objects or unique
/// indexes differ from those of `target`.
fn require_schema(conn: &Connection, target: Target<'_>) -> Result<(), SchemaError> {
    require_objects(conn, target.objects)?;
    target
        .unique_indexes
        .iter()
        .try_for_each(|index| require_unique_index(conn, index))
}

/// Refuses a database whose named objects are not exactly `objects`: one of them is
/// missing, an object of another kind stands under its name (a view named like a
/// table), or a table, index, view or trigger is not listed. The tables and indexes
/// that SQLite creates on its own are left out; any other object counts, whatever
/// its name.
fn require_objects(conn: &Connection, objects: &[ObjectGroup]) -> Result<(), SchemaError> {
    let found = named_objects(conn)?;
    let listed = |kind: &str, name: &str| {
        objects.iter().any(|&(listed_kind, names)| {
            listed_kind.as_str() == kind
                && names.iter().any(|listed| listed.eq_ignore_ascii_case(name))
        })
    };
    let present = |kind: ObjectKind, name: &str| {
        found.iter().any(|(found_kind, found_name)| {
            found_kind == kind.as_str() && found_name.eq_ignore_ascii_case(name)
        })
    };
    let complete = objects
        .iter()
        .all(|&(kind, names)| names.iter().all(|&name| present(kind, name)));
    if complete && found.iter().all(|(kind, name)| listed(kind, name)) {
        Ok(())
    } else {
        Err(SchemaError::UnknownDatabase)
    }
}

/// Refuses a database in which `index` is not a unique index of its table on its
/// columns in order, each compared with [`INDEX_KEY_COLLATION`], partial as listed.
fn require_unique_index(conn: &Connection, index: &UniqueIndex) -> Result<(), SchemaError> {
    let flags: Option<(bool, bool)> = conn
        .query_row(INDEX_FLAGS_SQL, (index.table, index.name), |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    let mut stmt = conn.prepare(INDEX_KEYS_SQL)?;
    let keys = stmt
        .query_map([index.name], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, Option<String>>(1)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    let same_keys = keys.len() == index.columns.len()
        && keys
            .iter()
            .zip(index.columns)
            .all(|((column, collation), listed)| {
                same_name(column.as_deref(), listed)
                    && same_name(collation.as_deref(), INDEX_KEY_COLLATION)
            });
    if flags == Some((true, index.partial)) && same_keys {
        Ok(())
    } else {
        Err(SchemaError::UnknownDatabase)
    }
}

/// Whether SQLite reported `expected`: the name of a column or a collation, which
/// SQLite matches without regard to ASCII case.
fn same_name(found: Option<&str>, expected: &str) -> bool {
    found.is_some_and(|found| found.eq_ignore_ascii_case(expected))
}

/// The `(type, name)` of every object of the main database except those that SQLite
/// creates on its own.
fn named_objects(conn: &Connection) -> Result<Vec<(String, String)>, SchemaError> {
    let mut stmt = conn.prepare(LIST_OBJECTS_SQL)?;
    let rows = stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    let mut found = Vec::new();
    for row in rows {
        let (kind, name, without_sql): (String, String, bool) = row?;
        if !is_sqlite_object(&kind, &name, without_sql) {
            found.push((kind, name));
        }
    }
    Ok(found)
}

/// Whether SQLite created the object on its own: one of [`SQLITE_TABLES`] or the
/// automatic index of a constraint, which has no SQL text.
fn is_sqlite_object(kind: &str, name: &str, without_sql: bool) -> bool {
    if kind == ObjectKind::Index.as_str() {
        return without_sql;
    }
    kind == ObjectKind::Table.as_str()
        && SQLITE_TABLES
            .iter()
            .any(|table| table.eq_ignore_ascii_case(name))
}

fn has_object(conn: &Connection, kind: ObjectKind, name: &str) -> Result<bool, SchemaError> {
    let found: i64 = conn.query_row(COUNT_OBJECT_SQL, (kind.as_str(), name), |row| row.get(0))?;
    Ok(found != 0)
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

/// Reads a positive version number written in ASCII digits only, without leading
/// zeros: the way the framework writes it.
fn parse_version(text: &str) -> Option<u32> {
    parse_number(text).filter(|&version| version > 0 && !text.starts_with('0'))
}

impl From<rusqlite::Error> for SchemaError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.into())
    }
}

/// Keeps the codes of the error and drops everything else: its message, the SQL text
/// and the position in it, and the path of a file that could not be opened.
impl From<rusqlite::Error> for DatabaseFailure {
    fn from(error: rusqlite::Error) -> Self {
        let failure = match &error {
            rusqlite::Error::SqliteFailure(failure, _)
            | rusqlite::Error::SqlInputError { error: failure, .. } => Some(failure),
            _ => None,
        };
        Self {
            code: failure.map(|failure| failure.code),
            extended_code: failure.map(|failure| failure.extended_code),
        }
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
            Self::TemporaryObjectClash => f.write_str(
                "a temporary object of the connection has the name of an index schema object",
            ),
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
