//! The records that tie the conversation tree together, system lines and attachments,
//! and the links between sessions: the mark of a line that was copied from another one
//! and the records that name another one.

mod common;

use std::collections::HashMap;

use aipdx_core::transcript::{
    AttachmentLine, Checked, FIRST_LINE, FieldTally, ForkedFrom, ParseCounters, Record, SystemLine,
    parse_line,
};
use serde_json::{Value, json};

use common::parse_buffer;

const TREE_LINKS: &[u8] = include_bytes!("fixtures/transcript/tree-links.jsonl");

/// Bytes of the JSON text of the longest name that is read, its quotes included.
const LONGEST_NAME: usize = 1024;

/// Keys of the envelope of a line that hold a text.
const ENVELOPE_TEXTS: [&str; 8] = [
    "uuid",
    "parentUuid",
    "sessionId",
    "agentId",
    "timestamp",
    "cwd",
    "version",
    "gitBranch",
];

/// The keys that a line of any conversation record can have without a field for them.
const ENVELOPE_IGNORED: [&str; 4] = ["userType", "entrypoint", "session_id", "slug"];

/// The types of the lines that make up the conversation tree.
const CONVERSATION_TYPES: [&str; 4] = ["assistant", "user", "system", "attachment"];

/// Keys of a system line that are known but not read.
const SYSTEM_IGNORED: [&str; 27] = [
    "isMeta",
    "level",
    "hookCount",
    "hookInfos",
    "hookErrors",
    "hookAdditionalContext",
    "hasOutput",
    "preventedContinuation",
    "stopReason",
    "toolUseID",
    "durationMs",
    "messageCount",
    "dataFlowOn",
    "failedHookErrorIndexes",
    "pendingBackgroundAgentCount",
    "content",
    "sessionKind",
    "commandRun",
    "pendingWorkflowCount",
    "cron",
    "pluginRow",
    "prompt",
    "taskId",
    "url",
    "compactMetadata",
    "contextUsage",
    "toolLimits",
];

/// Keys of an attachment line that are known but not read.
const ATTACHMENT_IGNORED: [&str; 8] = [
    "attachment",
    "rendered",
    "renderedRole",
    "renderedInHumanTurn",
    "renderedBesideToolResult",
    "dataFlowOn",
    "toolLimits",
    "sessionKind",
];

/// The record of a line of `kind` with one more key.
fn line_with(kind: &str, key: &str, value: &Value) -> Record {
    let line = json!({ "type": kind, key: value }).to_string();
    parse_line(line.as_bytes(), FIRST_LINE)
        .expect("an object")
        .expect("a record")
}

fn tally(unknown: u32, mismatched: u32) -> FieldTally {
    FieldTally {
        unknown,
        mismatched,
    }
}

fn system(record: &Record) -> &SystemLine {
    match record {
        Record::System(line) => line,
        other => panic!("expected a system line, got {other:?}"),
    }
}

fn attachment(record: &Record) -> &AttachmentLine {
    match record {
        Record::Attachment(line) => line,
        other => panic!("expected an attachment, got {other:?}"),
    }
}

/// The text that a system line or an attachment holds under a key of the envelope.
fn envelope_text(record: &Record, key: &str) -> Option<String> {
    macro_rules! text {
        ($line:expr) => {
            match key {
                "uuid" => $line.uuid.clone(),
                "parentUuid" => $line.parent_uuid.clone(),
                "sessionId" => $line.session_id.clone(),
                "agentId" => $line.agent_id.clone(),
                "timestamp" => $line.timestamp.clone(),
                "cwd" => $line.cwd.as_ref().map(|text| text.expose().clone()),
                "version" => $line.version.clone(),
                "gitBranch" => $line.git_branch.as_ref().map(|text| text.expose().clone()),
                other => panic!("no such key: {other}"),
            }
        };
    }
    match record {
        Record::System(line) => text!(line),
        Record::Attachment(line) => text!(line),
        other => panic!("expected a system line or an attachment, got {other:?}"),
    }
}

