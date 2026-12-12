//! The text of a tool result as it was read before the one-pass builder, kept for
//! tests to hold the builder to: the whole string decoded, or the text items decoded
//! one by one and joined into one copy.

use serde_json::value::RawValue;

use super::RESULT_ITEM_SEPARATOR;
use crate::sensitive::Sensitive;
use crate::transcript::{Block, ParseCounters, lossy_string, read_list};

/// The text of a tool result before it is stored: string content as it is, or the
/// text of the text items of a list joined by [`RESULT_ITEM_SEPARATOR`], one item
/// read at a time; images and other items are left out. Like a message, a list is
/// read up to its first [`MAX_CONTENT_BLOCKS`] items, and the items after them are
/// added to `counters`. Comes with whether any item was skipped; `None` for content
/// of another JSON type.
///
/// [`MAX_CONTENT_BLOCKS`]: crate::transcript::MAX_CONTENT_BLOCKS
pub(super) fn reference_result_text(
    content: &Sensitive<Box<RawValue>>,
    counters: &mut ParseCounters,
) -> Option<(String, bool)> {
    if let Some(text) = lossy_string(content.expose()) {
        return Some((text, false));
    }
    let mut joined: Option<String> = None;
    let dropped = read_list(content.expose(), |item| {
        let Block::Text(block) = Block::parse(item) else {
            return;
        };
        let Some(text) = block.text else {
            return;
        };
        if let Some(joined) = joined.as_mut() {
            joined.push_str(RESULT_ITEM_SEPARATOR);
            joined.push_str(text.expose());
        } else {
            joined = Some(text.into_inner());
        }
    })?;
    counters.dropped_result_items += dropped;
    Some((joined.unwrap_or_default(), dropped > 0))
}
