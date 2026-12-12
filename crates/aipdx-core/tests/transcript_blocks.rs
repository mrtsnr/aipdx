//! Reading message content blocks and telling a person's prompt apart.

mod common;

use aipdx_core::sensitive::Sensitive;
use aipdx_core::transcript::{
    AssistantLine, Block, Content, FieldTally, ParseCounters, Record, UserLine,
};
use serde_json::value::RawValue;

use common::parse_buffer;

const ONE_MESSAGE: &[u8] = include_bytes!("fixtures/transcript/three-lines-one-message.jsonl");
const USER_VARIANTS: &[u8] = include_bytes!("fixtures/transcript/user-content-variants.jsonl");
const UNKNOWN: &[u8] = include_bytes!("fixtures/transcript/unknown-type-and-fields.jsonl");

/// A marker that stands for transcript text.
const CANARY: &str = "secret canary 0d5e";

/// The shape of a content value, for comparing.
#[derive(Debug, PartialEq, Eq)]
enum Shape {
    Text,
    Blocks(Vec<&'static str>),
}

fn block_name(block: &Block) -> &'static str {
    match block {
        Block::Text(_) => "text",
        Block::Thinking(_) => "thinking",
        Block::ToolUse(_) => "tool_use",
        Block::ToolResult(_) => "tool_result",
        Block::Image(_) => "image",
        Block::Unknown => "unknown",
        Block::Invalid => "invalid",
    }
}

fn shape(content: &Content) -> Shape {
    match content {
        Content::Text(_) => Shape::Text,
        Content::Blocks { blocks, .. } => Shape::Blocks(blocks.iter().map(block_name).collect()),
    }
}

fn assistant_content(line: &AssistantLine) -> Content {
    let raw = line
        .message
        .as_ref()
        .and_then(|m| m.content.as_ref())
        .expect("content");
    Content::parse(raw.expose()).expect("a string or a list")
}

fn user_content(line: &UserLine) -> Content {
    let raw = line
        .message
        .as_ref()
        .and_then(|m| m.content.as_ref())
        .expect("content");
    Content::parse(raw.expose()).expect("a string or a list")
}

fn users(buffer: &[u8]) -> Vec<UserLine> {
    parse_buffer(buffer)
        .outcomes
        .into_iter()
        .filter_map(|(_, outcome)| match outcome {
            Ok(Some(Record::User(line))) => Some(*line),
            _ => None,
        })
        .collect()
}

#[test]
fn the_lines_of_one_message_hold_thinking_text_and_a_tool_call() {
    let pass = parse_buffer(ONE_MESSAGE);
    assert_eq!((pass.consumed, pass.unconsumed), (ONE_MESSAGE.len(), 0));
    let contents: Vec<_> = pass
        .records()
        .into_iter()
        .map(|record| match record {
            Record::Assistant(line) => assistant_content(line),
            other => panic!("expected an assistant line, got {other:?}"),
        })
        .collect();
    let shapes: Vec<_> = contents.iter().map(shape).collect();
    let expected = ["thinking", "text", "tool_use"].map(|name| Shape::Blocks(vec![name]));
    assert_eq!(shapes, expected);
    let Content::Blocks { blocks, .. } = &contents[2] else {
        panic!("expected blocks");
    };
    let Block::ToolUse(call) = &blocks[0] else {
        panic!("expected a tool call");
    };
    assert_eq!(call.id.as_deref(), Some("toolu_TEST0001"));
    assert_eq!(call.name.as_deref(), Some("Read"));
    assert!(
        call.input
            .as_ref()
            .expect("input")
            .expose()
            .get()
            .starts_with('{')
    );
    let Content::Blocks { blocks: first, .. } = &contents[0] else {
        panic!("expected blocks");
    };
    let Block::Thinking(thinking) = &first[0] else {
        panic!("expected thinking");
    };
    assert_eq!(
        thinking
            .thinking
            .as_ref()
            .map(|text| text.expose().as_str()),
        Some("")
    );
}

