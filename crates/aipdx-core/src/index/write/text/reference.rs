//! The stored text as it was made before the one-pass builder, kept for tests to hold
//! the builder to: the whole text copied without its reminders, then cut.

use super::{REMINDER_END, REMINDER_START, STORED_TEXT_LIMIT, StoredText};

/// The stored form of `raw`: every reminder dropped first, then the rest cut.
///
/// A reminder runs from a start tag to the first end tag after it, both tags
/// included, or to the end of the text when no end tag follows. An end tag without a
/// start tag before it stays. A second start tag inside a reminder does not nest: the
/// reminder still ends at the first end tag, and what follows, the outer end tag
/// included, is stored. Only empty text stores nothing; white space is stored.
pub(in crate::index::write) fn reference_stored_text(raw: &str) -> StoredText {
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
