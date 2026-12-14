use serde_json::json;

use super::{DB_BYTES_SQL, ROOTS_SQL, stored_status};
use crate::index::query::StoredStatus;
use crate::index::query::tests::{TestIndex, query_plan};

/// Stands for a path of the user's file system in a test that checks where it goes.
const CANARY: &str = "canary-c08e";
const DISABLE_ROOT_SQL: &str = "UPDATE sources SET enabled = ?2 WHERE id = ?1";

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
fn db_bytes_follows_the_size_of_the_database() {
    let mut index = TestIndex::new();
    let before = read(&index).db_bytes;
    for n in 0..200 {
        index.add_root(&format!("/roots/{n:0>200}"));
    }
    let after = read(&index).db_bytes;
    assert!(after > before, "{after} after {before}");
    assert_eq!(after, writer_bytes(&mut index));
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
