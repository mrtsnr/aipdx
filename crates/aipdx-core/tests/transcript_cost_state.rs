//! The records of what a session has cost: their numbers, the models they name and the
//! limits on both.

mod common;

use aipdx_core::transcript::{
    Checked, CostStateLine, FIRST_LINE, FieldTally, MAX_COST_STATE_MODELS, ModelUsage,
    ParseCounters, Record, parse_line,
};
use serde_json::{Value, json};

use common::parse_buffer;

/// Bytes of the JSON text of the longest name that is read, its quotes included.
const LONGEST_NAME: usize = 1024;

/// Keys of a cost state that are known but not read.
const IGNORED: [&str; 7] = [
    "totalAPIDuration",
    "totalAPIDurationWithoutRetries",
    "totalToolDuration",
    "totalDuration",
    "totalLinesAdded",
    "totalLinesRemoved",
    "modelCallCostUSD",
];

/// Keys of a model that hold a count.
const COUNTS: [&str; 8] = [
    "inputTokens",
    "outputTokens",
    "cacheReadInputTokens",
    "cacheCreationInputTokens",
    "cacheCreationEphemeral5mInputTokens",
    "cacheCreationEphemeral1hInputTokens",
    "thinkingTokens",
    "webSearchRequests",
];

/// A record as Claude Code writes it.
const RECORD: &str = r#"{"type":"cost-state","sessionId":"s-1","totalCostUSD":1.25,"totalAPIDuration":900,"totalAPIDurationWithoutRetries":800,"totalToolDuration":70,"totalDuration":1000,"totalLinesAdded":12,"totalLinesRemoved":3,"startTime":1767369600000,"hasUnknownModelCost":false,"modelCallCostUSD":1.2,"modelUsage":{"claude-test-large":{"inputTokens":1,"outputTokens":2,"cacheReadInputTokens":3,"cacheCreationInputTokens":4,"cacheCreationEphemeral5mInputTokens":5,"cacheCreationEphemeral1hInputTokens":6,"thinkingTokens":7,"webSearchRequests":8,"costUSD":1},"claude-test-large[1m]":{"inputTokens":9,"outputTokens":10,"cacheReadInputTokens":0,"cacheCreationInputTokens":0,"thinkingTokens":0,"webSearchRequests":0,"costUSD":0.25}}}"#;

fn read(line: &str) -> Box<CostStateLine> {
    match parse_line(line.as_bytes(), FIRST_LINE) {
        Ok(Some(Record::CostState(line))) => line,
        other => panic!("expected a cost state, got {other:?}"),
    }
}

/// A cost state with one more key.
fn with(key: &str, value: &Value) -> Box<CostStateLine> {
    read(&json!({ "type": "cost-state", key: value }).to_string())
}

/// A cost state with the text of an object of models.
fn with_models(models: &str) -> Box<CostStateLine> {
    read(&format!(r#"{{"type":"cost-state","modelUsage":{models}}}"#))
}

/// The names and the input tokens of some models.
type Inputs<'a> = [(&'a str, Option<u64>)];

fn tally(unknown: u32, mismatched: u32) -> FieldTally {
    FieldTally {
        unknown,
        mismatched,
    }
}

/// The name and the input tokens of each model that is kept.
fn inputs(line: &CostStateLine) -> Option<Vec<(&str, Option<u64>)>> {
    let entries = line.model_usage.as_ref()?.entries();
    Some(
        entries
            .iter()
            .map(|(name, usage)| (name.as_str(), usage.input_tokens))
            .collect(),
    )
}

/// The counts of a model in the order of [`COUNTS`].
fn counts(usage: &ModelUsage) -> [Option<u64>; 8] {
    [
        usage.input_tokens,
        usage.output_tokens,
        usage.cache_read_input_tokens,
        usage.cache_creation_input_tokens,
        usage.cache_creation_ephemeral_5m_input_tokens,
        usage.cache_creation_ephemeral_1h_input_tokens,
        usage.thinking_tokens,
        usage.web_search_requests,
    ]
}

