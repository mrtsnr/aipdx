//! Tests of the status cell: the moves between stages, the reason of a failure and the
//! status built from the cell.

use std::sync::Arc;
use std::thread;

use super::{Stage, StatusCell, Update};
use crate::dto::error::ErrorKind;
use crate::dto::project::RootRef;
use crate::dto::status::{IndexPhase, IndexProgress};
use crate::dto::text::ShownText;
use crate::index::query::StoredStatus;
use crate::index::write::PassProgress;

/// Every stage, a failed one for each reason.
fn stages() -> Vec<Stage> {
    let mut stages = vec![
        Stage::Starting,
        Stage::Scanning,
        Stage::Indexing,
        Stage::Ready,
    ];
    stages.extend(KINDS.iter().map(|&kind| Stage::Failed(kind)));
    stages
}

const KINDS: [ErrorKind; 14] = [
    ErrorKind::IndexUnavailable,
    ErrorKind::IndexMissing,
    ErrorKind::IndexNotReady,
    ErrorKind::IndexNewerSchema,
    ErrorKind::IndexUnusable,
    ErrorKind::IndexBusy,
    ErrorKind::IndexCorrupt,
    ErrorKind::IndexFailed,
    ErrorKind::IndexSetupFailed,
    ErrorKind::IndexCrashed,
    ErrorKind::InvalidCursor,
    ErrorKind::InvalidArgument,
    ErrorKind::NotFound,
    ErrorKind::Internal,
];

/// One stage of each phase, in the order of the phases.
const ONE_OF_EACH: [Stage; 5] = [
    Stage::Starting,
    Stage::Scanning,
    Stage::Indexing,
    Stage::Ready,
    Stage::Failed(ErrorKind::IndexCrashed),
];

/// The moves allowed between the phases: (from, to) for every pair of the five.
const MOVES: [[bool; 5]; 5] = [
    // to: starting, scanning, indexing, ready, failed
    [false, true, false, true, true],    // from starting
    [false, false, true, true, true],    // from scanning
    [false, false, false, true, true],   // from indexing
    [false, false, false, false, false], // from ready
    [false, false, false, false, false], // from failed
];

const COUNTS: PassProgress = PassProgress {
    files_done: 3,
    files_total: 7,
    bytes_done: 300,
    bytes_total: 700,
    bad_lines: 2,
};

/// A cell put into `stage` through the moves allowed.
fn cell_in(stage: Stage) -> StatusCell {
    let cell = StatusCell::new();
    let path: &[Stage] = match stage {
        Stage::Starting => &[],
        Stage::Scanning => &[Stage::Scanning],
        Stage::Indexing => &[Stage::Scanning, Stage::Indexing],
        Stage::Ready | Stage::Failed(_) => &[Stage::Scanning, Stage::Indexing, stage],
    };
    for &step in path {
        assert!(cell.enter(step).is_some(), "{step:?}");
    }
    cell
}

#[test]
fn moves_follow_the_table_of_every_pair_of_phases() {
    for (from, row) in ONE_OF_EACH.iter().zip(MOVES) {
        for (to, allowed) in ONE_OF_EACH.iter().zip(row) {
            assert_eq!(from.may_become(*to), allowed, "{from:?} to {to:?}");
            let cell = cell_in(*from);
            assert_eq!(cell.enter(*to).is_some(), allowed, "{from:?} to {to:?}");
            let expected = if allowed { to } else { from };
            assert_eq!(cell.status().phase, expected.phase(), "{from:?} to {to:?}");
        }
    }
}

#[test]
fn every_failure_reason_moves_alike() {
    for from in stages() {
        for to in stages() {
            let expected = MOVES[rank(from)][rank(to)];
            assert_eq!(from.may_become(to), expected, "{from:?} to {to:?}");
        }
    }
}

fn rank(stage: Stage) -> usize {
    ONE_OF_EACH
        .iter()
        .position(|one| one.phase() == stage.phase())
        .expect("a phase")
}

#[test]
fn ready_and_failed_are_final() {
    for last in [Stage::Ready, Stage::Failed(ErrorKind::IndexFailed)] {
        let cell = cell_in(last);
        for next in stages() {
            assert_eq!(cell.enter(next), None, "{last:?} to {next:?}");
        }
        assert_eq!(cell.advance(&COUNTS), None);
        assert_eq!(cell.status().phase, last.phase());
        assert_eq!(cell.status().failure, last.failure());
    }
}

#[test]
fn a_reason_comes_with_the_failed_stage_only() {
    for stage in stages() {
        let failed = stage.phase() == IndexPhase::Failed;
        assert_eq!(stage.failure().is_some(), failed, "{stage:?}");
        let status = cell_in(stage).status();
        assert_eq!(status.failure, stage.failure(), "{stage:?}");
        assert_eq!(status.failure.is_some(), failed, "{stage:?}");
    }
}

