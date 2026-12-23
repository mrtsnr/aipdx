//! The record types that carry the conversation and its names: assistant and user
//! lines, the session title records and the last prompt.
//!
//! Keys that current transcripts carry but this version does not use are listed as
//! ignored, so only new keys count as unknown. Four known keys are left out of the
//! lists, since each could change what is counted or taken for a prompt; they count as
//! unknown until they are read: `supersedesLimitRefusals`, `isUnmetered`, `textNotTyped`
//! and `isVirtual`. Text that a person or a model wrote is held in [`Sensitive`];
//! content blocks and tool results stay raw JSON until they are shown.

use serde_json::value::RawValue;

use super::envelope::{
    Checked, envelope_record, lenient_struct, lossy_text, object_with_short_keys, short_value,
};
use super::usage::{Iterations, Usage};
use crate::sensitive::Sensitive;

envelope_record! {
    /// An `assistant` line. A model response is split over several lines that share
    /// the message id, one content block per line.
    pub struct AssistantLine ignoring [
        "attributionPlugin", "attributionMcpServer", "attributionMcpTool", "advisorModel",
        "serverClassifierRequest", "wireToolInputs", "wireIngestContext", "requestRef",
        "thinkingDisplay", "error", "apiErrorStatus", "apiError", "apiErrorParams",
        "quotaLimits", "isAbortedMidStream", "truncatedAfterOutput",
        "promptCacheRequested", "madeBy", "toolInputStreamMs", "dataFlowOn", "toolLimits",
        "sessionKind", "requestSessionId", "staysIfReplyIsCut",
        "failedResponseHadNoToolCall", "apiErrorType", "streamCutCause", "apiErrorCode",
        "refusedMessageId", "refusingModel",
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
    /// The iteration list of the usage of this line.
    pub(crate) fn iterations(&self) -> Option<&Iterations> {
        self.message.as_ref()?.usage.as_ref()?.iterations.as_ref()
    }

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
        "type", "role", "stop_sequence", "container", "context_management",
        "diagnostics", "input_transformations", "safeguard_results",
    ] {
        /// Id of the model response, shared by all its lines.
        id: String = "id",
        /// Model that answered; `<synthetic>` on error lines.
        model: String = "model",
        /// Why the response stopped; set on final lines only.
        stop_reason: String = "stop_reason",
        /// Why the model refused, when it did.
        stop_details: StopDetails = "stop_details" via object_with_short_keys,
        /// Token usage reported with this line.
        usage: Usage = "usage",
        /// Content blocks, kept as raw JSON.
        content: Sensitive<Box<RawValue>> = "content",
    }
}

lenient_struct! {
    /// The `stop_details` object of a refused response. The fallback credit token in it
    /// can be redeemed for a discount, so it is never read; nor is the explanation.
    pub struct StopDetails ignoring [
        "type", "explanation", "recommended_model", "fallback_credit_token",
        "fallback_has_prefill_claim", "cyber_verification",
    ] {
        /// Policy category of the refusal, such as `cyber` or `bio`; missing when the
        /// refusal has no named one.
        category: String = "category" via short_value,
    }
}

envelope_record! {
    /// A `user` line: a prompt, a tool result or text injected by Claude Code.
    pub struct UserLine ignoring [
        "serverClassifierContext", "permissionDecision", "turnOrigin", "permissionMode",
        "toolDenialKind", "isVisibleInTranscriptOnly", "turnPosition", "sandboxed",
        "toolEndsTurn", "imagePasteIds", "mcpMeta", "interruptedMessageId",
        "scheduledTaskId",
        "dataFlowOn", "toolResultScreened", "toolLimits", "rowSource",
        "queueSkipAttachments", "turnPromptId", "sentAtMs", "queueSkipSlashCommands",
        "sessionKind", "brief", "turnCompanion", "queueTranscriptOnly",
        "toolResultWriteKind", "joinedNoticeLengths", "joinedNoticeOwn",
        "joinedNoticeRunIds", "textAuthors", "toolResultFileRefusal", "mcpCallNotReadOnly",
        "resultEndsInWaitingNote", "sourceToolUseID", "toolResultRemedy",
        "toolResultForClaude", "reportPointer", "queuePriority", "invokedSkill", "hookText",
        "hookTextLead", "usageLimitNote", "toolRefusal", "scheduledFireId", "wakeupSource",
        "acceptedSuggestion", "toolResultParts", "hookKinds", "queueOrigin",
        "interruptedBySendNow", "toolDenialAskedLater", "consent", "hookFeedback",
        "ownNote", "refusalRetry", "refusedMessageId", "summarizedTurnPromptUuids",
        "toolCallEnded",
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
    /// The `origin` object of a user line. What a message of another agent says is in it
    /// too (`body`, `handbackReportText`); like the other details, it is never read.
    pub struct Origin ignoring [
        "producer", "body", "from", "name", "senderTaskId", "handback",
        "handbackReportText", "runId", "handbackToolUseId", "handbackNote", "fromMode",
        "msg_id", "verifiedPeerPid", "verifiedPeerProcStart", "failure", "verifiedLocal",
        "hopChain", "fullHopChain", "asUser",
    ] {
        /// `human`, `task-notification`, `peer`, `coordinator`, `auto-continuation` or
        /// `plugin`.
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
