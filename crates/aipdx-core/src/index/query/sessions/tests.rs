use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use rusqlite::hooks::AuthAction;
use rusqlite::types::ToSql;
use rusqlite::{Connection, OpenFlags, params};
use serde_json::json;

use super::{
    TIMED_FIRST_SQL, TIMED_PROJECT_FIRST_SQL, TIMED_PROJECT_SQL, TIMED_SQL, UNTIMED_FIRST_SQL,
    UNTIMED_PROJECT_FIRST_SQL, UNTIMED_PROJECT_SQL, UNTIMED_SQL, list_sessions,
};
use crate::dto::page::{Cursor, Page};
use crate::dto::session::{SessionListRequest, SessionSummary};
use crate::dto::text::ShownText;
use crate::index::migrate::migrate;
use crate::index::query::tests::{NewSession, TestIndex, query_plan, write_while_preparing};
use crate::index::query::{Argument, QueryError, SESSION_PAGE_MAX};
use crate::testutil::random::SplitMix64;

/// Stands for transcript text in a test that checks where it goes.
const CANARY: &str = "canary-71d2";

/// Seeds of the test that pages through random lists.
const SEEDS: u64 = 200;
/// Most sessions of a random list.
const MOST_SESSIONS: usize = 300;
/// Lists read from each random index, each with a filter and a limit of its own.
const LISTS_PER_SEED: usize = 3;
/// Latest times of random sessions: few, so that many sessions share one, and the
/// extremes among them.
const TIMES: [i64; 6] = [i64::MIN, -3, 0, 5, 1_700_000_000_000, i64::MAX];
/// Limits that random lists often take: the smallest, small ones and the largest.
const LIMITS: [u32; 5] = [1, 2, 3, 7, SESSION_PAGE_MAX];
/// Most roots and projects of a random index.
const MOST_ROOTS: usize = 3;
const MOST_PROJECTS: usize = 4;
/// Chances, in percent, of a random session: without file, without project, a
/// subagent, without a time, gone, titled.
const NO_FILE_PERCENT: u64 = 15;
const NO_PROJECT_PERCENT: u64 = 20;
const SUBAGENT_PERCENT: u64 = 10;
const UNTIMED_PERCENT: u64 = 20;
const GONE_PERCENT: u64 = 10;
const TITLED_PERCENT: u64 = 50;
/// Chances, in percent, that a random list has no filter of a kind, and that its
/// filter names nothing in the index.
const NO_FILTER_PERCENT: u64 = 45;
const UNKNOWN_FILTER_PERCENT: u64 = 15;
/// Chance, in percent, that a random list takes one of [`LIMITS`].
const LISTED_LIMIT_PERCENT: u64 = 50;
/// Subagent of the subagent sessions.
const SUBAGENT: &str = "agent-1";
/// Row ids at the ends of their range, outside the ids that new rows take, which
/// random sessions may be moved to.
const EXTREME_ROW_IDS: [i64; 6] = [i64::MIN, i64::MIN + 1, -1, 0, i64::MAX - 1, i64::MAX];
/// Chance, in percent, that a random index moves a session to a row id of
/// [`EXTREME_ROW_IDS`], for each of them.
const EXTREME_ROW_ID_PERCENT: u64 = 30;
const MOVE_SESSION_SQL: &str = "UPDATE sessions SET id = ?2 WHERE id = ?1";
/// Adds a main session without a time.
const ADD_UNTIMED_SESSION_SQL: &str =
    "INSERT INTO sessions (session_uuid) VALUES ('00000000-0000-4000-8000-ffffffffffff')";

/// More pages than any list of these tests has.
const MOST_PAGES: usize = 10_000;
/// Seeds of the test that writes between pages, and the size of its lists.
const WRITE_SEEDS: u64 = 60;
const MOST_WRITE_SESSIONS: usize = 60;
const MOST_WRITE_LIMIT: usize = 6;
/// Most writes between two pages.
const MOST_WRITES: usize = 3;
/// Kinds of write: a later time, a new session, a deletion, the deletion of the last
/// session shown.
const WRITE_KINDS: usize = 4;
const LATER_TIME_SQL: &str =
    "UPDATE sessions SET last_ts = max(coalesce(last_ts, ?2), ?2) WHERE id = ?1";
const DELETE_SQL: &str = "DELETE FROM sessions WHERE id = ?1";
/// Drops the indexes that walk the session list in its order.
const DROP_LIST_INDEXES_SQL: &str =
    "DROP INDEX sessions_recent; DROP INDEX sessions_project_recent;";
