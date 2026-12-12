//! Stored text of a `tool_use` block.
//!
//! The index keeps a flattened copy of selected input fields instead of the JSON
//! tree, and the transcript view and the search feeder both read that copy. Once the
//! transcript file is gone the copy is all that is left, so the format is permanent.
//!
//! Every line is one field, `name: value`, and lines are separated by a line feed;
//! the only other line is an optional last line that holds [`TRUNCATION_MARKER`]
//! alone. Names and values are escaped: a backslash becomes `\\`, a line feed `\n`, a
//! carriage return `\r`, a tab `\t`, any other control character and the Unicode line
//! and paragraph separators `\u{…}` with the code point in lowercase hexadecimal, and
//! in names a colon becomes `\u{3a}` as well. So a value never breaks its line, the
//! first `": "` of a line ends the name, and a backslash of the text starts an escape
//! sequence unless it starts the marker, which escaping never produces. Each field of
//! [`EDIT_FIELDS`] keeps at most the first [`EDIT_FIELD_LIMIT`] bytes of its value
//! (counted before escaping) and ends with the marker when cut. The whole text keeps
//! at most [`TOOL_INPUT_LIMIT`] bytes, the marker included, and no cut splits a
//! character or an escape sequence: a cut that falls inside a value keeps that value
//! up to the cut and ends it with the marker, while a cut that falls before the first
//! character of a value (inside a name, at the separator) leaves the whole line out,
//! and the marker follows the last whole line on a line of its own. A value that is
//! the marker alone, `key: \…`, means that something below `key` lay deeper than
//! [`NESTING_LIMIT`]; no cut leaves an empty value. `truncated` is set whenever the
//! text holds a marker. Examples (⏎ is a line feed):
//!
//! | Input | Stored text | `truncated` |
//! |---|---|---|
//! | `Bash` `{"command": "git status", "timeout": 5}` | `command: git status` | no |
//! | `Bash` `{"command": "a\nb"}` | `command: a\nb` | no |
//! | `mcp__x` `{"q": {"text": "x"}, "a": ["y", "z"]}` | `a: y⏎a: z⏎text: x` | no |
//! | `Edit` `{"old_string": <1 500 bytes>}` | `old_string: <first 1 024 bytes>\…` | yes |
//! | `mcp__x`, a string inside nine objects under `inner` | `inner: \…` | yes |
//! | the whole-text limit inside the value of `command` | `command: <its start>\…` | yes |
//! | the limit inside the name of the next field | `command: <whole value>⏎\…` | yes |
//! | the limit inside the first name | `\…` | yes |
//!
//! The fields:
//!
//! - For a tool of [`KNOWN_TOOLS`], the fields of [`TOOL_INPUT_FIELDS`] that hold a
//!   non-empty string, in that order, then the `old_string` and `new_string` of
//!   each entry of an [`EDIT_LIST_FIELD`] list, in list order; nothing else.
//! - For any other tool (an MCP tool, a built-in tool with other field names) every
//!   non-empty string of the input down to [`NESTING_LIMIT`] objects and arrays,
//!   depth first: the keys of every object in sorted order, the items of every array
//!   in their order. A string is written under the key of the nearest object around
//!   it, so `{"params": {"query": "x"}}` gives `query: x` and an array of strings
//!   repeats its key. Numbers, booleans and nulls are left out. An object or array
//!   deeper than the limit that holds a string is written as its key with the marker
//!   as its value, and nothing below it is kept.
//!
//! What stays ambiguous: a marker at the end of a value can follow the whole value
//! when the line feed and the marker line no longer fit after it, and a key does not
//! tell how deep its string lay.

use serde_json::value::RawValue;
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

/// Claude Code tools whose input uses the field names of [`TOOL_INPUT_FIELDS`];
/// matched by exact name. `Task` and `MultiEdit` are older names that older
/// transcripts hold.
pub const KNOWN_TOOLS: [&str; 11] = [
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

/// Field of a known tool that lists several edits of one file, each an object with
/// the fields of [`EDIT_FIELDS`].
pub const EDIT_LIST_FIELD: &str = "edits";

/// Fields that hold file content and are cut to [`EDIT_FIELD_LIMIT`].
pub const EDIT_FIELDS: [&str; 2] = ["old_string", "new_string"];

/// Most bytes kept from the value of one field of [`EDIT_FIELDS`], counted in the
/// input before escaping.
pub const EDIT_FIELD_LIMIT: usize = 1024;

/// Most bytes of the whole stored text, the marker included.
pub const TOOL_INPUT_LIMIT: usize = 4 * 1024;

/// Most objects and arrays around a string kept from the input of a tool outside
/// [`KNOWN_TOOLS`], the input object included: a top-level string has one.
pub const NESTING_LIMIT: usize = 8;

/// Objects and arrays around a top-level field of the input: the input object.
const INPUT_DEPTH: usize = 1;

/// Separator between the fields.
pub const FIELD_SEPARATOR: &str = "\n";

/// Separator between a field name and its value.
pub const NAME_SEPARATOR: &str = ": ";

/// End of a cut value or text: a backslash and a horizontal ellipsis. Escaping
/// always doubles a backslash of the input, so the pair cannot come from the input.
pub const TRUNCATION_MARKER: &str = "\\\u{2026}";

/// Characters with a short escape sequence.
const SHORT_ESCAPES: [(char, &str); 4] =
    [('\\', "\\\\"), ('\n', "\\n"), ('\r', "\\r"), ('\t', "\\t")];

/// Characters outside the control range that break lines in some text renderers.
const LINE_BREAKING: [char; 2] = ['\u{2028}', '\u{2029}'];

/// Character escaped in names only, because `": "` ends the name.
const NAME_END: char = ':';

/// Flattened input of a `tool_use` block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlattenedToolInput {
    /// Text to store in `content_blocks.text`.
    pub text: Sensitive<String>,
    /// Whether a limit cut the text (`content_blocks.truncated`).
    pub truncated: bool,
}

