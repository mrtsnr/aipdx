//! Reads tool input without a JSON tree, and reads on only what can show in the stored
//! text: a string only as far as it can change the stored text, an object or a list
//! only while its lines can.
//!
//! The transcript parser checked the syntax of the raw input, but neither the range of
//! its numbers nor its escapes of surrogates, and put no limit on its nesting. As
//! values that are not read go by as raw JSON, none of these costs a field. An escape
//! of an unpaired surrogate in a string read gives U+FFFD; in a key it does too, and
//! that key then names no field of a known tool. When a key repeats, its last value
//! counts, as it does in a JSON tree.
//!
//! The input of a known tool is walked key by key as the text that the parser checked,
//! and so is each edit of its list of edits; the value of a key that the tool keeps is
//! read with the parser, lent from the input as raw JSON, and so is the list of edits,
//! item by item. The input of any other tool is walked as that text throughout: the
//! end of a value is found by counting brackets, so that no depth of nesting takes
//! heap, and no object or list deeper than [`NESTING_LIMIT`] is walked into. The lines
//! of an object come in key order, which is known only once the whole object is read.
//! So that an object of very many keys takes no more heap than the stored text, the
//! keys whose lines can no longer show are dropped as the object is read: once the
//! lines of the smaller keys take more than the stored text holds, the largest key
//! goes, and from then on every key from it on is passed over. A kept key that repeats
//! after that may take lines back, by an empty or a shorter last value, so an object
//! of at most [`REREAD_LIMIT`] bytes is then read again, keeping every key. A larger
//! object is read on instead: the kept key takes its last value and keys are dropped
//! as before, so the lines kept, those of the last value of each key below the
//! smallest dropped one, are the lines that the object starts with. The lines after
//! them are left out, and so is every line that would follow them in the stored text,
//! which then ends with the marker on a line of its own and is cut.
//!
//! What that leaves to cost. An object read again is read once more, whole, objects
//! inside it included; when each of nested objects is read again, what lies inside
//! them all is read twice for each of them, at most 2^8 = 256 times in all down to
//! the limit, and as only objects of at most [`REREAD_LIMIT`] bytes are read again,
//! at most 2^7 = 128 times in an input larger than that. Read again, an object takes
//! heap for each of its keys that holds text, which can come to more than a JSON tree
//! of the object takes: up to about 25 times [`REREAD_LIMIT`] at the peak in the shapes
//! measured, when each key holds a list of one-byte strings whose lines take a little
//! more than the stored text holds. A key that holds no escape is lent from the input.
//! A key that holds one is decoded only up to one byte past the whole stored text, once:
//! the lines of its value share that text as their name. A longer key has a line that
//! cannot show, whatever its name. Two keys that agree that far are compared, and told
//! apart when they repeat, by reading the rest of both from the input side by side.
//! Read again, an object keeps each key with its lines in the order read and sorts them
//! once at its end. Each reading of an object compares its keys anew:
//! like the reading of what lies inside them, comparing long keys inside nested objects
//! that are each read again takes twice as long for each of them. All of it is counted
//! as the work of the input, see [`work`], and the reading stops before the next key or
//! item once that is past the budget of the input.

use std::collections::BTreeMap;
use std::fmt;
use std::ops::ControlFlow;

use serde::de::{Deserializer, Error, IgnoredAny, SeqAccess, Visitor};
use serde_json::value::RawValue;

use super::{
    EDIT_FIELDS, EDIT_LIST_FIELD, INPUT_DEPTH, NAME_SEPARATOR, NESTING_LIMIT, REREAD_LIMIT,
    TOOL_INPUT_FIELDS, TOOL_INPUT_LIMIT, TRUNCATION_MARKER, value_limit,
};
use crate::transcript::lossy_chunks;
use key::{Key, Name};
pub(super) use work::Work;
use work::{
    ITEM_WORK, KEPT_LINE_WORK, KEY_WORK, LINE_WORK, LIST_WORK, OBJECT_WORK, SORT_WORK, STRING_WORK,
};

