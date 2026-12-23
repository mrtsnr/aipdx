use std::collections::{BTreeMap, BTreeSet};

use aipdx_core::dto::error::ErrorKind;
use aipdx_core::index::scan::{
    DiscoveryCounts, RewriteReason, RootOrigin, RootReport, RootState, ScanCounts,
};
use aipdx_core::index::write::{FileCounts, PassProgress, PassReport, RewriteCounts};
use aipdx_core::safefs::SafeFsError;
use aipdx_core::transcript::ParseCounters;

use super::{Failure, Line, kind_id, progress_lines, report_lines, root_lines};

/// A report whose every count differs from every other one.
fn numbered_report() -> PassReport {
    PassReport {
        plan: ScanCounts {
            unchanged: 1,
            rewritten: BTreeMap::from([(RewriteReason::Shrunk, 1000)]),
            gone: 2,
            discovery: DiscoveryCounts {
                side_dirs: 3,
                backup_copies: 4,
                other_files: 5,
                links: 6,
                denied: 7,
                non_utf8: 8,
                vanished: 9,
                unlisted_transcript_dirs: 10,
                unlisted_project_dirs: 11,
            },
        },
        files: FileCounts {
            read_to_end: 12,
            left_partial: 13,
            read_failed: 14,
            out_of_range: 15,
            marked_gone: 16,
            revived: 17,
            vanished_before_reading: 18,
            rewritten: RewriteCounts {
                key_changed: 19,
                shrunk: 20,
                missing_anchor: 21,
                anchor_mismatch: 22,
                head_mismatch: 23,
                invalid_state: 24,
            },
            changed: 25,
            refused: 26,
            too_large: 27,
            unsupported: 28,
        },
        lines: ParseCounters {
            read: 29,
            unread: 30,
            blank: 31,
            issues: 32,
            unknown_types: 33,
            unknown_fields: 34,
            mismatched_fields: 35,
            unknown_block_types: 36,
            invalid_blocks: 37,
            dropped_blocks: 38,
            dropped_result_items: 39,
            unknown_iteration_types: 50,
            dropped_usage_entries: 51,
        },
        messages: 40,
        blocks: 41,
        bad_lines: 42,
        parse_errors: 43,
        oversized_lines: 44,
        unparsed_times: 45,
        bytes_read: 46,
        lines_read: 47,
        commits: 48,
        roots_left_out: 49,
        cancelled: true,
    }
}

#[test]
fn each_count_of_the_report_is_printed_under_the_name_of_its_field() {
    let expected: Vec<Line> = vec![
        ("scan_unchanged", 1),
        ("scan_gone", 2),
        ("scan_side_dirs", 3),
        ("scan_backup_copies", 4),
        ("scan_other_files", 5),
        ("scan_links", 6),
        ("scan_denied", 7),
        ("scan_non_utf_names", 8),
        ("scan_vanished", 9),
        ("scan_unlisted_transcript_dirs", 10),
        ("scan_unlisted_project_dirs", 11),
        ("files_read_to_end", 12),
        ("files_left_partial", 13),
        ("files_read_failed", 14),
        ("files_out_of_range", 15),
        ("files_marked_gone", 16),
        ("files_revived", 17),
        ("files_vanished_before_reading", 18),
        ("files_rewritten_key_changed", 19),
        ("files_rewritten_shrunk", 20),
        ("files_rewritten_missing_anchor", 21),
        ("files_rewritten_anchor_mismatch", 22),
        ("files_rewritten_head_mismatch", 23),
        ("files_rewritten_invalid_state", 24),
        ("files_changed", 25),
        ("files_refused", 26),
        ("files_too_large", 27),
        ("files_unsupported", 28),
        ("parsed_read", 29),
        ("parsed_unread", 30),
        ("parsed_blank", 31),
        ("parsed_issues", 32),
        ("parsed_unknown_types", 33),
        ("parsed_unknown_fields", 34),
        ("parsed_mismatched_fields", 35),
        ("parsed_unknown_block_types", 36),
        ("parsed_invalid_blocks", 37),
        ("parsed_dropped_blocks", 38),
        ("parsed_dropped_result_items", 39),
        ("parsed_unknown_iteration_types", 50),
        ("parsed_dropped_usage_entries", 51),
        ("messages_added", 40),
        ("blocks_added", 41),
        ("bad_lines", 42),
        ("parse_errors_added", 43),
        ("oversized_lines", 44),
        ("unparsed_times", 45),
        ("bytes_read", 46),
        ("lines_read", 47),
        ("commits", 48),
        ("roots_left_out", 49),
    ];
    assert_eq!(report_lines(&numbered_report()), expected);
}

