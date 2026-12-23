//! Message content: a string or a list of content blocks, read from the raw JSON
//! that the records keep, when it is needed.
//!
//! A block is read in two passes like a line: a probe reads its type, then the struct
//! of that type reads it. Blocks of an unknown type are kept as [`Block::Unknown`]
//! without their type name and counted, never an error.
//!
//! Only the first [`MAX_CONTENT_BLOCKS`] items of a content list are read. The items
//! after them are checked like the rest of the line, then skipped without being kept
//! and only counted, so however many items a content list holds, no more than that
//! many of them are kept in memory. Other parts of a line are not bounded by this
//! limit.

#[cfg(test)]
mod tests;

use std::fmt;

use serde::de::{Deserialize, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::value::RawValue;

use super::envelope::{
    Checked, FieldTally, JsonStr, from_raw_json, lenient_struct, lossy_string, lossy_text,
};
use super::probe::TypeProbe;
use super::records::UserLine;
use crate::sensitive::Sensitive;

/// `origin.kind` of a turn that a person started.
const HUMAN_ORIGIN: &str = "human";

/// Starts of user text that Claude Code wrote, not the person: command and shell
/// output, background task notices and the marker of an interrupted request.
const INJECTED_TEXT_PREFIXES: [&str; 7] = [
    "<local-command-stdout>",
    "<local-command-caveat>",
    "<bash-stdout>",
    "<bash-stderr>",
    "<command-message>",
    "<task-notification>",
    "[Request interrupted by user",
];

/// Most items of a content list that are read into blocks.
pub const MAX_CONTENT_BLOCKS: usize = 4096;

/// The type of a text block.
const TEXT_TYPE: &str = "text";
/// The key of the text of a text block.
const TEXT_KEY: &str = "text";
/// Opens a JSON string.
const QUOTE: char = '"';

/// The content of a message.
pub enum Content {
    /// Plain text.
    Text(Sensitive<String>),
    /// A list of content blocks: its first [`MAX_CONTENT_BLOCKS`] items, read, and
    /// the number of the items after them, which are not.
    Blocks {
        /// The blocks of the items read, in list order.
        blocks: Vec<Block>,
        /// The number of the items after them.
        dropped: u64,
    },
}

impl Content {
    /// Reads the content of a message; `None` when it is neither a string nor a
    /// list. An escape of an unpaired surrogate in string content becomes U+FFFD, as
    /// in the text of a block.
    pub fn parse(raw: &RawValue) -> Option<Self> {
        if let Some(text) = lossy_string(raw) {
            return Some(Self::Text(Sensitive::new(text)));
        }
        let mut blocks = Vec::new();
        let dropped = read_list(raw, |item| blocks.push(Block::parse(item)))?;
        Some(Self::Blocks { blocks, dropped })
    }
}

/// One content block.
pub enum Block {
    /// A `text` block.
    Text(TextBlock),
    /// A `thinking` block.
    Thinking(ThinkingBlock),
    /// A `tool_use` block: a tool call of the model.
    ToolUse(ToolUseBlock),
    /// A `tool_result` block: the answer to a tool call.
    ToolResult(ToolResultBlock),
    /// An `image` block.
    Image(ImageBlock),
    /// A block of a type that this version does not know; its name is not kept.
    Unknown,
    /// A list item that is not an object with a string `type`.
    Invalid,
}

impl Block {
    /// Reads one item of a content list.
    pub fn parse(raw: &RawValue) -> Self {
        let Ok(probe) = TypeProbe::parse(raw.get()) else {
            return Self::Invalid;
        };
        let block = match probe.name() {
            TEXT_TYPE => from_raw_json(raw).map(Self::Text),
            "thinking" => from_raw_json(raw).map(Self::Thinking),
            "tool_use" => from_raw_json(raw).map(Self::ToolUse),
            "tool_result" => from_raw_json(raw).map(Self::ToolResult),
            "image" => from_raw_json(raw).map(Self::Image),
            _ => Some(Self::Unknown),
        };
        block.unwrap_or(Self::Invalid)
    }

    /// Unknown and mismatched keys of the block.
    pub fn field_tally(&self) -> FieldTally {
        match self {
            Self::Text(block) => block.field_tally(),
            Self::Thinking(block) => block.field_tally(),
            Self::ToolUse(block) => block.field_tally(),
            Self::ToolResult(block) => block.field_tally(),
            Self::Image(block) => block.field_tally(),
            Self::Unknown | Self::Invalid => FieldTally::default(),
        }
    }
}

/// Prints the shape only; the text is transcript content.
impl fmt::Debug for Content {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(text) => f.debug_tuple("Text").field(text).finish(),
            Self::Blocks { blocks, dropped } => f
                .debug_struct("Blocks")
                .field("blocks", blocks)
                .field("dropped", dropped)
                .finish(),
        }
    }
}

