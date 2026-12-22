//! Reading every field of the usage of a response, and the details of a refusal, from
//! synthetic JSON.

mod common;

use aipdx_core::transcript::{
    AssistantMessage, FIRST_LINE, FieldTally, Iteration, IterationKind, Iterations, MAX_ITERATIONS,
    ParseCounters, Record, StopDetails, Usage, parse_line,
};

use common::parse_buffer;

const ITERATION_KINDS: &[u8] = include_bytes!("fixtures/transcript/iteration-kinds.jsonl");

/// Most bytes of the JSON text of a name, its quotes included.
const NAME_JSON_BYTES: usize = 1024;

/// Reads one count of a usage.
type CountOf = fn(&Usage) -> Option<u64>;
/// Reads one name of a usage.
type NameOf = fn(&Usage) -> Option<&str>;

/// Every count of a usage outside its iterations: the object that holds it, if it is
/// not the usage itself, its key and its reader.
const COUNTS: [(Option<&str>, &str, CountOf); 9] = [
    (None, "input_tokens", |usage| usage.input_tokens),
    (None, "output_tokens", |usage| usage.output_tokens),
    (None, "cache_creation_input_tokens", |usage| {
        usage.cache_creation_input_tokens
    }),
    (None, "cache_read_input_tokens", |usage| {
        usage.cache_read_input_tokens
    }),
    (Some("output_tokens_details"), "thinking_tokens", |usage| {
        usage.output_tokens_details.as_ref()?.thinking_tokens
    }),
    (
        Some("cache_creation"),
        "ephemeral_5m_input_tokens",
        |usage| usage.cache_creation.as_ref()?.ephemeral_5m_input_tokens,
    ),
    (
        Some("cache_creation"),
        "ephemeral_1h_input_tokens",
        |usage| usage.cache_creation.as_ref()?.ephemeral_1h_input_tokens,
    ),
    (Some("server_tool_use"), "web_search_requests", |usage| {
        usage.server_tool_use.as_ref()?.web_search_requests
    }),
    (Some("server_tool_use"), "web_fetch_requests", |usage| {
        usage.server_tool_use.as_ref()?.web_fetch_requests
    }),
];

/// Every name of a usage and its reader.
const NAMES: [(&str, NameOf); 3] = [
    ("service_tier", |usage| usage.service_tier.as_deref()),
    ("speed", |usage| usage.speed.as_deref()),
    ("inference_geo", |usage| usage.inference_geo.as_deref()),
];

const NO_TALLY: FieldTally = FieldTally {
    unknown: 0,
    mismatched: 0,
};
const ONE_MISMATCHED: FieldTally = FieldTally {
    unknown: 0,
    mismatched: 1,
};
const ONE_UNKNOWN: FieldTally = FieldTally {
    unknown: 1,
    mismatched: 0,
};

fn read_usage(json: &str) -> Usage {
    serde_json::from_str(json).expect("an object")
}

