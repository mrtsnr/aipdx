//! Unknown types and keys, damaged lines and unusual line framing.

mod common;

use aipdx_core::issue::{IssueCategory, IssueCode};
use aipdx_core::transcript::{
    Checked, FIRST_LINE, Lines, ParseCounters, Record, TitleKind, UserLine, parse_line,
};

use common::{Outcome, parse_buffer};

const UNKNOWN: &[u8] = include_bytes!("fixtures/transcript/unknown-type-and-fields.jsonl");
const DAMAGED: &[u8] = include_bytes!("fixtures/transcript/damaged-lines.jsonl");
const ONE_MESSAGE: &[u8] = include_bytes!("fixtures/transcript/three-lines-one-message.jsonl");

const BYTE_ORDER_MARK: &[u8] = b"\xEF\xBB\xBF";
const VALID_LINE: &str = r#"{"type":"ai-title","sessionId":"s","aiTitle":"t"}"#;
/// A line longer than any seen in real transcripts.
const LONG_TEXT_LEN: usize = 3 * 1024 * 1024;

fn issue_kind(outcome: &Outcome) -> Option<(IssueCategory, IssueCode)> {
    outcome
        .as_ref()
        .err()
        .map(|issue| (issue.category, issue.code))
}

#[test]
fn unknown_types_and_keys_are_counted_without_failing() {
    let pass = parse_buffer(UNKNOWN);
    let expected = ParseCounters {
        read: 3,
        unread: 1,
        unknown_types: 2,
        unknown_fields: 2,
        mismatched_fields: 1,
        ..ParseCounters::default()
    };
    assert_eq!(pass.counters, expected);
    let records = pass.records();
    let Record::Assistant(assistant) = records[1] else {
        panic!("expected an assistant line, got {:?}", records[1]);
    };
    // One unknown key at the top level, one in the usage object.
    assert_eq!(assistant.tally.unknown, 1);
    assert_eq!(assistant.field_tally().unknown, 2);
    assert!(assistant.is_final());
    let Record::User(user) = records[2] else {
        panic!("expected a user line, got {:?}", records[2]);
    };
    assert_eq!(
        user.is_meta,
        Some(Checked::Mismatched),
        "a flag of the wrong type is not taken for a missing one"
    );
    assert_eq!(
        user.uuid.as_deref(),
        Some("00000000-0000-4000-8000-000000000032")
    );
    assert!(matches!(records[0], Record::Unknown));
    assert!(matches!(records[3], Record::Unknown));
    assert!(matches!(records[4], Record::Attachment(_)));
    assert!(matches!(records[5], Record::Unread("mode")));
}

#[test]
fn damaged_lines_become_issues_and_the_unterminated_line_is_left() {
    let pass = parse_buffer(DAMAGED);
    assert!(
        !DAMAGED.ends_with(b"\n"),
        "the fixture must end without a line feed"
    );
    let numbers: Vec<_> = pass.outcomes.iter().map(|(number, _)| *number).collect();
    assert_eq!(numbers, [1, 2, 3, 4, 5, 6, 7]);
    let outcome = |number: usize| &pass.outcomes[number - 1].1;
    assert!(matches!(outcome(1), Ok(Some(Record::User(_)))));
    assert!(matches!(outcome(2), Ok(None)));
    assert_eq!(
        issue_kind(outcome(3)),
        Some((IssueCategory::Syntax, IssueCode::InvalidJson))
    );
    assert_eq!(
        issue_kind(outcome(4)),
        Some((IssueCategory::Eof, IssueCode::TruncatedLine))
    );
    // Valid JSON that is not an object, and an object without a type.
    for number in [5, 6] {
        assert_eq!(
            issue_kind(outcome(number)),
            Some((IssueCategory::Data, IssueCode::UnexpectedValue))
        );
    }
    let lines: Vec<_> = pass
        .outcomes
        .iter()
        .filter_map(|(number, outcome)| outcome.as_ref().err().map(|issue| (*number, issue.line)))
        .collect();
    assert!(lines.iter().all(|(number, line)| number == line));
    assert!(matches!(
        outcome(7),
        Ok(Some(Record::Title(TitleKind::Ai, _)))
    ));
    assert_eq!(pass.counters.read, 2);
    assert_eq!(pass.counters.blank, 1);
    assert_eq!(pass.counters.issues, 4);
    let last_line_feed = DAMAGED
        .iter()
        .rposition(|byte| *byte == b'\n')
        .expect("line feed");
    assert_eq!(pass.consumed, last_line_feed + 1);
    assert_eq!(pass.unconsumed, DAMAGED.len() - pass.consumed);
}

#[test]
fn an_unterminated_line_is_read_once_its_line_feed_arrives() {
    let mut buffer = DAMAGED.to_vec();
    let start = parse_buffer(&buffer).consumed;
    buffer.extend_from_slice(b"1\"}\n");
    let mut lines = Lines::new(&buffer[start..], 8);
    let line = lines.next().expect("the completed line");
    assert_eq!(line.number, 8);
    assert!(matches!(
        parse_line(line.text, line.number),
        Ok(Some(Record::Title(TitleKind::Ai, _)))
    ));
    assert!(lines.next().is_none());
    assert_eq!(lines.unconsumed_len(), 0);
}