/// Prints the block type and the tally; the record types print no field either.
impl fmt::Debug for Block {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text(block) => f.debug_tuple("Text").field(block).finish(),
            Self::Thinking(block) => f.debug_tuple("Thinking").field(block).finish(),
            Self::ToolUse(block) => f.debug_tuple("ToolUse").field(block).finish(),
            Self::ToolResult(block) => f.debug_tuple("ToolResult").field(block).finish(),
            Self::Image(block) => f.debug_tuple("Image").field(block).finish(),
            Self::Unknown => f.write_str("Unknown"),
            Self::Invalid => f.write_str("Invalid"),
        }
    }
}

lenient_struct! {
    /// A `text` block.
    pub struct TextBlock ignoring ["type", "citations"] {
        /// The text.
        text: Sensitive<String> = "text" via lossy_text,
    }
}

/// The raw JSON string of the text of a list item that [`Block::parse`] reads as a
/// text block with text; `None` for every other item. The text is found in place,
/// without the copy that a [`TextBlock`] holds: the keys are read as a text block
/// reads them, so an item that fails there fails here too, and the last `text` key
/// counts, `null` included.
pub(crate) fn text_block_text(item: &RawValue) -> Option<&RawValue> {
    let probe = TypeProbe::parse(item.get()).ok()?;
    if probe.name() != TEXT_TYPE {
        return None;
    }
    let TextOfBlock(text) = serde_json::from_str(item.get()).ok()?;
    text.filter(|text| text.get().starts_with(QUOTE))
}

/// The raw value of the last `text` key of an object; see [`text_block_text`].
struct TextOfBlock<'a>(Option<&'a RawValue>);

impl<'de> Deserialize<'de> for TextOfBlock<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct TextVisitor;

        impl<'de> Visitor<'de> for TextVisitor {
            type Value = TextOfBlock<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut text = None;
                while let Some(key) = map.next_key::<JsonStr<'de>>()? {
                    let value: &'de RawValue = map.next_value()?;
                    if key.as_str() == TEXT_KEY {
                        text = Some(value);
                    }
                }
                Ok(TextOfBlock(text))
            }
        }

        deserializer.deserialize_map(TextVisitor)
    }
}

lenient_struct! {
    /// A `thinking` block; its text is mostly empty and only the signature is kept
    /// by the API.
    pub struct ThinkingBlock ignoring ["type", "signature"] {
        /// The thinking text.
        thinking: Sensitive<String> = "thinking" via lossy_text,
    }
}

lenient_struct! {
    /// A `tool_use` block.
    pub struct ToolUseBlock ignoring ["type", "caller"] {
        /// Id of the call, repeated by its result.
        id: String = "id",
        /// Name of the tool.
        name: String = "name",
        /// Input of the call, kept as raw JSON.
        input: Sensitive<Box<RawValue>> = "input",
    }
}

lenient_struct! {
    /// A `tool_result` block.
    pub struct ToolResultBlock ignoring ["type"] {
        /// Id of the call this block answers.
        tool_use_id: String = "tool_use_id",
        /// A string or a list of blocks, kept as raw JSON.
        content: Sensitive<Box<RawValue>> = "content",
        /// Whether the call failed.
        is_error: bool = "is_error",
    }
}

