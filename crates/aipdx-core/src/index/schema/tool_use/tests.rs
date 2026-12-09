//! Stored text of tool input: field choice, escaping, limits and reading it back.
//! Expected texts are written out here instead of built from the module constants.

use serde_json::{Value, json};

use super::{flatten_tool_input, sorted_entries};
use crate::sensitive::Sensitive;

/// The marker that ends a cut value or text: a backslash and U+2026.
const MARKER: &str = "\\\u{2026}";

/// A tool that Claude Code does not have: its input keeps every string field.
const OTHER_TOOL: &str = "mcp__notes__search";

fn flatten_for(tool: &str, input: Value) -> (String, bool) {
    let flat = flatten_tool_input(tool, &Sensitive::new(input));
    (flat.text.into_inner(), flat.truncated)
}

/// Flattens the input of a known tool.
fn flatten(input: Value) -> (String, bool) {
    flatten_for("Bash", input)
}

/// One field read back from a stored text: name, value and whether it was cut.
type Field = (String, String, bool);

/// Reads a stored text back into its fields. Only the last line may lack the name
/// separator: the whole-text limit cut it inside the name.
fn read_back(text: &str) -> Vec<Field> {
    if text.is_empty() {
        return Vec::new();
    }
    let lines: Vec<&str> = text.split('\n').collect();
    let last = lines.len() - 1;
    lines
        .iter()
        .enumerate()
        .map(|(index, line)| match line.split_once(": ") {
            Some((name, value)) => {
                let (name, name_cut) = unescape(name);
                assert!(!name_cut, "a cut name has no value: {line:?}");
                let (value, cut) = unescape(value);
                (name, value, cut)
            }
            None => {
                assert_eq!(index, last, "only the last line may be cut short");
                let (name, cut) = unescape(line);
                assert!(cut, "a line without a value was cut: {line:?}");
                (name, String::new(), true)
            }
        })
        .collect()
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
fn the_fallback_order_does_not_depend_on_the_map_order() {
    let (zeta, alpha, count) = (json!("z"), json!("a"), json!(1));
    let unsorted = [("zeta", &zeta), ("count", &count), ("alpha", &alpha)];
    assert_eq!(
        sorted_entries(unsorted.into_iter()),
        [("alpha", &alpha), ("count", &count), ("zeta", &zeta)]
    );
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

    // The limit falls inside the next field's name.
    let first = "z".repeat(4096 - "command: ".len() - "\ndescr".len() - MARKER.len());
    let (text, truncated) = flatten(json!({"command": first, "description": "d"}));
    assert!(truncated);
    assert_eq!(text.len(), 4096);
    assert!(text.ends_with(&format!("\ndescr{MARKER}")));
    assert_eq!(
        read_back(&text)[1],
        ("descr".to_owned(), String::new(), true)
    );
}

#[test]
fn deeply_nested_input_is_left_out() {
    let deep = nested_leaf(1000);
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
    let flat = flatten_tool_input("Bash", &Sensitive::new(json!({"command": "canary-91e4"})));
    assert!(!format!("{flat:?}").contains("canary-91e4"));
}
