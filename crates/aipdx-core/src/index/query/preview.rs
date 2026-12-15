//! What a page of a session shows of the stored text of a block: its first bytes, up
//! to a limit that depends on the kind of the block, cut on a character boundary; and
//! how much of a text fits in what is left of a page, counted as JSON writes it.

use std::str;

use crate::dto::session::BlockKind;

/// Most bytes shown of the text of a text block, and of a title: 8 KiB.
const TEXT_PREVIEW: usize = 8 * 1024;
/// Most bytes shown of the input of a tool call: 4 KiB, as much as the index stores of
/// it, so a stored input is shown whole.
const TOOL_INPUT_PREVIEW: usize = 4 * 1024;
/// Most bytes shown of the text of a tool result: 2 KiB.
const TOOL_RESULT_PREVIEW: usize = 2 * 1024;
/// Bytes handed out of the stored text of a block: one more than the largest preview, so
/// that a text longer than its preview shows as such.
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

/// The longest start of `text`, ended on a character boundary, that JSON writes in at
/// most `room` bytes, quotes left out; whether any of `text` is left out; and the bytes
/// of JSON that the start takes, which are taken from `room`. Once `text` is cut, no
/// room is left.
pub(super) fn take<'a>(text: &'a str, room: &mut usize) -> (&'a str, bool, usize) {
    let mut used = 0;
    for (at, byte) in text.bytes().enumerate() {
        let next = used + json_len(byte);
        if next > *room {
            let end = text.floor_char_boundary(at);
            *room = 0;
            // The bytes between the boundary and the cut belong to one character past
            // ASCII, one byte of JSON each.
            return (&text[..end], true, used - (at - end));
        }
        used = next;
    }
    *room -= used;
    (text, false, used)
}

/// Bytes that JSON takes for `byte` of a string: two for a quote, a backslash and the
/// control characters with a short escape, six for the other control characters, one
/// for any other byte.
const fn json_len(byte: u8) -> usize {
    match byte {
        b'"' | b'\\' | b'\x08' | b'\t' | b'\n' | b'\x0c' | b'\r' => 2,
        0..=0x1f => 6,
        _ => 1,
    }
}

#[cfg(test)]
mod tests;
