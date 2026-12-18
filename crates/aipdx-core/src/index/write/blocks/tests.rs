//! Tests of the rows that message content becomes. The fixtures are synthetic; the
//! expected texts and lengths are written out by hand.

use rusqlite::{Connection, params};
use serde_json::json;
use serde_json::value::RawValue;

use super::reference::reference_result_text;
use super::{BlockKind, BlockRow, content_rows, title_block};
use crate::index::hash::xxh3;
use crate::index::migrate::migrate;
use crate::index::write::text::StoredText;
use crate::index::write::text::reference::reference_stored_text;
use crate::sensitive::Sensitive;
use crate::testutil::random::{ODD_ITEMS, SplitMix64, json_string, random_list, random_text};
use crate::transcript::{ParseCounters, lossy_string};

/// The stored text limit, written out here so that a change of it fails the tests.
const LIMIT: usize = 65_536;
/// The limit of a flattened tool input, written out for the same reason.
const INPUT_LIMIT: usize = 4096;
/// Ends a cut tool input: a backslash and a horizontal ellipsis, 4 bytes.
const MARKER: &str = "\\\u{2026}";
/// Text that must not be stored.
const CANARY: &str = "canary-51d2";
/// Random contents held to the copying rules; each test counts that the cases still
/// give every kind of row it holds to them, and fixed cases add every odd list item.
const RANDOM_CASES: u64 = 200;

/// The rows of `content` and the counters that its blocks moved.
fn rows_and_counters(content: &str) -> (Vec<BlockRow>, ParseCounters) {
    let raw = RawValue::from_string(content.to_owned()).expect("JSON");
    let mut counters = ParseCounters::default();
    let rows = content_rows(&Sensitive::new(raw), &mut counters);
    (rows, counters)
}

fn rows_of(content: &str) -> Vec<BlockRow> {
    rows_and_counters(content).0
}

fn text(row: &BlockRow) -> Option<&str> {
    row.text.as_ref().map(|text| text.expose().as_str())
}

fn kinds(rows: &[BlockRow]) -> Vec<BlockKind> {
    rows.iter().map(|row| row.kind).collect()
}

/// Checks the text columns of a row against the text it should hold.
fn assert_text(row: &BlockRow, expected: &str, len: i64, truncated: bool) {
    assert_eq!(text(row), Some(expected), "block {}", row.block_index);
    assert_eq!(row.text_len, len, "block {}", row.block_index);
    assert_eq!(row.truncated, truncated, "block {}", row.block_index);
    assert_eq!(row.text_hash, Some(xxh3(expected.as_bytes())));
}

fn assert_no_text(row: &BlockRow) {
    assert_eq!(text(row), None, "block {}", row.block_index);
    assert_eq!(row.text_len, 0, "block {}", row.block_index);
    assert!(!row.truncated, "block {}", row.block_index);
    assert_eq!(row.text_hash, None, "block {}", row.block_index);
}

fn assert_no_tool_columns(row: &BlockRow) {
    assert_eq!(row.tool_name, None, "block {}", row.block_index);
    assert_eq!(row.tool_use_id, None, "block {}", row.block_index);
    assert_eq!(row.is_error, None, "block {}", row.block_index);
}

/// Whether the text columns of a row hold the stored form `expected`. The texts are
/// not printed: a failure names its case only.
fn stores(row: &BlockRow, expected: &StoredText) -> bool {
    text(row) == expected.text.as_ref().map(|text| text.expose().as_str())
        && row.text_len == i64::try_from(expected.len).expect("a length that fits")
        && row.truncated == expected.truncated
        && row.text_hash == expected.hash
}

/// The stored text of the tool result `content` and the items it skipped, made by
/// the copying rules: its text decoded and joined whole, then stored.
fn copied_result(content: &str) -> (StoredText, u64) {
    let raw = Sensitive::new(RawValue::from_string(content.to_owned()).expect("JSON"));
    let mut counters = ParseCounters::default();
    let stored = reference_result_text(&raw, &mut counters).map_or(
        StoredText::NONE,
        |(text, items_skipped)| {
            let stored = reference_stored_text(&text);
            StoredText {
                truncated: stored.truncated || items_skipped,
                ..stored
            }
        },
    );
    (stored, counters.dropped_result_items)
}

/// Checks the row and counters of a message of one tool result with `content`
/// against the copying rules; `case` names the case in a failure.
fn assert_result_like_copied(content: &str, case: &str) -> StoredText {
    let (expected, skipped) = copied_result(content);
    let (rows, counters) = rows_and_counters(&tool_result_of(content));
    assert_eq!(kinds(&rows), [BlockKind::ToolResult], "{case}");
    assert!(stores(&rows[0], &expected), "{case}");
    // Only the count of skipped items depends on the items of the list.
    let expected_counters = ParseCounters {
        dropped_result_items: skipped,
        ..rows_and_counters(&tool_result_of("[]")).1
    };
    assert!(counters == expected_counters, "{case}");
    expected
}

