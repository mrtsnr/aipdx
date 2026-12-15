//! What a page of a session shows of the stored text of a block: its first bytes, up
//! to a limit that depends on the kind of the block, cut on a character boundary.

use std::str;

use crate::dto::session::BlockKind;

/// Most bytes shown of the text of a text block, and of a title: 8 KiB.
const TEXT_PREVIEW: usize = 8 * 1024;
/// Most bytes shown of the input of a tool call: 4 KiB, as much as the index stores of
/// it, so a stored input is shown whole.
const TOOL_INPUT_PREVIEW: usize = 4 * 1024;
/// Most bytes shown of the text of a tool result: 2 KiB.
const TOOL_RESULT_PREVIEW: usize = 2 * 1024;
/// Bytes read of the stored text of a block: one more than the largest preview, so that
/// a text longer than its preview shows as such.
pub(super) const TEXT_PREFIX: usize = TEXT_PREVIEW + 1;

/// Most bytes shown of the text of a block of `kind`: none for a block of thinking, an
/// image, a document or another kind, whose text a page does not show.
pub(super) const fn preview_limit(kind: BlockKind) -> usize {
    match kind {
        BlockKind::Text | BlockKind::Title => TEXT_PREVIEW,
        BlockKind::ToolUse => TOOL_INPUT_PREVIEW,
        BlockKind::ToolResult => TOOL_RESULT_PREVIEW,
        BlockKind::Thinking
        | BlockKind::RedactedThinking
        | BlockKind::Image
        | BlockKind::Document
        | BlockKind::Other => 0,
    }
}

/// The start of `text`, at most `most` bytes and ended on a character boundary, and
/// whether any of `text` is left out; `None` when the bytes kept are not UTF-8.
///
/// `text` may itself be the start of a longer text, cut anywhere, as long as it holds
/// more than `most` bytes when it is cut.
pub(super) fn cut(text: &[u8], most: usize) -> Option<(&str, bool)> {
    if text.len() <= most {
        return str::from_utf8(text).ok().map(|whole| (whole, false));
    }
    let kept = &text[..most];
    let shown = match str::from_utf8(kept) {
        Ok(shown) => shown,
        // The cut fell inside the last character: keep the characters before it.
        Err(error) if error.error_len().is_none() => {
            str::from_utf8(&kept[..error.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    Some((shown, true))
}

#[cfg(test)]
mod tests;
