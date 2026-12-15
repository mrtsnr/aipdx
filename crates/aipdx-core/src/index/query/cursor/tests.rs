use super::{
    CURSOR_MAX_LEN, MessagePosition, SessionFilter, SessionPosition, message_cursor, parse,
    parse_message, read_message_cursor, read_session_cursor, session_cursor,
};
use crate::dto::page::Cursor;
use crate::index::query::QueryError;
use crate::testutil::random::SplitMix64;

/// Values that a filter or a position may hold, the extremes among them.
const VALUES: [i64; 7] = [i64::MIN, -1_000, -1, 0, 1, 1_700_000_000_000, i64::MAX];
/// Pieces of random cursor text: parts of real cursors, signs, digits, white space,
/// numbers at and past the range of `i64`, and characters outside ASCII.
const PIECES: [&str; 20] = [
    "S1",
    "S2",
    "M1",
    ".",
    ".",
    "_",
    "T",
    "N",
    "-",
    "+",
    "0",
    "1",
    "7",
    " ",
    "\u{e9}",
    "x",
    "9223372036854775807",
    "9223372036854775808",
    "-9223372036854775808",
    "00",
];
/// Random cursor texts tried.
const RANDOM_CASES: u64 = 10_000;
/// Most pieces of a random cursor text.
const MOST_PIECES: usize = 14;
/// Chance that a random cursor text is made of pieces; else it is a cursor with some
/// of its parts changed.
const PIECES_PERCENT: u64 = 30;
/// Most changes to the parts of a cursor, less one.
const MOST_CHANGES: usize = 2;
/// Replace, add or remove a part.
const CHANGE_KINDS: usize = 3;

const NO_FILTER: SessionFilter = SessionFilter {
    project: None,
    root: None,
};

fn filters() -> Vec<SessionFilter> {
    let mut filters = Vec::new();
    for project in [None, Some(0), Some(i64::MIN), Some(i64::MAX), Some(-7)] {
        for root in [None, Some(0), Some(i64::MIN), Some(i64::MAX), Some(3)] {
            filters.push(SessionFilter { project, root });
        }
    }
    filters
}

fn positions() -> Vec<SessionPosition> {
    let mut positions = Vec::new();
    for id in VALUES {
        positions.push(SessionPosition::Untimed { id });
        for last_ts in VALUES {
            positions.push(SessionPosition::Timed { last_ts, id });
        }
    }
    positions
}

fn cursor(text: &str) -> Cursor {
    Cursor::new(text.to_owned())
}

#[test]
fn round_trips_every_shape() {
    for filter in filters() {
        for position in positions() {
            let written = session_cursor(filter, position);
            assert_eq!(
                read_session_cursor(&written, filter),
                Ok(position),
                "{written:?}"
            );
        }
    }
}

#[test]
fn cursors_are_written_as_documented() {
    let filter = SessionFilter {
        project: Some(12),
        root: None,
    };
    let timed = SessionPosition::Timed {
        last_ts: -5,
        id: 40,
    };
    assert_eq!(session_cursor(filter, timed).as_str(), "S1.12._.T.-5.40");
    let untimed = SessionPosition::Untimed { id: 9 };
    assert_eq!(session_cursor(NO_FILTER, untimed).as_str(), "S1._._.N.9");
}

#[test]
fn the_longest_cursor_fits_the_limit() {
    let filter = SessionFilter {
        project: Some(i64::MIN),
        root: Some(i64::MIN),
    };
    let position = SessionPosition::Timed {
        last_ts: i64::MIN,
        id: i64::MIN,
    };
    let longest = session_cursor(filter, position);
    assert_eq!(longest.as_str().len(), 88);
    assert!(longest.as_str().len() <= CURSOR_MAX_LEN);
    assert!(longest.as_str().bytes().all(|byte| byte.is_ascii_graphic()));
}

