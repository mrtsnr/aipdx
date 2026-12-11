//! Reading text with escapes of unpaired UTF-16 surrogates, which a JavaScript
//! program writes when it cuts a string between the two halves of a pair. Text that
//! a person, a model or a tool wrote keeps all but the surrogate, which becomes one
//! U+FFFD; ids, names and other fields still turn the escape down. The fixtures are
//! synthetic and every expected text is written out by hand.

use aipdx_core::transcript::{
    Block, Content, ParseCounters, Record, TitleKind, UserLine, parse_line,
};
use serde_json::value::RawValue;

/// The replacement character, written out.
const R: char = '\u{FFFD}';

fn record(line: &str) -> Record {
    parse_line(line.as_bytes(), 1)
        .expect("a line that parses")
        .expect("a record")
}

fn user(line: &str) -> UserLine {
    match record(line) {
        Record::User(line) => *line,
        other => panic!("not a user line: {other:?}"),
    }
}

/// The text of string content written as the JSON text `json`.
fn string_content(json: &str) -> String {
    let raw = RawValue::from_string(json.to_owned()).expect("JSON");
    match Content::parse(&raw) {
        Some(Content::Text(text)) => text.into_inner(),
        other => panic!("not string content: {json}: {other:?}"),
    }
}

/// The blocks of the content of the one line `line`.
fn blocks(line: &str) -> Vec<Block> {
    let raw = match record(line) {
        Record::User(line) => line.message.and_then(|message| message.content),
        Record::Assistant(line) => line.message.and_then(|message| message.content),
        other => panic!("not a message line: {other:?}"),
    }
    .expect("content");
    match Content::parse(raw.expose()) {
        Some(Content::Blocks(blocks)) => blocks,
        other => panic!("not a list: {other:?}"),
    }
}

fn mismatched(line: &str) -> u64 {
    let mut counters = ParseCounters::default();
    counters.add(&parse_line(line.as_bytes(), 1));
    counters.mismatched_fields
}

