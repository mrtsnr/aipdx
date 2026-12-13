//! The record types that this version reads: assistant and user lines and the
//! session title records.
//!
//! Keys that the format notes describe but this version does not use are listed as
//! ignored, so only keys that are new to those notes count as unknown. Text that a
//! person or a model wrote is held in [`Sensitive`]; content blocks and tool results
//! stay raw JSON until they are shown.

#[cfg(test)]
mod tests;

use std::fmt;

use serde::de::{Deserialize, Deserializer, IgnoredAny, SeqAccess, Visitor};
use serde_json::value::RawValue;

use super::envelope::{
    Checked, Lenient, envelope_record, from_raw_json, lenient_struct, lossy_text,
};
use crate::sensitive::Sensitive;

/// The first byte of a JSON list.
const LIST_START: u8 = b'[';

envelope_record! {
    /// An `assistant` line. A model response is split over several lines that share
    /// the message id, one content block per line.
    pub struct AssistantLine ignoring [
        "attributionPlugin", "attributionMcpServer", "attributionMcpTool", "advisorModel",
        "serverClassifierRequest", "wireToolInputs", "wireIngestContext", "requestRef",
        "thinkingDisplay", "error", "apiErrorStatus", "apiError", "apiErrorParams",
        "quotaLimits", "isAbortedMidStream", "truncatedAfterOutput",
    ] {
        /// The model response this line is part of.
        message: AssistantMessage = "message",
        /// Id of the API request; missing on synthetic error lines.
        request_id: String = "requestId",
        /// Index of this line's content block in the API response.
        api_block_index: u32 = "apiBlockIndex",
        /// Effort level of the session.
        effort: String = "effort",
        /// Effort level of this turn.
        per_turn_effort: String = "perTurnEffort",
        /// Model that was asked for; only here does the long context suffix show.
        requested_model: String = "requestedModel",
        /// Time spent thinking, in milliseconds.
        thinking_duration_ms: u64 = "thinkingDurationMs",
        /// Whether the line reports an API error instead of a response.
        is_api_error_message: bool = "isApiErrorMessage",
        /// Kind of agent that made the call.
        attribution_agent: String = "attributionAgent",
        /// Skill that made the call.
        attribution_skill: String = "attributionSkill",
    }
}

impl AssistantLine {
    /// Whether this line carries the final usage of its message: it has a stop
    /// reason, a non-empty iteration list or output token details. An empty
    /// iteration list does not make a line final, and neither does a value of another
    /// type under one of these keys: it is counted as mismatched instead.
    pub fn is_final(&self) -> bool {
        let Some(message) = &self.message else {
            return false;
        };
        message.stop_reason.is_some()
            || message.usage.as_ref().is_some_and(|usage| {
                usage.output_tokens_details.is_some()
                    || usage
                        .iterations
                        .as_ref()
                        .is_some_and(|list| !list.is_empty())
            })
    }
}

lenient_struct! {
    /// The `message` object of an assistant line.
    pub struct AssistantMessage ignoring [
        "type", "role", "stop_sequence", "stop_details", "container",
        "context_management", "diagnostics", "input_transformations", "safeguard_results",
    ] {
        /// Id of the model response, shared by all its lines.
        id: String = "id",
        /// Model that answered; `<synthetic>` on error lines.
        model: String = "model",
        /// Why the response stopped; set on final lines only.
        stop_reason: String = "stop_reason",
        /// Token usage reported with this line.
        usage: Usage = "usage",
        /// Content blocks, kept as raw JSON.
        content: Sensitive<Box<RawValue>> = "content",
    }
}

lenient_struct! {
    /// The `usage` object of an assistant message.
    pub struct Usage ignoring [
        "cache_creation", "server_tool_use", "service_tier", "speed", "inference_geo",
        "fallback_credit",
    ] {
        /// Input tokens.
        input_tokens: u64 = "input_tokens",
        /// Output tokens; they grow over the lines of a message.
        output_tokens: u64 = "output_tokens",
        /// Input tokens written to the prompt cache.
        cache_creation_input_tokens: u64 = "cache_creation_input_tokens",
        /// Input tokens read from the prompt cache.
        cache_read_input_tokens: u64 = "cache_read_input_tokens",
        /// Output token details; present on final lines.
        output_tokens_details: OutputTokensDetails = "output_tokens_details",
        /// Usage of each model call of the response.
        iterations: Iterations = "iterations",
    }
}

/// The `iterations` list of a usage. Its items are counted while the list is read;
/// neither they nor the text of the list are kept, only their number, which is also
/// all that `Debug` prints.
pub struct Iterations {
    /// The number of items.
    len: usize,
}

impl Iterations {
    /// The number of items.
    pub fn len(&self) -> usize {
        self.len
    }

    /// Whether the list has no item.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl fmt::Debug for Iterations {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Iterations")
            .field("len", &self.len())
            .finish()
    }
}