/// Counts of the kinds of stored text that random cases gave.
#[derive(Default)]
struct Kinds {
    /// Text that was cut.
    cut: u32,
    /// Text stored whole.
    whole: u32,
    /// No text.
    none: u32,
    /// Text with a U+FFFD, which an escape of an unpaired surrogate gives.
    replaced: u32,
}

impl Kinds {
    fn add(&mut self, stored: &StoredText) {
        let text = stored.text.as_ref().map(|text| text.expose().as_str());
        match (text, stored.truncated) {
            (None, _) => self.none += 1,
            (Some(_), true) => self.cut += 1,
            (Some(_), false) => self.whole += 1,
        }
        if text.is_some_and(|text| text.contains(char::REPLACEMENT_CHARACTER)) {
            self.replaced += 1;
        }
    }

    /// Checks that every kind came up.
    fn assert_all_seen(&self) {
        let counts = [self.cut, self.whole, self.none, self.replaced];
        assert!(
            counts.iter().all(|count| *count > 0),
            "cut, whole, none, replaced: {counts:?}"
        );
    }
}

/// A message content list of one tool result with `content`.
fn tool_result_of(content: &str) -> String {
    format!(r#"[{{"type":"tool_result","tool_use_id":"toolu-1","content":{content}}}]"#)
}

fn tool_ids(rows: &[BlockRow]) -> Vec<(Option<&str>, Option<&str>)> {
    rows.iter()
        .map(|row| (row.tool_name.as_deref(), row.tool_use_id.as_deref()))
        .collect()
}

#[test]
fn kinds_are_named_as_the_kind_column_takes_them() {
    let names = [
        BlockKind::Text,
        BlockKind::ToolUse,
        BlockKind::ToolResult,
        BlockKind::Thinking,
        BlockKind::Image,
        BlockKind::Title,
        BlockKind::Other,
    ]
    .map(BlockKind::name);
    let expected = [
        "text",
        "tool_use",
        "tool_result",
        "thinking",
        "image",
        "title",
        "other",
    ];
    assert_eq!(names, expected);
}

#[test]
fn string_content_is_one_text_block() {
    let rows = rows_of(r#""hello <system-reminder>injected</system-reminder>world""#);
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].block_index, rows[0].kind), (0, BlockKind::Text));
    assert_text(&rows[0], "hello world", 11, false);
    assert_no_tool_columns(&rows[0]);

    let rows = rows_of(r#""""#);
    assert_eq!(kinds(&rows), [BlockKind::Text]);
    assert_no_text(&rows[0]);
}

#[test]
fn content_that_is_no_string_or_list_has_no_blocks() {
    for content in [
        "5",
        "true",
        "null",
        "{}",
        r#"{"type":"text","text":"x"}"#,
        "[]",
    ] {
        assert!(rows_of(content).is_empty(), "{content}");
    }
}