/// Opens and ends a JSON string, and starts an escape in one.
const QUOTE: u8 = b'"';
const ESCAPE: u8 = b'\\';
/// Open and close a JSON object, and a JSON array.
const OBJECT_START: u8 = b'{';
const OBJECT_END: u8 = b'}';
const ARRAY_START: u8 = b'[';
const ARRAY_END: u8 = b']';
/// Ends an object key, and a value of an object or a list but the last.
const KEY_END: u8 = b':';
const VALUE_END: u8 = b',';
/// An empty JSON string.
const EMPTY_STRING: &str = "\"\"";
/// The white space of JSON.
const WHITE_SPACE: [u8; 4] = *b" \t\n\r";

/// What a reader that fails expects; no error leaves this module.
const EXPECTED_LIST: &str = "a JSON array";
/// The error of a value that the parser fails on.
const UNREADABLE_VALUE: &str = "a value that the parser fails on";

/// One field to write: its name and as much of its value as decides its line.
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(super) struct Field<'a> {
    pub(super) name: Name<'a>,
    pub(super) value: Value,
}

/// What follows the name of a field.
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(super) enum Value {
    /// As much of the text of the value as decides the line.
    Text(String),
    /// Something below the name lay deeper than [`NESTING_LIMIT`]: the line is then
    /// the name and the marker alone.
    Deep,
    /// No line: the lines from here on were left out of an object too large to be
    /// read again, so neither this field nor any after it is written.
    LeftOut,
}

impl Field<'_> {
    /// A field that leaves out itself and every field after it.
    pub(super) const fn left_out() -> Self {
        Field {
            name: Name::Lent(""),
            value: Value::LeftOut,
        }
    }

    /// Fewest bytes that the line of this field takes in the stored text, as escaping
    /// never makes a character shorter.
    fn floor(&self) -> usize {
        let value = match &self.value {
            Value::Text(value) => value_limit(&self.name)
                .map_or(value.len(), |limit| value.floor_char_boundary(limit)),
            Value::Deep => TRUNCATION_MARKER.len(),
            Value::LeftOut => return 0,
        };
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
        // Most keys give one field; a first push alone would make room for four.
        self.fields.reserve_exact(self.fields.is_empty().into());
        self.fields.push(field);
    }

    fn append(&mut self, mut lines: Self) {
        self.floor += lines.floor;
        self.fields.append(&mut lines.fields);
    }

    /// Ends the lines with a field that leaves out what follows.
    fn leave_out_rest(&mut self) {
        self.push(Field::left_out());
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
/// parser fails on a value, which it never does on raw JSON that it took before.
pub(super) fn known_fields(input: &str, work: &Work) -> Option<Vec<Field<'static>>> {
    object_fields(input, &TOOL_INPUT_FIELDS, true, work)
}

/// The fields of the input of any other tool in the order they are written: the
/// non-empty strings of the input, depth first, the keys of every object in order.
/// `None` like [`known_fields`].
pub(super) fn input_fields<'a>(input: &'a str, work: &'a Work) -> Option<Vec<Field<'a>>> {
    object_lines(input, INPUT_DEPTH, work).map(|lines| lines.fields)
}

/// The fields of `names` in the JSON object `json`, which the parser checked: the last
/// value of each, kept when it is a non-empty string, and, when `edits` is set, the
/// fields of the edits of the last [`EDIT_LIST_FIELD`] key.
fn object_fields(
    json: &str,
    names: &'static [&'static str],
    edits: bool,
    work: &Work,
) -> Option<Vec<Field<'static>>> {
    work.read(json.len(), OBJECT_WORK);
    let mut walk = Walk { json, at: 0 };
    let mut values: Vec<Option<String>> = vec![None; names.len()];
    let mut edit_list = Vec::new();
    walk.take(OBJECT_START).then_some(())?;
    let mut more = !walk.take(OBJECT_END);
    while more && work.go_on(walk.rest()) {
        work.spend(KEY_WORK);
        let key = Key::read(walk.value()?, work)?;
        walk.take(KEY_END).then_some(())?;
        let value = walk.value()?;
        if let Some(slot) = names.iter().position(|name| key.is(name)) {
            let raw: &RawValue = serde_json::from_str(value).ok()?;
            work.spend(STRING_WORK);
            values[slot] = string_prefix(raw, prefix_limit(names[slot]));
            if values[slot].is_some() {
                work.spend(LINE_WORK);
            }
        } else if edits && key.is(EDIT_LIST_FIELD) {
            edit_list = edit_fields(value, work)?;
        }
        more = walk.next_of(OBJECT_END)?;
    }
    let mut fields: Vec<Field<'static>> = names
        .iter()
        .zip(values)
        .filter_map(|(&name, value)| {
            value.map(|value| Field {
                name: Name::Lent(name),
                value: Value::Text(value),
            })
        })
        .collect();
    fields.append(&mut edit_list);
    Some(fields)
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