impl Lenient for Iterations {
    fn from_raw(raw: &RawValue) -> Option<Self> {
        // A raw value starts with its first token. A value of another type is left
        // out before it is parsed: the parser's error would decode a string to quote it.
        if raw.get().as_bytes().first() != Some(&LIST_START) {
            return None;
        }
        let ItemCount(len) = from_raw_json(raw)?;
        Some(Self { len })
    }
}

/// The number of items of a JSON list, counted without keeping any of them.
struct ItemCount(usize);

impl<'de> Deserialize<'de> for ItemCount {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_seq(ItemCountVisitor)
    }
}

/// Skips the items of a JSON list and counts them.
struct ItemCountVisitor;

impl<'de> Visitor<'de> for ItemCountVisitor {
    type Value = ItemCount;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON list")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut items: A) -> Result<Self::Value, A::Error> {
        let mut len = 0;
        while items.next_element::<IgnoredAny>()?.is_some() {
            len += 1;
        }
        Ok(ItemCount(len))
    }
}

lenient_struct! {
    /// The `output_tokens_details` object of a usage.
    pub struct OutputTokensDetails ignoring [] {
        /// Output tokens spent thinking; already part of the output tokens.
        thinking_tokens: u64 = "thinking_tokens",
    }
}

envelope_record! {
    /// A `user` line: a prompt, a tool result or text injected by Claude Code.
    pub struct UserLine ignoring [
        "serverClassifierContext", "permissionDecision", "turnOrigin", "permissionMode",
        "toolDenialKind", "isVisibleInTranscriptOnly", "turnPosition", "sandboxed",
        "toolEndsTurn", "imagePasteIds", "mcpMeta", "interruptedMessageId",
        "scheduledTaskId",
    ] {
        /// The message: text or a list of content blocks.
        message: UserMessage = "message",
        /// Whether Claude Code injected the line; hidden in the conversation view.
        is_meta: Checked<bool> = "isMeta",
        /// Whether the line is the summary written by a compaction.
        is_compact_summary: Checked<bool> = "isCompactSummary",
        /// Groups the lines of one human turn.
        prompt_id: String = "promptId",
        /// The assistant line whose tool call this line answers.
        source_tool_assistant_uuid: String = "sourceToolAssistantUUID",
        /// Structured tool result: an object, a string or a list, kept as raw JSON.
        tool_use_result: Sensitive<Box<RawValue>> = "toolUseResult",
        /// Who started the turn.
        origin: Checked<Origin> = "origin",
        /// How the prompt was entered.
        prompt_source: String = "promptSource",
    }
}

lenient_struct! {
    /// The `message` object of a user line.
    pub struct UserMessage ignoring ["role"] {
        /// A string or a list of content blocks, kept as raw JSON.
        content: Sensitive<Box<RawValue>> = "content",
    }
}

lenient_struct! {
    /// The `origin` object of a user line.
    pub struct Origin ignoring [] {
        /// `human`, `task-notification`, `peer`, `auto-continuation` or `coordinator`.
        kind: String = "kind",
    }
}

/// The kind of a session title record.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TitleKind {
    /// A title generated by the model (`ai-title`); the last one wins.
    Ai,
    /// A title set by the user (`custom-title`); it wins over generated titles.
    Custom,
    /// The name of a subagent (`agent-name`).
    AgentName,
}

lenient_struct! {
    /// An `ai-title`, `custom-title` or `agent-name` record. Each type uses its own
    /// key for the text; [`TitleLine::text`] picks it.
    pub struct TitleLine ignoring ["type"] {
        /// Session the title belongs to.
        session_id: String = "sessionId",
        /// Text of an `ai-title` record.
        ai_title: Sensitive<String> = "aiTitle" via lossy_text,
        /// Text of a `custom-title` record.
        custom_title: Sensitive<String> = "customTitle" via lossy_text,
        /// Text of an `agent-name` record.
        agent_name: Sensitive<String> = "agentName" via lossy_text,
    }
}

impl TitleLine {
    /// The text under the key of the given record type.
    pub fn text(&self, kind: TitleKind) -> Option<&Sensitive<String>> {
        match kind {
            TitleKind::Ai => self.ai_title.as_ref(),
            TitleKind::Custom => self.custom_title.as_ref(),
            TitleKind::AgentName => self.agent_name.as_ref(),
        }
    }
}

lenient_struct! {
    /// A `last-prompt` record: the last prompt and the leaf of the active branch.
    pub struct LastPromptLine ignoring ["type", "explicit"] {
        /// Session the record belongs to.
        session_id: String = "sessionId",
        /// The record where the active branch ends; it may not be in the file.
        leaf_uuid: String = "leafUuid",
        /// Text of the last prompt.
        last_prompt: Sensitive<String> = "lastPrompt" via lossy_text,
    }
}
