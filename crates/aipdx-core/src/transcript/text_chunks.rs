//! The text of a JSON string in pieces or a character at a time, read without a copy
//! of the whole text.
//!
//! The runs between escapes are lent from the raw value as they are; each escape
//! gives one character. The rule for surrogates is that of [`lossy_string`]: an
//! escape of an unpaired UTF-16 surrogate becomes one U+FFFD, a pair one character.
//!
//! [`lossy_string`]: super::envelope::lossy_string

use std::ops::{ControlFlow, RangeInclusive};

use serde_json::value::RawValue;

/// Opens and closes a JSON string.
const QUOTE: char = '"';
/// Starts an escape.
const ESCAPE: char = '\\';
/// The escape of a UTF-16 code unit, before its hex digits.
const UNIT_ESCAPE: &str = "u";
/// Hex digits of a code unit.
const UNIT_DIGITS: usize = 4;
/// The radix of the digits.
const HEX: u32 = 16;
/// The escapes of one character, after the backslash, and what each stands for.
const CHARACTER_ESCAPES: [(&str, &str); 8] = [
    ("\"", "\""),
    ("\\", "\\"),
    ("/", "/"),
    ("b", "\u{8}"),
    ("f", "\u{c}"),
    ("n", "\n"),
    ("r", "\r"),
    ("t", "\t"),
];
/// The surrogates that lead and those that trail a pair.
const LEADING: RangeInclusive<u16> = 0xD800..=0xDBFF;
const TRAILING: RangeInclusive<u16> = 0xDC00..=0xDFFF;
/// The first code point that a pair stands for.
const FIRST_PAIRED: u32 = 0x1_0000;
/// The bits that each surrogate of a pair carries.
const SURROGATE_BITS: u32 = 10;

/// Gives the text of the JSON string `raw` to `take` in pieces, in order, until
/// `take` breaks. `None` when `raw` is no string; `Some(Break)` when `take` broke.
///
/// A raw value that the line parser took holds no white space around the value and
/// only escapes that the parser checked, all but the surrogates. An escape that is
/// not one gives `None` once the text before it was given, but for an unpaired
/// leading surrogate right before it; such a value never reaches one.
pub(crate) fn lossy_chunks(
    raw: &RawValue,
    take: impl FnMut(&str) -> ControlFlow<()>,
) -> Option<ControlFlow<()>> {
    let body = raw.get().strip_prefix(QUOTE)?.strip_suffix(QUOTE)?;
    let mut decoder = Decoder { take, lead: None };
    match decoder.run(body) {
        ControlFlow::Continue(()) => Some(ControlFlow::Continue(())),
        ControlFlow::Break(Stop::Taken) => Some(ControlFlow::Break(())),
        ControlFlow::Break(Stop::Invalid) => None,
    }
}

/// Why a [`Decoder`] stopped early.
enum Stop {
    /// The taker broke.
    Taken,
    /// An escape that JSON does not have.
    Invalid,
}

/// Reads escapes and hands the text on.
struct Decoder<F> {
    /// Takes each piece of the text.
    take: F,
    /// A leading surrogate whose pair may follow.
    lead: Option<u16>,
}

impl<F: FnMut(&str) -> ControlFlow<()>> Decoder<F> {
    /// Reads the body of a string, between its quotes.
    fn run(&mut self, mut rest: &str) -> ControlFlow<Stop> {
        while let Some(at) = rest.find(ESCAPE) {
            if at > 0 {
                self.text(&rest[..at])?;
            }
            rest = self.escape(&rest[at + ESCAPE.len_utf8()..])?;
        }
        if !rest.is_empty() {
            self.text(rest)?;
        }
        self.unpaired()
    }

