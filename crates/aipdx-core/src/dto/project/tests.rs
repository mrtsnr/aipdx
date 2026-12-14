use serde_json::json;

use super::{ProjectListRequest, ProjectSummary, RootRef};
use crate::dto::tests::{CANARY, assert_debug_hides_canary, numbers_no_row_id_takes};
use crate::dto::text::ShownText;

/// The first whole number that a JavaScript number cannot hold.
const PAST_EXACT_NUMBERS: i64 = (1 << 53) + 1;

fn text(value: &str) -> ShownText {
    ShownText::new(value.to_owned())
}

#[test]
fn project_summary_serializes_exactly_its_snake_case_fields() {
    let project = ProjectSummary {
        id: 7,
        cwd: text("/work/caf\u{e9}"),
        display_name: text("caf\u{e9}"),
        root: Some(RootRef {
            id: 2,
            display_path: text("~/.claude"),
        }),
        session_count: u32::MAX,
        last_ts: Some(PAST_EXACT_NUMBERS),
        source_gone_count: 0,
    };
    assert_eq!(
        serde_json::to_value(&project).expect("serializes"),
        json!({
            "id": 7,
            "cwd": "/work/caf\u{e9}",
            "display_name": "caf\u{e9}",
            "root": {"id": 2, "display_path": "~/.claude"},
            "session_count": u32::MAX,
            "last_ts": PAST_EXACT_NUMBERS,
            "source_gone_count": 0,
        })
    );
}

#[test]
fn unknown_root_and_time_are_null_not_left_out() {
    let project = ProjectSummary {
        id: i64::MAX,
        cwd: text(""),
        display_name: text(""),
        root: None,
        session_count: 0,
        last_ts: None,
        source_gone_count: 1,
    };
    assert_eq!(
        serde_json::to_value(&project).expect("serializes"),
        json!({
            "id": i64::MAX,
            "cwd": "",
            "display_name": "",
            "root": null,
            "session_count": 0,
            "last_ts": null,
            "source_gone_count": 1,
        })
    );
}

#[test]
fn debug_hides_the_text() {
    let project = ProjectSummary {
        id: 1,
        cwd: text(CANARY),
        display_name: text(CANARY),
        root: Some(RootRef {
            id: 1,
            display_path: text(CANARY),
        }),
        session_count: 1,
        last_ts: None,
        source_gone_count: 0,
    };
    assert_debug_hides_canary(&project);
}

#[test]
fn request_reads_a_missing_or_null_root_as_none() {
    for body in [json!({}), json!({"root_id": null})] {
        let request: ProjectListRequest = serde_json::from_value(body).expect("valid request");
        assert_eq!(request.root_id, None);
    }
    let request: ProjectListRequest =
        serde_json::from_value(json!({"root_id": 3})).expect("valid request");
    assert_eq!(request.root_id, Some(3));
}

#[test]
fn request_refuses_a_root_id_that_is_not_a_64_bit_whole_number() {
    for number in numbers_no_row_id_takes() {
        let body = json!({ "root_id": number });
        assert!(serde_json::from_value::<ProjectListRequest>(body).is_err());
    }
}

#[test]
fn request_refuses_unknown_fields() {
    for body in [
        json!({"root_id": 1, "rootId": 1}),
        json!({"root": 1}),
        json!({"day": "2026-01-01"}),
    ] {
        assert!(serde_json::from_value::<ProjectListRequest>(body).is_err());
    }
}
