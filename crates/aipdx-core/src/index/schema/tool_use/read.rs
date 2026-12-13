//! Reads tool input without a JSON tree. Each value is first lent from the input as
//! raw JSON, and only the values that can show in the stored text are read on: a
//! string only as far as it can change the stored text, an object or a list only
//! while its lines can.
//!
//! The transcript parser checked the syntax of the raw input, but neither the range
//! of its numbers nor its escapes of surrogates, and put no limit on its nesting. As
//! values that are not read go by as raw JSON, none of these costs a field, and no
//! object or list is read below [`NESTING_LIMIT`] of them. An escape of an unpaired
//! surrogate in a string read gives U+FFFD; in a key it does too, and that key then
//! names no field of a known tool. When a key repeats, its last value counts, as it
//! does in a JSON tree.
//!
//! The lines of an object come in key order, which is known only once the whole
//! object is read. So that an object of very many keys takes no more heap than the
//! stored text, the keys whose lines can no longer show are dropped as the object is
//! read: once the lines of the smaller keys take more than the stored text holds, the
//! largest key goes, and from then on every key from it on is passed over. A kept key
//! that repeats after that may take lines back, by an empty or a shorter last value,
//! so the object is then read again, keeping every key.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::ops::ControlFlow;

use serde::de::{Deserializer, Error, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;

use super::{
    EDIT_FIELDS, EDIT_LIST_FIELD, INPUT_DEPTH, NAME_SEPARATOR, NESTING_LIMIT, TOOL_INPUT_FIELDS,
    TOOL_INPUT_LIMIT, TRUNCATION_MARKER, value_limit,
};
use crate::transcript::{LossyStr, lossy_chunks};

/// Opens and ends a JSON string, and starts an escape in one.
const QUOTE: u8 = b'"';
const ESCAPE: u8 = b'\\';
/// Opens a JSON object, and a JSON array.
const OBJECT_START: u8 = b'{';
const ARRAY_START: u8 = b'[';
/// Ends an object key.
const KEY_END: u8 = b':';
/// The white space of JSON.
const WHITE_SPACE: [u8; 4] = *b" \t\n\r";

/// What a reader that fails expects; no error leaves this module.
const EXPECTED_OBJECT: &str = "a JSON object";
const EXPECTED_LIST: &str = "a JSON array";
/// The error of a value that the parser fails on.
const UNREADABLE_VALUE: &str = "a value that the parser fails on";

/// One field to write: its name and as much of its value as decides its line.
pub(super) struct Field<'a> {
    pub(super) name: Cow<'a, str>,
    /// `None` when something below the name lay deeper than [`NESTING_LIMIT`]: the
    /// line is then the name and the marker alone.
    pub(super) value: Option<String>,
}

impl Field<'_> {
    /// Fewest bytes that the line of this field takes in the stored text, as escaping
    /// never makes a character shorter.
    fn floor(&self) -> usize {
        let value = self
            .value
            .as_ref()
            .map_or(TRUNCATION_MARKER.len(), |value| {
                value_limit(&self.name)
                    .map_or(value.len(), |limit| value.floor_char_boundary(limit))
            });
        self.name.len() + NAME_SEPARATOR.len() + value
    }
}

/// Fields in the order they are written, and the fewest bytes their lines take.
#[derive(Default)]
struct Lines<'a> {
    fields: Vec<Field<'a>>,
    floor: usize,
}

impl<'a> Lines<'a> {
    fn push(&mut self, field: Field<'a>) {
        self.floor += field.floor();
        self.fields.push(field);
    }

    fn append(&mut self, mut lines: Self) {
        self.floor += lines.floor;
        self.fields.append(&mut lines.fields);
    }

    /// Whether the lines take more than the stored text holds: no later line can show
    /// in it then.
    const fn is_full(&self) -> bool {
        self.floor > TOOL_INPUT_LIMIT
    }
}

/// The fields of the input of a known tool in the order they are written: those of
/// [`TOOL_INPUT_FIELDS`] that hold a non-empty string, then those of each edit of the
/// list under [`EDIT_LIST_FIELD`]. `None` when the input is no JSON object, or when the
/// parser fails on it, which it never does on raw JSON that it took before.
pub(super) fn known_fields(input: &str) -> Option<Vec<Field<'static>>> {
    object_fields(input, &TOOL_INPUT_FIELDS, true)
}

/// The fields of the input of any other tool in the order they are written: the
/// non-empty strings of the input, depth first, the keys of every object in order.
/// `None` like [`known_fields`].
pub(super) fn input_fields(input: &str) -> Option<Vec<Field<'_>>> {
    object_lines(input, INPUT_DEPTH).map(|lines| lines.fields)
}

