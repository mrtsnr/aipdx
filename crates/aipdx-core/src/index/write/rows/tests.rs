//! Tests of the rows that transcript lines become. The fixtures are synthetic; byte
//! offsets and times were computed by hand or with other tools, not with the code
//! under test.

use std::convert::Infallible;

use rusqlite::{Connection, params};

use super::{
    AssistantFields, IssueRow, LinePosition, LineRow, MessageRow, RecordFields, RowMapper,
    UserFields,
};
use crate::index::hash::xxh3;
use crate::index::migrate::migrate;
use crate::index::scan::{Chunk, Piece};
use crate::index::write::blocks::{BlockKind, BlockRow};
use crate::issue::{IssueCategory, IssueCode, ParseIssue};
use crate::transcript::{FIRST_LINE, ParseCounters, RecordKind, TitleKind};

/// Lines 1 to 5: a user line with a byte order mark and a carriage return, an empty
/// line, an assistant line, a line of a carriage return only, a user line with a
/// carriage return.
const POSITIONS: &[u8] = b"\xEF\xBB\xBF{\"type\":\"user\",\"uuid\":\"u-1\"}\r\n\n{\"type\":\"assistant\",\"uuid\":\"a-1\"}\n\r\n{\"type\":\"user\",\"uuid\":\"u-2\"}\r\n";
/// Line number, offset and length of the three records of [`POSITIONS`].
const POSITIONS_RECORDS: [(u64, u64, u64); 3] = [(1, 0, 32), (3, 34, 33), (5, 70, 29)];
/// Two records: 28 and 33 bytes long, each with its line feed after it.
const NEXT: &[u8] =
    b"{\"type\":\"user\",\"uuid\":\"u-7\"}\n{\"type\":\"assistant\",\"uuid\":\"a-8\"}\n";
const NEXT_LENGTHS: [u64; 2] = [28, 33];

/// 2026-01-02T16:00:01.250Z and 2025-06-30T23:59:59.999Z in Unix milliseconds.
const TIME_A: i64 = 1_767_369_601_250;
const TIME_B: i64 = 1_751_327_999_999;

fn chunk(bytes: &[u8], offset: u64, first_line: u64) -> Piece<'_> {
    Piece::Lines(Chunk {
        bytes,
        offset,
        first_line,
    })
}