/// The fields of the edits in the JSON value `json`; none when it is no list.
fn edit_fields(json: &str, work: &Work) -> Option<Vec<Field<'static>>> {
    if json.as_bytes().first() != Some(&ARRAY_START) {
        return Some(Vec::new());
    }
    work.read(json.len(), LIST_WORK);
    serde_json::Deserializer::from_str(json)
        .deserialize_seq(EditList(work))
        .ok()
}

/// The lines of the JSON object `json`, whose values `depth` objects and arrays
/// surround, with the lines of its keys in key order.
fn object_lines<'a>(json: &'a str, depth: usize, work: &'a Work) -> Option<Lines<'a>> {
    match read_object(json, depth, true, work)? {
        Some(lines) => Some(lines),
        None => {
            #[cfg(test)]
            reached::note(reached::Branch::ReadAgain);
            work.again(|| read_object(json, depth, false, work))
                .flatten()
        }
    }
}

/// Reads the JSON object `json`, whose values `depth` objects and arrays surround,
/// into the lines of its keys in key order. When `bounded`, the keys whose lines can
/// no longer show are dropped as the object is read; then `Some(None)` when a kept key
/// repeats after a key was dropped, and the object has to be read again with every
/// key. An object of more than [`REREAD_LIMIT`] bytes is not: the kept key takes its
/// last value, and the lines after those of the kept keys are left out. `None` when
/// `json` is no object.
fn read_object<'a>(
    json: &'a str,
    depth: usize,
    bounded: bool,
    work: &'a Work,
) -> Option<Option<Lines<'a>>> {
    work.read(json.len(), OBJECT_WORK);
    let mut walk = Walk { json, at: 0 };
    let mut keys = KeyLines::default();
    let mut every = Vec::new();
    let mut left_out = false;
    walk.take(OBJECT_START).then_some(())?;
    let mut more = !walk.take(OBJECT_END);
    while more && work.go_on(walk.rest()) {
        work.spend(KEY_WORK);
        let key = Key::read(walk.value()?, work)?;
        walk.take(KEY_END).then_some(())?;
        let value = walk.value()?;
        if keys.hides(&key) {
            #[cfg(test)]
            reached::note(reached::Branch::Hidden);
        } else {
            let repeats = keys.dropped.is_some() && keys.lines.contains_key(&key);
            if repeats && json.len() <= REREAD_LIMIT {
                return Some(None);
            }
            left_out |= repeats;
            let mut lines = Lines::default();
            Under {
                name: &key.text,
                depth,
                lines: &mut lines,
                work,
            }
            .add(value)?;
            if bounded {
                keys.set(key, lines);
                keys.drop_hidden();
            } else {
                work.spend(lines.fields.len().saturating_mul(KEPT_LINE_WORK));
                every.push((key, lines));
            }
        }
        more = walk.next_of(OBJECT_END)?;
    }
    let mut lines = if bounded {
        keys.into_lines()
    } else {
        in_key_order(every, work)
    };
    if left_out {
        lines.leave_out_rest();
    }
    Some(Some(lines))
}

