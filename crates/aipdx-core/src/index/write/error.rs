//! Why writing the index stopped. The error holds no path, so it is safe to log.

use std::fmt;

use crate::index::migrate::DatabaseFailure;

/// Why writing the index stopped. Holds no path, no SQL text, no SQLite message and
/// no transcript text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// SQLite reported an error.
    Database(DatabaseFailure),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(failure) => write!(f, "the index could not be written: {failure}"),
        }
    }
}

impl std::error::Error for WriteError {}

/// Keeps the codes of the error only, see [`DatabaseFailure`].
impl From<rusqlite::Error> for WriteError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.into())
    }
}