/// A usage with `value` alone, under `key` of the usage or of an object inside it.
fn usage_with(object: Option<&str>, key: &str, value: &str) -> Usage {
    read_usage(&match object {
        Some(object) => format!(r#"{{"{object}":{{"{key}":{value}}}}}"#),
        None => format!(r#"{{"{key}":{value}}}"#),
    })
}

/// Checks that a usage holds `expected` under the count or name with the given key and
/// nothing under any other.
fn assert_only(usage: &Usage, key: &str, count: Option<u64>, name: Option<&str>, case: &str) {
    for (_, other, read) in COUNTS {
        let expected = count.filter(|_| other == key);
        assert_eq!(read(usage), expected, "{other}, {case}");
    }
    for (other, read) in NAMES {
        let expected = name.filter(|_| other == key);
        assert_eq!(read(usage), expected, "{other}, {case}");
    }
}

/// A JSON string of `bytes` bytes, its quotes included.
fn string_of(bytes: usize) -> String {
    format!("\"{}\"", "x".repeat(bytes - 2))
}

#[test]
fn each_field_of_a_usage_is_read_from_its_own_key() {
    // The form that real transcripts have, with a different number in each field.
    let usage = read_usage(
        r#"{"input_tokens":2,"output_tokens":3,"cache_creation_input_tokens":5,
            "cache_read_input_tokens":7,
            "cache_creation":{"ephemeral_5m_input_tokens":11,"ephemeral_1h_input_tokens":13},
            "server_tool_use":{"web_search_requests":17,"web_fetch_requests":19},
            "output_tokens_details":{"thinking_tokens":23},
            "service_tier":"standard","speed":"fast","inference_geo":"region-a",
            "iterations":null,"fallback_credit":null}"#,
    );
    let counts: Vec<_> = COUNTS.iter().map(|(_, _, read)| read(&usage)).collect();
    assert_eq!(counts, [2, 3, 5, 7, 23, 11, 13, 17, 19].map(Some));
    let names: Vec<_> = NAMES.iter().map(|(_, read)| read(&usage)).collect();
    assert_eq!(names, ["standard", "fast", "region-a"].map(Some));
    assert!(usage.iterations.is_none());
    assert_eq!(usage.field_tally(), NO_TALLY);
}

#[test]
fn a_count_is_read_or_left_out_and_counted_when_it_has_another_type() {
    for (object, key, _) in COUNTS {
        for (value, count) in [("0", 0), ("41", 41), ("18446744073709551615", u64::MAX)] {
            let usage = usage_with(object, key, value);
            assert_only(&usage, key, Some(count), None, value);
            assert_eq!(usage.field_tally(), NO_TALLY, "{key}: {value}");
        }
        let usage = usage_with(object, key, "null");
        assert_only(&usage, key, None, None, "null");
        assert_eq!(usage.field_tally(), NO_TALLY, "{key}: null");
        for value in [
            "-1",
            "1.5",
            "18446744073709551616",
            r#""7""#,
            "true",
            "[7]",
            "{}",
        ] {
            let usage = usage_with(object, key, value);
            assert_only(&usage, key, None, None, value);
            assert_eq!(usage.field_tally(), ONE_MISMATCHED, "{key}: {value}");
        }
    }
    let empty = read_usage("{}");
    assert_only(&empty, "", None, None, "no key");
    assert_eq!(empty.field_tally(), NO_TALLY);
}

#[test]
fn an_object_inside_a_usage_is_missing_empty_or_of_another_type() {
    let is_read = |usage: &Usage, key: &str| match key {
        "output_tokens_details" => usage.output_tokens_details.is_some(),
        "cache_creation" => usage.cache_creation.is_some(),
        _ => usage.server_tool_use.is_some(),
    };
    for key in ["output_tokens_details", "cache_creation", "server_tool_use"] {
        for (value, read, tally) in [
            ("{}", true, NO_TALLY),
            (r#"{"later_key":1}"#, true, ONE_UNKNOWN),
            ("null", false, NO_TALLY),
            ("5", false, ONE_MISMATCHED),
            (r#""text""#, false, ONE_MISMATCHED),
            ("[]", false, ONE_MISMATCHED),
        ] {
            let usage = usage_with(None, key, value);
            assert_eq!(is_read(&usage, key), read, "{key}: {value}");
            assert_eq!(usage.field_tally(), tally, "{key}: {value}");
            assert_only(&usage, key, None, None, value);
        }
    }
}

#[test]
fn a_name_keeps_values_that_are_new_to_this_version() {
    for (key, _) in NAMES {
        for (value, name) in [
            (r#""standard""#, "standard"),
            (
                r#""a value of a later version""#,
                "a value of a later version",
            ),
            (r#""""#, ""),
            (r#""f\u0061st""#, "fast"),
        ] {
            let usage = usage_with(None, key, value);
            assert_only(&usage, key, None, Some(name), value);
            assert_eq!(usage.field_tally(), NO_TALLY, "{key}: {value}");
        }
        let usage = usage_with(None, key, "null");
        assert_only(&usage, key, None, None, "null");
        assert_eq!(usage.field_tally(), NO_TALLY, "{key}: null");
        for value in [
            "5",
            "true",
            r#"["fast"]"#,
            r#"{"name":"fast"}"#,
            r#""\ud800""#,
        ] {
            let usage = usage_with(None, key, value);
            assert_only(&usage, key, None, None, value);
            assert_eq!(usage.field_tally(), ONE_MISMATCHED, "{key}: {value}");
        }
    }
}

#[test]
fn a_name_is_read_up_to_a_fixed_length_of_its_json() {
    let longest = string_of(NAME_JSON_BYTES);
    let too_long = string_of(NAME_JSON_BYTES + 1);
    // Six bytes of JSON for each character: short once decoded, but not decoded.
    let escaped = format!("\"{}\"", r"\u0061".repeat(NAME_JSON_BYTES / 6 + 1));
    assert!(escaped.len() > NAME_JSON_BYTES);
    for (key, _) in NAMES {
        let usage = usage_with(None, key, &longest);
        let name = longest.trim_matches('"');
        assert_only(&usage, key, None, Some(name), "longest");
        assert_eq!(usage.field_tally(), NO_TALLY, "{key}");
        for value in [&too_long, &escaped] {
            let usage = usage_with(None, key, value);
            assert_only(&usage, key, None, None, "too long");
            assert_eq!(usage.field_tally(), ONE_MISMATCHED, "{key}");
        }
    }
}

#[test]
fn the_fallback_credit_of_a_usage_is_known_but_not_read() {
    for value in ["null", r#"{"status":{"type":"redeemed"}}"#, "5"] {
        let usage = usage_with(None, "fallback_credit", value);
        assert_only(&usage, "fallback_credit", None, None, value);
        assert_eq!(usage.field_tally(), NO_TALLY, "{value}");
    }
}

#[test]
fn an_object_inside_a_usage_is_read_when_its_keys_are_short() {
    let longest = string_of(NAME_JSON_BYTES);
    let too_long = string_of(NAME_JSON_BYTES + 1);
    let is_read = |usage: &Usage| {
        (
            usage.cache_creation.is_some(),
            usage.server_tool_use.is_some(),
        )
    };
    for (key, read) in [
        ("cache_creation", (true, false)),
        ("server_tool_use", (false, true)),
    ] {
        let usage = usage_with(None, key, &format!("{{{longest}:1}}"));
        assert_eq!(is_read(&usage), read, "{key}");
        assert_eq!(usage.field_tally(), ONE_UNKNOWN, "{key}");
        // The long key is found wherever it is in the object.
        for value in [
            format!("{{{too_long}:1}}"),
            format!(r#"{{"later_key":[1,{{"a":2}}],{too_long}:1}}"#),
        ] {
            let usage = usage_with(None, key, &value);
            assert_eq!(is_read(&usage), (false, false), "{key}");
            assert_eq!(usage.field_tally(), ONE_MISMATCHED, "{key}");
        }
        // A long value under a short key costs nothing but itself.
        let usage = usage_with(None, key, &format!(r#"{{"later_key":{too_long}}}"#));
        assert_eq!(is_read(&usage), read, "{key}");
        assert_eq!(usage.field_tally(), ONE_UNKNOWN, "{key}");
    }
}

/// An assistant line with `iterations` as the iteration list of its usage.
fn line_with(iterations: &str) -> String {
    format!(r#"{{"type":"assistant","message":{{"usage":{{"iterations":{iterations}}}}}}}"#)
}

/// The iteration list of the usage of a line and the counts of reading the line.
fn read_iterations(iterations: &str) -> (Option<Iterations>, ParseCounters) {
    let outcome = parse_line(line_with(iterations).as_bytes(), FIRST_LINE);
    let mut counters = ParseCounters::default();
    counters.add(&outcome);
    let Ok(Some(Record::Assistant(line))) = outcome else {
        panic!("expected an assistant line, got {outcome:?}");
    };
    let usage = line.message.and_then(|message| message.usage);
    (usage.expect("a usage").iterations, counters)
}

/// The counts of a line that was read, before anything in it is counted.
fn one_line() -> ParseCounters {
    ParseCounters {
        read: 1,
        ..ParseCounters::default()
    }
}

/// The only item of a list.
fn only_item(list: &Iterations) -> &Iteration {
    assert_eq!((list.len(), list.items().len()), (1, 1));
    &list.items()[0]
}

/// `count` items whose input tokens are their place in the list.
fn numbered_items(count: usize) -> String {
    let items: Vec<String> = (0..count)
        .map(|index| format!(r#"{{"type":"message","input_tokens":{index}}}"#))
        .collect();
    format!("[{}]", items.join(","))
}

/// The type, the model and the four counts of an iteration, and the two counts of its
/// cache lifetimes.
type Row<'a> = (
    Option<IterationKind>,
    Option<&'a str>,
    [Option<u64>; 4],
    [Option<u64>; 2],
);

fn row(item: &Iteration) -> Row<'_> {
    let written = item.cache_creation.as_ref();
    (
        item.kind,
        item.model.as_deref(),
        [
            item.input_tokens,
            item.output_tokens,
            item.cache_creation_input_tokens,
            item.cache_read_input_tokens,
        ],
        [
            written.and_then(|written| written.ephemeral_5m_input_tokens),
            written.and_then(|written| written.ephemeral_1h_input_tokens),
        ],
    )
}

#[test]
fn every_kind_of_iteration_is_read_with_its_own_tokens() {
    let pass = parse_buffer(ITERATION_KINDS);
    assert_eq!((pass.consumed, pass.unconsumed), (ITERATION_KINDS.len(), 0));
    let expected = ParseCounters {
        read: 3,
        unknown_fields: 1,
        mismatched_fields: 1,
        unknown_iteration_types: 2,
        ..ParseCounters::default()
    };
    assert_eq!(pass.counters, expected);
    let lists: Vec<&Iterations> = pass
        .records()
        .into_iter()
        .map(|record| match record {
            Record::Assistant(line) => line
                .message
                .as_ref()
                .and_then(|message| message.usage.as_ref())
                .and_then(|usage| usage.iterations.as_ref())
                .expect("an iteration list"),
            other => panic!("expected an assistant line, got {other:?}"),
        })
        .collect();
    let rows = |index: usize| -> Vec<Row<'_>> { lists[index].items().iter().map(row).collect() };
    assert_eq!(
        rows(0),
        [
            (
                Some(IterationKind::Compaction),
                None,
                [900, 80, 0, 0].map(Some),
                [0, 0].map(Some)
            ),
            (
                Some(IterationKind::Message),
                None,
                [10, 20, 12, 300].map(Some),
                [4, 8].map(Some)
            ),
            (
                Some(IterationKind::AdvisorMessage),
                Some("claude-test-advisor"),
                [60, 7, 0, 0].map(Some),
                [0, 0].map(Some)
            ),
            (
                Some(IterationKind::Message),
                None,
                [20, 30, 0, 400].map(Some),
                [0, 0].map(Some)
            ),
        ]
    );
    assert_eq!(
        rows(1),
        [
            (
                Some(IterationKind::Message),
                Some("claude-test-model"),
                [40, 3, 0, 0].map(Some),
                [None, None]
            ),
            (
                Some(IterationKind::FallbackMessage),
                Some("claude-test-fallback"),
                [40, 25, 0, 0].map(Some),
                [None, None]
            ),
        ]
    );
    assert_eq!(
        rows(2),
        [
            (
                Some(IterationKind::Unknown),
                None,
                [Some(5), Some(1), None, None],
                [None, None]
            ),
            (None, None, [Some(3), Some(2), None, None], [None, None]),
            (
                Some(IterationKind::Message),
                None,
                [Some(1), Some(1), None, None],
                [None, None]
            ),
        ]
    );
    let counts: Vec<_> = lists
        .iter()
        .map(|list| (list.len(), list.dropped(), list.unknown_types()))
        .collect();
    assert_eq!(counts, [(4, 0, 0), (2, 0, 0), (4, 0, 2)]);
}

#[test]
fn the_type_of_an_iteration_is_known_unknown_or_missing() {
    let too_long = string_of(NAME_JSON_BYTES + 1);
    let cases = [
        (r#""message""#, IterationKind::Message),
        (r#""mess\u0061ge""#, IterationKind::Message),
        (r#""compaction""#, IterationKind::Compaction),
        (r#""advisor_message""#, IterationKind::AdvisorMessage),
        (r#""fallback_message""#, IterationKind::FallbackMessage),
        (r#""Message""#, IterationKind::Unknown),
        (r#""message ""#, IterationKind::Unknown),
        (r#""""#, IterationKind::Unknown),
        (r#""\ud800""#, IterationKind::Unknown),
        (too_long.as_str(), IterationKind::Unknown),
    ];
    for (value, kind) in cases {
        let (list, counters) = read_iterations(&format!(r#"[{{"type":{value}}}]"#));
        let list = list.expect("a list");
        assert_eq!(only_item(&list).kind, Some(kind), "{value}");
        let expected = ParseCounters {
            unknown_iteration_types: u64::from(kind == IterationKind::Unknown),
            ..one_line()
        };
        assert_eq!(counters, expected, "{value}");
    }
    for (item, mismatched_fields) in [
        ("{}", 0),
        (r#"{"type":null}"#, 0),
        (r#"{"type":5}"#, 1),
        (r#"{"type":["message"]}"#, 1),
        (r#"{"type":{"message":1}}"#, 1),
    ] {
        let (list, counters) = read_iterations(&format!("[{item}]"));
        let list = list.expect("a list");
        assert_eq!(only_item(&list).kind, None, "{item}");
        let expected = ParseCounters {
            unknown_iteration_types: 1,
            mismatched_fields,
            ..one_line()
        };
        assert_eq!(counters, expected, "{item}");
    }
}

#[test]
fn each_field_of_an_iteration_is_missing_null_or_of_another_type() {
    let keys = [
        "input_tokens",
        "output_tokens",
        "cache_creation_input_tokens",
        "cache_read_input_tokens",
        "model",
        "cache_creation",
    ];
    let empty: Row<'_> = (Some(IterationKind::Message), None, [None; 4], [None; 2]);
    for key in keys {
        for (value, mismatched_fields) in [("null", 0), ("true", 1), ("-1", 1), ("[1]", 1)] {
            let (list, counters) =
                read_iterations(&format!(r#"[{{"type":"message","{key}":{value}}}]"#));
            let list = list.expect("a list");
            assert_eq!(row(only_item(&list)), empty, "{key}: {value}");
            let expected = ParseCounters {
                mismatched_fields,
                ..one_line()
            };
            assert_eq!(counters, expected, "{key}: {value}");
        }
    }
    for (bytes, is_read) in [(NAME_JSON_BYTES, true), (NAME_JSON_BYTES + 1, false)] {
        let model = string_of(bytes);
        let (list, counters) =
            read_iterations(&format!(r#"[{{"type":"message","model":{model}}}]"#));
        let list = list.expect("a list");
        let expected = is_read.then(|| model.trim_matches('"'));
        assert_eq!(only_item(&list).model.as_deref(), expected, "{bytes}");
        assert_eq!(counters.mismatched_fields, u64::from(!is_read), "{bytes}");
    }
}

#[test]
fn a_list_is_missing_null_empty_or_of_another_type() {
    let usage = read_usage("{}");
    assert!(usage.iterations.is_none());
    for (value, mismatched_fields) in [("null", 0), ("{}", 1), ("5", 1), (r#""[]""#, 1)] {
        let (list, counters) = read_iterations(value);
        assert!(list.is_none(), "{value}");
        let expected = ParseCounters {
            mismatched_fields,
            ..one_line()
        };
        assert_eq!(counters, expected, "{value}");
    }
    let (list, counters) = read_iterations("[]");
    let list = list.expect("a list");
    assert_eq!((list.len(), list.is_empty()), (0, true));
    assert!(list.items().is_empty());
    assert_eq!(counters, one_line());
}

#[test]
fn items_after_a_fixed_number_are_counted_but_not_read() {
    for (count, dropped) in [
        (1, 0),
        (MAX_ITERATIONS - 1, 0),
        (MAX_ITERATIONS, 0),
        (MAX_ITERATIONS + 1, 1),
        (MAX_ITERATIONS + 1000, 1000),
    ] {
        let (list, counters) = read_iterations(&numbered_items(count));
        let list = list.expect("a list");
        assert_eq!((list.len(), list.dropped()), (count, dropped));
        let places: Vec<_> = list
            .items()
            .iter()
            .filter_map(|item| item.input_tokens)
            .collect();
        let expected: Vec<u64> = (0..).take(count.min(MAX_ITERATIONS)).collect();
        assert_eq!(places, expected, "the first items, in order");
        let expected = ParseCounters {
            dropped_usage_entries: dropped,
            ..one_line()
        };
        assert_eq!(counters, expected, "{count} items");
    }
    // What a skipped item holds is not counted either.
    let first = r#"{"type":"message"}"#;
    let skipped = r#",{"type":"later","later_key":1},7"#;
    let full = vec![first; MAX_ITERATIONS].join(",");
    let (list, counters) = read_iterations(&format!("[{full}{skipped}]"));
    assert_eq!(list.expect("a list").len(), MAX_ITERATIONS + 2);
    let expected = ParseCounters {
        dropped_usage_entries: 2,
        ..one_line()
    };
    assert_eq!(counters, expected);
}

#[test]
fn the_first_32_items_of_a_list_are_read() {
    // The numbers are written out, so that a change of the limit shows here.
    let (list, _) = read_iterations(&numbered_items(33));
    let list = list.expect("a list");
    assert_eq!(
        (list.len(), list.items().len(), list.dropped()),
        (33, 32, 1)
    );
}

#[test]
fn the_counts_of_the_iterations_add_up_over_lines() {
    let line = |unknown: usize, dropped: usize| {
        let mut items = vec![r#"{"type":"later"}"#; unknown];
        items.resize(MAX_ITERATIONS + dropped, r#"{"type":"message"}"#);
        line_with(&format!("[{}]", items.join(","))) + "\n"
    };
    let pass = parse_buffer((line(2, 1) + &line(3, 6)).as_bytes());
    let expected = ParseCounters {
        read: 2,
        unknown_iteration_types: 5,
        dropped_usage_entries: 7,
        ..ParseCounters::default()
    };
    assert_eq!(pass.counters, expected);
}

#[test]
fn the_last_value_of_a_repeated_key_is_kept() {
    for (values, len) in [
        (r#"[{},{}],"iterations":[{}]"#, Some(1)),
        (r#"[{}],"iterations":null"#, None),
        (r#"null,"iterations":[{}]"#, Some(1)),
    ] {
        let (list, _) = read_iterations(values);
        assert_eq!(list.as_ref().map(Iterations::len), len, "{values}");
    }
}

#[test]
fn an_item_that_is_no_object_or_has_a_long_key_is_left_out_and_counted() {
    let long_key = format!(
        r#"{{"type":"message",{}:1}}"#,
        string_of(NAME_JSON_BYTES + 1)
    );
    for item in [
        "null",
        "7",
        "true",
        r#""message""#,
        "[]",
        r#"{"\ud800":1}"#,
        long_key.as_str(),
    ] {
        let (list, counters) = read_iterations(&format!(
            r#"[{item},{{"type":"message","input_tokens":3}}]"#
        ));
        let list = list.expect("a list");
        assert_eq!((list.len(), list.dropped()), (2, 0), "{item}");
        assert_eq!(list.items().len(), 1, "{item}");
        assert_eq!(list.items()[0].input_tokens, Some(3), "{item}");
        let expected = ParseCounters {
            mismatched_fields: 1,
            ..one_line()
        };
        assert_eq!(counters, expected, "{item}");
    }
}

/// A message with `value` as its stop details.
fn message_with(value: &str) -> AssistantMessage {
    let json = format!(r#"{{"stop_reason":"refusal","stop_details":{value}}}"#);
    serde_json::from_str(&json).expect("an object")
}

#[test]
fn the_category_of_a_refusal_is_read_and_a_new_one_is_kept() {
    let longest = string_of(NAME_JSON_BYTES);
    for (value, category) in [
        (r#""cyber""#, "cyber"),
        (r#""a later category""#, "a later category"),
        (longest.as_str(), longest.trim_matches('"')),
    ] {
        let message = message_with(&format!(
            r#"{{"type":"refusal","category":{value},"explanation":null}}"#
        ));
        let details = message.stop_details.as_ref().expect("stop details");
        assert_eq!(details.category.as_deref(), Some(category));
        assert_eq!(message.field_tally(), NO_TALLY);
    }
    let too_long = format!(r#"{{"category":{}}}"#, string_of(NAME_JSON_BYTES + 1));
    for (details, tally) in [
        ("{}", NO_TALLY),
        (r#"{"category":null}"#, NO_TALLY),
        (r#"{"category":5}"#, ONE_MISMATCHED),
        (r#"{"category":["cyber"]}"#, ONE_MISMATCHED),
        (too_long.as_str(), ONE_MISMATCHED),
        (r#"{"later_key":"cyber"}"#, ONE_UNKNOWN),
    ] {
        let message = message_with(details);
        let read = message.stop_details.as_ref().expect("stop details");
        assert_eq!(read.category, None);
        assert_eq!(message.field_tally(), tally);
    }
}

#[test]
fn stop_details_are_missing_null_or_of_another_type() {
    let missing: AssistantMessage = serde_json::from_str("{}").expect("an object");
    assert!(missing.stop_details.is_none());
    let long_key = format!("{{{}:1}}", string_of(NAME_JSON_BYTES + 1));
    for (value, tally) in [
        ("null", NO_TALLY),
        (r#""refusal""#, ONE_MISMATCHED),
        (long_key.as_str(), ONE_MISMATCHED),
        ("5", ONE_MISMATCHED),
        ("[]", ONE_MISMATCHED),
    ] {
        let message = message_with(value);
        assert!(message.stop_details.is_none(), "{value}");
        assert_eq!(message.field_tally(), tally, "{value}");
    }
}

#[test]
fn stop_details_do_not_make_a_line_final() {
    let line = r#"{"type":"assistant","message":{"stop_details":{"category":"cyber"}}}"#;
    let Ok(Some(Record::Assistant(line))) = parse_line(line.as_bytes(), FIRST_LINE) else {
        panic!("expected an assistant line");
    };
    assert!(!line.is_final());
}

#[test]
fn a_refusal_as_transcripts_have_it_has_no_unknown_key() {
    let line = r#"{"type":"assistant","message":{"stop_reason":"refusal","stop_details":{
        "type":"refusal","category":"cyber","explanation":"text",
        "cyber_verification":{"later_key":"text"}}}}"#;
    let outcome = parse_line(line.as_bytes(), FIRST_LINE);
    let mut counters = ParseCounters::default();
    counters.add(&outcome);
    assert_eq!(counters, one_line());
    let Ok(Some(Record::Assistant(line))) = outcome else {
        panic!("expected an assistant line, got {outcome:?}");
    };
    let details = line.message.and_then(|message| message.stop_details);
    let category = details.expect("stop details").category;
    assert_eq!(category.as_deref(), Some("cyber"));
}

#[test]
fn the_fallback_credit_token_is_known_but_kept_nowhere() {
    let message = message_with(
        r#"{"type":"refusal","category":"bio","explanation":"canary","recommended_model":"canary",
            "fallback_credit_token":"canary","fallback_has_prefill_claim":true}"#,
    );
    assert_eq!(message.field_tally(), NO_TALLY);
    assert!(!format!("{message:?}").contains("canary"));
    let details = message.stop_details.expect("stop details");
    assert!(!format!("{details:?}").contains("canary"));
    // Every field by name: a new one does not compile here until it is looked at.
    let StopDetails { category, tally } = details;
    assert_eq!((category.as_deref(), tally), (Some("bio"), NO_TALLY));
}
