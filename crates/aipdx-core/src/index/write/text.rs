//! What the index stores of the text of a content block.
//!
//! Text that Claude Code injects between `<system-reminder>` tags is dropped, then the
//! rest is cut to [`STORED_TEXT_LIMIT`] bytes on a character boundary. The input of a
//! tool call has a format and limit of its own (`index::schema::flatten_tool_input`)
//! and is stored as that function returns it.

use crate::index::hash::xxh3;
use crate::sensitive::Sensitive;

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
pub(super) fn stored_text(raw: &str) -> StoredText {
    let mut text = without_reminders(raw);
    let len = text.len();
    text.truncate(text.floor_char_boundary(STORED_TEXT_LIMIT));
    let truncated = text.len() < len;
    StoredText::kept(text, len, truncated)
}

/// `raw` without its reminders, in one pass from start to end.
fn without_reminders(raw: &str) -> String {
    let mut kept = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((before, after)) = rest.split_once(REMINDER_START) {
        kept.push_str(before);
        let Some((_, tail)) = after.split_once(REMINDER_END) else {
            return kept;
        };
        rest = tail;
    }
    kept.push_str(rest);
    kept
}

#[cfg(test)]
mod tests;
