//! First pass over a transcript line: only the record type is read.
//!
//! The probe checks that the line is a JSON object with a string `type` and skips
//! every other value without copying it; the record is then read by the type that
//! the probe picked.

use std::fmt;

use serde::de::{Deserialize, Deserializer, Error, IgnoredAny, MapAccess, Visitor};

use super::envelope::JsonStr;
use super::records::TitleKind;

/// Known record types that this version does not read into a struct. A line of one
/// of them is counted as known, not as unknown.
pub const UNREAD_TYPES: [&str; 23] = [
    "api-request",
    "api-request-blob",
    "api-request-route",
    "api-request-shape",
    "artifact-autoreact-ledger",
    "artifact-comment-monitor",
    "atis-latch",
    "bridge-session",
    "call-started",
    "data-flow-incomplete",
    "data-flow-records",
    "derived-from",
    "file-history-delta",
    "file-history-snapshot",
    "frame-link",
    "history-suppression",
    "isolation-latch",
    "mode",
    "permission-mode",
    "pr-link",
    "queue-operation",
    "session-owner",
    "tools-used",
];

/// Key of the type in every line and content block.
const TYPE_KEY: &str = "type";

/// The type of a line or content block, read without the rest of it. It stays inside
/// the crate because its parse error can quote the line.
pub(crate) struct TypeProbe<'a> {
    /// Value of the `type` key.
    name: JsonStr<'a>,
}

impl<'a> TypeProbe<'a> {
    /// Reads the type of a line. Fails when the line is not JSON, not an object, or
    /// has no string `type`; when `type` repeats, the last one wins.
    ///
    /// # Errors
    ///
    /// The `serde_json` error; its message can quote the line, so callers keep only
    /// its class and position ([`crate::issue::ParseIssue::from_json_error`]).
    pub(crate) fn parse(line: &'a str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(line)
    }

    /// The type name as written.
    pub(crate) fn name(&self) -> &str {
        self.name.as_str()
    }

    /// What the type name says about the record.
    pub(crate) fn kind(&self) -> RecordKind {
        RecordKind::from_name(self.name())
    }
}

impl<'de> Deserialize<'de> for TypeProbe<'de> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ProbeVisitor;

        impl<'de> Visitor<'de> for ProbeVisitor {
            type Value = TypeProbe<'de>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object with a string type")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let mut name = None;
                while let Some(key) = map.next_key::<JsonStr<'de>>()? {
                    if key.as_str() == TYPE_KEY {
                        name = Some(map.next_value::<JsonStr<'de>>()?);
                    } else {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
                name.map(|name| TypeProbe { name })
                    .ok_or_else(|| A::Error::missing_field(TYPE_KEY))
            }
        }

        deserializer.deserialize_map(ProbeVisitor)
    }
}

/// What a record type name says about the record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RecordKind {
    /// A model response line (`assistant`).
    Assistant,
    /// A user line: a prompt or a tool result (`user`).
    User,
    /// A session title record.
    Title(TitleKind),
    /// The last prompt of the session and the leaf of its active branch
    /// (`last-prompt`).
    LastPrompt,
    /// A note of Claude Code itself (`system`).
    System,
    /// Context added next to a prompt or a tool result (`attachment`).
    Attachment,
    /// The session that the conversation goes on in (`continued-in`).
    ContinuedIn,
    /// The conversation that a subagent started with (`fork-context-ref`).
    ForkContext,
    /// What the session has cost so far (`cost-state`).
    CostState,
    /// A known type that this version does not read; the name is from
    /// [`UNREAD_TYPES`].
    Unread(&'static str),
    /// A type that this version does not know. Only the line is counted: the type
    /// field can hold any text, so its value is not kept.
    Unknown,
}

impl RecordKind {
    /// Classifies a record type name.
    pub fn from_name(name: &str) -> Self {
        match name {
            "assistant" => Self::Assistant,
            "user" => Self::User,
            "ai-title" => Self::Title(TitleKind::Ai),
            "custom-title" => Self::Title(TitleKind::Custom),
            "agent-name" => Self::Title(TitleKind::AgentName),
            "last-prompt" => Self::LastPrompt,
            "system" => Self::System,
            "attachment" => Self::Attachment,
            "continued-in" => Self::ContinuedIn,
            "fork-context-ref" => Self::ForkContext,
            "cost-state" => Self::CostState,
            other => UNREAD_TYPES
                .iter()
                .copied()
                .find(|known| *known == other)
                .map_or(Self::Unknown, Self::Unread),
        }
    }
}
