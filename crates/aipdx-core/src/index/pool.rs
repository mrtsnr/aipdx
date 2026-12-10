//! A small pool of read-only connections to the index.
//!
//! The pool opens no connection: the index opens them, sets them up as readers and
//! hands them over. A connection taken from the pool goes back when the reader that
//! holds it is dropped, also while a panic unwinds.

#[cfg(test)]
mod tests;

use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

use rusqlite::Connection;

/// Read-only connections to the index, handed out one at a time.
pub struct ReaderPool {
    idle: Mutex<Vec<Connection>>,
    returned: Condvar,
}

/// A connection taken from a [`ReaderPool`], which gets it back when this is dropped.
///
/// It lends the connection by reference only, so the connection cannot leave the
/// pool:
///
/// ```compile_fail
/// fn keep(pool: &aipdx_core::index::pool::ReaderPool) -> &rusqlite::Connection {
///     let reader = pool.get();
///     reader.connection()
/// }
/// ```
pub struct PooledReader<'pool> {
    pool: &'pool ReaderPool,
    conn: Option<Connection>,
}

impl ReaderPool {
    /// A pool of `connections`, set up as readers already.
    pub(crate) fn new(connections: Vec<Connection>) -> Self {
        Self {
            idle: Mutex::new(connections),
            returned: Condvar::new(),
        }
    }

    /// Takes an idle connection, and waits for one to come back while every one is
    /// out. A thread that holds every connection and asks for one more waits for ever,
    /// so a caller takes one at a time.
    ///
    /// ```no_run
    /// fn count(pool: &aipdx_core::index::pool::ReaderPool) -> rusqlite::Result<i64> {
    ///     let reader = pool.get();
    ///     reader
    ///         .connection()
    ///         .query_row("SELECT count(*) FROM meta", [], |row| row.get(0))
    /// }
    /// ```
    pub fn get(&self) -> PooledReader<'_> {
        let mut idle = self.lock_idle();
        loop {
            if let Some(conn) = idle.pop() {
                return PooledReader {
                    pool: self,
                    conn: Some(conn),
                };
            }
            idle = self
                .returned
                .wait(idle)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// The idle connections. A panic while the lock is held cannot leave the list half
    /// changed, as a push or a pop either happens or not, so a poisoned lock is used as
    /// it is.
    fn lock_idle(&self) -> MutexGuard<'_, Vec<Connection>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl PooledReader<'_> {
    /// The connection, for as long as this reader is held.
    pub fn connection(&self) -> &Connection {
        self.conn
            .as_ref()
            .expect("a reader holds its connection until it is dropped")
    }
}

impl Drop for PooledReader<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            self.pool.lock_idle().push(conn);
            self.pool.returned.notify_one();
        }
    }
}
