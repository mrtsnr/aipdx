use serde_json::{Value, json};

use super::{
    BlockKind, BlockView, MessageView, Role, SessionHeader, SessionListRequest, SessionRequest,
    SessionSummary, SessionView,
};
use crate::dto::page::{Cursor, Page};
use crate::dto::tests::{
    CANARY, assert_debug_hides_canary, numbers_no_limit_takes, numbers_no_row_id_takes,
};
use crate::dto::text::ShownText;

/// The first whole number that a JavaScript number cannot hold.
const PAST_EXACT_NUMBERS: i64 = (1 << 53) + 1;
/// A session id as in the name of a transcript file.
const SESSION_ID: &str = "0b5f3c1e-7d2a-4e8b-9c6f-1a2b3c4d5e6f";

/// Every block kind with its name on the wire.
const BLOCK_KINDS: [(BlockKind, &str); 9] = [
    (BlockKind::Text, "text"),
    (BlockKind::ToolUse, "tool_use"),
    (BlockKind::ToolResult, "tool_result"),
    (BlockKind::Thinking, "thinking"),
    (BlockKind::RedactedThinking, "redacted_thinking"),
    (BlockKind::Image, "image"),
    (BlockKind::Document, "document"),
    (BlockKind::Title, "title"),
    (BlockKind::Other, "other"),
];

fn text(value: &str) -> ShownText {
    ShownText::new(value.to_owned())
}

fn cursor(value: &str) -> Cursor {
    serde_json::from_value(json!(value)).expect("a string is a cursor")
}

fn to_json(value: &impl serde::Serialize) -> Value {
    serde_json::to_value(value).expect("serializes")
}

/// A header with every optional field set, and its JSON.
fn full_header(title: &str, cwd: &str) -> (SessionHeader, Value) {
    let header = SessionHeader {
        id: SESSION_ID.to_owned(),
        project_id: Some(4),
        title: Some(text(title)),
        cwd: Some(text(cwd)),
        first_ts: Some(-1),
        last_ts: Some(PAST_EXACT_NUMBERS),
        source_gone: true,
    };
    let value = json!({
        "id": SESSION_ID,
        "project_id": 4,
        "title": title,
        "cwd": cwd,
        "first_ts": -1,
        "last_ts": PAST_EXACT_NUMBERS,
        "source_gone": true,
    });
    (header, value)
}

/// A message with flags set and two blocks, and its JSON.
fn message(block_text: &str, tool_name: &str) -> (MessageView, Value) {
    let message = MessageView {
        id: i64::MAX,
        role: Role::Assistant,
        ts: None,
        is_sidechain: true,
        is_meta: false,
        is_compact_summary: true,
        blocks: vec![
            BlockView {
                index: 0,
                kind: BlockKind::ToolUse,
                text: Some(text(block_text)),
                truncated: true,
                tool_name: Some(text(tool_name)),
                is_error: None,
            },
            BlockView {
                index: u32::MAX,
                kind: BlockKind::ToolResult,
                text: None,
                truncated: false,
                tool_name: None,
                is_error: Some(false),
            },
        ],
    };
    let value = json!({
        "id": i64::MAX,
        "role": "assistant",
        "ts": null,
        "is_sidechain": true,
        "is_meta": false,
        "is_compact_summary": true,
        "blocks": [
            {
                "index": 0,
                "kind": "tool_use",
                "text": block_text,
                "truncated": true,
                "tool_name": tool_name,
                "is_error": null,
            },
            {
                "index": u32::MAX,
                "kind": "tool_result",
                "text": null,
                "truncated": false,
                "tool_name": null,
                "is_error": false,
            },
        ],
    });
    (message, value)
}