#[test]
fn malformed_cursors_are_refused() {
    let refused = [
        "",
        ".",
        "S1",
        "S1._._",
        "S1._._.N",
        "S1._._.T.5",
        "S1._._.N.5.6",
        "S1._._.T.5.6.7",
        "S1._._.N.5.",
        ".S1._._.N.5",
        "S2._._.N.5",
        "M1._._.N.5",
        "s1._._.N.5",
        "S1._._.n.5",
        "S1._._.X.5",
        "S1._._.TN.5",
        "S1._._._.5",
        "S1.__._.N.5",
        "S1.._.N.5",
        "S1._._.N.+1",
        "S1._._.N.01",
        "S1._._.N.00",
        "S1._._.N.-0",
        "S1._._.N. 1",
        "S1._._.N.1 ",
        "S1._._.N.1\n",
        "S1._._.N.",
        "S1._._.N.-",
        "S1._._.N._",
        "S1._._.N.1e3",
        "S1._._.N.0x1",
        "S1._._.N.9223372036854775808",
        "S1._._.N.-9223372036854775809",
        "S1.+3._.N.5",
        "S1.03._.N.5",
        "S1._.-0.N.5",
        "S1._._.T.-0.5",
        "S1._._.T.5.+6",
        "S1._._.N.\u{663}",
        "S1._._.N.5\u{e9}",
        "S1\u{2024}_._.N.5",
        " S1._._.N.5",
        "S1,_,_,N,5",
    ];
    for text in refused {
        assert_eq!(parse(text), None, "{text:?}");
        assert_eq!(
            read_session_cursor(&cursor(text), NO_FILTER),
            Err(QueryError::InvalidCursor),
            "{text:?}"
        );
    }
}

#[test]
fn cursors_longer_than_the_limit_are_refused() {
    let at_limit = format!(
        "S1._._.N.{}",
        "1".repeat(CURSOR_MAX_LEN - "S1._._.N.".len())
    );
    assert_eq!(at_limit.len(), CURSOR_MAX_LEN);
    let over = format!("{at_limit}1");
    for text in [at_limit, over] {
        assert_eq!(parse(&text), None);
    }
}

#[test]
fn a_cursor_of_another_filter_is_refused() {
    let position = SessionPosition::Untimed { id: 5 };
    let filters = [
        NO_FILTER,
        SessionFilter {
            project: Some(1),
            root: None,
        },
        SessionFilter {
            project: None,
            root: Some(1),
        },
        SessionFilter {
            project: Some(1),
            root: Some(1),
        },
        SessionFilter {
            project: Some(2),
            root: Some(1),
        },
        SessionFilter {
            project: Some(1),
            root: Some(2),
        },
    ];
    for written_for in filters {
        let written = session_cursor(written_for, position);
        for asked in filters {
            let expected = if asked == written_for {
                Ok(position)
            } else {
                Err(QueryError::InvalidCursor)
            };
            assert_eq!(
                read_session_cursor(&written, asked),
                expected,
                "{written:?}"
            );
        }
    }
}

#[test]
fn random_strings_never_panic() {
    let filters = filters();
    let positions = positions();
    let mut read = 0;
    for seed in 0..RANDOM_CASES {
        let mut rng = SplitMix64::new(seed);
        let text = if rng.chance(PIECES_PERCENT) {
            random_pieces(&mut rng)
        } else {
            let written = session_cursor(*rng.pick(&filters), *rng.pick(&positions));
            changed_parts(&mut rng, written.as_str())
        };
        if let Some((filter, position)) = parse(&text) {
            read += 1;
            assert_eq!(
                session_cursor(filter, position).as_str(),
                text,
                "seed {seed}: a cursor read in a form that is not written"
            );
        }
    }
    // Both outcomes are tried often.
    assert!(read > RANDOM_CASES / 50, "{read} read");
    assert!(read < RANDOM_CASES / 2, "{read} read");
}

/// Random pieces of cursor text put together.
fn random_pieces(rng: &mut SplitMix64) -> String {
    (0..rng.below(MOST_PIECES + 1))
        .map(|_| *rng.pick(&PIECES))
        .collect()
}

/// `text` with up to [`MOST_CHANGES`] of its parts replaced, added or removed.
fn changed_parts(rng: &mut SplitMix64, text: &str) -> String {
    let mut parts: Vec<&str> = text.split('.').collect();
    for _ in 0..=rng.below(MOST_CHANGES) {
        let at = rng.below(parts.len());
        match rng.below(CHANGE_KINDS) {
            0 => parts[at] = *rng.pick(&PIECES),
            1 => parts.insert(at, *rng.pick(&PIECES)),
            _ if parts.len() > 1 => {
                parts.remove(at);
            }
            _ => {}
        }
    }
    parts.join(".")
}

fn message_positions() -> Vec<MessagePosition> {
    let mut positions = Vec::new();
    for id in VALUES {
        positions.push(MessagePosition::Untimed { id });
        for ts in VALUES {
            positions.push(MessagePosition::Timed { ts, id });
        }
    }
    positions
}

#[test]
fn message_cursors_round_trip_every_shape() {
    for session in VALUES {
        for position in message_positions() {
            let written = message_cursor(session, position);
            assert_eq!(
                read_message_cursor(&written, session),
                Ok(position),
                "{written:?}"
            );
        }
    }
}

