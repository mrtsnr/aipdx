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
//! When a key repeats in an object, its last value counts. A value that a JSON tree
//! cannot hold costs no other field: a number past the float range is left out like any
//! other number, nesting past the JSON parser's recursion limit of 128 lies deeper than
//! [`NESTING_LIMIT`] and is marked as such, and an escape of an unpaired surrogate
//! gives U+FFFD, in a key too; such a key names no field of a known tool. Inside an
//! object or array deeper than the limit every value of a repeated key counts: such an
//! object or array is marked when any of them holds a string, even when its last value
//! holds none.
//!
//! An object of the input of another tool that is larger than [`REREAD_LIMIT`] is read
//! only once. When a key repeats in it after larger keys were dropped because no line
//! of theirs could show, its last value might let some of them show after all; the
//! text then holds only the lines that come before those of the dropped keys, and ends
//! with the marker on a line of its own.
//!
//! The flattening of one input counts its work as it reads, and stops before the next
//! key of an object or item of a list once the work counted is past the budget of the
//! input, [`WORK_PER_INPUT_BYTE`] units for each of its bytes and [`WORK_PER_INPUT`]
//! units besides. An object read again that no other object read again holds is read
//! to its end once its reading again has started; the reading stops after it. The text
//! then holds the lines of the input read up to there, as if every object and list open
//! there ended there, and ends with the marker on a line of its own. Those lines need
//! not start the text that a whole reading gives: a key that comes later may sort
//! before them, and a key that repeats later keeps the value read before the stop; an
//! object that is read again inside another one read again and stops while it is read
//! again keeps only what that second reading found. The same input always stops at the
//! same place. Input that reads like that of ordinary tools takes a small part of its
//! budget. An object read again once that no other object read again holds is read to
//! its end whatever its work; in most shapes measured it takes less than the budget,
//! but in some (many short keys in no order, lists of small objects, lists of many
//! empty objects, lists six deep) up to about 22 percent more, so that a key after it,
//! or a later one of many such objects side by side, can be where the reading stops.
//! Objects read again inside objects that are each read again take more, and are cut.
//!
//! What stays ambiguous: a marker at the end of a value can follow the whole value
//! when the line feed and the marker line no longer fit after it, and a key does not
//! tell how deep its string lay.

mod read;

use serde_json::value::RawValue;

use crate::sensitive::Sensitive;
use read::{Value, Work};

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

/// Most bytes of an object of the input of a tool outside [`KNOWN_TOOLS`], counted in
/// the input from its opening to its closing brace, that is read a second time when a
/// key repeats whose lines may then show again; a larger object is read only once.
const REREAD_LIMIT: usize = 1024 * 1024;

/// Units of work that the flattening of one input may take for each byte of the input,
/// and besides; the unit and what counts are those of the reader's work. The first
/// number bounds the time of the input: on the laptop measured, the costliest input
/// found for its size took about 3.7 s at 64 MiB. An object of at most
/// [`REREAD_LIMIT`] bytes read again once, inside no other object read again, takes
/// less than this for each of its bytes in most shapes measured and at most about 22
/// percent more. The second number gives a small input room for the work that each key
/// and line take whatever their size.
const WORK_PER_INPUT_BYTE: usize = 80;
const WORK_PER_INPUT: usize = 1024;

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
/// text.
///
/// The input is read without a JSON tree, and only the values that can show in the
/// stored text are read on: a number past the float range, nesting deeper than the
/// JSON parser's recursion limit and an escape of an unpaired surrogate cost no
/// field, and such an escape in a kept string gives U+FFFD.
pub fn flatten_tool_input(tool_name: &str, input: &Sensitive<Box<RawValue>>) -> FlattenedToolInput {
    let input = input.expose().get();
    flatten_within(tool_name, input, input_budget(input.len()))
}

/// The units of work that flattening an input of `bytes` bytes may take.
const fn input_budget(bytes: usize) -> usize {
    bytes
        .saturating_mul(WORK_PER_INPUT_BYTE)
        .saturating_add(WORK_PER_INPUT)
}

/// Flattens the raw JSON `input` like [`flatten_tool_input`], reading on only while
/// the work done is within `budget` units.
fn flatten_within(tool_name: &str, input: &str, budget: usize) -> FlattenedToolInput {
    let work = Work::new(budget);
    let mut text = BoundedText::new(TOOL_INPUT_LIMIT);
    for field in fields_within(tool_name, input, &work) {
        if !push_field(&mut text, &field) {
            break;
        }
    }
    let (text, truncated) = text.finish();
    FlattenedToolInput {
        text: Sensitive::new(text),
        truncated,
    }
}

/// The fields of the raw JSON `input` of the tool named `tool_name` in the order they
/// are written, read while the work counted in `work` is within its budget. When the
/// reading stopped early, the last field leaves out what follows.
fn fields_within<'a>(tool_name: &str, input: &'a str, work: &'a Work) -> Vec<read::Field<'a>> {
    let fields = if KNOWN_TOOLS.contains(&tool_name) {
        read::known_fields(input, work)
    } else {
        read::input_fields(input, work)
    };
    let mut fields = fields.unwrap_or_default();
    if work.stopped() {
        fields.push(read::Field::left_out());
    }
    fields
}

/// Appends the line of one field; a field of [`EDIT_FIELDS`] is cut to
/// [`EDIT_FIELD_LIMIT`]. Returns `false` once the text is full, which a field that
/// leaves out the lines after it makes it.
fn push_field(text: &mut BoundedText, field: &read::Field<'_>) -> bool {
    match &field.value {
        Value::Text(value) => text.push_field(&field.name, value, value_limit(&field.name)),
        Value::Deep => text.push_omitted(&field.name),
        Value::LeftOut => {
            text.leave_out_rest();
            false
        }
    }
}

/// The most bytes kept of a value of the field `name`, if it has a limit of its own.
fn value_limit(name: &str) -> Option<usize> {
    EDIT_FIELDS.contains(&name).then_some(EDIT_FIELD_LIMIT)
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

    /// Ends the text as when the name of a next line does not fit: lines after the
    /// last one were left out, so the marker follows it on a line of its own.
    fn leave_out_rest(&mut self) {
        if self.started {
            self.push(FIELD_SEPARATOR);
        }
        self.full = true;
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
