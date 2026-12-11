//! Message content: a string or a list of content blocks, read from the raw JSON
//! that the records keep, when it is needed.
//!
//! A block is read in two passes like a line: a probe reads its type, then the struct
//! of that type reads it. Blocks of an unknown type are kept as [`Block::Unknown`]
//! without their type name and counted, never an error.

use std::fmt;

use serde_json::value::RawValue;

use super::envelope::{
    Checked, FieldTally, from_raw_json, lenient_struct, lossy_string, lossy_text,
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

/// The content of a message.
pub enum Content {
    /// Plain text.
    Text(Sensitive<String>),
    /// A list of content blocks.
    Blocks(Vec<Block>),
}

impl Content {
    /// Reads the content of a message; `None` when it is neither a string nor a
    /// list. An escape of an unpaired surrogate in string content becomes U+FFFD, as
    /// in the text of a block.
    pub fn parse(raw: &RawValue) -> Option<Self> {
        if let Some(text) = lossy_string(raw) {
            return Some(Self::Text(Sensitive::new(text)));
        }
        let items: Vec<&RawValue> = serde_json::from_str(raw.get()).ok()?;
        Some(Self::Blocks(items.into_iter().map(Block::parse).collect()))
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
            "text" => from_raw_json(raw).map(Self::Text),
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
            Self::Blocks(blocks) => f.debug_tuple("Blocks").field(blocks).finish(),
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
    /// block could be a damaged tool result, so it rules the list out too.
    pub fn prompt_text(&self) -> Option<Sensitive<String>> {
        let raw = self.message.as_ref()?.content.as_ref()?;
        match Content::parse(raw.expose())? {
            Content::Text(text) => Some(text),
            Content::Blocks(blocks) => {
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
    /// not in a side chain. A meta or side chain flag or an origin of another type
    /// counts against it, and so do prompt text of white space only and a content
    /// list item that is not a block. A compaction flag of another type is read as
    /// a missing one, so it does not.
    pub fn is_human_prompt(&self) -> bool {
        let typed = is_unset(self.is_meta.as_ref())
            && is_unset(self.is_sidechain.as_ref())
            && self.is_compact_summary != Some(true)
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
