//! An object key of tool input, decoded only as far as its line can show.

use std::cmp::Ordering;
use std::ops::Deref;
use std::rc::Rc;

use serde_json::value::RawValue;

#[cfg(test)]
use super::reached;
use super::work::{COMPARE_WORK, ESCAPED_KEY_WORK, REST_BYTE_WORK};
use super::{ESCAPE, TOOL_INPUT_LIMIT, Work};
use crate::transcript::{LossyChars, lossy_chars};

/// Bytes of the text of a key that are decoded: one more than the whole stored text
/// holds. A key longer than that has a line that never shows, as its name alone takes
/// more than the text, and its line takes more than the text holds whatever its name.
const KEY_START: usize = TOOL_INPUT_LIMIT + 1;

/// Most bytes of the decoded start of a key: the last character decoded starts
/// before [`KEY_START`] bytes.
const MOST_KEY_START: usize = KEY_START - 1 + char::MAX_LEN_UTF8;

/// A key of an object, read like [`lossy_chars`]: one U+FFFD for each escape of an
/// unpaired surrogate. A key without an escape is lent from the input whole. A key
/// with one is decoded up to the first character boundary at or past [`KEY_START`]
/// bytes, and is cut there when it goes on: the rest of it is read again from the
/// input, side by side with the rest of another key, only to compare the two.
///
/// Keys compare and are equal by their whole text, as strings do; each comparison
/// counts its work.
pub(super) struct Key<'a> {
    /// The text of the key, or for a key that is cut, its start.
    pub(super) text: Name<'a>,
    /// For a key that is cut, the characters after its start, read from the input.
    rest: Option<LossyChars<'a>>,
    work: &'a Work,
}

impl<'a> Key<'a> {
    /// The key of the JSON string `json`; `None` when `json` is no string, which an
    /// object key that the parser checked never is.
    pub(super) fn read(json: &'a str, work: &'a Work) -> Option<Self> {
        let raw: &'a RawValue = serde_json::from_str(json).ok()?;
        let mut chars = lossy_chars(raw)?;
        let body = chars.as_str();
        if !body.as_bytes().contains(&ESCAPE) {
            return Some(Self {
                text: Name::Lent(body),
                rest: None,
                work,
            });
        }
        work.spend(ESCAPED_KEY_WORK);
        let mut text = String::with_capacity(body.len().min(MOST_KEY_START));
        while text.len() < KEY_START {
            let lent = chars.take_text(KEY_START - text.len());
            if !lent.is_empty() {
                text.push_str(lent);
            } else if let Some(character) = chars.next() {
                text.push(character);
            } else {
                break;
            }
        }
        let rest = chars.clone().next().is_some().then_some(chars);
        #[cfg(test)]
        if rest.is_some() {
            reached::note(if text.len() > KEY_START {
                reached::Branch::CutInCharacter
            } else {
                reached::Branch::Cut
            });
        }
        Some(Self {
            text: Name::Shared(Rc::from(text)),
            rest,
            work,
        })
    }

    /// Whether the key is `name`.
    pub(super) fn is(&self, name: &str) -> bool {
        self.rest.is_none() && *self.text == *name
    }

    /// The bytes of the key from byte `at` of its text on.
    fn after(&self, at: usize) -> KeyBytes<'_> {
        KeyBytes {
            piece: Piece::Lent(&self.text.as_bytes()[at..]),
            rest: self.rest.clone().unwrap_or_default(),
        }
    }
}

impl Ord for Key<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        self.work.spend(COMPARE_WORK);
        let common = self.text.len().min(other.text.len());
        let start = self.text.as_bytes()[..common].cmp(&other.text.as_bytes()[..common]);
        if start.is_ne() || (self.rest.is_none() && other.rest.is_none()) {
            return start.then(self.text.len().cmp(&other.text.len()));
        }
        let (mut left, mut right) = (self.after(common), other.after(common));
        let unread = left.rest.as_str().len() + right.rest.as_str().len();
        let order = compare_rest(&mut left, &mut right);
        let read = unread - left.rest.as_str().len() - right.rest.as_str().len();
        self.work.spend(read.saturating_mul(REST_BYTE_WORK));
        order
    }
}

impl PartialOrd for Key<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Key<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Key<'_> {}

/// The text of a key, which names the lines of its value: lent from the input, or
/// decoded once and shared by each of those lines.
#[derive(Clone)]
#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(in crate::index::schema::tool_use) enum Name<'a> {
    Lent(&'a str),
    Shared(Rc<str>),
}

impl Deref for Name<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        match self {
            Self::Lent(text) => text,
            Self::Shared(text) => text,
        }
    }
}

/// Compares the rest of two keys a piece at a time, as their UTF-8 bytes. Where both
/// stand between pieces, the raw text that both go on with is passed over at once.
fn compare_rest(left: &mut KeyBytes<'_>, right: &mut KeyBytes<'_>) -> Ordering {
    loop {
        if left.held().is_empty()
            && right.held().is_empty()
            && left.rest.skip_shared(&mut right.rest)
        {
            #[cfg(test)]
            reached::note(reached::Branch::RestSkipped);
        }
        let (left_piece, right_piece) = (left.piece(), right.piece());
        let common = left_piece.len().min(right_piece.len());
        if common == 0 {
            #[cfg(test)]
            reached::note(if left_piece.len() == right_piece.len() {
                reached::Branch::RestEqual
            } else {
                reached::Branch::RestEnds
            });
            return left_piece.len().cmp(&right_piece.len());
        }
        let order = left_piece[..common].cmp(&right_piece[..common]);
        if order.is_ne() {
            #[cfg(test)]
            reached::note(reached::Branch::RestDiffers);
            return order;
        }
        left.advance(common);
        right.advance(common);
    }
}

/// The UTF-8 bytes of a key from some point on, a piece at a time.
struct KeyBytes<'k> {
    /// What is left of the piece at hand.
    piece: Piece<'k>,
    /// The characters after the piece at hand.
    rest: LossyChars<'k>,
}

/// Bytes of a key: lent from the key or the input, or the UTF-8 form of a character
/// that an escape writes, from `from` on.
enum Piece<'k> {
    Lent(&'k [u8]),
    Held {
        bytes: [u8; char::MAX_LEN_UTF8],
        from: usize,
        to: usize,
    },
}

impl KeyBytes<'_> {
    /// The bytes of the piece at hand, the next one when it is used up; empty at the
    /// end of the key.
    fn piece(&mut self) -> &[u8] {
        if self.held().is_empty() {
            // All the text before the next escape.
            let lent = self.rest.take_text(usize::MAX);
            self.piece = if !lent.is_empty() {
                Piece::Lent(lent.as_bytes())
            } else if let Some(character) = self.rest.next() {
                let mut bytes = [0; char::MAX_LEN_UTF8];
                let to = character.encode_utf8(&mut bytes).len();
                Piece::Held { bytes, from: 0, to }
            } else {
                Piece::Lent(&[])
            };
        }
        self.held()
    }

    fn held(&self) -> &[u8] {
        match &self.piece {
            Piece::Lent(bytes) => bytes,
            Piece::Held { bytes, from, to } => &bytes[*from..*to],
        }
    }

    /// Uses up `count` bytes of the piece at hand.
    fn advance(&mut self, count: usize) {
        match &mut self.piece {
            Piece::Lent(bytes) => *bytes = &bytes[count..],
            Piece::Held { from, .. } => *from += count,
        }
    }
}

#[cfg(test)]
mod tests;
