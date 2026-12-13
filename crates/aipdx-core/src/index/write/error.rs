//! Why writing the index stopped. The error holds no path, so it is safe to log.

#[cfg(test)]
mod tests;

use std::fmt;

use crate::index::migrate::DatabaseFailure;
use crate::index::scan::ScanError;

/// Why writing the index stopped. Holds no path, no SQL text, no SQLite message and
/// no transcript text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// SQLite reported an error.
    Database(DatabaseFailure),
    /// The platform reports no file identities yet, so transcripts cannot be told
    /// apart.
    Unsupported,
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Database(failure) => write!(f, "the index could not be written: {failure}"),
            Self::Unsupported => {
                f.write_str("indexing transcripts is not supported on this platform")
            }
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

/// A pass stops where its planning stopped, with the codes of a failure to read the
/// index.
impl From<ScanError> for WriteError {
    fn from(error: ScanError) -> Self {
        match error {
            ScanError::Database(failure) => Self::Database(failure),
            ScanError::Unsupported => Self::Unsupported,
        }
    }
}
