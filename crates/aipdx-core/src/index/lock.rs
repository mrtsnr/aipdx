//! The writer lock of a data directory.
//!
//! One handle at a time writes the index: the one that holds an exclusive lock on the
//! lock file of the data directory. The lock belongs to the open lock file, so closing
//! the file releases it, also when the process ends abnormally. The lock file is never
//! removed: a second writer could then lock a new file while the first one still holds
//! the removed one.

#[cfg(test)]
mod tests;

use super::db::DbError;
use super::fsmode::{DataDir, LockFile, ModeRepair};

/// The exclusive writer lock of a data directory, held until it is dropped.
pub(crate) struct WriterLock {
    _file: LockFile,
}

/// What an attempt to take the writer lock found.
pub(crate) enum LockAttempt {
    /// This handle holds the lock now.
    Acquired(WriterLock),
    /// Another handle holds it, in this process or in another one.
    HeldElsewhere,
}

impl WriterLock {
    /// Opens the lock file of `dir` and tries to lock it without waiting. Returns the
    /// mode tightened on the lock file as well.
    pub(crate) fn try_acquire(dir: &DataDir) -> Result<(LockAttempt, Option<ModeRepair>), DbError> {
        let (file, repair) = dir.open_lock_file()?;
        let attempt = if file.try_lock_exclusive()? {
            LockAttempt::Acquired(Self { _file: file })
        } else {
            LockAttempt::HeldElsewhere
        };
        Ok((attempt, repair))
    }
}