fn map(mapper: &mut RowMapper, pieces: &[Piece<'_>]) -> Vec<LineRow> {
    let mut out = Vec::new();
    for piece in pieces {
        let Ok(()) = mapper.map_piece(piece, |row| {
            out.push(row);
            Ok::<_, Infallible>(())
        });
    }
    out
}

/// The rows of `text`, a whole file.
fn map_text(text: &str) -> (RowMapper, Vec<LineRow>) {
    let mut mapper = RowMapper::default();
    let rows = map(&mut mapper, &[chunk(text.as_bytes(), 0, FIRST_LINE)]);
    (mapper, rows)
}

fn message(row: &LineRow) -> &MessageRow {
    match row {
        LineRow::Message(message) => message,
        LineRow::Issue(_) => panic!("an issue row"),
    }
}

fn issue(row: &LineRow) -> &IssueRow {
    match row {
        LineRow::Issue(issue) => issue,
        LineRow::Message(_) => panic!("a message row"),
    }
}

/// The message row of the one line `line`.
fn one_message(line: &str) -> MessageRow {
    let (_, mut rows) = map_text(&format!("{line}\n"));
    assert_eq!(rows.len(), 1, "{line}");
    match rows.pop() {
        Some(LineRow::Message(message)) => *message,
        _ => panic!("not a message row: {line}"),
    }
}

fn user(row: &MessageRow) -> &UserFields {
    match &row.record {
        RecordFields::User(fields) => fields,
        _ => panic!("not a user row"),
    }
}

fn assistant(row: &MessageRow) -> &AssistantFields {
    match &row.record {
        RecordFields::Assistant(fields) => fields,
        _ => panic!("not an assistant row"),
    }
}

fn positions(rows: &[LineRow]) -> Vec<LinePosition> {
    rows.iter().map(|row| message(row).position).collect()
}

/// The position of the bytes `offset..offset + len` of `file`.
fn position_in(file: &[u8], line_no: u64, offset: u64, len: u64) -> LinePosition {
    let start = usize::try_from(offset).expect("small offset");
    let end = start + usize::try_from(len).expect("small length");
    LinePosition {
        line_no,
        byte_offset: offset,
        byte_len: len,
        line_hash: xxh3(&file[start..end]),
    }
}

#[test]
fn positions_cover_the_bytes_of_each_line() {
    let mut mapper = RowMapper::default();
    let rows = map(&mut mapper, &[chunk(POSITIONS, 0, FIRST_LINE)]);
    let expected: Vec<_> = POSITIONS_RECORDS
        .iter()
        .map(|&(line, offset, len)| position_in(POSITIONS, line, offset, len))
        .collect();
    assert_eq!(positions(&rows), expected);
    // The first line's bytes start with the byte order mark; the carriage returns
    // stay, the line feeds do not.
    assert!(POSITIONS[..32].starts_with(b"\xEF\xBB\xBF{"));
    assert_eq!(POSITIONS[31], b'\r');
    assert_eq!(POSITIONS[34 + 33], b'\n');
    assert_eq!(POSITIONS[70 + 28], b'\r');
    assert_eq!(mapper.parsed.blank, 2);
}

#[test]
fn positions_start_at_the_offset_and_line_of_the_piece() {
    const OFFSET: u64 = 1000;
    const FIRST: u64 = 7;
    let mut mapper = RowMapper::default();
    let rows = map(&mut mapper, &[chunk(NEXT, OFFSET, FIRST)]);
    let [first, second] = NEXT_LENGTHS;
    let at = |line, offset, len| LinePosition {
        line_no: line,
        byte_offset: offset,
        byte_len: len,
        line_hash: position_in(NEXT, line, offset - OFFSET, len).line_hash,
    };
    assert_eq!(positions(&rows), [at(7, 1000, first), at(8, 1029, second)]);
}

#[test]
fn positions_go_on_over_pieces_in_a_row() {
    let mut mapper = RowMapper::default();
    let rows = map(
        &mut mapper,
        &[chunk(POSITIONS, 0, FIRST_LINE), chunk(NEXT, 100, 6)],
    );
    let found = positions(&rows);
    assert_eq!(found.len(), 5);
    assert_eq!((found[3].line_no, found[3].byte_offset), (6, 100));
    assert_eq!((found[4].line_no, found[4].byte_offset), (7, 129));
    assert_eq!(found[4].line_hash, xxh3(&NEXT[29..62]));
}

#[test]
fn user_line_fills_its_columns() {
    let row = one_message(
        r#"{"type":"user","uuid":"uuid-a","parentUuid":"parent-b","isSidechain":true,"timestamp":"2026-01-02T16:00:01.250Z","isMeta":false,"isCompactSummary":true,"origin":{"kind":"peer"}}"#,
    );
    assert_eq!(row.record.type_name(), "user");
    assert_eq!(row.record.role(), Some("user"));
    assert_eq!(row.uuid.as_deref(), Some("uuid-a"));
    assert_eq!(row.parent_uuid.as_deref(), Some("parent-b"));
    assert!(row.is_sidechain);
    assert_eq!(row.ts, Some(TIME_A));
    let fields = user(&row);
    assert!(!fields.is_meta);
    assert!(fields.is_compact_summary);
    assert_eq!(fields.origin_kind.as_deref(), Some("peer"));

    let row = one_message(
        r#"{"type":"user","uuid":"uuid-c","parentUuid":null,"isSidechain":false,"isMeta":true,"isCompactSummary":false}"#,
    );
    assert_eq!(row.uuid.as_deref(), Some("uuid-c"));
    assert_eq!(row.parent_uuid, None);
    assert!(!row.is_sidechain);
    assert_eq!(row.ts, None);
    let fields = user(&row);
    assert!(fields.is_meta);
    assert!(!fields.is_compact_summary);
    assert_eq!(fields.origin_kind, None);
}

#[test]
fn assistant_line_fills_its_columns() {
    let row = one_message(
        r#"{"type":"assistant","uuid":"uuid-d","parentUuid":"parent-e","isSidechain":true,"timestamp":"2025-06-30T23:59:59.999Z","requestId":"req-f","effort":"high","perTurnEffort":"low","requestedModel":"requested-z","message":{"id":"msg-g","model":"model-h","stop_reason":"end_turn","usage":{"input_tokens":11,"output_tokens":22,"cache_creation_input_tokens":33,"cache_read_input_tokens":44}}}"#,
    );
    assert_eq!(row.record.type_name(), "assistant");
    assert_eq!(row.record.role(), Some("assistant"));
    assert_eq!(row.uuid.as_deref(), Some("uuid-d"));
    assert_eq!(row.parent_uuid.as_deref(), Some("parent-e"));
    assert!(row.is_sidechain);
    assert_eq!(row.ts, Some(TIME_B));
    let fields = assistant(&row);
    assert_eq!(fields.model.as_deref(), Some("model-h"));
    assert_eq!(fields.effort.as_deref(), Some("low"));
    assert_eq!(fields.api_message_id.as_deref(), Some("msg-g"));
    assert_eq!(fields.request_id.as_deref(), Some("req-f"));
    assert_eq!(fields.stop_reason.as_deref(), Some("end_turn"));
    let tokens = (fields.in_tok, fields.out_tok, fields.cw_tok, fields.cr_tok);
    assert_eq!(tokens, (Some(11), Some(22), Some(33), Some(44)));
    assert!(fields.is_final);

    let row = one_message(
        r#"{"type":"assistant","uuid":"uuid-i","message":{"id":"msg-j","model":"model-k"}}"#,
    );
    assert_eq!(row.uuid.as_deref(), Some("uuid-i"));
    assert_eq!(row.parent_uuid, None);
    assert!(!row.is_sidechain);
    assert_eq!(row.ts, None);
    let fields = assistant(&row);
    assert_eq!(fields.model.as_deref(), Some("model-k"));
    assert_eq!(fields.api_message_id.as_deref(), Some("msg-j"));
    assert_eq!((&fields.effort, &fields.request_id), (&None, &None));
    assert_eq!(fields.stop_reason, None);
    assert!(!fields.is_final);

    // The requested model is not the model that answered, and does not stand in for it.
    let row = one_message(
        r#"{"type":"assistant","requestedModel":"requested-x","message":{"id":"msg-l"}}"#,
    );
    assert_eq!(assistant(&row).model, None);
}

#[test]
fn empty_ids_and_model_names_are_none() {
    let row = one_message(r#"{"type":"user","uuid":"","parentUuid":""}"#);
    assert_eq!((&row.uuid, &row.parent_uuid), (&None, &None));
    let row = one_message(
        r#"{"type":"assistant","uuid":"","parentUuid":"p","requestId":"","message":{"id":"","model":""}}"#,
    );
    assert_eq!(
        (row.uuid.as_deref(), row.parent_uuid.as_deref()),
        (None, Some("p"))
    );
    let fields = assistant(&row);
    assert_eq!((&fields.api_message_id, &fields.request_id), (&None, &None));
    assert_eq!(fields.model, None);
    // Only the empty text is none.
    let row = one_message(
        r#"{"type":"assistant","uuid":" ","parentUuid":" ","requestId":" ","message":{"id":" ","model":" "}}"#,
    );
    let fields = assistant(&row);
    let texts = [
        &row.uuid,
        &row.parent_uuid,
        &fields.api_message_id,
        &fields.request_id,
        &fields.model,
    ];
    assert_eq!(texts.map(Option::as_deref), [Some(" "); 5]);
}

#[test]
fn flags_are_set_by_true_only() {
    let cases = [
        ("true", true),
        ("false", false),
        ("null", false),
        ("\"true\"", false),
        ("1", false),
        ("{}", false),
        ("[true]", false),
    ];
    for (value, expected) in cases {
        let line = format!(r#"{{"type":"user","isSidechain":{value}}}"#);
        let row = one_message(&line);
        assert_eq!(row.is_sidechain, expected, "{line}");
        assert!(!user(&row).is_meta, "{line}");
        let line = format!(r#"{{"type":"assistant","isSidechain":{value}}}"#);
        assert_eq!(one_message(&line).is_sidechain, expected, "{line}");
        let line = format!(r#"{{"type":"user","isMeta":{value}}}"#);
        let row = one_message(&line);
        assert_eq!(user(&row).is_meta, expected, "{line}");
        assert!(!row.is_sidechain, "{line}");
        let line = format!(r#"{{"type":"user","isCompactSummary":{value}}}"#);
        assert_eq!(
            user(&one_message(&line)).is_compact_summary,
            expected,
            "{line}"
        );
    }
    let row = one_message(r#"{"type":"user"}"#);
    assert!(!row.is_sidechain);
    assert!(!user(&row).is_meta);
    assert!(!user(&row).is_compact_summary);
}

#[test]
fn origin_kind_comes_from_an_origin_object_only() {
    let cases = [
        (r#","origin":{"kind":"human"}"#, Some("human")),
        (
            r#","origin":{"kind":"task-notification","x":1}"#,
            Some("task-notification"),
        ),
        (r#","origin":"human""#, None),
        (r#","origin":{}"#, None),
        (r#","origin":{"kind":7}"#, None),
        (r#","origin":null"#, None),
        ("", None),
    ];
    for (origin, expected) in cases {
        let line = format!(r#"{{"type":"user"{origin}}}"#);
        let row = one_message(&line);
        assert_eq!(user(&row).origin_kind.as_deref(), expected, "{line}");
    }
}

#[test]
fn effort_of_the_turn_comes_before_that_of_the_session() {
    let cases = [
        ("", None),
        (r#","effort":"high""#, Some("high")),
        (r#","perTurnEffort":"low""#, Some("low")),
        (r#","effort":"high","perTurnEffort":"low""#, Some("low")),
        (r#","perTurnEffort":"max","effort":"medium""#, Some("max")),
        (r#","effort":"xhigh","perTurnEffort":null"#, Some("xhigh")),
        (r#","effort":"xhigh","perTurnEffort":3"#, Some("xhigh")),
        (r#","effort":"ultra""#, Some("ultra")),
    ];
    for (efforts, expected) in cases {
        let line = format!(r#"{{"type":"assistant"{efforts}}}"#);
        let row = one_message(&line);
        assert_eq!(assistant(&row).effort.as_deref(), expected, "{line}");
    }
}

#[test]
fn token_counts_are_kept_when_they_fit_the_column() {
    type Tokens = (Option<i64>, Option<i64>, Option<i64>, Option<i64>);
    const NONE: Tokens = (None, None, None, None);
    const MAX: Option<i64> = Some(i64::MAX);
    let cases: [(&str, Tokens); 12] = [
        ("", NONE),
        (r#","message":{}"#, NONE),
        (r#","message":{"usage":{}}"#, NONE),
        (
            r#","message":{"usage":{"input_tokens":0,"output_tokens":0,"cache_creation_input_tokens":0,"cache_read_input_tokens":0}}"#,
            (Some(0), Some(0), Some(0), Some(0)),
        ),
        (
            r#","message":{"usage":{"input_tokens":18446744073709551615,"output_tokens":9223372036854775808,"cache_creation_input_tokens":4294967296,"cache_read_input_tokens":9223372036854775807}}"#,
            (None, None, Some(1 << 32), MAX),
        ),
        (
            r#","message":{"usage":{"input_tokens":4294967296,"output_tokens":9223372036854775807,"cache_creation_input_tokens":18446744073709551615,"cache_read_input_tokens":9223372036854775808}}"#,
            (Some(1 << 32), MAX, None, None),
        ),
        (
            r#","message":{"usage":{"input_tokens":9223372036854775807,"output_tokens":9223372036854775807,"cache_creation_input_tokens":9223372036854775807,"cache_read_input_tokens":9223372036854775807}}"#,
            (MAX, MAX, MAX, MAX),
        ),
        (
            r#","message":{"usage":{"input_tokens":9223372036854775808,"output_tokens":9223372036854775808,"cache_creation_input_tokens":9223372036854775808,"cache_read_input_tokens":9223372036854775808}}"#,
            NONE,
        ),
        (
            r#","message":{"usage":{"input_tokens":18446744073709551615,"output_tokens":18446744073709551615,"cache_creation_input_tokens":18446744073709551615,"cache_read_input_tokens":18446744073709551615}}"#,
            NONE,
        ),
        (
            r#","message":{"usage":{"cache_read_input_tokens":7}}"#,
            (None, None, None, Some(7)),
        ),
        (
            r#","message":{"usage":{"cache_creation_input_tokens":8,"output_tokens":9}}"#,
            (None, Some(9), Some(8), None),
        ),
        (
            r#","message":{"usage":{"input_tokens":-1,"output_tokens":1.5,"cache_read_input_tokens":"3"}}"#,
            NONE,
        ),
    ];
    for (message, expected) in cases {
        let line = format!(r#"{{"type":"assistant"{message}}}"#);
        let row = one_message(&line);
        let fields = assistant(&row);
        let tokens = (fields.in_tok, fields.out_tok, fields.cw_tok, fields.cr_tok);
        assert_eq!(tokens, expected, "{line}");
    }
}

#[test]
fn final_lines_are_marked() {
    let cases = [
        (r#","message":{"stop_reason":"tool_use"}"#, true),
        (r#","message":{"usage":{"iterations":[{}]}}"#, true),
        (r#","message":{"usage":{"output_tokens_details":{}}}"#, true),
        (r#","message":{"usage":{"iterations":[]}}"#, false),
        (r#","message":{"usage":{"output_tokens":3}}"#, false),
        ("", false),
    ];
    for (message, expected) in cases {
        let line = format!(r#"{{"type":"assistant"{message}}}"#);
        assert_eq!(assistant(&one_message(&line)).is_final, expected, "{line}");
    }
}

#[test]
fn record_times_become_unix_milliseconds() {
    let text = [
        r#"{"type":"user","timestamp":"2026-01-02T16:00:01.250Z"}"#,
        r#"{"type":"assistant","timestamp":"2026-01-02T19:00:01.250+03:00"}"#,
        r#"{"type":"user","timestamp":"2026-13-01T00:00:00Z"}"#,
        r#"{"type":"assistant","timestamp":""}"#,
        r#"{"type":"user"}"#,
        r#"{"type":"assistant","timestamp":1767369601250}"#,
        r#"{"type":"user","timestamp":"2025-06-30T23:59:59.999Z"}"#,
    ]
    .join("\n");
    let (mapper, rows) = map_text(&format!("{text}\n"));
    let times: Vec<_> = rows.iter().map(|row| message(row).ts).collect();
    let expected = [
        Some(TIME_A),
        Some(TIME_A),
        None,
        None,
        None,
        None,
        Some(TIME_B),
    ];
    assert_eq!(times, expected);
    assert_eq!(mapper.unparsed_times, 2);
    assert_eq!(mapper.parsed.mismatched_fields, 1);
}

#[test]
fn title_records_become_message_rows_without_time() {
    let text = [
        r#"{"type":"ai-title","sessionId":"s-1","aiTitle":"First title","uuid":"u","isSidechain":true,"timestamp":"2026-01-02T16:00:01.250Z"}"#,
        r#"{"type":"custom-title","customTitle":"Chosen title"}"#,
        r#"{"type":"agent-name","agentName":"helper"}"#,
        r#"{"type":"ai-title","customTitle":"under another key"}"#,
    ]
    .join("\n");
    let (mapper, rows) = map_text(&format!("{text}\n"));
    let expected = [
        ("ai-title", TitleKind::Ai, Some("First title")),
        ("custom-title", TitleKind::Custom, Some("Chosen title")),
        ("agent-name", TitleKind::AgentName, Some("helper")),
        ("ai-title", TitleKind::Ai, None),
    ];
    assert_eq!(rows.len(), expected.len());
    for (row, (type_name, kind, text)) in rows.iter().zip(expected) {
        let row = message(row);
        assert_eq!(row.record.type_name(), type_name);
        assert_eq!(RecordKind::from_name(type_name), RecordKind::Title(kind));
        assert_eq!(row.record.role(), None);
        assert_eq!((&row.uuid, &row.parent_uuid), (&None, &None));
        assert!(!row.is_sidechain);
        assert_eq!(row.ts, None);
        let RecordFields::Title(found, title) = &row.record else {
            panic!("not a title row");
        };
        assert_eq!(*found, kind);
        assert_eq!(title.as_ref().map(|title| title.expose().as_str()), text);
        assert_eq!(block_kinds(row), [BlockKind::Title]);
        assert_eq!(block_text(&row.blocks[0]), text);
    }
    assert_eq!(mapper.parsed.read, 4);
    assert_eq!(mapper.unparsed_times, 0);
    let lines: Vec<_> = positions(&rows).iter().map(|at| at.line_no).collect();
    assert_eq!(lines, [1, 2, 3, 4]);
}

#[test]
fn user_and_assistant_lines_carry_their_working_directory() {
    let text = [
        r#"{"type":"user","cwd":"/work/first"}"#,
        r#"{"type":"assistant","cwd":"/work/second"}"#,
        r#"{"type":"user"}"#,
        r#"{"type":"assistant","cwd":""}"#,
        r#"{"type":"user","cwd":" "}"#,
        r#"{"type":"assistant","cwd":5}"#,
        r#"{"type":"user","cwd":null}"#,
        r#"{"type":"custom-title","customTitle":"t","cwd":"/work/title"}"#,
    ]
    .join("\n");
    let (_, rows) = map_text(&format!("{text}\n"));
    let found: Vec<_> = rows
        .iter()
        .map(|row| message(row).cwd.as_ref().map(|cwd| cwd.expose().as_str()))
        .collect();
    let expected = [
        Some("/work/first"),
        Some("/work/second"),
        None,
        None,
        Some(" "),
        None,
        None,
        None,
    ];
    assert_eq!(found, expected);
}

fn block_kinds(row: &MessageRow) -> Vec<BlockKind> {
    row.blocks.iter().map(|block| block.kind).collect()
}

fn block_text(block: &BlockRow) -> Option<&str> {
    block.text.as_ref().map(|text| text.expose().as_str())
}

#[test]
fn message_lines_carry_their_content_blocks() {
    let row = one_message(r#"{"type":"user","message":{"content":"a prompt"}}"#);
    assert_eq!(block_kinds(&row), [BlockKind::Text]);
    assert_eq!(block_text(&row.blocks[0]), Some("a prompt"));

    // An unpaired surrogate escape becomes U+FFFD; the rest of the text is kept.
    let row = one_message(r#"{"type":"user","message":{"content":"a\ud800b"}}"#);
    assert_eq!(block_kinds(&row), [BlockKind::Text]);
    assert_eq!(block_text(&row.blocks[0]), Some("a\u{FFFD}b"));

    let row = one_message(
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"toolu-u"},{"type":"text","text":"user text"}]}}"#,
    );
    assert_eq!(block_kinds(&row), [BlockKind::ToolResult, BlockKind::Text]);
    assert_eq!(row.blocks[0].tool_use_id.as_deref(), Some("toolu-u"));
    assert_eq!(block_text(&row.blocks[1]), Some("user text"));

    let row = one_message(
        r#"{"type":"assistant","message":{"id":"m","content":[{"type":"thinking","thinking":""},{"type":"text","text":"answer"},{"type":"tool_use","id":"toolu-a","name":"Read","input":{"file_path":"/x"}}]}}"#,
    );
    let expected = [BlockKind::Thinking, BlockKind::Text, BlockKind::ToolUse];
    assert_eq!(block_kinds(&row), expected);
    assert_eq!(block_text(&row.blocks[1]), Some("answer"));
    assert_eq!(block_text(&row.blocks[2]), Some("file_path: /x"));

    for line in [
        r#"{"type":"user"}"#,
        r#"{"type":"user","message":{}}"#,
        r#"{"type":"user","message":{"content":null}}"#,
        r#"{"type":"assistant","message":{"id":"m"}}"#,
        r#"{"type":"assistant"}"#,
    ] {
        assert!(one_message(line).blocks.is_empty(), "{line}");
    }
}

#[test]
fn unpaired_surrogate_escapes_in_text_become_replacement_characters() {
    let text = [
        r#"{"type":"user","uuid":"u\ud800","message":{"content":"say \ud83d"}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"\ud800"},{"type":"text","text":"\udc00ok"}]}}"#,
        r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t-1","content":"out\ud83d"},{"type":"tool_result","tool_use_id":"t-2","content":[{"type":"text","text":"x"},{"type":"text","text":"y\ud83d"},{"type":"text","text":"z"}]}]}}"#,
        r#"{"type":"ai-title","aiTitle":"T\udc00"}"#,
    ]
    .join("\n");
    let (mapper, rows) = map_text(&format!("{text}\n"));
    let rows: Vec<&MessageRow> = rows.iter().map(message).collect();
    let found: Vec<Vec<(BlockKind, Option<&str>, i64)>> = rows
        .iter()
        .map(|row| {
            row.blocks
                .iter()
                .map(|block| (block.kind, block_text(block), block.text_len))
                .collect()
        })
        .collect();
    let expected = [
        vec![(BlockKind::Text, Some("say \u{FFFD}"), 7)],
        vec![
            (BlockKind::Thinking, None, 0),
            (BlockKind::Text, Some("\u{FFFD}ok"), 5),
        ],
        vec![
            (BlockKind::ToolResult, Some("out\u{FFFD}"), 6),
            (BlockKind::ToolResult, Some("x\ny\u{FFFD}\nz"), 8),
        ],
        vec![(BlockKind::Title, Some("T\u{FFFD}"), 4)],
    ];
    assert_eq!(found, expected);
    // The id is not text: it still turns the escape down.
    assert_eq!(rows[0].uuid, None);
    let counted = ParseCounters {
        read: 4,
        mismatched_fields: 1,
        ..ParseCounters::default()
    };
    assert_eq!(mapper.parsed, counted);
}

#[test]
fn the_blocks_of_user_and_assistant_lines_are_counted() {
    let text = [
        r#"{"type":"user","message":{"content":[{"type":"text","text":"a","u1":1},{"type":"unknown-user-kind"},1]}}"#,
        r#"{"type":"user","message":{"content":"plain text"}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":5,"a1":1,"a2":2},{"type":"unknown-assistant-kind"},{"type":"another"},[],{}]}}"#,
        r#"{"type":"ai-title","aiTitle":"t"}"#,
    ]
    .join("\n");
    let (mapper, rows) = map_text(&format!("{text}\n"));
    assert_eq!(rows.len(), 4);
    let expected = ParseCounters {
        read: 4,
        unknown_fields: 3,
        mismatched_fields: 1,
        unknown_block_types: 3,
        invalid_blocks: 3,
        ..ParseCounters::default()
    };
    assert_eq!(mapper.parsed, expected);
}

#[test]
fn block_indexes_start_at_zero_in_each_message() {
    let text = [
        r#"{"type":"user","message":{"content":[{"type":"text","text":"a"},{"type":"text","text":"b"}]}}"#,
        r#"{"type":"assistant","message":{"content":[{"type":"thinking"},{"type":"text","text":"c"},{"type":"text","text":"d"}]}}"#,
        r#"{"type":"user","message":{"content":"e"}}"#,
        r#"{"type":"user","message":{"content":[{"type":"text","text":"f"}]}}"#,
    ]
    .join("\n");
    let (_, rows) = map_text(&format!("{text}\n"));
    let indexes: Vec<Vec<i64>> = rows
        .iter()
        .map(|row| {
            message(row)
                .blocks
                .iter()
                .map(|block| block.block_index)
                .collect()
        })
        .collect();
    assert_eq!(indexes, [vec![0, 1], vec![0, 1, 2], vec![0], vec![0]]);
}

#[test]
fn list_items_after_the_first_4096_of_a_message_are_counted_not_written() {
    let list = |count: usize| format!("[{}]", vec!["0"; count].join(","));
    let text = [
        format!(
            r#"{{"type":"user","message":{{"content":{}}}}}"#,
            list(4097)
        ),
        format!(
            r#"{{"type":"assistant","message":{{"content":{}}}}}"#,
            list(4100)
        ),
        format!(
            r#"{{"type":"user","message":{{"content":{}}}}}"#,
            list(4096)
        ),
        format!(
            r#"{{"type":"assistant","message":{{"content":{}}}}}"#,
            list(3)
        ),
    ]
    .join("\n");
    let (mapper, rows) = map_text(&format!("{text}\n"));
    let found: Vec<_> = rows
        .iter()
        .map(|row| {
            let blocks = &message(row).blocks;
            (blocks.len(), blocks.last().map(|block| block.block_index))
        })
        .collect();
    let expected = [
        (4096, Some(4095)),
        (4096, Some(4095)),
        (4096, Some(4095)),
        (3, Some(2)),
    ];
    assert_eq!(found, expected);
    let counted = ParseCounters {
        read: 4,
        invalid_blocks: 4096 * 3 + 3,
        dropped_blocks: 1 + 4,
        ..ParseCounters::default()
    };
    assert_eq!(mapper.parsed, counted);
}

#[test]
fn items_skipped_in_messages_and_in_tool_results_are_counted_apart() {
    let zeros = |count: usize| vec!["0"; count].join(",");
    let result = format!(
        r#"{{"type":"tool_result","tool_use_id":"t","content":[{}]}}"#,
        zeros(4098)
    );
    let text = [
        format!(
            r#"{{"type":"user","message":{{"content":[{result},{}]}}}}"#,
            zeros(4096)
        ),
        format!(
            r#"{{"type":"assistant","message":{{"content":[{}]}}}}"#,
            zeros(4100)
        ),
    ]
    .join("\n");
    let (mapper, rows) = map_text(&format!("{text}\n"));
    assert_eq!(rows.len(), 2);
    assert!(message(&rows[0]).blocks[0].truncated);
    let counted = ParseCounters {
        read: 2,
        invalid_blocks: 4095 + 4096,
        dropped_blocks: 1 + 4,
        dropped_result_items: 2,
        ..ParseCounters::default()
    };
    assert_eq!(mapper.parsed, counted);
}

#[test]
fn a_line_with_deeply_nested_tool_input_keeps_its_blocks() {
    let depth = 100_000;
    let input = format!("{}\"x\"{}", "{\"a\":".repeat(depth), "}".repeat(depth));
    let line = format!(
        r#"{{"type":"assistant","message":{{"id":"m","content":[{{"type":"tool_use","id":"toolu-d","name":"mcp__x","input":{input}}},{{"type":"text","text":"after"}}]}}}}"#
    );
    let row = one_message(&line);
    assert_eq!(block_kinds(&row), [BlockKind::ToolUse, BlockKind::Text]);
    assert_eq!(row.blocks[0].tool_use_id.as_deref(), Some("toolu-d"));
    // What lies past the nesting limit is marked, as at any depth past it.
    assert_eq!(block_text(&row.blocks[0]), Some("a: \\\u{2026}"));
    assert!(row.blocks[0].truncated);
    assert_eq!(block_text(&row.blocks[1]), Some("after"));
}

#[test]
fn every_line_outcome_is_counted() {
    let text = [
        r#"{"type":"user","zzz":1}"#,
        r#"{"type":"assistant","requestId":5}"#,
        r#"{"type":"ai-title","aiTitle":"t"}"#,
        r#"{"type":"last-prompt","lastPrompt":"p"}"#,
        r#"{"type":"system","uuid":"x","timestamp":"2026-01-02T16:00:01Z"}"#,
        r#"{"type":"attachment","uuid":"y","timestamp":"not a time"}"#,
        r#"{"type":"continued-in","sessionId":"s","continuedInSessionId":"t"}"#,
        r#"{"type":"fork-context-ref","agentId":"a","parentSessionId":"s"}"#,
        r#"{"type":"cost-state","sessionId":"s","totalCostUSD":1.5,"modelUsage":{"m":{}}}"#,
        r#"{"type":"mode","mode":"normal"}"#,
        r#"{"type":"no-such-type","timestamp":"not a time"}"#,
        "",
        " \t\r",
        "not json",
        "[1]",
    ]
    .join("\n");
    let (mapper, rows) = map_text(&format!("{text}\n"));
    let expected = ParseCounters {
        read: 9,
        unread: 1,
        blank: 2,
        issues: 2,
        unknown_types: 1,
        unknown_fields: 1,
        mismatched_fields: 1,
        unknown_block_types: 0,
        invalid_blocks: 0,
        dropped_blocks: 0,
        dropped_result_items: 0,
        unknown_iteration_types: 0,
        dropped_usage_entries: 0,
    };
    assert_eq!(mapper.parsed, expected);
    assert_eq!((mapper.oversized_lines, mapper.unparsed_times), (0, 0));
    let kinds: Vec<_> = rows
        .iter()
        .map(|row| match row {
            LineRow::Message(message) => message.record.type_name(),
            LineRow::Issue(_) => "issue",
        })
        .collect();
    assert_eq!(kinds, ["user", "assistant", "ai-title", "issue", "issue"]);
}

#[test]
fn bad_lines_become_issue_rows_at_their_offset() {
    // Lines 10 to 12 at offset 500: a record of 15 bytes, text that is not JSON, and
    // a line with an invalid UTF-8 byte after its first five bytes.
    let bytes = b"{\"type\":\"user\"}\noops\n{\"a\":\xFF}\n";
    let mut mapper = RowMapper::default();
    let rows = map(&mut mapper, &[chunk(bytes, 500, 10)]);
    assert_eq!(rows.len(), 3);
    assert_eq!(message(&rows[0]).position.byte_offset, 500);
    let syntax = |line, column| ParseIssue {
        category: IssueCategory::Syntax,
        line,
        column,
        code: IssueCode::InvalidJson,
    };
    let found: Vec<_> = rows[1..]
        .iter()
        .map(|row| (issue(row).byte_offset, issue(row).issue))
        .collect();
    assert_eq!(found, [(516, syntax(11, 1)), (521, syntax(12, 6))]);
    assert_eq!(mapper.parsed.issues, 2);
    assert_eq!(mapper.oversized_lines, 0);
}

#[test]
fn oversized_piece_is_a_read_failure_issue() {
    let mut mapper = RowMapper::default();
    let rows = map(
        &mut mapper,
        &[Piece::Oversized {
            offset: 4096,
            line: 3,
        }],
    );
    assert_eq!(rows.len(), 1);
    let row = issue(&rows[0]);
    assert_eq!(row.byte_offset, 4096);
    let expected = ParseIssue {
        category: IssueCategory::Io,
        line: 3,
        column: 0,
        code: IssueCode::ReadFailed,
    };
    assert_eq!(row.issue, expected);
    assert_eq!(row.version, None);
    assert_eq!(mapper.oversized_lines, 1);
    assert_eq!(mapper.parsed, ParseCounters::default());
}

/// Why a test stops taking rows.
#[derive(Debug, PartialEq, Eq)]
struct Refused;

/// The offset of a row and whether it is a message row.
fn place_of(row: &LineRow) -> (u64, bool) {
    match row {
        LineRow::Message(message) => (message.position.byte_offset, true),
        LineRow::Issue(issue) => (issue.byte_offset, false),
    }
}

#[test]
fn piece_rows_are_handed_out_in_order_and_stop_at_an_error() {
    // Lines 5 to 8 at offset 300: a user line of 15 bytes, text that is not JSON (4),
    // an assistant line (20) and a user line.
    let bytes = b"{\"type\":\"user\"}\noops\n{\"type\":\"assistant\"}\n{\"type\":\"user\"}\n";
    let piece = chunk(bytes, 300, 5);
    let mut all = Vec::new();
    let taken = RowMapper::default().map_piece(&piece, |row| {
        all.push(place_of(&row));
        Ok::<_, Refused>(())
    });
    assert_eq!(taken, Ok(()));
    assert_eq!(all, [(300, true), (316, false), (321, true), (342, true)]);

    let mut mapper = RowMapper::default();
    let mut seen = Vec::new();
    let taken = mapper.map_piece(&piece, |row| {
        seen.push(place_of(&row));
        if seen.len() == 2 {
            Err(Refused)
        } else {
            Ok(())
        }
    });
    assert_eq!(taken, Err(Refused));
    assert_eq!(seen, all[..2]);
    // The lines after the refused row were not parsed.
    assert_eq!((mapper.parsed.read, mapper.parsed.issues), (1, 1));

    let mut mapper = RowMapper::default();
    let oversized = Piece::Oversized {
        offset: 4096,
        line: 3,
    };
    assert_eq!(mapper.map_piece(&oversized, |_| Err(Refused)), Err(Refused));
    assert_eq!(mapper.oversized_lines, 1);
}

#[test]
fn issue_rows_carry_the_last_version_named() {
    let first = [
        "bad",
        r#"{"type":"user","version":"2.1.300"}"#,
        "bad",
        r#"{"type":"assistant"}"#,
        "bad",
        r#"{"type":"ai-title","version":"7.7.7"}"#,
        r#"{"type":"system","version":"7.7.8"}"#,
        r#"{"type":"attachment","version":"7.7.9"}"#,
        "bad",
        r#"{"type":"assistant","version":"2.1.301"}"#,
    ]
    .join("\n");
    let last = [r#"{"type":"user","version":null}"#, "bad"].join("\n");
    let (first, last) = (format!("{first}\n"), format!("{last}\n"));
    let mut mapper = RowMapper::default();
    let rows = map(
        &mut mapper,
        &[
            chunk(first.as_bytes(), 0, FIRST_LINE),
            Piece::Oversized {
                offset: 900,
                line: 11,
            },
            chunk(last.as_bytes(), 2000, 12),
        ],
    );
    let versions: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            LineRow::Issue(issue) => Some(issue.version.as_deref()),
            LineRow::Message(_) => None,
        })
        .collect();
    let new = Some("2.1.301");
    let old = Some("2.1.300");
    assert_eq!(versions, [None, old, old, old, new, new]);

    let mut fresh = RowMapper::default();
    let rows = map(&mut fresh, &[chunk(b"bad\n", 2100, 14)]);
    assert_eq!(issue(&rows[0]).version, None);
}

/// The longest version that `parse_errors.version` takes, written out here.
const VERSION_LIMIT: usize = 64;

/// The version that an issue row gets after a line naming `version`, itself after a
/// line naming a valid one.
fn version_after(version: &str) -> Option<String> {
    let named = serde_json::to_string(version).expect("a JSON string");
    let text = format!(
        "{{\"type\":\"user\",\"version\":\"1.0\"}}\n{{\"type\":\"assistant\",\"version\":{named}}}\nbad\n"
    );
    let (_, rows) = map_text(&text);
    issue(&rows[2]).version.clone()
}

/// A database with the index schema, a source and a file, for its CHECKs.
fn schema() -> Connection {
    let mut conn = Connection::open_in_memory().expect("in-memory database");
    migrate(&mut conn).expect("migration");
    conn.execute(
        "INSERT INTO sources (root_path, origin, added_at) VALUES ('/r', 'default', 0)",
        [],
    )
    .expect("source");
    conn.execute(
        "INSERT INTO files (source_id, rel_path, kind) VALUES (1, 'a.jsonl', 'main')",
        [],
    )
    .expect("file");
    conn
}

/// Whether the schema takes `version` into `parse_errors.version`.
fn schema_takes(conn: &Connection, version: &str) -> bool {
    conn.execute(
        "INSERT INTO parse_errors (file_id, byte_offset, category, line, column, code, version) \
         VALUES (1, (SELECT count(*) FROM parse_errors), 'syntax', 1, 1, 'invalid_json', ?1)",
        params![version],
    )
    .is_ok()
}

#[test]
fn issue_category_names_are_the_ones_the_schema_takes() {
    let categories = [
        (IssueCategory::Io, "io", IssueCode::ReadFailed),
        (IssueCategory::Syntax, "syntax", IssueCode::InvalidJson),
        (IssueCategory::Data, "data", IssueCode::UnexpectedValue),
        (IssueCategory::Eof, "eof", IssueCode::TruncatedLine),
    ];
    let conn = schema();
    let insert = "INSERT INTO parse_errors (file_id, byte_offset, category, line, column, code) \
                  VALUES (1, ?1, ?2, 1, 0, ?3)";
    for (offset, (category, name, code)) in (0_i64..).zip(categories) {
        assert_eq!(category.as_str(), name);
        assert_eq!(serde_json::to_value(category).expect("a name"), name);
        let row = params![offset, category.as_str(), code.as_str()];
        assert_eq!(conn.execute(insert, row).expect("a stored category"), 1);
    }
    let unknown = conn.execute(insert, params![99, "end", IssueCode::ReadFailed.as_str()]);
    assert!(unknown.is_err(), "the CHECK takes the listed names only");
}

#[test]
fn a_version_is_kept_only_as_the_schema_takes_it() {
    let longest = "9".repeat(VERSION_LIMIT);
    let too_long = "9".repeat(VERSION_LIMIT + 1);
    let kept = [
        "2.1.300",
        "0123456789",
        "ABCXYZ",
        "abcxyz",
        ".",
        "+",
        "-",
        "1.0.0-rc.1+build",
    ];
    let dropped = [
        "",
        " ",
        "2.1 beta",
        "2.1\t0",
        "2.1_0",
        "2/1",
        "\0",
        "2.1\0x",
        "\u{e9}",
        "2.\u{ff11}",
    ];
    let conn = schema();
    for version in kept.iter().copied().chain([longest.as_str()]) {
        assert_eq!(
            version_after(version).as_deref(),
            Some(version),
            "{version:?}"
        );
        assert!(schema_takes(&conn, version), "{version:?}");
    }
    for version in dropped.iter().copied().chain([too_long.as_str()]) {
        assert_eq!(version_after(version), None, "{version:?}");
        assert!(!schema_takes(&conn, version), "{version:?}");
    }
    for byte in 0..=0x7f_u8 {
        let version = format!("2{}1", char::from(byte));
        let expected = schema_takes(&conn, &version).then(|| version.clone());
        assert_eq!(version_after(&version), expected, "{byte:#04x}");
    }
}

#[test]
fn a_version_that_cannot_be_kept_leaves_none() {
    let long = "a".repeat(32 * 1024);
    let text = [
        r#"{"type":"user","version":"2.1.300"}"#.to_owned(),
        format!(r#"{{"type":"assistant","version":"{long}"}}"#),
        "bad".to_owned(),
        r#"{"type":"user"}"#.to_owned(),
        "bad".to_owned(),
        r#"{"type":"user","version":"2.1.301"}"#.to_owned(),
        "bad".to_owned(),
        r#"{"type":"user","version":"2.1 beta"}"#.to_owned(),
        "bad".to_owned(),
    ]
    .join("\n");
    let (_, rows) = map_text(&format!("{text}\n"));
    let versions: Vec<_> = rows
        .iter()
        .filter_map(|row| match row {
            LineRow::Issue(issue) => Some(issue.version.as_deref()),
            LineRow::Message(_) => None,
        })
        .collect();
    assert_eq!(versions, [None, None, Some("2.1.301"), None]);
}

#[test]
fn issue_rows_hold_at_most_the_longest_version_each() {
    const BAD_LINES: usize = 1000;
    for version in ["7".repeat(VERSION_LIMIT), "7".repeat(32 * 1024)] {
        let text = format!(
            "{{\"type\":\"user\",\"version\":\"{version}\"}}\n{}",
            "bad\n".repeat(BAD_LINES)
        );
        let (_, rows) = map_text(&text);
        let issues: Vec<_> = rows
            .iter()
            .filter_map(|row| match row {
                LineRow::Issue(issue) => Some(issue),
                LineRow::Message(_) => None,
            })
            .collect();
        assert_eq!(issues.len(), BAD_LINES);
        let held: usize = issues
            .iter()
            .map(|issue| issue.version.as_ref().map_or(0, String::capacity))
            .sum();
        assert!(held <= VERSION_LIMIT * BAD_LINES, "{held}");
    }
}