/// The lines of the keys of an object, each key with the lines of its last value, in
/// key order, up to those that take more than the stored text holds. `every` holds each
/// key read with the lines of its value, in the order read. Sorting them once goes over
/// the memory in order, where putting each key in its place in a tree goes all over it.
fn in_key_order<'a>(mut every: Vec<(Key<'a>, Lines<'a>)>, work: &Work) -> Lines<'a> {
    every.sort_by(|(left, _), (right, _)| {
        work.spend(SORT_WORK);
        left.cmp(right)
    });
    let mut all = Lines::default();
    let mut keys = every.into_iter().peekable();
    while let Some((key, lines)) = keys.next() {
        if keys.peek().is_some_and(|(next, _)| *next == key) {
            continue;
        }
        if all.is_full() {
            break;
        }
        all.append(lines);
    }
    all
}

/// Where the lines of a value go: under `name`, the key of the nearest object around
/// the value, which `depth` objects and arrays surround.
struct Under<'l, 'a> {
    name: &'l Name<'a>,
    depth: usize,
    lines: &'l mut Lines<'a>,
    work: &'a Work,
}

impl<'a> Under<'_, 'a> {
    /// Adds the lines of the strings in the JSON value `json`. Numbers, booleans and
    /// nulls give no line. `None` when the value cannot be read, which a value that
    /// the parser checked never is.
    fn add(&mut self, json: &'a str) -> Option<()> {
        match json.bytes().next()? {
            QUOTE => {
                let raw: &RawValue = serde_json::from_str(json).ok()?;
                self.work.spend(STRING_WORK);
                if let Some(value) = string_prefix(raw, prefix_limit(self.name)) {
                    self.push(Value::Text(value));
                }
            }
            OBJECT_START | ARRAY_START if self.depth >= NESTING_LIMIT => {
                let text = has_text(json);
                #[cfg(test)]
                reached::note(if text {
                    reached::Branch::LeftOut
                } else {
                    reached::Branch::NoText
                });
                if text {
                    self.push(Value::Deep);
                }
            }
            OBJECT_START => self
                .lines
                .append(object_lines(json, self.depth + 1, self.work)?),
            ARRAY_START => self.add_items(json)?,
            _ => {}
        }
        Some(())
    }

    /// Adds the lines of the items of the JSON list `json` until they take more than
    /// the stored text holds; the items after them are passed over.
    fn add_items(&mut self, json: &'a str) -> Option<()> {
        self.work.read(json.len(), LIST_WORK);
        let mut walk = Walk { json, at: 0 };
        walk.take(ARRAY_START).then_some(())?;
        let mut items = Under {
            name: self.name,
            depth: self.depth + 1,
            lines: self.lines,
            work: self.work,
        };
        let mut more = !walk.take(ARRAY_END);
        while more {
            if items.lines.is_full() {
                #[cfg(test)]
                reached::note(reached::Branch::RestOfList);
                return Some(());
            }
            if !items.work.go_on(walk.rest()) {
                return Some(());
            }
            items.work.spend(ITEM_WORK);
            items.add(walk.value()?)?;
            more = walk.next_of(ARRAY_END)?;
        }
        Some(())
    }

    fn push(&mut self, value: Value) {
        self.work.spend(LINE_WORK);
        self.lines.push(Field {
            name: self.name.clone(),
            value,
        });
    }
}

/// A walk over JSON text that the parser checked, token by token.
struct Walk<'a> {
    json: &'a str,
    /// Where the walk stands.
    at: usize,
}

impl<'a> Walk<'a> {
    /// The next byte that is no white space, which the walk then stands at.
    fn peek(&mut self) -> Option<u8> {
        let rest = self.json.as_bytes().get(self.at..)?;
        self.at += rest
            .iter()
            .take_while(|byte| WHITE_SPACE.contains(byte))
            .count();
        self.json.as_bytes().get(self.at).copied()
    }

    /// The text from where the walk stands on.
    fn rest(&self) -> &'a str {
        self.json.get(self.at..).unwrap_or_default()
    }

    /// Takes `byte` if it comes next.
    fn take(&mut self, byte: u8) -> bool {
        let next = self.peek() == Some(byte);
        self.at += usize::from(next);
        next
    }

    /// Takes the next value whole and gives its text.
    fn value(&mut self) -> Option<&'a str> {
        self.peek()?;
        let start = self.at;
        self.at += value_len(self.json.as_bytes().get(start..)?)?;
        self.json.get(start..self.at)
    }

    /// After a value of an object or a list that `end` closes: whether another value
    /// follows.
    fn next_of(&mut self, end: u8) -> Option<bool> {
        if self.take(VALUE_END) {
            return Some(true);
        }
        self.take(end).then_some(false)
    }
}

