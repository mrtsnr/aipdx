//! The session list and the messages of one session.
//!
//! Every message comes with its flags, the lines that Claude Code added to the
//! conversation included; which of them to hide is up to the view.

use serde::{Deserialize, Serialize};

use super::page::{Cursor, Page};
use super::text::ShownText;

/// Asks for a page of the session list, newest first.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SessionListRequest {
    /// Lists the sessions of this project only; `null` lists those of every project.
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    pub project_id: Option<i64>,
    /// Lists the sessions under this transcript root only; `null` lists those of
    /// every root.
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    pub root_id: Option<i64>,
    /// The cursor of the previous page; `null` asks for the first page.
    pub cursor: Option<Cursor>,
    /// Most sessions on the page.
    pub limit: u32,
}

/// A session in the session list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SessionSummary {
    /// The session id, as in the name of its transcript file.
    pub id: String,
    /// Row id of its project; `null` until a line of the session names a working
    /// directory.
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    pub project_id: Option<i64>,
    /// The title from the title records of the transcript; `null` when it has none.
    pub title: Option<ShownText>,
    /// The working directory of the session; `null` until a line names one.
    pub cwd: Option<ShownText>,
    /// Time of its first line with a time, in milliseconds since the Unix epoch.
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    pub first_ts: Option<i64>,
    /// Time of its last line with a time, in milliseconds since the Unix epoch.
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    pub last_ts: Option<i64>,
    /// Whether its transcript file is gone.
    pub source_gone: bool,
}

/// Asks for a page of the messages of a session, oldest first.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SessionRequest {
    /// The session id, as in the name of its transcript file.
    pub id: String,
    /// The subagent of the session; `null` or an empty string asks for the main
    /// conversation.
    pub agent_id: Option<String>,
    /// The cursor of the previous page; `null` asks for the first page.
    pub cursor: Option<Cursor>,
    /// Most messages on the page.
    pub limit: u32,
}

/// What a session view shows above the messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SessionHeader {
    /// The session id, as in the name of its transcript file.
    pub id: String,
    /// Row id of its project; `null` when no line names a working directory.
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    pub project_id: Option<i64>,
    /// The title from the title records of the transcript; `null` when it has none.
    pub title: Option<ShownText>,
    /// The working directory of the session; `null` when no line names one.
    pub cwd: Option<ShownText>,
    /// Time of its first line with a time, in milliseconds since the Unix epoch.
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    pub first_ts: Option<i64>,
    /// Time of its last line with a time, in milliseconds since the Unix epoch.
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    pub last_ts: Option<i64>,
    /// Whether its transcript file is gone.
    pub source_gone: bool,
}

/// The header of a session and a page of its messages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct SessionView {
    /// The session itself.
    pub header: SessionHeader,
    /// Its messages, oldest first.
    pub page: Page<MessageView>,
}

/// Who wrote a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum Role {
    /// The user, or Claude Code on the user's behalf.
    User,
    /// The model.
    Assistant,
}

/// A message of a session.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct MessageView {
    /// Row id of the message; unique, so it can key a list.
    #[cfg_attr(feature = "ts", ts(as = "f64"))]
    pub id: i64,
    /// Who wrote it.
    pub role: Role,
    /// Its time in milliseconds since the Unix epoch; `null` when it has none.
    #[cfg_attr(feature = "ts", ts(as = "Option<f64>"))]
    pub ts: Option<i64>,
    /// Whether it belongs to a side conversation.
    pub is_sidechain: bool,
    /// Whether Claude Code added it, such as a note on a command it ran.
    pub is_meta: bool,
    /// Whether it is the summary that replaced a compacted part of the conversation.
    pub is_compact_summary: bool,
    /// Its blocks, in order.
    pub blocks: Vec<BlockView>,
}

/// The kind of a block of a message.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub enum BlockKind {
    /// Plain text.
    Text,
    /// A call of a tool.
    ToolUse,
    /// The result of a tool call.
    ToolResult,
    /// The model's thinking.
    Thinking,
    /// Thinking that the model provider withheld.
    RedactedThinking,
    /// An image.
    Image,
    /// A document.
    Document,
    /// A title record.
    Title,
    /// Any other block.
    Other,
}

/// A block of a message.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS), ts(export))]
pub struct BlockView {
    /// Position of the block in its message, from 0.
    pub index: u32,
    /// What the block holds.
    pub kind: BlockKind,
    /// Its text, possibly cut short; `null` when the block has none to show.
    pub text: Option<ShownText>,
    /// Whether the text was cut short or left out, so that more of it exists.
    pub truncated: bool,
    /// The name of the tool of a tool call; `null` for other blocks.
    pub tool_name: Option<ShownText>,
    /// Whether a tool result reports a failure; `null` when the block does not say.
    pub is_error: Option<bool>,
}

#[cfg(test)]
mod tests;
