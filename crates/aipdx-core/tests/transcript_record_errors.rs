//! Errors of reading a record type directly with `serde_json` hold no transcript text.

use std::fmt::Debug;

use aipdx_core::transcript::{
    AssistantLine, AssistantMessage, AttachmentLine, CacheCreation, ContinuedInLine,
    ForkContextLine, ForkedFrom, Iteration, LastPromptLine, Origin, OutputTokensDetails,
    ServerToolUse, StopDetails, SystemLine, TitleLine, Usage, UserLine, UserMessage,
};
use serde::de::DeserializeOwned;
use serde_json::Value;

/// A marker that stands for transcript text.
const CANARY: &str = "secret canary 9e2c";

/// A marker that stands for transcript digits.
const CANARY_DIGITS: &str = "4815162342";

/// Lines that are JSON but not an object, each with the marker that it must not leak.
const NOT_OBJECTS: [(&str, &str); 7] = [
    (r#""secret canary 9e2c""#, CANARY),
    (r#""secret canary 9e2c""#, CANARY),
    (r#"["secret canary 9e2c"]"#, CANARY),
    ("4815162342", CANARY_DIGITS),
    ("-4815162342", CANARY_DIGITS),
    ("4815162342.5", CANARY_DIGITS),
    ("true", "true"),
];

/// Lines that are not JSON. The error gives a position, never the text.
const NOT_JSON: [&str; 5] = [
    "secret canary 9e2c",
    r#"{"cwd":"secret canary 9e2c"#,
    r#"{"cwd":secret canary 9e2c}"#,
    r#"{"cwd":"x"} secret canary 9e2c"#,
    r#"{"secret canary 9e2c"}"#,
];

/// Fails when the `Display` or `Debug` text of an error holds the marker.
fn assert_quiet(error: &serde_json::Error, marker: &str, what: &str) {
    for text in [error.to_string(), format!("{error:?}")] {
        assert!(!text.contains(marker), "{what} leaked: {text}");
    }
}

/// Reads every line that is not an object, or not JSON, as `T` from a string and from
/// bytes, and checks that each read fails without quoting the line.
fn assert_errors_hold_no_text<T: DeserializeOwned + Debug>(name: &str) {
    let lines = NOT_OBJECTS
        .iter()
        .copied()
        .chain(NOT_JSON.iter().map(|line| (*line, CANARY)));
    for (line, marker) in lines {
        let from_str = serde_json::from_str::<T>(line).expect_err(line);
        assert_quiet(&from_str, marker, &format!("{name} from {line}"));
        let from_slice = serde_json::from_slice::<T>(line.as_bytes()).expect_err(line);
        assert_quiet(&from_slice, marker, &format!("{name} from bytes {line}"));
    }
}

#[test]
fn reading_a_value_that_is_not_an_object_names_its_kind_only() {
    assert_errors_hold_no_text::<AssistantLine>("AssistantLine");
    assert_errors_hold_no_text::<AssistantMessage>("AssistantMessage");
    assert_errors_hold_no_text::<StopDetails>("StopDetails");
    assert_errors_hold_no_text::<Usage>("Usage");
    assert_errors_hold_no_text::<OutputTokensDetails>("OutputTokensDetails");
    assert_errors_hold_no_text::<CacheCreation>("CacheCreation");
    assert_errors_hold_no_text::<ServerToolUse>("ServerToolUse");
    assert_errors_hold_no_text::<Iteration>("Iteration");
    assert_errors_hold_no_text::<UserLine>("UserLine");
    assert_errors_hold_no_text::<UserMessage>("UserMessage");
    assert_errors_hold_no_text::<Origin>("Origin");
    assert_errors_hold_no_text::<TitleLine>("TitleLine");
    assert_errors_hold_no_text::<LastPromptLine>("LastPromptLine");
    assert_errors_hold_no_text::<SystemLine>("SystemLine");
    assert_errors_hold_no_text::<AttachmentLine>("AttachmentLine");
    assert_errors_hold_no_text::<ForkedFrom>("ForkedFrom");
    assert_errors_hold_no_text::<ContinuedInLine>("ContinuedInLine");
    assert_errors_hold_no_text::<ForkContextLine>("ForkContextLine");
}

#[test]
fn a_string_line_fails_with_a_message_that_names_its_type_only() {
    let error = serde_json::from_str::<UserLine>(r#""secret canary 9e2c""#).expect_err("a string");
    assert_eq!(
        error.to_string(),
        "invalid type: string, expected a JSON object at line 1 column 20"
    );
    assert!(error.is_data());
}

#[test]
fn reading_from_a_reader_or_a_value_quotes_no_field() {
    // A record borrows each value from the line, which a reader or a `Value` cannot
    // lend, so the first value fails; that error must not quote it.
    let line = format!(r#"{{"cwd":"{CANARY}","type":"user"}}"#);
    let from_reader = serde_json::from_reader::<_, UserLine>(line.as_bytes()).expect_err("reader");
    assert_quiet(&from_reader, CANARY, "reader");
    let value: Value = serde_json::from_str(&line).expect("an object");
    let from_value = serde_json::from_value::<UserLine>(value).expect_err("value");
    assert_quiet(&from_value, CANARY, "value");
    let string = serde_json::from_value::<UserLine>(Value::from(CANARY)).expect_err("string");
    assert_quiet(&string, CANARY, "string value");
}
