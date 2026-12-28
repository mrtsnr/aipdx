//! Reading whole synthetic transcripts line by line.

mod common;

use aipdx_core::transcript::{AssistantLine, Record, TitleKind, UserLine};

use common::parse_buffer;

const INTERLEAVED: &[u8] = include_bytes!("fixtures/transcript/interleaved-records.jsonl");
const TITLES: &[u8] = include_bytes!("fixtures/transcript/title-records.jsonl");
const OUT_OF_ORDER: &[u8] = include_bytes!("fixtures/transcript/out-of-order-timestamps.jsonl");

fn assistant(record: &Record) -> &AssistantLine {
    match record {
        Record::Assistant(line) => line,
        other => panic!("expected an assistant line, got {other:?}"),
    }
}

fn user(record: &Record) -> &UserLine {
    match record {
        Record::User(line) => line,
        other => panic!("expected a user line, got {other:?}"),
    }
}

fn message_id(line: &AssistantLine) -> Option<&str> {
    line.message.as_ref()?.id.as_deref()
}

#[test]
fn records_between_the_lines_of_a_message_keep_file_order() {
    let pass = parse_buffer(INTERLEAVED);
    let records = pass.records();
    assert_eq!(records.len(), 4);
    let first = assistant(records[0]);
    let result = user(records[1]);
    let Record::Attachment(between) = records[2] else {
        panic!("expected an attachment, got {:?}", records[2]);
    };
    assert_eq!(between.parent_uuid, result.uuid);
    let last = assistant(records[3]);
    assert_eq!(message_id(first), message_id(last));
    assert_eq!(
        (first.api_block_index, last.api_block_index),
        (Some(0), Some(1))
    );
    // The second block hangs off the first, not off the records written between them.
    assert_eq!(last.parent_uuid, first.uuid);
    assert_eq!(result.source_tool_assistant_uuid, first.uuid);
    let tool_result = result.tool_use_result.as_ref().expect("tool result");
    assert!(tool_result.expose().get().starts_with('{'));
    assert_eq!(pass.counters.read, 4);
    assert_eq!(pass.counters.unread, 0);
    assert_eq!(pass.counters.unknown_fields, 0);
    assert_eq!((pass.consumed, pass.unconsumed), (INTERLEAVED.len(), 0));
}

#[test]
fn title_records_keep_their_kind_text_and_leaf() {
    let pass = parse_buffer(TITLES);
    let records = pass.records();
    let first_uuid = user(records[0]).uuid.clone();
    let titles: Vec<_> = records
        .iter()
        .filter_map(|record| match record {
            Record::Title(kind, line) => {
                let text = line.text(*kind).map(|text| text.expose().clone());
                Some((*kind, text, line.session_id.clone()))
            }
            _ => None,
        })
        .collect();
    let session = Some(String::from("10000000-0000-4000-8000-000000000003"));
    let expected = [
        (TitleKind::Ai, "First generated title"),
        (TitleKind::Custom, "Title chosen by the user"),
        (TitleKind::Ai, "Second generated title"),
        (TitleKind::AgentName, "helper-agent"),
    ]
    .map(|(kind, text)| (kind, Some(String::from(text)), session.clone()));
    assert_eq!(titles, expected);

    let leaves: Vec<_> = records
        .iter()
        .filter_map(|record| match record {
            Record::LastPrompt(line) => Some(line.leaf_uuid.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(leaves.len(), 2);
    assert_eq!(leaves[0], first_uuid, "the first leaf is in the file");
    assert!(
        records.iter().all(|record| match record {
            Record::User(line) => line.uuid != leaves[1],
            _ => true,
        }),
        "the second leaf is not in the file"
    );
    assert_eq!(pass.counters.unknown_fields, 0);
}

#[test]
fn records_keep_file_order_when_timestamps_disagree() {
    let pass = parse_buffer(OUT_OF_ORDER);
    let lines: Vec<_> = pass.records().into_iter().map(user).collect();
    let file_order: Vec<_> = lines.iter().map(|line| line.uuid.clone()).collect();
    let mut by_time: Vec<_> = lines
        .iter()
        .map(|line| (line.timestamp.clone(), line.uuid.clone()))
        .collect();
    by_time.sort();
    let time_order: Vec<_> = by_time.into_iter().map(|(_, uuid)| uuid).collect();
    assert_eq!(file_order.len(), 2);
    // The ids sort in file order, so only the timestamps can reverse it.
    assert!(file_order.is_sorted());
    assert_eq!(
        time_order,
        file_order.iter().rev().cloned().collect::<Vec<_>>()
    );
}