/// The fields of `names` in the JSON object `json`, and the fields of its edits when
/// `edits` is set.
fn object_fields(
    json: &str,
    names: &'static [&'static str],
    edits: bool,
) -> Option<Vec<Field<'static>>> {
    serde_json::Deserializer::from_str(json)
        .deserialize_map(FieldsOf { names, edits })
        .ok()
}

/// The first byte of the raw value `raw`, which tells its type.
fn first_byte(raw: &RawValue) -> Option<u8> {
    raw.get().bytes().next()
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
fn edit_fields(raw: &RawValue) -> Option<Vec<Field<'static>>> {
    if first_byte(raw) != Some(ARRAY_START) {
        return Some(Vec::new());
    }
    serde_json::Deserializer::from_str(raw.get())
        .deserialize_seq(EditList)
        .ok()
}

/// The lines of the JSON object `json`, whose values `depth` objects and arrays
/// surround, with the lines of its keys in key order.
fn object_lines(json: &str, depth: usize) -> Option<Lines<'_>> {
    let read = |bounded| {
        serde_json::Deserializer::from_str(json)
            .deserialize_map(Entries { depth, bounded })
            .ok()
    };
    match read(true)? {
        Some(lines) => Some(lines),
        None => {
            #[cfg(test)]
            reached::note(reached::Branch::ReadAgain);
            read(false).flatten()
        }
    }
}

/// Where the lines of a value go: under `name`, the key of the nearest object around
/// the value, which `depth` objects and arrays surround.
struct Under<'l, 'a> {
    name: &'l Cow<'a, str>,
    depth: usize,
    lines: &'l mut Lines<'a>,
}

impl<'a> Under<'_, 'a> {
    /// Adds the lines of the strings in the JSON value `raw`. Numbers, booleans and
    /// nulls give no line. `None` when the parser fails.
    fn add(&mut self, raw: &'a RawValue) -> Option<()> {
        let json = raw.get();
        match first_byte(raw) {
            Some(QUOTE) => {
                if let Some(value) = string_prefix(raw, prefix_limit(self.name)) {
                    self.push(Some(value));
                }
            }
            Some(OBJECT_START | ARRAY_START) if self.depth >= NESTING_LIMIT => {
                let text = has_text(json);
                #[cfg(test)]
                reached::note(if text {
                    reached::Branch::LeftOut
                } else {
                    reached::Branch::NoText
                });
                if text {
                    self.push(None);
                }
            }
            Some(OBJECT_START) => self.lines.append(object_lines(json, self.depth + 1)?),
            Some(ARRAY_START) => {
                let items = Items(Under {
                    name: self.name,
                    depth: self.depth + 1,
                    lines: self.lines,
                });
                serde_json::Deserializer::from_str(json)
                    .deserialize_seq(items)
                    .ok()?;
            }
            _ => {}
        }
        Some(())
    }

    fn push(&mut self, value: Option<String>) {
        self.lines.push(Field {
            name: self.name.clone(),
            value,
        });
    }
}

/// Whether a non-empty string value lies anywhere in the JSON text `json`, which the
/// parser checked; keys do not count. Goes over the bytes once, with no recursion, so
/// no depth can exhaust the stack. A string whose raw text is not empty is not empty
/// once read, as each escape gives a character.
fn has_text(json: &str) -> bool {
    let mut bytes = json.bytes();
    while bytes.any(|byte| byte == QUOTE) {
        let mut empty = true;
        while let Some(byte) = bytes.next() {
            if byte == QUOTE {
                break;
            }
            if byte == ESCAPE {
                bytes.next();
            }
            empty = false;
        }
        let next = bytes.clone().find(|byte| !WHITE_SPACE.contains(byte));
        if !empty && next != Some(KEY_END) {
            return true;
        }
    }
    false
}

/// Reads an object for the last value of each key of `names`, kept when it is a
/// non-empty string, and, when `edits` is set, for the edits of the last
/// [`EDIT_LIST_FIELD`] key.
struct FieldsOf {
    names: &'static [&'static str],
    edits: bool,
}

impl<'de> Visitor<'de> for FieldsOf {
    type Value = Vec<Field<'static>>;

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
                edits = edit_fields(value).ok_or_else(|| A::Error::custom(UNREADABLE_VALUE))?;
            }
        }
        let mut fields: Vec<Field<'static>> = self
            .names
            .iter()
            .zip(values)
            .filter_map(|(&name, value)| {
                value.map(|value| Field {
                    name: Cow::Borrowed(name),
                    value: Some(value),
                })
            })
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
    type Value = Vec<Field<'static>>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(EXPECTED_LIST)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Self::Value, A::Error> {
        let mut lines = Lines::default();
        while !lines.is_full() {
            let Some(item) = items.next_element::<&'de RawValue>()? else {
                return Ok(lines.fields);
            };
            if first_byte(item) != Some(OBJECT_START) {
                continue;
            }
            let edit = object_fields(item.get(), &EDIT_FIELDS, false)
                .ok_or_else(|| A::Error::custom(UNREADABLE_VALUE))?;
            for field in edit {
                lines.push(field);
            }
        }
        // The parser takes a list only whole.
        while items.next_element::<IgnoredAny>()?.is_some() {}
        Ok(lines.fields)
    }
}

