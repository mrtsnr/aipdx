//! The record types and keys that current transcripts carry are known, those that this
//! version does not read included, and what they hold is not kept.

mod common;

use std::collections::HashSet;

use aipdx_core::transcript::{
    Checked, FIRST_LINE, FieldTally, Origin, ParseCounters, Record, UNREAD_TYPES, parse_line,
};
use serde_json::{Value, json};

use common::parse_buffer;

/// A marker that stands for transcript text.
const CANARY: &str = "secret canary 7c1f";

/// The record types that are known but not read.
const KNOWN_UNREAD: [&str; 24] = [
    "api-request",
    "api-request-blob",
    "api-request-route",
    "api-request-shape",
    "artifact-autoreact-ledger",
    "artifact-comment-monitor",
    "atis-latch",
    "bridge-session",
    "call-started",
    "cost-state",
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

/// Keys of an assistant line that are known but not read.
const ASSISTANT_KEYS: [&str; 14] = [
    "promptCacheRequested",
    "madeBy",
    "toolInputStreamMs",
    "dataFlowOn",
    "toolLimits",
    "sessionKind",
    "requestSessionId",
    "staysIfReplyIsCut",
    "failedResponseHadNoToolCall",
    "apiErrorType",
    "streamCutCause",
    "apiErrorCode",
    "refusedMessageId",
    "refusingModel",
];

/// Keys of a user line that are known but not read.
const USER_KEYS: [&str; 45] = [
    "dataFlowOn",
    "toolResultScreened",
    "toolLimits",
    "rowSource",
    "queueSkipAttachments",
    "turnPromptId",
    "sentAtMs",
    "queueSkipSlashCommands",
    "sessionKind",
    "brief",
    "turnCompanion",
    "queueTranscriptOnly",
    "toolResultWriteKind",
    "joinedNoticeLengths",
    "joinedNoticeOwn",
    "joinedNoticeRunIds",
    "textAuthors",
    "toolResultFileRefusal",
    "mcpCallNotReadOnly",
    "resultEndsInWaitingNote",
    "sourceToolUseID",
    "toolResultRemedy",
    "toolResultForClaude",
    "reportPointer",
    "queuePriority",
    "invokedSkill",
    "hookText",
    "hookTextLead",
    "usageLimitNote",
    "toolRefusal",
    "scheduledFireId",
    "wakeupSource",
    "acceptedSuggestion",
    "toolResultParts",
    "hookKinds",
    "queueOrigin",
    "interruptedBySendNow",
    "toolDenialAskedLater",
    "consent",
    "hookFeedback",
    "ownNote",
    "refusalRetry",
    "refusedMessageId",
    "summarizedTurnPromptUuids",
    "toolCallEnded",
];

/// Keys of the origin of a user line that are known but not read.
const ORIGIN_KEYS: [&str; 19] = [
    "producer",
    "body",
    "from",
    "name",
    "senderTaskId",
    "handback",
    "handbackReportText",
    "runId",
    "handbackToolUseId",
    "handbackNote",
    "fromMode",
    "msg_id",
    "verifiedPeerPid",
    "verifiedPeerProcStart",
    "failure",
    "verifiedLocal",
    "hopChain",
    "fullHopChain",
    "asUser",
];

/// Keys that count as unknown until they are read: each could change what is counted or
/// taken for a prompt.
const LEFT_UNKNOWN: [(&str, &str); 4] = [
    ("assistant", "supersedesLimitRefusals"),
    ("assistant", "isUnmetered"),
    ("user", "textNotTyped"),
    ("user", "isVirtual"),
];

fn parse(line: &Value) -> Record {
    parse_line(line.to_string().as_bytes(), FIRST_LINE)
        .expect("an object")
        .expect("a record")
}

fn unknown(count: u32) -> FieldTally {
    FieldTally {
        unknown: count,
        mismatched: 0,
    }
}

#[test]
fn every_type_that_is_not_read_is_known_by_its_name() {
    assert_eq!(UNREAD_TYPES.as_slice(), KNOWN_UNREAD.as_slice());
    let distinct: HashSet<_> = UNREAD_TYPES.iter().collect();
    assert_eq!(distinct.len(), UNREAD_TYPES.len());
    for name in KNOWN_UNREAD {
        let record = parse(&json!({ "type": name, "sessionId": "s" }));
        assert!(
            matches!(record, Record::Unread(kept) if kept == name),
            "{name}: {record:?}"
        );
    }
    // The types of a workflow journal, which is no transcript.
    for name in ["started", "result", "launched"] {
        assert!(matches!(parse(&json!({ "type": name })), Record::Unknown));
    }
}

#[test]
fn the_keys_that_current_lines_carry_are_not_unknown() {
    let assistant = ASSISTANT_KEYS.map(|key| ("assistant", key));
    let user = USER_KEYS.map(|key| ("user", key));
    for (kind, key) in assistant.into_iter().chain(user) {
        for value in [json!({ "inner": 1 }), json!(["x"]), json!(true), json!("x")] {
            let record = parse(&json!({ "type": kind, key: value }));
            assert_eq!(record.field_tally(), unknown(0), "{kind} {key}");
        }
    }
    for key in ORIGIN_KEYS {
        let record = parse(&json!({ "type": "user", "origin": { "kind": "peer", key: "x" } }));
        assert_eq!(record.field_tally(), unknown(0), "origin {key}");
    }
}

#[test]
fn keys_that_could_change_a_count_stay_unknown_until_they_are_read() {
    for (kind, key) in LEFT_UNKNOWN {
        let record = parse(&json!({ "type": kind, key: true }));
        assert_eq!(record.field_tally(), unknown(1), "{kind} {key}");
    }
    let record = parse(&json!({ "type": "user", "origin": { "keyOfALaterVersion": 1 } }));
    assert_eq!(record.field_tally(), unknown(1));
}

#[test]
fn every_kind_of_origin_is_kept_as_written() {
    for kind in [
        "human",
        "task-notification",
        "peer",
        "coordinator",
        "auto-continuation",
        "plugin",
        "a-later-kind",
    ] {
        let record = parse(&json!({ "type": "user", "origin": { "kind": kind } }));
        let Record::User(line) = &record else {
            panic!("expected a user line, got {record:?}");
        };
        // Every field by its name: no other part of an origin may be kept.
        let Some(Checked::Valid(Origin { kind: kept, tally })) = &line.origin else {
            panic!("expected an origin for {kind}");
        };
        assert_eq!((kept.as_deref(), *tally), (Some(kind), unknown(0)));
        assert_eq!(record.field_tally(), unknown(0), "{kind}");
    }
}

/// Lines with the marker in each value that is known to hold a credential, the id of an
/// account or the text of a message, a tool input or an attachment, none of which is
/// read.
fn unread_values() -> [Value; 12] {
    let origin = json!({
        "kind": "peer", "body": CANARY, "handbackReportText": CANARY, "handbackNote": CANARY,
        "from": CANARY, "name": CANARY, "failure": { CANARY: CANARY },
    });
    [
        json!({ "type": "session-owner", "accountUuid": CANARY, "organizationUuid": CANARY }),
        json!({ "type": "bridge-session", "accountUuid": CANARY }),
        json!({ "type": "api-request", "account": { CANARY: CANARY } }),
        json!({ "type": "api-request-route", "credential": CANARY, "provider": CANARY }),
        json!({ "type": "call-started", "input": { "command": CANARY }, "name": CANARY }),
        json!({ "type": "queue-operation", "content": CANARY }),
        json!({ "type": "derived-from", "sessions": [{ "id": CANARY }] }),
        json!({ "type": "data-flow-records", "records": [CANARY] }),
        json!({ "type": "user", "origin": origin, "hookTextLead": CANARY, "brief": CANARY }),
        json!({ "type": "assistant", "refusingModel": CANARY, "madeBy": CANARY }),
        json!({ "type": "system", "content": CANARY, "prompt": CANARY, "url": CANARY }),
        json!({ "type": "attachment", "attachment": { "text": CANARY }, "rendered": [CANARY] }),
    ]
}

#[test]
fn values_that_are_not_read_reach_no_output() {
    let buffer = unread_values().map(|line| line.to_string()).join("\n") + "\n";
    let pass = parse_buffer(buffer.as_bytes());
    assert_eq!((pass.consumed, pass.unconsumed), (buffer.len(), 0));
    let expected = ParseCounters {
        read: 4,
        unread: 8,
        ..ParseCounters::default()
    };
    assert_eq!(pass.counters, expected);
    let mut outputs = vec![format!("{:?}", pass.counters)];
    for record in pass.records() {
        outputs.push(format!("{record:?}"));
        outputs.push(format!("{record:#?}"));
        if let Record::User(line) = record {
            outputs.push(format!("{:?}", line.origin));
        }
    }
    for output in &outputs {
        assert!(!output.contains(CANARY), "leaked: {output}");
    }
}
