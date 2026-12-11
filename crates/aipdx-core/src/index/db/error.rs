//! Why the index could not be opened or read. The error holds no path, so it is safe to
//! log.

use std::fmt;
use std::io;

use crate::index::fsmode::IndexFile;
use crate::index::migrate::{DatabaseFailure, SchemaError};

/// Why the index could not be opened or read. Holds no path, no file name, no SQL text
/// and no SQLite message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DbError {
    /// The data directory could not be created, resolved or listed.
    DataDir(io::ErrorKind),
    /// The data directory path names something other than a directory.
    NotADirectory,
    /// An index file is a link, a directory or another entry that is not a regular
    /// file.
    NotARegularFile(IndexFile),
    /// A file of the index could not be created, inspected or given its mode.
    File(IndexFile, io::ErrorKind),
    /// The writer lock could not be taken for a reason other than another holder.
    Lock(io::ErrorKind),
    /// Another handle holds the writer lock and has not created the database file yet.
    Missing,
    /// Another handle holds the writer lock and has not brought the database to the
    /// schema version of this build yet: the database is older, or new and empty.
    NotReady {
        /// The schema version of the database; 0 for a new, empty database.
        found: u32,
        /// The schema version of this build.
        expected: u32,
    },
    /// The SQLite library or the schema of the database refused the database.
    Schema(SchemaError),
    /// The database file holds no table, index, view or trigger, but another program
    /// has already fixed in it an auto-vacuum mode that the index cannot use. Only a
    /// rebuild changes that mode, and SQLite rebuilds a database by attaching another
    /// one, which no index connection may do. The open changes nothing in the file,
    /// apart from rolling back a transaction that another program left unfinished, as
    /// any connection does. The file holds no data of the index: removing it lets the
    /// next open create the index anew.
    EmptyDatabaseOfAnotherProgram,
    /// SQLite reported an error while opening or setting up a connection.
    Database(DatabaseFailure),
    /// A connection setting did not take effect.
    Setting(Setting),
    /// Every read-only connection of the index was closed, each because it could not
    /// be set up again when it came back to the pool.
    NoReader,
}

/// A connection setting of the index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Setting {
    /// No other database may be attached to the connection.
    DatabaseLimit,
    /// Double-quoted text is never read as a string.
    DoubleQuotedStrings,
    /// How long a statement waits for a lock held by another connection.
    BusyTimeout,
    /// Foreign keys are enforced.
    ForeignKeys,
    /// Deleted content is overwritten.
    SecureDelete,
    /// Whether the connection refuses to write.
    QueryOnly,
    /// The size of the page cache.
    CacheSize,
    /// How much of the file is read through memory mapping.
    MmapSize,
    /// The size the journal is cut back to after a transaction.
    JournalSizeLimit,
    /// The journal mode of the database.
    JournalMode,
    /// How often SQLite waits for data to reach the disk.
    Synchronous,
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::DataDir(kind) => {
                write!(f, "the index data directory could not be prepared: {kind}")
            }
            Self::NotADirectory => f.write_str("the index data directory is not a directory"),
            Self::NotARegularFile(file) => write!(f, "{file} is not a regular file"),
            Self::File(file, kind) => write!(f, "{file} could not be prepared: {kind}"),
            Self::Lock(kind) => {
                write!(f, "the writer lock of the index could not be taken: {kind}")
            }
            Self::Missing => f.write_str("the index database does not exist yet"),
            Self::NotReady { found, expected } => write!(
                f,
                "the index database is at schema version {found}, not yet at {expected}"
            ),
            Self::Schema(_) => f.write_str("the index database could not be used"),
            Self::EmptyDatabaseOfAnotherProgram => f.write_str(
                "the index database file holds no data but was set up by another program; \
                 removing it lets the index be created anew",
            ),
            Self::Database(failure) => {
                write!(f, "the index database could not be opened: {failure}")
            }
            Self::Setting(setting) => write!(f, "{setting} did not take effect"),
            Self::NoReader => f.write_str("no read-only connection of the index is left"),
        }
    }
}

impl std::error::Error for DbError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Schema(error) => Some(error),
            _ => None,
        }
    }
}

impl From<SchemaError> for DbError {
    fn from(error: SchemaError) -> Self {
        Self::Schema(error)
    }
}

/// Keeps the codes of the error only, see [`DatabaseFailure`].
impl From<rusqlite::Error> for DbError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.into())
    }
}

impl fmt::Display for Setting {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DatabaseLimit => "the limit on further databases of a connection",
            Self::DoubleQuotedStrings => "the refusal of double-quoted strings",
            Self::BusyTimeout => "the busy timeout",
            Self::ForeignKeys => "the enforcement of foreign keys",
            Self::SecureDelete => "the overwriting of deleted content",
            Self::QueryOnly => "the read-only state of a connection",
            Self::CacheSize => "the page cache size",
            Self::MmapSize => "the memory-mapped size",
            Self::JournalSizeLimit => "the journal size limit",
            Self::JournalMode => "the journal mode",
            Self::Synchronous => "the synchronous setting",
        })
    }
}