/// Bytes of the JSON value at the start of `json`, which the parser checked. Brackets
/// are only counted, as the parser matched them, so no depth takes heap.
fn value_len(json: &[u8]) -> Option<usize> {
    match *json.first()? {
        QUOTE => string_len(json),
        OBJECT_START | ARRAY_START => {
            let mut open = 0_usize;
            let mut at = 0;
            loop {
                match *json.get(at)? {
                    QUOTE => at += string_len(json.get(at..)?)? - 1,
                    OBJECT_START | ARRAY_START => open += 1,
                    OBJECT_END | ARRAY_END => {
                        open -= 1;
                        if open == 0 {
                            return Some(at + 1);
                        }
                    }
                    _ => {}
                }
                at += 1;
            }
        }
        // A number or a literal ends where the value does.
        _ => Some(
            json.iter()
                .position(|byte| {
                    [VALUE_END, OBJECT_END, ARRAY_END].contains(byte) || WHITE_SPACE.contains(byte)
                })
                .unwrap_or(json.len()),
        ),
    }
}

/// Bytes of the JSON string at the start of `json`, its quotes included.
fn string_len(json: &[u8]) -> Option<usize> {
    let mut at = 1;
    loop {
        match *json.get(at)? {
            QUOTE => return Some(at + 1),
            ESCAPE => at += 2,
            _ => at += 1,
        }
    }
}

/// Whether a non-empty string value lies anywhere in the JSON text `json`, which the
/// parser checked; keys do not count. Goes over the bytes once, with no recursion and
/// no heap, so no depth can exhaust either. A string whose text in JSON is not empty
/// is not empty once read, as each escape gives a character.
fn has_text(json: &str) -> bool {
    let mut walk = Walk { json, at: 0 };
    while let Some(start) = json
        .as_bytes()
        .get(walk.at..)
        .and_then(|rest| rest.iter().position(|byte| *byte == QUOTE))
    {
        walk.at += start;
        let Some(string) = walk.value() else {
            return false;
        };
        if string != EMPTY_STRING && walk.peek() != Some(KEY_END) {
            return true;
        }
    }
    false
}

/// Reads a list of edits for the fields of [`EDIT_FIELDS`] of each item that is an
/// object, until the fields read take more than the stored text holds: no later
/// field can show in it then.
struct EditList<'w>(&'w Work);

impl<'de> Visitor<'de> for EditList<'_> {
    type Value = Vec<Field<'static>>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(EXPECTED_LIST)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Self::Value, A::Error> {
        let work = self.0;
        let mut lines = Lines::default();
        while !lines.is_full() {
            let Some(item) = items.next_element::<&'de RawValue>()? else {
                return Ok(lines.fields);
            };
            if !work.go_on(item.get()) {
                break;
            }
            work.spend(ITEM_WORK);
            if first_byte(item) != Some(OBJECT_START) {
                continue;
            }
            let edit = object_fields(item.get(), &EDIT_FIELDS, false, work)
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

/// The lines of the keys of an object read so far, in key order, each key with the
/// lines of its last value; keys that give no line are left out.
#[derive(Default)]
struct KeyLines<'a> {
    lines: BTreeMap<Key<'a>, Lines<'a>>,
    /// The fewest bytes that all these lines take.
    floor: usize,
    /// The smallest key dropped, if any: the lines of the keys below it take more
    /// than the stored text holds, so no key from it on can show.
    dropped: Option<Key<'a>>,
}

impl<'a> KeyLines<'a> {
    fn hides(&self, key: &Key<'_>) -> bool {
        self.dropped.as_ref().is_some_and(|dropped| key >= dropped)
    }

    /// Gives `key` the lines of its last value.
    fn set(&mut self, key: Key<'a>, lines: Lines<'a>) {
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

mod key;
#[cfg(test)]
pub(super) mod reached;
mod work;