const ADD_BARE_SESSION_SQL: &str = "INSERT INTO sessions (session_uuid, project_id, last_ts) \
     VALUES (?1, ?2, ?3)";
const ADD_BARE_PROJECT_SQL: &str =
    "INSERT INTO projects (id, cwd, display_name) VALUES (1, '/w', 'w')";
const MAIN_SESSIONS_SQL: &str =
    "SELECT id, session_uuid, last_ts FROM sessions WHERE agent_id = ''";

fn request(
    project_id: Option<i64>,
    root_id: Option<i64>,
    cursor: Option<Cursor>,
    limit: u32,
) -> SessionListRequest {
    SessionListRequest {
        project_id,
        root_id,
        cursor,
        limit,
    }
}

fn page(
    index: &TestIndex,
    request: &SessionListRequest,
) -> Result<Page<SessionSummary>, QueryError> {
    let reader = index.reader();
    let page = list_sessions(reader.connection(), request);
    assert!(
        reader.connection().is_autocommit(),
        "a transaction was left open"
    );
    page
}

/// Every page of a list, read with `limit`; checks that each page but the last is
/// full, and that the last one has no cursor and is empty only when the list is.
fn pages(
    index: &TestIndex,
    project_id: Option<i64>,
    root_id: Option<i64>,
    limit: u32,
) -> Vec<Vec<SessionSummary>> {
    let size = usize::try_from(limit).expect("a small limit");
    let mut pages: Vec<Vec<SessionSummary>> = Vec::new();
    let mut cursor = None;
    loop {
        assert!(pages.len() <= MOST_PAGES, "the pages do not end");
        let read = page(index, &request(project_id, root_id, cursor, limit)).expect("a page");
        let last = read.next_cursor.is_none();
        if last {
            assert!(read.items.len() <= size);
            assert!(
                !read.items.is_empty() || pages.is_empty(),
                "an empty last page"
            );
        } else {
            assert_eq!(read.items.len(), size, "a page with a cursor is not full");
        }
        cursor = read.next_cursor;
        pages.push(read.items);
        if last {
            return pages;
        }
    }
}

/// The session ids of every page of a list, in order.
fn ids(
    index: &TestIndex,
    project_id: Option<i64>,
    root_id: Option<i64>,
    limit: u32,
) -> Vec<Vec<String>> {
    pages(index, project_id, root_id, limit)
        .into_iter()
        .map(|page| page.into_iter().map(|session| session.id).collect())
        .collect()
}

/// A main session with the latest time given and nothing else.
fn at(last_ts: Option<i64>) -> NewSession {
    NewSession {
        last_ts,
        ..NewSession::default()
    }
}

/// Adds sessions with the latest times given, and returns their session ids.
fn add_at(index: &mut TestIndex, times: &[Option<i64>]) -> Vec<String> {
    times
        .iter()
        .map(|&last_ts| {
            let id = index.add_session(&at(last_ts));
            index.uuid(id)
        })
        .collect()
}

#[test]
fn empty_index_gives_an_empty_last_page() {
    let index = TestIndex::new();
    for (project_id, root_id) in [
        (None, None),
        (Some(1), None),
        (None, Some(1)),
        (Some(1), Some(1)),
    ] {
        let read = page(&index, &request(project_id, root_id, None, 1)).expect("a page");
        assert!(read.items.is_empty());
        assert_eq!(read.next_cursor, None);
    }
}

#[test]
fn limit_outside_one_to_two_hundred_is_refused() {
    let mut index = TestIndex::new();
    add_at(&mut index, &[Some(1)]);
    let refused = Err(QueryError::InvalidArgument(Argument::Limit));
    for limit in [0, SESSION_PAGE_MAX + 1, u32::MAX] {
        assert_eq!(page(&index, &request(None, None, None, limit)), refused);
    }
    let garbage = Some(Cursor::new("garbage".to_owned()));
    assert_eq!(page(&index, &request(None, None, garbage, 0)), refused);
    for limit in [1, SESSION_PAGE_MAX] {
        let read = page(&index, &request(None, None, None, limit)).expect("a page");
        assert_eq!(read.items.len(), 1);
    }
}

#[test]
fn exact_multiple_of_the_limit_ends_without_an_empty_page() {
    let mut index = TestIndex::new();
    let times: Vec<_> = (1..=6).map(Some).collect();
    let mut newest_first = add_at(&mut index, &times);
    newest_first.reverse();
    let chunks = |size: usize| {
        newest_first
            .chunks(size)
            .map(<[String]>::to_vec)
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&index, None, None, 3), chunks(3));
    assert_eq!(ids(&index, None, None, 6), chunks(6));
    assert_eq!(ids(&index, None, None, 5), chunks(5));
    assert_eq!(ids(&index, None, None, 1), chunks(1));
}

