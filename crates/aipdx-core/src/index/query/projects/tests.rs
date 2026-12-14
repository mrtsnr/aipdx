use serde_json::json;

use super::{LIST_PROJECTS_SQL, ProjectRow, list_projects};
use crate::dto::project::{ProjectListRequest, ProjectSummary};
use crate::dto::text::ShownText;
use crate::index::query::QueryError;
use crate::index::query::tests::{NewSession, TestIndex, query_plan};

/// Stands for text of the user's file system in a test that checks where it goes.
const CANARY: &str = "canary-3f9c";

/// What a row of the list says, without its text: project, root, sessions, latest
/// time and gone sessions.
type Shape = (i64, Option<i64>, u32, Option<i64>, u32);

fn list(index: &TestIndex, root_id: Option<i64>) -> Vec<ProjectSummary> {
    let reader = index.reader();
    list_projects(reader.connection(), &ProjectListRequest { root_id }).expect("list projects")
}

fn shapes(index: &TestIndex, root_id: Option<i64>) -> Vec<Shape> {
    list(index, root_id)
        .into_iter()
        .map(|row| {
            (
                row.id,
                row.root.map(|root| root.id),
                row.session_count,
                row.last_ts,
                row.source_gone_count,
            )
        })
        .collect()
}

/// A main session of the project, in the file, with the latest time given.
fn session(file_id: Option<i64>, project_id: i64, last_ts: Option<i64>) -> NewSession {
    NewSession {
        file_id,
        project_id: Some(project_id),
        last_ts,
        ..NewSession::default()
    }
}

fn row(
    session_count: i64,
    source_gone_count: i64,
    root: (Option<i64>, Option<&str>),
) -> ProjectRow {
    ProjectRow {
        id: 1,
        cwd: ShownText::new("/work".to_owned()),
        display_name: ShownText::new("work".to_owned()),
        root_id: root.0,
        root_path: root.1.map(|path| ShownText::new(path.to_owned())),
        session_count,
        last_ts: None,
        source_gone_count,
    }
}

#[test]
fn empty_index_lists_nothing() {
    let index = TestIndex::new();
    assert!(list(&index, None).is_empty());
    assert!(list(&index, Some(1)).is_empty());
}

#[test]
fn one_row_per_project_and_root() {
    let mut index = TestIndex::new();
    let one = index.add_root("/roots/one");
    let two = index.add_root(&format!("/roots/{CANARY}"));
    let project = index.add_project(&format!("/work/{CANARY}"), CANARY);
    for (root, last_ts) in [(one, 10), (two, 20), (one, 5)] {
        let file = index.add_file(root);
        index.add_session(&session(Some(file), project, Some(last_ts)));
    }
    assert_eq!(
        shapes(&index, None),
        [
            (project, Some(two), 1, Some(20), 0),
            (project, Some(one), 2, Some(10), 0)
        ]
    );
    let rows = list(&index, None);
    assert_eq!(
        serde_json::to_value(&rows[0]).expect("serializes"),
        json!({
            "id": project,
            "cwd": format!("/work/{CANARY}"),
            "display_name": CANARY,
            "root": {"id": two, "display_path": format!("/roots/{CANARY}")},
            "session_count": 1,
            "last_ts": 20,
            "source_gone_count": 0,
        })
    );
    for output in [format!("{rows:?}"), format!("{rows:#?}")] {
        assert!(!output.contains(CANARY), "the debug output shows the text");
    }
}

#[test]
fn root_filter_keeps_that_root() {
    let mut index = TestIndex::new();
    let one = index.add_root("/roots/one");
    let two = index.add_root("/roots/two");
    let alpha = index.add_project("/work/alpha", "alpha");
    let beta = index.add_project("/work/beta", "beta");
    for (root, project, last_ts) in [(one, alpha, 10), (two, alpha, 20), (two, beta, 30)] {
        let file = index.add_file(root);
        index.add_session(&session(Some(file), project, Some(last_ts)));
    }
    assert_eq!(
        shapes(&index, Some(one)),
        [(alpha, Some(one), 1, Some(10), 0)]
    );
    assert_eq!(
        shapes(&index, Some(two)),
        [
            (beta, Some(two), 1, Some(30), 0),
            (alpha, Some(two), 1, Some(20), 0)
        ]
    );
    assert!(shapes(&index, Some(two + 1)).is_empty());
}

#[test]
fn projectless_and_subagent_sessions_are_left_out() {
    let mut index = TestIndex::new();
    let root = index.add_root("/roots/one");
    let project = index.add_project("/work/alpha", "alpha");
    let file = index.add_file(root);
    index.add_session(&NewSession {
        file_id: Some(file),
        last_ts: Some(100),
        ..NewSession::default()
    });
    index.add_session(&NewSession {
        agent_id: "a1",
        ..session(Some(file), project, Some(50))
    });
    index.add_session(&session(Some(file), project, Some(1)));
    assert_eq!(shapes(&index, None), [(project, Some(root), 1, Some(1), 0)]);
    assert_eq!(
        shapes(&index, Some(root)),
        [(project, Some(root), 1, Some(1), 0)]
    );
}

