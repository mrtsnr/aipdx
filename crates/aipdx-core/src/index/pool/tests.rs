//! The pool of read-only connections: one holder per connection, a request that waits
//! while every connection is out, and the return of a connection when its reader is
//! dropped, while a panic unwinds and after a panic poisoned the lock of the pool.

use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use rusqlite::Connection;
use rusqlite::config::DbConfig;
use tempfile::TempDir;

use super::{PooledReader, ReaderPool};
use crate::index::db::IndexDb;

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

/// A pool of connections to databases in memory.
fn pool() -> ReaderPool {
    let connections = (0..CONNECTIONS)
        .map(|_| Connection::open_in_memory().expect("a database in memory"))
        .collect();
    ReaderPool::new(connections, None)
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
        .len()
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
/// that the request is served only by the connection given back, after it is.
fn assert_a_request_waits_for_a_return(pool: &ReaderPool) {
    let first = pool.get();
    let second = pool.get();
    mark(first.connection());
    let given_back = AtomicBool::new(false);
    let (sender, served) = mpsc::channel();
    thread::scope(|scope| {
        let given_back = &given_back;
        scope.spawn(move || {
            let third = pool.get();
            let report = (
                given_back.load(Ordering::SeqCst),
                is_marked(third.connection()),
            );
            sender.send(report).ok();
        });
        let early = served.recv_timeout(NOT_YET);
        given_back.store(true, Ordering::SeqCst);
        drop(first);
        let late = served.recv_timeout(MUST_HAPPEN);
        // Wakes a request that missed the return, so that a failure ends the test
        // instead of leaving it waiting.
        pool.shared.returned.notify_all();
        assert_eq!(early, Err(RecvTimeoutError::Timeout));
        assert_eq!(late, Ok((true, true)));
    });
    drop(second);
    assert_eq!(idle(pool), CONNECTIONS);
}

#[test]
fn hands_out_each_connection_to_one_holder() {
    let pool = pool();

    let first = pool.get();
    mark(first.connection());
    let second = pool.get();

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
                let _reader = pool.get();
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

    let reader = pool.get();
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
