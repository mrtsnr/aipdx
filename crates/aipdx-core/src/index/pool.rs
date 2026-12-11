//! A small pool of read-only connections to the index.
//!
//! The pool opens no connection: the index opens them, sets them up as readers and
//! hands them over, with the step that sets a connection up again. A connection taken
//! from the pool goes back when the reader that holds it is dropped, also while a
//! panic unwinds, and starts again as it was first set up: a transaction its holder
//! left open is rolled back and its settings are applied and read back again. A
//! connection that fails this is closed instead.

#[cfg(test)]
mod tests;

use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

use rusqlite::Connection;

use super::db::DbError;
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

/// A connection taken from a [`ReaderPool`], which gets it back, set up again, when this
/// is dropped.
///
/// It lends the connection by reference only, so the connection cannot leave the
/// pool:
///
/// ```compile_fail
/// fn keep(pool: &aipdx_core::index::pool::ReaderPool) -> &rusqlite::Connection {
///     let reader = pool.get().expect("a reader");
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
    idle: Mutex<Idle>,
    returned: Condvar,
    /// Sets a connection that comes back up again as it was first set up.
    reset: fn(&Connection) -> Result<(), DbError>,
    _lock: Option<Arc<WriterLock>>,
}

/// The connections in the pool, and how many the pool has, in it or out of it.
struct Idle {
    connections: Vec<Connection>,
    /// Goes down by one for each connection closed because it failed its reset.
    live: usize,
}

impl ReaderPool {
    /// A pool of `connections`, set up as readers already, that sets a connection up
    /// again with `reset` when it comes back and shares `lock` with the index that
    /// opened them.
    pub(crate) fn new(
        connections: Vec<Connection>,
        reset: fn(&Connection) -> Result<(), DbError>,
        lock: Option<Arc<WriterLock>>,
    ) -> Self {
        let live = connections.len();
        let shared = Shared {
            idle: Mutex::new(Idle { connections, live }),
            returned: Condvar::new(),
            reset,
            _lock: lock,
        };
        Self {
            shared: Arc::new(shared),
        }
    }

    /// Takes an idle connection, and waits for one to come back while every one is
    /// out. Fails with [`DbError::NoReader`] once every connection of the pool was
    /// closed because it could not be set up again. A thread that holds every
    /// connection and asks for one more waits for ever, so a caller takes one at a
    /// time. So does every request once readers that were leaked, and never dropped,
    /// hold every connection that is left.
    ///
    /// ```no_run
    /// use aipdx_core::index::pool::ReaderPool;
    ///
    /// fn count(pool: &ReaderPool) -> Result<i64, Box<dyn std::error::Error>> {
    ///     let reader = pool.get()?;
    ///     let count = reader
    ///         .connection()
    ///         .query_row("SELECT count(*) FROM meta", [], |row| row.get(0))?;
    ///     Ok(count)
    /// }
    /// ```
    pub fn get(&self) -> Result<PooledReader, DbError> {
        let mut idle = self.shared.lock_idle();
        loop {
            if let Some(conn) = idle.connections.pop() {
                return Ok(PooledReader {
                    conn: Some(conn),
                    shared: Arc::clone(&self.shared),
                });
            }
            if idle.live == 0 {
                return Err(DbError::NoReader);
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
    /// Sets `conn` up again and puts it back, or closes it when that fails. Each
    /// wake-up happens under the lock, so a request it wakes looks at the pool only
    /// after the change.
    fn give_back(&self, conn: Connection) {
        let reset = (self.reset)(&conn);
        let mut idle = self.lock_idle();
        if reset.is_ok() {
            idle.connections.push(conn);
            self.returned.notify_one();
            return;
        }
        idle.live -= 1;
        // Every waiting request looks again, so that none waits once none is left.
        self.returned.notify_all();
        drop(idle);
        drop(conn);
    }

    /// The idle connections. A panic while the lock is held cannot leave them half
    /// changed, as a push, a pop or a change of the count either happens or not, so a
    /// poisoned lock is used as it is.
    fn lock_idle(&self) -> MutexGuard<'_, Idle> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
