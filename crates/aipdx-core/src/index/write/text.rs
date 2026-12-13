//! What the index stores of the text of a content block.
//!
//! Text that Claude Code injects between `<system-reminder>` tags is dropped, then the
//! rest is cut to [`STORED_TEXT_LIMIT`] bytes on a character boundary. The input of a
//! tool call has a format and limit of its own (`index::schema::flatten_tool_input`)
//! and is stored as that function returns it.
//!
//! Both steps happen in one pass that copies no more than it stores: a
//! [`StoredTextBuilder`] takes the text in pieces, drops the reminders as it goes and
//! keeps the first bytes of the rest, while it still counts the bytes after them.

use std::ops::ControlFlow;

use serde_json::value::RawValue;

use crate::index::hash::xxh3;
use crate::sensitive::Sensitive;
use crate::transcript::lossy_chunks;

/// Starts injected text; matched exactly, case included.
const REMINDER_START: &str = "<system-reminder>";
/// Ends injected text; matched exactly, case included.
const REMINDER_END: &str = "</system-reminder>";
/// Most bytes stored of the text of a text, tool result or title block: 64 KiB.
pub(super) const STORED_TEXT_LIMIT: usize = 64 * 1024;

/// The stored form of a text: the `text`, `text_len`, `truncated` and `text_hash`
/// columns of a content block. It has no `Debug`: the text is transcript content.
pub(super) struct StoredText {
    /// The stored text; `None` when nothing is left to store.
    pub(super) text: Option<Sensitive<String>>,
    /// Bytes of the text: from [`stored_text`], after dropping reminders and before
    /// cutting; from [`StoredText::whole`], of the text given, so of the cut text when
    /// its maker cut it. 0 when nothing is stored.
    pub(super) len: usize,
    /// Whether the text was cut.
    pub(super) truncated: bool,
    /// The xxh3 hash of the stored text, when there is one.
    pub(super) hash: Option<i64>,
}

impl StoredText {
    /// No text: for a block whose text the index does not keep.
    pub(super) const NONE: Self = Self {
        text: None,
        len: 0,
        truncated: false,
        hash: None,
    };

    /// Stores `text` as it is, already cut by its maker when `truncated` is set.
    pub(super) fn whole(text: String, truncated: bool) -> Self {
        let len = text.len();
        Self::kept(text, len, truncated)
    }

    /// Stores `text`, cut from `len` bytes; empty text stores nothing. Memory beyond
    /// the text is given back, so a cut text holds no more than it stores.
    fn kept(mut text: String, len: usize, truncated: bool) -> Self {
        if text.is_empty() {
            return Self::NONE;
        }
        text.shrink_to_fit();
        let hash = xxh3(text.as_bytes());
        Self {
            text: Some(Sensitive::new(text)),
            len,
            truncated,
            hash: Some(hash),
        }
    }
}

/// The stored form of `raw`: every reminder dropped first, then the rest cut.
///
/// A reminder runs from a start tag to the first end tag after it, both tags
/// included, or to the end of the text when no end tag follows. An end tag without a
/// start tag before it stays. A second start tag inside a reminder does not nest: the
/// reminder still ends at the first end tag, and what follows, the outer end tag
/// included, is stored. Only empty text stores nothing; white space is stored.
///
/// The rule cannot tell an injected reminder from text that only mentions the start
/// tag: such text loses everything from the tag to the first end tag after it, or to
/// its end when none follows, and the stored length and the cut mark count only what
/// is left, so nothing marks the loss.
pub(super) fn stored_text(raw: &str) -> StoredText {
    let mut text = StoredTextBuilder::new();
    text.push_str(raw);
    text.finish()
}

/// Makes the stored form of a text given in pieces, by the rules of [`stored_text`],
/// in one pass: it holds the bytes it keeps and at most a tag cut short by the end
/// of a piece, never the whole text. Pieces may split a tag anywhere.
///
/// The tags begin with the only `<` in them, so the bytes of a tag matched so far can
/// never begin another tag: when the next byte does not go on the tag, only that byte
/// can, and the first tag in the text is found as a search of the whole text finds it.
pub(super) struct StoredTextBuilder {
    /// The text kept so far, at most [`STORED_TEXT_LIMIT`] bytes.
    kept: String,
    /// Bytes of the text without reminders so far, kept or not.
    len: usize,
    /// Whether a character did not fit: nothing after it is kept.
    full: bool,
    /// Where the pass is in the tags.
    matcher: Matcher,
}

impl StoredTextBuilder {
    /// A builder that has been given no text.
    pub(super) const fn new() -> Self {
        Self {
            kept: String::new(),
            len: 0,
            full: false,
            matcher: Matcher::Outside { matched: 0 },
        }
    }