#[test]
fn counts_latest_time_and_gone_flags() {
    let mut index = TestIndex::new();
    let root = index.add_root("/roots/one");
    let alpha = index.add_project("/work/alpha", "alpha");
    let beta = index.add_project("/work/beta", "beta");
    let file = index.add_file(root);
    for (last_ts, source_gone) in [(Some(3), true), (None, false), (Some(7), true)] {
        index.add_session(&NewSession {
            source_gone,
            ..session(Some(file), alpha, last_ts)
        });
    }
    // A project whose every transcript is gone stays in the list.
    index.add_session(&NewSession {
        source_gone: true,
        ..session(Some(file), beta, Some(1))
    });
    assert_eq!(
        shapes(&index, None),
        [
            (alpha, Some(root), 3, Some(7), 2),
            (beta, Some(root), 1, Some(1), 1)
        ]
    );
}

#[test]
fn order_is_latest_first_with_ties_by_id() {
    let mut index = TestIndex::new();
    let one = index.add_root("/roots/one");
    let two = index.add_root("/roots/two");
    let alpha = index.add_project("/work/alpha", "alpha");
    let beta = index.add_project("/work/beta", "beta");
    for (root, project) in [
        (Some(one), alpha),
        (Some(one), beta),
        (Some(two), beta),
        (None, beta),
    ] {
        let file = root.map(|root| index.add_file(root));
        index.add_session(&session(file, project, Some(10)));
    }
    assert_eq!(
        shapes(&index, None),
        [
            (beta, Some(two), 1, Some(10), 0),
            (beta, Some(one), 1, Some(10), 0),
            (beta, None, 1, Some(10), 0),
            (alpha, Some(one), 1, Some(10), 0)
        ]
    );
}

#[test]
fn null_times_sort_last() {
    let mut index = TestIndex::new();
    let root = index.add_root("/roots/one");
    let file = index.add_file(root);
    let untimed = index.add_project("/work/untimed", "untimed");
    let oldest = index.add_project("/work/oldest", "oldest");
    let zero = index.add_project("/work/zero", "zero");
    index.add_session(&session(Some(file), untimed, None));
    index.add_session(&session(Some(file), oldest, Some(i64::MIN)));
    index.add_session(&session(Some(file), zero, Some(0)));
    assert_eq!(
        shapes(&index, None),
        [
            (zero, Some(root), 1, Some(0), 0),
            (oldest, Some(root), 1, Some(i64::MIN), 0),
            (untimed, Some(root), 1, None, 0)
        ]
    );
}

#[test]
fn sessions_without_a_file_row_have_no_root() {
    let mut index = TestIndex::new();
    let root = index.add_root("/roots/one");
    let project = index.add_project("/work/alpha", "alpha");
    index.add_session(&session(None, project, Some(4)));
    assert_eq!(shapes(&index, None), [(project, None, 1, Some(4), 0)]);
    assert!(list(&index, None)[0].root.is_none());
    assert!(shapes(&index, Some(root)).is_empty());
}

#[test]
fn counts_that_do_not_fit_and_half_known_roots_are_unexpected() {
    let path = Some("/roots/one");
    assert!(row(1, 0, (Some(1), path)).into_summary().is_ok());
    assert!(row(1, 0, (None, None)).into_summary().is_ok());
    let refused = [
        row(-1, 0, (None, None)),
        row(i64::from(u32::MAX) + 1, 0, (None, None)),
        row(1, -1, (None, None)),
        row(1, 0, (Some(1), None)),
        row(1, 0, (None, path)),
    ];
    for refused in refused {
        assert_eq!(refused.into_summary(), Err(QueryError::Unexpected));
    }
}

#[test]
fn the_project_list_walks_the_index_of_projects() {
    // Every main session with a project is read once along the index of projects;
    // the groups and their order then need sorts of their own, as the root is a column
    // of the files.
    let expected = [
        "SCAN s USING INDEX sessions_project",
        "SEARCH p USING INTEGER PRIMARY KEY (rowid=?)",
        "SEARCH f USING INTEGER PRIMARY KEY (rowid=?) LEFT-JOIN",
        "SEARCH src USING INTEGER PRIMARY KEY (rowid=?) LEFT-JOIN",
        "USE TEMP B-TREE FOR GROUP BY",
        "USE TEMP B-TREE FOR ORDER BY",
    ];
    for root in [None, Some(1_i64)] {
        assert_eq!(
            query_plan(LIST_PROJECTS_SQL, &[(":root", &root)]),
            expected,
            "root {root:?}"
        );
    }
}