/// The id and the parent of a line of the conversation tree.
fn tree_link(record: &Record) -> Option<(String, Option<String>)> {
    let (uuid, parent) = match record {
        Record::Assistant(line) => (&line.uuid, &line.parent_uuid),
        Record::User(line) => (&line.uuid, &line.parent_uuid),
        Record::System(line) => (&line.uuid, &line.parent_uuid),
        Record::Attachment(line) => (&line.uuid, &line.parent_uuid),
        _ => return None,
    };
    Some((uuid.clone()?, parent.clone()))
}

/// The lines from `leaf` up to the root that its parents lead to, by the last two
/// digits of their ids. Fails when a parent is not among the lines read.
fn path_to_root(parents: &HashMap<String, Option<String>>, leaf: &str) -> Vec<String> {
    let mut path = Vec::new();
    let mut next = Some(leaf.to_owned());
    while let Some(uuid) = next {
        assert!(path.len() < parents.len(), "the parents go round in a ring");
        path.push(uuid[uuid.len() - 2..].to_owned());
        next = parents
            .get(&uuid)
            .unwrap_or_else(|| panic!("no line {uuid}"))
            .clone();
    }
    path
}

#[test]
fn a_branch_that_ends_in_an_attachment_leads_to_its_root_without_a_gap() {
    let pass = parse_buffer(TREE_LINKS);
    assert_eq!((pass.consumed, pass.unconsumed), (TREE_LINKS.len(), 0));
    let records = pass.records();
    let parents: HashMap<_, _> = records.iter().copied().filter_map(tree_link).collect();
    assert_eq!(parents.len(), 9, "every line of the tree has its own id");
    let leaves: Vec<_> = records
        .iter()
        .filter_map(|record| match record {
            Record::LastPrompt(line) => line.leaf_uuid.clone(),
            _ => None,
        })
        .collect();
    assert_eq!(leaves.len(), 2);
    assert_eq!(
        path_to_root(&parents, &leaves[0]),
        ["86", "85", "84", "83", "82", "81"]
    );
    // A compaction starts a new tree; its boundary names the leaf of the one before.
    assert_eq!(path_to_root(&parents, &leaves[1]), ["89", "88", "87"]);
    let boundary = system(records[7]);
    assert_eq!(boundary.subtype.as_deref(), Some("compact_boundary"));
    assert_eq!(boundary.parent_uuid, None);
    assert_eq!(boundary.logical_parent_uuid.as_ref(), Some(&leaves[0]));
    assert_eq!((pass.counters.read, pass.counters.unread), (11, 0));
    assert_eq!(
        (
            pass.counters.unknown_fields,
            pass.counters.mismatched_fields
        ),
        (0, 0)
    );
}

#[test]
fn system_lines_and_attachments_have_the_envelope_of_a_conversation_line() {
    for kind in ["system", "attachment"] {
        for key in ENVELOPE_TEXTS {
            let record = line_with(kind, key, &json!("some text"));
            for other in ENVELOPE_TEXTS {
                let expected = (other == key).then(|| "some text".to_owned());
                assert_eq!(envelope_text(&record, other), expected, "{kind} {key}");
            }
            assert_eq!(record.field_tally(), tally(0, 0), "{kind} {key}");
        }
        let side = |value: Value| match line_with(kind, "isSidechain", &value) {
            Record::System(line) => (line.is_sidechain, line.field_tally()),
            Record::Attachment(line) => (line.is_sidechain, line.field_tally()),
            other => panic!("unexpected {other:?}"),
        };
        let valid = |flag| (Some(Checked::Valid(flag)), tally(0, 0));
        assert_eq!(side(json!(true)), valid(true), "{kind}");
        assert_eq!(side(json!(false)), valid(false), "{kind}");
        assert_eq!(side(Value::Null), (None, tally(0, 0)), "{kind}");
        for other in [json!("true"), json!(1), json!([true]), json!({})] {
            let expected = (Some(Checked::Mismatched), tally(0, 1));
            assert_eq!(side(other), expected, "{kind}");
        }
    }
}