#[test]
fn each_unpaired_surrogate_becomes_one_replacement_character() {
    let cases: [(&str, String); 12] = [
        // A high surrogate alone, a low one alone, and the two in the wrong order.
        (r#""a\ud800b""#, format!("a{R}b")),
        (r#""a\udc00b""#, format!("a{R}b")),
        (r#""\udc00\ud800""#, format!("{R}{R}")),
        // Several in a row, also before a pair that is whole.
        (r#""\ud800\ud801\ud802""#, format!("{R}{R}{R}")),
        (r#""\ud800𐀀""#, format!("{R}\u{10000}")),
        (r#""\ud800􏿿\udc00""#, format!("{R}\u{10FFFF}{R}")),
        // At the start and at the end of the text.
        (r#""\udfffabc""#, format!("{R}abc")),
        (r#""abc\ud83d""#, format!("abc{R}")),
        // Among characters written without an escape, one of them a U+FFFD.
        ("\"😀\\ud83d😀\u{FFFD}\"", format!("😀{R}😀\u{FFFD}")),
        // Followed by another escape, which is read as usual.
        (r#""\ud800\n\ud800\\\ud800A""#, format!("{R}\n{R}\\{R}A")),
        (r#""\u0000\ud800\u0000""#, format!("\0{R}\0")),
        (
            r#""\"\\\/\b\f\n\r\t\ud800😀""#,
            format!("\"\\/\u{8}\u{c}\n\r\t{R}😀"),
        ),
    ];
    for (json, expected) in cases {
        assert_eq!(string_content(json), expected, "{json}");
    }
}

#[test]
fn text_without_unpaired_surrogates_is_kept_as_written() {
    let cases = [
        (r#""plain text""#, "plain text"),
        (r#""""#, ""),
        (r#""😀 and 😀""#, "😀 and 😀"),
        (r#""\u0000""#, "\0"),
        (r#""\"\\\/\b\f\n\r\t""#, "\"\\/\u{8}\u{c}\n\r\t"),
        (r#""�é""#, "\u{FFFD}é"),
    ];
    for (json, expected) in cases {
        assert_eq!(string_content(json), expected, "{json}");
    }
}

#[test]
fn large_text_with_many_unpaired_surrogates_is_read_whole() {
    const COUNT: usize = 1 << 18;
    // 8 bytes of JSON for each piece: 2 MiB in all.
    let json = format!("\"{}\"", r"ab\ud800".repeat(COUNT));
    assert!(json.len() > 2 << 20);
    let text = string_content(&json);
    assert_eq!(text.len(), 5 * COUNT);
    assert_eq!(text, format!("ab{R}").repeat(COUNT));
}

#[test]
fn an_invalid_escape_or_a_control_character_fails_the_line() {
    // The line parser checks every escape but the surrogates, so the text of a line
    // that parses can always be read.
    for line in [
        r#"{"type":"user","message":{"content":"a\x"}}"#,
        r#"{"type":"user","message":{"content":"a\u12"}}"#,
        r#"{"type":"user","message":{"content":"a\ud80"}}"#,
        "{\"type\":\"user\",\"message\":{\"content\":\"a\u{1}\"}}",
    ] {
        assert!(parse_line(line.as_bytes(), 1).is_err(), "{line}");
    }
}

#[test]
fn text_and_thinking_blocks_keep_their_text() {
    let line = r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"t\udc00"},{"type":"text","text":"x\ud800y"}]}}"#;
    let found = blocks(line);
    let [Block::Thinking(thinking), Block::Text(text)] = found.as_slice() else {
        panic!("expected thinking and text: {found:?}");
    };
    let thinking = thinking
        .thinking
        .as_ref()
        .map(|text| text.expose().as_str());
    assert_eq!(thinking, Some(format!("t{R}").as_str()));
    let text = text.text.as_ref().map(|text| text.expose().as_str());
    assert_eq!(text, Some(format!("x{R}y").as_str()));

    let mut counters = ParseCounters::default();
    counters.add_blocks(&found);
    assert_eq!(counters, ParseCounters::default());
}

#[test]
fn tool_result_items_keep_their_text() {
    let line = r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t","content":[{"type":"text","text":"y\ud83d"}]}]}}"#;
    let found = blocks(line);
    let [Block::ToolResult(result)] = found.as_slice() else {
        panic!("expected one tool result");
    };
    let raw = result.content.as_ref().expect("content");
    let Some(Content::Blocks(items)) = Content::parse(raw.expose()) else {
        panic!("expected a list");
    };
    let [Block::Text(item)] = items.as_slice() else {
        panic!("expected one text item");
    };
    let text = item.text.as_ref().map(|text| text.expose().as_str());
    assert_eq!(text, Some(format!("y{R}").as_str()));
}

#[test]
fn prompts_keep_their_text() {
    let line = user(r#"{"type":"user","message":{"content":"fix \ud83d"}}"#);
    let prompt = line.prompt_text().map(|text| text.into_inner());
    assert_eq!(prompt, Some(format!("fix {R}")));
    assert!(line.is_human_prompt());

    let line =
        user(r#"{"type":"user","message":{"content":[{"type":"text","text":"\udc00 go"}]}}"#);
    let prompt = line.prompt_text().map(|text| text.into_inner());
    assert_eq!(prompt, Some(format!("{R} go")));
}

#[test]
fn title_and_last_prompt_records_keep_their_text() {
    let titles = [
        (r#"{"type":"ai-title","aiTitle":"A\ud800"}"#, TitleKind::Ai),
        (
            r#"{"type":"custom-title","customTitle":"C\ud800"}"#,
            TitleKind::Custom,
        ),
        (
            r#"{"type":"agent-name","agentName":"N\ud800"}"#,
            TitleKind::AgentName,
        ),
    ];
    for ((line, kind), first) in titles.into_iter().zip(["A", "C", "N"]) {
        let Record::Title(found, title) = record(line) else {
            panic!("not a title: {line}");
        };
        assert_eq!(found, kind);
        let text = title.text(kind).map(|text| text.expose().clone());
        assert_eq!(text, Some(format!("{first}{R}")), "{line}");
        assert_eq!(mismatched(line), 0, "{line}");
    }

    let line = r#"{"type":"last-prompt","lastPrompt":"\udc00P"}"#;
    let Record::LastPrompt(last) = record(line) else {
        panic!("not a last prompt");
    };
    let text = last.last_prompt.map(|text| text.into_inner());
    assert_eq!(text, Some(format!("{R}P")));
}

#[test]
fn fields_that_are_not_text_still_turn_down_unpaired_surrogates() {
    let line = r#"{"type":"user","uuid":"u\ud800","parentUuid":"p\ud800","sessionId":"s\ud800","agentId":"a\ud800","timestamp":"t\ud800","cwd":"/w\ud800","version":"v\ud800","gitBranch":"b\ud800","promptId":"i\ud800","message":{"content":"kept"}}"#;
    let found = user(line);
    assert!(found.uuid.is_none());
    assert!(found.parent_uuid.is_none());
    assert!(found.session_id.is_none());
    assert!(found.agent_id.is_none());
    assert!(found.timestamp.is_none());
    assert!(found.cwd.is_none());
    assert!(found.version.is_none());
    assert!(found.git_branch.is_none());
    assert!(found.prompt_id.is_none());
    assert_eq!(mismatched(line), 9);

    let line = r#"{"type":"assistant","message":{"id":"m\ud800","model":"o\ud800","content":[{"type":"tool_use","id":"c\ud800","name":"Bash\ud800","input":{}},{"type":"tool_result","tool_use_id":"r\ud800"}]}}"#;
    assert_eq!(mismatched(line), 2);
    let found = blocks(line);
    let [Block::ToolUse(call), Block::ToolResult(result)] = found.as_slice() else {
        panic!("expected a tool call and a tool result");
    };
    assert!(call.id.is_none() && call.name.is_none());
    assert!(result.tool_use_id.is_none());
    let mut counters = ParseCounters::default();
    counters.add_blocks(&found);
    assert_eq!(counters.mismatched_fields, 3);

    let line = r#"{"type":"ai-title","sessionId":"s\ud800","aiTitle":"t"}"#;
    let Record::Title(_, title) = record(line) else {
        panic!("not a title");
    };
    assert!(title.session_id.is_none());
    assert_eq!(mismatched(line), 1);
}

#[test]
fn debug_output_holds_no_text() {
    let canary = "canary-7f1e";
    let line = format!(
        r#"{{"type":"assistant","message":{{"content":[{{"type":"text","text":"{canary}\ud800"}}]}}}}"#
    );
    let printed = format!("{:?} {:?}", record(&line), blocks(&line));
    assert!(!printed.contains(canary), "{printed}");
    let printed = format!(
        "{:?}",
        Content::parse(&RawValue::from_string(format!("\"{canary}\\ud800\"")).expect("JSON"))
    );
    assert!(!printed.contains(canary), "{printed}");
}
