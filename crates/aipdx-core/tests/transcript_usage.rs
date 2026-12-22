//! Reading every field of the usage of a response from synthetic JSON.

use aipdx_core::transcript::{FieldTally, Usage};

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
