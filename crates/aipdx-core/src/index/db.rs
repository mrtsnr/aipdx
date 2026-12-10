//! The index database of one data directory.
//!
//! [`IndexDb::open`] prepares the data directory and the database file with
//! owner-only modes before anything else touches them.

mod error;
#[cfg(test)]
mod tests;

use std::path::Path;

pub use error::DbError;

use super::fsmode::{DataDir, ModeRepair};

/// The index of one data directory.
pub struct IndexDb {
    dir: DataDir,
    repairs: Vec<ModeRepair>,
}

impl IndexDb {
    /// Opens the index in `data_dir`, creating the directory and the database file
    /// when they are missing and tightening broader modes of the existing ones.
    pub fn open(data_dir: &Path) -> Result<Self, DbError> {
        let (dir, dir_repair) = DataDir::prepare(data_dir)?;
        dir.ensure_database_file()?;
        let mut repairs: Vec<ModeRepair> = dir_repair.into_iter().collect();
        repairs.extend(dir.tighten_index_file_modes()?);
        Ok(Self { dir, repairs })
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
