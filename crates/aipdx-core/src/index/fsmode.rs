//! The data directory of the index and the modes of the files in it.
//!
//! The directory may be entered by its owner only (mode 0700) and every index file in
//! it may be read and written by its owner only (mode 0600). The modes are given
//! explicitly when the directory and the database file are created, so they do not
//! depend on the file creation mask of the process, and they are checked again at
//! every open. Any other mode, the set-user-ID, set-group-ID and sticky bits included,
//! is replaced: on the directory and the index files by path, without opening them
//! (opening and closing a database file in a process drops the locks SQLite holds on
//! it there), on the lock file through the handle that is open anyway. Other systems
//! have no such modes; there the directory relies on the access rules of the user
//! profile.
//!
//! The writer lock file lives here too. It is opened, never read, written, shortened
//! or removed.
//!
//! Files that other code of the program creates get no explicit mode;
//! [`restrict_umask`] keeps the group and others out of the mode they are created
//! with, and the program calls it once at start.

#[cfg(test)]
mod tests;

#[cfg(unix)]
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
#[cfg(unix)]
use std::fs::{Metadata, Permissions};
use std::io;
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

#[cfg(unix)]
use rustix::fs::Mode;

use super::db::DbError;

/// Mode of the data directory: owner only.
#[cfg(unix)]
const DATA_DIR_MODE: u32 = 0o700;
/// Mode of every index file: read and write for the owner only.
#[cfg(unix)]
const FILE_MODE: u32 = 0o600;
/// The permission bits with the set-user-ID, set-group-ID and sticky bits.
#[cfg(unix)]
const MODE_BITS: u32 = 0o7777;
/// Name of the database file; its journals and copies share it as a prefix.
pub(crate) const DATABASE_FILE: &str = "index.db";
/// Name of the writer lock file.
pub(crate) const LOCK_FILE: &str = "aipdx.lock";
/// What follows the database file name in the name of its write-ahead log.
#[cfg(unix)]
const WAL_SUFFIX: &[u8] = b"-wal";
/// What follows it in the name of the shared memory file of the log.
#[cfg(unix)]
const SHARED_MEMORY_SUFFIX: &[u8] = b"-shm";
/// What follows it in the name of the rollback journal.
#[cfg(unix)]
const JOURNAL_SUFFIX: &[u8] = b"-journal";
/// The permissions that the file creation mask removes: every one of the group and of
/// others.
#[cfg(unix)]
const CREATION_MASK: Mode = Mode::RWXG.union(Mode::RWXO);

/// Removes every permission of the group and of others from the mode that each file
/// and directory gets when the process creates it from now on, whatever creation mode
/// the code asks for; the programs that the process starts inherit the mask. Only the
/// mode at creation is limited: a mode set afterwards, as `fs::set_permissions` and
/// the permission copy of `fs::copy` do, is not, and neither is the mode of a file
/// created in a directory with a default access control list, which takes the place
/// of the mask there.
///
/// The file creation mask belongs to the whole process, so the program calls this
/// once at start, before it starts other threads; the index does not call it on its
/// own, as a library must not change a setting of the whole process behind the back
/// of the program that uses it. The previous mask is not returned: putting it back
/// later would race with every other thread that creates a file. Other systems have
/// no file creation mask; there this does nothing.
pub fn restrict_umask() {
    #[cfg(unix)]
    rustix::process::umask(CREATION_MASK);
}

/// A file or directory of the index whose mode was set to its owner-only mode while
/// the index was opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeRepair {
    /// Which one.
    pub file: IndexFile,
    /// Its mode before, permission bits only.
    pub previous_mode: u32,
}

/// A file of the data directory; errors and repairs name it instead of its path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IndexFile {
    /// The data directory itself.
    DataDir,
    /// The database file.
    Database,
    /// The write-ahead log of the database.
    Wal,
    /// The shared memory file of the write-ahead log.
    SharedMemory,
    /// The rollback journal of the database.
    Journal,
    /// Another file whose name starts with the database file name, such as a copy.
    OtherIndexFile,
    /// The writer lock file.
    Lock,
}

impl fmt::Display for IndexFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::DataDir => "the index data directory",
            Self::Database => "the index database file",
            Self::Wal => "the write-ahead log of the index",
            Self::SharedMemory => "the shared memory file of the index",
            Self::Journal => "the rollback journal of the index",
            Self::OtherIndexFile => "a file of the index",
            Self::Lock => "the writer lock file of the index",
        })
    }
}

