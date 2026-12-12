//! Reads the input of a known tool without a JSON tree. Each value is first lent from
//! the input as raw JSON, and only the values of the kept fields are read on: a
//! string only as far as it can change the stored text, a list of edits only while
//! its fields can.
//!
//! The transcript parser checked the syntax of the raw input, but neither the range
//! of its numbers nor its escapes of surrogates, and put no limit on its nesting. As
//! values that are not read go by as raw JSON, none of these costs a field. An escape
//! of an unpaired surrogate in a string read gives U+FFFD; in a key it does too, and
//! that key then names no field. When a key repeats, its last value counts, as it
//! does in a JSON tree.

use std::fmt;
use std::ops::ControlFlow;

use serde::de::{Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;

use super::{
    EDIT_FIELDS, EDIT_LIST_FIELD, NAME_SEPARATOR, TOOL_INPUT_FIELDS, TOOL_INPUT_LIMIT, value_limit,
};
use crate::transcript::{LossyStr, lossy_chunks};

/// Opens a JSON object, and a JSON array.
const OBJECT_START: char = '{';
const ARRAY_START: char = '[';

/// What a reader that fails expects; no error leaves this module.
const EXPECTED_OBJECT: &str = "a JSON object";
const EXPECTED_LIST: &str = "a JSON array";
/// The error of an edit that the parser fails on.
const UNREADABLE_EDIT: &str = "an edit that the parser fails on";

/// One field to write: its name and as much of its value as decides its line.
pub(super) struct Field {
    pub(super) name: &'static str,
    pub(super) value: String,
}

impl Field {
    /// Fewest bytes that the line of this field takes in the stored text, as escaping
    /// never makes a character shorter.
    fn floor(&self) -> usize {
        let kept = value_limit(self.name).map_or(self.value.len(), |limit| {
            self.value.floor_char_boundary(limit)
        });
        self.name.len() + NAME_SEPARATOR.len() + kept
    }
}

/// The fields of the input of a known tool in the order they are written: those of
/// [`TOOL_INPUT_FIELDS`] that hold a non-empty string, then those of each edit of the
/// list under [`EDIT_LIST_FIELD`]. `None` when the input is no JSON object, or when the
/// parser fails on it, which it never does on raw JSON that it took before.
pub(super) fn known_fields(input: &str) -> Option<Vec<Field>> {
    object_fields(input, &TOOL_INPUT_FIELDS, true)
}

/// The fields of `names` in the JSON object `json`, and the fields of its edits when
/// `edits` is set.
fn object_fields(json: &str, names: &'static [&'static str], edits: bool) -> Option<Vec<Field>> {
    serde_json::Deserializer::from_str(json)
        .deserialize_map(FieldsOf { names, edits })
        .ok()
}

/// Bytes of the value of the field `name` that decide its line: one more than a cut
/// value keeps, so that the cut shows, and for a value that is not cut one more than
/// the whole text holds, so that it fills the text.
fn prefix_limit(name: &str) -> usize {
    value_limit(name).unwrap_or(TOOL_INPUT_LIMIT) + 1
}

/// The text of the JSON string `raw` up to the first character boundary at or past
/// `limit` bytes, or all of it; `None` when `raw` is no string or the string is empty.
fn string_prefix(raw: &RawValue, limit: usize) -> Option<String> {
    let mut text = String::new();
    let read = lossy_chunks(raw, |chunk| {
        let room = limit - text.len();
        if chunk.len() < room {
            text.push_str(chunk);
            return ControlFlow::Continue(());
        }
        text.push_str(&chunk[..chunk.ceil_char_boundary(room)]);
        ControlFlow::Break(())
    });
    read.and(Some(text)).filter(|text| !text.is_empty())
}

/// The fields of the edits in the list `raw`; none when `raw` is no list.
fn edit_fields(raw: &RawValue) -> Option<Vec<Field>> {
    if !raw.get().starts_with(ARRAY_START) {
        return Some(Vec::new());
    }
    serde_json::Deserializer::from_str(raw.get())
        .deserialize_seq(EditList)
        .ok()
}

/// Reads an object for the last value of each key of `names`, kept when it is a
/// non-empty string, and, when `edits` is set, for the edits of the last
/// [`EDIT_LIST_FIELD`] key.
struct FieldsOf {
    names: &'static [&'static str],
    edits: bool,
}

impl<'de> Visitor<'de> for FieldsOf {
    type Value = Vec<Field>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(EXPECTED_OBJECT)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut values: Vec<Option<String>> = vec![None; self.names.len()];
        let mut edits = Vec::new();
        while let Some(key) = map.next_key::<LossyStr<'de>>()? {
            let value: &'de RawValue = map.next_value()?;
            if let Some(slot) = self.names.iter().position(|name| *name == key.as_str()) {
                values[slot] = string_prefix(value, prefix_limit(self.names[slot]));
            } else if self.edits && key.as_str() == EDIT_LIST_FIELD {
                edits = edit_fields(value).ok_or_else(|| A::Error::custom(UNREADABLE_EDIT))?;
            }
        }
        let mut fields: Vec<Field> = self
            .names
            .iter()
            .zip(values)
            .filter_map(|(&name, value)| value.map(|value| Field { name, value }))
            .collect();
        fields.append(&mut edits);
        Ok(fields)
    }
}

/// Reads a list of edits for the fields of [`EDIT_FIELDS`] of each item that is an
/// object, until the fields read take more than the stored text holds: no later
/// field can show in it then.
struct EditList;

impl<'de> Visitor<'de> for EditList {
    type Value = Vec<Field>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(EXPECTED_LIST)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Self::Value, A::Error> {
        let mut fields = Vec::new();
        let mut floor = 0;
        while floor <= TOOL_INPUT_LIMIT {
            let Some(item) = items.next_element::<&'de RawValue>()? else {
                return Ok(fields);
            };
            if !item.get().starts_with(OBJECT_START) {
                continue;
            }
            let edit = object_fields(item.get(), &EDIT_FIELDS, false)
                .ok_or_else(|| A::Error::custom(UNREADABLE_EDIT))?;
            floor += edit.iter().map(Field::floor).sum::<usize>();
            fields.extend(edit);
        }
        // The parser takes a list only whole.
        while items.next_element::<IgnoredAny>()?.is_some() {}
        Ok(fields)
    }
}