#[test]
fn a_byte_order_mark_is_skipped_at_the_start_of_the_file_only() {
    let mut buffer = BYTE_ORDER_MARK.to_vec();
    buffer.extend_from_slice(format!("{VALID_LINE}\n").as_bytes());
    let pass = parse_buffer(&buffer);
    assert_eq!(pass.counters.read, 1);
    assert_eq!(pass.counters.issues, 0);

    // In a later line, or in a buffer that does not start the file, it is damage.
    buffer.extend_from_slice(BYTE_ORDER_MARK);
    buffer.extend_from_slice(format!("{VALID_LINE}\n").as_bytes());
    let pass = parse_buffer(&buffer);
    assert_eq!(
        issue_kind(&pass.outcomes[1].1).map(|(category, _)| category),
        Some(IssueCategory::Syntax)
    );
    let mut later = BYTE_ORDER_MARK.to_vec();
    later.extend_from_slice(format!("{VALID_LINE}\n").as_bytes());
    let line = Lines::new(&later, FIRST_LINE + 1).next().expect("line");
    assert!(parse_line(line.text, line.number).is_err());
}

#[test]
fn carriage_returns_before_line_feeds_change_nothing() {
    let crlf: Vec<u8> = ONE_MESSAGE
        .iter()
        .flat_map(|byte| match byte {
            b'\n' => b"\r\n".to_vec(),
            other => vec![*other],
        })
        .collect();
    let plain = parse_buffer(ONE_MESSAGE);
    let windows = parse_buffer(&crlf);
    assert_eq!(windows.counters, plain.counters);
    assert_eq!(windows.counters.read, 3);
    let finals = |pass: &common::Pass| -> Vec<bool> {
        pass.records()
            .iter()
            .map(|record| matches!(record, Record::Assistant(line) if line.is_final()))
            .collect()
    };
    assert_eq!(finals(&windows), finals(&plain));
    // A carriage return alone is a blank line.
    assert!(matches!(parse_line(b"\r", FIRST_LINE), Ok(None)));
}

#[test]
fn when_the_type_key_repeats_its_last_value_picks_the_record() {
    let kind = |line: &str| match parse_line(line.as_bytes(), FIRST_LINE) {
        Ok(Some(Record::Assistant(_))) => "assistant",
        Ok(Some(Record::User(_))) => "user",
        Ok(Some(Record::Title(..))) => "title",
        Ok(Some(Record::Unknown)) => "unknown",
        other => panic!("unexpected outcome {other:?}"),
    };
    let cases = [
        (
            r#"{"type":"user","type":"assistant","message":{"id":"m"}}"#,
            "assistant",
        ),
        (
            r#"{"type":"assistant","message":{"id":"m"},"type":"user"}"#,
            "user",
        ),
        (
            r#"{"type":"future-thing","aiTitle":"t","type":"ai-title"}"#,
            "title",
        ),
        (r#"{"type":"ai-title","type":"future-thing"}"#, "unknown"),
    ];
    for (line, expected) in cases {
        assert_eq!(kind(line), expected, "{line}");
    }
}

#[test]
fn a_line_that_is_not_utf8_is_an_issue_whatever_its_type() {
    for kind in [
        "user",
        "assistant",
        "ai-title",
        "system",
        "api-request",
        "future-thing",
    ] {
        let mut line = format!(r#"{{"type":"{kind}","cwd":""#).into_bytes();
        let column = u64::try_from(line.len() + 1).expect("fits");
        line.extend_from_slice(b"\xFF\"}");
        let issue = parse_line(&line, FIRST_LINE).expect_err(kind);
        assert_eq!(
            (issue.category, issue.code, issue.column),
            (IssueCategory::Syntax, IssueCode::InvalidJson, column),
            "{kind}"
        );
    }
}

#[test]
fn only_json_white_space_makes_a_blank_line() {
    for blank in [&b""[..], b" ", b"\t \r", b"  \t\t"] {
        assert!(matches!(parse_line(blank, FIRST_LINE), Ok(None)));
    }
    // A form feed or a vertical tab is not white space to JSON.
    for damaged in [&b"\x0C"[..], b" \x0C ", b"\x0B"] {
        assert_eq!(
            issue_kind(&parse_line(damaged, FIRST_LINE)),
            Some((IssueCategory::Syntax, IssueCode::InvalidJson))
        );
    }
}

#[test]
fn a_line_of_several_megabytes_is_read_whole() {
    let text = "a".repeat(LONG_TEXT_LEN);
    let line = format!(
        r#"{{"type":"user","message":{{"role":"user","content":"{text}"}},"toolUseResult":"{text}","uuid":"u1"}}"#
    );
    let buffer = format!("{line}\n{VALID_LINE}\n");
    let pass = parse_buffer(buffer.as_bytes());
    assert_eq!(pass.counters.read, 2);
    let records = pass.records();
    let Record::User(user) = records[0] else {
        panic!("expected a user line, got {:?}", records[0]);
    };
    let user: &UserLine = user;
    let content = user
        .message
        .as_ref()
        .and_then(|m| m.content.as_ref())
        .expect("content");
    assert_eq!(content.expose().get().len(), LONG_TEXT_LEN + 2);
    let result = user.tool_use_result.as_ref().expect("tool result");
    assert_eq!(result.expose().get().len(), LONG_TEXT_LEN + 2);
    assert_eq!(user.uuid.as_deref(), Some("u1"));
}
