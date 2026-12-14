//! The error that a command sends to the frontend: a kind and a fixed message.
//!
//! The kind is an identifier the frontend can act on. The message depends on the kind
//! only, so it never holds a path, a file name, SQL text, a SQLite message, an id or
//! any other value of the failure.

use rusqlite::ErrorCode;
use serde::Serialize;

use crate::index::db::DbError;
use crate::index::migrate::{DatabaseFailure, SchemaError};
use crate::index::query::QueryError;
use crate::index::write::WriteError;

/// What went wrong, as the frontend tells failures apart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum ErrorKind {
    /// The index has not been opened yet.
    #[serde(rename = "index.unavailable")]
    IndexUnavailable,
    /// Another instance writes the index and has not created its database yet.
    #[serde(rename = "index.missing")]
    IndexMissing,
    /// Another instance writes the index and has not brought it up to date yet.
    #[serde(rename = "index.not_ready")]
    IndexNotReady,
    /// The index database was written by a newer version of the application.
    #[serde(rename = "index.newer_schema")]
    IndexNewerSchema,
    /// The index database, its directory or one of its files cannot be used.
    #[serde(rename = "index.unusable")]
    IndexUnusable,
    /// The index database stayed locked for longer than the application waits.
    #[serde(rename = "index.busy")]
    IndexBusy,
    /// The index database is damaged.
    #[serde(rename = "index.corrupt")]
    IndexCorrupt,
    /// Reading or writing the index database failed for another reason.
    #[serde(rename = "index.failed")]
    IndexFailed,
    /// The transcript roots, or the gate that reads them, could not be set up, or
    /// this platform cannot read transcripts.
    #[serde(rename = "index.setup_failed")]
    IndexSetupFailed,
    /// The indexing stopped on an unexpected error of the application.
    #[serde(rename = "index.crashed")]
    IndexCrashed,
    /// The cursor of the request does not belong to the list asked for.
    #[serde(rename = "query.invalid_cursor")]
    InvalidCursor,
    /// An argument of the request is out of range or malformed.
    #[serde(rename = "query.invalid_argument")]
    InvalidArgument,
    /// The session asked for does not exist.
    #[serde(rename = "query.not_found")]
    NotFound,
    /// The index held a value that the application does not expect.
    #[serde(rename = "internal")]
    Internal,
}

impl ErrorKind {
    /// The fixed message of the kind.
    pub const fn message(self) -> &'static str {
        match self {
            Self::IndexUnavailable => "the index is not open yet",
            Self::IndexMissing => "the index database does not exist yet",
            Self::IndexNotReady => "the index database is not ready yet",
            Self::IndexNewerSchema => "the index database belongs to a newer version",
            Self::IndexUnusable => "the index database cannot be used",
            Self::IndexBusy => "the index database is busy",
            Self::IndexCorrupt => "the index database is damaged",
            Self::IndexFailed => "the index database could not be read or written",
            Self::IndexSetupFailed => "the transcript folders could not be prepared for reading",
            Self::IndexCrashed => "indexing hit an unexpected error",
            Self::InvalidCursor => "the page cursor is not valid",
            Self::InvalidArgument => "an argument of the request is not valid",
            Self::NotFound => "the session was not found",
            Self::Internal => "an unexpected error occurred",
        }
    }
}

/// The error of a command, as the frontend receives it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct AppError {
    /// What went wrong.
    pub kind: ErrorKind,
    /// The fixed message of the kind, for a log.
    pub message: &'static str,
}

impl AppError {
    /// The error of the given kind, with its fixed message.
    pub const fn new(kind: ErrorKind) -> Self {
        Self {
            kind,
            message: kind.message(),
        }
    }
}

impl From<DbError> for AppError {
    fn from(error: DbError) -> Self {
        Self::new(db_error_kind(error))
    }
}

impl From<WriteError> for AppError {
    fn from(error: WriteError) -> Self {
        Self::new(write_error_kind(error))
    }
}

impl From<QueryError> for AppError {
    fn from(error: QueryError) -> Self {
        Self::new(query_error_kind(error))
    }
}

/// The kind of a failure to open or read the index.
// No wildcard arm: a new variant fails to compile here until it is mapped.
#[deny(
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants
)]
const fn db_error_kind(error: DbError) -> ErrorKind {
    match error {
        DbError::Missing => ErrorKind::IndexMissing,
        DbError::NotReady { .. } => ErrorKind::IndexNotReady,
        DbError::Schema(SchemaError::NewerSchema { .. }) => ErrorKind::IndexNewerSchema,
        DbError::Schema(SchemaError::Database(failure)) | DbError::Database(failure) => {
            failure_kind(failure)
        }
        DbError::Schema(
            SchemaError::SqliteTooOld { .. }
            | SchemaError::UnknownDatabase
            | SchemaError::InvalidVersion
            | SchemaError::ForeignKeyViolation
            | SchemaError::TemporaryObjectClash,
        )
        | DbError::EmptyDatabaseOfAnotherProgram
        | DbError::DataDir(_)
        | DbError::NotADirectory
        | DbError::NotARegularFile(_)
        | DbError::File(..)
        | DbError::Lock(_)
        | DbError::Setting(_) => ErrorKind::IndexUnusable,
        DbError::NoReader => ErrorKind::IndexFailed,
    }
}

/// The kind of a failure that stopped writing the index.
// No wildcard arm: a new variant fails to compile here until it is mapped.
#[deny(
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants
)]
const fn write_error_kind(error: WriteError) -> ErrorKind {
    match error {
        WriteError::Database(failure) => failure_kind(failure),
        WriteError::Unsupported => ErrorKind::IndexSetupFailed,
    }
}

/// The kind of a failure of a query of the index.
// No wildcard arm: a new variant fails to compile here until it is mapped.
#[deny(
    clippy::wildcard_enum_match_arm,
    clippy::match_wildcard_for_single_variants
)]
const fn query_error_kind(error: QueryError) -> ErrorKind {
    match error {
        QueryError::Database(failure) => failure_kind(failure),
        QueryError::Pool(error) => db_error_kind(error),
        QueryError::InvalidCursor => ErrorKind::InvalidCursor,
        QueryError::InvalidArgument(_) => ErrorKind::InvalidArgument,
        QueryError::NotFound => ErrorKind::NotFound,
        QueryError::Unexpected => ErrorKind::Internal,
    }
}

/// The kind of an error that SQLite or rusqlite reported, from its codes.
const fn failure_kind(failure: DatabaseFailure) -> ErrorKind {
    match failure.code {
        Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => ErrorKind::IndexBusy,
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => ErrorKind::IndexCorrupt,
        Some(_) => ErrorKind::IndexFailed,
        None => ErrorKind::Internal,
    }
}

#[cfg(test)]
mod tests;