    /// Reads the escape at the start of `rest`, after its backslash, and returns what
    /// follows it.
    fn escape<'a>(&mut self, rest: &'a str) -> ControlFlow<Stop, &'a str> {
        let Some((name, after)) = rest.split_at_checked(1) else {
            return ControlFlow::Break(Stop::Invalid);
        };
        if name == UNIT_ESCAPE {
            let Some((digits, after)) = after.split_at_checked(UNIT_DIGITS) else {
                return ControlFlow::Break(Stop::Invalid);
            };
            let Some(unit) = hex_unit(digits) else {
                return ControlFlow::Break(Stop::Invalid);
            };
            self.unit(unit)?;
            return ControlFlow::Continue(after);
        }
        let Some((_, text)) = CHARACTER_ESCAPES.iter().find(|(escape, _)| *escape == name) else {
            return ControlFlow::Break(Stop::Invalid);
        };
        self.text(text)?;
        ControlFlow::Continue(after)
    }

    /// Reads one UTF-16 code unit: a leading surrogate waits for its pair.
    fn unit(&mut self, unit: u16) -> ControlFlow<Stop> {
        if let Some(lead) = self.lead.take() {
            if TRAILING.contains(&unit) {
                return self.character(paired(lead, unit));
            }
            self.character(char::REPLACEMENT_CHARACTER)?;
        }
        if LEADING.contains(&unit) {
            self.lead = Some(unit);
            return ControlFlow::Continue(());
        }
        // A trailing surrogate alone is no character.
        self.character(char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER))
    }

    /// Hands on text that is not a trailing surrogate, after a lead that waited.
    fn text(&mut self, text: &str) -> ControlFlow<Stop> {
        self.unpaired()?;
        self.hand_on(text)
    }

    /// A leading surrogate that waited gets no pair.
    fn unpaired(&mut self) -> ControlFlow<Stop> {
        if self.lead.take().is_some() {
            return self.character(char::REPLACEMENT_CHARACTER);
        }
        ControlFlow::Continue(())
    }

    fn character(&mut self, character: char) -> ControlFlow<Stop> {
        let mut buffer = [0; char::MAX_LEN_UTF8];
        self.hand_on(character.encode_utf8(&mut buffer))
    }

    fn hand_on(&mut self, text: &str) -> ControlFlow<Stop> {
        (self.take)(text).map_break(|()| Stop::Taken)
    }
}

/// The characters of the text of the JSON string `raw`, read like [`lossy_chunks`] one
/// at a time, so that two strings can be read side by side; `None` when `raw` is no
/// string. An escape that is not one ends the characters; a raw value that the line
/// parser took never holds one.
pub(crate) fn lossy_chars(raw: &RawValue) -> Option<LossyChars<'_>> {
    let body = raw.get().strip_prefix(QUOTE)?.strip_suffix(QUOTE)?;
    Some(LossyChars { rest: body })
}

/// The characters of the text of a JSON string, read from its raw body without a copy;
/// made by `default`, those of an empty string.
#[derive(Clone, Default)]
pub(crate) struct LossyChars<'a> {
    /// The raw body of the string after the characters read, without the closing quote.
    rest: &'a str,
}

impl<'a> LossyChars<'a> {
    /// The raw body of the string after the characters read: all of it before the
    /// first one.
    pub(crate) const fn as_str(&self) -> &'a str {
        self.rest
    }

    /// Takes the text before the next escape, lent from the raw body, up to the first
    /// character boundary at or past `most` bytes; empty at an escape, at the end, and
    /// for `most` 0.
    pub(crate) fn take_text(&mut self, most: usize) -> &'a str {
        let run = self.rest.find(ESCAPE).unwrap_or(self.rest.len());
        let (text, rest) = self
            .rest
            .split_at(run.min(self.rest.ceil_char_boundary(most)));
        self.rest = rest;
        text
    }

    /// Reads the escape at the start of `rest`, after its backslash: its character and
    /// what follows it.
    fn escape(rest: &str) -> Option<(char, &str)> {
        let (name, after) = rest.split_at_checked(1)?;
        if name == UNIT_ESCAPE {
            let (unit, after) = Self::unit(after)?;
            if !LEADING.contains(&unit) {
                // A trailing surrogate alone is no character.
                let character = char::from_u32(u32::from(unit));
                return Some((character.unwrap_or(char::REPLACEMENT_CHARACTER), after));
            }
            // A leading surrogate takes the escape of a trailing one after it as its
            // pair; without one it is unpaired, and what follows is read on its own.
            return Some(
                after
                    .strip_prefix(ESCAPE)
                    .and_then(|rest| rest.strip_prefix(UNIT_ESCAPE))
                    .and_then(Self::unit)
                    .filter(|(trail, _)| TRAILING.contains(trail))
                    .map_or((char::REPLACEMENT_CHARACTER, after), |(trail, rest)| {
                        (paired(unit, trail), rest)
                    }),
            );
        }
        let (_, text) = CHARACTER_ESCAPES
            .iter()
            .find(|(escape, _)| *escape == name)?;
        text.chars().next().map(|character| (character, after))
    }

    /// Reads the hex digits of a code unit at the start of `rest`: the unit and what
    /// follows it.
    fn unit(rest: &str) -> Option<(u16, &str)> {
        let (digits, after) = rest.split_at_checked(UNIT_DIGITS)?;
        hex_unit(digits).map(|unit| (unit, after))
    }
}

impl Iterator for LossyChars<'_> {
    type Item = char;

    fn next(&mut self) -> Option<char> {
        let mut chars = self.rest.chars();
        let first = chars.next()?;
        let read = if first == ESCAPE {
            Self::escape(chars.as_str())
        } else {
            Some((first, chars.as_str()))
        };
        let Some((character, rest)) = read else {
            self.rest = Default::default();
            return None;
        };
        self.rest = rest;
        Some(character)
    }
}

