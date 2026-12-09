//! Stored text of a `tool_use` block.
//!
//! The index keeps a flattened copy of selected input fields instead of the JSON
//! tree, and the transcript view and the search feeder both read that copy. Once the
//! transcript file is gone the copy is all that is left, so the format is permanent:
//!
//! - One field per line, `name: value`, lines separated by a line feed.
//! - For a tool of [`KNOWN_TOOLS`], the fields of [`TOOL_INPUT_FIELDS`] that hold a
//!   non-empty string, in that order, then the `old_string` and `new_string` of
//!   each entry of an [`EDIT_LIST_FIELD`] list, in list order. For any other tool
//!   (an MCP tool, a built-in tool with other field names) every top-level
//!   non-empty string field, sorted by name. Other value types and other nested
//!   values are left out.
//! - Names and values are escaped: a backslash becomes `\\`, a line feed `\n`, a
//!   carriage return `\r`, a tab `\t`; any other control character and the Unicode
//!   line and paragraph separators become `\u{…}` with the code point in lowercase
//!   hexadecimal. In names a colon becomes `\u{3a}` as well. A line therefore never
//!   breaks inside a value, the first `": "` of a line ends the name, and the text
//!   can be read back into the fields.
//! - Each field of [`EDIT_FIELDS`] keeps at most the first [`EDIT_FIELD_LIMIT`] bytes
//!   of its value and the whole text at most [`TOOL_INPUT_LIMIT`] bytes. Neither cut
//!   splits a character or an escape sequence, and a cut ends with
//!   [`TRUNCATION_MARKER`], which escaping never produces.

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
/// stored text; see the module documentation for the format. Input that is not a
/// JSON object gives empty text.
pub fn flatten_tool_input(tool_name: &str, input: &Sensitive<Value>) -> FlattenedToolInput {
    let Some(fields) = input.expose().as_object() else {
        return FlattenedToolInput {
            text: Sensitive::new(String::new()),
            truncated: false,
        };
    };
    let mut text = BoundedText::new(TOOL_INPUT_LIMIT);
    let selected = if KNOWN_TOOLS.contains(&tool_name) {
        known_fields(fields)
    } else {
        sorted_strings(fields.iter().map(|(name, value)| (name.as_str(), value)))
    };
    for (index, (name, value)) in selected.into_iter().enumerate() {
        let limit = EDIT_FIELDS.contains(&name).then_some(EDIT_FIELD_LIMIT);
        if !text.push_field(index == 0, name, value, limit) {
            break;
        }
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

/// Text that grows in indivisible pieces (a character or an escape sequence) up to
/// a byte limit. When a piece does not fit, the text goes back to the last piece
/// after which the marker still fits and ends with the marker.
struct BoundedText {
    text: String,
    limit: usize,
    /// Length after the last piece that leaves room for the marker.
    room_for_marker: usize,
    /// Length right after the last marker of a cut field.
    after_marker: Option<usize>,
    full: bool,
}

impl BoundedText {
    const fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            limit,
            room_for_marker: 0,
            after_marker: None,
            full: false,
        }
    }

    /// Appends one `name: value` line; `value_limit` caps the bytes taken from the
    /// value. Returns `false` once the text is full.
    fn push_field(
        &mut self,
        first: bool,
        name: &str,
        value: &str,
        value_limit: Option<usize>,
    ) -> bool {
        let (kept, cut) = match value_limit {
            Some(limit) if value.len() > limit => {
                (&value[..value.floor_char_boundary(limit)], true)
            }
            _ => (value, false),
        };
        let pushed = (first || self.push(FIELD_SEPARATOR))
            && self.push_escaped(name, true)
            && self.push(NAME_SEPARATOR)
            && self.push_escaped(kept, false);
        if pushed && cut {
            return self.push_marker();
        }
        pushed
    }

    fn push_escaped(&mut self, text: &str, in_name: bool) -> bool {
        let mut piece = String::new();
        text.chars().all(|character| {
            escape(character, in_name, &mut piece);
            self.push(&piece)
        })
    }

    fn push_marker(&mut self) -> bool {
        let pushed = self.push(TRUNCATION_MARKER);
        if pushed {
            self.after_marker = Some(self.text.len());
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
            self.room_for_marker = end;
        }
        true
    }

    /// The text and whether anything was cut.
    fn finish(mut self) -> (String, bool) {
        if self.full {
            self.text.truncate(self.room_for_marker);
            if self.after_marker != Some(self.text.len()) {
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
mod tests;