#[test]
fn equal_times_are_broken_by_id() {
    let mut index = TestIndex::new();
    let mut sessions = add_at(&mut index, &[Some(4); 5]);
    sessions.reverse();
    assert_eq!(ids(&index, None, None, 2).concat(), sessions);
    assert_eq!(ids(&index, None, None, 1).concat(), sessions);
}

#[test]
fn untimed_sessions_follow_timed_ones() {
    let mut index = TestIndex::new();
    let untimed_first = add_at(&mut index, &[None]);
    let timed = add_at(&mut index, &[Some(3), Some(1), Some(2)]);
    let untimed_last = add_at(&mut index, &[None, None]);
    let order = [
        &timed[0],
        &timed[2],
        &timed[1],
        &untimed_last[1],
        &untimed_last[0],
        &untimed_first[0],
    ];
    for limit in [1, 2, 3, 4, 6] {
        let read: Vec<String> = ids(&index, None, None, limit).concat();
        assert_eq!(read.iter().collect::<Vec<_>>(), order, "limit {limit}");
    }
    let first = page(&index, &request(None, None, None, 3)).expect("a page");
    let timed_cursor = first.next_cursor.expect("a cursor");
    assert!(
        timed_cursor.as_str().starts_with("S1._._.T."),
        "{timed_cursor:?}"
    );
    let second = page(&index, &request(None, None, Some(timed_cursor), 2)).expect("a page");
    let untimed_cursor = second.next_cursor.expect("a cursor");
    assert!(
        untimed_cursor.as_str().starts_with("S1._._.N."),
        "{untimed_cursor:?}"
    );
}

#[test]
fn extreme_times_keep_their_order() {
    let mut index = TestIndex::new();
    let sessions = add_at(
        &mut index,
        &[Some(i64::MIN), Some(0), Some(i64::MAX), Some(-1), None],
    );
    let order = [
        &sessions[2],
        &sessions[1],
        &sessions[3],
        &sessions[0],
        &sessions[4],
    ];
    for limit in [1, 2, SESSION_PAGE_MAX] {
        let read: Vec<String> = ids(&index, None, None, limit).concat();
        assert_eq!(read.iter().collect::<Vec<_>>(), order, "limit {limit}");
    }
}

/// The latest time and the row id of four sessions, then the order of the list, as
/// indexes into them.
type EndsCase = ([(Option<i64>, i64); 4], [usize; 4]);

#[test]
fn sessions_at_the_ends_of_the_row_ids_are_listed() {
    let cases: [EndsCase; 2] = [
        (
            [
                (Some(i64::MAX), i64::MAX),
                (Some(1), 100),
                (None, i64::MIN),
                (None, 101),
            ],
            [0, 1, 3, 2],
        ),
        (
            [
                (Some(1), 100),
                (None, i64::MAX),
                (Some(i64::MIN), i64::MIN),
                (None, 101),
            ],
            [0, 2, 1, 3],
        ),
    ];
    for (sessions, order) in cases {
        let mut index = TestIndex::new();
        let project = index.add_project("/work/alpha", "alpha");
        let added: Vec<i64> = sessions
            .iter()
            .map(|&(last_ts, _)| {
                index.add_session(&NewSession {
                    project_id: Some(project),
                    ..at(last_ts)
                })
            })
            .collect();
        let mut uuids = Vec::new();
        for (from, (_, to)) in added.into_iter().zip(sessions) {
            index
                .writer()
                .execute(MOVE_SESSION_SQL, [from, to])
                .expect("move a session");
            uuids.push(index.uuid(to));
        }
        let want: Vec<&String> = order.iter().map(|&n| &uuids[n]).collect();
        for project_id in [None, Some(project)] {
            for limit in [1, 2, 3, SESSION_PAGE_MAX] {
                let read = ids(&index, project_id, None, limit).concat();
                assert_eq!(
                    read.iter().collect::<Vec<_>>(),
                    want,
                    "{sessions:?}, project {project_id:?}, limit {limit}"
                );
            }
        }
    }
}

/// True when SQLite prepares a statement that reads the session ids, as each statement
/// of the session list does.
fn reads_session_ids(action: &AuthAction<'_>) -> bool {
    matches!(
        action,
        AuthAction::Read {
            table_name: "sessions",
            column_name: "session_uuid"
        }
    )
}

