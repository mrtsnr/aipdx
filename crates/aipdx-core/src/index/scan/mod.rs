//! Discovery of the transcript files of the configuration roots, the decision of what
//! to read of each by comparing it with the index, and reading of their complete lines
//! from where indexing stopped. Nothing here writes the index.
//!
//! The configuration roots are found from the home directory and the configuration
//! directory the caller passes in; this module reads no environment variable. Every
//! look at the file system goes through the file gate ([`crate::safefs`]).

mod classify;
mod discover;
mod read;
mod roots;
#[cfg(all(test, unix))]
pub(crate) mod tests;

use std::fmt;

use crate::index::migrate::DatabaseFailure;

pub use classify::{FileJob, ScanCounts, ScanPlan, classify, plan};
pub(crate) use discover::is_session_id;
pub use discover::{
    DiscoveredFile, Discovery, DiscoveryCounts, ListingState, Observed, ScanRoot, SourceDiscovery,
    discover,
};
pub use read::{
    AppendReader, Chunk, FileState, MAX_LINE_BYTES, Piece, ReadError, ResumePoint, RewriteReason,
    Start,
};
pub use roots::{
    AcceptedRoot, RootCandidate, RootOrigin, RootReport, RootState, default_candidates,
    resolve_roots,
};

/// Why a scan stopped. Holds no path and no SQL text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanError {
    /// Reading the index failed.
    Database(DatabaseFailure),
    /// The platform reports no file identities yet, so the gate cannot tell a listed
    /// file from one opened later.
    Unsupported,
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::Database(failure) => return write!(f, "the index could not be read: {failure}"),
            Self::Unsupported => "scanning transcripts is not supported on this platform",
        };
        f.write_str(text)
    }
}

impl std::error::Error for ScanError {}

impl From<rusqlite::Error> for ScanError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Database(error.into())
    }
}
