//! The state of the index and of the indexing that runs.

use serde::Serialize;

use super::error::ErrorKind;
use super::project::RootRef;
use crate::index::query::StoredStatus;
use crate::index::write::PassProgress;

/// What the indexing is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum IndexPhase {
    /// The index is being opened.
    Starting,
    /// The transcript roots are being listed.
    Scanning,
    /// Transcripts are being read into the index.
    Indexing,
    /// The index can be read; it may be behind the transcripts.
    Ready,
    /// The indexing stopped on an error.
    Failed,
}

/// How far the indexing has got.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct IndexProgress {
    /// What the indexing is doing.
    pub phase: IndexPhase,
    /// Planned transcripts done with, whether read or not.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub files_done: u64,
    /// Transcripts the indexing planned to read.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub files_total: u64,
    /// Bytes of the planned reading done with.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub bytes_done: u64,
    /// Bytes the indexing planned to read.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub bytes_total: u64,
    /// Lines that could not be parsed or read.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub bad_lines: u64,
}

impl IndexProgress {
    /// The progress of an indexing pass, in the given phase.
    pub const fn new(phase: IndexPhase, progress: &PassProgress) -> Self {
        Self {
            phase,
            files_done: progress.files_done,
            files_total: progress.files_total,
            bytes_done: progress.bytes_done,
            bytes_total: progress.bytes_total,
            bad_lines: progress.bad_lines,
        }
    }
}

/// How long the index keeps the sessions of transcripts that are gone. There is no
/// such rule yet, so no value of this type exists and the field that holds it is
/// always `null`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Retention {}

/// The state of the index.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct IndexStatus {
    /// What the indexing is doing.
    pub phase: IndexPhase,
    /// Why the indexing stopped: set when the phase is `failed`, and `null` in every
    /// other phase.
    pub failure: Option<ErrorKind>,
    /// Planned transcripts done with, whether read or not.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub files_done: u64,
    /// Transcripts the indexing planned to read.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub files_total: u64,
    /// Bytes of the planned reading done with.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub bytes_done: u64,
    /// Bytes the indexing planned to read.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub bytes_total: u64,
    /// Lines that could not be parsed or read.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub bad_lines: u64,
    /// The transcript roots the index reads.
    pub roots: Vec<RootRef>,
    /// Whether the index follows changes of the transcripts as they happen.
    pub watching: bool,
    /// Whether this instance only reads the index, as another instance writes it.
    pub readonly: bool,
    /// How long the sessions of gone transcripts are kept; always `null` for now.
    pub retention: Option<Retention>,
    /// Size of the index database file in bytes.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub db_bytes: u64,
}

impl IndexStatus {
    /// The status of an index in the phase of `progress`, with its counts, the roots
    /// and the size that the index holds, and whether this instance only reads it.
    /// `failure` is kept in the `failed` phase and left out in every other one, so the
    /// status names a reason only when the indexing stopped; `null` stays when the
    /// reason is not known. The index follows no changes as they happen and keeps no
    /// retention rule.
    pub fn new(
        progress: &IndexProgress,
        failure: Option<ErrorKind>,
        stored: StoredStatus,
        readonly: bool,
    ) -> Self {
        Self {
            phase: progress.phase,
            failure: failure.filter(|_| progress.phase == IndexPhase::Failed),
            files_done: progress.files_done,
            files_total: progress.files_total,
            bytes_done: progress.bytes_done,
            bytes_total: progress.bytes_total,
            bad_lines: progress.bad_lines,
            roots: stored.roots,
            watching: false,
            readonly,
            retention: None,
            db_bytes: stored.db_bytes,
        }
    }
}

#[cfg(test)]
mod tests;
