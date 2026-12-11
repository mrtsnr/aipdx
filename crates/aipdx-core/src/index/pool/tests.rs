//! The pool of read-only connections: one holder per connection, a request that waits
//! while every connection is out, the return of a connection when its reader is
//! dropped, while a panic unwinds and after a panic poisoned the lock of the pool, and
//! the close of a connection that cannot be set up again.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Barrier, PoisonError};
use std::thread;
use std::time::Duration;

use rusqlite::Connection;
use rusqlite::config::DbConfig;
use tempfile::TempDir;

use super::{PooledReader, ReaderPool};
use crate::index::db::{DbError, IndexDb, Setting};
use crate::testutil::{ask_for_reader, take_reader};

/// How many connections the pools of these tests hold.
const CONNECTIONS: usize = 2;
/// How many readers the index opens, as its design gives it.
const INDEX_READERS: usize = 2;
/// A connection setting that tells one connection from another and changes nothing
/// else that the tests read: it only adds the steps of triggers to query plans.
const MARK: DbConfig = DbConfig::SQLITE_DBCONFIG_TRIGGER_EQP;
/// How long a request is watched for a connection that it must not get yet. A shorter
/// or longer watch cannot make a correct pool fail.
const NOT_YET: Duration = Duration::from_millis(100);
/// How long a test waits for something that must happen.
const MUST_HAPPEN: Duration = Duration::from_secs(5);
/// How many requests wait at once in the tests that have several wait.
const WAITERS: usize = 3;
/// Progress handler interval: large enough never to run during the test.
const PROBE_OPS: i32 = 1_000_000;
/// How many threads take readers in a loop from one pool.
const WORKERS: usize = 6;
/// How many readers each of those threads takes, one after another.
const TAKES_PER_WORKER: usize = 300;
/// How many times a test with several waiting requests sets its scene up again. A
/// correct pool passes every round however the threads run; a pool that loses a
/// wake-up fails a round only when the threads run in an order that shows it.
const ROUNDS: usize = 50;

/// Connections to databases in memory.
fn connections() -> Vec<Connection> {
    (0..CONNECTIONS)
        .map(|_| Connection::open_in_memory().expect("a database in memory"))
        .collect()
}

/// A pool of connections to databases in memory, which takes back every connection.
fn pool() -> ReaderPool {
    ReaderPool::new(connections(), keep, None)
}

/// A reset that leaves a connection as it is.
fn keep(_conn: &Connection) -> Result<(), DbError> {
    Ok(())
}

/// A reset that fails for a marked connection, and leaves any other one as it is.
fn refuse_marked(conn: &Connection) -> Result<(), DbError> {
    if is_marked(conn) {
        Err(DbError::Setting(Setting::QueryOnly))
    } else {
        Ok(())
    }
}

/// A pool whose connections are all marked, so that each one fails its reset when it
/// comes back. Each connection sends on `closed` when it closes.
fn failing_pool(closed: &Sender<()>) -> ReaderPool {
    let connections = connections()
        .into_iter()
        .map(|mut conn| {
            mark(&conn);
            let probe = CloseProbe(closed.clone());
            conn.progress_handler(PROBE_OPS, Some(move || probe.interrupts()))
                .expect("set a progress handler");
            conn
        })
        .collect();
    ReaderPool::new(connections, refuse_marked, None)
}

/// Sends on its channel when it is dropped: a connection drops it while it closes.
struct CloseProbe(Sender<()>);

impl CloseProbe {
    /// The reply of a progress handler that lets every statement go on.
    fn interrupts(&self) -> bool {
        false
    }
}

impl Drop for CloseProbe {
    fn drop(&mut self) {
        self.0.send(()).ok();
    }
}

fn mark(conn: &Connection) {
    conn.set_db_config(MARK, true).expect("mark a connection");
}

fn is_marked(conn: &Connection) -> bool {
    conn.db_config(MARK).expect("read the mark")
}

/// How many connections are in the pool now.
fn idle(pool: &ReaderPool) -> usize {
    pool.shared
        .idle
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .connections
        .len()
}

/// How many connections the pool has, in it or out of it.
fn live(pool: &ReaderPool) -> usize {
    pool.shared
        .idle
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .live
}

