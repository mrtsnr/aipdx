//! Stored text of a `tool_use` block.
//!
//! The index keeps a flattened copy of selected input fields instead of the JSON
//! tree, and the transcript view and the search feeder both read that copy. The
//! format is one field per line, `name: value`:
//!
//! - the fields of [`TOOL_INPUT_FIELDS`] in that order, when the input has at least
//!   one of them as a non-empty string;
//! - otherwise every top-level non-empty string field, sorted by name (tools whose
//!   input does not use the known field names);
//! - other value types and nested values are left out;
//! - each field of [`EDIT_FIELDS`] keeps at most [`EDIT_FIELD_LIMIT`] bytes and the
//!   whole text at most [`TOOL_INPUT_LIMIT`] bytes, both cut at a character boundary.
//!
//! Values are copied as they are; a value that contains a line break spans several
//! lines.

use serde_json::{Map, Value};

use crate::sensitive::Sensitive;

/// Input fields that are kept, in the order they are written.
pub const TOOL_INPUT_FIELDS: [&str; 9] = [
    "command",
    "description",
    "file_path",
    "path",
    "pattern",
    "url",
    "prompt",
    "old_string",
    "new_string",
];

/// Fields that hold file content and are cut to [`EDIT_FIELD_LIMIT`].
pub const EDIT_FIELDS: [&str; 2] = ["old_string", "new_string"];

/// Most bytes kept from one field of [`EDIT_FIELDS`].
pub const EDIT_FIELD_LIMIT: usize = 1024;

/// Most bytes kept from the whole flattened input.
pub const TOOL_INPUT_LIMIT: usize = 4 * 1024;

/// Separator between the fields.
pub const FIELD_SEPARATOR: &str = "\n";

/// Separator between a field name and its value.
pub const NAME_SEPARATOR: &str = ": ";

/// Flattened input of a `tool_use` block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlattenedToolInput {
    /// Text to store in `content_blocks.text`.
    pub text: Sensitive<String>,
    /// Whether a limit cut the text (`content_blocks.truncated`).
    pub truncated: bool,
}

/// Flattens the input of a `tool_use` block into its stored text; see the module
/// documentation for the format. Input that is not a JSON object gives empty text.
pub fn flatten_tool_input(input: &Sensitive<Value>) -> FlattenedToolInput {
    let Some(fields) = input.expose().as_object() else {
        return FlattenedToolInput {
            text: Sensitive::new(String::new()),
            truncated: false,
        };
    };
    let mut truncated = false;
    let lines: Vec<String> = selected_fields(fields)
        .into_iter()
        .map(|(name, value)| {
            let limit = if EDIT_FIELDS.contains(&name) {
                EDIT_FIELD_LIMIT
            } else {
                usize::MAX
            };
            let (kept, cut) = cut_at(value, limit);
            truncated |= cut;
            format!("{name}{NAME_SEPARATOR}{kept}")
        })
        .collect();
    let joined = lines.join(FIELD_SEPARATOR);
    let (kept, cut) = cut_at(&joined, TOOL_INPUT_LIMIT);
    FlattenedToolInput {
        text: Sensitive::new(kept.to_owned()),
        truncated: truncated || cut,
    }
}

/// Picks the fields to keep as `(name, value)` pairs, in output order.
fn selected_fields(fields: &Map<String, Value>) -> Vec<(&str, &str)> {
    let known: Vec<(&str, &str)> = TOOL_INPUT_FIELDS
        .iter()
        .filter_map(|&name| non_empty_string(fields.get(name)).map(|value| (name, value)))
        .collect();
    if !known.is_empty() {
        return known;
    }
    sorted_strings(fields.iter().map(|(name, value)| (name.as_str(), value)))
}

/// Keeps the non-empty string values sorted by name. The map keeps insertion order
/// when another crate turns on serde_json's `preserve_order` (the desktop crate
/// does), so the order is fixed here.
fn sorted_strings<'a>(
    fields: impl Iterator<Item = (&'a str, &'a Value)>,
) -> Vec<(&'a str, &'a str)> {
    let mut kept: Vec<(&str, &str)> = fields
        .filter_map(|(name, value)| non_empty_string(Some(value)).map(|text| (name, text)))
        .collect();
    kept.sort_unstable_by(|left, right| left.0.cmp(right.0));
    kept
}