/// Flattens the input of a `tool_use` block of the tool named `tool_name` into its
/// stored text; see the module documentation for the format. `input` is the input as
/// the transcript holds it, raw JSON. Input that is not a JSON object gives empty
/// text, and so does input that the JSON parser does not read into a tree: nested
/// deeper than its recursion limit, or holding a number past the float range or an
/// escape of an unpaired surrogate.
pub fn flatten_tool_input(tool_name: &str, input: &Sensitive<Box<RawValue>>) -> FlattenedToolInput {
    let Ok(Value::Object(fields)) = serde_json::from_str::<Value>(input.expose().get()) else {
        return FlattenedToolInput {
            text: Sensitive::new(String::new()),
            truncated: false,
        };
    };
    let mut text = BoundedText::new(TOOL_INPUT_LIMIT);
    if KNOWN_TOOLS.contains(&tool_name) {
        for (name, value) in known_fields(&fields) {
            if !push_value(&mut text, name, value) {
                break;
            }
        }
    } else {
        push_object_strings(&mut text, &fields, INPUT_DEPTH);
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

/// Text of `name: value` lines that grows in indivisible pieces (a character or an
/// escape sequence) up to a byte limit. When a piece does not fit, the text goes back
/// to the last piece after which the marker still fits and ends with the marker. A
/// piece of a value keeps its line; a piece before the first one of a value (in the
/// name or the separator) does not: the text goes back to the start of that line,
/// and the marker stands on a line of its own.
struct BoundedText {
    text: String,
    limit: usize,
    /// Where the text ends if a later piece does not fit; the marker follows unless
    /// the text ends with one there.
    stop: usize,
    /// Start of the line being written.
    line_start: usize,
    /// Whether a piece of the value of the line being written was taken.
    in_value: bool,
    /// Length right after the last marker of a cut field.
    after_marker: Option<usize>,
    /// Whether a field was started, so the next one needs a separator.
    started: bool,
    full: bool,
}

impl BoundedText {
    const fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            limit,
            stop: 0,
            line_start: 0,
            in_value: false,
            after_marker: None,
            started: false,
            full: false,
        }
    }

    /// Appends one `name: value` line; `value_limit` caps the bytes taken from the
    /// value. Returns `false` once the text is full.
    fn push_field(&mut self, name: &str, value: &str, value_limit: Option<usize>) -> bool {
        let (kept, cut) = match value_limit {
            Some(limit) if value.len() > limit => {
                (&value[..value.floor_char_boundary(limit)], true)
            }
            _ => (value, false),
        };
        if !self.push_name(name) {
            return false;
        }
        self.in_value = true;
        let pushed = self.push_escaped(kept, false);
        if pushed && cut {
            return self.push_marker();
        }
        pushed
    }

    /// Appends a `name: ` line whose value is cut at once: something below `name`
    /// was left out. Returns `false` once the text is full.
    fn push_omitted(&mut self, name: &str) -> bool {
        if !self.push_name(name) {
            return false;
        }
        self.in_value = true;
        self.push_marker()
    }

    /// Starts a line: the separator (except before the first field), the escaped
    /// name and the name separator.
    fn push_name(&mut self, name: &str) -> bool {
        if self.started && !self.push(FIELD_SEPARATOR) {
            return false;
        }
        self.started = true;
        self.line_start = self.text.len();
        self.in_value = false;
        self.push_escaped(name, true) && self.push(NAME_SEPARATOR)
    }

    fn push_escaped(&mut self, text: &str, in_name: bool) -> bool {
        let mut piece = String::new();
        text.chars().all(|character| {
            escape(character, in_name, &mut piece);
            self.push(&piece)
        })
    }

    /// Ends the value of the line being written with the marker. A line that ends with
    /// its marker is whole: a later piece that does not fit cuts the text back to the
    /// end of this line, even when no further marker would fit after it.
    fn push_marker(&mut self) -> bool {
        let pushed = self.push(TRUNCATION_MARKER);
        if pushed {
            self.stop = self.text.len();
            self.after_marker = Some(self.stop);
        }
        pushed
    }

    fn push(&mut self, piece: &str) -> bool {
        let end = self.text.len() + piece.len();
        if self.full || end > self.limit {
            self.full = true;
            return false;
        }
        self.text.push_str(piece);
        if end + TRUNCATION_MARKER.len() <= self.limit {
            // After the line feed that ends a line this is the start of the next one.
            self.stop = if self.in_value { end } else { self.line_start };
        }
        true
    }

    /// The text and whether anything was cut.
    fn finish(mut self) -> (String, bool) {
        if self.full {
            self.text.truncate(self.stop);
            if self.after_marker != Some(self.stop) {
                self.text.push_str(TRUNCATION_MARKER);
            }
        }
        let cut = self.full || self.after_marker.is_some();
        (self.text, cut)
    }
}

/// Writes the stored form of one character into `piece`.
fn escape(character: char, in_name: bool, piece: &mut String) {
    piece.clear();
    if let Some((_, short)) = SHORT_ESCAPES.iter().find(|(from, _)| *from == character) {
        piece.push_str(short);
    } else if character.is_control()
        || LINE_BREAKING.contains(&character)
        || (in_name && character == NAME_END)
    {
        piece.push_str(&format!("\\u{{{:x}}}", u32::from(character)));
    } else {
        piece.push(character);
    }
}

#[cfg(test)]
mod reference;
#[cfg(test)]
mod tests;