/// Panics in another thread while it holds the lock of the pool.
fn poison(pool: &ReaderPool) {
    let outcome = thread::scope(|scope| {
        scope
            .spawn(|| {
                let _idle = pool.shared.idle.lock();
                panic!("a panic while the lock of the pool is held");
            })
            .join()
    });
    assert!(outcome.is_err());
    assert!(pool.shared.idle.is_poisoned());
}

/// Takes every connection of `pool`, asks for one more in another thread and checks
/// that the request is served only by the connection given back, after it is. A
/// request that is never served fails the test and is left behind.
fn assert_a_request_waits_for_a_return(pool: &ReaderPool) {
    let first = take_reader(pool);
    let second = take_reader(pool);
    mark(first.connection());
    let given_back = Arc::new(AtomicBool::new(false));
    let (sender, served) = mpsc::channel();
    let (waiting, seen) = (pool.clone(), Arc::clone(&given_back));
    thread::spawn(move || {
        let third = waiting.get().expect("a reader");
        let report = (seen.load(Ordering::SeqCst), is_marked(third.connection()));
        drop(third);
        sender.send(report).ok();
    });

    let early = served.recv_timeout(NOT_YET);
    given_back.store(true, Ordering::SeqCst);
    drop(first);
    let late = served.recv_timeout(MUST_HAPPEN);

    assert_eq!(early, Err(RecvTimeoutError::Timeout));
    assert_eq!(late, Ok((true, true)));
    drop(second);
    assert_eq!(idle(pool), CONNECTIONS);
}

#[test]
fn hands_out_each_connection_to_one_holder() {
    let pool = pool();

    let first = take_reader(&pool);
    mark(first.connection());
    let second = take_reader(&pool);

    assert!(!is_marked(second.connection()));
    assert_eq!(idle(&pool), 0);
    drop(first);
    drop(second);
    assert_eq!(idle(&pool), CONNECTIONS);
}

#[test]
fn a_request_waits_until_a_connection_comes_back() {
    assert_a_request_waits_for_a_return(&pool());
}

#[test]
fn a_reader_gives_its_connection_back_while_a_panic_unwinds() {
    let pool = pool();

    let outcome = thread::scope(|scope| {
        scope
            .spawn(|| {
                let _reader = pool.get().expect("a reader");
                panic!("a panic while a reader is held");
            })
            .join()
    });

    assert!(outcome.is_err());
    assert_eq!(idle(&pool), CONNECTIONS);
    assert!(!pool.shared.idle.is_poisoned());
}

#[test]
fn a_poisoned_lock_still_hands_out_and_takes_back() {
    let pool = pool();
    poison(&pool);

    let reader = take_reader(&pool);
    assert_eq!(idle(&pool), CONNECTIONS - 1);
    drop(reader);

    assert_eq!(idle(&pool), CONNECTIONS);
}

#[test]
fn a_request_waits_for_a_return_after_the_lock_was_poisoned() {
    let pool = pool();
    poison(&pool);

    assert_a_request_waits_for_a_return(&pool);
}

#[test]
fn a_connection_that_cannot_be_set_up_again_is_closed_and_not_handed_out() {
    let (closed_sender, closed) = mpsc::channel();
    let pool = failing_pool(&closed_sender);

    drop(take_reader(&pool));
    assert_eq!(closed.try_recv(), Ok(()));
    assert_eq!(
        (idle(&pool), live(&pool)),
        (CONNECTIONS - 1, CONNECTIONS - 1)
    );
    drop(take_reader(&pool));

    assert_eq!(closed.try_recv(), Ok(()));
    assert_eq!((idle(&pool), live(&pool)), (0, 0));
    assert_eq!(ask_for_reader(&pool).err(), Some(DbError::NoReader));
}

#[test]
fn every_waiting_request_fails_once_the_last_connection_is_closed() {
    let (closed_sender, _closed) = mpsc::channel();
    for round in 0..ROUNDS {
        let pool = failing_pool(&closed_sender);
        let held = [take_reader(&pool), take_reader(&pool)];
        let replies = request_in_threads(&pool, WAITERS);

        drop(held);

        for _ in 0..WAITERS {
            let reply = replies.recv_timeout(MUST_HAPPEN);
            assert_eq!(reply, Ok(Err(DbError::NoReader)), "round {round}");
        }
    }
}

/// Asks for a reader of `pool` in each of `count` new threads. Each thread gives back
/// at once the reader it gets, and then sends what its request returned.
fn request_in_threads(pool: &ReaderPool, count: usize) -> Receiver<Result<(), DbError>> {
    let (sender, replies) = mpsc::channel();
    for _ in 0..count {
        let (pool, sender) = (pool.clone(), sender.clone());
        thread::spawn(move || sender.send(pool.get().map(drop)).ok());
    }
    replies
}