/// Reads an object, whose values `depth` objects and arrays surround, into the lines
/// of its keys in key order. When `bounded`, the keys whose lines can no longer show
/// are dropped as the object is read; then `None` when a kept key repeats after a key
/// was dropped, and the object has to be read again with every key.
struct Entries {
    depth: usize,
    bounded: bool,
}

impl<'de> Visitor<'de> for Entries {
    type Value = Option<Lines<'de>>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(EXPECTED_OBJECT)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut keys = KeyLines::default();
        while let Some(key) = map.next_key::<LossyStr<'de>>()? {
            let key = key.into_cow();
            if keys.hides(&key) {
                #[cfg(test)]
                reached::note(reached::Branch::Hidden);
                map.next_value::<IgnoredAny>()?;
                continue;
            }
            if keys.dropped.is_some() && keys.lines.contains_key(&key) {
                // The parser takes an object only whole; a key is read like any other,
                // as a key read strictly fails on an escape of an unpaired surrogate.
                map.next_value::<IgnoredAny>()?;
                while map.next_key::<LossyStr<'de>>()?.is_some() {
                    map.next_value::<IgnoredAny>()?;
                }
                return Ok(None);
            }
            let raw: &'de RawValue = map.next_value()?;
            let mut lines = Lines::default();
            let mut under = Under {
                name: &key,
                depth: self.depth,
                lines: &mut lines,
            };
            under
                .add(raw)
                .ok_or_else(|| A::Error::custom(UNREADABLE_VALUE))?;
            keys.set(key, lines);
            if self.bounded {
                keys.drop_hidden();
            }
        }
        Ok(Some(keys.into_lines()))
    }
}

/// Reads a list for the lines of its items, all under one name, until they take more
/// than the stored text holds.
struct Items<'l, 'a>(Under<'l, 'a>);

impl<'de> Visitor<'de> for Items<'_, 'de> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(EXPECTED_LIST)
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut items: A) -> Result<Self::Value, A::Error> {
        while !self.0.lines.is_full() {
            let Some(item) = items.next_element::<&'de RawValue>()? else {
                return Ok(());
            };
            self.0
                .add(item)
                .ok_or_else(|| A::Error::custom(UNREADABLE_VALUE))?;
        }
        #[cfg(test)]
        reached::note(reached::Branch::RestOfList);
        // The parser takes a list only whole.
        while items.next_element::<IgnoredAny>()?.is_some() {}
        Ok(())
    }
}

/// The lines of the keys of an object read so far, in key order, each key with the
/// lines of its last value; keys that give no line are left out.
#[derive(Default)]
struct KeyLines<'a> {
    lines: BTreeMap<Cow<'a, str>, Lines<'a>>,
    /// The fewest bytes that all these lines take.
    floor: usize,
    /// The smallest key dropped, if any: the lines of the keys below it take more
    /// than the stored text holds, so no key from it on can show.
    dropped: Option<Cow<'a, str>>,
}

impl<'a> KeyLines<'a> {
    fn hides(&self, key: &str) -> bool {
        self.dropped
            .as_deref()
            .is_some_and(|dropped| key >= dropped)
    }

    /// Gives `key` the lines of its last value.
    fn set(&mut self, key: Cow<'a, str>, lines: Lines<'a>) {
        let floor = lines.floor;
        let old = if lines.fields.is_empty() {
            self.lines.remove(&key)
        } else {
            self.lines.insert(key, lines)
        };
        self.floor = self.floor + floor - old.map_or(0, |old| old.floor);
    }

    /// Drops the largest key while the lines of the others take more than the stored
    /// text holds.
    fn drop_hidden(&mut self) {
        #[cfg(test)]
        if self.floor > TOOL_INPUT_LIMIT {
            reached::note(reached::Branch::Full);
        }
        while let Some(last) = self.lines.last_entry()
            && self.floor - last.get().floor > TOOL_INPUT_LIMIT
        {
            #[cfg(test)]
            reached::note(reached::Branch::Dropped);
            let (key, last) = last.remove_entry();
            self.floor -= last.floor;
            self.dropped = Some(key);
        }
    }

    /// All the lines in key order, up to those that take more than the stored text
    /// holds.
    fn into_lines(self) -> Lines<'a> {
        let mut all = Lines::default();
        for lines in self.lines.into_values() {
            if all.is_full() {
                break;
            }
            all.append(lines);
        }
        all
    }
}

#[cfg(test)]
pub(super) mod reached;
