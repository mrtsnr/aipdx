//! Content blocks: the keys that each block type ignores, and the text of a text
//! block found in place. The fixtures are synthetic.

use serde_json::value::RawValue;

use super::{
    Block, ImageBlock, TextBlock, ThinkingBlock, ToolResultBlock, ToolUseBlock, text_block_text,
};
use crate::testutil::random::{ODD_ITEMS, SplitMix64, random_item};
use crate::transcript::lossy_string;

/// Random list items held to the reading of a block.
const RANDOM_CASES: u64 = 2000;
/// The size the random texts are made around.
const TEXT_SIZE: usize = 4096;

#[test]
fn each_block_type_ignores_exactly_its_known_keys() {
    let lists = [
        TextBlock::IGNORED_KEYS,
        ThinkingBlock::IGNORED_KEYS,
        ToolUseBlock::IGNORED_KEYS,
        ToolResultBlock::IGNORED_KEYS,
        ImageBlock::IGNORED_KEYS,
    ];
    let expected: [&[&str]; 5] = [
        &["type", "citations"],
        &["type", "signature"],
        &["type", "caller"],
        &["type"],
        &["type"],
    ];
    assert_eq!(lists, expected);
}

/// The text of `item` as [`Block::parse`] reads it.
fn parsed_text(item: &RawValue) -> Option<String> {
    match Block::parse(item) {
        Block::Text(block) => block.text.map(|text| text.into_inner()),
        _ => None,
    }
}

#[test]
fn text_block_text_finds_what_block_parse_reads() {
    for seed in 0..RANDOM_CASES {
        let mut rng = SplitMix64::new(seed);
        let item = RawValue::from_string(random_item(&mut rng, TEXT_SIZE)).expect("JSON");
        let found = text_block_text(&item).map(|text| lossy_string(text).expect("a string"));
        assert!(found == parsed_text(&item), "seed {seed}");
    }
    for (index, json) in ODD_ITEMS.iter().enumerate() {
        let item = RawValue::from_string((*json).to_owned()).expect("JSON");
        let found = text_block_text(&item).map(|text| lossy_string(text).expect("a string"));
        assert!(found == parsed_text(&item), "odd item {index}");
    }
}

#[test]
fn the_last_text_of_a_text_block_counts() {
    let cases = [
        (r#"{"type":"text","text":"a","text":"b"}"#, Some("b")),
        (r#"{"type":"text","text":"a","text":null}"#, None),
        (r#"{"type":"text","text":null,"text":"b"}"#, Some("b")),
        (r#"{"type":"text","text":"a","text":5}"#, None),
        (r#"{"type":"image","type":"text","text":"a"}"#, Some("a")),
        (r#"{"type":"text","type":"image","text":"a"}"#, None),
        (r#"{"type":"text","t\u0065xt":"a"}"#, Some("a")),
        (r#"{"type":"text","\udc00":0,"text":"a"}"#, None),
    ];
    for (json, expected) in cases {
        let item = RawValue::from_string(json.to_owned()).expect("JSON");
        let found = text_block_text(&item).map(|text| lossy_string(text).expect("a string"));
        assert_eq!(found.as_deref(), expected, "{json}");
        assert_eq!(parsed_text(&item).as_deref(), expected, "{json}");
    }
}

#[test]
fn only_the_text_key_holds_the_text_of_a_text_block() {
    let cases = [
        (r#"{"type":"text","text":"a","texts":"b"}"#, Some("a")),
        (
            r#"{"type":"text","texts":"b","text":"a","text2":"c"}"#,
            Some("a"),
        ),
        (r#"{"type":"text","texts":"b"}"#, None),
        (r#"{"type":"text","text2":"b"}"#, None),
        (r#"{"type":"text","text_x":"b"}"#, None),
        (r#"{"type":"text","text":true}"#, None),
        (r#"{"type":"text","text":{"text":"b"}}"#, None),
        (r#"{"type":"text","text":["b"]}"#, None),
    ];
    for (json, expected) in cases {
        let item = RawValue::from_string(json.to_owned()).expect("JSON");
        let found = text_block_text(&item).map(|text| lossy_string(text).expect("a string"));
        assert_eq!(found.as_deref(), expected, "{json}");
        assert_eq!(parsed_text(&item).as_deref(), expected, "{json}");
    }
}
