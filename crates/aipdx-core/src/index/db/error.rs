//! Why the index could not be opened. The error holds no path, so it is safe to log.

use std::fmt;
use std::io;

use crate::index::fsmode::IndexFile;

/// Why the index could not be opened. Holds no path and no file name.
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
        }
    }
}

impl std::error::Error for DbError {}
