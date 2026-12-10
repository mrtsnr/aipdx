//! The index database of one data directory.
//!
//! [`IndexDb::open`] prepares the data directory, takes the writer lock and only then,
//! as the lock holder, prepares the database file with an owner-only mode and opens
//! the writer connection and the read-only connections. This is the only module that
//! opens the database file.

mod error;
mod settings;
#[cfg(test)]
mod tests;

use std::path::Path;
use std::sync::Arc;

use rusqlite::{Connection, OpenFlags};

pub use error::{DbError, Setting};

use super::fsmode::{DataDir, ModeRepair};
use super::lock::{LockAttempt, WriterLock};
use super::migrate;
use super::pool::ReaderPool;

/// How the writer opens the database file: for reading and writing, without creating
/// it (it exists with an owner-only mode by then) and, on Unix, without following a
/// link in any component of the path. Each connection is used by one thread at a
/// time, so SQLite needs no mutex of its own. The URI flag is left out, but the
/// bundled SQLite reads a name that begins with `file:` as a URI anyway. On Unix the
/// writer is given the absolute path below the resolved data directory, which never
/// does.
const WRITER_FLAGS: OpenFlags = OpenFlags::SQLITE_OPEN_READ_WRITE
    .union(OpenFlags::SQLITE_OPEN_NO_MUTEX)
    .union(OpenFlags::SQLITE_OPEN_NOFOLLOW);
/// How a reader opens the database file: for reading only, otherwise as the writer
/// does. A reader also refuses to write through its settings, so either one alone
/// keeps it from writing.
const READER_FLAGS: OpenFlags = OpenFlags::SQLITE_OPEN_READ_ONLY
    .union(OpenFlags::SQLITE_OPEN_NO_MUTEX)
    .union(OpenFlags::SQLITE_OPEN_NOFOLLOW);
/// How many read-only connections the index opens.
const READER_COUNT: usize = 2;

/// The index of one data directory: when this handle holds the writer lock, the writer
/// and read-only connections.
pub struct IndexDb {
    // Fields are dropped in the order they are declared. The readers close before the
    // writer, so that the writer, when it closes last, can copy the write-ahead log
    // into the database file and remove it. The lock comes last, so it is released
    // only after every connection of this handle has closed.
    readers: Option<ReaderPool>,
    writer: Option<IndexWriter>,
    dir: DataDir,
    repairs: Vec<ModeRepair>,
    lock: Option<Arc<WriterLock>>,
}

/// The only connection that writes the index. It shares the writer lock, so the lock
/// stays held while the writer lives, also after the [`IndexDb`] it came from is
/// dropped.
pub struct IndexWriter {
    conn: Connection,
    // Declared after the connection, so that it is released after the connection closes.
    _lock: Arc<WriterLock>,
}

impl IndexDb {
    /// Opens the index in `data_dir`, creating the directory when it is missing, and
    /// tries to take the writer lock without waiting.
    ///
    /// Every open, read-only or not, sets the owner-only mode on the data directory
    /// and on the lock file when they have another one: the lock file has to be opened
    /// to try the lock. Only the lock holder creates a missing database file and sets
    /// the owner-only mode on the index files, the ones whose name starts with
    /// `index.db`. When another handle holds the lock, in this process or in another
    /// one, the index opens read-only and creates or changes none of those files.
    ///
    /// The lock holder then opens the writer connection, applies its settings, brings
    /// the database to the current schema, switches it to write-ahead log mode and
    /// reads every setting back. Last it opens two read-only connections and reads
    /// their settings back. Any failure on the way returns an error, and the
    /// connections and the lock are released. A database file that another program set
    /// up without any table, index, view or trigger, but with an auto-vacuum mode that
    /// only a rebuild could change, fails with
    /// [`DbError::EmptyDatabaseOfAnotherProgram`] before the migration could try to
    /// rebuild it.
    ///
    /// Right after another handle of this process releases the lock, an open may still
    /// find it held for a moment, and open read-only, when another thread is starting
    /// a child process just then: see the writer lock module.
    pub fn open(data_dir: &Path) -> Result<Self, DbError> {
        let (dir, dir_repair) = DataDir::prepare(data_dir)?;
        let (attempt, lock_repair) = WriterLock::try_acquire(&dir)?;
        let mut repairs: Vec<ModeRepair> = dir_repair.into_iter().chain(lock_repair).collect();
        let LockAttempt::Acquired(lock) = attempt else {
            return Ok(Self {
                readers: None,
                writer: None,
                dir,
                repairs,
                lock: None,
            });
        };
        dir.ensure_database_file()?;
        repairs.extend(dir.tighten_index_file_modes()?);
        let path = dir.database_path();
        let conn = open_writer(&path)?;
        let readers = open_readers(&path)?;
        let lock = Arc::new(lock);
        Ok(Self {
            readers: Some(readers),
            writer: Some(IndexWriter {
                conn,
                _lock: Arc::clone(&lock),
            }),
            dir,
            repairs,
            lock: Some(lock),
        })
    }