/// Checks that each of `count` requests got a reader, within the time limit each.
fn assert_served(replies: &Receiver<Result<(), DbError>>, count: usize, round: usize) {
    for _ in 0..count {
        let reply = replies.recv_timeout(MUST_HAPPEN);
        assert_eq!(reply, Ok(Ok(())), "round {round}");
    }
}

/// Several requests wait while every connection is out. As the connections come back
/// each request gets one, and gives it back for the next.
#[test]
fn waiting_requests_are_served_one_after_another_as_connections_come_back() {
    for round in 0..ROUNDS {
        let pool = pool();
        let held = [take_reader(&pool), take_reader(&pool)];
        let replies = request_in_threads(&pool, WAITERS);

        drop(held);

        assert_served(&replies, WAITERS, round);
        assert_eq!(idle(&pool), CONNECTIONS, "round {round}");
    }
}

/// A connection that is closed when it comes back wakes the waiting requests while
/// no connection is idle: each one waits again, and the one connection left serves
/// them all.
#[test]
fn requests_woken_without_a_connection_wait_again() {
    for round in 0..ROUNDS {
        let pool = ReaderPool::new(connections(), refuse_marked, None);
        let closing = take_reader(&pool);
        let staying = take_reader(&pool);
        mark(closing.connection());
        let replies = request_in_threads(&pool, WAITERS);

        drop(closing);
        drop(staying);

        assert_served(&replies, WAITERS, round);
        assert_eq!((idle(&pool), live(&pool)), (1, 1), "round {round}");
    }
}

/// Threads that take readers in a loop from a pool with fewer connections are each
/// served every time, and never hold more readers at once than it has connections.
#[test]
fn many_threads_share_few_connections() {
    let pool = pool();
    let (out, most_out) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let start = Arc::new(Barrier::new(WORKERS));
    let (sender, finished) = mpsc::channel();
    for _ in 0..WORKERS {
        let (pool, sender) = (pool.clone(), sender.clone());
        let (out, most_out, start) = (Arc::clone(&out), Arc::clone(&most_out), Arc::clone(&start));
        thread::spawn(move || {
            start.wait();
            let result = (0..TAKES_PER_WORKER).try_for_each(|_| {
                let reader = pool.get()?;
                most_out.fetch_max(out.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                out.fetch_sub(1, Ordering::SeqCst);
                drop(reader);
                Ok(())
            });
            sender.send(result).ok();
        });
    }

    assert_served(&finished, WORKERS, 0);
    assert!(most_out.load(Ordering::SeqCst) <= CONNECTIONS);
    assert_eq!(idle(&pool), CONNECTIONS);
}

#[test]
fn both_handles_of_the_index_open_two_readers() {
    let root = TempDir::new().expect("temporary directory");

    let writing = IndexDb::open(root.path()).expect("open the index");
    let read_only = IndexDb::open(root.path()).expect("open it again");

    assert!(read_only.is_readonly());
    assert_eq!(idle(&writing.reader_pool()), INDEX_READERS);
    assert_eq!(idle(&read_only.reader_pool()), INDEX_READERS);
}

/// Compiles only for a type that may move to another thread.
fn assert_send<T: Send>() {}

/// Compiles only for a type that threads may share.
fn assert_sync<T: Sync>() {}

/// Compiles only for a type that can be cloned.
fn assert_clone<T: Clone>() {}

/// Implemented once for every type and once more for every type that threads may
/// share: naming [`AmbiguousIfSync::not_sync`] for such a type is ambiguous and does
/// not compile.
trait AmbiguousIfSync<Marker> {
    fn not_sync() {}
}

impl<T: ?Sized> AmbiguousIfSync<()> for T {}

impl<T: ?Sized + Sync> AmbiguousIfSync<u8> for T {}

#[test]
fn threads_share_the_pool_and_move_a_reader_without_sharing_it() {
    assert_send::<ReaderPool>();
    assert_sync::<ReaderPool>();
    assert_clone::<ReaderPool>();
    assert_send::<PooledReader>();
    // A connection of rusqlite serves one thread at a time: it is not `Sync`.
    <PooledReader as AmbiguousIfSync<_>>::not_sync();
    assert_send::<IndexDb>();
}