#[test]
fn session_summary_serializes_exactly_its_snake_case_fields() {
    let summary = SessionSummary {
        id: SESSION_ID.to_owned(),
        project_id: Some(PAST_EXACT_NUMBERS),
        title: Some(text("t\u{1f600}")),
        cwd: Some(text("")),
        first_ts: Some(0),
        last_ts: Some(i64::MAX),
        source_gone: false,
    };
    assert_eq!(
        to_json(&summary),
        json!({
            "id": SESSION_ID,
            "project_id": PAST_EXACT_NUMBERS,
            "title": "t\u{1f600}",
            "cwd": "",
            "first_ts": 0,
            "last_ts": i64::MAX,
            "source_gone": false,
        })
    );
}

#[test]
fn a_summary_without_project_title_or_times_has_nulls() {
    let summary = SessionSummary {
        id: SESSION_ID.to_owned(),
        project_id: None,
        title: None,
        cwd: None,
        first_ts: None,
        last_ts: None,
        source_gone: false,
    };
    assert_eq!(
        to_json(&summary),
        json!({
            "id": SESSION_ID,
            "project_id": null,
            "title": null,
            "cwd": null,
            "first_ts": null,
            "last_ts": null,
            "source_gone": false,
        })
    );
}

#[test]
fn session_view_serializes_exactly_its_snake_case_fields() {
    let (header, header_json) = full_header("title \u{e7}", "/work/\u{65e5}");
    let (message, message_json) = message("{\"command\":\"ls\"}", "Bash");
    let view = SessionView {
        header,
        page: Page {
            items: vec![message],
            next_cursor: Some(cursor("M:1:2")),
        },
    };
    assert_eq!(
        to_json(&view),
        json!({
            "header": header_json,
            "page": {"items": [message_json], "next_cursor": "M:1:2"},
        })
    );
}

#[test]
fn a_header_without_title_cwd_or_times_has_nulls() {
    let header = SessionHeader {
        id: SESSION_ID.to_owned(),
        project_id: None,
        title: None,
        cwd: None,
        first_ts: None,
        last_ts: None,
        source_gone: false,
    };
    assert_eq!(
        to_json(&header),
        json!({
            "id": SESSION_ID,
            "project_id": null,
            "title": null,
            "cwd": null,
            "first_ts": null,
            "last_ts": null,
            "source_gone": false,
        })
    );
}

#[test]
fn every_flag_of_a_message_is_sent_on_its_own() {
    let flags = [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ];
    for (is_sidechain, is_meta, is_compact_summary) in flags {
        let message = MessageView {
            id: 1,
            role: Role::User,
            ts: Some(PAST_EXACT_NUMBERS),
            is_sidechain,
            is_meta,
            is_compact_summary,
            blocks: Vec::new(),
        };
        assert_eq!(
            to_json(&message),
            json!({
                "id": 1,
                "role": "user",
                "ts": PAST_EXACT_NUMBERS,
                "is_sidechain": is_sidechain,
                "is_meta": is_meta,
                "is_compact_summary": is_compact_summary,
                "blocks": [],
            })
        );
    }
}

#[test]
fn roles_and_block_kinds_have_snake_case_names() {
    assert_eq!(to_json(&Role::User), json!("user"));
    assert_eq!(to_json(&Role::Assistant), json!("assistant"));
    for (kind, name) in BLOCK_KINDS {
        assert_eq!(to_json(&kind), json!(name));
    }
}

#[test]
fn block_kinds_are_listed_whole() {
    // A new kind fails to compile here until it is added to the list above.
    let position = |kind: BlockKind| match kind {
        BlockKind::Text => 0,
        BlockKind::ToolUse => 1,
        BlockKind::ToolResult => 2,
        BlockKind::Thinking => 3,
        BlockKind::RedactedThinking => 4,
        BlockKind::Image => 5,
        BlockKind::Document => 6,
        BlockKind::Title => 7,
        BlockKind::Other => 8,
    };
    for (listed, (kind, _)) in BLOCK_KINDS.into_iter().enumerate() {
        assert_eq!(position(kind), listed);
    }
}

