//! Reading single assistant and user records from synthetic lines.

use aipdx_core::transcript::{AssistantLine, Checked, FieldTally, UserLine};

const ONE_MESSAGE: &[u8] = include_bytes!("fixtures/transcript/three-lines-one-message.jsonl");

/// A marker that stands for transcript text.
const CANARY: &str = "secret canary 9e2c";

fn read_assistant(text: &str) -> AssistantLine {
    serde_json::from_str(text).expect("an object")
}

fn output_tokens(line: &AssistantLine) -> Option<u64> {
    line.message.as_ref()?.usage.as_ref()?.output_tokens
}

/// An assistant line with the given fields in its message.
fn assistant_with(message_fields: &str) -> AssistantLine {
    read_assistant(&format!(
        r#"{{"type":"assistant","message":{{"id":"msg_TEST0099",{message_fields}}}}}"#
    ))
}

#[test]
fn three_lines_of_one_message_share_the_id_and_only_the_last_is_final() {
    let lines: Vec<AssistantLine> = ONE_MESSAGE
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .map(|line| serde_json::from_slice(line).expect("an object"))
        .collect();
    assert_eq!(lines.len(), 3);
    for line in &lines {
        let message = line.message.as_ref().expect("message");
        assert_eq!(message.id.as_deref(), Some("msg_TEST0001"));
        assert_eq!(line.request_id.as_deref(), Some("req_TEST0001"));
        let usage = message.usage.as_ref().expect("usage");
        assert_eq!(usage.input_tokens, Some(3));
        assert_eq!(usage.cache_read_input_tokens, Some(2000));
        let written = usage.cache_creation.as_ref().expect("cache creation");
        assert_eq!(written.ephemeral_5m_input_tokens, Some(0));
        assert_eq!(written.ephemeral_1h_input_tokens, Some(100));
        assert_eq!(usage.service_tier.as_deref(), Some("standard"));
        assert_eq!(line.field_tally(), FieldTally::default());
    }
    let finals: Vec<_> = lines.iter().map(AssistantLine::is_final).collect();
    assert_eq!(finals, [false, false, true]);
    let outputs: Vec<_> = lines.iter().map(output_tokens).collect();
    assert_eq!(outputs, [Some(1), Some(8), Some(412)]);
    let indexes: Vec<_> = lines.iter().map(|line| line.api_block_index).collect();
    assert_eq!(indexes, [Some(0), Some(1), Some(2)]);
    let last = lines[2]
        .message
        .as_ref()
        .and_then(|m| m.usage.as_ref())
        .expect("usage");
    let details = last.output_tokens_details.as_ref().expect("details");
    assert_eq!(details.thinking_tokens, Some(300));
    assert_eq!(last.iterations.as_ref().map(|list| list.len()), Some(1));
}

#[test]
fn the_iteration_list_of_a_usage_shows_no_text() {
    let line = assistant_with(&format!(
        r#""usage":{{"iterations":[{{"type":"{CANARY}","model":"{CANARY}","note":"{CANARY}"}}]}}"#
    ));
    let message = line.message.as_ref().expect("message");
    let usage = message.usage.as_ref().expect("usage");
    let iterations = usage.iterations.as_ref().expect("iterations");
    assert_eq!((iterations.len(), iterations.is_empty()), (1, false));
    let outputs = [
        format!("{line:?}"),
        format!("{line:#?}"),
        format!("{message:?}"),
        format!("{usage:?}"),
        format!("{usage:#?}"),
        format!("{iterations:?}"),
        format!("{iterations:#?}"),
        format!("{:?}", iterations.items()),
        format!("{:#?}", iterations.items()),
    ];
    for output in &outputs {
        assert!(!output.contains(CANARY), "leaked: {output}");
    }
}