#[test]
fn a_system_line_names_its_subject_and_the_record_before_a_boundary() {
    let record = line_with("system", "subtype", &json!("a_new_subtype"));
    let line = system(&record);
    assert_eq!(line.subtype.as_deref(), Some("a_new_subtype"));
    assert_eq!(
        (&line.logical_parent_uuid, &line.parent_uuid),
        (&None, &None)
    );
    let record = line_with("system", "logicalParentUuid", &json!("u-1"));
    let line = system(&record);
    assert_eq!(line.logical_parent_uuid.as_deref(), Some("u-1"));
    assert_eq!((&line.subtype, &line.parent_uuid), (&None, &None));
    // An attachment has neither key.
    for key in ["subtype", "logicalParentUuid"] {
        let record = line_with("attachment", key, &json!("x"));
        assert_eq!(attachment(&record).tally, tally(1, 0), "{key}");
    }
}

#[test]
fn a_text_of_another_type_or_too_long_is_left_out_and_counted() {
    let longest = "x".repeat(LONGEST_NAME - 2);
    let too_long = "x".repeat(LONGEST_NAME - 1);
    let texts = |record: &Record| -> Vec<String> {
        let own = match record {
            Record::System(line) => [line.subtype.clone(), line.logical_parent_uuid.clone()],
            _ => [None, None],
        };
        ENVELOPE_TEXTS
            .into_iter()
            .map(|key| envelope_text(record, key))
            .chain(own)
            .flatten()
            .collect()
    };
    let system_keys = ENVELOPE_TEXTS
        .into_iter()
        .chain(["subtype", "logicalParentUuid"])
        .map(|key| ("system", key));
    let attachment_keys = ENVELOPE_TEXTS.map(|key| ("attachment", key));
    for (kind, key) in system_keys.chain(attachment_keys) {
        let record = line_with(kind, key, &json!(longest));
        assert_eq!(texts(&record), [longest.as_str()], "{kind} {key}");
        assert_eq!(record.field_tally(), tally(0, 0), "{kind} {key}");
        for other in [json!(too_long), json!(5), json!(["x"]), json!({ "x": 1 })] {
            let record = line_with(kind, key, &other);
            assert!(texts(&record).is_empty(), "{kind} {key}");
            assert_eq!(record.field_tally(), tally(0, 1), "{kind} {key}");
        }
        let record = line_with(kind, key, &Value::Null);
        assert!(texts(&record).is_empty(), "{kind} {key}");
        assert_eq!(record.field_tally(), tally(0, 0), "{kind} {key}");
    }
}

#[test]
fn the_known_keys_of_system_lines_and_attachments_are_not_unknown() {
    for (kind, own) in [
        ("system", SYSTEM_IGNORED.as_slice()),
        ("attachment", ATTACHMENT_IGNORED.as_slice()),
    ] {
        for key in own.iter().chain(&ENVELOPE_IGNORED) {
            for value in [json!({ "inner": [1] }), json!("x"), json!(1), Value::Null] {
                let record = line_with(kind, key, &value);
                assert_eq!(record.field_tally(), tally(0, 0), "{kind} {key}");
            }
        }
        let record = line_with(kind, "keyOfALaterVersion", &json!("x"));
        assert_eq!(record.field_tally(), tally(1, 0), "{kind}");
    }
}

/// The mark of a copied line, of any type that can have one.
fn forked_from(record: &Record) -> Option<&ForkedFrom> {
    match record {
        Record::Assistant(line) => line.forked_from.as_ref(),
        Record::User(line) => line.forked_from.as_ref(),
        Record::System(line) => line.forked_from.as_ref(),
        Record::Attachment(line) => line.forked_from.as_ref(),
        other => panic!("expected a conversation line, got {other:?}"),
    }
}

/// The session and the record that the mark of a line names.
fn origin_ids(record: &Record) -> Option<(Option<&str>, Option<&str>)> {
    let mark = forked_from(record)?;
    Some((mark.session_id.as_deref(), mark.message_uuid.as_deref()))
}