#[test]
fn debug_of_the_view_hides_the_text() {
    let (header, _) = full_header(CANARY, CANARY);
    let (message, _) = message(CANARY, CANARY);
    let summary = SessionSummary {
        id: SESSION_ID.to_owned(),
        project_id: None,
        title: Some(text(CANARY)),
        cwd: Some(text(CANARY)),
        first_ts: None,
        last_ts: None,
        source_gone: false,
    };
    assert_debug_hides_canary(&summary);
    assert_debug_hides_canary(&SessionView {
        header,
        page: Page {
            items: vec![message],
            next_cursor: None,
        },
    });
}

#[test]
fn list_request_reads_every_field() {
    let request: SessionListRequest = serde_json::from_value(json!({
        "project_id": 1,
        "root_id": 2,
        "cursor": "S:3:4",
        "limit": 200,
    }))
    .expect("valid request");
    assert_eq!(
        request,
        SessionListRequest {
            project_id: Some(1),
            root_id: Some(2),
            cursor: Some(cursor("S:3:4")),
            limit: 200,
        }
    );
    let request: SessionListRequest =
        serde_json::from_value(json!({"limit": 1})).expect("valid request");
    assert_eq!(
        (request.project_id, request.root_id, request.cursor),
        (None, None, None)
    );
}

#[test]
fn session_request_reads_every_field() {
    let request: SessionRequest = serde_json::from_value(json!({
        "id": SESSION_ID,
        "agent_id": "",
        "cursor": null,
        "limit": 50,
    }))
    .expect("valid request");
    assert_eq!(
        request,
        SessionRequest {
            id: SESSION_ID.to_owned(),
            agent_id: Some(String::new()),
            cursor: None,
            limit: 50,
        }
    );
}

#[test]
fn requests_refuse_unknown_fields() {
    for field in ["day", "range", "branch", "anchor_uuid", "projectId"] {
        let mut list = json!({"limit": 1});
        list[field] = json!("x");
        assert!(
            serde_json::from_value::<SessionListRequest>(list).is_err(),
            "the session list took {field}"
        );
        let mut session = json!({"id": SESSION_ID, "limit": 1});
        session[field] = json!("x");
        assert!(
            serde_json::from_value::<SessionRequest>(session).is_err(),
            "the session request took {field}"
        );
    }
}

#[test]
fn requests_refuse_ids_and_limits_out_of_their_range() {
    for number in numbers_no_row_id_takes() {
        for field in ["project_id", "root_id"] {
            let mut list = json!({"limit": 1});
            list[field] = number.clone();
            assert!(
                serde_json::from_value::<SessionListRequest>(list).is_err(),
                "the session list took a number out of range as {field}"
            );
        }
    }
    for number in numbers_no_limit_takes() {
        let list = json!({ "limit": number });
        assert!(serde_json::from_value::<SessionListRequest>(list).is_err());
        let session = json!({"id": SESSION_ID, "limit": number});
        assert!(serde_json::from_value::<SessionRequest>(session).is_err());
    }
}

/// JavaScript writes `NaN` and the infinities as `null`, so a filter computed as one
/// of them reads as no filter: the list holds the sessions of every project and root.
#[test]
fn a_null_filter_reads_as_no_filter() {
    let request: SessionListRequest = serde_json::from_value(json!({
        "project_id": null,
        "root_id": null,
        "cursor": null,
        "limit": 1,
    }))
    .expect("valid request");
    assert_eq!(
        (request.project_id, request.root_id, request.cursor),
        (None, None, None)
    );
}

#[test]
fn limit_is_required() {
    assert!(serde_json::from_value::<SessionListRequest>(json!({})).is_err());
    assert!(serde_json::from_value::<SessionListRequest>(json!({"limit": null})).is_err());
    assert!(serde_json::from_value::<SessionRequest>(json!({"id": SESSION_ID})).is_err());
}