#[test]
fn a_page_reads_both_parts_from_one_state_of_the_index() {
    // The session is added after the part with a time is read and before the part
    // without one is: a page read from one state of the index does not show it. SQLite
    // prepares each statement of the list twice, the second time as it starts to run
    // it, so the third statement that reads the session ids is the part without a time.
    let mut index = TestIndex::new();
    let timed = add_at(&mut index, &[Some(1)]);
    let mut conn = index.own_connection(OpenFlags::SQLITE_OPEN_READ_ONLY);
    let writer = index.own_connection(OpenFlags::SQLITE_OPEN_READ_WRITE);
    write_while_preparing(
        &mut conn,
        writer,
        reads_session_ids,
        3,
        ADD_UNTIMED_SESSION_SQL,
    );
    let read = list_sessions(&conn, &request(None, None, None, 5)).expect("a page");
    assert!(conn.is_autocommit(), "a transaction was left open");
    let read_ids: Vec<String> = read.items.into_iter().map(|session| session.id).collect();
    assert_eq!(read_ids, timed);
    assert_eq!(
        ids(&index, None, None, 5).concat().len(),
        2,
        "the session was not added"
    );
}

#[test]
fn project_and_root_filters() {
    let mut index = TestIndex::new();
    let one = index.add_root("/roots/one");
    let two = index.add_root("/roots/two");
    let alpha = index.add_project("/work/alpha", "alpha");
    let beta = index.add_project("/work/beta", "beta");
    let mut added = BTreeMap::new();
    let cases = [
        ("alpha-one", Some(one), Some(alpha)),
        ("alpha-two", Some(two), Some(alpha)),
        ("beta-one", Some(one), Some(beta)),
        ("none-one", Some(one), None),
        ("alpha-nofile", None, Some(alpha)),
        ("none-nofile", None, None),
    ];
    for (last_ts, (name, root, project_id)) in (1..).zip(cases) {
        let file_id = root.map(|root| index.add_file(root));
        let id = index.add_session(&NewSession {
            file_id,
            project_id,
            last_ts: Some(last_ts),
            ..NewSession::default()
        });
        added.insert(index.uuid(id), name);
    }
    let names = |project_id, root_id| -> Vec<&str> {
        ids(&index, project_id, root_id, 2)
            .concat()
            .iter()
            .map(|id| added[id])
            .collect()
    };
    assert_eq!(
        names(None, None),
        [
            "none-nofile",
            "alpha-nofile",
            "none-one",
            "beta-one",
            "alpha-two",
            "alpha-one"
        ]
    );
    assert_eq!(
        names(Some(alpha), None),
        ["alpha-nofile", "alpha-two", "alpha-one"]
    );
    assert_eq!(
        names(None, Some(one)),
        ["none-one", "beta-one", "alpha-one"]
    );
    assert_eq!(names(Some(alpha), Some(one)), ["alpha-one"]);
    assert_eq!(names(Some(beta), Some(two)), Vec::<&str>::new());
}

#[test]
fn unknown_project_or_root_gives_an_empty_page() {
    let mut index = TestIndex::new();
    let root = index.add_root("/roots/one");
    let project = index.add_project("/work/alpha", "alpha");
    let file_id = Some(index.add_file(root));
    index.add_session(&NewSession {
        file_id,
        project_id: Some(project),
        last_ts: Some(1),
        ..NewSession::default()
    });
    for (project_id, root_id) in [
        (Some(project + 1), None),
        (None, Some(root + 1)),
        (Some(-1), Some(i64::MIN)),
    ] {
        let read = page(&index, &request(project_id, root_id, None, 5)).expect("a page");
        assert!(read.items.is_empty());
        assert_eq!(read.next_cursor, None);
    }
}

#[test]
fn subagent_sessions_are_left_out_and_gone_ones_are_flagged() {
    let mut index = TestIndex::new();
    let main = index.add_session(&at(Some(1)));
    index.add_session(&NewSession {
        agent_id: SUBAGENT,
        ..at(Some(2))
    });
    let gone = index.add_session(&NewSession {
        source_gone: true,
        ..at(None)
    });
    let read = page(&index, &request(None, None, None, 5)).expect("a page");
    let flags: Vec<_> = read
        .items
        .iter()
        .map(|session| (session.id.clone(), session.source_gone))
        .collect();
    assert_eq!(flags, [(index.uuid(main), false), (index.uuid(gone), true)]);
}

