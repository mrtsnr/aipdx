use serde_json::json;

use super::{IndexPhase, IndexProgress, IndexStatus};
use crate::dto::error::ErrorKind;
use crate::dto::project::RootRef;
use crate::dto::tests::{CANARY, assert_debug_hides_canary};
use crate::dto::text::ShownText;
use crate::index::write::PassProgress;

/// The first whole number that a JavaScript number cannot hold.
const PAST_EXACT_NUMBERS: u64 = (1 << 53) + 1;

/// Every phase with its name on the wire.
const PHASES: [(IndexPhase, &str); 5] = [
    (IndexPhase::Starting, "starting"),
    (IndexPhase::Scanning, "scanning"),
    (IndexPhase::Indexing, "indexing"),
    (IndexPhase::Ready, "ready"),
    (IndexPhase::Failed, "failed"),
];

const PROGRESS: PassProgress = PassProgress {
    files_done: 1,
    files_total: 2,
    bytes_done: 3,
    bytes_total: PAST_EXACT_NUMBERS,
    bad_lines: u64::MAX,
};

fn status(display_path: &str) -> IndexStatus {
    IndexStatus {
        phase: IndexPhase::Ready,
        failure: None,
        files_done: 0,
        files_total: 1,
        bytes_done: 2,
        bytes_total: PAST_EXACT_NUMBERS,
        bad_lines: u64::MAX,
        roots: vec![RootRef {
            id: 9,
            display_path: ShownText::new(display_path.to_owned()),
        }],
        watching: false,
        readonly: true,
        retention: None,
        db_bytes: 4096,
    }
}

#[test]
fn phases_have_snake_case_names() {
    for (phase, name) in PHASES {
        assert_eq!(
            serde_json::to_value(phase).expect("serializes"),
            json!(name)
        );
    }
}

#[test]
fn phases_are_listed_whole() {
    // A new phase fails to compile here until it is added to the list above.
    let position = |phase: IndexPhase| match phase {
        IndexPhase::Starting => 0,
        IndexPhase::Scanning => 1,
        IndexPhase::Indexing => 2,
        IndexPhase::Ready => 3,
        IndexPhase::Failed => 4,
    };
    for (listed, (phase, _)) in PHASES.into_iter().enumerate() {
        assert_eq!(position(phase), listed);
    }
}

#[test]
fn progress_takes_the_counts_of_the_pass() {
    let progress = IndexProgress::new(IndexPhase::Indexing, &PROGRESS);
    assert_eq!(
        serde_json::to_value(progress).expect("serializes"),
        json!({
            "phase": "indexing",
            "files_done": 1,
            "files_total": 2,
            "bytes_done": 3,
            "bytes_total": PAST_EXACT_NUMBERS,
            "bad_lines": u64::MAX,
        })
    );
}

#[test]
fn status_serializes_exactly_its_snake_case_fields() {
    assert_eq!(
        serde_json::to_value(status("~/.claude")).expect("serializes"),
        json!({
            "phase": "ready",
            "failure": null,
            "files_done": 0,
            "files_total": 1,
            "bytes_done": 2,
            "bytes_total": PAST_EXACT_NUMBERS,
            "bad_lines": u64::MAX,
            "roots": [{"id": 9, "display_path": "~/.claude"}],
            "watching": false,
            "readonly": true,
            "retention": null,
            "db_bytes": 4096,
        })
    );
}

#[test]
fn a_failed_status_sends_the_kind_of_its_failure() {
    let failed = IndexStatus {
        phase: IndexPhase::Failed,
        failure: Some(ErrorKind::IndexCrashed),
        ..status("~/.claude")
    };
    let sent = serde_json::to_value(failed).expect("serializes");
    assert_eq!(sent["phase"], json!("failed"));
    assert_eq!(sent["failure"], json!("index.crashed"));
}

#[test]
fn debug_of_the_status_hides_the_root_paths() {
    assert_debug_hides_canary(&status(CANARY));
}

#[cfg(feature = "ts")]
#[test]
fn retention_is_null_only() {
    use ts_rs::{Config, TS};

    use super::Retention;

    let cfg = Config::new();
    assert_eq!(Retention::decl(&cfg), "type Retention = never;");
    let status = IndexStatus::inline(&cfg);
    assert!(
        status.contains("\nretention: Retention | null, "),
        "{status}"
    );
}

#[cfg(feature = "ts")]
#[test]
fn failure_is_an_error_kind_or_null() {
    use ts_rs::{Config, TS};

    let status = IndexStatus::inline(&Config::new());
    assert!(status.contains("\nfailure: ErrorKind | null, "), "{status}");
}