/// A data directory that exists, is a directory and has an owner-only mode.
pub(crate) struct DataDir {
    path: PathBuf,
}

impl DataDir {
    /// Creates the directory and its missing parents with an owner-only mode, resolves
    /// it to a path without links on Unix and replaces any other mode of it.
    ///
    /// A link the user made to keep the data elsewhere is followed; SQLite opens the
    /// database without following links in any component, so it gets the resolved
    /// path. Other systems keep the path as given.
    pub(crate) fn prepare(path: &Path) -> Result<(Self, Option<ModeRepair>), DbError> {
        create_directory(path)?;
        let path = resolve(path)?;
        let meta = fs::metadata(&path).map_err(|error| DbError::DataDir(error.kind()))?;
        if !meta.is_dir() {
            return Err(DbError::NotADirectory);
        }
        #[cfg(unix)]
        let repair = tighten(&meta, IndexFile::DataDir, DATA_DIR_MODE, |mode| {
            fs::set_permissions(&path, mode)
        })?;
        #[cfg(not(unix))]
        let repair = None;
        Ok((Self { path }, repair))
    }

    /// The directory, resolved on Unix.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// The database file in the directory.
    pub(crate) fn database_path(&self) -> PathBuf {
        self.path.join(DATABASE_FILE)
    }

    /// Creates the database file with an owner-only mode when it is missing and closes
    /// it at once, so SQLite never creates it with a mode of its own.
    ///
    /// The creation fails on any existing entry, a link included, so an existing file
    /// is neither followed nor opened nor shortened; it is only looked at.
    pub(crate) fn ensure_database_file(&self) -> Result<(), DbError> {
        let path = self.database_path();
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(FILE_MODE);
        match options.open(&path) {
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                let meta = fs::symlink_metadata(&path)
                    .map_err(|error| DbError::File(IndexFile::Database, error.kind()))?;
                if meta.is_file() {
                    Ok(())
                } else {
                    Err(DbError::NotARegularFile(IndexFile::Database))
                }
            }
            Err(error) => Err(DbError::File(IndexFile::Database, error.kind())),
        }
    }

    /// Whether the database file exists, looking at the entry only: it is neither
    /// followed nor opened. A link, a directory or another entry that is not a regular
    /// file in its place fails.
    pub(crate) fn has_database_file(&self) -> Result<bool, DbError> {
        match fs::symlink_metadata(self.database_path()) {
            Ok(meta) if meta.is_file() => Ok(true),
            Ok(_) => Err(DbError::NotARegularFile(IndexFile::Database)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(DbError::File(IndexFile::Database, error.kind())),
        }
    }

    /// Opens the writer lock file, creating it with an owner-only mode when it is
    /// missing, and replaces any other mode through the open file. A link in its place
    /// is not followed.
    pub(crate) fn open_lock_file(&self) -> Result<(LockFile, Option<ModeRepair>), DbError> {
        let mut options = OpenOptions::new();
        // Windows locks no file that is open for appending only.
        options.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        options.mode(FILE_MODE).custom_flags(libc::O_NOFOLLOW);
        let file = options
            .open(self.path.join(LOCK_FILE))
            .map_err(|error| DbError::File(IndexFile::Lock, error.kind()))?;
        let meta = file
            .metadata()
            .map_err(|error| DbError::File(IndexFile::Lock, error.kind()))?;
        if !meta.is_file() {
            return Err(DbError::NotARegularFile(IndexFile::Lock));
        }
        #[cfg(unix)]
        let repair = tighten(&meta, IndexFile::Lock, FILE_MODE, |mode| {
            file.set_permissions(mode)
        })?;
        #[cfg(not(unix))]
        let repair = None;
        Ok((LockFile { file }, repair))
    }

    /// Gives every regular file whose name starts with the database file name an
    /// owner-only mode by path, without opening it, and returns what it tightened.
    /// Links and other entries that are not regular files are left alone, and so is an
    /// entry that is gone by the time it is looked at.
    #[cfg(unix)]
    pub(crate) fn tighten_index_file_modes(&self) -> Result<Vec<ModeRepair>, DbError> {
        let entries = fs::read_dir(&self.path).map_err(|error| DbError::DataDir(error.kind()))?;
        let mut repairs = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| DbError::DataDir(error.kind()))?;
            let Some(file) = index_file(&entry.file_name()) else {
                continue;
            };
            repairs.extend(tighten_index_file(&entry.path(), file)?);
        }
        Ok(repairs)
    }

    /// Other systems have no modes to tighten.
    #[cfg(not(unix))]
    pub(crate) fn tighten_index_file_modes(&self) -> Result<Vec<ModeRepair>, DbError> {
        Ok(Vec::new())
    }
}

