//! The rows of the `content_blocks` table that the content of a message and a title
//! record become. Nothing here reads a file or writes the database.
//!
//! String content is one text block. A content list gives one row per item that the
//! parser reads, at most [`MAX_CONTENT_BLOCKS`] of them, in list order, also for a
//! block whose text the index does not keep, so that a view can hold its place. The
//! text of a block is stored by the rules of [`stored_text`], except the input of a
//! tool call, which is stored as `flatten_tool_input` returns it. An
//! escape of an unpaired surrogate in the text of a string, a text block, a tool
//! result or a title record is stored as U+FFFD.
//!
//! [`MAX_CONTENT_BLOCKS`]: crate::transcript::MAX_CONTENT_BLOCKS

use std::mem;

use serde_json::Value;
use serde_json::value::RawValue;

use super::rows::non_empty;
use super::text::{StoredText, StoredTextBuilder, stored_text};
use crate::index::schema::flatten_tool_input;
use crate::sensitive::Sensitive;
use crate::transcript::{
    Block, ParseCounters, ToolResultBlock, ToolUseBlock, read_list, text_block_text,
};

/// Separator between the text items of a tool result list.
const RESULT_ITEM_SEPARATOR: &str = "\n";

/// The `kind` column; each name is one that its CHECK in `index/schema/v1.sql`
/// allows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum BlockKind {
    /// A text block, or string content.
    Text,
    /// A tool call of the model.
    ToolUse,
    /// The answer to a tool call.
    ToolResult,
    /// A thinking block; its text is not stored.
    Thinking,
    /// An image block; it has no text.
    Image,
    /// The text of a title record.
    Title,
    /// A block of a type that this version does not read, or a list item that is
    /// not a block; no text is stored.
    Other,
}

impl BlockKind {
    /// The name stored in the `kind` column.
    pub(super) const fn name(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::ToolUse => "tool_use",
            Self::ToolResult => "tool_result",
            Self::Thinking => "thinking",
            Self::Image => "image",
            Self::Title => "title",
            Self::Other => "other",
        }
    }
}

/// A row of the `content_blocks` table, without the message it belongs to and the
/// columns copied from that message. Every value fits its column. It has no `Debug`:
/// the text is transcript content.
pub(super) struct BlockRow {
    /// Place of the block in its message, counted from 0.
    pub(super) block_index: i64,
    /// What the block is.
    pub(super) kind: BlockKind,
    /// Name of the tool that a tool call names; `None` for other blocks and for an
    /// empty name.
    pub(super) tool_name: Option<String>,
    /// Id of the call that a tool call or a tool result names; `None` for other
    /// blocks and for an empty id, which names no call.
    pub(super) tool_use_id: Option<String>,
    /// Whether the call that a tool result answers failed, which only `true` sets;
    /// `None` for other blocks.
    pub(super) is_error: Option<bool>,
    /// The stored text; `None` when the block keeps none.
    pub(super) text: Option<Sensitive<String>>,
    /// Bytes of the text as [`StoredText`] counts them; 0 without text.
    pub(super) text_len: i64,
    /// Whether the stored text is not the whole text: it was cut, or items of a tool
    /// result list were skipped, which can leave a tool result with no text at all.
    pub(super) truncated: bool,
    /// The xxh3 hash of the stored text, when there is one.
    pub(super) text_hash: Option<i64>,
}

impl BlockRow {
    /// A row with the given text and no tool columns.
    fn new(block_index: i64, kind: BlockKind, stored: StoredText) -> Self {
        Self {
            block_index,
            kind,
            tool_name: None,
            tool_use_id: None,
            is_error: None,
            text: stored.text,
            // A stored length is at most that of a line, which the reader limits.
            text_len: i64::try_from(stored.len).unwrap_or(i64::MAX),
            truncated: stored.truncated,
            text_hash: stored.hash,
        }
    }
}

/// The rows of the content of a message: one text block for string content, one row
/// per item read of a list, and none for content of another JSON type. The blocks of a
/// list, and the items skipped after them in the list and in its tool results, are
/// added to `counters`.
pub(super) fn content_rows(
    content: &Sensitive<Box<RawValue>>,
    counters: &mut ParseCounters,
) -> Vec<BlockRow> {
    let content = content.expose();
    let mut text = StoredTextBuilder::new();
    if text.push_json_str(content) {
        return vec![BlockRow::new(0, BlockKind::Text, text.finish())];
    }
    let mut blocks = Vec::new();
    let Some(dropped) = read_list(content, |item| blocks.push(Block::parse(item))) else {
        return Vec::new();
    };
    counters.add_blocks(&blocks, dropped);
    (0..)
        .zip(blocks)
        .map(|item| block_row(item, counters))
        .collect()
}