#[test]
fn a_copied_line_of_each_type_names_the_record_it_was_copied_from() {
    for kind in CONVERSATION_TYPES {
        let line = format!(
            r#"{{"type":"{kind}","uuid":"u-1","sessionId":"s-new","forkedFrom":{{"sessionId":"s-old","messageUuid":"u-0"}}}}"#
        );
        let record = parse_line(line.as_bytes(), FIRST_LINE)
            .expect("an object")
            .expect("a record");
        let ids = (Some("s-old"), Some("u-0"));
        assert_eq!(origin_ids(&record), Some(ids), "{kind}");
        assert_eq!(record.field_tally(), tally(0, 0), "{kind}");
        // The line keeps its own session and id.
        let own = match &record {
            Record::Assistant(line) => (&line.session_id, &line.uuid),
            Record::User(line) => (&line.session_id, &line.uuid),
            Record::System(line) => (&line.session_id, &line.uuid),
            Record::Attachment(line) => (&line.session_id, &line.uuid),
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(
            (own.0.as_deref(), own.1.as_deref()),
            (Some("s-new"), Some("u-1")),
            "{kind}"
        );
    }
}

#[test]
fn a_mark_that_names_no_session_stays_apart_from_a_missing_one() {
    let longest = "x".repeat(LONGEST_NAME - 2);
    let too_long = "x".repeat(LONGEST_NAME - 1);
    let long_key = "k".repeat(LONGEST_NAME - 1);
    let mark = |session: Value| json!({ "sessionId": session, "messageUuid": "u-0" });
    let named = |session| Some((session, Some("u-0")));
    let cases = [
        (
            mark(json!(longest)),
            named(Some(longest.as_str())),
            tally(0, 0),
        ),
        (mark(json!(too_long)), named(None), tally(0, 1)),
        (mark(json!(5)), named(None), tally(0, 1)),
        (mark(Value::Null), named(None), tally(0, 0)),
        (
            json!({ "messageUuid": too_long }),
            Some((None, None)),
            tally(0, 1),
        ),
        (
            json!({ "messageUuid": ["u-0"] }),
            Some((None, None)),
            tally(0, 1),
        ),
        (json!({}), Some((None, None)), tally(0, 0)),
        (
            json!({ "sessionId": "s-old", "keyOfALaterVersion": 1 }),
            Some((Some("s-old"), None)),
            tally(1, 0),
        ),
        // No mark: `null`, or a value that cannot be read.
        (Value::Null, None, tally(0, 0)),
        (json!("s-old"), None, tally(0, 1)),
        (json!(["s-old", "u-0"]), None, tally(0, 1)),
        (
            json!({ "sessionId": "s-old", long_key: 1 }),
            None,
            tally(0, 1),
        ),
    ];
    for kind in CONVERSATION_TYPES {
        for (value, ids, counts) in &cases {
            let record = line_with(kind, "forkedFrom", value);
            assert_eq!(origin_ids(&record), *ids, "{kind} {value:.80}");
            assert_eq!(record.field_tally(), *counts, "{kind} {value:.80}");
        }
    }
}

/// The value of a field and the counts of a line with that value under a key.
fn field_and_tally(kind: &str, key: &str, value: &Value) -> (Option<String>, FieldTally) {
    let record = line_with(kind, key, value);
    let text = match (&record, key) {
        (Record::ContinuedIn(line), "sessionId") => &line.session_id,
        (Record::ContinuedIn(line), "continuedInSessionId") => &line.continued_in_session_id,
        (Record::ContinuedIn(line), "timestamp") => &line.timestamp,
        (Record::ForkContext(line), "agentId") => &line.agent_id,
        (Record::ForkContext(line), "parentSessionId") => &line.parent_session_id,
        (Record::ForkContext(line), "parentLastUuid") => &line.parent_last_uuid,
        _ => panic!("{key} is not read from {record:?}"),
    };
    (text.clone(), record.field_tally())
}

#[test]
fn the_records_that_link_sessions_are_read() {
    let lines = [
        r#"{"type":"continued-in","sessionId":"s-1","continuedInSessionId":"s-2","timestamp":"2026-01-02T18:00:00.000Z"}"#,
        r#"{"type":"fork-context-ref","agentId":"a-1","parentSessionId":"s-1","parentLastUuid":"u-9","contextLength":12}"#,
    ];
    let pass = parse_buffer(format!("{}\n{}\n", lines[0], lines[1]).as_bytes());
    let expected = ParseCounters {
        read: 2,
        ..ParseCounters::default()
    };
    assert_eq!(pass.counters, expected);
    let [Record::ContinuedIn(next), Record::ForkContext(fork)] = pass.records()[..] else {
        panic!("unexpected records: {:?}", pass.records());
    };
    assert_eq!(next.session_id.as_deref(), Some("s-1"));
    assert_eq!(next.continued_in_session_id.as_deref(), Some("s-2"));
    assert_eq!(next.timestamp.as_deref(), Some("2026-01-02T18:00:00.000Z"));
    assert_eq!(fork.agent_id.as_deref(), Some("a-1"));
    assert_eq!(fork.parent_session_id.as_deref(), Some("s-1"));
    assert_eq!(fork.parent_last_uuid.as_deref(), Some("u-9"));
}

#[test]
fn a_link_between_sessions_is_read_up_to_a_fixed_length() {
    let longest = "x".repeat(LONGEST_NAME - 2);
    let too_long = "x".repeat(LONGEST_NAME - 1);
    let keys = [
        (
            "continued-in",
            ["sessionId", "continuedInSessionId", "timestamp"],
        ),
        (
            "fork-context-ref",
            ["agentId", "parentSessionId", "parentLastUuid"],
        ),
    ];
    for (kind, keys) in keys {
        for key in keys {
            let read = |value: Value| field_and_tally(kind, key, &value);
            let kept = (Some(longest.clone()), tally(0, 0));
            assert_eq!(read(json!(longest)), kept, "{kind} {key}");
            assert_eq!(read(Value::Null), (None, tally(0, 0)), "{kind} {key}");
            for other in [json!(too_long), json!(5), json!(["x"]), json!({ "x": 1 })] {
                assert_eq!(read(other), (None, tally(0, 1)), "{kind} {key}");
            }
        }
        let record = line_with(kind, "keyOfALaterVersion", &json!("x"));
        assert_eq!(record.field_tally(), tally(1, 0), "{kind}");
    }
}

/// Damages of a line: cut after each byte, and each byte after `start` replaced by a
/// byte that means something to a JSON parser.
fn damaged(line: &str, start: usize) -> Vec<Vec<u8>> {
    let bytes = line.as_bytes();
    let cut = (start..bytes.len()).map(|end| bytes[..end].to_vec());
    let replaced = (start..bytes.len()).flat_map(|at| {
        br#""\{}[],:0u"#.iter().map(move |byte| {
            let mut line = bytes.to_vec();
            line[at] = *byte;
            line
        })
    });
    cut.chain(replaced).collect()
}

