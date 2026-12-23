//! The record types that hold the conversation tree together besides the user and
//! assistant lines: system lines and attachments. A line names its parent whatever the
//! type of that is, so a branch can only be followed when these lines are read too.
//! [`ForkedFrom`] is the link of a copied line of any of these types to its original.
//!
//! Only links, times and names are read, each up to a fixed length. What such a line
//! says or attaches is under a known key that is skipped, so its length does not matter
//! for the memory that reading the line takes.

use super::envelope::{envelope_record, lenient_struct, short_value};

envelope_record! {
    /// A `system` line: a note of Claude Code itself, such as the result of a hook, the
    /// duration of a turn or the boundary that a compaction leaves.
    pub struct SystemLine ignoring [
        "isMeta", "level", "content", "hookCount", "hookInfos", "hookErrors",
        "hookAdditionalContext", "hasOutput", "preventedContinuation", "stopReason",
        "toolUseID", "durationMs", "messageCount", "dataFlowOn", "failedHookErrorIndexes",
        "pendingBackgroundAgentCount", "pendingWorkflowCount", "sessionKind", "commandRun",
        "cron", "pluginRow", "prompt", "taskId", "url", "compactMetadata", "contextUsage",
        "toolLimits",
    ] via short_value {
        /// What the line is about, such as `compact_boundary`.
        subtype: String = "subtype" via short_value,
        /// The record before a compaction boundary, which is a root of the tree itself.
        logical_parent_uuid: String = "logicalParentUuid" via short_value,
    }
}

envelope_record! {
    /// An `attachment` line: context that Claude Code adds next to a prompt or a tool
    /// result, such as a file or the date. The attachment itself is not read.
    pub struct AttachmentLine ignoring [
        "attachment", "rendered", "renderedRole", "renderedInHumanTurn",
        "renderedBesideToolResult", "dataFlowOn", "toolLimits", "sessionKind",
    ] via short_value {}
}

lenient_struct! {
    /// The `forkedFrom` object of a conversation line that was copied into the
    /// transcript of a new session when its session was forked.
    pub struct ForkedFrom ignoring [] {
        /// Session that the line was copied from.
        session_id: String = "sessionId" via short_value,
        /// Id of the record that it is a copy of.
        message_uuid: String = "messageUuid" via short_value,
    }
}