/// The open writer lock file. Closing it releases every lock taken through it.
pub(crate) struct LockFile {
    file: File,
}

impl LockFile {
    /// Takes an exclusive lock without waiting (`flock` on Unix, `LockFileEx` on
    /// Windows). `false` when another open handle of the file holds a lock, in this
    /// process or in another one.
    pub(crate) fn try_lock_exclusive(&self) -> Result<bool, DbError> {
        match self.file.try_lock() {
            Ok(()) => Ok(true),
            Err(TryLockError::WouldBlock) => Ok(false),
            Err(TryLockError::Error(error)) => Err(DbError::Lock(error.kind())),
        }
    }
}

/// Creates the directory with its missing parents. An existing entry is not an error
/// here: the caller looks at what it is.
fn create_directory(path: &Path) -> Result<(), DbError> {
    let mut builder = DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    builder.mode(DATA_DIR_MODE);
    match builder.create(path) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
            Err(DbError::DataDir(error.kind()))
        }
        _ => Ok(()),
    }
}

/// The path with every link resolved.
#[cfg(unix)]
fn resolve(path: &Path) -> Result<PathBuf, DbError> {
    fs::canonicalize(path).map_err(|error| DbError::DataDir(error.kind()))
}

/// The path as given: SQLite follows links on other systems.
#[cfg(not(unix))]
fn resolve(path: &Path) -> Result<PathBuf, DbError> {
    Ok(path.to_path_buf())
}

/// Gives a file `mode` through `apply` when its permission bits differ from it, and
/// reports the bits it had.
#[cfg(unix)]
fn tighten(
    meta: &Metadata,
    file: IndexFile,
    mode: u32,
    apply: impl FnOnce(Permissions) -> io::Result<()>,
) -> Result<Option<ModeRepair>, DbError> {
    let Some(previous_mode) = differing_mode(meta, mode) else {
        return Ok(None);
    };
    apply(Permissions::from_mode(mode)).map_err(|error| DbError::File(file, error.kind()))?;
    Ok(Some(ModeRepair {
        file,
        previous_mode,
    }))
}

/// Gives the index file at `path` an owner-only mode by path when it is a regular
/// file with another mode. An entry that is gone by now is skipped.
#[cfg(unix)]
fn tighten_index_file(path: &Path, file: IndexFile) -> Result<Option<ModeRepair>, DbError> {
    let Some(meta) = skip_if_gone(fs::symlink_metadata(path), file)? else {
        return Ok(None);
    };
    if !meta.is_file() {
        return Ok(None);
    }
    let Some(previous_mode) = differing_mode(&meta, FILE_MODE) else {
        return Ok(None);
    };
    let changed = skip_if_gone(
        fs::set_permissions(path, Permissions::from_mode(FILE_MODE)),
        file,
    )?;
    Ok(changed.map(|()| ModeRepair {
        file,
        previous_mode,
    }))
}

/// The permission bits of a file when they differ from `mode`.
#[cfg(unix)]
fn differing_mode(meta: &Metadata, mode: u32) -> Option<u32> {
    let previous_mode = meta.permissions().mode() & MODE_BITS;
    (previous_mode != mode).then_some(previous_mode)
}

/// The value of `result`, or `None` when the entry it looked at no longer exists.
///
/// A file listed a moment ago may be gone: another process that closes the database
/// last removes its write-ahead log and its shared memory file. Any other error stays
/// an error of `file`.
#[cfg(unix)]
fn skip_if_gone<T>(result: io::Result<T>, file: IndexFile) -> Result<Option<T>, DbError> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(DbError::File(file, error.kind())),
    }
}

/// Which index file a directory entry is, by name; `None` for other entries.
#[cfg(unix)]
fn index_file(name: &OsStr) -> Option<IndexFile> {
    let suffix = name
        .as_encoded_bytes()
        .strip_prefix(DATABASE_FILE.as_bytes())?;
    Some(match suffix {
        [] => IndexFile::Database,
        WAL_SUFFIX => IndexFile::Wal,
        SHARED_MEMORY_SUFFIX => IndexFile::SharedMemory,
        JOURNAL_SUFFIX => IndexFile::Journal,
        _ => IndexFile::OtherIndexFile,
    })
}