#[test]
fn string_content_with_unpaired_surrogate_escapes_keeps_its_text() {
    for (content, expected, len) in [
        (r#""a\ud800b""#, "a\u{FFFD}b", 5),
        (r#""\udc00""#, "\u{FFFD}", 3),
        (r#""x\ud83d""#, "x\u{FFFD}", 4),
    ] {
        let (rows, counters) = rows_and_counters(content);
        assert_eq!(rows.len(), 1, "{content}");
        assert_eq!((rows[0].block_index, rows[0].kind), (0, BlockKind::Text));
        assert_text(&rows[0], expected, len, false);
        assert_no_tool_columns(&rows[0]);
        assert_eq!(counters, ParseCounters::default(), "{content}");
    }
    // A string with a paired surrogate escape reads as usual.
    let rows = rows_of(r#""a\ud83d\ude00b""#);
    assert_text(&rows[0], "a\u{1F600}b", 6, false);
}

#[test]
fn large_text_with_many_unpaired_surrogate_escapes_is_stored_like_any_text() {
    // 2^18 pieces of 8 bytes of JSON, 5 bytes of text each: 2 MiB read, 1.25 MiB of
    // text, of which the first 13 107 pieces and one byte fill the limit.
    let content = format!("\"{}\"", r"ab\ud800".repeat(1 << 18));
    let rows = rows_of(&content);
    let stored = format!("{}a", "ab\u{FFFD}".repeat(13_107));
    assert_eq!(stored.len(), LIMIT);
    assert_text(&rows[0], &stored, 1_310_720, true);

    let list = format!(r#"[{{"type":"tool_result","content":{content}}}]"#);
    assert_text(&rows_of(&list)[0], &stored, 1_310_720, true);
}

#[test]
fn the_blocks_of_a_list_are_counted() {
    let content = json!([
        {"type": "text", "text": "a", "zzz": 1},
        {"type": "text", "text": 5},
        {"type": "tool_use", "id": 9, "yyy": true, "xxx": null},
        {"type": "document"},
        {"type": "server_tool_use"},
        5,
        {"text": "no type"},
        {"type": "tool_result", "content": [{"type": "nested_kind"}, 6, {"type": "text", "www": 1}]},
    ]);
    let (rows, counters) = rows_and_counters(&content.to_string());
    assert_eq!(rows.len(), 8);
    let expected = ParseCounters {
        unknown_fields: 3,
        mismatched_fields: 2,
        unknown_block_types: 2,
        invalid_blocks: 2,
        ..ParseCounters::default()
    };
    assert_eq!(counters, expected);

    for content in [r#""text""#, "[]", "{}"] {
        let (_, counters) = rows_and_counters(content);
        assert_eq!(counters, ParseCounters::default(), "{content}");
    }
}

#[test]
fn every_list_item_becomes_a_row_in_order() {
    let content = json!([
        {"type": "thinking", "thinking": CANARY, "signature": "s"},
        {"type": "text", "text": "first"},
        {"type": "tool_use", "id": "toolu-1", "name": "Bash", "input": {"command": "ls"}},
        {"type": "image", "source": {"type": "base64", "data": CANARY}},
        {"type": "document", "source": {"data": CANARY}},
        {"type": "redacted_thinking", "data": CANARY},
        5,
        {"text": CANARY},
        {"type": "tool_result", "tool_use_id": "toolu-1", "content": "done"},
        {"type": "text", "text": "last"},
    ]);
    let rows = rows_of(&content.to_string());
    let expected = [
        BlockKind::Thinking,
        BlockKind::Text,
        BlockKind::ToolUse,
        BlockKind::Image,
        BlockKind::Other,
        BlockKind::Other,
        BlockKind::Other,
        BlockKind::Other,
        BlockKind::ToolResult,
        BlockKind::Text,
    ];
    assert_eq!(kinds(&rows), expected);
    let indexes: Vec<_> = rows.iter().map(|row| row.block_index).collect();
    assert_eq!(indexes, [0, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
    let texts: Vec<_> = rows.iter().map(text).collect();
    let expected = [
        None,
        Some("first"),
        Some("command: ls"),
        None,
        None,
        None,
        None,
        None,
        Some("done"),
        Some("last"),
    ];
    assert_eq!(texts, expected);
    for row in [&rows[0], &rows[3], &rows[4], &rows[5], &rows[6], &rows[7]] {
        assert_no_text(row);
        assert_no_tool_columns(row);
    }
}

/// Tool input whose flattening takes more work than its budget: objects that are each
/// read again, nested, around falling keys that are read again.
fn costly_tool_input() -> String {
    let keys: Vec<String> = (0..2000)
        .rev()
        .map(|number| format!(r#""k{number:05}":"v""#))
        .collect();
    let mut json = format!(r#"{{{},"k00000":"y"}}"#, keys.join(","));
    for _ in 0..6 {
        json = format!(r#"{{"m":{json},"a":"{}","a":"y"}}"#, "x".repeat(5000));
    }
    json
}

#[test]
fn each_tool_call_of_a_message_has_a_budget_of_its_own() {
    let costly = costly_tool_input();
    let call = |id: &str, name: &str, input: &str| {
        format!(r#"{{"type":"tool_use","id":"{id}","name":"{name}","input":{input}}}"#)
    };
    let content = format!(
        "[{},{},{}]",
        call("toolu-1", "mcp__notes__search", &costly),
        call(
            "toolu-2",
            "Bash",
            r#"{"command":"ls","description":"list"}"#
        ),
        call("toolu-3", "mcp__notes__search", r#"{"q":"x"}"#),
    );
    let rows = rows_of(&content);
    assert!(rows[0].truncated);
    assert!(text(&rows[0]).is_some_and(|text| text.ends_with(MARKER)));
    assert_text(&rows[1], "command: ls\ndescription: list", 29, false);
    assert_text(&rows[2], "q: x", 4, false);
}

/// A list of `count` text blocks whose texts are their places in the list.
fn numbered_text_list(count: usize) -> String {
    let items: Vec<_> = (0..count)
        .map(|index| format!(r#"{{"type":"text","text":"{index}"}}"#))
        .collect();
    format!("[{}]", items.join(","))
}

#[test]
fn a_list_gives_rows_for_its_first_4096_items_only() {
    for (items, last_index, dropped) in [
        (4095, 4094, 0),
        (4096, 4095, 0),
        (4097, 4095, 1),
        (6000, 4095, 1904),
    ] {
        let (rows, counters) = rows_and_counters(&numbered_text_list(items));
        let indexes: Vec<i64> = rows.iter().map(|row| row.block_index).collect();
        let expected: Vec<i64> = (0..=last_index).collect();
        assert_eq!(indexes, expected, "{items} items");
        for (index, row) in (0_i64..).zip(&rows) {
            assert_eq!(text(row), Some(index.to_string().as_str()));
        }
        let expected = ParseCounters {
            dropped_blocks: dropped,
            ..ParseCounters::default()
        };
        assert_eq!(counters, expected, "{items} items");
    }
}

#[test]
fn a_tool_result_list_gives_the_text_of_its_first_4096_items_only() {
    for (items, kept, dropped) in [
        (4095, 4095, 0),
        (4096, 4096, 0),
        (4097, 4096, 1),
        (6000, 4096, 1904),
    ] {
        let list = format!(
            r#"[{{"type":"tool_result","tool_use_id":"t","content":{}}}]"#,
            numbered_text_list(items)
        );
        let (rows, counters) = rows_and_counters(&list);
        let expected: Vec<String> = (0..kept).map(|index: usize| index.to_string()).collect();
        let expected = expected.join("\n");
        let len = i64::try_from(expected.len()).expect("a length");
        assert_eq!(rows.len(), 1, "{items} items");
        assert_text(&rows[0], &expected, len, dropped > 0);
        let expected = ParseCounters {
            dropped_result_items: dropped,
            ..ParseCounters::default()
        };
        assert_eq!(counters, expected, "{items} items");
    }
}

#[test]
fn a_tool_result_with_skipped_items_is_marked_as_cut() {
    let result = |items: &str| {
        format!(r#"[{{"type":"tool_result","tool_use_id":"t","content":[{items}]}}]"#)
    };
    // 4096 items read, none of them text, and one skipped: no text, but cut.
    let rows = rows_of(&result(&vec!["0"; 4097].join(",")));
    assert_eq!(text(&rows[0]), None);
    assert_eq!((rows[0].text_len, rows[0].truncated), (0, true));
    let rows = rows_of(&result(&vec!["0"; 4096].join(",")));
    assert_eq!((text(&rows[0]), rows[0].truncated), (None, false));

    // 4096 items of 20 bytes and their separators: 86 015 bytes, cut at 64 KiB.
    let item = format!(r#"{{"type":"text","text":"{}"}}"#, "y".repeat(20));
    let long = "y".repeat(20);
    for (items, truncated) in [(4096, true), (4097, true)] {
        let rows = rows_of(&result(&vec![item.as_str(); items].join(",")));
        let stored: String = vec![long.as_str(); 4096].join("\n");
        assert_text(&rows[0], &stored[..LIMIT], 86_015, truncated);
    }
    // A short text with one skipped item is cut, one without is not.
    for (items, truncated) in [(4096, false), (4097, true)] {
        let rows = rows_of(&result(
            &vec![r#"{"type":"text","text":"a"}"#; items].join(","),
        ));
        assert_eq!(rows[0].truncated, truncated, "{items} items");
        assert_eq!(rows[0].text_len, 8191, "{items} items");
    }
}

#[test]
fn each_tool_result_of_a_message_is_marked_by_its_own_list() {
    let result = |count: usize| {
        format!(
            r#"{{"type":"tool_result","tool_use_id":"t","content":[{}]}}"#,
            vec!["0"; count].join(",")
        )
    };
    let short = r#"{"type":"tool_result","tool_use_id":"t","content":"short"}"#.to_owned();
    for (items, expected) in [
        ([result(4097), result(4096)], [true, false]),
        ([result(4096), result(4097)], [false, true]),
        ([result(4097), short], [true, false]),
    ] {
        let rows = rows_of(&format!("[{}]", items.join(",")));
        let marks: Vec<_> = rows.iter().map(|row| row.truncated).collect();
        assert_eq!(marks, expected);
    }
}

#[test]
fn items_skipped_in_a_message_and_in_its_tool_results_are_counted_apart() {
    let result = |count: usize| {
        format!(
            r#"{{"type":"tool_result","tool_use_id":"t","content":[{}]}}"#,
            vec!["0"; count].join(",")
        )
    };
    let mut items = vec![result(4100), result(4097), result(4096)];
    items.extend(std::iter::repeat_n(String::from("0"), 4093));
    // Skipped whole: the items of its own list are not counted.
    items.push(result(5000));
    let (rows, counters) = rows_and_counters(&format!("[{}]", items.join(",")));
    assert_eq!(rows.len(), 4096);
    assert_eq!(
        rows.iter()
            .filter(|row| row.kind == BlockKind::ToolResult)
            .count(),
        3
    );
    // Each tool result is marked by its own list only: 4 and 1 items skipped, then none.
    let marks: Vec<_> = rows.iter().map(|row| (row.kind, row.truncated)).collect();
    assert_eq!(
        marks[..3],
        [
            (BlockKind::ToolResult, true),
            (BlockKind::ToolResult, true),
            (BlockKind::ToolResult, false)
        ]
    );
    assert!(
        marks[3..]
            .iter()
            .all(|mark| *mark == (BlockKind::Other, false))
    );
    let expected = ParseCounters {
        invalid_blocks: 4093,
        dropped_blocks: 1,
        dropped_result_items: 4 + 1,
        ..ParseCounters::default()
    };
    assert_eq!(counters, expected);
}

#[test]
fn text_blocks_are_stored_without_reminders_and_cut() {
    let long = "x".repeat(LIMIT + 10);
    let content = json!([
        {"type": "text", "text": "keep <system-reminder>drop</system-reminder>this"},
        {"type": "text", "text": long},
        {"type": "text", "text": ""},
        {"type": "text", "text": " "},
        {"type": "text", "text": "<system-reminder>all of it</system-reminder>"},
        {"type": "text", "text": 5},
        {"type": "text"},
    ]);
    let rows = rows_of(&content.to_string());
    assert_eq!(kinds(&rows), [BlockKind::Text; 7]);
    assert_text(&rows[0], "keep this", 9, false);
    assert_text(&rows[1], &"x".repeat(LIMIT), 65_546, true);
    assert_no_text(&rows[2]);
    assert_text(&rows[3], " ", 1, false);
    for row in &rows[4..] {
        assert_no_text(row);
    }
    for row in &rows {
        assert_no_tool_columns(row);
    }
}

#[test]
fn tool_use_blocks_keep_the_tool_and_flatten_its_input() {
    let content = json!([
        {"type": "tool_use", "id": "toolu-a", "name": "Bash",
         "input": {"command": "git status", "timeout": 5}},
        {"type": "tool_use", "id": "toolu-b", "name": "mcp__x",
         "input": {"q": {"text": "x"}, "a": ["y", "z"]}},
        {"type": "tool_use", "id": "toolu-c", "name": "Edit",
         "input": {"old_string": "o".repeat(1500)}},
        {"type": "tool_use", "id": "toolu-d", "name": "Bash",
         "input": {"command": "a <system-reminder>b</system-reminder>"}},
        {"type": "tool_use", "id": "toolu-e", "name": "Bash", "input": {"z": "1", "command": "c"}},
        {"type": "tool_use", "id": "", "name": "", "input": {"z": "1", "command": "c"}},
        {"type": "tool_use", "input": {"z": "1", "command": "c"}},
    ]);
    let rows = rows_of(&content.to_string());
    assert_eq!(kinds(&rows), [BlockKind::ToolUse; 7]);
    let expected = [
        (Some("Bash"), Some("toolu-a")),
        (Some("mcp__x"), Some("toolu-b")),
        (Some("Edit"), Some("toolu-c")),
        (Some("Bash"), Some("toolu-d")),
        (Some("Bash"), Some("toolu-e")),
        (None, None),
        (None, None),
    ];
    assert_eq!(tool_ids(&rows), expected);
    assert_text(&rows[0], "command: git status", 19, false);
    assert_text(&rows[1], "a: y\na: z\ntext: x", 17, false);
    let cut = format!("old_string: {}{MARKER}", "o".repeat(1024));
    assert_text(&rows[2], &cut, 1040, true);
    // The input has a format of its own: reminders in it stay.
    let kept = "command: a <system-reminder>b</system-reminder>";
    assert_text(&rows[3], kept, 47, false);
    // A known tool keeps its fields only; without a name every string is kept.
    assert_text(&rows[4], "command: c", 10, false);
    assert_text(&rows[5], "command: c\nz: 1", 15, false);
    assert_text(&rows[6], "command: c\nz: 1", 15, false);
    assert!(rows.iter().all(|row| row.is_error.is_none()));
}

#[test]
fn tool_use_without_object_input_stores_no_text() {
    let content = json!([
        {"type": "tool_use", "id": "toolu-1", "name": "Bash"},
        {"type": "tool_use", "id": "toolu-2", "name": "Bash", "input": null},
        {"type": "tool_use", "id": "toolu-3", "name": "Bash", "input": "command"},
        {"type": "tool_use", "id": "toolu-4", "name": "mcp__x", "input": ["a", "b"]},
        {"type": "tool_use", "id": "toolu-5", "name": "Bash", "input": {"command": ""}},
    ]);
    let rows = rows_of(&content.to_string());
    assert_eq!(kinds(&rows), [BlockKind::ToolUse; 5]);
    for (row, id) in rows.iter().zip(1..) {
        assert_eq!(
            row.tool_use_id.as_deref(),
            Some(format!("toolu-{id}").as_str())
        );
        assert_no_text(row);
    }
}

/// `[[ … "x" … ]]` nested `depth` times under the key `list` of the input of an MCP
/// tool, followed by a text block.
fn nested_input(depth: usize) -> String {
    let list = format!("{}\"x\"{}", "[".repeat(depth), "]".repeat(depth));
    format!(
        r#"[{{"type":"tool_use","id":"toolu-deep","name":"mcp__x","input":{{"list":{list}}}}},{{"type":"text","text":"after"}}]"#
    )
}

#[test]
fn tool_input_nested_past_the_parser_limit_is_marked_like_any_deep_value() {
    // Past the parser's limit of 128 as within it, the flattening marks what lies too
    // deep; the next block keeps its place.
    for depth in [100_000, 100] {
        let rows = rows_of(&nested_input(depth));
        assert_eq!(kinds(&rows), [BlockKind::ToolUse, BlockKind::Text]);
        assert_eq!(tool_ids(&rows)[0], (Some("mcp__x"), Some("toolu-deep")));
        assert_text(&rows[0], &format!("list: {MARKER}"), 10, true);
        assert_text(&rows[1], "after", 5, false);
    }
}

#[test]
fn tool_input_with_a_number_past_the_float_range_keeps_its_text() {
    // A number that no 64-bit float holds is left out like any other number; the
    // input of a known tool is not read into a tree, which would turn it down.
    let rows = rows_of(
        r#"[{"type":"tool_use","id":"toolu-n","name":"Bash","input":{"command":"ls","n":1e400}},
            {"type":"tool_use","id":"toolu-m","name":"Bash","input":{"command":"ls","n":1e300}}]"#,
    );
    assert_eq!(tool_ids(&rows)[0], (Some("Bash"), Some("toolu-n")));
    assert_text(&rows[0], "command: ls", 11, false);
    assert_text(&rows[1], "command: ls", 11, false);
}

#[test]
fn tool_input_with_an_unpaired_surrogate_escape_keeps_its_text() {
    // An escape of an unpaired surrogate in the input of a known tool is stored as
    // U+FFFD, as in other text; the block and its ids are kept.
    let rows = rows_of(
        r#"[{"type":"tool_use","id":"toolu-s","name":"Bash","input":{"command":"ls\ud800"}},
            {"type":"tool_use","id":"toolu-t","name":"Bash","input":{"command":"ls"}}]"#,
    );
    assert_eq!(kinds(&rows), [BlockKind::ToolUse, BlockKind::ToolUse]);
    assert_eq!(tool_ids(&rows)[0], (Some("Bash"), Some("toolu-s")));
    assert_text(&rows[0], "command: ls\u{FFFD}", 14, false);
    assert_text(&rows[1], "command: ls", 11, false);
}

#[test]
fn large_tool_input_stores_at_most_the_input_limit() {
    let command = "c".repeat(4 << 20);
    let mut fields = serde_json::Map::new();
    for key in 0..100_000 {
        fields.insert(format!("k{key:06}"), json!("v"));
    }
    let content = json!([
        {"type": "tool_use", "id": "toolu-1", "name": "Bash", "input": {"command": command}},
        {"type": "tool_use", "id": "toolu-2", "name": "mcp__x", "input": fields},
    ]);
    let rows = rows_of(&content.to_string());
    let cut = format!("command: {}{MARKER}", "c".repeat(INPUT_LIMIT - 13));
    assert_text(&rows[0], &cut, 4096, true);
    let many = text(&rows[1]).expect("text");
    assert!(many.starts_with("k000000: v\nk000001: v\n"));
    assert!(many.ends_with(MARKER));
    assert!(many.len() <= INPUT_LIMIT);
    assert!(rows[1].truncated);
}

#[test]
fn tool_results_keep_the_call_id_and_the_error_flag() {
    let content = json!([
        {"type": "tool_result", "tool_use_id": "toolu-r1", "is_error": true},
        {"type": "tool_result", "tool_use_id": "toolu-r2", "is_error": false},
        {"type": "tool_result", "tool_use_id": "toolu-r3"},
        {"type": "tool_result", "tool_use_id": "toolu-r4", "is_error": "true"},
        {"type": "tool_result", "tool_use_id": "toolu-r5", "is_error": null},
        {"type": "tool_result", "tool_use_id": "toolu-r6", "is_error": 1},
        {"type": "tool_result", "tool_use_id": "", "is_error": true},
    ]);
    let rows = rows_of(&content.to_string());
    assert_eq!(kinds(&rows), [BlockKind::ToolResult; 7]);
    let flags: Vec<_> = rows.iter().map(|row| row.is_error).collect();
    let expected = [true, false, false, false, false, false, true].map(Some);
    assert_eq!(flags, expected);
    let ids: Vec<_> = tool_ids(&rows);
    let expected = [
        (None, Some("toolu-r1")),
        (None, Some("toolu-r2")),
        (None, Some("toolu-r3")),
        (None, Some("toolu-r4")),
        (None, Some("toolu-r5")),
        (None, Some("toolu-r6")),
        (None, None),
    ];
    assert_eq!(ids, expected);
}

#[test]
fn tool_results_store_their_text_items() {
    let image = json!({"type": "image", "source": {"type": "base64", "data": CANARY}});
    let item = |text: &str| json!({"type": "text", "text": text});
    let result = |content: serde_json::Value| json!({"type": "tool_result", "tool_use_id": "toolu-1", "content": content});
    let content = json!([
        result(json!("plain <system-reminder>x</system-reminder>output")),
        result(json!([item("one"), image, item("two"), {"type": "document"}, item("three")])),
        result(json!([image, item(""), item("after empty")])),
        result(json!([item("a <system-reminder>b"), item("c</system-reminder> d")])),
        result(json!([{"type": "text", "text": 5}, {"type": "text"}, item("only")])),
        result(json!([])),
        result(json!([image, image])),
        result(json!([7, {"text": CANARY}, {"type": "tool_reference", "text": CANARY}])),
        result(json!({"type": "text", "text": CANARY})),
        result(json!(5)),
        result(json!(null)),
        {"type": "tool_result", "tool_use_id": "toolu-1"},
        result(json!("")),
    ]);
    let rows = rows_of(&content.to_string());
    assert_eq!(kinds(&rows), [BlockKind::ToolResult; 13]);
    assert_text(&rows[0], "plain output", 12, false);
    assert_text(&rows[1], "one\ntwo\nthree", 13, false);
    assert_text(&rows[2], "\nafter empty", 12, false);
    // Items are joined first, so a reminder that spans two items is dropped whole.
    assert_text(&rows[3], "a  d", 4, false);
    assert_text(&rows[4], "only", 4, false);
    for row in &rows[5..] {
        assert_no_text(row);
    }
}

#[test]
fn joined_tool_result_text_grows_with_its_items_only() {
    let items: Vec<_> = (0..64_u8)
        .map(|index| json!({"type": "text", "text": char::from(b'a' + index % 26).to_string().repeat(10_000)}))
        .collect();
    let content = json!([{"type": "tool_result", "content": items}]);
    let rows = rows_of(&content.to_string());
    // 64 items of 10 000 bytes and 63 separators, before cutting.
    assert_eq!(rows[0].text_len, 640_063);
    let stored = text(&rows[0]).expect("text");
    assert_eq!(stored.len(), LIMIT);
    assert!(rows[0].truncated);
    let expected = format!("{}\n{}\n", "a".repeat(10_000), "b".repeat(10_000));
    assert!(stored.starts_with(&expected));
}

#[test]
fn a_title_is_one_block_stored_like_text() {
    let title = |text: &str| title_block(Some(&Sensitive::new(text.to_owned())));
    let long = "t".repeat(LIMIT + 3);
    let rows = [
        title("A title <system-reminder>x</system-reminder>here"),
        title(&long),
        title(""),
        title(" "),
        title_block(None),
    ];
    for row in &rows {
        assert_eq!((row.block_index, row.kind), (0, BlockKind::Title));
        assert_no_tool_columns(row);
    }
    assert_text(&rows[0], "A title here", 12, false);
    assert_text(&rows[1], &"t".repeat(LIMIT), 65_539, true);
    assert_no_text(&rows[2]);
    assert_text(&rows[3], " ", 1, false);
    assert_no_text(&rows[4]);
}

#[test]
fn tool_result_text_keeps_white_space_and_skips_bare_strings() {
    let content = json!([
        {"type": "tool_result", "content": "  padded output \n"},
        {"type": "tool_result", "content": ["bare string", {"type": "text", "text": "kept"}, "another"]},
    ]);
    let rows = rows_of(&content.to_string());
    assert_text(&rows[0], "  padded output \n", 17, false);
    assert_text(&rows[1], "kept", 4, false);
}

#[test]
fn ids_of_white_space_are_kept() {
    let content = json!([
        {"type": "tool_use", "id": " ", "name": "Bash", "input": {"command": "ls"}},
        {"type": "tool_result", "tool_use_id": "\t"},
    ]);
    let rows = rows_of(&content.to_string());
    assert_eq!(
        tool_ids(&rows),
        [(Some("Bash"), Some(" ")), (None, Some("\t"))]
    );
}

/// A database with the index schema and two messages, for the constraints of
/// `content_blocks`.
fn schema() -> Connection {
    let mut conn = Connection::open_in_memory().expect("in-memory database");
    migrate(&mut conn).expect("migration");
    for statement in [
        "INSERT INTO sources (root_path, origin, added_at) VALUES ('/r', 'default', 0)",
        "INSERT INTO files (source_id, rel_path, kind) VALUES (1, 'a.jsonl', 'main')",
        "INSERT INTO sessions (session_uuid) VALUES ('s')",
        "INSERT INTO messages (session_id, file_id, line_no, byte_offset, byte_len, type) \
         VALUES (1, 1, 1, 0, 1, 'user')",
        "INSERT INTO messages (session_id, file_id, line_no, byte_offset, byte_len, type) \
         VALUES (1, 1, 2, 2, 1, 'ai-title')",
    ] {
        conn.execute(statement, []).expect("fixture row");
    }
    conn
}

/// Inserts the columns of `row` under message `message_id` of [`schema`], with
/// `kind` as the kind name.
fn insert(
    conn: &Connection,
    message_id: i64,
    row: &BlockRow,
    kind: &str,
) -> rusqlite::Result<usize> {
    conn.execute(
        "INSERT INTO content_blocks (message_id, block_index, kind, session_id, tool_name, \
         tool_use_id, is_error, text, text_len, truncated, text_hash) \
         VALUES (?1, ?2, ?3, 1, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![
            message_id,
            row.block_index,
            kind,
            row.tool_name,
            row.tool_use_id,
            row.is_error,
            row.text.as_ref().map(Sensitive::expose),
            row.text_len,
            row.truncated,
            row.text_hash,
        ],
    )
}

/// Every kind, every tool column set and unset, and texts empty, whole and cut.
fn every_kind_of_row() -> Vec<BlockRow> {
    let content = json!([
        {"type": "text", "text": "x".repeat(LIMIT + 1)},
        {"type": "text", "text": ""},
        {"type": "thinking", "thinking": "t"},
        {"type": "tool_use", "id": "toolu-1", "name": "Bash", "input": {"command": "ls"}},
        {"type": "tool_use", "id": "", "name": ""},
        {"type": "tool_result", "tool_use_id": "toolu-1", "is_error": true, "content": "r"},
        {"type": "tool_result"},
        {"type": "image", "source": {}},
        {"type": "document"},
        7,
    ]);
    rows_of(&content.to_string())
}

#[test]
fn rows_fit_the_columns_of_the_schema() {
    let conn = schema();
    for row in every_kind_of_row() {
        let inserted = insert(&conn, 1, &row, row.kind.name());
        assert_eq!(inserted.ok(), Some(1), "block {}", row.block_index);
    }
    let title = title_block(Some(&Sensitive::new("t".repeat(LIMIT + 1))));
    assert_eq!(insert(&conn, 2, &title, title.kind.name()).ok(), Some(1));
    let count: i64 = conn
        .query_row(
            "SELECT count(DISTINCT kind) FROM content_blocks",
            [],
            |row| row.get(0),
        )
        .expect("count");
    assert_eq!(count, 7);
    // The kind CHECK is in force: a name outside it is turned down.
    let mut other = every_kind_of_row().remove(0);
    other.block_index = 100;
    assert!(insert(&conn, 1, &other, "texts").is_err());
}

#[test]
fn string_results_and_contents_match_the_copying_rules() {
    let mut seen = Kinds::default();
    for seed in 0..RANDOM_CASES {
        let mut rng = SplitMix64::new(seed);
        let text = random_text(&mut rng, LIMIT);
        let json = json_string(&mut rng, &text);
        let raw = RawValue::from_string(json.clone()).expect("JSON");
        let expected = reference_stored_text(&lossy_string(&raw).expect("a string"));
        let message = rows_of(&json);
        assert_eq!(kinds(&message), [BlockKind::Text], "seed {seed}");
        assert!(stores(&message[0], &expected), "seed {seed}");
        let result = rows_of(&tool_result_of(&json));
        assert_eq!(kinds(&result), [BlockKind::ToolResult], "seed {seed}");
        assert!(stores(&result[0], &expected), "seed {seed}");
        seen.add(&expected);
    }
    seen.assert_all_seen();
}

#[test]
fn tool_result_lists_match_the_copying_rules() {
    let mut seen = Kinds::default();
    for seed in 0..RANDOM_CASES {
        let mut rng = SplitMix64::new(seed);
        let list = random_list(&mut rng, LIMIT);
        seen.add(&assert_result_like_copied(&list, &format!("seed {seed}")));
    }
    seen.assert_all_seen();
    // Every odd item once, each after a text item; a reminder spans the last two.
    let text = r#"{"type":"text","text":"t"}"#;
    let mut items: Vec<&str> = ODD_ITEMS.iter().flat_map(|odd| [text, *odd]).collect();
    items.extend([
        r#"{"type":"text","text":"a <system-reminder>b"}"#,
        r#"{"type":"text","text":"c</system-reminder> d"}"#,
    ]);
    assert_result_like_copied(&format!("[{}]", items.join(",")), "every odd item");
    let item = |index: usize| format!(r#"{{"type":"text","text":"item {index}"}}"#);
    for count in [4095, 4096, 4097, 5000] {
        let items: Vec<String> = (0..count).map(item).collect();
        assert_result_like_copied(&format!("[{}]", items.join(",")), &format!("{count} items"));
    }
    let skipped_only = format!("[{}{}]", "7,".repeat(4096), item(0));
    assert_result_like_copied(&skipped_only, "a text item past the limit");
}

#[test]
fn items_past_the_list_limit_are_counted_when_the_text_is_cut_too() {
    // The first item alone is longer than the stored text limit.
    let long = format!(r#"{{"type":"text","text":"{}"}}"#, "x".repeat(LIMIT + 10));
    let short = r#"{"type":"text","text":"y"}"#;
    for (items, dropped) in [(4097, 1), (5000, 904)] {
        let mut list = vec![long.as_str()];
        list.extend([short; 5000].iter().copied().take(items - 1));
        let content = format!("[{}]", list.join(","));
        let (rows, counters) = rows_and_counters(&tool_result_of(&content));
        // The long item, then 4095 short items read, each after a separator.
        let len = i64::try_from(LIMIT + 10 + 2 * 4095).expect("a length");
        assert_text(&rows[0], &"x".repeat(LIMIT), len, true);
        assert_eq!(counters.dropped_result_items, dropped, "{items} items");
        assert_result_like_copied(&content, &format!("{items} items"));
    }
}

#[test]
fn only_the_text_key_of_a_text_item_holds_its_text() {
    let content = json!([
        {"type": "text", "text": "kept", "texts": "other key", "text2": "other key"},
        {"type": "text", "texts": "other key"},
        {"type": "text", "text_x": "other key"},
        {"type": "text", "text": true},
        {"type": "text", "text": {"text": "nested"}},
        {"type": "text", "text": ["listed"]},
        {"type": "text", "text": "last"},
    ]);
    let rows = rows_of(&tool_result_of(&content.to_string()));
    // Items without text of their own are no text items: no separator stands for them.
    assert_text(&rows[0], "kept\nlast", 9, false);
}
