use rusqlite::OpenFlags;
use rusqlite::hooks::AuthAction;
use serde_json::json;

use super::{DB_BYTES_SQL, ROOTS_SQL, stored_status};
use crate::index::query::StoredStatus;
use crate::index::query::tests::{TestIndex, query_plan, write_while_preparing};

/// Stands for a path of the user's file system in a test that checks where it goes.
const CANARY: &str = "canary-c08e";
const DISABLE_ROOT_SQL: &str = "UPDATE sources SET enabled = ?2 WHERE id = ?1";
/// Roots that [`add_long_roots`] adds, and the length of their paths.
const LONG_ROOTS: usize = 200;
const LONG_PATH_LEN: usize = 200;
/// Turns off the checkpoint that a commit runs once the write-ahead log is long.
const WAL_AUTOCHECKPOINT_PRAGMA: &str = "wal_autocheckpoint";
const NO_AUTOCHECKPOINT: i64 = 0;
/// Copies every page of the write-ahead log to the database file and empties the log.
const CHECKPOINT_SQL: &str = "PRAGMA wal_checkpoint(TRUNCATE)";
const DELETE_ROOTS_SQL: &str = "DELETE FROM sources";
const FREELIST_COUNT_PRAGMA: &str = "freelist_count";
/// Adds a root with a path long enough to take pages of its own.
const ADD_LONG_ROOT_SQL: &str = "INSERT INTO sources (root_path, origin, added_at) \
     VALUES ('/roots/' || hex(zeroblob(10000)), 'user', 0)";

fn read(index: &TestIndex) -> StoredStatus {
    let reader = index.reader();
    let stored = stored_status(reader.connection()).expect("the stored status");
    assert!(
        reader.connection().is_autocommit(),
        "a transaction was left open"
    );
    stored
}

/// Size of the database as the writer sees it.
fn writer_bytes(index: &mut TestIndex) -> u64 {
    let conn = index.writer();
    let pages: i64 = conn
        .pragma_query_value(None, "page_count", |row| row.get(0))
        .expect("the page count");
    let page_size: i64 = conn
        .pragma_query_value(None, "page_size", |row| row.get(0))
        .expect("the page size");
    u64::try_from(pages * page_size).expect("a size")
}

/// Adds roots with long paths, which take pages of their own.
fn add_long_roots(index: &mut TestIndex) {
    for n in 0..LONG_ROOTS {
        index.add_root(&format!("/roots/{n:0>LONG_PATH_LEN$}"));
    }
}

/// Copies the write-ahead log to the database file; the callers check that the file
/// then holds the whole database.
fn checkpoint(index: &mut TestIndex) {
    index
        .writer()
        .execute_batch(CHECKPOINT_SQL)
        .expect("a checkpoint");
}

/// Size of the database file on disk.
fn file_bytes(index: &TestIndex) -> u64 {
    index
        .database_path()
        .metadata()
        .expect("the database file")
        .len()
}

#[test]
fn an_empty_index_has_no_roots_and_a_size() {
    let mut index = TestIndex::new();
    let stored = read(&index);
    assert!(stored.roots.is_empty());
    assert!(stored.db_bytes > 0);
    assert_eq!(stored.db_bytes, writer_bytes(&mut index));
}

#[test]
fn roots_in_id_order_enabled_only() {
    let mut index = TestIndex::new();
    let last_path = index.add_root("/roots/z");
    let disabled = index.add_root("/roots/b");
    let other = index.add_root("/roots/odd");
    let first_path = index.add_root(&format!("/roots/{CANARY}"));
    index
        .writer()
        .execute(DISABLE_ROOT_SQL, [disabled, 0])
        .expect("disable a root");
    index
        .writer()
        .execute(DISABLE_ROOT_SQL, [other, 2])
        .expect("mark a root with another value");
    let stored = read(&index);
    assert_eq!(
        serde_json::to_value(&stored.roots).expect("serializes"),
        json!([
            {"id": last_path, "display_path": "/roots/z"},
            {"id": first_path, "display_path": format!("/roots/{CANARY}")},
        ])
    );
    for output in [format!("{stored:?}"), format!("{stored:#?}")] {
        assert!(!output.contains(CANARY), "the debug output shows the path");
    }
}

