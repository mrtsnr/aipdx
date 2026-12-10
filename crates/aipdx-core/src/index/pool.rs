//! A small pool of read-only connections to the index.
//!
//! The pool opens no connection: the index opens them, sets them up as readers and
//! hands them over. A connection taken from the pool goes back when the reader that
//! holds it is dropped, also while a panic unwinds.

#[cfg(test)]
mod tests;

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use rusqlite::Connection;

use super::lock::WriterLock;

/// Read-only connections to the index, handed out one at a time.
///
/// A clone is another handle to the same connections, for another thread. The
/// connections, and the writer lock when the index that opened them holds it, stay
/// open until the last handle and the last reader taken from one are dropped; the
/// connections close before the lock is released.
#[derive(Clone)]
pub struct ReaderPool {
    shared: Arc<Shared>,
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
pub struct PooledReader {
    conn: Option<Connection>,
    shared: Arc<Shared>,
}

/// What every handle of one pool shares.
struct Shared {
    // Fields are dropped in the order they are declared: the idle connections close
    // before this share of the writer lock is released.
    idle: Mutex<Vec<Connection>>,
    returned: Condvar,
    _lock: Option<Arc<WriterLock>>,
}

impl ReaderPool {
    /// A pool of `connections`, set up as readers already, that shares `lock` with the
    /// index that opened them.
    pub(crate) fn new(connections: Vec<Connection>, lock: Option<Arc<WriterLock>>) -> Self {
        let shared = Shared {
            idle: Mutex::new(connections),
            returned: Condvar::new(),
            _lock: lock,
        };
        Self {
            shared: Arc::new(shared),
        }
    }

    /// Takes an idle connection, and waits for one to come back while every one is
    /// out. A thread that holds every connection and asks for one more waits for ever,
    /// so a caller takes one at a time. So does every request once readers that were
    /// leaked, and never dropped, hold every connection.
    ///
    /// ```no_run
    /// fn count(pool: &aipdx_core::index::pool::ReaderPool) -> rusqlite::Result<i64> {
    ///     let reader = pool.get();
    ///     reader
    ///         .connection()
    ///         .query_row("SELECT count(*) FROM meta", [], |row| row.get(0))
    /// }
    /// ```
    pub fn get(&self) -> PooledReader {
        let mut idle = self.shared.lock_idle();
        loop {
            if let Some(conn) = idle.pop() {
                return PooledReader {
                    conn: Some(conn),
                    shared: Arc::clone(&self.shared),
                };
            }
            idle = self
                .shared
                .returned
                .wait(idle)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }
}

impl PooledReader {
    /// The connection, for as long as this reader is held.
    pub fn connection(&self) -> &Connection {
        self.conn
            .as_ref()
            .expect("a reader holds its connection until it is dropped")
    }
}

impl Drop for PooledReader {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            self.shared.give_back(conn);
        }
    }
}

impl Shared {
    /// Puts `conn` back and wakes one waiting request. The wake-up happens under the
    /// lock, so the request looks at the pool only after the connection is back.
    fn give_back(&self, conn: Connection) {
        let mut idle = self.lock_idle();
        idle.push(conn);
        self.returned.notify_one();
    }

    /// The idle connections. A panic while the lock is held cannot leave the list half
    /// changed, as a push or a pop either happens or not, so a poisoned lock is used as
    /// it is.
    fn lock_idle(&self) -> MutexGuard<'_, Vec<Connection>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
