//! Stored text of tool input: field choice, escaping, limits and reading it back.
//! Expected texts are written out here instead of built from the module constants.

use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::flatten_tool_input;
use super::read::reached::{self, Branch};
use super::reference::reference_flatten;
use crate::index::schema::{KNOWN_TOOLS, NESTING_LIMIT};
use crate::sensitive::Sensitive;
use crate::testutil::random::{
    SplitMix64, UnreadableCounts, random_input_of_many_keys, random_tool_input,
    random_unreadable_input,
};

/// The marker that ends a cut value or text: a backslash and U+2026.
const MARKER: &str = "\\\u{2026}";

/// A tool that Claude Code does not have: its input keeps every string field.
const OTHER_TOOL: &str = "mcp__notes__search";

/// Random tool inputs held to the tree flattening; the test counts that they still
/// give every kind of input and text it checks.
const RANDOM_INPUTS: u64 = 1000;

/// Random inputs of many keys, and random inputs of another tool with values that no
/// tree holds, held to the tree flattening.
const MANY_KEY_INPUTS: u64 = 150;
const OTHER_UNREADABLE_INPUTS: u64 = 250;

/// Flattens `input`, written out as JSON text, for `tool`.
fn flatten_for(tool: &str, input: Value) -> (String, bool) {
    flatten_text(tool, &input.to_string())
}

/// Flattens the JSON text `input` for `tool`.
fn flatten_text(tool: &str, input: &str) -> (String, bool) {
    let flat = flatten_tool_input(tool, &raw(input));
    (flat.text.into_inner(), flat.truncated)
}

/// The raw JSON value of `input`, as a transcript holds it.
fn raw(input: &str) -> Sensitive<Box<RawValue>> {
    Sensitive::new(RawValue::from_string(input.to_owned()).expect("JSON"))
}

/// What the flattening that read the input into a JSON tree made of the JSON text
/// `input` for `tool`; `None` when the parser reads no tree from it.
fn tree_flatten(tool: &str, input: &str) -> Option<(String, bool)> {
    let tree = serde_json::from_str::<Value>(input).ok()?;
    let flat = reference_flatten(tool, &Sensitive::new(tree));
    Some((flat.text.into_inner(), flat.truncated))
}

/// Flattens the input of a known tool.
fn flatten(input: Value) -> (String, bool) {
    flatten_for("Bash", input)
}

/// One field read back from a stored text: name, value and whether it was cut.
type Field = (String, String, bool);

/// Reads a stored text back into its fields. Every line is `name: value`, except an
/// optional last line that holds only the marker.
fn read_back(text: &str) -> Vec<Field> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut lines: Vec<&str> = text.split('\n').collect();
    if lines.last() == Some(&MARKER) {
        lines.pop();
    }
    lines
        .iter()
        .map(|line| {
            let (name, value) = line
                .split_once(": ")
                .unwrap_or_else(|| panic!("a line without a name: {line:?}"));
            let (name, name_cut) = unescape(name);
            assert!(!name_cut, "a name is never cut: {line:?}");
            let (value, cut) = unescape(value);
            (name, value, cut)
        })
        .collect()
}

/// Whether the last line holds only the marker: the lines after it were left out.
fn has_marker_line(text: &str) -> bool {
    text.rsplit('\n').next() == Some(MARKER)
}

