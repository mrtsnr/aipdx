//! A content list is read up to its first 4096 items; the items after them are only
//! counted. The expected numbers are written out by hand, so that a change of the
//! limit fails the tests.

use aipdx_core::issue::{IssueCategory, IssueCode, ParseIssue};
use aipdx_core::sensitive::Sensitive;
use aipdx_core::transcript::{Block, Content, ParseCounters, Record, UserLine, parse_line};
use serde_json::value::RawValue;

/// A block of a type that this version does not read; it does not rule a prompt out.
const OTHER_BLOCK: &str = r#"{"type":"other-kind"}"#;
const TEXT_BLOCK: &str = r#"{"type":"text","text":"Hello"}"#;
const RESULT_BLOCK: &str = r#"{"type":"tool_result","tool_use_id":"t","content":"ok"}"#;

/// `count` copies of `item`, separated by commas.
fn repeated(item: &str, count: usize) -> String {
    vec![item; count].join(",")
}

/// `count` text blocks whose texts are their places in the list.
fn numbered_text_blocks(count: usize) -> String {
    (0..count)
        .map(|index| format!(r#"{{"type":"text","text":"{index}"}}"#))
        .collect::<Vec<_>>()
        .join(",")
}

fn user_line(content: &str) -> String {
    format!(r#"{{"type":"user","message":{{"role":"user","content":{content}}}}}"#)
}

fn parse_user(content: &str) -> UserLine {
    match parse_line(user_line(content).as_bytes(), 1) {
        Ok(Some(Record::User(line))) => *line,
        other => panic!("not a user line: {:?}", other.map(|_| ())),
    }
}

/// The blocks and the number of skipped items of a content list.
fn blocks_of(list: &str) -> (Vec<Block>, u64) {
    let raw = RawValue::from_string(list.to_owned()).expect("JSON");
    match Content::parse(&raw) {
        Some(Content::Blocks { blocks, dropped }) => (blocks, dropped),
        other => panic!("expected blocks, got {other:?}"),
    }
}

fn block_text(block: &Block) -> Option<&str> {
    match block {
        Block::Text(text) => text.text.as_ref().map(|text| text.expose().as_str()),
        _ => None,
    }
}

#[test]
fn a_content_list_keeps_its_first_4096_items_and_counts_the_rest() {
    for (items, kept, dropped) in [
        (0, 0, 0),
        (1, 1, 0),
        (4095, 4095, 0),
        (4096, 4096, 0),
        (4097, 4096, 1),
        (4098, 4096, 2),
        (10_000, 4096, 5904),
    ] {
        let (blocks, skipped) = blocks_of(&format!("[{}]", numbered_text_blocks(items)));
        assert_eq!((blocks.len(), skipped), (kept, dropped), "{items} items");
        for (index, block) in blocks.iter().enumerate() {
            assert_eq!(block_text(block), Some(index.to_string().as_str()));
        }
        let mut counters = ParseCounters::default();
        counters.add_blocks(&blocks, skipped);
        let expected = ParseCounters {
            dropped_blocks: dropped,
            ..ParseCounters::default()
        };
        assert_eq!(counters, expected, "{items} items");
    }
}

#[test]
fn skipped_items_are_counted_over_many_messages() {
    let mut counters = ParseCounters::default();
    for items in [4097, 4096, 3, 4100, 4095, 5000] {
        let (blocks, dropped) = blocks_of(&format!("[{}]", repeated("0", items)));
        counters.add_blocks(&blocks, dropped);
    }
    let expected = ParseCounters {
        invalid_blocks: 4096 + 4096 + 3 + 4096 + 4095 + 4096,
        dropped_blocks: 1 + 4 + 904,
        ..ParseCounters::default()
    };
    assert_eq!(counters, expected);
}

#[test]
fn items_after_the_limit_are_counted_as_skipped_only() {
    let tail = [
        OTHER_BLOCK,
        "5",
        "{}",
        r#"{"type":"text","text":5,"extra":1}"#,
    ]
    .join(",");
    let (blocks, dropped) = blocks_of(&format!("[{},{tail}]", repeated(TEXT_BLOCK, 4096)));
    assert_eq!((blocks.len(), dropped), (4096, 4));
    let mut counters = ParseCounters::default();
    counters.add_blocks(&blocks, dropped);
    let expected = ParseCounters {
        dropped_blocks: 4,
        ..ParseCounters::default()
    };
    assert_eq!(counters, expected);

    // The same items before the limit are read and counted as before.
    let (blocks, dropped) = blocks_of(&format!("[{tail},{}]", repeated(TEXT_BLOCK, 4092)));
    assert_eq!((blocks.len(), dropped), (4096, 0));
    let mut counters = ParseCounters::default();
    counters.add_blocks(&blocks, dropped);
    let expected = ParseCounters {
        unknown_fields: 1,
        mismatched_fields: 1,
        unknown_block_types: 1,
        invalid_blocks: 2,
        ..ParseCounters::default()
    };
    assert_eq!(counters, expected);
}

#[test]
fn a_damaged_item_after_the_limit_still_fails_the_line() {
    let zeros = repeated("0", 4999);
    let issue = |category, column, code| ParseIssue {
        category,
        line: 7,
        column,
        code,
    };
    let syntax = |column| issue(IssueCategory::Syntax, column, IssueCode::InvalidJson);
    let cases = [
        (user_line(&format!("[{zeros},tru]")), syntax(10_053)),
        (user_line(&format!("[{zeros},]")), syntax(10_050)),
        (user_line(&format!("[{zeros},01]")), syntax(10_051)),
        (user_line(&format!("[{zeros},\"\u{1}\"]")), syntax(10_050)),
        (
            format!(r#"{{"type":"user","message":{{"role":"user","content":[{zeros}"#),
            issue(IssueCategory::Eof, 10_048, IssueCode::TruncatedLine),
        ),
    ];
    for (line, expected) in cases {
        let outcome = parse_line(line.as_bytes(), 7).map(|_| ());
        assert_eq!(outcome, Err(expected));
    }
}

#[test]
fn content_that_is_no_list_still_has_no_blocks() {
    for value in ["12", "{}", "null", "true", r#"{"type":"text"}"#] {
        let raw = RawValue::from_string(value.to_owned()).expect("JSON");
        assert!(Content::parse(&raw).is_none(), "{value}");
    }
}

#[test]
fn deeply_nested_items_are_read_or_skipped_like_any_item() {
    let deep = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
    let zeros = repeated("0", 4096);
    for content in [format!("[{zeros},{deep}]"), format!("[{deep},{zeros}]")] {
        let line = parse_user(&content);
        let raw = line
            .message
            .as_ref()
            .and_then(|message| message.content.as_ref())
            .map(Sensitive::expose)
            .expect("content");
        let Some(Content::Blocks { blocks, dropped }) = Content::parse(raw) else {
            panic!("expected blocks");
        };
        assert_eq!((blocks.len(), dropped), (4096, 1));
        assert!(blocks.iter().all(|block| matches!(block, Block::Invalid)));
    }
}

#[test]
fn a_prompt_is_told_apart_by_the_items_read() {
    let cases = [
        // A tool result after the limit no longer rules the prompt out.
        (
            format!(
                "[{TEXT_BLOCK},{},{RESULT_BLOCK}]",
                repeated(OTHER_BLOCK, 4095)
            ),
            true,
        ),
        // At the last place read it does.
        (
            format!(
                "[{TEXT_BLOCK},{},{RESULT_BLOCK}]",
                repeated(OTHER_BLOCK, 4094)
            ),
            false,
        ),
        // A list item that is not a block after the limit does not either.
        (
            format!("[{TEXT_BLOCK},{},5]", repeated(OTHER_BLOCK, 4095)),
            true,
        ),
        // Text after the limit is no prompt text.
        (
            format!("[{},{TEXT_BLOCK}]", repeated(OTHER_BLOCK, 4096)),
            false,
        ),
        // Text at the last place read is.
        (
            format!("[{},{TEXT_BLOCK}]", repeated(OTHER_BLOCK, 4095)),
            true,
        ),
    ];
    for (index, (content, human)) in cases.iter().enumerate() {
        let line = parse_user(content);
        let prompt = line.prompt_text().map(|text| text.expose().clone());
        let expected = human.then(|| String::from("Hello"));
        assert_eq!(prompt, expected, "case {index}");
        assert_eq!(line.is_human_prompt(), *human, "case {index}");
    }
}