#[test]
fn summaries_carry_the_fields_of_the_session() {
    let mut index = TestIndex::new();
    let project = index.add_project(&format!("/work/{CANARY}"), CANARY);
    let id = index.add_session(&NewSession {
        project_id: Some(project),
        cwd: Some(format!("/work/{CANARY}")),
        title: Some(format!("title {CANARY}")),
        first_ts: Some(-2),
        last_ts: Some(9),
        source_gone: true,
        ..NewSession::default()
    });
    let bare = index.add_session(&at(None));
    let read = page(&index, &request(None, None, None, 5)).expect("a page");
    assert_eq!(
        serde_json::to_value(&read).expect("serializes"),
        json!({
            "items": [
                {
                    "id": index.uuid(id),
                    "project_id": project,
                    "title": format!("title {CANARY}"),
                    "cwd": format!("/work/{CANARY}"),
                    "first_ts": -2,
                    "last_ts": 9,
                    "source_gone": true,
                },
                {
                    "id": index.uuid(bare),
                    "project_id": null,
                    "title": null,
                    "cwd": null,
                    "first_ts": null,
                    "last_ts": null,
                    "source_gone": false,
                },
            ],
            "next_cursor": null,
        })
    );
    for output in [format!("{read:?}"), format!("{read:#?}")] {
        assert!(!output.contains(CANARY), "the debug output shows the text");
    }
}

#[test]
fn cursor_of_another_filter_is_refused() {
    let mut index = TestIndex::new();
    let root = index.add_root("/roots/one");
    let project = index.add_project("/work/alpha", "alpha");
    for last_ts in 1..=3 {
        let file_id = Some(index.add_file(root));
        index.add_session(&NewSession {
            file_id,
            project_id: Some(project),
            ..at(Some(last_ts))
        });
    }
    let filters = [
        (None, None),
        (Some(project), None),
        (None, Some(root)),
        (Some(project), Some(root)),
    ];
    for (project_id, root_id) in filters {
        let first = page(&index, &request(project_id, root_id, None, 1)).expect("a page");
        let cursor = first.next_cursor.expect("a cursor");
        for (other_project, other_root) in filters {
            let next = page(
                &index,
                &request(other_project, other_root, Some(cursor.clone()), 1),
            );
            if (other_project, other_root) == (project_id, root_id) {
                assert_eq!(next.expect("a page").items.len(), 1);
            } else {
                assert_eq!(next, Err(QueryError::InvalidCursor));
            }
        }
    }
}

#[test]
fn garbage_cursor_is_refused() {
    let mut index = TestIndex::new();
    add_at(&mut index, &[Some(1), Some(2)]);
    for text in [
        "",
        "garbage",
        "S1._._.N.01",
        "S1._._.T.1",
        "M1.1.N.0",
        CANARY,
    ] {
        let cursor = Some(Cursor::new(text.to_owned()));
        let refused = page(&index, &request(None, None, cursor, 1));
        assert_eq!(refused, Err(QueryError::InvalidCursor), "{text:?}");
    }
}

/// A session of a random index, as the list should show it.
struct Modeled {
    row_id: i64,
    root: Option<i64>,
    subagent: bool,
    summary: SessionSummary,
}

/// Fills a new index with random roots, projects and sessions.
fn random_index(rng: &mut SplitMix64) -> (TestIndex, Vec<i64>, Vec<i64>, Vec<Modeled>) {
    let mut index = TestIndex::new();
    let roots: Vec<i64> = (0..=rng.below(MOST_ROOTS))
        .map(|n| index.add_root(&format!("/roots/{n}")))
        .collect();
    let projects: Vec<(i64, String)> = (0..=rng.below(MOST_PROJECTS))
        .map(|n| {
            let cwd = format!("/work/{n}");
            (index.add_project(&cwd, &n.to_string()), cwd)
        })
        .collect();
    let mut sessions: Vec<Modeled> = (0..rng.below(MOST_SESSIONS + 1))
        .map(|n| random_session(rng, &mut index, &roots, &projects, n))
        .collect();
    move_to_extreme_row_ids(rng, &mut index, &mut sessions);
    let project_ids = projects.into_iter().map(|(id, _)| id).collect();
    (index, roots, project_ids, sessions)
}

/// Moves random sessions to row ids at the ends of their range, each id to one session
/// at most. Moves them once every session is added: SQLite gives a new row a random id
/// once the highest one is taken.
fn move_to_extreme_row_ids(rng: &mut SplitMix64, index: &mut TestIndex, sessions: &mut [Modeled]) {
    if sessions.is_empty() {
        return;
    }
    for row_id in EXTREME_ROW_IDS {
        let session = &mut sessions[rng.below(sessions.len())];
        if !rng.chance(EXTREME_ROW_ID_PERCENT) || EXTREME_ROW_IDS.contains(&session.row_id) {
            continue;
        }
        index
            .writer()
            .execute(MOVE_SESSION_SQL, [session.row_id, row_id])
            .expect("move a session");
        session.row_id = row_id;
    }
}