#[test]
fn user_content_variants_and_human_prompts() {
    let lines = users(USER_VARIANTS);
    let shapes: Vec<_> = lines
        .iter()
        .map(|line| shape(&user_content(line)))
        .collect();
    let tool_result = || Shape::Blocks(vec!["tool_result"]);
    let expected = [
        Shape::Text,
        Shape::Blocks(vec!["text"]),
        Shape::Blocks(vec!["image", "text"]),
        Shape::Text,
        Shape::Text,
        tool_result(),
        tool_result(),
        tool_result(),
        Shape::Text,
        Shape::Text,
        Shape::Text,
    ];
    assert_eq!(shapes, expected);
    let human: Vec<_> = lines.iter().map(|line| line.is_human_prompt()).collect();
    // Plain text, a text block, an image with text and a slash command are typed by
    // a person; meta text, tool results, task notices and command output are not.
    let expected_human = [
        true, true, true, false, true, false, false, false, false, false, true,
    ];
    assert_eq!(human, expected_human);
    let result_starts: Vec<_> = lines[5..8]
        .iter()
        .map(|line| {
            let raw = line.tool_use_result.as_ref().expect("tool result");
            raw.expose().get().chars().next()
        })
        .collect();
    assert_eq!(result_starts, [Some('"'), Some('{'), Some('[')]);
    assert_eq!(
        lines[2].prompt_text().map(|text| text.expose().clone()),
        Some(String::from("What is in this picture?"))
    );
    assert!(lines[5].prompt_text().is_none());
}

/// A user line with plain prompt text and the given extra top-level fields.
fn typed_prompt_with(fields: &str) -> UserLine {
    serde_json::from_str(&format!(
        r#"{{"type":"user","message":{{"role":"user","content":"Hello"}}{fields}}}"#
    ))
    .expect("an object")
}

#[test]
fn a_flag_or_origin_of_another_type_does_not_make_a_typed_prompt() {
    for fields in [
        "",
        r#","isMeta":false"#,
        r#","isSidechain":false"#,
        r#","origin":{"kind":"human"}"#,
    ] {
        assert!(typed_prompt_with(fields).is_human_prompt(), "{fields}");
    }
    for fields in [
        r#","isMeta":"true""#,
        r#","isMeta":0"#,
        r#","isSidechain":"true""#,
        r#","origin":"peer""#,
        r#","origin":["human"]"#,
        r#","origin":{"kind":5}"#,
    ] {
        let line = typed_prompt_with(fields);
        assert!(!line.is_human_prompt(), "{fields}");
        assert_eq!(line.field_tally().mismatched, 1, "{fields}");
    }
}