    /// Adds `text` after the pieces given so far.
    pub(super) fn push_str(&mut self, mut text: &str) {
        while !text.is_empty() {
            text = self.step(text);
        }
    }

    /// Adds the text of the JSON string `raw`, read a piece at a time, with one U+FFFD
    /// for each escape of an unpaired surrogate, and returns `true`. Returns `false`
    /// when `raw` is no string, having added nothing, and at an escape that JSON does
    /// not have, having added the text before it but for an unpaired surrogate right
    /// before it; a raw value that the line parser took holds no such escape.
    pub(super) fn push_json_str(&mut self, raw: &RawValue) -> bool {
        lossy_chunks(raw, |text| {
            self.push_str(text);
            ControlFlow::Continue(())
        })
        .is_some()
    }

    /// The stored form of the text given. A start tag cut short by the end of the text
    /// is text; an unclosed reminder runs to the end.
    pub(super) fn finish(mut self) -> StoredText {
        self.restart();
        let truncated = self.kept.len() < self.len;
        StoredText::kept(self.kept, self.len, truncated)
    }

    /// Reads `text` up to the next byte that the matcher looks at alone, and returns
    /// what is left of it.
    fn step<'a>(&mut self, text: &'a str) -> &'a str {
        let (tag, matched) = self.matcher.progress();
        if matched == 0 {
            return self.pass_to_tag(text, tag);
        }
        if text.as_bytes()[0] != tag[matched] {
            // The byte is looked at again, as the possible start of a tag.
            self.restart();
            return text;
        }
        self.matcher = self.matcher.advanced();
        // The byte matched an ASCII byte of the tag: the rest starts a character.
        &text[1..]
    }

    /// Passes on the text before the next `<`, and matches that `<` as the first byte
    /// of the tag looked for.
    fn pass_to_tag<'a>(&mut self, text: &'a str, tag: &[u8]) -> &'a str {
        let open = char::from(tag[0]);
        let Some(at) = text.find(open) else {
            self.pass(text);
            return "";
        };
        self.pass(&text[..at]);
        self.matcher = self.matcher.advanced();
        &text[at + open.len_utf8()..]
    }

    /// Drops the bytes of a tag matched so far: outside a reminder they were text.
    fn restart(&mut self) {
        if let Matcher::Outside { matched } = self.matcher {
            self.emit(&REMINDER_START[..matched]);
        }
        self.matcher = self.matcher.restarted();
    }

    /// Text outside a reminder is emitted; text inside one is dropped.
    fn pass(&mut self, text: &str) {
        if matches!(self.matcher, Matcher::Outside { .. }) {
            self.emit(text);
        }
    }

    /// Counts `text` and keeps what fits of it: the longest prefix of the whole text
    /// that ends on a character boundary within the limit.
    fn emit(&mut self, text: &str) {
        self.len += text.len();
        if self.full {
            return;
        }
        let room = STORED_TEXT_LIMIT - self.kept.len();
        if text.len() <= room {
            self.kept.push_str(text);
            return;
        }
        self.kept.push_str(&text[..text.floor_char_boundary(room)]);
        self.full = true;
    }
}

/// Where a [`StoredTextBuilder`] is: outside or inside a reminder, with the bytes
/// matched so far of the tag that would end that state.
#[derive(Clone, Copy)]
enum Matcher {
    /// Outside a reminder; the first `matched` bytes of [`REMINDER_START`] wait.
    Outside {
        /// Bytes of the tag matched.
        matched: usize,
    },
    /// Inside a reminder; the first `matched` bytes of [`REMINDER_END`] were seen.
    Inside {
        /// Bytes of the tag matched.
        matched: usize,
    },
}

impl Matcher {
    /// The tag looked for and the bytes of it matched.
    const fn progress(self) -> (&'static [u8], usize) {
        match self {
            Self::Outside { matched } => (REMINDER_START.as_bytes(), matched),
            Self::Inside { matched } => (REMINDER_END.as_bytes(), matched),
        }
    }

    /// One more byte matched; a whole tag switches the state.
    const fn advanced(self) -> Self {
        let (tag, matched) = self.progress();
        let matched = matched + 1;
        match (self, matched == tag.len()) {
            (Self::Outside { .. }, true) => Self::Inside { matched: 0 },
            (Self::Inside { .. }, true) => Self::Outside { matched: 0 },
            (Self::Outside { .. }, false) => Self::Outside { matched },
            (Self::Inside { .. }, false) => Self::Inside { matched },
        }
    }

    /// The same state with nothing matched.
    const fn restarted(self) -> Self {
        match self {
            Self::Outside { .. } => Self::Outside { matched: 0 },
            Self::Inside { .. } => Self::Inside { matched: 0 },
        }
    }
}

#[cfg(test)]
pub(super) mod reference;
#[cfg(test)]
mod tests;