fn random_session(
    rng: &mut SplitMix64,
    index: &mut TestIndex,
    roots: &[i64],
    projects: &[(i64, String)],
    n: usize,
) -> Modeled {
    let root = (!rng.chance(NO_FILE_PERCENT)).then(|| *rng.pick(roots));
    let file_id = root.map(|root| index.add_file(root));
    let project = (!rng.chance(NO_PROJECT_PERCENT)).then(|| rng.pick(projects).clone());
    let subagent = rng.chance(SUBAGENT_PERCENT);
    let new = NewSession {
        agent_id: if subagent { SUBAGENT } else { "" },
        file_id,
        project_id: project.as_ref().map(|(id, _)| *id),
        cwd: project.map(|(_, cwd)| cwd),
        title: rng.chance(TITLED_PERCENT).then(|| format!("title {n}")),
        first_ts: (!rng.chance(UNTIMED_PERCENT)).then(|| *rng.pick(&TIMES)),
        last_ts: (!rng.chance(UNTIMED_PERCENT)).then(|| *rng.pick(&TIMES)),
        source_gone: rng.chance(GONE_PERCENT),
    };
    let row_id = index.add_session(&new);
    Modeled {
        row_id,
        root,
        subagent,
        summary: SessionSummary {
            id: index.uuid(row_id),
            project_id: new.project_id,
            title: new.title.map(ShownText::new),
            cwd: new.cwd.map(ShownText::new),
            first_ts: new.first_ts,
            last_ts: new.last_ts,
            source_gone: new.source_gone,
        },
    }
}

/// A random filter: none, one of `ids`, or one that names nothing.
fn random_filter(rng: &mut SplitMix64, ids: &[i64]) -> Option<i64> {
    if rng.chance(NO_FILTER_PERCENT) {
        return None;
    }
    if rng.chance(UNKNOWN_FILTER_PERCENT) {
        return Some(ids.iter().max().map_or(1, |id| id + 1));
    }
    Some(*rng.pick(ids))
}

fn random_limit(rng: &mut SplitMix64) -> u32 {
    if rng.chance(LISTED_LIMIT_PERCENT) {
        return *rng.pick(&LIMITS);
    }
    let below = rng.below(usize::try_from(SESSION_PAGE_MAX).expect("a small limit"));
    u32::try_from(below + 1).expect("a small limit")
}

/// Where a session goes in the list: those with a time first, the latest first, then
/// the higher row id first.
fn order_key(last_ts: Option<i64>, row_id: i64) -> (bool, Reverse<Option<i64>>, Reverse<i64>) {
    (last_ts.is_none(), Reverse(last_ts), Reverse(row_id))
}

#[test]
fn pages_concatenate_to_the_full_order() {
    for seed in 0..SEEDS {
        let mut rng = SplitMix64::new(seed);
        let (index, roots, projects, sessions) = random_index(&mut rng);
        for _ in 0..LISTS_PER_SEED {
            let project_id = random_filter(&mut rng, &projects);
            let root_id = random_filter(&mut rng, &roots);
            let limit = random_limit(&mut rng);
            let mut expected: Vec<&Modeled> = sessions
                .iter()
                .filter(|session| !session.subagent)
                .filter(|session| project_id.is_none() || session.summary.project_id == project_id)
                .filter(|session| root_id.is_none() || session.root == root_id)
                .collect();
            expected.sort_by_key(|session| order_key(session.summary.last_ts, session.row_id));
            let expected: Vec<&SessionSummary> = expected
                .into_iter()
                .map(|session| &session.summary)
                .collect();
            let read = pages(&index, project_id, root_id, limit).concat();
            let case =
                format!("seed {seed}, project {project_id:?}, root {root_id:?}, limit {limit}");
            let unique: BTreeSet<&str> = read.iter().map(|session| session.id.as_str()).collect();
            assert_eq!(unique.len(), read.len(), "{case}: a session repeats");
            assert_eq!(read.iter().collect::<Vec<_>>(), expected, "{case}");
        }
    }
}

/// The main sessions of the index now: session id to row id and latest time.
fn main_sessions(index: &mut TestIndex) -> BTreeMap<String, (i64, Option<i64>)> {
    let conn = index.writer();
    let mut statement = conn.prepare(MAIN_SESSIONS_SQL).expect("prepare");
    statement
        .query_map([], |row| Ok((row.get(1)?, (row.get(0)?, row.get(2)?))))
        .expect("query")
        .collect::<Result<_, _>>()
        .expect("read the sessions")
}