#[test]
fn message_cursors_are_written_as_documented() {
    let timed = MessagePosition::Timed { ts: -5, id: 40 };
    assert_eq!(message_cursor(7, timed).as_str(), "M1.7.T.-5.40");
    let untimed = MessagePosition::Untimed { id: 9 };
    assert_eq!(message_cursor(7, untimed).as_str(), "M1.7.N.9");
}

#[test]
fn the_longest_message_cursor_fits_the_limit() {
    let position = MessagePosition::Timed {
        ts: i64::MIN,
        id: i64::MIN,
    };
    let longest = message_cursor(i64::MIN, position);
    assert_eq!(longest.as_str().len(), 67);
    assert!(longest.as_str().len() <= CURSOR_MAX_LEN);
    assert!(longest.as_str().bytes().all(|byte| byte.is_ascii_graphic()));
}

#[test]
fn malformed_message_cursors_are_refused() {
    let refused = [
        "",
        "M1",
        "M1.7",
        "M1.7.N",
        "M1.7.T.5",
        "M1.7.N.5.6",
        "M1.7.T.5.6.7",
        "M1.7.N.5.",
        ".M1.7.N.5",
        "M2.7.N.5",
        "S1.7.N.5",
        "S1._._.N.5",
        "m1.7.N.5",
        "M1.7.n.5",
        "M1.7.X.5",
        "M1._.N.5",
        "M1..N.5",
        "M1.07.N.5",
        "M1.+7.N.5",
        "M1.-0.N.5",
        "M1.7.N.+1",
        "M1.7.N.01",
        "M1.7.N.-0",
        "M1.7.N. 1",
        "M1.7.N.1 ",
        "M1.7.T.-0.5",
        "M1.7.T.5.06",
        "M1.7.N.9223372036854775808",
        "M1.7.T.-9223372036854775809.1",
        "M1.7.N.\u{663}",
        "M1.7.N.5\u{e9}",
        "M1,7,N,5",
    ];
    for text in refused {
        assert_eq!(parse_message(text), None, "{text:?}");
        assert_eq!(
            read_message_cursor(&cursor(text), 7),
            Err(QueryError::InvalidCursor),
            "{text:?}"
        );
    }
    let at_limit = format!("M1.7.N.{}", "1".repeat(CURSOR_MAX_LEN - "M1.7.N.".len()));
    assert_eq!(at_limit.len(), CURSOR_MAX_LEN);
    assert_eq!(parse_message(&at_limit), None, "a number past i64");
    assert_eq!(parse_message(&format!("{at_limit}1")), None);
}

#[test]
fn a_message_cursor_of_another_session_is_refused() {
    let position = MessagePosition::Untimed { id: 5 };
    for written_for in VALUES {
        let written = message_cursor(written_for, position);
        for asked in VALUES {
            let expected = if asked == written_for {
                Ok(position)
            } else {
                Err(QueryError::InvalidCursor)
            };
            assert_eq!(
                read_message_cursor(&written, asked),
                expected,
                "{written:?}"
            );
        }
    }
}

#[test]
fn a_cursor_of_one_list_is_refused_by_the_other() {
    let session = session_cursor(NO_FILTER, SessionPosition::Untimed { id: 5 });
    assert_eq!(
        read_message_cursor(&session, 5),
        Err(QueryError::InvalidCursor)
    );
    let message = message_cursor(5, MessagePosition::Untimed { id: 5 });
    assert_eq!(
        read_session_cursor(&message, NO_FILTER),
        Err(QueryError::InvalidCursor)
    );
}

#[test]
fn random_strings_never_read_a_message_cursor_in_another_form() {
    let positions = message_positions();
    let mut read = 0;
    for seed in 0..RANDOM_CASES {
        let mut rng = SplitMix64::new(seed);
        let text = if rng.chance(PIECES_PERCENT) {
            random_pieces(&mut rng)
        } else {
            let written = message_cursor(*rng.pick(&VALUES), *rng.pick(&positions));
            changed_parts(&mut rng, written.as_str())
        };
        if let Some((session, position)) = parse_message(&text) {
            read += 1;
            assert_eq!(
                message_cursor(session, position).as_str(),
                text,
                "seed {seed}: a cursor read in a form that is not written"
            );
        }
    }
    // Both outcomes are tried often.
    assert!(read > RANDOM_CASES / 50, "{read} read");
    assert!(read < RANDOM_CASES / 2, "{read} read");
}
