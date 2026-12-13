//! The flattening of tool input as it was before the input was read without a JSON
//! tree, copied unchanged but for its name and visibility; tests hold the new code to
//! it. It shares the bounded text and the constants with the code it checks.

use serde_json::{Map, Value};

use super::{
    BoundedText, EDIT_FIELD_LIMIT, EDIT_FIELDS, EDIT_LIST_FIELD, FlattenedToolInput, INPUT_DEPTH,
    KNOWN_TOOLS, NESTING_LIMIT, TOOL_INPUT_FIELDS, TOOL_INPUT_LIMIT,
};
use crate::sensitive::Sensitive;

/// Flattens the input of a `tool_use` block of the tool named `tool_name` into its
/// stored text; see the module documentation for the format. Input that is not a
/// JSON object gives empty text.
pub(super) fn reference_flatten(tool_name: &str, input: &Sensitive<Value>) -> FlattenedToolInput {
    let Some(fields) = input.expose().as_object() else {
        return FlattenedToolInput {
            text: Sensitive::new(String::new()),
            truncated: false,
        };
    };
    let mut text = BoundedText::new(TOOL_INPUT_LIMIT);
    if KNOWN_TOOLS.contains(&tool_name) {
        for (name, value) in known_fields(fields) {
            if !push_value(&mut text, name, value) {
                break;
            }
        }
    } else {
        push_object_strings(&mut text, fields, INPUT_DEPTH);
    }
    let (text, truncated) = text.finish();
    FlattenedToolInput {
        text: Sensitive::new(text),
        truncated,
    }
}

/// The fields of a known tool as `(name, value)` pairs, in output order.
fn known_fields(fields: &Map<String, Value>) -> Vec<(&str, &str)> {
    let mut kept: Vec<(&str, &str)> = TOOL_INPUT_FIELDS
        .iter()
        .filter_map(|&name| non_empty_string(fields.get(name)).map(|value| (name, value)))
        .collect();
    let edits = fields
        .get(EDIT_LIST_FIELD)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_object);
    for edit in edits {
        kept.extend(
            EDIT_FIELDS
                .iter()
                .filter_map(|&name| non_empty_string(edit.get(name)).map(|value| (name, value))),
        );
    }
    kept
}

/// Appends one field; a field of [`EDIT_FIELDS`] is cut to [`EDIT_FIELD_LIMIT`].
/// Returns `false` once the text is full.
fn push_value(text: &mut BoundedText, name: &str, value: &str) -> bool {
    let limit = EDIT_FIELDS.contains(&name).then_some(EDIT_FIELD_LIMIT);
    text.push_field(name, value, limit)
}

/// Appends the strings below the values of `fields`, which `depth` objects and
/// arrays surround. Returns `false` once the text is full.
fn push_object_strings(text: &mut BoundedText, fields: &Map<String, Value>, depth: usize) -> bool {
    sorted_entries(fields.iter().map(|(name, value)| (name.as_str(), value)))
        .into_iter()
        .all(|(name, value)| push_strings(text, name, value, depth))
}

/// Appends the strings in `value` under `name`, the key of the nearest object around
/// them; `depth` objects and arrays surround `value`.
fn push_strings(text: &mut BoundedText, name: &str, value: &Value, depth: usize) -> bool {
    match value {
        Value::String(string) if !string.is_empty() => push_value(text, name, string),
        Value::Object(_) | Value::Array(_) if depth >= NESTING_LIMIT => {
            !contains_text(value) || text.push_omitted(name)
        }
        Value::Object(map) => push_object_strings(text, map, depth + 1),
        Value::Array(items) => items
            .iter()
            .all(|item| push_strings(text, name, item, depth + 1)),
        _ => true,
    }
}

/// Puts the entries in key order. serde_json's map is sorted by key, or keeps the
/// insertion order once any crate of the build turns on its `preserve_order` feature
/// (none does today); sorting here gives the same text either way.
fn sorted_entries<'a>(
    entries: impl Iterator<Item = (&'a str, &'a Value)>,
) -> Vec<(&'a str, &'a Value)> {
    let mut entries: Vec<(&str, &Value)> = entries.collect();
    entries.sort_unstable_by(|left, right| left.0.cmp(right.0));
    entries
}

/// Whether a non-empty string lies anywhere in `value`. Walks the tree with a list
/// instead of recursion, so no depth can exhaust the stack.
fn contains_text(value: &Value) -> bool {
    let mut pending = vec![value];
    while let Some(next) = pending.pop() {
        match next {
            Value::String(string) if !string.is_empty() => return true,
            Value::Array(items) => pending.extend(items),
            Value::Object(map) => pending.extend(map.values()),
            _ => {}
        }
    }
    false
}

fn non_empty_string(value: Option<&Value>) -> Option<&str> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}