/// The first `limit` session ids after `after`, as the index holds them now.
fn expected_page(
    sessions: &BTreeMap<String, (i64, Option<i64>)>,
    after: Option<(Option<i64>, i64)>,
    limit: usize,
) -> Vec<String> {
    let mut rest: Vec<(&String, &(i64, Option<i64>))> = sessions
        .iter()
        .filter(|(_, (row_id, last_ts))| {
            after.is_none_or(|(after_ts, after_id)| {
                order_key(*last_ts, *row_id) > order_key(after_ts, after_id)
            })
        })
        .collect();
    rest.sort_by_key(|(_, (row_id, last_ts))| order_key(*last_ts, *row_id));
    rest.into_iter()
        .take(limit)
        .map(|(id, _)| id.clone())
        .collect()
}

/// Changes the index between two pages, as the writer may: makes a session later,
/// adds one, deletes one, or deletes the last session shown. Returns the row ids of
/// the sessions changed or added.
fn write_between_pages(rng: &mut SplitMix64, index: &mut TestIndex, last_shown: i64) -> Vec<i64> {
    let sessions: Vec<i64> = main_sessions(index)
        .values()
        .map(|(row_id, _)| *row_id)
        .collect();
    let mut touched = Vec::new();
    for _ in 0..rng.below(MOST_WRITES + 1) {
        let kind = rng.below(WRITE_KINDS);
        if kind == 1 || sessions.is_empty() {
            touched.push(index.add_session(&at(
                (!rng.chance(UNTIMED_PERCENT)).then(|| *rng.pick(&TIMES)),
            )));
            continue;
        }
        let row_id = if kind == 3 {
            last_shown
        } else {
            *rng.pick(&sessions)
        };
        let sql = if kind == 0 {
            LATER_TIME_SQL
        } else {
            DELETE_SQL
        };
        if kind == 0 {
            index
                .writer()
                .execute(sql, params![row_id, *rng.pick(&TIMES)])
                .expect("make a session later");
        } else {
            index
                .writer()
                .execute(sql, [row_id])
                .expect("delete a session");
        }
        touched.push(row_id);
    }
    touched
}

#[test]
fn writes_between_pages_never_repeat_a_session() {
    for seed in 0..WRITE_SEEDS {
        let mut rng = SplitMix64::new(seed);
        let mut index = TestIndex::new();
        let count = rng.below(MOST_WRITE_SESSIONS + 1);
        let times: Vec<Option<i64>> = (0..count)
            .map(|_| (!rng.chance(UNTIMED_PERCENT)).then(|| *rng.pick(&TIMES)))
            .collect();
        add_at(&mut index, &times);
        let at_start = main_sessions(&mut index);
        let limit = rng.below(MOST_WRITE_LIMIT) + 1;
        let mut shown = BTreeSet::new();
        let mut touched = BTreeSet::new();
        let mut cursor = None;
        let mut after = None;
        let mut ended = false;
        for _ in 0..MOST_PAGES {
            let now = main_sessions(&mut index);
            let read = page(
                &index,
                &request(
                    None,
                    None,
                    cursor.take(),
                    u32::try_from(limit).expect("small"),
                ),
            )
            .expect("a page");
            let read_ids: Vec<String> = read
                .items
                .iter()
                .map(|session| session.id.clone())
                .collect();
            assert_eq!(read_ids, expected_page(&now, after, limit), "seed {seed}");
            for id in &read_ids {
                assert!(
                    shown.insert(id.clone()),
                    "seed {seed}: a session shows twice"
                );
            }
            let Some(next) = read.next_cursor else {
                ended = true;
                break;
            };
            let last = read.items.last().expect("a full page");
            let (row_id, last_ts) = now[&last.id];
            after = Some((last_ts, row_id));
            cursor = Some(next);
            touched.extend(write_between_pages(&mut rng, &mut index, row_id));
        }
        assert!(ended, "seed {seed}: the pages do not end");
        for (id, (row_id, _)) in at_start {
            if !touched.contains(&row_id) {
                assert!(
                    shown.contains(&id),
                    "seed {seed}: a session left alone is missing"
                );
            }
        }
    }
}