fn non_empty_string(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

/// Keeps at most `limit` bytes of `text`, ending at a character boundary, and tells
/// whether anything was cut.
fn cut_at(text: &str, limit: usize) -> (&str, bool) {
    if text.len() <= limit {
        return (text, false);
    }
    (&text[..text.floor_char_boundary(limit)], true)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::{
        EDIT_FIELD_LIMIT, FIELD_SEPARATOR, NAME_SEPARATOR, TOOL_INPUT_FIELDS, TOOL_INPUT_LIMIT,
        flatten_tool_input, sorted_strings,
    };
    use crate::sensitive::Sensitive;

    fn flatten(input: Value) -> (String, bool) {
        let flat = flatten_tool_input(&Sensitive::new(input));
        (flat.text.into_inner(), flat.truncated)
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
    fn every_known_field_is_kept_with_the_documented_separators() {
        let input: serde_json::Map<String, Value> = TOOL_INPUT_FIELDS
            .iter()
            .map(|name| ((*name).to_owned(), Value::from(format!("v-{name}"))))
            .collect();
        let (text, _) = flatten(Value::Object(input));
        let expected: Vec<String> = TOOL_INPUT_FIELDS
            .iter()
            .map(|name| format!("{name}{NAME_SEPARATOR}v-{name}"))
            .collect();
        assert_eq!(text, expected.join(FIELD_SEPARATOR));
        assert_eq!(FIELD_SEPARATOR, "\n");
        assert_eq!(NAME_SEPARATOR, ": ");
    }

    #[test]
    fn falls_back_to_sorted_top_level_strings() {
        let input = json!({
            "query": "find me",
            "count": 3,
            "nested": {"command": "not top level"},
            "empty": "",
            "area": "docs",
        });
        let (text, truncated) = flatten(input);
        assert_eq!(text, "area: docs\nquery: find me");
        assert!(!truncated);
    }

    #[test]
    fn the_fallback_order_does_not_depend_on_the_map_order() {
        let (zeta, alpha, count) = (json!("z"), json!("a"), json!(1));
        let unsorted = [("zeta", &zeta), ("count", &count), ("alpha", &alpha)];
        assert_eq!(
            sorted_strings(unsorted.into_iter()),
            [("alpha", "a"), ("zeta", "z")]
        );
    }

    #[test]
    fn skips_non_string_and_empty_known_fields() {
        let (text, _) = flatten(json!({"command": ["ls"], "path": "", "url": "https://x.test"}));
        assert_eq!(text, "url: https://x.test");
    }

    #[test]
    fn cuts_edit_fields_at_a_character_boundary() {
        // Two-byte characters put the limit in the middle of one of them.
        let long = format!("a{}", "ç".repeat(EDIT_FIELD_LIMIT));
        let (text, truncated) = flatten(json!({"file_path": "f.rs", "old_string": long}));
        let value = text
            .strip_prefix("file_path: f.rs\nold_string: ")
            .expect("format");
        assert!(truncated);
        assert!(value.len() <= EDIT_FIELD_LIMIT);
        assert_eq!(value.len(), EDIT_FIELD_LIMIT - 1);
        assert!(long.starts_with(value));
    }

    #[test]
    fn other_fields_are_not_cut_to_the_edit_limit() {
        let command = "x".repeat(EDIT_FIELD_LIMIT * 2);
        let (text, truncated) = flatten(json!({"command": command}));
        assert_eq!(text.len(), "command: ".len() + EDIT_FIELD_LIMIT * 2);
        assert!(!truncated);
    }

    #[test]
    fn cuts_the_whole_text_to_the_input_limit() {
        let command = "ğ".repeat(TOOL_INPUT_LIMIT);
        let (text, truncated) = flatten(json!({"command": command}));
        assert!(truncated);
        assert!(text.len() <= TOOL_INPUT_LIMIT);
        assert!(text.len() > TOOL_INPUT_LIMIT - "ğ".len());
        assert!(text.starts_with("command: ğ"));
    }

    #[test]
    fn exactly_at_the_limit_is_not_truncated() {
        let command = "y".repeat(TOOL_INPUT_LIMIT - "command: ".len());
        let (text, truncated) = flatten(json!({"command": command}));
        assert_eq!(text.len(), TOOL_INPUT_LIMIT);
        assert!(!truncated);
    }

    #[test]
    fn non_object_input_gives_empty_text() {
        for input in [json!("ls"), json!(null), json!([1, 2])] {
            assert_eq!(flatten(input), (String::new(), false));
        }
    }

    #[test]
    fn debug_output_hides_the_text() {
        let flat = flatten_tool_input(&Sensitive::new(json!({"command": "canary-91e4"})));
        assert!(!format!("{flat:?}").contains("canary-91e4"));
    }
}
