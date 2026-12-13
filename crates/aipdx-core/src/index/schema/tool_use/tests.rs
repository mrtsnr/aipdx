//! Stored text of tool input: field choice, escaping, limits and reading it back.
//! Expected texts are written out here instead of built from the module constants.

use serde_json::value::RawValue;
use serde_json::{Value, json};

use super::flatten_tool_input;
use super::reference::reference_flatten;
use crate::index::schema::KNOWN_TOOLS;
use crate::sensitive::Sensitive;
use crate::testutil::random::{
    SplitMix64, UnreadableCounts, random_tool_input, random_unreadable_input,
};

/// The marker that ends a cut value or text: a backslash and U+2026.
const MARKER: &str = "\\\u{2026}";

/// A tool that Claude Code does not have: its input keeps every string field.
const OTHER_TOOL: &str = "mcp__notes__search";

/// Random tool inputs held to the tree flattening; the test counts that they still
/// give every kind of input and text it checks.
const RANDOM_INPUTS: u64 = 1000;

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
}

impl InputKinds {
    fn add(&mut self, tool: &str, input: &str, (text, truncated): &(String, bool)) {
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
fn known_input_with_unreadable_values_keeps_its_fields() {
    let replaced = "\u{FFFD}";
    let cases = [
        (
            r#"{"command":"ls","n":1e400}"#.to_owned(),
            "command: ls".to_owned(),
        ),
        (
            r#"{"n":-1e400,"command":"ls"}"#.to_owned(),
            "command: ls".to_owned(),
        ),
        (r#"{"command":1e400}"#.to_owned(), String::new()),
        (
            format!(r#"{{"command":"ls","deep":{}}}"#, deep_list(200)),
            "command: ls".to_owned(),
        ),
        (
            format!(r#"{{"deep":{},"command":"ls"}}"#, deep_list(100_000)),
            "command: ls".to_owned(),
        ),
        (
            r#"{"note":"a\ud800b","command":"ls"}"#.to_owned(),
            "command: ls".to_owned(),
        ),
        (
            r#"{"command":"ls\ud800"}"#.to_owned(),
            format!("command: ls{replaced}"),
        ),
        (
            r#"{"command":"\udc00l\uDBFFs\udfff"}"#.to_owned(),
            format!("command: {replaced}l{replaced}s{replaced}"),
        ),
        (
            r#"{"comm\ud800and":"x","command":"ls"}"#.to_owned(),
            "command: ls".to_owned(),
        ),
        (
            r#"{"command":"ls","comm\ud800and":"x"}"#.to_owned(),
            "command: ls".to_owned(),
        ),
        (r#"{"\ud800":"x"}"#.to_owned(), String::new()),
        (
            format!(
                r#"{{"\ud800":1e400,"edits":[{{"old_string":"a\udfffb","new_string":1e400}},{}]}}"#,
                deep_list(300)
            ),
            format!("old_string: a{replaced}b"),
        ),
    ];
    for (index, (input, text)) in cases.iter().enumerate() {
        assert!(
            tree_flatten("Edit", input).is_none(),
            "case {index}: no tree"
        );
        assert!(
            flatten_text("Edit", input) == (text.clone(), false),
            "case {index}"
        );
        // The input of another tool is still read into a tree.
        assert!(
            flatten_text(OTHER_TOOL, input) == (String::new(), false),
            "case {index}"
        );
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