/// How the eight queries of the session list walk the sessions, in the order of
/// [`the_session_list_walks_its_indexes_in_order`]: each along an index in the order of
/// the list, so that no step sorts.
const SESSION_LIST_WALKS: [&str; 8] = [
    "SEARCH s USING INDEX sessions_recent (last_ts>?)",
    "SEARCH s USING INDEX sessions_project_recent (project_id=? AND last_ts>?)",
    "SEARCH s USING INDEX sessions_recent (last_ts=?)",
    "SEARCH s USING INDEX sessions_project_recent (project_id=? AND last_ts=?)",
    "SEARCH s USING INDEX sessions_recent (last_ts<?)",
    "SEARCH s USING INDEX sessions_project_recent (project_id=? AND last_ts<?)",
    "SEARCH s USING INDEX sessions_recent (last_ts=? AND id<?)",
    "SEARCH s USING INDEX sessions_project_recent (project_id=? AND last_ts=? AND id<?)",
];
/// The steps of the root filter: a look-up of the file of each session.
const ROOT_FILTER_STEPS: [&str; 2] = [
    "CORRELATED SCALAR SUBQUERY 1",
    "SEARCH f USING INTEGER PRIMARY KEY (rowid=?)",
];

#[test]
fn the_session_list_walks_its_indexes_in_order() {
    let (ts, id, limit, project) = (5_i64, 10_i64, 201_i64, 1_i64);
    for root in [None, Some(1_i64)] {
        let first = [(":root", &root as &dyn ToSql), (":limit", &limit)];
        let first_project = [(":project", &project as &dyn ToSql), first[0], first[1]];
        let plans = [
            query_plan(TIMED_FIRST_SQL, &first),
            query_plan(TIMED_PROJECT_FIRST_SQL, &first_project),
            query_plan(UNTIMED_FIRST_SQL, &first),
            query_plan(UNTIMED_PROJECT_FIRST_SQL, &first_project),
            query_plan(
                TIMED_SQL,
                &[
                    (":ts", &ts),
                    (":id", &id),
                    (":root", &root),
                    (":limit", &limit),
                ],
            ),
            query_plan(
                TIMED_PROJECT_SQL,
                &[
                    (":project", &project),
                    (":ts", &ts),
                    (":id", &id),
                    (":root", &root),
                    (":limit", &limit),
                ],
            ),
            query_plan(
                UNTIMED_SQL,
                &[(":id", &id), (":root", &root), (":limit", &limit)],
            ),
            query_plan(
                UNTIMED_PROJECT_SQL,
                &[
                    (":project", &project),
                    (":id", &id),
                    (":root", &root),
                    (":limit", &limit),
                ],
            ),
        ];
        for (plan, walk) in plans.iter().zip(SESSION_LIST_WALKS) {
            let mut expected = vec![walk];
            expected.extend(ROOT_FILTER_STEPS);
            assert_eq!(plan, &expected, "root {root:?}");
        }
    }
}

#[test]
fn the_order_comes_from_the_statements_not_from_the_indexes() {
    // Without the indexes in the order of the list, SQLite sorts the sessions by what
    // the statements ask for alone.
    let mut conn = Connection::open_in_memory().expect("a database in memory");
    migrate(&mut conn).expect("migration");
    conn.execute_batch(DROP_LIST_INDEXES_SQL)
        .expect("drop the indexes");
    conn.execute(ADD_BARE_PROJECT_SQL, [])
        .expect("add a project");
    let times = [Some(4), Some(4), None, Some(4), None, Some(9), Some(4)];
    let mut expected: Vec<(Option<i64>, i64, String)> = Vec::new();
    for (row_id, last_ts) in (1..).zip(times) {
        let uuid = format!("session-{row_id}");
        let project = (row_id % 2 == 0).then_some(1_i64);
        conn.execute(ADD_BARE_SESSION_SQL, params![uuid, project, last_ts])
            .expect("add a session");
        expected.push((project, row_id, uuid));
    }
    let mut order: Vec<_> = expected.iter().collect();
    order.sort_by_key(|(_, row_id, _)| {
        order_key(
            times[usize::try_from(row_id - 1).expect("an index")],
            *row_id,
        )
    });
    for project_id in [None, Some(1)] {
        let want: Vec<&str> = order
            .iter()
            .filter(|(project, _, _)| project_id.is_none() || *project == project_id)
            .map(|(_, _, uuid)| uuid.as_str())
            .collect();
        let mut read = Vec::new();
        let mut cursor = None;
        for _ in 0..MOST_PAGES {
            let page = list_sessions(&conn, &request(project_id, None, cursor, 2)).expect("a page");
            read.extend(page.items.into_iter().map(|session| session.id));
            cursor = page.next_cursor;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(read, want, "project {project_id:?}");
    }
}