#[test]
fn each_typed_prompt_condition_rules_a_line_out_on_its_own() {
    assert!(typed_prompt_with("").is_human_prompt());
    for fields in [
        r#","isMeta":true"#,
        r#","isSidechain":true"#,
        r#","toolUseResult":"ok""#,
        r#","origin":{"kind":"peer"}"#,
        r#","origin":{"kind":"task-notification"}"#,
        r#","origin":{}"#,
    ] {
        assert!(!typed_prompt_with(fields).is_human_prompt(), "{fields}");
    }
    let with_content = |content: &str| -> UserLine {
        serde_json::from_str(&format!(
            r#"{{"type":"user","message":{{"role":"user","content":{content}}}}}"#
        ))
        .expect("an object")
    };
    // A tool result in the list rules the line out without a toolUseResult key.
    let result_list = with_content(
        r#"[{"type":"text","text":"Hello"},{"type":"tool_result","tool_use_id":"t","content":"ok"}]"#,
    );
    assert!(result_list.prompt_text().is_none());
    assert!(!result_list.is_human_prompt());
    // Each text that Claude Code writes is ruled out by its start alone.
    for prefix in [
        "<local-command-stdout>",
        "<local-command-caveat>",
        "<bash-stdout>",
        "<bash-stderr>",
        "<command-message>",
        "<task-notification>",
    ] {
        let line = with_content(&format!(r#"" {prefix}text""#));
        assert!(!line.is_human_prompt(), "{prefix}");
    }
}

#[test]
fn a_compaction_summary_is_not_a_typed_prompt() {
    let list = r#"[{"type":"text","text":"Hello"}]"#;
    for content in [r#""Hello""#, list] {
        let with_flag = |flag: &str| -> UserLine {
            serde_json::from_str(&format!(
                r#"{{"type":"user","message":{{"role":"user","content":{content}}}{flag}}}"#
            ))
            .expect("an object")
        };
        let summary = with_flag(r#","isCompactSummary":true"#);
        assert!(summary.prompt_text().is_some(), "{content}");
        assert!(!summary.is_human_prompt(), "{content}");
        for flag in [
            "",
            r#","isCompactSummary":false"#,
            r#","isCompactSummary":null"#,
        ] {
            assert!(with_flag(flag).is_human_prompt(), "{content}{flag}");
        }
        for value in [r#""true""#, "1", "{}", "[true]"] {
            let flag = format!(r#","isCompactSummary":{value}"#);
            let line = with_flag(&flag);
            assert!(!line.is_human_prompt(), "{content}{flag}");
            assert_eq!(line.field_tally().mismatched, 1, "{content}{flag}");
        }
    }
}

#[test]
fn the_marker_of_an_interrupted_request_is_not_a_typed_prompt() {
    let cases = [
        ("[Request interrupted by user]", false),
        ("[Request interrupted by user for tool use]", false),
        (" \n[Request interrupted by user]", false),
        ("Why did [Request interrupted by user] show up?", true),
        ("[request interrupted by user]", true),
        ("[Request interrupted by used car]", true),
        ("[Request interrupted]", true),
    ];
    for (text, typed) in cases {
        let text = serde_json::to_string(text).expect("a string");
        for content in [
            text.clone(),
            format!(r#"[{{"type":"text","text":{text}}}]"#),
        ] {
            let line = user_with_content(&content);
            assert!(line.prompt_text().is_some(), "{content}");
            assert_eq!(line.is_human_prompt(), typed, "{content}");
        }
    }
}

#[test]
fn prompt_text_of_white_space_only_is_not_a_typed_prompt() {
    for content in [
        r#""""#,
        r#"" \n\t ""#,
        r#"[{"type":"text","text":""}]"#,
        r#"[{"type":"image","source":{}},{"type":"text","text":"  "}]"#,
    ] {
        let line: UserLine = serde_json::from_str(&format!(
            r#"{{"type":"user","message":{{"role":"user","content":{content}}}}}"#
        ))
        .expect("an object");
        assert!(line.prompt_text().is_some(), "{content}");
        assert!(!line.is_human_prompt(), "{content}");
    }
}

/// A user line with the given message content.
fn user_with_content(content: &str) -> UserLine {
    serde_json::from_str(&format!(
        r#"{{"type":"user","message":{{"role":"user","content":{content}}}}}"#
    ))
    .expect("an object")
}

#[test]
fn a_content_list_item_that_is_not_a_block_rules_a_typed_prompt_out() {
    let text = r#"{"type":"text","text":"Hello"}"#;
    for content in [
        format!("[5,{text}]"),
        format!("[null,{text}]"),
        format!(r#"[{{"tool_use_id":"t"}},{text}]"#),
        format!(r#"[{{"type":"tool_result","type":5}},{text}]"#),
        format!(r#"[{{"type":5,"type":"tool_result"}},{text}]"#),
    ] {
        let line = user_with_content(&content);
        assert!(line.prompt_text().is_none(), "{content}");
        assert!(!line.is_human_prompt(), "{content}");
        let Content::Blocks { blocks, dropped } = user_content(&line) else {
            panic!("expected blocks: {content}");
        };
        let mut counters = ParseCounters::default();
        counters.add_blocks(&blocks, dropped);
        assert_eq!(counters.invalid_blocks, 1, "{content}");
    }
    let image = r#"{"type":"image","source":{"type":"base64"}}"#;
    for content in [
        String::from(r#""Hello""#),
        format!("[{text}]"),
        format!("[{image},{text}]"),
        format!(r#"[{{"type":"text","text":5}},{text}]"#),
        format!(r#"[{{"type":"document"}},{text}]"#),
    ] {
        let line = user_with_content(&content);
        let prompt = line.prompt_text().map(|text| text.expose().clone());
        assert_eq!(prompt.as_deref(), Some("Hello"), "{content}");
        assert!(line.is_human_prompt(), "{content}");
    }
    let result = r#"{"type":"tool_result","tool_use_id":"t","content":"ok"}"#;
    assert!(!user_with_content(&format!("[{text},{result}]")).is_human_prompt());
}

#[test]
fn unknown_and_invalid_blocks_are_counted() {
    let mut pass = parse_buffer(UNKNOWN);
    let records = pass.records();
    let Record::Assistant(line) = records[1] else {
        panic!("expected an assistant line, got {:?}", records[1]);
    };
    let Content::Blocks { blocks, dropped } = assistant_content(line) else {
        panic!("expected blocks");
    };
    let names: Vec<_> = blocks.iter().map(block_name).collect();
    assert_eq!(names, ["unknown", "text"]);
    let before = pass.counters.clone();
    pass.counters.add_blocks(&blocks, dropped);
    assert_eq!(pass.counters.unknown_block_types, 1);
    assert_eq!(pass.counters.unknown_fields, before.unknown_fields);

    let raw = RawValue::from_string(String::from(
        r#"[1,{"text":"no type"},{"type":"text","text":"x","extra":1},{"type":"tool_use","id":5},{"type":"two words"}]"#,
    ))
    .expect("valid JSON");
    let Some(Content::Blocks {
        blocks: odd,
        dropped,
    }) = Content::parse(&raw)
    else {
        panic!("expected blocks");
    };
    let names: Vec<_> = odd.iter().map(block_name).collect();
    assert_eq!(names, ["invalid", "invalid", "text", "tool_use", "unknown"]);
    pass.counters.add_blocks(&odd, dropped);
    assert_eq!(pass.counters.invalid_blocks, 2);
    assert_eq!(pass.counters.unknown_block_types, 2);
    assert_eq!(pass.counters.unknown_fields, before.unknown_fields + 1);
    assert_eq!(
        pass.counters.mismatched_fields,
        before.mismatched_fields + 1
    );
    let number = RawValue::from_string(String::from("12")).expect("valid JSON");
    assert!(Content::parse(&number).is_none());
}

/// One block of each type with every key that it reads or ignores.
const FULL_BLOCKS: [&str; 5] = [
    r#"{"type":"text","text":"T","citations":[{"type":"char_location"}]}"#,
    r#"{"type":"thinking","thinking":"H","signature":"S"}"#,
    r#"{"type":"tool_use","id":"call","name":"N","input":{"k":1},"caller":{"type":"direct"}}"#,
    r#"{"type":"tool_result","tool_use_id":"answer","content":"C","is_error":true}"#,
    r#"{"type":"image","source":{"type":"base64"}}"#,
];

fn parse_block(json: &str) -> Block {
    let raw = RawValue::from_string(json.to_owned()).expect("valid JSON");
    Block::parse(&raw)
}

fn raw_text(raw: Option<&Sensitive<Box<RawValue>>>) -> Option<&str> {
    raw.map(|raw| raw.expose().get())
}

fn plain_text(text: Option<&Sensitive<String>>) -> Option<&str> {
    text.map(|text| text.expose().as_str())
}

#[test]
fn each_block_type_reads_every_field_and_ignores_its_known_keys_by_name() {
    let blocks = FULL_BLOCKS.map(parse_block);
    let names: Vec<_> = blocks.iter().map(block_name).collect();
    assert_eq!(
        names,
        ["text", "thinking", "tool_use", "tool_result", "image"]
    );
    let unknown_only = FieldTally {
        unknown: 1,
        mismatched: 0,
    };
    for (json, block) in FULL_BLOCKS.iter().zip(&blocks) {
        assert_eq!(block.field_tally(), FieldTally::default(), "{json}");
        let extra = parse_block(&json.replacen('{', r#"{"unknown_key":1,"#, 1));
        assert_eq!(block_name(&extra), block_name(block), "{json}");
        assert_eq!(extra.field_tally(), unknown_only, "{json}");
    }
    let [
        Block::Text(text),
        Block::Thinking(thinking),
        Block::ToolUse(call),
        Block::ToolResult(result),
        Block::Image(image),
    ] = &blocks
    else {
        panic!("expected one block of each type");
    };
    assert_eq!(plain_text(text.text.as_ref()), Some("T"));
    assert_eq!(plain_text(thinking.thinking.as_ref()), Some("H"));
    assert_eq!(call.id.as_deref(), Some("call"));
    assert_eq!(call.name.as_deref(), Some("N"));
    assert_eq!(raw_text(call.input.as_ref()), Some(r#"{"k":1}"#));
    assert_eq!(result.tool_use_id.as_deref(), Some("answer"));
    assert_eq!(raw_text(result.content.as_ref()), Some(r#""C""#));
    assert_eq!(result.is_error, Some(true));
    assert_eq!(
        raw_text(image.source.as_ref()),
        Some(r#"{"type":"base64"}"#)
    );
}

#[test]
fn debug_output_of_content_holds_no_transcript_text() {
    let raw = RawValue::from_string(
        r#"[{"type":"text","text":"@"},{"type":"thinking","thinking":"@"},
            {"type":"tool_use","id":"t","name":"Bash","input":{"command":"@"}},
            {"type":"tool_result","tool_use_id":"t","content":"@"},
            {"type":"image","source":{"data":"@"}},{"type":"text","text":7,"@":"@"}]"#
            .replace('@', CANARY),
    )
    .expect("valid JSON");
    let content = Content::parse(&raw).expect("a list");
    let text = RawValue::from_string(format!("\"{CANARY}\"")).expect("valid JSON");
    let plain = Content::parse(&text).expect("a string");
    for output in [
        format!("{content:?}"),
        format!("{content:#?}"),
        format!("{plain:?}"),
    ] {
        assert!(!output.contains(CANARY), "leaked: {output}");
    }
    let Content::Blocks { blocks, .. } = &content else {
        panic!("expected blocks");
    };
    assert_eq!(blocks.len(), 6);
}