/// Bytes compared at a time while looking for where two raw bodies first differ.
const SHARED_CHUNK: usize = 64;
/// Bytes of an escape of one character, and of a code unit, backslash included.
const SHORT_ESCAPE_LEN: usize = 2;
const UNIT_ESCAPE_LEN: usize = SHORT_ESCAPE_LEN + UNIT_DIGITS;

impl LossyChars<'_> {
    /// Skips the raw text that both this string and `other` go on with, as far as it
    /// reads the same whatever follows it: up to the last place before the first byte
    /// where they differ that no character or escape spans and where no leading
    /// surrogate waits for its pair. Both then stand at the same place of their text,
    /// having passed over the same characters. Returns whether any byte was skipped.
    pub(crate) fn skip_shared(&mut self, other: &mut LossyChars<'_>) -> bool {
        let skip = settled(self.rest, shared_len(self.rest, other.rest));
        self.rest = &self.rest[skip..];
        other.rest = &other.rest[skip..];
        skip > 0
    }
}

/// Bytes that `left` and `right` start with alike.
fn shared_len(left: &str, right: &str) -> usize {
    let (left, right) = (left.as_bytes(), right.as_bytes());
    let most = left.len().min(right.len());
    let mut at = 0;
    while at + SHARED_CHUNK <= most && left[at..at + SHARED_CHUNK] == right[at..at + SHARED_CHUNK] {
        at += SHARED_CHUNK;
    }
    at + left[at..most]
        .iter()
        .zip(&right[at..most])
        .take_while(|(left, right)| left == right)
        .count()
}

/// The last place at or before byte `end` of the raw body `raw` up to which its text
/// reads the same whatever bytes follow `end`.
fn settled(raw: &str, end: usize) -> usize {
    let whole = raw.floor_char_boundary(end);
    let Some(last) = raw[..whole].rfind(ESCAPE) else {
        return whole;
    };
    // A run of backslashes starts where a character or an escape ends; from there on
    // they pair up into escaped backslashes, and an odd one out starts an escape.
    if backslashes_up_to(raw, last).is_multiple_of(SHORT_ESCAPE_LEN)
        || escape_settles(raw, last, end)
    {
        return whole;
    }
    before_waiting_lead(raw, last)
}

/// How many backslashes in a row end at byte `at` of `raw`, it included.
fn backslashes_up_to(raw: &str, at: usize) -> usize {
    raw.as_bytes()[..=at]
        .iter()
        .rev()
        .take_while(|byte| char::from(**byte) == ESCAPE)
        .count()
}

/// Whether the escape that starts at byte `at` of `raw`, the last backslash before
/// byte `end`, ends by `end` and reads the same whatever follows `end`. An escape of a
/// leading surrogate does only once a byte after it shows that no escape follows.
fn escape_settles(raw: &str, at: usize, end: usize) -> bool {
    if at + SHORT_ESCAPE_LEN > end {
        return false;
    }
    if raw.get(at + ESCAPE.len_utf8()..at + SHORT_ESCAPE_LEN) != Some(UNIT_ESCAPE) {
        return true;
    }
    let unit_end = at + UNIT_ESCAPE_LEN;
    let Some(unit) = raw.get(at + SHORT_ESCAPE_LEN..unit_end).and_then(hex_unit) else {
        return false;
    };
    unit_end < end || (unit_end == end && !LEADING.contains(&unit))
}

/// Byte `at` of `raw`, where an escape starts, or the start of the escape of a leading
/// surrogate right before it, whose pair that escape may be.
fn before_waiting_lead(raw: &str, at: usize) -> usize {
    let Some(lead) = at.checked_sub(UNIT_ESCAPE_LEN) else {
        return at;
    };
    let waits = raw
        .as_bytes()
        .get(lead)
        .is_some_and(|byte| char::from(*byte) == ESCAPE)
        && !backslashes_up_to(raw, lead).is_multiple_of(SHORT_ESCAPE_LEN)
        && raw.get(lead + ESCAPE.len_utf8()..lead + SHORT_ESCAPE_LEN) == Some(UNIT_ESCAPE)
        && raw
            .get(lead + SHORT_ESCAPE_LEN..at)
            .and_then(hex_unit)
            .is_some_and(|unit| LEADING.contains(&unit));
    if waits { lead } else { at }
}

/// The code unit that four hex digits write; `None` for anything else.
fn hex_unit(digits: &str) -> Option<u16> {
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    u16::from_str_radix(digits, HEX).ok()
}

/// The character of a surrogate pair.
fn paired(lead: u16, trail: u16) -> char {
    let high = u32::from(lead - LEADING.start());
    let low = u32::from(trail - TRAILING.start());
    char::from_u32(FIRST_PAIRED + (high << SURROGATE_BITS | low))
        .unwrap_or(char::REPLACEMENT_CHARACTER)
}

#[cfg(test)]
mod tests;
