//! Tests of the sources of the index: a migrated database in memory that enforces
//! foreign keys and holds one source already, and, on Unix, roots accepted from a
//! synthetic home directory.

use std::sync::atomic::Ordering;

use rusqlite::{Connection, params};

use super::{
    ORIGIN_DEFAULT, ORIGIN_ENV, ORIGIN_XDG_LEGACY, origin_name, register_sources, source_id,
    stamp_scan,
};
use crate::index::scan::RootOrigin;
use crate::index::write::tests::{indexed_db, refuse_commits_from, table};

/// When the sources are first added, and a later time.
const ADDED_AT: i64 = 1_767_369_600_000;
const LATER: i64 = 1_767_369_700_000;
/// Root paths of sources that the tests add.
const ROOT_A: &str = "/home/user/.claude";
const ROOT_B: &str = "/home/user/.config/claude";
const ROOT_C: &str = "/srv/claude";
/// Every column of the sources, in the order they were added.
const SOURCE_ROWS_SQL: &str =
    "SELECT id, root_path, origin, enabled, added_at, last_scan_at FROM sources ORDER BY id";
/// The source that [`indexed_db`] adds.
const FIRST_SOURCE: &str = "1 '/root' 'default' 1 0 NULL";

/// The columns of the source `id` but its id.
fn source_row(conn: &Connection, id: i64) -> (String, String, i64, Option<i64>) {
    conn.query_row(
        "SELECT root_path, origin, added_at, last_scan_at FROM sources WHERE id = ?1",
        params![id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )
    .expect("source row")
}

#[test]
fn sources_are_added_once_and_keep_their_first_origin_and_time() {
    let conn = indexed_db(&[]);
    let first = source_id(&conn, ROOT_A, ORIGIN_ENV, ADDED_AT).expect("added");
    let again = source_id(&conn, ROOT_A, ORIGIN_DEFAULT, LATER).expect("found");
    assert_eq!(again, first);
    let other = source_id(&conn, ROOT_B, ORIGIN_XDG_LEGACY, LATER).expect("added");
    assert_ne!(other, first);
    assert_eq!(
        table(&conn, SOURCE_ROWS_SQL),
        [
            FIRST_SOURCE.to_owned(),
            format!("{first} '{ROOT_A}' 'env' 1 {ADDED_AT} NULL"),
            format!("{other} '{ROOT_B}' 'xdg_legacy' 1 {LATER} NULL"),
        ]
    );
}

#[test]
fn each_root_origin_has_the_name_the_schema_takes() {
    let conn = indexed_db(&[]);
    let origins = [
        (RootOrigin::Default, "default"),
        (RootOrigin::Env, "env"),
        (RootOrigin::XdgLegacy, "xdg_legacy"),
    ];
    for (origin, expected) in origins {
        let name = origin_name(origin);
        assert_eq!(name, expected);
        let root_path = format!("/roots/{name}");
        let id = source_id(&conn, &root_path, name, ADDED_AT).expect("a name the schema takes");
        assert_eq!(source_row(&conn, id).1, expected);
    }
}

#[test]
fn last_scan_is_stamped_on_the_given_sources_only() {
    let mut conn = indexed_db(&[]);
    let stamped = source_id(&conn, ROOT_A, ORIGIN_DEFAULT, ADDED_AT).expect("added");
    let other = source_id(&conn, ROOT_B, ORIGIN_DEFAULT, ADDED_AT).expect("added");
    stamp_scan(&mut conn, [stamped], ADDED_AT).expect("stamped");
    stamp_scan(&mut conn, [stamped], LATER).expect("stamped again");
    assert_eq!(source_row(&conn, stamped).3, Some(LATER));
    assert_eq!(source_row(&conn, stamped).2, ADDED_AT);
    assert_eq!(source_row(&conn, other).3, None);
    assert_eq!(table(&conn, SOURCE_ROWS_SQL)[0], FIRST_SOURCE);
}

#[test]
fn one_stamp_covers_every_given_source_and_keeps_the_others() {
    let mut conn = indexed_db(&[]);
    let first = source_id(&conn, ROOT_A, ORIGIN_DEFAULT, ADDED_AT).expect("added");
    let second = source_id(&conn, ROOT_B, ORIGIN_DEFAULT, ADDED_AT).expect("added");
    let earlier = source_id(&conn, ROOT_C, ORIGIN_DEFAULT, ADDED_AT).expect("added");
    stamp_scan(&mut conn, [earlier], ADDED_AT).expect("stamped");
    stamp_scan(&mut conn, [first, second], LATER).expect("stamped");
    assert_eq!(source_row(&conn, first).3, Some(LATER));
    assert_eq!(source_row(&conn, second).3, Some(LATER));
    assert_eq!(source_row(&conn, earlier).3, Some(ADDED_AT));
    assert_eq!(table(&conn, SOURCE_ROWS_SQL)[0], FIRST_SOURCE);
}

#[test]
fn a_disabled_source_is_found_and_stays_disabled() {
    let conn = indexed_db(&[]);
    let id = source_id(&conn, ROOT_A, ORIGIN_DEFAULT, ADDED_AT).expect("added");
    conn.execute("UPDATE sources SET enabled = 0 WHERE id = ?1", params![id])
        .expect("disabled");
    let before = table(&conn, SOURCE_ROWS_SQL);
    let again = source_id(&conn, ROOT_A, ORIGIN_DEFAULT, LATER).expect("found");
    assert_eq!(again, id);
    assert_eq!(table(&conn, SOURCE_ROWS_SQL), before);
    assert!(before.contains(&format!("{id} '{ROOT_A}' 'default' 0 {ADDED_AT} NULL")));
}

#[test]
fn no_roots_and_no_sources_change_no_row() {
    let mut conn = indexed_db(&[]);
    let before = table(&conn, SOURCE_ROWS_SQL);
    let commits = refuse_commits_from(&mut conn, usize::MAX);
    let registered = register_sources(&mut conn, Vec::new(), ADDED_AT).expect("registered");
    assert!(registered.roots.is_empty());
    assert_eq!(registered.left_out, 0);
    stamp_scan(&mut conn, [], LATER).expect("stamped");
    assert_eq!(table(&conn, SOURCE_ROWS_SQL), before);
    // Each call commits its transaction, empty as it is.
    assert_eq!(commits.load(Ordering::SeqCst), 2);
}

#[test]
fn a_source_found_again_keeps_the_end_of_its_last_scan() {
    // Neither when the source is added nor when it is found again.
    const SCANNED_AT: i64 = (ADDED_AT + LATER) / 2;
    let mut conn = indexed_db(&[]);
    let id = source_id(&conn, ROOT_A, ORIGIN_DEFAULT, ADDED_AT).expect("added");
    stamp_scan(&mut conn, [id], SCANNED_AT).expect("stamped");
    assert_eq!(source_id(&conn, ROOT_A, ORIGIN_DEFAULT, LATER), Ok(id));
    assert_eq!(source_row(&conn, id).3, Some(SCANNED_AT));
}

#[cfg(unix)]
mod roots {
    use std::path::Path;
    use std::sync::atomic::Ordering;

    use rusqlite::Connection;

    use super::{ADDED_AT, FIRST_SOURCE, LATER, SOURCE_ROWS_SQL, source_row};
    use crate::index::scan::RootOrigin;
    use crate::index::scan::tests::PassHome;
    use crate::index::write::WriteError;
    use crate::index::write::sources::{Registered, register_sources};
    use crate::index::write::tests::{indexed_db, refuse_commits_from, table};

    /// The sources of `registered`: id, stored root path, origin and time added.
    fn kept(conn: &Connection, registered: &Registered) -> Vec<(i64, String, String, i64)> {
        registered
            .roots
            .iter()
            .map(|root| {
                let (root_path, origin, added_at, _) = source_row(conn, root.source_id);
                (root.source_id, root_path, origin, added_at)
            })
            .collect()
    }

    fn text(path: &Path) -> String {
        path.to_str().expect("a text path").to_owned()
    }

    #[test]
    fn accepted_roots_become_sources_under_their_real_path() {
        let home = PassHome::new();
        let mut conn = indexed_db(&[]);
        let registered =
            register_sources(&mut conn, home.accepted(None), ADDED_AT).expect("registered");
        assert_eq!(registered.left_out, 0);
        for root in &registered.roots {
            let (root_path, ..) = source_row(&conn, root.source_id);
            assert_eq!(root_path, text(root.root.real_path()));
        }
        let first = kept(&conn, &registered);
        let expected = [
            (text(&home.default_root()), "default"),
            (text(&home.legacy_root()), "xdg_legacy"),
        ];
        let stored: Vec<(String, &str)> = first
            .iter()
            .map(|(_, root_path, origin, _)| (root_path.clone(), origin.as_str()))
            .collect();
        assert_eq!(stored, expected);
        let again = register_sources(&mut conn, home.accepted(None), LATER).expect("registered");
        assert_eq!(again.left_out, 0);
        assert_eq!(kept(&conn, &again), first);
        assert!(first.iter().all(|(.., added_at)| *added_at == ADDED_AT));
    }

    #[test]
    fn a_root_given_twice_is_left_out() {
        let home = PassHome::new();
        let mut conn = indexed_db(&[]);
        let mut roots = home.accepted(None);
        roots.extend(home.accepted(None));
        assert_eq!(roots.len(), 4);
        let registered = register_sources(&mut conn, roots, ADDED_AT).expect("registered");
        assert_eq!(registered.left_out, 2);
        let origins: Vec<RootOrigin> = registered
            .roots
            .iter()
            .map(|root| root.root.origin())
            .collect();
        assert_eq!(origins, [RootOrigin::Default, RootOrigin::XdgLegacy]);
        assert_ne!(registered.roots[0].source_id, registered.roots[1].source_id);
        let rows = table(&conn, SOURCE_ROWS_SQL);
        assert_eq!(rows.len(), 1 + registered.roots.len());
    }

    #[test]
    fn env_root_keeps_its_origin_when_found_again_as_the_legacy_root() {
        let home = PassHome::new();
        let legacy = home.legacy_root();
        let mut conn = indexed_db(&[]);
        let with_env = register_sources(&mut conn, home.accepted(Some(&legacy)), ADDED_AT)
            .expect("registered");
        let first = kept(&conn, &with_env);
        let origins: Vec<&str> = first
            .iter()
            .map(|(.., origin, _)| origin.as_str())
            .collect();
        assert_eq!(origins, ["default", "env"]);
        let without = register_sources(&mut conn, home.accepted(None), LATER).expect("registered");
        let roots: Vec<_> = without
            .roots
            .iter()
            .map(|root| root.root.origin())
            .collect();
        assert_eq!(roots, [RootOrigin::Default, RootOrigin::XdgLegacy]);
        assert_eq!(kept(&conn, &without), first);
        assert_eq!(first[1].1, text(&legacy));
    }

    #[test]
    fn a_failed_registration_adds_no_source() {
        let home = PassHome::new();
        let mut conn = indexed_db(&[]);
        refuse_commits_from(&mut conn, 1);
        let refused = register_sources(&mut conn, home.accepted(None), ADDED_AT);
        assert!(matches!(refused, Err(WriteError::Database(_))));
        assert_eq!(table(&conn, SOURCE_ROWS_SQL), [FIRST_SOURCE]);
        let commits = refuse_commits_from(&mut conn, usize::MAX);
        let registered =
            register_sources(&mut conn, home.accepted(None), ADDED_AT).expect("registered");
        assert_eq!(registered.roots.len(), 2);
        assert_eq!(commits.load(Ordering::SeqCst), 1);
    }
}