#[test]
fn a_line_of_a_type_that_is_read_fails_only_where_an_unknown_one_does() {
    let links = r#""uuid":"a","isSidechain":false,"\u0063wd":"\ud800","attachment":{"a":[1e999,"\ud800",{"\ud800":null}]},"agentId":{"\ud800":0},"continuedInSessionId":[],"forkedFrom":{"sessionId":"s"}}"#;
    let costs = r#""sessionId":"s","totalCostUSD":1e999,"startTime":-1,"hasUnknownModelCost":true,"modelUsage":{"\u0063":{"inputTokens":1,"costUSD":0.5},"\ud800":{"\ud800":0},"m":[1e999,"\ud800"],"c":null}}"#;
    for (kind, fields) in [
        ("system", links),
        ("attachment", links),
        ("continued-in", links),
        ("fork-context-ref", links),
        ("cost-state", costs),
    ] {
        let start = format!(r#"{{"type":"{kind}","#);
        let read = damaged(&format!("{start}{fields}"), start.len());
        // A name of the same length, so that the columns are the same.
        let start = format!(r#"{{"type":"{}","#, "x".repeat(kind.len()));
        let unknown = damaged(&format!("{start}{fields}"), start.len());
        assert_eq!(read.len(), unknown.len());
        let mut failed = 0;
        for (read, unknown) in read.iter().zip(&unknown) {
            let expected = parse_line(unknown, FIRST_LINE).err();
            failed += usize::from(expected.is_some());
            let text = String::from_utf8_lossy(read);
            assert_eq!(parse_line(read, FIRST_LINE).err(), expected, "{text}");
        }
        assert!(failed > 0 && failed < read.len(), "both outcomes are tried");
    }
}
