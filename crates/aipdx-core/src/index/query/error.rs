//! Why a query of the index failed. The error holds no path, no SQL text, no SQLite
//! message and no transcript text, so it is safe to log.

use std::fmt;

use crate::index::db::DbError;
use crate::index::migrate::DatabaseFailure;

/// Why a query of the index failed. Holds no path, no SQL text, no SQLite message and
/// no transcript text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueryError {
    /// SQLite reported an error, or a value read from the index had another type than
    /// the query expects.
    Database(DatabaseFailure),
    /// No reader of the index could be had.
    Pool(DbError),
    /// The cursor of the request is malformed or belongs to another list.
    InvalidCursor,
    /// An argument of the request is out of range or malformed.
    InvalidArgument(Argument),
    /// The session asked for does not exist.
    NotFound,
    /// The index held a value that the query does not expect, such as a count that
    /// does not fit its type.
    Unexpected,
}

/// The argument of a request that was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Argument {
    /// The most items of a page, which is outside the range the list allows.
    Limit,
    /// The session id, which is not 36 hexadecimal digits and hyphens in the form of a
    /// transcript name.
    SessionId,
    /// The subagent id, which is longer than 64 bytes or holds a character other than an
    /// ASCII letter, a digit, `_` or `-`.
    AgentId,
}

impl fmt::Display for QueryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(failure) => write!(f, "the index could not be read: {failure}"),
            Self::Pool(error) => write!(f, "no reader of the index: {error}"),
            Self::InvalidCursor => f.write_str("the page cursor is not valid"),
            Self::InvalidArgument(argument) => write!(f, "the {argument} is not valid"),
            Self::NotFound => f.write_str("the session was not found"),
            Self::Unexpected => f.write_str("the index held an unexpected value"),
        }
    }
}

impl fmt::Display for Argument {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Limit => "page limit",
            Self::SessionId => "session id",
            Self::AgentId => "subagent id",
        })
    }
}

impl std::error::Error for QueryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Pool(error) => Some(error),
            _ => None,
        }
    }
}

/// Keeps the codes of the error only, see [`DatabaseFailure`].
impl From<rusqlite::Error> for QueryError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.into())
    }
}

impl From<DbError> for QueryError {
    fn from(error: DbError) -> Self {
        Self::Pool(error)
    }
}

#[cfg(test)]
mod tests;
