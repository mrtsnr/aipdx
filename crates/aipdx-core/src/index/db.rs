//! The index database of one data directory.
//!
//! [`IndexDb::open`] prepares the data directory, takes the writer lock and only then,
//! as the lock holder, prepares the database file with an owner-only mode.

mod error;
#[cfg(test)]
mod tests;

use std::path::Path;

pub use error::DbError;

use super::fsmode::{DataDir, ModeRepair};
use super::lock::{LockAttempt, WriterLock};

/// The index of one data directory.
pub struct IndexDb {
    dir: DataDir,
    lock: Option<WriterLock>,
    repairs: Vec<ModeRepair>,
}

impl IndexDb {
    /// Opens the index in `data_dir`, creating the directory when it is missing, and
    /// tries to take the writer lock without waiting.
    ///
    /// The lock holder creates a missing database file and tightens broader modes of
    /// the index files. When another handle holds the lock, in this process or in
    /// another one, the index opens read-only and its files are left as they are.
    pub fn open(data_dir: &Path) -> Result<Self, DbError> {
        let (dir, dir_repair) = DataDir::prepare(data_dir)?;
        let (attempt, lock_repair) = WriterLock::try_acquire(&dir)?;
        let mut repairs: Vec<ModeRepair> = dir_repair.into_iter().chain(lock_repair).collect();
        let LockAttempt::Acquired(lock) = attempt else {
            return Ok(Self {
                dir,
                lock: None,
                repairs,
            });
        };
        dir.ensure_database_file()?;
        repairs.extend(dir.tighten_index_file_modes()?);
        Ok(Self {
            dir,
            lock: Some(lock),
            repairs,
        })
    }

    /// True when another handle holds the writer lock: this one writes nothing.
    pub fn is_readonly(&self) -> bool {
        self.lock.is_none()
    }

    /// The data directory as resolved, without links on Unix; the deny list of the
    /// file-opening gate needs this path to refuse the index files.
    pub fn data_dir(&self) -> &Path {
        self.dir.path()
    }

    /// The modes tightened while opening, for a warning that names no path.
    pub fn mode_repairs(&self) -> &[ModeRepair] {
        &self.repairs
    }
}
