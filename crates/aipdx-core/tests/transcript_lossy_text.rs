//! Reading text with escapes of unpaired UTF-16 surrogates, which a JavaScript
//! program writes when it cuts a string between the two halves of a pair. Text that
//! a person, a model or a tool wrote keeps all but the surrogate, which becomes one
//! U+FFFD; ids, names and other fields still turn the escape down. The fixtures are
//! synthetic and every expected text is written out by hand.

use aipdx_core::transcript::{
    AssistantLine, AssistantMessage, Block, Content, ParseCounters, Record, TitleKind, UserLine,
    parse_line,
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
        Some(Content::Blocks { blocks, .. }) => blocks,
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
    let cases: [(&str, String); 15] = [
        // A high surrogate alone, a low one alone, and the two in the wrong order.
        (r#""a\ud800b""#, format!("a{R}b")),
        (r#""a\udc00b""#, format!("a{R}b")),
        (r#""\udc00\ud800""#, format!("{R}{R}")),
        // Several in a row, also before a pair that is whole.
        (r#""\ud800\ud801\ud802""#, format!("{R}{R}{R}")),
        (r#""\ud800\ud800\udc00""#, format!("{R}\u{10000}")),
        (r#""\ud800\udbff\udfff\udc00""#, format!("{R}\u{10FFFF}{R}")),
        // At the start and at the end of the text.
        (r#""\udfffabc""#, format!("{R}abc")),
        (r#""abc\ud83d""#, format!("abc{R}")),
        // Among characters written without an escape, one of them a U+FFFD.
        ("\"😀\\ud83d😀\u{FFFD}\"", format!("😀{R}😀\u{FFFD}")),
        // Followed by another escape, which is read as usual.
        (
            r#""\ud800\n\ud800\\\ud800\u0041""#,
            format!("{R}\n{R}\\{R}A"),
        ),
        (r#""\u0000\ud800\u0000""#, format!("\0{R}\0")),
        (
            r#""\"\\\/\b\f\n\r\t\ud800\ud83d\ude00""#,
            format!("\"\\/\u{8}\u{c}\n\r\t{R}\u{1F600}"),
        ),
        // Hex digits in upper case, or in both cases.
        (r#""\uD800""#, format!("{R}")),
        (r#""\uDC00x\uDb7F""#, format!("{R}x{R}")),
        (r#""\uDe00\uD83d""#, format!("{R}{R}")),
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
        (r#""\ud83d\ude00 and 😀""#, "\u{1F600} and \u{1F600}"),
        (r#""\uD83D\uDE00\uDb7f\uDFFF""#, "\u{1F600}\u{EFFFF}"),
        (r#""\u0000""#, "\0"),
        (r#""\"\\\/\b\f\n\r\t""#, "\"\\/\u{8}\u{c}\n\r\t"),
        (r#""\ufffd\u00e9""#, "\u{FFFD}\u{e9}"),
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
    counters.add_blocks(&found, 0);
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
    let Some(Content::Blocks { blocks: items, .. }) = Content::parse(raw.expose()) else {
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

/// A field that is not text: a line with `{v}` where its JSON value goes, and the
/// field as read from the record.
type StrictField = (&'static str, fn(&Record) -> Option<String>);

/// The value a strict field is given as is, and with an unpaired surrogate escape.
const PLAIN: &str = r#""x""#;
const UNPAIRED: &str = r#""x\ud800""#;

fn user_of(record: &Record) -> &UserLine {
    match record {
        Record::User(line) => line,
        other => panic!("not a user line: {other:?}"),
    }
}

fn assistant_of(record: &Record) -> &AssistantLine {
    match record {
        Record::Assistant(line) => line,
        other => panic!("not an assistant line: {other:?}"),
    }
}

fn message_of(record: &Record) -> &AssistantMessage {
    assistant_of(record).message.as_ref().expect("a message")
}

/// The first content block of a message line.
fn first_block(record: &Record) -> Block {
    let raw = match record {
        Record::User(line) => line.message.as_ref().and_then(|m| m.content.as_ref()),
        Record::Assistant(line) => line.message.as_ref().and_then(|m| m.content.as_ref()),
        other => panic!("not a message line: {other:?}"),
    }
    .expect("content");
    match Content::parse(raw.expose()) {
        Some(Content::Blocks { blocks, .. }) => blocks.into_iter().next().expect("a block"),
        other => panic!("not a list: {other:?}"),
    }
}

/// The counters of one line and of the blocks of its content list, if any.
fn counters_of(line: &str) -> ParseCounters {
    let outcome = parse_line(line.as_bytes(), 1);
    let mut counters = ParseCounters::default();
    counters.add(&outcome);
    let Ok(Some(record)) = outcome else {
        return counters;
    };
    let raw = match &record {
        Record::User(line) => line.message.as_ref().and_then(|m| m.content.as_ref()),
        Record::Assistant(line) => line.message.as_ref().and_then(|m| m.content.as_ref()),
        _ => None,
    };
    if let Some(Content::Blocks { blocks, dropped }) =
        raw.and_then(|raw| Content::parse(raw.expose()))
    {
        counters.add_blocks(&blocks, dropped);
    }
    counters
}

#[test]
fn fields_that_are_not_text_still_turn_down_unpaired_surrogates() {
    let fields: [StrictField; 27] = [
        (r#"{"type":"user","uuid":{v}}"#, |r| user_of(r).uuid.clone()),
        (r#"{"type":"user","parentUuid":{v}}"#, |r| {
            user_of(r).parent_uuid.clone()
        }),
        (r#"{"type":"user","sessionId":{v}}"#, |r| {
            user_of(r).session_id.clone()
        }),
        (r#"{"type":"user","agentId":{v}}"#, |r| {
            user_of(r).agent_id.clone()
        }),
        (r#"{"type":"user","timestamp":{v}}"#, |r| {
            user_of(r).timestamp.clone()
        }),
        (r#"{"type":"user","cwd":{v}}"#, |r| {
            user_of(r).cwd.as_ref().map(|cwd| cwd.expose().clone())
        }),
        (r#"{"type":"user","version":{v}}"#, |r| {
            user_of(r).version.clone()
        }),
        (r#"{"type":"user","gitBranch":{v}}"#, |r| {
            user_of(r)
                .git_branch
                .as_ref()
                .map(|branch| branch.expose().clone())
        }),
        (r#"{"type":"user","promptId":{v}}"#, |r| {
            user_of(r).prompt_id.clone()
        }),
        (r#"{"type":"user","sourceToolAssistantUUID":{v}}"#, |r| {
            user_of(r).source_tool_assistant_uuid.clone()
        }),
        (r#"{"type":"user","promptSource":{v}}"#, |r| {
            user_of(r).prompt_source.clone()
        }),
        (r#"{"type":"user","origin":{"kind":{v}}}"#, |r| {
            let origin = user_of(r).origin.as_ref().expect("an origin");
            origin.valid().expect("an origin object").kind.clone()
        }),
        (r#"{"type":"assistant","requestId":{v}}"#, |r| {
            assistant_of(r).request_id.clone()
        }),
        (r#"{"type":"assistant","effort":{v}}"#, |r| {
            assistant_of(r).effort.clone()
        }),
        (r#"{"type":"assistant","perTurnEffort":{v}}"#, |r| {
            assistant_of(r).per_turn_effort.clone()
        }),
        (r#"{"type":"assistant","requestedModel":{v}}"#, |r| {
            assistant_of(r).requested_model.clone()
        }),
        (r#"{"type":"assistant","attributionAgent":{v}}"#, |r| {
            assistant_of(r).attribution_agent.clone()
        }),
        (r#"{"type":"assistant","attributionSkill":{v}}"#, |r| {
            assistant_of(r).attribution_skill.clone()
        }),
        (r#"{"type":"assistant","message":{"id":{v}}}"#, |r| {
            message_of(r).id.clone()
        }),
        (r#"{"type":"assistant","message":{"model":{v}}}"#, |r| {
            message_of(r).model.clone()
        }),
        (
            r#"{"type":"assistant","message":{"stop_reason":{v}}}"#,
            |r| message_of(r).stop_reason.clone(),
        ),
        (r#"{"type":"ai-title","sessionId":{v}}"#, |r| match r {
            Record::Title(_, title) => title.session_id.clone(),
            other => panic!("not a title: {other:?}"),
        }),
        (r#"{"type":"last-prompt","sessionId":{v}}"#, |r| match r {
            Record::LastPrompt(last) => last.session_id.clone(),
            other => panic!("not a last prompt: {other:?}"),
        }),
        (r#"{"type":"last-prompt","leafUuid":{v}}"#, |r| match r {
            Record::LastPrompt(last) => last.leaf_uuid.clone(),
            other => panic!("not a last prompt: {other:?}"),
        }),
        (
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":{v}}]}}"#,
            |r| match first_block(r) {
                Block::ToolUse(call) => call.id,
                other => panic!("not a tool call: {other:?}"),
            },
        ),
        (
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":{v}}]}}"#,
            |r| match first_block(r) {
                Block::ToolUse(call) => call.name,
                other => panic!("not a tool call: {other:?}"),
            },
        ),
        (
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":{v}}]}}"#,
            |r| match first_block(r) {
                Block::ToolResult(result) => result.tool_use_id,
                other => panic!("not a tool result: {other:?}"),
            },
        ),
    ];
    for (template, read) in fields {
        let line = template.replace("{v}", PLAIN);
        assert_eq!(read(&record(&line)).as_deref(), Some("x"), "{line}");
        assert_eq!(counters_of(&line).mismatched_fields, 0, "{line}");

        let line = template.replace("{v}", UNPAIRED);
        assert_eq!(read(&record(&line)), None, "{line}");
        assert_eq!(counters_of(&line).mismatched_fields, 1, "{line}");
    }
}

#[test]
fn a_type_name_with_an_unpaired_surrogate_is_no_type() {
    // A line whose type cannot be read is not a record at all.
    assert!(matches!(record(r#"{"type":"user"}"#), Record::User(_)));
    assert!(parse_line(r#"{"type":"user\ud800"}"#.as_bytes(), 1).is_err());

    // A block whose type cannot be read is a list item that is not a block.
    let block = r#"{"type":"user","message":{"content":[{"type":{v},"text":"t"}]}}"#;
    let plain = block.replace("{v}", r#""text""#);
    assert!(matches!(first_block(&record(&plain)), Block::Text(_)));
    let unpaired = block.replace("{v}", r#""text\ud800""#);
    assert!(matches!(first_block(&record(&unpaired)), Block::Invalid));
    assert_eq!(counters_of(&unpaired).invalid_blocks, 1);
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