    /// True when another handle holds the writer lock: this one writes no index file.
    pub fn is_readonly(&self) -> bool {
        self.lock.is_none()
    }

    /// The data directory as resolved, without links on Unix; the deny list of the
    /// file-opening gate needs this path to refuse the index files.
    pub fn data_dir(&self) -> &Path {
        self.dir.path()
    }

    /// The modes replaced while opening, for a warning that names no path.
    pub fn mode_repairs(&self) -> &[ModeRepair] {
        &self.repairs
    }

    /// Moves the writer out, for the thread that writes the index. `None` when the
    /// index is read-only or the writer was taken already.
    pub fn take_writer(&mut self) -> Option<IndexWriter> {
        self.writer.take()
    }

    /// The read-only connections; `None` when the index is read-only.
    pub fn readers(&self) -> Option<&ReaderPool> {
        self.readers.as_ref()
    }
}

impl IndexWriter {
    /// The connection, for the transactions of the indexer.
    pub fn connection(&mut self) -> &mut Connection {
        &mut self.conn
    }
}

/// Opens the writer connection with its settings and brings the database to the
/// current schema, in write-ahead log mode.
fn open_writer(path: &Path) -> Result<Connection, DbError> {
    let mut conn = open_writer_connection(path)?;
    set_up_writer(&mut conn)?;
    Ok(conn)
}

/// Opens the existing database file for writing, without settings.
fn open_writer_connection(path: &Path) -> Result<Connection, DbError> {
    Ok(Connection::open_with_flags(path, WRITER_FLAGS)?)
}

/// Gives a new writer connection its settings and its database the current schema:
/// the settings first, then the migration, with full synchronization, then
/// write-ahead log mode with `synchronous=NORMAL`, and last every setting read back.
fn set_up_writer(conn: &mut Connection) -> Result<(), DbError> {
    settings::apply_writer(conn)?;
    settings::require_incremental_auto_vacuum(conn)?;
    migrate::migrate(conn)?;
    settings::enable_wal(conn)?;
    settings::verify_writer(conn)
}

/// Opens the read-only connections, each with its settings.
fn open_readers(path: &Path) -> Result<ReaderPool, DbError> {
    let readers = (0..READER_COUNT)
        .map(|_| open_reader(path))
        .collect::<Result<_, _>>()?;
    Ok(ReaderPool::new(readers))
}

/// Opens a read-only connection with its settings.
fn open_reader(path: &Path) -> Result<Connection, DbError> {
    let conn = open_reader_connection(path)?;
    set_up_reader(&conn)?;
    Ok(conn)
}

/// Opens the existing database file for reading only, without settings.
fn open_reader_connection(path: &Path) -> Result<Connection, DbError> {
    Ok(Connection::open_with_flags(path, READER_FLAGS)?)
}

/// Gives a new reader its settings and reads every one of them back.
fn set_up_reader(conn: &Connection) -> Result<(), DbError> {
    settings::apply_reader(conn)?;
    settings::verify_reader(conn)
}