lenient_struct! {
    /// An `image` block.
    pub struct ImageBlock ignoring ["type"] {
        /// Where the image data is, kept as raw JSON.
        source: Sensitive<Box<RawValue>> = "source",
    }
}

/// Telling a person's prompt apart, which needs the content.
impl UserLine {
    /// The text of the line as a prompt: string content, or the first text block
    /// with string text in a list without tool results. A list item that is not a
    /// block could be a damaged tool result, so it rules the list out too. Only the
    /// items of a list that [`Content::parse`] reads count.
    pub fn prompt_text(&self) -> Option<Sensitive<String>> {
        let raw = self.message.as_ref()?.content.as_ref()?;
        match Content::parse(raw.expose())? {
            Content::Text(text) => Some(text),
            Content::Blocks { blocks, .. } => {
                if blocks
                    .iter()
                    .any(|block| matches!(block, Block::ToolResult(_) | Block::Invalid))
                {
                    return None;
                }
                blocks.into_iter().find_map(|block| match block {
                    Block::Text(text) => text.text,
                    _ => None,
                })
            }
        }
    }

    /// Whether a person typed the line: prompt text that Claude Code did not
    /// inject, no tool result, a human origin if any, not a compaction summary and
    /// not in a side chain. A flag or an origin of another type counts against it,
    /// and so do prompt text of white space only and a content list item read that
    /// is not a block.
    pub fn is_human_prompt(&self) -> bool {
        let typed = is_unset(self.is_meta.as_ref())
            && is_unset(self.is_sidechain.as_ref())
            && is_unset(self.is_compact_summary.as_ref())
            && self.tool_use_result.is_none()
            && self.origin.as_ref().is_none_or(|origin| {
                origin
                    .valid()
                    .is_some_and(|origin| origin.kind.as_deref() == Some(HUMAN_ORIGIN))
            });
        if !typed {
            return false;
        }
        self.prompt_text().is_some_and(|text| {
            let text = text.expose().trim_start();
            !text.is_empty()
                && !INJECTED_TEXT_PREFIXES
                    .iter()
                    .any(|prefix| text.starts_with(prefix))
        })
    }
}

/// Whether a flag is missing or false; a value of another type is neither.
fn is_unset(flag: Option<&Checked<bool>>) -> bool {
    matches!(flag, None | Some(Checked::Valid(false)))
}

/// Reads a content list with [`read_first_items`], up to [`MAX_CONTENT_BLOCKS`] items.
pub(crate) fn read_list<'a>(raw: &'a RawValue, read: impl FnMut(&'a RawValue)) -> Option<u64> {
    read_first_items(raw, MAX_CONTENT_BLOCKS, read)
}

/// Reads a JSON list item by item: gives each of its first `most` items to `read`,
/// then skips the items after them, which the parser still checks, without keeping
/// them. Returns the number of the skipped items; `None` when the value is not a list.
pub(crate) fn read_first_items<'a>(
    raw: &'a RawValue,
    most: usize,
    read: impl FnMut(&'a RawValue),
) -> Option<u64> {
    let mut deserializer = serde_json::Deserializer::from_str(raw.get());
    let dropped = deserializer
        .deserialize_seq(ListItems { most, read })
        .ok()?;
    deserializer.end().ok()?;
    Some(dropped)
}

/// The visitor of [`read_first_items`]: how many items it reads and the function that
/// reads one.
struct ListItems<F> {
    most: usize,
    read: F,
}

impl<'de, F: FnMut(&'de RawValue)> Visitor<'de> for ListItems<F> {
    type Value = u64;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("a list")
    }

    fn visit_seq<A: SeqAccess<'de>>(mut self, mut items: A) -> Result<u64, A::Error> {
        for _ in 0..self.most {
            let Some(item) = items.next_element()? else {
                return Ok(0);
            };
            (self.read)(item);
        }
        let mut dropped: u64 = 0;
        while items.next_element::<IgnoredAny>()?.is_some() {
            dropped += 1;
        }
        Ok(dropped)
    }
}