#[test]
fn the_progress_is_printed_under_the_names_of_its_fields() {
    let progress = PassProgress {
        files_done: 1,
        files_total: 2,
        bytes_done: 3,
        bytes_total: 4,
        bad_lines: 5,
    };
    assert_eq!(
        progress_lines(&progress),
        [
            ("progress_files_done", 1),
            ("progress_files_total", 2),
            ("progress_bytes_done", 3),
            ("progress_bytes_total", 4),
            ("progress_bad_lines", 5),
        ]
    );
}

#[test]
fn each_fate_of_a_root_has_its_own_count() {
    let report = |state| RootReport {
        origin: RootOrigin::Env,
        state,
    };
    let mut others = vec![report(RootState::Missing)];
    others.extend((0..2).map(|of| report(RootState::Duplicate { of })));
    others.extend((0..3).map(|_| report(RootState::Denied)));
    others.extend((0..4).map(|_| report(RootState::Invalid(SafeFsError::InvalidPath))));
    others.extend((0..5).map(|_| report(RootState::Unavailable(SafeFsError::Unsupported))));
    assert_eq!(
        root_lines(21, 6, &others),
        [
            ("roots_given", 21),
            ("roots_accepted", 6),
            ("roots_missing", 1),
            ("roots_duplicate", 2),
            ("roots_denied", 3),
            ("roots_invalid", 4),
            ("roots_unavailable", 5),
        ]
    );
}

#[test]
fn the_names_are_unique_lowercase_words() {
    let mut names: Vec<&str> = root_lines(0, 0, &[]).iter().map(|line| line.0).collect();
    names.extend(
        progress_lines(&PassProgress::default())
            .iter()
            .map(|line| line.0),
    );
    names.extend(
        report_lines(&PassReport::default())
            .iter()
            .map(|line| line.0),
    );
    let unique: BTreeSet<&str> = names.iter().copied().collect();
    assert_eq!(unique.len(), names.len(), "a name repeats");
    for name in names {
        let word = name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
        assert!(word && !name.is_empty(), "{name}");
    }
}

const ALL_KINDS: [ErrorKind; 14] = [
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

#[test]
fn each_kind_has_its_own_identifier() {
    let ids: BTreeSet<&str> = ALL_KINDS.iter().map(|kind| kind_id(*kind)).collect();
    assert_eq!(ids.len(), ALL_KINDS.len());
    assert!(ids.contains("index.newer_schema") && ids.contains("index.corrupt"));
}

#[test]
fn failures_have_fixed_lines_and_codes_apart_from_success_output_and_usage() {
    let mut failures = vec![
        Failure::NoHome,
        Failure::Setup,
        Failure::Locked,
        Failure::NoRootAccepted,
    ];
    failures.extend(ALL_KINDS.map(Failure::Index));
    for failure in failures {
        let id = failure.id();
        let identifier = id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b == b'_' || b == b'.');
        assert!(identifier && !id.is_empty(), "{id}");
        assert!(failure.message().is_ascii() && !failure.message().contains('\n'));
        assert!(failure.code() > 2, "{failure:?}");
    }
    assert_eq!(Failure::NoHome.code(), 3);
    assert_eq!(Failure::Setup.code(), 3);
    assert_eq!(Failure::Locked.code(), 4);
    assert_eq!(Failure::Index(ErrorKind::IndexCorrupt).code(), 4);
    assert_eq!(Failure::NoRootAccepted.code(), 5);
}