#[test]
fn roots_keep_the_order_they_were_added_in() {
    // Neither the order of the paths nor its reverse is the order of the ids.
    let mut index = TestIndex::new();
    let ids = ["/roots/m", "/roots/z", "/roots/a"].map(|path| index.add_root(path));
    let stored = read(&index);
    assert_eq!(
        serde_json::to_value(&stored.roots).expect("serializes"),
        json!([
            {"id": ids[0], "display_path": "/roots/m"},
            {"id": ids[1], "display_path": "/roots/z"},
            {"id": ids[2], "display_path": "/roots/a"},
        ])
    );
}

#[test]
fn db_bytes_follows_the_size_of_the_database() {
    let mut index = TestIndex::new();
    let before = read(&index).db_bytes;
    add_long_roots(&mut index);
    let after = read(&index).db_bytes;
    assert!(after > before, "{after} after {before}");
    assert_eq!(after, writer_bytes(&mut index));
}

#[test]
fn db_bytes_counts_free_pages() {
    // Deleted rows leave free pages, which stay in the database until a vacuum.
    let mut index = TestIndex::new();
    add_long_roots(&mut index);
    index
        .writer()
        .execute(DELETE_ROOTS_SQL, [])
        .expect("delete the roots");
    let free: i64 = index
        .writer()
        .pragma_query_value(None, FREELIST_COUNT_PRAGMA, |row| row.get(0))
        .expect("the free pages");
    assert!(free > 0, "no free pages");
    assert_eq!(read(&index).db_bytes, writer_bytes(&mut index));
}

#[test]
fn db_bytes_counts_the_pages_that_wait_in_the_write_ahead_log() {
    // Without a checkpoint, the pages of the commits stay in the write-ahead log: the
    // size counts them, so it is larger than the database file until a checkpoint
    // copies them there.
    let mut index = TestIndex::new();
    index
        .writer()
        .pragma_update(None, WAL_AUTOCHECKPOINT_PRAGMA, NO_AUTOCHECKPOINT)
        .expect("turn the checkpoint off");
    // A writer that has not written yet finds its checkpoint locked.
    index.add_root("/roots/first");
    checkpoint(&mut index);
    assert_eq!(read(&index).db_bytes, file_bytes(&index));
    add_long_roots(&mut index);
    let committed = read(&index).db_bytes;
    assert_eq!(committed, writer_bytes(&mut index));
    let file = file_bytes(&index);
    assert!(committed > file, "{committed} with a file of {file}");
    checkpoint(&mut index);
    assert_eq!(file_bytes(&index), committed);
    assert_eq!(read(&index).db_bytes, committed);
}

#[test]
fn the_roots_and_the_size_come_from_one_state_of_the_index() {
    // The root is added after the roots are read and before the size is: a status read
    // from one state of the index has the size from before.
    let mut index = TestIndex::new();
    index.add_root("/roots/one");
    let before = read(&index);
    let mut conn = index.own_connection(OpenFlags::SQLITE_OPEN_READ_ONLY);
    let writer = index.own_connection(OpenFlags::SQLITE_OPEN_READ_WRITE);
    write_while_preparing(
        &mut conn,
        writer,
        |action| matches!(action, AuthAction::Select),
        2,
        ADD_LONG_ROOT_SQL,
    );
    let stored = stored_status(&conn).expect("the stored status");
    assert!(conn.is_autocommit(), "a transaction was left open");
    assert_eq!(stored, before);
    let after = read(&index);
    assert_eq!(after.roots.len(), 2, "the root was not added");
    assert!(
        after.db_bytes > before.db_bytes,
        "the database did not grow"
    );
}

#[test]
fn the_status_queries_read_small_tables() {
    // The table of roots holds a row for each root the user has, in the order of its
    // ids, so it is read whole without a sort.
    assert_eq!(query_plan(ROOTS_SQL, &[]), ["SCAN sources"]);
    assert_eq!(
        query_plan(DB_BYTES_SQL, &[]),
        [
            "SCAN pragma_page_count VIRTUAL TABLE INDEX 0:",
            "SCAN pragma_page_size VIRTUAL TABLE INDEX 0:"
        ]
    );
}