/// The JSON text of a model name of `count` letters.
fn name_of(count: usize) -> String {
    format!("\"{}\"", "m".repeat(count))
}

/// The text of an object of `count` models with distinct names.
fn distinct_models(count: usize) -> String {
    let entries: Vec<_> = (0..count)
        .map(|index| format!(r#""m-{index}":{{"inputTokens":{index}}}"#))
        .collect();
    format!("{{{}}}", entries.join(","))
}

#[test]
fn a_cost_state_is_read_with_its_models_by_name() {
    let line = read(RECORD);
    assert_eq!(line.session_id.as_deref(), Some("s-1"));
    assert_eq!(line.total_cost_usd, Some(1.25));
    assert_eq!(line.start_time, Some(1_767_369_600_000));
    assert_eq!(line.has_unknown_model_cost, Some(Checked::Valid(false)));
    let models = line.model_usage.as_ref().expect("models");
    assert_eq!(models.dropped(), 0);
    let [(large, first), (long_context, second)] = models.entries() else {
        panic!("expected two models, got {models:?}");
    };
    assert_eq!(large, "claude-test-large");
    assert_eq!(counts(first), [1, 2, 3, 4, 5, 6, 7, 8].map(Some));
    // An integer is a cost too.
    assert_eq!(first.cost_usd, Some(1.0));
    // The name with the suffix stays a model of its own. A missing breakdown is not zero.
    assert_eq!(long_context, "claude-test-large[1m]");
    let zero = Some(0);
    assert_eq!(
        counts(second),
        [Some(9), Some(10), zero, zero, None, None, zero, zero]
    );
    assert_eq!(second.cost_usd, Some(0.25));
    assert_eq!(line.field_tally(), tally(0, 0));
}

#[test]
fn a_cost_state_counts_as_read() {
    let models = distinct_models(MAX_COST_STATE_MODELS + 3);
    let more_models = distinct_models(MAX_COST_STATE_MODELS + 2);
    let lines = [
        RECORD.to_owned(),
        r#"{"type":"cost-state"}"#.to_owned(),
        r#"{"type":"cost-state","later":1,"totalCostUSD":"1","modelUsage":{"m":{"later":1},"n":5}}"#
            .to_owned(),
        // The skipped models of two records add up.
        format!(r#"{{"type":"cost-state","modelUsage":{models}}}"#),
        format!(r#"{{"type":"cost-state","modelUsage":{more_models}}}"#),
    ];
    let buffer = lines.join("\n") + "\n";
    let pass = parse_buffer(buffer.as_bytes());
    assert_eq!((pass.consumed, pass.unconsumed), (buffer.len(), 0));
    let expected = ParseCounters {
        read: 5,
        unknown_fields: 2,
        mismatched_fields: 2,
        dropped_usage_entries: 5,
        ..ParseCounters::default()
    };
    assert_eq!(pass.counters, expected);
}

#[test]
fn a_cost_is_any_number_that_fits() {
    for (text, cost) in [
        ("0", 0.0),
        ("3", 3.0),
        ("0.1", 0.1),
        ("2.5e-3", 0.0025),
        ("18446744073709551616", 18_446_744_073_709_551_616.0),
    ] {
        let line = read(&format!(r#"{{"type":"cost-state","totalCostUSD":{text}}}"#));
        assert_eq!(line.total_cost_usd, Some(cost), "{text}");
        assert_eq!(line.field_tally(), tally(0, 0), "{text}");
        let line = with_models(&format!(r#"{{"m":{{"costUSD":{text}}}}}"#));
        let models = line.model_usage.as_ref().expect("models");
        assert_eq!(models.entries()[0].1.cost_usd, Some(cost), "{text}");
        assert_eq!(line.field_tally(), tally(0, 0), "{text}");
    }
    // The first two are numbers to JSON; no infinite cost comes of them.
    for text in ["1e999", "-1e999", r#""1.5""#, "true", "[1]", "{}"] {
        let line = read(&format!(r#"{{"type":"cost-state","totalCostUSD":{text}}}"#));
        assert_eq!(line.total_cost_usd, None, "{text}");
        assert_eq!(line.field_tally(), tally(0, 1), "{text}");
        let line = with_models(&format!(r#"{{"m":{{"costUSD":{text}}}}}"#));
        let models = line.model_usage.as_ref().expect("models");
        assert_eq!(models.entries()[0].1.cost_usd, None, "{text}");
        assert_eq!(line.field_tally(), tally(0, 1), "{text}");
    }
}

#[test]
fn a_value_of_another_type_or_too_long_is_left_out_and_counted() {
    let longest = "x".repeat(LONGEST_NAME - 2);
    let line = with("sessionId", &json!(longest));
    assert_eq!(line.session_id, Some(longest));
    assert_eq!(line.field_tally(), tally(0, 0));
    let too_long = json!("x".repeat(LONGEST_NAME - 1));
    for value in [&too_long, &json!(5), &json!(["s"]), &json!({ "s": 1 })] {
        let line = with("sessionId", value);
        assert_eq!(line.session_id, None);
        assert_eq!(line.field_tally(), tally(0, 1));
    }
    for value in [json!(-1), json!(1.5), json!("1"), json!([1]), too_long] {
        let line = with("startTime", &value);
        assert_eq!(line.start_time, None, "{value:.40}");
        assert_eq!(line.field_tally(), tally(0, 1), "{value:.40}");
    }
    for value in [json!("[]"), json!([]), json!(1), json!(true)] {
        let line = with("modelUsage", &value);
        assert!(line.model_usage.is_none(), "{value}");
        assert_eq!(line.field_tally(), tally(0, 1), "{value}");
    }
}

#[test]
fn an_unreadable_flag_does_not_pass_for_a_known_cost() {
    let flag = |value: Value| {
        let line = with("hasUnknownModelCost", &value);
        (line.has_unknown_model_cost, line.field_tally())
    };
    for value in [true, false] {
        let valid = (Some(Checked::Valid(value)), tally(0, 0));
        assert_eq!(flag(json!(value)), valid);
    }
    assert_eq!(flag(Value::Null), (None, tally(0, 0)));
    for value in [json!("false"), json!(0), json!([]), json!({})] {
        let mismatched = (Some(Checked::Mismatched), tally(0, 1));
        assert_eq!(flag(value), mismatched);
    }
}

#[test]
fn a_missing_value_and_null_are_the_same() {
    let nulls = r#"{"type":"cost-state","sessionId":null,"totalCostUSD":null,"startTime":null,"hasUnknownModelCost":null,"modelUsage":null}"#;
    for line in [r#"{"type":"cost-state"}"#, nulls] {
        let line = read(line);
        assert_eq!(line.session_id, None);
        assert_eq!(line.total_cost_usd, None);
        assert_eq!(line.start_time, None);
        assert_eq!(line.has_unknown_model_cost, None);
        assert!(line.model_usage.is_none());
        assert_eq!(line.field_tally(), tally(0, 0));
    }
    // No model is not the same as no object of models.
    let line = with_models("{}");
    assert_eq!(inputs(&line), Some(Vec::new()));
    assert_eq!(line.field_tally(), tally(0, 0));
}

#[test]
fn each_count_of_a_model_is_read_under_its_own_key() {
    for (place, key) in COUNTS.into_iter().enumerate() {
        let read = |value: &str| {
            let line = with_models(&format!(r#"{{"m":{{"{key}":{value}}}}}"#));
            let models = line.model_usage.as_ref().expect("models");
            (counts(&models.entries()[0].1), line.field_tally())
        };
        let mut only = [None; COUNTS.len()];
        assert_eq!(read("null"), (only, tally(0, 0)), "{key}");
        let long_digits = format!("\"{}\"", "7".repeat(LONGEST_NAME));
        for value in ["-1", "1.0", r#""1""#, "[1]", "{}", "true", &long_digits] {
            assert_eq!(read(value), (only, tally(0, 1)), "{key} {value:.40}");
        }
        only[place] = Some(u64::MAX);
        assert_eq!(read(&u64::MAX.to_string()), (only, tally(0, 0)), "{key}");
    }
}

#[test]
fn keys_that_are_not_known_are_counted_at_each_level() {
    for key in IGNORED {
        for value in [json!(1), json!(1.5), json!("x"), json!({ "inner": 1 })] {
            assert_eq!(with(key, &value).field_tally(), tally(0, 0), "{key}");
        }
    }
    let line = with("keyOfALaterVersion", &json!(1));
    assert_eq!(line.field_tally(), tally(1, 0));
    let line = with_models(r#"{"m":{"later":1,"other":2},"n":{"later":1}}"#);
    assert_eq!(line.tally, tally(0, 0));
    assert_eq!(line.field_tally(), tally(3, 0));
}

#[test]
fn the_last_value_of_a_repeated_model_counts_in_the_first_place() {
    let cases: [(&str, &Inputs, FieldTally); 6] = [
        (
            r#"{"a":{"inputTokens":1},"b":{"inputTokens":2},"a":{"inputTokens":3}}"#,
            &[("a", Some(3)), ("b", Some(2))],
            tally(0, 0),
        ),
        // The whole value is replaced, not one key of it.
        (
            r#"{"a":{"inputTokens":1,"later":1},"a":{"outputTokens":3}}"#,
            &[("a", None)],
            tally(0, 0),
        ),
        // The same name, once with an escape.
        (
            r#"{"a":{"inputTokens":1},"\u0061":{"inputTokens":2}}"#,
            &[("a", Some(2))],
            tally(0, 0),
        ),
        (
            r#"{"a":{"inputTokens":1},"b":{"inputTokens":2},"c":{"inputTokens":3},"a":null}"#,
            &[("b", Some(2)), ("c", Some(3))],
            tally(0, 0),
        ),
        (
            r#"{"a":{"inputTokens":1},"b":{"inputTokens":2},"a":5}"#,
            &[("b", Some(2))],
            tally(0, 1),
        ),
        // Names that differ in letter case or white space are different ones.
        (
            r#"{"a":{"inputTokens":1},"A":{"inputTokens":2},"a ":{"inputTokens":3}}"#,
            &[("a", Some(1)), ("A", Some(2)), ("a ", Some(3))],
            tally(0, 0),
        ),
    ];
    for (models, expected, counts) in cases {
        let line = with_models(models);
        assert_eq!(inputs(&line).as_deref(), Some(expected), "{models}");
        assert_eq!(line.field_tally(), counts, "{models}");
    }
}

#[test]
fn an_unreadable_model_leaves_the_others_alone() {
    let longest = name_of(LONGEST_NAME - 2);
    let too_long = name_of(LONGEST_NAME - 1);
    // Six bytes of JSON for each letter, so the name itself would be short.
    let escaped = format!("\"{}\"", r"\u0061".repeat(LONGEST_NAME / 6 + 1));
    assert!(escaped.len() > LONGEST_NAME);
    let around = |entry: &str| {
        let models = format!(r#"{{"a":{{"inputTokens":1}},{entry},"b":{{"inputTokens":2}}}}"#);
        let line = with_models(&models);
        let names: Vec<_> = inputs(&line)
            .expect("models")
            .into_iter()
            .map(|(name, _)| name.to_owned())
            .collect();
        (names, line.field_tally())
    };
    let kept = longest.trim_matches('"');
    assert_eq!(
        around(&format!("{longest}:{{}}")),
        (vec!["a".into(), kept.into(), "b".into()], tally(0, 0))
    );
    let others = || vec!["a".to_owned(), "b".to_owned()];
    assert_eq!(around(r#""m":null"#), (others(), tally(0, 0)));
    for entry in [
        format!("{too_long}:{{}}"),
        format!("{escaped}:{{}}"),
        r#""\ud800":{}"#.to_owned(),
        r#""m":5"#.to_owned(),
        r#""m":[{"inputTokens":1}]"#.to_owned(),
        r#""m":"text""#.to_owned(),
        // A key too long to be a name inside the model.
        format!(r#""m":{{"inputTokens":1,{too_long}:1}}"#),
    ] {
        assert_eq!(around(&entry), (others(), tally(0, 1)), "{entry:.40}");
    }
}

#[test]
fn a_fixed_number_of_models_is_kept_and_the_rest_counted() {
    let dropped = |line: &CostStateLine| line.model_usage.as_ref().expect("models").dropped();
    for (count, skipped) in [
        (MAX_COST_STATE_MODELS - 1, 0),
        (MAX_COST_STATE_MODELS, 0),
        (MAX_COST_STATE_MODELS + 1, 1),
        (3 * MAX_COST_STATE_MODELS, 64),
    ] {
        let line = with_models(&distinct_models(count));
        let kept = inputs(&line).expect("models");
        assert_eq!(kept.len(), count.min(MAX_COST_STATE_MODELS), "{count}");
        for (index, (name, input)) in (0..).zip(&kept) {
            assert_eq!((*name, *input), (&*format!("m-{index}"), Some(index)));
        }
        assert_eq!(dropped(&line), skipped, "{count}");
        assert_eq!(line.field_tally(), tally(0, 0), "{count}");
    }
    // A model that is kept is still updated once no other one fits. One that is not is
    // skipped whatever its value is.
    let models = distinct_models(MAX_COST_STATE_MODELS);
    let models = format!(
        r#"{},"x":5,"m-0":{{"inputTokens":7}},"x":{{"later":1}},"m-31":{{"inputTokens":8}}}}"#,
        models.trim_end_matches('}').to_owned() + "}"
    );
    let line = with_models(&models);
    let kept = inputs(&line).expect("models");
    assert_eq!(kept.len(), MAX_COST_STATE_MODELS);
    assert_eq!(kept[0], ("m-0", Some(7)));
    assert_eq!(kept[MAX_COST_STATE_MODELS - 1], ("m-31", Some(8)));
    assert_eq!(dropped(&line), 2);
    assert_eq!(line.field_tally(), tally(0, 0));
}

#[test]
fn no_value_of_a_cost_state_reaches_an_output() {
    const CANARY: &str = "secret canary 9e02";
    let lines = [
        r#"{"type":"cost-state","sessionId":"@","totalCostUSD":"@","startTime":"@","hasUnknownModelCost":"@","modelUsage":"@","@":"@"}"#,
        r#"{"type":"cost-state","sessionId":["@"],"modelUsage":{"@":{"inputTokens":"@","costUSD":"@","@":"@"},"n":"@","@ 2":{"outputTokens":1}}}"#,
        r#"{"type":"cost-state","sessionId":"@","modelUsage":{"@":{"inputTokens":"@"#,
        r#"{"type":"cost-state","modelUsage":{"@" "@"}}"#,
    ]
    .map(|line| line.replace('@', CANARY));
    let pass = parse_buffer(format!("{}\n", lines.join("\n")).as_bytes());
    assert_eq!((pass.counters.read, pass.counters.issues), (2, 2));
    let mut outputs = vec![format!("{:?}", pass.counters)];
    for (_, outcome) in &pass.outcomes {
        outputs.push(format!("{outcome:?}"));
        outputs.push(format!("{outcome:#?}"));
        if let Err(issue) = outcome {
            outputs.push(issue.to_string());
        }
    }
    for record in pass.records() {
        let Record::CostState(line) = record else {
            panic!("expected a cost state, got {record:?}");
        };
        outputs.push(format!("{:?}", line.model_usage));
        outputs.push(format!("{:?}", line.has_unknown_model_cost));
        for (_, usage) in line.model_usage.iter().flat_map(|models| models.entries()) {
            outputs.push(format!("{usage:?}"));
        }
    }
    for output in &outputs {
        assert!(!output.contains(CANARY), "leaked: {output}");
    }
}