/// The one block of a title record, its text stored like that of a text block. A
/// record without text under the key of its type, or with empty text, still has
/// its block, with no text, as a text block does.
pub(super) fn title_block(text: Option<&Sensitive<String>>) -> BlockRow {
    let stored = text.map_or(StoredText::NONE, |text| stored_text(text.expose()));
    BlockRow::new(0, BlockKind::Title, stored)
}

/// The row of one item of a content list; the items that its tool result skips are
/// added to `counters`.
fn block_row((block_index, block): (i64, Block), counters: &mut ParseCounters) -> BlockRow {
    match block {
        Block::Text(block) => BlockRow::new(block_index, BlockKind::Text, text_of(block.text)),
        Block::ToolUse(block) => tool_use_row(block_index, block),
        Block::ToolResult(block) => tool_result_row(block_index, block, counters),
        Block::Thinking(_) => BlockRow::new(block_index, BlockKind::Thinking, StoredText::NONE),
        Block::Image(_) => BlockRow::new(block_index, BlockKind::Image, StoredText::NONE),
        Block::Unknown | Block::Invalid => {
            BlockRow::new(block_index, BlockKind::Other, StoredText::NONE)
        }
    }
}

/// The row of a tool call. Its input is flattened under the tool's name, or under an
/// empty name, which no known tool has, when the call names none.
fn tool_use_row(block_index: i64, block: ToolUseBlock) -> BlockRow {
    let tool_name = non_empty(block.name);
    let text = block.input.map_or(StoredText::NONE, |input| {
        tool_input_text(tool_name.as_deref().unwrap_or_default(), &input)
    });
    BlockRow {
        tool_name,
        tool_use_id: non_empty(block.id),
        ..BlockRow::new(block_index, BlockKind::ToolUse, text)
    }
}

/// The row of a tool result. Its text is marked as cut when it is longer than the
/// stored limit, or when items of its list were skipped; `text_len` counts the joined
/// text of the items read only.
fn tool_result_row(
    block_index: i64,
    block: ToolResultBlock,
    counters: &mut ParseCounters,
) -> BlockRow {
    let text = block.content.map_or(StoredText::NONE, |content| {
        result_stored(&content, counters)
    });
    BlockRow {
        tool_use_id: non_empty(block.tool_use_id),
        is_error: Some(block.is_error == Some(true)),
        ..BlockRow::new(block_index, BlockKind::ToolResult, text)
    }
}

/// The stored text of a tool result: string content, or the text of the text items
/// of a list joined by [`RESULT_ITEM_SEPARATOR`], one item read at a time, as the
/// text of one string; images and other items are left out. None is stored for
/// content of another JSON type. Like a message, a list is read up to its first
/// [`MAX_CONTENT_BLOCKS`] items; the items after them are added to `counters` and
/// mark the text as cut.
///
/// [`MAX_CONTENT_BLOCKS`]: crate::transcript::MAX_CONTENT_BLOCKS
fn result_stored(content: &Sensitive<Box<RawValue>>, counters: &mut ParseCounters) -> StoredText {
    let content = content.expose();
    let mut text = StoredTextBuilder::new();
    if text.push_json_str(content) {
        return text.finish();
    }
    let Some(dropped) = push_text_items(&mut text, content) else {
        return StoredText::NONE;
    };
    counters.dropped_result_items += dropped;
    let stored = text.finish();
    StoredText {
        truncated: stored.truncated || dropped > 0,
        ..stored
    }
}

/// Gives `text` the text of each text item of the list `content`, after a separator
/// from the second on; an item with empty text counts as one. Returns the number of
/// items skipped after the first [`MAX_CONTENT_BLOCKS`]; `None` when `content` is no
/// list.
///
/// [`MAX_CONTENT_BLOCKS`]: crate::transcript::MAX_CONTENT_BLOCKS
fn push_text_items(text: &mut StoredTextBuilder, content: &RawValue) -> Option<u64> {
    let mut after_first = false;
    read_list(content, |item| {
        let Some(item_text) = text_block_text(item) else {
            return;
        };
        if mem::replace(&mut after_first, true) {
            text.push_str(RESULT_ITEM_SEPARATOR);
        }
        // The text of a text item is a string.
        text.push_json_str(item_text);
    })
}

/// The stored input of a tool call: the input read into a JSON tree and flattened.
/// Input that the parser does not read into a tree, such as input nested deeper than
/// its recursion limit, stores no text.
fn tool_input_text(tool_name: &str, input: &Sensitive<Box<RawValue>>) -> StoredText {
    let Ok(tree) = serde_json::from_str::<Value>(input.expose().get()) else {
        return StoredText::NONE;
    };
    let flat = flatten_tool_input(tool_name, &Sensitive::new(tree));
    StoredText::whole(flat.text.into_inner(), flat.truncated)
}

/// The stored form of a text, when there is one.
fn text_of(text: Option<Sensitive<String>>) -> StoredText {
    text.map_or(StoredText::NONE, |text| stored_text(text.expose()))
}

#[cfg(test)]
mod reference;
#[cfg(test)]
mod tests;