#[test]
fn a_failed_status_names_its_reason() {
    for kind in KINDS {
        let status = cell_in(Stage::Failed(kind)).status();
        assert_eq!(status.phase, IndexPhase::Failed);
        assert_eq!(status.failure, Some(kind));
    }
}

#[test]
fn the_first_counts_enter_indexing_and_later_ones_stay() {
    let cell = cell_in(Stage::Scanning);
    let first = cell.advance(&PassProgress::default()).expect("counts");
    assert_eq!(
        first,
        Update {
            progress: IndexProgress::new(IndexPhase::Indexing, &PassProgress::default()),
            entered: true,
        }
    );
    let later = cell.advance(&COUNTS).expect("counts");
    assert_eq!(
        later,
        Update {
            progress: IndexProgress::new(IndexPhase::Indexing, &COUNTS),
            entered: false,
        }
    );
    assert_eq!(StatusCell::new().advance(&COUNTS), None);
}

#[test]
fn status_and_progress_agree() {
    let cell = cell_in(Stage::Scanning);
    let update = cell.advance(&COUNTS).expect("counts");
    let status = cell.status();
    let told = update.progress;
    assert_eq!(
        (
            status.phase,
            status.files_done,
            status.files_total,
            status.bytes_done,
            status.bytes_total,
            status.bad_lines,
        ),
        (
            told.phase,
            told.files_done,
            told.files_total,
            told.bytes_done,
            told.bytes_total,
            told.bad_lines,
        )
    );
    let last = cell.enter(Stage::Ready).expect("ready");
    assert_eq!(last, IndexProgress::new(IndexPhase::Ready, &COUNTS));
}

#[test]
fn a_new_cell_is_starting_without_roots_and_neither_watches_nor_keeps() {
    let status = StatusCell::new().status();
    assert_eq!(status.phase, IndexPhase::Starting);
    assert_eq!(status.failure, None);
    assert_eq!(
        (status.files_done, status.files_total, status.bytes_done),
        (0, 0, 0)
    );
    assert_eq!(
        (status.bytes_total, status.bad_lines, status.db_bytes),
        (0, 0, 0)
    );
    assert!(status.roots.is_empty());
    assert!(!status.watching);
    assert!(!status.readonly);
    assert_eq!(status.retention, None);
}

#[test]
fn a_read_only_status_is_ready_with_zero_counts() {
    let cell = StatusCell::new();
    cell.set_readonly(true);
    cell.enter(Stage::Ready).expect("ready");
    let status = cell.status();
    assert!(status.readonly);
    assert_eq!(status.phase, IndexPhase::Ready);
    assert_eq!(status.failure, None);
    assert_eq!((status.files_done, status.files_total), (0, 0));
    assert!(!status.watching);
    assert_eq!(status.retention, None);
}

#[test]
fn the_status_keeps_the_roots_and_size_last_stored() {
    let cell = StatusCell::new();
    let stored = StoredStatus {
        roots: vec![RootRef {
            id: 4,
            display_path: ShownText::new("/r".to_owned()),
        }],
        db_bytes: 8192,
    };
    cell.set_stored(stored.clone());
    let status = cell.status();
    assert_eq!(status.roots, stored.roots);
    assert_eq!(status.db_bytes, 8192);
}

#[test]
fn queries_without_readers_get_why() {
    let cell = StatusCell::new();
    assert_eq!(cell.no_reader_kind(), ErrorKind::IndexUnavailable);
    cell.set_open_error(ErrorKind::IndexMissing);
    assert_eq!(cell.no_reader_kind(), ErrorKind::IndexMissing);
    assert_eq!(cell.status().failure, None);
    cell.set_open_error(ErrorKind::IndexNotReady);
    assert_eq!(cell.no_reader_kind(), ErrorKind::IndexNotReady);
    // Once failed, the queries get the reason that the status shows.
    cell.enter(Stage::Failed(ErrorKind::IndexCrashed));
    assert_eq!(cell.no_reader_kind(), ErrorKind::IndexCrashed);
    assert_eq!(cell.status().failure, Some(ErrorKind::IndexCrashed));
    let crashed = cell_in(Stage::Failed(ErrorKind::IndexCrashed));
    assert_eq!(crashed.no_reader_kind(), ErrorKind::IndexCrashed);
}

#[test]
fn a_poisoned_lock_is_used_as_it_is() {
    let cell = Arc::new(cell_in(Stage::Scanning));
    let holder = Arc::clone(&cell);
    let panicked = thread::spawn(move || {
        let _state = holder.lock();
        panic!("a panic while the lock is held");
    })
    .join();
    assert!(panicked.is_err());
    assert!(cell.0.is_poisoned());
    assert_eq!(cell.status().phase, IndexPhase::Scanning);
    assert!(cell.advance(&COUNTS).is_some_and(|update| update.entered));
    assert_eq!(
        cell.enter(Stage::Ready),
        Some(IndexProgress::new(IndexPhase::Ready, &COUNTS))
    );
    cell.set_readonly(true);
    assert!(cell.status().readonly);
}