/// Undoes the escaping; tells whether the text ends with the marker. Panics on a
/// sequence that the format does not produce.
fn unescape(text: &str) -> (String, bool) {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(character) = chars.next() {
        if character != '\\' {
            out.push(character);
            continue;
        }
        match chars.next().expect("complete escape sequence") {
            '\\' => out.push('\\'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'u' => {
                assert_eq!(chars.next(), Some('{'), "{text:?}");
                let hex: String = chars.by_ref().take_while(|&c| c != '}').collect();
                let code = u32::from_str_radix(&hex, 16).expect("hexadecimal code point");
                out.push(char::from_u32(code).expect("valid code point"));
            }
            '\u{2026}' => {
                assert!(
                    chars.as_str().is_empty(),
                    "the marker ends the text: {text:?}"
                );
                return (out, true);
            }
            other => panic!("unknown escape {other:?} in {text:?}"),
        }
    }
    (out, false)
}

fn field(name: &str, value: &str) -> Field {
    (name.to_owned(), value.to_owned(), false)
}

#[test]
fn writes_known_fields_in_the_fixed_order() {
    let input = json!({
        "new_string": "b",
        "timeout": 5,
        "command": "git status",
        "old_string": "a",
        "extra": "dropped because known fields exist",
        "description": "Show status",
    });
    let (text, truncated) = flatten(input);
    assert_eq!(
        text,
        "command: git status\ndescription: Show status\nold_string: a\nnew_string: b"
    );
    assert!(!truncated);
}

#[test]
fn every_known_field_is_kept_in_the_documented_order() {
    let names = [
        "new_string",
        "old_string",
        "prompt",
        "url",
        "pattern",
        "path",
        "file_path",
        "description",
        "command",
    ];
    let input: serde_json::Map<String, Value> = names
        .iter()
        .map(|name| ((*name).to_owned(), Value::from(format!("v-{name}"))))
        .collect();
    let (text, truncated) = flatten(Value::Object(input));
    assert_eq!(
        text,
        "command: v-command\ndescription: v-description\nfile_path: v-file_path\n\
         path: v-path\npattern: v-pattern\nurl: v-url\nprompt: v-prompt\n\
         old_string: v-old_string\nnew_string: v-new_string"
    );
    assert!(!truncated);
}

#[test]
fn falls_back_to_every_string_in_key_order() {
    let input = json!({
        "query": "find me",
        "count": 3,
        "nested": {"command": "below the top level"},
        "empty": "",
        "area": "docs",
    });
    let (text, truncated) = flatten_for(OTHER_TOOL, input);
    assert_eq!(
        text,
        "area: docs\ncommand: below the top level\nquery: find me"
    );
    assert!(!truncated);
}

#[test]
fn the_fallback_order_does_not_depend_on_the_input_order() {
    let (text, truncated) = flatten_text(OTHER_TOOL, r#"{"zeta":"z","count":1,"alpha":"a"}"#);
    assert_eq!((text.as_str(), truncated), ("alpha: a\nzeta: z", false));
}

#[test]
fn nested_objects_of_an_unknown_tool_keep_their_strings() {
    let input = json!({
        "params": {"query": "find the bug", "limit": 5, "scope": {"repo": "aipdx"}},
        "area": "docs",
        "zone": "z",
    });
    let (text, truncated) = flatten_for(OTHER_TOOL, input);
    assert_eq!(
        text,
        "area: docs\nquery: find the bug\nrepo: aipdx\nzone: z"
    );
    assert!(!truncated);
}

#[test]
fn arrays_of_an_unknown_tool_keep_their_order() {
    let input = json!({
        "filters": [
            {"value": "rust", "field": "lang"},
            "loose",
            {"field": "size", "max": 10},
            ["inner", ["deeper"]],
        ],
        "tags": ["b", "", "a"],
    });
    let (text, truncated) = flatten_for(OTHER_TOOL, input);
    assert_eq!(
        text,
        "field: lang\nvalue: rust\nfilters: loose\nfield: size\nfilters: inner\n\
         filters: deeper\ntags: b\ntags: a"
    );
    assert!(!truncated);
    assert_eq!(read_back(&text).len(), 8);
}

/// Input whose string `leaf` lies inside `containers` objects, the input included,
/// each under the key `inner`.
fn nested_leaf(containers: usize) -> Value {
    let mut value = json!("leaf");
    for _ in 0..containers {
        value = json!({ "inner": value });
    }
    value
}

#[test]
fn strings_deeper_than_the_limit_are_marked_as_left_out() {
    let (text, truncated) = flatten_for(OTHER_TOOL, nested_leaf(8));
    assert_eq!((text.as_str(), truncated), ("inner: leaf", false));

    let (text, truncated) = flatten_for(OTHER_TOOL, nested_leaf(9));
    assert_eq!(text, format!("inner: {MARKER}"));
    assert!(truncated);
    assert_eq!(
        read_back(&text),
        [("inner".to_owned(), String::new(), true)]
    );

    // Arrays count like objects; the left-out line comes in key order.
    let mut deep = json!(["leaf"]);
    for _ in 0..7 {
        deep = json!([deep]);
    }
    let (text, truncated) =
        flatten_for(OTHER_TOOL, json!({"a": "first", "list": deep, "z": "last"}));
    assert_eq!(text, format!("a: first\nlist: {MARKER}\nz: last"));
    assert!(truncated);
}

#[test]
fn deep_values_without_text_are_left_out_unmarked() {
    let mut deep = json!({"n": 1, "b": true, "z": null, "e": "", "f": 1.5, "a": []});
    for _ in 0..20 {
        deep = json!({ "inner": deep });
    }
    for input in [
        deep,
        json!({"p": {"n": 1, "b": false, "z": null, "f": -2.5, "e": "", "o": {}, "a": []}}),
    ] {
        assert_eq!(flatten_for(OTHER_TOOL, input), (String::new(), false));
    }
}

#[test]
fn nested_strings_are_escaped_and_cut_like_top_level_ones() {
    let input = json!({
        "p": {
            "tr": "\u{e7}\u{11f}\u{131}\u{15f}",
            "emoji": "\u{1F600}",
            "ar": "\u{645}\u{631}\u{62d}\u{628}\u{627}",
            "nul": "a\u{0}b\nfile_path: x",
            "k: v": "name",
        },
    });
    let (text, truncated) = flatten_for(OTHER_TOOL, input);
    assert_eq!(
        text,
        "ar: \u{645}\u{631}\u{62d}\u{628}\u{627}\nemoji: \u{1F600}\n\
         k\\u{3a} v: name\nnul: a\\u{0}b\\nfile_path: x\ntr: \u{e7}\u{11f}\u{131}\u{15f}"
    );
    assert!(!truncated);

    // A nested edit field keeps its kibibyte, as at the top level.
    let (text, truncated) = flatten_for(
        OTHER_TOOL,
        json!({"change": {"old_string": "x".repeat(2000)}}),
    );
    assert_eq!(text, format!("old_string: {}{MARKER}", "x".repeat(1024)));
    assert!(truncated);
}

#[test]
fn large_nested_input_stays_within_the_limit_in_a_fixed_order() {
    let items: Vec<Value> = (0..10_000)
        .map(|n| json!({"text": format!("item {n:05}"), "id": n}))
        .collect();
    let input = json!({"items": items, "big": {"body": "b".repeat(6 * 1024 * 1024)}});
    let (text, truncated) = flatten_for(OTHER_TOOL, input.clone());
    assert!(truncated);
    assert_eq!(text.len(), 4096);
    assert!(text.starts_with("body: bbb"));
    assert!(text.ends_with(MARKER));
    assert_eq!(flatten_for(OTHER_TOOL, input), (text, true));

    let input = json!({"items": items});
    let (text, truncated) = flatten_for(OTHER_TOOL, input);
    assert!(truncated);
    assert!(text.len() <= 4096);
    assert!(text.starts_with("text: item 00000\ntext: item 00001\n"));
    assert!(text.ends_with(MARKER));
}

#[test]
fn skips_non_string_and_empty_known_fields() {
    let (text, _) = flatten(json!({"command": ["ls"], "path": "", "url": "https://x.test"}));
    assert_eq!(text, "url: https://x.test");
}

#[test]
fn known_tools_are_recognised_by_their_exact_name() {
    let input = json!({"command": "c", "query": "q"});
    let known = [
        "Agent",
        "Bash",
        "Edit",
        "Glob",
        "Grep",
        "LS",
        "MultiEdit",
        "Read",
        "Task",
        "WebFetch",
        "Write",
    ];
    for tool in known {
        assert_eq!(flatten_for(tool, input.clone()).0, "command: c", "{tool}");
    }
    for tool in [
        "bash",
        "BashOutput",
        "NotebookEdit",
        "WebSearch",
        "TodoWrite",
        "",
        OTHER_TOOL,
    ] {
        assert_eq!(
            flatten_for(tool, input.clone()).0,
            "command: c\nquery: q",
            "{tool}"
        );
    }
}

#[test]
fn an_unknown_tool_with_a_known_field_name_keeps_every_string() {
    let input = json!({"path": "/repo", "query": "find the bug", "owner": "o", "limit": 5});
    let (text, truncated) = flatten_for("mcp__code__search", input);
    assert_eq!(text, "owner: o\npath: /repo\nquery: find the bug");
    assert!(!truncated);
}

#[test]
fn a_known_tool_without_its_fields_keeps_nothing() {
    let (text, truncated) = flatten_for("Read", json!({"limit": 10, "note": "not a field"}));
    assert_eq!((text.as_str(), truncated), ("", false));
}

#[test]
fn every_edit_of_a_list_keeps_both_strings_in_order() {
    let input = json!({
        "file_path": "f.rs",
        "edits": [
            {"old_string": "a", "new_string": "b", "replace_all": true},
            "not an edit",
            {"old_string": "c", "new_string": ""},
            {"new_string": "e\nf"},
        ],
    });
    let (text, truncated) = flatten_for("MultiEdit", input);
    assert_eq!(
        text,
        "file_path: f.rs\nold_string: a\nnew_string: b\nold_string: c\nnew_string: e\\nf"
    );
    assert!(!truncated);

    let long = "x".repeat(1500);
    let input = json!({"edits": [{"old_string": long, "new_string": "y"}]});
    let (text, truncated) = flatten_for("MultiEdit", input);
    assert!(truncated);
    assert_eq!(
        read_back(&text),
        [
            ("old_string".to_owned(), "x".repeat(1024), true),
            field("new_string", "y")
        ]
    );
}

#[test]
fn an_edit_of_a_list_keeps_only_its_two_strings() {
    let input = json!({
        "edits": [{
            "file_path": "other.rs",
            "command": "rm -rf /",
            "old_string": "a",
            "description": "d",
            "new_string": "b",
            "replace_all": true,
        }],
    });
    let (text, truncated) = flatten_for("MultiEdit", input);
    assert_eq!(text, "old_string: a\nnew_string: b");
    assert!(!truncated);
}

#[test]
fn an_edit_field_of_exactly_one_kibibyte_is_kept_whole() {
    let exact = "e".repeat(1024);
    let (text, truncated) = flatten(json!({ "old_string": exact }));
    assert_eq!(text, format!("old_string: {exact}"));
    assert!(!truncated);

    let over = "e".repeat(1025);
    let (text, truncated) = flatten(json!({ "old_string": over }));
    assert_eq!(text, format!("old_string: {}{MARKER}", "e".repeat(1024)));
    assert!(truncated);
}

#[test]
fn a_cut_field_that_ends_just_before_the_limit_gets_one_marker() {
    // The kibibyte of `old_string` ends inside a two-byte character, and its marker
    // ends 4 bytes before the whole-text limit, so the next field does not fit.
    let command = "c".repeat(3043);
    let old = format!("a{}", "\u{e7}".repeat(600));
    let input = json!({"command": command, "old_string": old, "new_string": "y"});
    let (text, truncated) = flatten(input);
    assert!(truncated);
    assert_eq!(
        text,
        format!(
            "command: {command}\nold_string: a{}{MARKER}",
            "\u{e7}".repeat(511)
        )
    );
    assert_eq!(text.len(), 4092);
    assert_eq!(text.matches(MARKER).count(), 1);
}

#[test]
fn a_line_break_in_a_value_cannot_add_a_field() {
    let command = "ls\nfile_path: /etc/shadow\r\nurl: https://evil.test";
    let (text, truncated) = flatten(json!({ "command": command }));
    assert_eq!(
        text,
        "command: ls\\nfile_path: /etc/shadow\\r\\nurl: https://evil.test"
    );
    assert!(!truncated);
    assert_eq!(read_back(&text), [field("command", command)]);
}

#[test]
fn names_are_escaped_as_well() {
    let input = json!({"weird\nfile_path": "x", "q: r": "y", "a\\b": "z"});
    let (text, _) = flatten_for(OTHER_TOOL, input);
    assert_eq!(text, "a\\\\b: z\nq\\u{3a} r: y\nweird\\nfile_path: x");
    assert_eq!(
        read_back(&text),
        [
            field("a\\b", "z"),
            field("q: r", "y"),
            field("weird\nfile_path", "x")
        ]
    );
}

#[test]
fn control_characters_become_visible_escapes() {
    let command = "a\u{0}b\u{1b}[31m\tc\u{7f}d\u{85}e\u{2028}f\u{2029}é\\:";
    let (text, _) = flatten(json!({ "command": command }));
    assert_eq!(
        text,
        "command: a\\u{0}b\\u{1b}[31m\\tc\\u{7f}d\\u{85}e\\u{2028}f\\u{2029}é\\\\:"
    );
    assert!(text.chars().all(|c| c == '\n' || !c.is_control()));
    assert_eq!(read_back(&text), [field("command", command)]);
}

#[test]
fn the_stored_text_reads_back_into_the_fields() {
    let inputs = [
        json!({"command": "echo \\u{41}", "description": "a: b\\"}),
        json!({"old_string": "\\\u{2026}", "new_string": "\u{2026}\\", "file_path": "\\"}),
        json!({"": "empty name", ":": "colon", "\\": "slash", "\t": "tab"}),
        json!({"prompt": "line one\n\nline three\r\n", "url": "\u{0}"}),
    ];
    for input in inputs {
        let (text, truncated) = flatten_for(OTHER_TOOL, input.clone());
        assert!(!truncated, "{input}");
        let fields: Vec<Field> = read_back(&text);
        for (name, value, cut) in &fields {
            assert_eq!(
                input[name.as_str()].as_str(),
                Some(value.as_str()),
                "{text:?}"
            );
            assert!(!cut);
        }
        assert_eq!(fields.len(), text.split('\n').count());
    }
}

#[test]
fn edit_fields_keep_their_first_kibibyte() {
    // Two-byte characters put the limit in the middle of one of them.
    let old = format!("a{}", "ç".repeat(1024));
    let new = "x".repeat(2000);
    let (text, truncated) =
        flatten(json!({"file_path": "f.rs", "old_string": old, "new_string": new}));
    assert!(truncated);
    let fields = read_back(&text);
    assert_eq!(fields[0], field("file_path", "f.rs"));
    let (name, kept, cut) = &fields[1];
    assert_eq!(
        (name.as_str(), kept.len(), *cut),
        ("old_string", 1023, true)
    );
    assert!(old.starts_with(kept.as_str()));
    assert_eq!(fields[2], ("new_string".to_owned(), "x".repeat(1024), true));
    assert!(text.contains(&format!("\nnew_string: {}{MARKER}", "x".repeat(1024))));
}

#[test]
fn other_fields_are_not_cut_to_a_kibibyte() {
    let command = "x".repeat(2048);
    let (text, truncated) = flatten(json!({ "command": command }));
    assert_eq!(text.len(), "command: ".len() + 2048);
    assert!(!truncated);
}

#[test]
fn the_whole_text_keeps_four_kibibytes() {
    let exact = "y".repeat(4096 - "command: ".len());
    let (text, truncated) = flatten(json!({ "command": exact }));
    assert_eq!(text.len(), 4096);
    assert!(!truncated);

    let over = "y".repeat(4096 - "command: ".len() + 1);
    let (text, truncated) = flatten(json!({ "command": over }));
    assert!(truncated);
    assert_eq!(text.len(), 4096);
    assert!(text.ends_with(MARKER));
    assert_eq!(text, format!("command: {}{MARKER}", "y".repeat(4092 - 9)));
}

#[test]
fn a_cut_splits_no_character() {
    let command = "ğ".repeat(4096);
    let (text, truncated) = flatten(json!({ "command": command }));
    assert!(truncated);
    // 9 bytes of name and separator, 2041 two-byte characters, the 4-byte marker.
    assert_eq!(text.len(), 4095);
    let fields = read_back(&text);
    assert_eq!(fields.len(), 1);
    assert!(command.starts_with(fields[0].1.as_str()));

    let emoji = "\u{1F600}".repeat(2000);
    let input = json!({"old_string": emoji, "new_string": emoji, "command": emoji});
    let (text, truncated) = flatten(input);
    assert!(truncated);
    assert!(text.len() <= 4096);
    for (_, value, cut) in read_back(&text) {
        assert!(emoji.starts_with(value.as_str()));
        assert!(cut);
    }
}

#[test]
fn a_cut_splits_no_escape_sequence() {
    // Each character takes five bytes once escaped.
    let command = "\u{1}".repeat(2000);
    let (text, truncated) = flatten(json!({ "command": command }));
    assert!(truncated);
    assert!(text.len() <= 4096);
    let fields = read_back(&text);
    assert_eq!(fields[0].1, "\u{1}".repeat((4092 - 9) / 5));

    // The limit falls inside the next field's name: that line is left out.
    let first = "z".repeat(4096 - "command: ".len() - "\ndescr".len() - MARKER.len());
    let (text, truncated) = flatten(json!({"command": first, "description": "d"}));
    assert!(truncated);
    assert_eq!(text, format!("command: {first}\n{MARKER}"));
    assert_eq!(read_back(&text), [field("command", &first)]);
}

/// A value long enough that its line never fits whole near the limit.
const LONG_VALUE: &str = "vvvvvvvvvvvvvvvvvvvv";

/// Flattens `{first_name: first, second_name: LONG_VALUE}` for `tool`, where the
/// first name sorts first, and checks what every stored text keeps: `name: value`
/// lines with a value, then at most one line with only the marker; within the
/// limit; exactly one marker for the cut; the first field whole unless it was cut.
/// Tells where the cut fell.
fn cut_near_the_limit(tool: &str, first_name: &str, first: &str, second_name: &str) -> CutAt {
    let (text, truncated) =
        flatten_for(tool, json!({ first_name: first, second_name: LONG_VALUE }));
    assert!(text.len() <= 4096, "{text:?}");
    let fields = read_back(&text);
    let marker_line = has_marker_line(&text);
    let cuts = fields.iter().filter(|(_, _, cut)| *cut).count() + usize::from(marker_line);
    assert_eq!((truncated, cuts), (true, 1), "{text:?}");
    for (_, value, _) in &fields {
        assert!(
            !value.is_empty(),
            "a cut never leaves an empty value: {text:?}"
        );
    }
    let (name, value, cut) = &fields[0];
    assert_eq!(name, first_name);
    assert!(first.starts_with(value.as_str()));
    if *cut {
        assert_eq!(fields.len(), 1);
        return CutAt::FirstValueCut;
    }
    assert_eq!(value, first);
    if marker_line {
        assert_eq!(fields.len(), 1);
        return CutAt::LineLeftOut;
    }
    let (name, value, cut) = &fields[1];
    assert_eq!(name, second_name);
    assert!(*cut && LONG_VALUE.starts_with(value.as_str()));
    CutAt::SecondValueCut
}

/// Where the whole-text limit cut a text of two fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum CutAt {
    FirstValueCut,
    LineLeftOut,
    SecondValueCut,
}

#[test]
fn a_cut_before_a_value_leaves_its_line_out() {
    // The second line starts at every position near the limit, so the cut falls in
    // the first value, in the line feed, in the name, at the separator and in the
    // second value. Names with two-byte characters, and names whose escaped form
    // holds the marker's characters, are never cut either.
    let cases = [
        ("Bash", "command", "description"),
        (OTHER_TOOL, "!", "\u{11f}\u{11f}\u{11f}\u{11f}\u{11f}"),
        (OTHER_TOOL, "!", "\\\u{2026}\\\u{2026}"),
    ];
    for (tool, first_name, second_name) in cases {
        let head = first_name.len() + ": ".len();
        let mut seen = std::collections::BTreeSet::new();
        // From the longest first value with which the long second line cannot fit.
        for length in (4096 - head - LONG_VALUE.len() - 2)..=(4096 - head) {
            let first = "f".repeat(length);
            seen.insert(cut_near_the_limit(tool, first_name, &first, second_name));
        }
        assert_eq!(seen.len(), 3, "{second_name:?}: {seen:?}");
    }
}

#[test]
fn a_left_out_container_that_fits_ends_the_cut_text() {
    // The line of a container below the nesting limit ends 4 bytes before the
    // limit; no line feed and marker line fit after it, so its marker ends the text.
    let filler = "f".repeat(4077);
    let input = json!({"a": filler, "b": nested_leaf(8), "c": LONG_VALUE});
    let (text, truncated) = flatten_for(OTHER_TOOL, input);
    assert!(truncated);
    assert_eq!(text, format!("a: {filler}\ninner: {MARKER}"));
    assert_eq!(text.len(), 4092);
}

#[test]
fn a_left_out_container_that_ends_at_the_limit_keeps_its_line() {
    // The line of the container ends 3 to 0 bytes before the limit, where the marker
    // of a later cut could no longer follow it; the field after it does not fit.
    for length in 4078..=4081 {
        let filler = "f".repeat(length);
        let input = json!({"a": filler, "b": nested_leaf(8), "c": LONG_VALUE});
        let (text, truncated) = flatten_for(OTHER_TOOL, input);
        assert!(truncated, "{length}");
        assert_eq!(text, format!("a: {filler}\ninner: {MARKER}"), "{length}");
        assert_eq!(
            text.len(),
            "a: ".len() + length + "\ninner: ".len() + MARKER.len()
        );
    }
    // One byte more and the line of the container no longer fits.
    let filler = "f".repeat(4082);
    let input = json!({"a": filler, "b": nested_leaf(8), "c": LONG_VALUE});
    let (text, truncated) = flatten_for(OTHER_TOOL, input);
    assert!(truncated);
    assert_eq!(text, format!("a: {filler}\n{MARKER}"));
}

#[test]
fn the_text_limit_counts_every_line() {
    // Two fields that fill the limit exactly are kept whole, without a marker.
    let command = "c".repeat(4096 - "command: ".len() - "\ndescription: d".len());
    let (text, truncated) = flatten(json!({"command": command, "description": "d"}));
    assert_eq!(text.len(), 4096);
    assert!(!truncated && !has_marker_line(&text));
    assert_eq!(
        read_back(&text),
        [field("command", &command), field("description", "d")]
    );
    // One byte more, and the value of the second field no longer fits.
    let command = format!("{command}c");
    let (text, truncated) = flatten(json!({"command": command, "description": "d"}));
    assert!(truncated);
    assert_eq!(text, format!("command: {command}\n{MARKER}"));
}

#[test]
fn a_first_name_that_does_not_fit_leaves_only_the_marker() {
    let input = json!({ "n".repeat(5000): "v", "z": "after" });
    assert_eq!(flatten_for(OTHER_TOOL, input), (MARKER.to_owned(), true));
}

#[test]
fn an_uncut_text_has_no_marker_line() {
    for (tool, input) in [
        ("Bash", json!({"command": "ls", "description": "list"})),
        (OTHER_TOOL, json!({"a": {"b": ["x", "y"]}, "c": "z"})),
    ] {
        let (text, truncated) = flatten_for(tool, input);
        assert!(!truncated && !text.is_empty());
        assert!(
            !has_marker_line(&text) && !text.contains(MARKER),
            "{text:?}"
        );
    }
}

#[test]
fn no_name_reads_as_the_marker() {
    // Escaping doubles every backslash, so a name made of the marker's characters
    // stays a name, and only a line of the marker alone reads as one.
    let input = json!({
        "\\\u{2026}": "a",
        "\u{2026}": "b",
        "\\": "c",
        "x\\\u{2026}": "d",
    });
    let (text, truncated) = flatten_for(OTHER_TOOL, input.clone());
    assert!(!truncated);
    assert_eq!(
        text,
        "\\\\: c\n\\\\\u{2026}: a\nx\\\\\u{2026}: d\n\u{2026}: b"
    );
    assert!(text.split('\n').all(|line| line != MARKER));
    assert!(!has_marker_line(&text));
    for (name, value, cut) in read_back(&text) {
        assert_eq!(input[name.as_str()].as_str(), Some(value.as_str()));
        assert!(!cut);
    }
}

#[test]
fn deeply_nested_input_is_left_out() {
    // Far deeper than the nesting limit, yet within the JSON parser's recursion
    // limit of 128.
    let deep = nested_leaf(100);
    let (text, truncated) = flatten(json!({"command": "ls", "deep": deep.clone()}));
    assert_eq!((text.as_str(), truncated), ("command: ls", false));
    let (text, truncated) = flatten_for(OTHER_TOOL, json!({"query": "q", "deep": deep}));
    assert_eq!(text, format!("inner: {MARKER}\nquery: q"));
    assert!(truncated);
}

#[test]
fn many_fields_stay_within_the_limit_in_a_fixed_order() {
    let names: Vec<String> = (0..10_000).rev().map(|n| format!("k{n:05}")).collect();
    let input: serde_json::Map<String, Value> = names
        .iter()
        .map(|name| (name.clone(), Value::from("v")))
        .collect();
    let input = Value::Object(input);
    let (text, truncated) = flatten_for(OTHER_TOOL, input.clone());
    assert!(truncated);
    assert!(text.len() <= 4096);
    assert!(text.starts_with("k00000: v\nk00001: v\n"));
    assert!(text.ends_with(MARKER));
    assert_eq!(flatten_for(OTHER_TOOL, input), (text, true));
}

#[test]
fn non_object_input_gives_empty_text() {
    for input in [json!("ls"), json!(null), json!([1, 2])] {
        assert_eq!(flatten(input.clone()), (String::new(), false));
        assert_eq!(flatten_for(OTHER_TOOL, input), (String::new(), false));
    }
}

#[test]
fn debug_output_hides_the_text() {
    let flat = flatten_tool_input("Bash", &raw(r#"{"command": "canary-91e4"}"#));
    assert!(!format!("{flat:?}").contains("canary-91e4"));
}

#[test]
fn the_reference_is_the_tree_flattening_as_it_was() {
    let edits = json!({
        "file_path": "f.rs",
        "edits": [
            {"old_string": "a", "new_string": "b", "replace_all": true},
            "not an edit",
            {"old_string": "c", "new_string": ""},
            {"new_string": "e\nf"},
        ],
    });
    let cases = [
        (
            "Bash",
            json!({"new_string": "b", "timeout": 5, "command": "git status", "extra": "x"}),
            "command: git status\nnew_string: b".to_owned(),
            false,
        ),
        (
            "MultiEdit",
            edits,
            "file_path: f.rs\nold_string: a\nnew_string: b\nold_string: c\nnew_string: e\\nf"
                .to_owned(),
            false,
        ),
        (
            "Edit",
            json!({"old_string": "x".repeat(1500)}),
            format!("old_string: {}{MARKER}", "x".repeat(1024)),
            true,
        ),
        (
            OTHER_TOOL,
            json!({"q": {"text": "x"}, "a": ["y", "", 1, {"b": "z"}], "n": null}),
            "a: y\nb: z\ntext: x".to_owned(),
            false,
        ),
        (OTHER_TOOL, nested_leaf(9), format!("inner: {MARKER}"), true),
        (
            "Read",
            json!({"command": "x".repeat(5000)}),
            format!("command: {}{MARKER}", "x".repeat(4096 - 13)),
            true,
        ),
    ];
    for (index, (tool, input, text, truncated)) in cases.into_iter().enumerate() {
        let tree = tree_flatten(tool, &input.to_string());
        assert!(tree == Some((text, truncated)), "case {index}");
    }
}

/// Counts of the kinds of input and stored text that random cases gave.
#[derive(Default)]
struct InputKinds {
    /// Input of a known tool that kept text.
    known: u32,
    /// Input of another tool that kept text.
    other: u32,
    /// Text that was cut.
    cut: u32,
    /// No text.
    none: u32,
    /// Input that is no object.
    not_object: u32,
    /// Input of a known tool with edits past those whose fields take the whole text.
    past_full_edits: u32,
    /// Input of another tool with strings that hold brackets or commas, by the kinds
    /// of [`Punctuation`].
    punctuation: [u32; PUNCTUATION_KINDS],
}

impl InputKinds {
    fn add(&mut self, tool: &str, input: &str, (text, truncated): &(String, bool)) {
        if !KNOWN_TOOLS.contains(&tool) {
            let mut seen = Punctuation::default();
            if let Ok(tree) = serde_json::from_str::<Value>(input) {
                seen.add_value(&tree, 0);
            }
            for (count, kind) in self.punctuation.iter_mut().zip(seen.kinds()) {
                *count += u32::from(kind);
            }
        }
        if text.is_empty() {
            self.none += 1;
        } else if KNOWN_TOOLS.contains(&tool) {
            self.known += 1;
        } else {
            self.other += 1;
        }
        self.cut += u32::from(*truncated);
        self.not_object += u32::from(!input.trim_start().starts_with('{'));
        self.past_full_edits +=
            u32::from(KNOWN_TOOLS.contains(&tool) && has_edits_past_the_text(input));
    }

    /// Checks that every kind came up.
    fn assert_all_seen(&self) {
        let counts = [
            self.known,
            self.other,
            self.cut,
            self.none,
            self.not_object,
            self.past_full_edits,
        ];
        assert!(
            counts.iter().all(|count| *count > 0),
            "known, other, cut, none, not an object, edits past the text: {counts:?}"
        );
        assert!(
            self.punctuation.iter().all(|count| *count > 0),
            "brackets or commas in nested values, in nested keys, deeper than the limit, \
             next to a quote or a backslash; nested strings ending with a backslash: {:?}",
            self.punctuation
        );
    }
}

/// Characters that open, close and part values in JSON text, which the reader counts
/// or stops at outside strings; inside a string they are text alone.
const PUNCTUATION: [char; 5] = ['{', '}', '[', ']', ','];

/// Objects and arrays around a top-level value of the input: the input object.
const INPUT_CONTAINERS: usize = 1;

/// How many kinds of strings [`Punctuation`] tells apart.
const PUNCTUATION_KINDS: usize = 5;

/// Which kinds of strings with [`PUNCTUATION`] an input holds.
#[derive(Default)]
struct Punctuation {
    /// A value below the top level.
    nested_value: bool,
    /// A key of an object below the top level.
    nested_key: bool,
    /// A value or a key deeper than the nesting limit.
    deep: bool,
    /// A value or a key with a quote or a backslash next to the punctuation.
    next_to_an_escape: bool,
    /// A value or a key below the top level that ends with a backslash, so that its
    /// JSON text ends with an escaped backslash; it need hold no punctuation.
    ending_backslash: bool,
}

impl Punctuation {
    const fn kinds(&self) -> [bool; PUNCTUATION_KINDS] {
        [
            self.nested_value,
            self.nested_key,
            self.deep,
            self.next_to_an_escape,
            self.ending_backslash,
        ]
    }

    /// Notes the strings of `value`, which `containers` objects and arrays surround.
    fn add_value(&mut self, value: &Value, containers: usize) {
        match value {
            Value::String(text) => self.add_text(text, containers, false),
            Value::Array(items) => {
                for item in items {
                    self.add_value(item, containers + 1);
                }
            }
            Value::Object(entries) => {
                for (key, item) in entries {
                    self.add_text(key, containers + 1, true);
                    self.add_value(item, containers + 1);
                }
            }
            _ => {}
        }
    }

    /// Notes the string `text`, a key or a value that `containers` objects and arrays
    /// surround.
    fn add_text(&mut self, text: &str, containers: usize, key: bool) {
        let nested = containers > INPUT_CONTAINERS;
        self.ending_backslash |= nested && text.ends_with('\\');
        if !text.contains(PUNCTUATION) {
            return;
        }
        self.nested_value |= nested && !key;
        self.nested_key |= nested && key;
        self.deep |= containers > NESTING_LIMIT;
        let escaped = |c: &char| matches!(c, '"' | '\\');
        let chars: Vec<char> = text.chars().collect();
        self.next_to_an_escape |= chars.windows(2).any(|pair| {
            (escaped(&pair[0]) && PUNCTUATION.contains(&pair[1]))
                || (PUNCTUATION.contains(&pair[0]) && escaped(&pair[1]))
        });
    }
}

/// Whether the list of edits of the JSON object `input` goes on past the edit whose
/// fields take more than the whole text, each counted with no fewer bytes than its
/// line holds.
fn has_edits_past_the_text(input: &str) -> bool {
    let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(input) else {
        return false;
    };
    let Some(Value::Array(items)) = fields.get("edits") else {
        return false;
    };
    let mut taken = 0;
    for item in items {
        if taken > 4096 {
            return true;
        }
        for name in ["old_string", "new_string"] {
            if let Some(Value::String(value)) = item.get(name)
                && !value.is_empty()
            {
                taken += name.len() + ": ".len() + value.floor_char_boundary(1024);
            }
        }
    }
    false
}

#[test]
fn tool_input_reads_like_the_tree() {
    let mut kinds = InputKinds::default();
    for seed in 0..RANDOM_INPUTS {
        let mut rng = SplitMix64::new(seed);
        let (tool, input) = random_tool_input(&mut rng);
        let expected = tree_flatten(tool, &input);
        assert!(expected.is_some(), "seed {seed}: the parser reads a tree");
        let flat = flatten_text(tool, &input);
        assert!(expected.as_ref() == Some(&flat), "seed {seed}");
        kinds.add(tool, &input, &flat);
    }
    kinds.assert_all_seen();
}

#[test]
fn fields_around_their_limits_read_like_the_tree() {
    // The byte past a limit comes as a plain character, as an escape, and inside
    // characters of two, three and four bytes, written as they are or escaped.
    let tails = ["e", r"\n", r"\u00e7", "\u{e7}", r"\u4e2d", "\u{1F600}"];
    let fields = [
        ("Edit", "old_string", 1015..=1030),
        ("Bash", "command", 4080..=4095),
    ];
    for (tool, name, lengths) in fields {
        for length in lengths {
            for tail in tails {
                let value = format!("{}{tail}{tail}{tail}", "v".repeat(length));
                let input = format!(r#"{{"{name}":"{value}","new_string":"n"}}"#);
                let expected = tree_flatten(tool, &input).expect("a tree");
                assert!(
                    flatten_text(tool, &input) == expected,
                    "{name} {length} {tail}"
                );
            }
        }
    }
}

#[test]
fn repeated_known_keys_read_like_the_tree() {
    // The last value of a key counts, also when it is no string, is empty or names
    // its key with escapes; a later list of edits takes the place of an earlier one.
    let cases = [
        (r#"{"command":"first","command":"last"}"#, "command: last"),
        (r#"{"command":"first","command":5}"#, ""),
        (r#"{"command":"first","command":""}"#, ""),
        (
            r#"{"command":"first","comm\u0061nd":"escaped"}"#,
            "command: escaped",
        ),
        (
            r#"{"command":null,"path":"p","command":"c"}"#,
            "command: c\npath: p",
        ),
        (
            r#"{"edits":[{"old_string":"a"}],"edits":[{"new_string":"b"}]}"#,
            "new_string: b",
        ),
        (
            r#"{"edits":[{"old_string":"a"}],"edits":{"old_string":"b"}}"#,
            "",
        ),
        (
            r#"{"edits":[{"old_string":"a","old_string":"b","new_string":"c","new_string":1}]}"#,
            "old_string: b",
        ),
        (
            r#"{"edits":[[{"old_string":"in a list"}],"x",{"new_string":"n"},{"old_string":"o"}]}"#,
            "new_string: n\nold_string: o",
        ),
        (
            r#"{"new_string":"top","edits":[{"edits":[{"old_string":"deeper"}],"command":"c"}]}"#,
            "new_string: top",
        ),
    ];
    for (index, (input, text)) in cases.into_iter().enumerate() {
        let expected = tree_flatten("MultiEdit", input).expect("a tree");
        assert!(expected == (text.to_owned(), false), "case {index}");
        assert!(flatten_text("MultiEdit", input) == expected, "case {index}");
    }
}

#[test]
fn a_list_of_edits_past_the_whole_text_reads_like_the_tree() {
    // Four edits of 1012 bytes take more than the whole text, so the fourth is cut;
    // a fifth edit and any edit after it cannot show.
    let long = format!(r#"{{"old_string":"{}"}}"#, "x".repeat(1012));
    let full = [long.as_str(); 5].join(",");
    let line = format!("old_string: {}", "x".repeat(1012));
    let text = format!(
        "{line}\n{line}\n{line}\nold_string: {}{MARKER}",
        "x".repeat(1005)
    );
    let inputs = [
        format!(r#"{{"edits":[{full}]}}"#),
        format!(r#"{{"edits":[{full},{{"old_string":"late"}}]}}"#),
    ];
    for (index, input) in inputs.iter().enumerate() {
        let expected = tree_flatten("MultiEdit", input).expect("a tree");
        assert!(expected == (text.clone(), true), "case {index}");
        assert!(flatten_text("MultiEdit", input) == expected, "case {index}");
    }
}

#[test]
fn a_key_names_a_field_only_in_the_case_of_its_name() {
    let input = r#"{"Command":"ls","COMMAND":"x"}"#;
    let expected = tree_flatten("Bash", input).expect("a tree");
    assert!(expected == (String::new(), false));
    assert!(flatten_text("Bash", input) == expected);
}

/// `"x"` inside `depth` arrays.
fn deep_list(depth: usize) -> String {
    format!("{}\"x\"{}", "[".repeat(depth), "]".repeat(depth))
}

#[test]
fn tool_input_with_unreadable_values_keeps_its_fields() {
    // Each case: the input, the text of a known tool, and the text of another tool
    // and whether it is cut.
    let replaced = "\u{FFFD}";
    let deep = format!("deep: {MARKER}");
    let cases = [
        (
            r#"{"command":"ls","n":1e400}"#.to_owned(),
            "command: ls".to_owned(),
            ("command: ls".to_owned(), false),
        ),
        (
            r#"{"n":-1e400,"command":"ls"}"#.to_owned(),
            "command: ls".to_owned(),
            ("command: ls".to_owned(), false),
        ),
        (
            r#"{"command":1e400}"#.to_owned(),
            String::new(),
            (String::new(), false),
        ),
        (
            format!(r#"{{"command":"ls","deep":{}}}"#, deep_list(200)),
            "command: ls".to_owned(),
            (format!("command: ls\n{deep}"), true),
        ),
        (
            format!(r#"{{"deep":{},"command":"ls"}}"#, deep_list(100_000)),
            "command: ls".to_owned(),
            (format!("command: ls\n{deep}"), true),
        ),
        (
            r#"{"note":"a\ud800b","command":"ls"}"#.to_owned(),
            "command: ls".to_owned(),
            (format!("command: ls\nnote: a{replaced}b"), false),
        ),
        (
            r#"{"command":"ls\ud800"}"#.to_owned(),
            format!("command: ls{replaced}"),
            (format!("command: ls{replaced}"), false),
        ),
        (
            r#"{"command":"\udc00l\uDBFFs\udfff"}"#.to_owned(),
            format!("command: {replaced}l{replaced}s{replaced}"),
            (format!("command: {replaced}l{replaced}s{replaced}"), false),
        ),
        (
            r#"{"comm\ud800and":"x","command":"ls"}"#.to_owned(),
            "command: ls".to_owned(),
            (format!("command: ls\ncomm{replaced}and: x"), false),
        ),
        (
            r#"{"command":"ls","comm\ud800and":"x"}"#.to_owned(),
            "command: ls".to_owned(),
            (format!("command: ls\ncomm{replaced}and: x"), false),
        ),
        (
            r#"{"\ud800":"x"}"#.to_owned(),
            String::new(),
            (format!("{replaced}: x"), false),
        ),
        (
            format!(
                r#"{{"\ud800":1e400,"edits":[{{"old_string":"a\udfffb","new_string":1e400}},{}]}}"#,
                deep_list(300)
            ),
            format!("old_string: a{replaced}b"),
            (format!("old_string: a{replaced}b\nedits: {MARKER}"), true),
        ),
    ];
    for (index, (input, known, other)) in cases.iter().enumerate() {
        assert!(
            tree_flatten("Edit", input).is_none(),
            "case {index}: no tree"
        );
        assert!(
            flatten_text("Edit", input) == (known.clone(), false),
            "case {index}"
        );
        assert!(flatten_text(OTHER_TOOL, input) == *other, "case {index}");
    }
}

#[test]
fn known_tool_input_with_unreadable_values_reads_like_readable_input() {
    let mut counts = UnreadableCounts::default();
    let mut unreadable = 0;
    for seed in 0..RANDOM_INPUTS {
        let mut rng = SplitMix64::new(seed);
        let tool = *rng.pick(&KNOWN_TOOLS);
        let case = random_unreadable_input(&mut rng);
        let expected = tree_flatten(tool, &case.readable);
        assert!(expected.is_some(), "seed {seed}: the parser reads a tree");
        assert!(
            expected == Some(flatten_text(tool, &case.input)),
            "seed {seed}"
        );
        unreadable += u32::from(tree_flatten(tool, &case.input).is_none());
        counts.numbers += case.counts.numbers;
        counts.deep += case.counts.deep;
        counts.surrogates += case.counts.surrogates;
    }
    let seen = [unreadable, counts.numbers, counts.deep, counts.surrogates];
    assert!(
        seen.iter().all(|count| *count > 0),
        "unreadable inputs, numbers, deep values, surrogates: {seen:?}"
    );
}

#[test]
fn other_tool_input_with_unreadable_values_reads_like_readable_input() {
    let mut counts = UnreadableCounts::default();
    let mut unreadable = 0;
    for seed in 0..OTHER_UNREADABLE_INPUTS {
        let mut rng = SplitMix64::new(seed);
        let case = random_unreadable_input(&mut rng);
        let expected = tree_flatten(OTHER_TOOL, &case.readable);
        assert!(expected.is_some(), "seed {seed}: the parser reads a tree");
        assert!(
            expected == Some(flatten_text(OTHER_TOOL, &case.input)),
            "seed {seed}"
        );
        unreadable += u32::from(tree_flatten(OTHER_TOOL, &case.input).is_none());
        counts.numbers += case.counts.numbers;
        counts.deep += case.counts.deep;
        counts.surrogates += case.counts.surrogates;
    }
    let seen = [unreadable, counts.numbers, counts.deep, counts.surrogates];
    assert!(
        seen.iter().all(|count| *count > 0),
        "unreadable inputs, numbers, deep values, surrogates: {seen:?}"
    );
}

#[test]
fn input_of_many_keys_reads_like_the_tree() {
    // How many cases took each branch of the reader.
    let mut cases = [0_u32; reached::BRANCHES];
    reached::take();
    for seed in 0..MANY_KEY_INPUTS {
        let mut rng = SplitMix64::new(seed);
        let input = random_input_of_many_keys(&mut rng);
        let expected = tree_flatten(OTHER_TOOL, &input);
        assert!(expected.is_some(), "seed {seed}: the parser reads a tree");
        assert!(
            expected == Some(flatten_text(OTHER_TOOL, &input)),
            "seed {seed}"
        );
        for (count, taken) in cases.iter_mut().zip(reached::take()) {
            *count += u32::from(taken > 0);
        }
    }
    let objects = &cases[..reached::OBJECT_BRANCHES];
    assert!(
        objects.iter().all(|count| *count > 0),
        "full, dropped, hidden, read again, rest of a list, left out, no text: {objects:?}"
    );
}

/// An object of the keys `k0000` and on, `count` of them, each with the value `v`, in
/// rising or falling order, followed by `tail`.
fn numbered_keys(count: u32, rising: bool, tail: &str) -> String {
    let mut numbers: Vec<u32> = (0..count).collect();
    if !rising {
        numbers.reverse();
    }
    let keys: Vec<String> = numbers
        .iter()
        .map(|n| format!(r#""k{n:04}":"v""#))
        .collect();
    format!("{{{}{tail}}}", keys.join(","))
}

/// The stored text of the lines `k{first}: v` and on: 454 lines of 8 bytes and their
/// line feeds take 4085 bytes, and the next line does not fit with the marker, which
/// then stands on a line of its own.
fn numbered_lines(first: u32) -> String {
    let lines: Vec<String> = (first..first + 454)
        .map(|n| format!("k{n:04}: v"))
        .collect();
    format!("{}\n{MARKER}", lines.join("\n"))
}

#[test]
fn a_key_that_repeats_after_larger_keys_were_dropped_reads_like_the_tree() {
    // Keys that come smallest last make the reader drop the largest; keys that come
    // smallest first make it pass the later ones over. A repeat of a kept key may take
    // lines back, so the object is read again; a repeat of a dropped key cannot.
    let cases = [
        ("", numbered_lines(0), false),
        (r#","k0000":"""#, numbered_lines(1), true),
        (r#","k0000":0"#, numbered_lines(1), true),
        (r#","k0000":"v""#, numbered_lines(0), true),
        (r#","k2047":"w","k1999":"""#, numbered_lines(0), false),
    ];
    for rising in [false, true] {
        for (index, (tail, text, again)) in cases.iter().enumerate() {
            let input = numbered_keys(2048, rising, tail);
            let expected = (text.clone(), true);
            assert!(
                tree_flatten(OTHER_TOOL, &input) == Some(expected.clone()),
                "case {index}"
            );
            reached::take();
            assert!(flatten_text(OTHER_TOOL, &input) == expected, "case {index}");
            let taken = reached::take();
            let passed = if rising {
                Branch::Hidden
            } else {
                Branch::Dropped
            };
            assert!(
                taken[Branch::Full as usize] > 0 && taken[passed as usize] > 0,
                "case {index}"
            );
            assert_eq!(
                taken[Branch::ReadAgain as usize] > 0,
                *again,
                "case {index}"
            );
        }
    }
    // Keys that no tree reads may follow the repeat; they are passed over alike.
    for rising in [false, true] {
        let input = numbered_keys(2048, rising, r#","k0000":"","\ud800":"x","k0001":1e400"#);
        assert!(tree_flatten(OTHER_TOOL, &input).is_none());
        assert!(flatten_text(OTHER_TOOL, &input) == (numbered_lines(2), true));
    }
}

#[test]
fn a_larger_key_stays_while_the_smaller_ones_do_not_take_more_than_the_text() {
    // `a: ` and 4093 bytes fill the whole text, and `b` after it still cuts it; with
    // a byte less or more the text is cut too. Without `b` the text is whole.
    let cut = (format!("a: {}{MARKER}", "x".repeat(4089)), true);
    for length in 4092..=4094 {
        let input = format!(r#"{{"b":"y","a":"{}"}}"#, "x".repeat(length));
        assert!(
            tree_flatten(OTHER_TOOL, &input) == Some(cut.clone()),
            "{length}"
        );
        assert!(flatten_text(OTHER_TOOL, &input) == cut, "{length}");
    }
    let whole = (format!("a: {}", "x".repeat(4093)), false);
    let input = format!(r#"{{"a":"{}"}}"#, "x".repeat(4093));
    assert!(tree_flatten(OTHER_TOOL, &input) == Some(whole.clone()));
    assert!(flatten_text(OTHER_TOOL, &input) == whole);
}

#[test]
fn the_items_of_a_list_are_read_while_they_do_not_take_more_than_the_text() {
    // The same for the items of a list: the item after one that fills the whole text
    // still cuts it.
    let cut = (format!("k: {}{MARKER}", "x".repeat(4089)), true);
    for length in 4092..=4094 {
        for tail in [r#","y""#, r#",["y"]"#, r#",{"k":"y"}"#] {
            let input = format!(r#"{{"k":["{}"{tail}]}}"#, "x".repeat(length));
            assert!(
                tree_flatten(OTHER_TOOL, &input) == Some(cut.clone()),
                "{length}"
            );
            assert!(flatten_text(OTHER_TOOL, &input) == cut, "{length}");
        }
    }
    let whole = (format!("k: {}", "x".repeat(4093)), false);
    let input = format!(r#"{{"k":["{}",0,[],{{}}]}}"#, "x".repeat(4093));
    assert!(tree_flatten(OTHER_TOOL, &input) == Some(whole.clone()));
    assert!(flatten_text(OTHER_TOOL, &input) == whole);
}

#[test]
fn objects_and_lists_around_the_nesting_limit_read_like_the_tree() {
    // A string inside 7 lists, the input and the list of `k` lies within the limit;
    // a list or an object at the limit is marked when it holds text, and left out
    // when not.
    let lists = |depth: usize, leaf: &str| {
        format!(
            r#"{{"k":{}{leaf}{}}}"#,
            "[".repeat(depth),
            "]".repeat(depth)
        )
    };
    let objects = |depth: usize, leaf: &str| {
        format!(
            r#"{{"k":{}{leaf}{}}}"#,
            r#"{"o":"#.repeat(depth),
            "}".repeat(depth)
        )
    };
    let marked = (format!("k: {MARKER}"), true);
    let none = (String::new(), false);
    let cases = [
        (lists(7, r#""x""#), ("k: x".to_owned(), false)),
        (lists(8, r#""x""#), marked.clone()),
        (lists(9, r#""x""#), marked.clone()),
        (lists(8, r#""""#), none.clone()),
        (lists(8, "0"), none.clone()),
        (lists(8, "[]"), none.clone()),
        (objects(7, r#""x""#), ("o: x".to_owned(), false)),
        (objects(8, r#""x""#), (format!("o: {MARKER}"), true)),
        (objects(9, r#""x""#), (format!("o: {MARKER}"), true)),
        (objects(8, "null"), none.clone()),
        (objects(8, "{}"), none.clone()),
        (lists(6, r#"{"o":"x"}"#), ("o: x".to_owned(), false)),
        (lists(6, r#"{"o":["x"]}"#), (format!("o: {MARKER}"), true)),
        (lists(6, r#"{"o":[0]}"#), none.clone()),
        (lists(7, r#"{"o":"x"}"#), marked),
        (lists(7, r#"{"o":0}"#), none),
    ];
    for (index, (input, expected)) in cases.iter().enumerate() {
        assert!(
            tree_flatten(OTHER_TOOL, input).as_ref() == Some(expected),
            "case {index}"
        );
        assert!(flatten_text(OTHER_TOOL, input) == *expected, "case {index}");
    }
}

#[test]
fn only_a_non_empty_string_value_deep_down_counts_as_text() {
    // Below the limit, keys hold no text, an empty string holds none, and a string
    // holds text whatever it holds: quotes, a colon, escapes, white space around it.
    let deep = |inner: &str| format!(r#"{{"k":[[[[[[[[{inner}]]]]]]]]}}"#);
    let marked = (format!("k: {MARKER}"), true);
    let none = (String::new(), false);
    let cases = [
        (deep(r#"{"text in a key":0}"#), none.clone()),
        (deep(r#"{"a\"b":"", "c" : null}"#), none.clone()),
        (deep(r#"{"a":"","b":[""],"c":{"d":""}}"#), none.clone()),
        (deep(r#"{ "a" : "x" }"#), marked.clone()),
        (deep(r#"{"a":"\"","b":0}"#), marked.clone()),
        (deep(r#"{"a":":"}"#), marked.clone()),
        (deep(r#"{"a":"\\"}"#), marked.clone()),
        (deep(r#"{"a\":":"b"}"#), marked.clone()),
        (deep(r#""\u0000""#), marked.clone()),
        (deep(r#"0, "x" ,1"#), marked),
        (deep(r#"0, "" ,{"x":{}}"#), none),
    ];
    for (index, (input, expected)) in cases.iter().enumerate() {
        assert!(
            tree_flatten(OTHER_TOOL, input).as_ref() == Some(expected),
            "case {index}"
        );
        assert!(flatten_text(OTHER_TOOL, input) == *expected, "case {index}");
    }
}

#[test]
fn a_repeated_key_deep_down_counts_its_earlier_text() {
    // Below the limit every value of a repeated key counts, where a tree keeps only
    // the last one; within the limit the last one counts alone.
    let deep = r#"{"k":[[[[[[[[{"a":"x","a":0}]]]]]]]]}"#;
    assert!(tree_flatten(OTHER_TOOL, deep) == Some((String::new(), false)));
    assert!(flatten_text(OTHER_TOOL, deep) == (format!("k: {MARKER}"), true));
    let shallow = r#"{"k":[[[[[[{"a":"x","a":0}]]]]]]}"#;
    assert!(tree_flatten(OTHER_TOOL, shallow) == Some((String::new(), false)));
    assert!(flatten_text(OTHER_TOOL, shallow) == (String::new(), false));
}

#[test]
fn the_raw_value_token_opens_no_object_of_raw_input() {
    // serde_json takes an object whose first key is the token of its raw values for a
    // raw value; the raw input of a tool call never holds one, as the parser turns it
    // down wherever it lies. Elsewhere in an object it is a key like any other.
    let token = "$serde_json::private::RawValue";
    for input in [
        format!(r#"{{"{token}":"1"}}"#),
        format!(r#"{{"a":[{{"{token}":"1","b":"x"}}]}}"#),
    ] {
        assert!(RawValue::from_string(input).is_err());
    }
    let input = format!(r#"{{"b":"y","{token}":"x"}}"#);
    let expected = (
        "$serde_json\\u{3a}\\u{3a}private\\u{3a}\\u{3a}RawValue: x\nb: y".to_owned(),
        false,
    );
    assert!(tree_flatten(OTHER_TOOL, &input) == Some(expected.clone()));
    assert!(flatten_text(OTHER_TOOL, &input) == expected);
}

#[test]
fn strings_of_any_tool_around_their_limits_read_like_the_tree() {
    // The byte past a limit comes as a plain character, as an escape, and inside
    // characters of two, three and four bytes, written as they are or escaped, for a
    // nested edit field and for any other string.
    let tails = ["e", r"\n", r"\u00e7", "\u{e7}", r"\u4e2d", "\u{1F600}"];
    let fields = [("old_string", 1015..=1030), ("q", 4085..=4100)];
    for (name, lengths) in fields {
        for length in lengths {
            for tail in tails {
                let value = format!("{}{tail}{tail}{tail}", "v".repeat(length));
                let input = format!(r#"{{"a":[{{"{name}":"{value}"}}],"b":"n"}}"#);
                let expected = tree_flatten(OTHER_TOOL, &input).expect("a tree");
                assert!(
                    flatten_text(OTHER_TOOL, &input) == expected,
                    "{name} {length} {tail}"
                );
            }
        }
    }
}

/// Strings that hold brackets, commas and colons, alone and next to escaped quotes and
/// backslashes, and an object of such a key, as a JSON list.
const PUNCTUATION_STRINGS: &str = r#"["}","]","{","[",",",":","b\"}","c\\","\\\"]",{"d\"}":"{"}]"#;

/// The stored lines of [`PUNCTUATION_STRINGS`] under `name`.
fn punctuation_lines(name: &str) -> Vec<String> {
    let values = ["}", "]", "{", "[", ",", ":", "b\"}", r"c\\", r#"\\"]"#];
    let mut lines: Vec<String> = values
        .iter()
        .map(|value| format!("{name}: {value}"))
        .collect();
    lines.push("d\"}: {".to_owned());
    lines
}

/// The stored text of `lines`.
fn text_of<S: AsRef<str>>(lines: &[S]) -> String {
    lines
        .iter()
        .map(AsRef::as_ref)
        .collect::<Vec<&str>>()
        .join("\n")
}

/// Checks that the tree flattening and the flattening give `expected` for `input` of
/// another tool.
fn assert_other_tool_text(input: &str, expected: &(String, bool), case: &str) {
    let tree = tree_flatten(OTHER_TOOL, input).expect("a tree");
    assert!(tree == *expected, "{case}: the tree");
    assert!(flatten_text(OTHER_TOOL, input) == *expected, "{case}");
}

#[test]
fn brackets_commas_and_colons_inside_strings_are_text() {
    // Inside a string, in a value or in a key, they neither open nor close a value,
    // also right after an escaped quote, and a string that ends with an escaped
    // backslash ends before the bracket that follows it.
    let all = {
        let mut lines = punctuation_lines("k");
        lines.push("z: y".to_owned());
        lines
    };
    let cases = [
        (
            r#"{"k":{"a":"}"},"z":"y"}"#.to_owned(),
            text_of(&["a: }", "z: y"]),
        ),
        (
            r#"{"k":[["a]b"],{"c":"{"}],"z":"y"}"#.to_owned(),
            text_of(&["k: a]b", "c: {", "z: y"]),
        ),
        (
            format!(r#"{{"k":{PUNCTUATION_STRINGS},"z":"y"}}"#),
            text_of(&all),
        ),
        (
            r#"{"k":{"}":"a","]":"b","{[,:":"c",",":"d"},"z":"y"}"#.to_owned(),
            text_of(&[",: d", "]: b", r"{[,\u{3a}: c", "}: a", "z: y"]),
        ),
        (
            r#"{"k":{"a\"}":"x","b\\":"y","c\\\"]":"w"},"z":"y"}"#.to_owned(),
            text_of(&[r#"a"}: x"#, r"b\\: y", r#"c\\"]: w"#, "z: y"]),
        ),
        (
            r#"{"k":["b\\"],"l":{"m":"c\\"},"z":"y"}"#.to_owned(),
            text_of(&[r"k: b\\", r"m: c\\", "z: y"]),
        ),
        (
            r#"{"k":{"a":"\\\\\"}"},"z":"y"}"#.to_owned(),
            text_of(&[r#"a: \\\\"}"#, "z: y"]),
        ),
    ];
    for (index, (input, text)) in cases.iter().enumerate() {
        assert_other_tool_text(input, &(text.clone(), false), &format!("case {index}"));
    }
}

#[test]
fn brackets_inside_strings_deep_down_count_as_text_alone() {
    // Below the nesting limit they do not end the value early, and they hold no text
    // in a key.
    let deep = |inner: &str| format!(r#"{{"k":[[[[[[[[{inner}]]]]]]]],"z":"y"}}"#);
    let marked = (format!("k: {MARKER}\nz: y"), true);
    let none = ("z: y".to_owned(), false);
    let cases = [
        (deep(PUNCTUATION_STRINGS), marked.clone()),
        (deep(r#"{"a":"}"}"#), marked.clone()),
        (deep(r#""]","[""#), marked.clone()),
        (deep(r#"[{"a":"]]]"}],{"b":"{{{"}"#), marked.clone()),
        (deep(r#"{"c\\\"]":"","d":"\\"}"#), marked),
        (
            deep(r#"{"}":"","]\"":"","b\\":"","{[,:":""}"#),
            none.clone(),
        ),
        (deep(r#"{"a\"}":""}"#), none.clone()),
        (deep(r#"{"b\\":""}"#), none),
    ];
    for (index, (input, expected)) in cases.iter().enumerate() {
        assert_other_tool_text(input, expected, &format!("case {index}"));
    }
}

#[test]
fn brackets_inside_strings_passed_over_end_with_their_value() {
    // A value passed over ends where its brackets do, not those of its strings, so the
    // smaller key after it still shows: after the value of a key from the dropped one
    // on, after the value of a dropped key that repeats, and after the rest of a list
    // that fills the text. An object read again reads such values like any other.
    let long = "x".repeat(4095);
    let cut = |name: &str| (format!("0: v\n{name}: {}{MARKER}", "x".repeat(4084)), true);
    let again = {
        let mut lines = vec!["0: v".to_owned()];
        lines.extend(punctuation_lines("a"));
        lines.push("b: y".to_owned());
        lines.extend(punctuation_lines("c"));
        (text_of(&lines), false)
    };
    let cases = [
        (
            format!(r#"{{"a":"{long}","b":"y","c":{PUNCTUATION_STRINGS},"0":"v"}}"#),
            cut("a"),
            Branch::Hidden,
        ),
        (
            format!(
                r#"{{"b":{PUNCTUATION_STRINGS},"a":"{long}","b":{PUNCTUATION_STRINGS},"0":"v"}}"#
            ),
            cut("a"),
            Branch::Hidden,
        ),
        (
            format!(r#"{{"k":["{long}","}}]",["{{"],{{"m":"]"}},{PUNCTUATION_STRINGS}],"0":"v"}}"#),
            cut("k"),
            Branch::RestOfList,
        ),
        (
            format!(
                r#"{{"a":"{long}","b":"y","c":{PUNCTUATION_STRINGS},"a":{PUNCTUATION_STRINGS},"0":"v"}}"#
            ),
            again,
            Branch::ReadAgain,
        ),
    ];
    for (index, (input, expected, branch)) in cases.iter().enumerate() {
        reached::take();
        assert_other_tool_text(input, expected, &format!("case {index}"));
        assert!(reached::take()[*branch as usize] > 0, "case {index}");
    }
}

#[test]
fn keys_come_in_the_order_of_their_utf8_bytes() {
    // A character from U+E000 to U+FFFF, U+FFFD of an unpaired surrogate among them,
    // comes before a character of four bytes, as in the bytes of UTF-8, though its
    // single UTF-16 code unit is larger than the first of the four-byte character.
    let (tilde, first, grin) = ('\u{FF5E}', '\u{10000}', '\u{1F600}');
    let input = format!(r#"{{"{grin}":"a","{tilde}":"b","{first}":"d","z":"e","\u007f":"f"}}"#);
    let expected = (
        format!("z: e\n\\u{{7f}}: f\n{tilde}: b\n{first}: d\n{grin}: a"),
        false,
    );
    assert_other_tool_text(&input, &expected, "a tree");
    let input = format!(r#"{{"{grin}":"a","{tilde}":"b","\ud800":"c","{first}":"d"}}"#);
    let expected = (
        format!("{tilde}: b\n\u{FFFD}: c\n{first}: d\n{grin}: a"),
        false,
    );
    assert!(tree_flatten(OTHER_TOOL, &input).is_none());
    assert!(flatten_text(OTHER_TOOL, &input) == expected);
}

mod large_objects;
mod long_keys;
mod read_again_once;
mod work_budget;