#[test]
fn an_empty_iteration_list_does_not_make_a_line_final() {
    let usage = |fields: &str| format!(r#""stop_reason":null,"usage":{{{fields}}}"#);
    assert!(!assistant_with(&usage(r#""output_tokens":3,"iterations":[]"#)).is_final());
    assert!(!assistant_with(&usage(r#""output_tokens":3,"iterations":null"#)).is_final());
    assert!(!assistant_with(&usage(r#""output_tokens":3"#)).is_final());
    assert!(assistant_with(&usage(r#""iterations":[{"type":"message"}]"#)).is_final());
    assert!(assistant_with(&usage(r#""output_tokens_details":{"thinking_tokens":0}"#)).is_final());
    assert!(assistant_with(r#""stop_reason":"end_turn""#).is_final());
    assert!(!assistant_with(r#""stop_reason":null"#).is_final());
}

#[test]
fn a_final_marker_of_another_type_does_not_make_a_line_final() {
    let mismatched = FieldTally {
        unknown: 0,
        mismatched: 1,
    };
    for fields in [
        r#""stop_reason":5"#,
        r#""stop_reason":{"reason":"end_turn"}"#,
        r#""usage":{"output_tokens_details":5}"#,
        r#""usage":{"iterations":{"type":"message"}}"#,
    ] {
        let line = assistant_with(fields);
        assert!(!line.is_final(), "final: {fields}");
        assert_eq!(line.field_tally(), mismatched, "tally: {fields}");
    }
}

#[test]
fn unknown_keys_and_values_of_another_type_are_counted_where_they_occur() {
    let line = read_assistant(
        r#"{"type":"assistant","uuid":"u1","newTopLevel":1,"apiBlockIndex":"two",
            "message":{"id":7,"model":"m","newInMessage":{},
            "usage":{"output_tokens":5,"new_usage_key":[],"input_tokens":-1}}}"#,
    );
    assert_eq!(
        line.tally,
        FieldTally {
            unknown: 1,
            mismatched: 1
        }
    );
    let message = line.message.as_ref().expect("message");
    assert_eq!(
        message.tally,
        FieldTally {
            unknown: 1,
            mismatched: 1
        }
    );
    let usage = message.usage.as_ref().expect("usage");
    assert_eq!(
        usage.tally,
        FieldTally {
            unknown: 1,
            mismatched: 1
        }
    );
    assert_eq!(
        line.field_tally(),
        FieldTally {
            unknown: 3,
            mismatched: 3
        }
    );
    // Everything else on the line is still read.
    assert_eq!(line.uuid.as_deref(), Some("u1"));
    assert_eq!(message.model.as_deref(), Some("m"));
    assert_eq!(usage.output_tokens, Some(5));
    assert_eq!(
        (
            line.api_block_index,
            message.id.as_ref(),
            usage.input_tokens
        ),
        (None, None, None)
    );
}

#[test]
fn a_repeated_key_keeps_its_last_value_and_null_is_absent() {
    let line: UserLine = serde_json::from_str(
        r#"{"type":"user","uuid":"first","uuid":"second","parentUuid":null,"isMeta":null}"#,
    )
    .expect("an object");
    assert_eq!(line.uuid.as_deref(), Some("second"));
    assert_eq!((line.parent_uuid.as_ref(), line.is_meta), (None, None));
    assert_eq!(line.field_tally(), FieldTally::default());
}

#[test]
fn a_line_that_is_not_an_object_fails_and_a_nested_one_is_dropped() {
    assert!(serde_json::from_str::<UserLine>(r#"["user"]"#).is_err());
    let line: UserLine =
        serde_json::from_str(r#"{"type":"user","message":"text","origin":[1]}"#).expect("object");
    assert!(line.message.is_none());
    // The origin decides whether a line is a typed prompt, so it keeps the mismatch.
    assert!(matches!(line.origin, Some(Checked::Mismatched)));
    assert_eq!(
        line.field_tally(),
        FieldTally {
            unknown: 0,
            mismatched: 2
        }
    );
}

#[test]
fn debug_output_of_a_record_holds_no_transcript_text() {
    let text = r#"{"type":"user","cwd":"@","gitBranch":"@","uuid":"@","futureKey":"@",
        "message":{"role":"user","content":"@"},"toolUseResult":{"stdout":"@"},
        "origin":{"kind":"@"},"promptSource":"@"}"#
        .replace('@', CANARY);
    let line: UserLine = serde_json::from_str(&text).expect("an object");
    let content = line
        .message
        .as_ref()
        .and_then(|m| m.content.as_ref())
        .expect("content");
    assert!(content.expose().get().contains(CANARY));
    let outputs = [
        format!("{line:?}"),
        format!("{line:#?}"),
        format!("{:?}", line.message),
        format!("{:?}", line.origin),
        format!("{content:?}"),
        format!("{:?}", line.tool_use_result),
        format!("{:?}", line.cwd),
        format!("{:?}", line.git_branch),
    ];
    for output in &outputs {
        assert!(!output.contains(CANARY), "leaked: {output}");
    }
}
