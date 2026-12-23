//! Tests of the report of an indexing pass: where each outcome of a transcript is
//! counted, how the numbers of several transcripts add up, and that a report prints
//! numbers only.

use std::collections::BTreeMap;
use std::io::ErrorKind;

use super::{FileCounts, PassProgress, PassReport, RewriteCounts};
use crate::index::scan::{DiscoveryCounts, ReadError, RewriteReason, ScanCounts};
use crate::index::write::WriteError;
use crate::index::write::batch::{FileEnd, FileReport};
use crate::index::write::gone::Marked;
use crate::index::write::lines::LineCounts;
use crate::safefs::SafeFsError;
use crate::transcript::ParseCounters;

/// Every reason of a rewrite.
const REASONS: [RewriteReason; 6] = [
    RewriteReason::KeyChanged,
    RewriteReason::Shrunk,
    RewriteReason::MissingAnchor,
    RewriteReason::AnchorMismatch,
    RewriteReason::HeadMismatch,
    RewriteReason::InvalidState,
];
/// Every refusal of the file gate but the one for size: none of them is gone.
const REFUSALS: [SafeFsError; 14] = [
    SafeFsError::InvalidPath,
    SafeFsError::NonUtf8Path,
    SafeFsError::PathTooLong,
    SafeFsError::NotAllowed,
    SafeFsError::Denied,
    SafeFsError::NotFound,
    SafeFsError::PermissionDenied,
    SafeFsError::SymlinkLoop,
    SafeFsError::NotRegularFile,
    SafeFsError::MultipleLinks,
    SafeFsError::Changed,
    SafeFsError::Unsupported,
    SafeFsError::InvalidContext,
    SafeFsError::Io(ErrorKind::PermissionDenied),
];
/// The rewrite counts with one transcript for `reason`.
fn one_rewrite(reason: RewriteReason) -> RewriteCounts {
    let none = RewriteCounts::default();
    match reason {
        RewriteReason::KeyChanged => RewriteCounts {
            key_changed: 1,
            ..none
        },
        RewriteReason::Shrunk => RewriteCounts { shrunk: 1, ..none },
        RewriteReason::MissingAnchor => RewriteCounts {
            missing_anchor: 1,
            ..none
        },
        RewriteReason::AnchorMismatch => RewriteCounts {
            anchor_mismatch: 1,
            ..none
        },
        RewriteReason::HeadMismatch => RewriteCounts {
            head_mismatch: 1,
            ..none
        },
        RewriteReason::InvalidState => RewriteCounts {
            invalid_state: 1,
            ..none
        },
    }
}

/// The report of a write that ended with `end` and committed nothing.
fn ended(end: FileEnd) -> FileReport {
    FileReport {
        file_id: None,
        end,
        commits: 0,
        bytes_read: 0,
        lines_read: 0,
        rows: LineCounts::default(),
        parsed: ParseCounters::default(),
        oversized_lines: 0,
        unparsed_times: 0,
    }
}

/// Two writes with a different prime in each number, so that a number added to
/// another one, left out or written over shows in the sum.
fn two_writes() -> [FileReport; 2] {
    let first = FileReport {
        file_id: Some(3),
        end: FileEnd::ReadToEnd,
        commits: 2,
        bytes_read: 3,
        lines_read: 5,
        rows: LineCounts {
            messages: 7,
            blocks: 11,
            bad_lines: 13,
            issues_kept: 17,
        },
        parsed: ParseCounters {
            read: 67,
            unread: 71,
            blank: 73,
            issues: 79,
            unknown_types: 83,
            unknown_fields: 89,
            mismatched_fields: 97,
            unknown_block_types: 101,
            invalid_blocks: 103,
            dropped_blocks: 107,
            dropped_result_items: 109,
            unknown_iteration_types: 179,
            dropped_usage_entries: 181,
        },
        oversized_lines: 19,
        unparsed_times: 23,
    };
    let second = FileReport {
        file_id: None,
        end: FileEnd::Stopped,
        commits: 29,
        bytes_read: 31,
        lines_read: 37,
        rows: LineCounts {
            messages: 41,
            blocks: 43,
            bad_lines: 47,
            issues_kept: 53,
        },
        parsed: ParseCounters {
            read: 113,
            unread: 127,
            blank: 131,
            issues: 137,
            unknown_types: 139,
            unknown_fields: 149,
            mismatched_fields: 151,
            unknown_block_types: 157,
            invalid_blocks: 163,
            dropped_blocks: 167,
            dropped_result_items: 173,
            unknown_iteration_types: 191,
            dropped_usage_entries: 193,
        },
        oversized_lines: 59,
        unparsed_times: 61,
    };
    [first, second]
}

/// Plan counts with every reason of a rewrite and every listing count set, each to
/// another prime.
fn full_plan() -> ScanCounts {
    ScanCounts {
        unchanged: 2,
        rewritten: REASONS.into_iter().zip([3, 5, 7, 11, 13, 17]).collect(),
        gone: 19,
        discovery: DiscoveryCounts {
            side_dirs: 23,
            backup_copies: 29,
            other_files: 31,
            links: 37,
            denied: 41,
            non_utf8: 43,
            vanished: 47,
            unlisted_transcript_dirs: 53,
            unlisted_project_dirs: 59,
        },
    }
}

#[test]
fn each_file_end_is_counted_once() {
    let none = FileCounts::default();
    let ends = [
        (
            FileEnd::ReadToEnd,
            FileCounts {
                read_to_end: 1,
                ..none
            },
        ),
        (
            FileEnd::Stopped,
            FileCounts {
                left_partial: 1,
                ..none
            },
        ),
        (
            FileEnd::ReadFailed(ReadError::Io(ErrorKind::UnexpectedEof)),
            FileCounts {
                read_failed: 1,
                ..none
            },
        ),
        (
            FileEnd::OutOfRange,
            FileCounts {
                out_of_range: 1,
                ..none
            },
        ),
    ];
    let mut all = PassReport::default();
    for (end, files) in ends {
        let mut report = PassReport::default();
        report.add_file(&ended(end));
        // A stopped write does not mark the pass cancelled: the pass does.
        let expected = PassReport {
            files,
            ..PassReport::default()
        };
        assert_eq!(report, expected, "{end:?}");
        all.add_file(&ended(end));
    }
    let each_once = FileCounts {
        read_to_end: 1,
        left_partial: 1,
        read_failed: 1,
        out_of_range: 1,
        ..none
    };
    assert_eq!(all.files, each_once);
    assert!(!all.cancelled);
}

#[test]
fn each_open_error_is_counted_where_it_belongs() {
    let none = FileCounts::default();
    for marked_gone in [false, true] {
        let gone = if marked_gone {
            FileCounts {
                marked_gone: 1,
                ..none
            }
        } else {
            FileCounts {
                vanished_before_reading: 1,
                ..none
            }
        };
        let mut cases = vec![
            (ReadError::Gone, gone),
            (ReadError::Changed, FileCounts { changed: 1, ..none }),
            (
                ReadError::Unsupported,
                FileCounts {
                    unsupported: 1,
                    ..none
                },
            ),
            (
                ReadError::Io(ErrorKind::UnexpectedEof),
                FileCounts {
                    read_failed: 1,
                    ..none
                },
            ),
            (
                ReadError::Refused(SafeFsError::TooLarge),
                FileCounts {
                    too_large: 1,
                    ..none
                },
            ),
        ];
        cases.extend(REASONS.map(|reason| {
            let files = FileCounts {
                rewritten: one_rewrite(reason),
                ..none
            };
            (ReadError::Rewritten(reason), files)
        }));
        cases.extend(REFUSALS.map(|refusal| {
            (
                ReadError::Refused(refusal),
                FileCounts { refused: 1, ..none },
            )
        }));
        for (error, files) in cases {
            let mut report = PassReport::default();
            report.add_open_error(error, marked_gone);
            let expected = PassReport {
                files,
                ..PassReport::default()
            };
            assert_eq!(report, expected, "{error:?}, marked gone: {marked_gone}");
        }
    }
}

#[test]
fn outcomes_seen_twice_are_counted_twice() {
    let mut report = PassReport::default();
    let ends = [
        FileEnd::ReadToEnd,
        FileEnd::Stopped,
        FileEnd::ReadFailed(ReadError::Io(ErrorKind::UnexpectedEof)),
        FileEnd::OutOfRange,
    ];
    let errors = [
        (ReadError::Gone, true),
        (ReadError::Gone, false),
        (ReadError::Changed, false),
        (ReadError::Rewritten(RewriteReason::HeadMismatch), false),
        (ReadError::Refused(SafeFsError::TooLarge), false),
        (ReadError::Refused(SafeFsError::Denied), false),
        (ReadError::Unsupported, false),
        (ReadError::Io(ErrorKind::PermissionDenied), false),
    ];
    for _ in 0..2 {
        for end in ends {
            report.add_file(&ended(end));
        }
        for (error, marked_gone) in errors {
            report.add_open_error(error, marked_gone);
        }
    }
    let twice = FileCounts {
        read_to_end: 2,
        left_partial: 2,
        // Two reads that failed after opening and two openings that failed.
        read_failed: 4,
        out_of_range: 2,
        marked_gone: 2,
        revived: 0,
        vanished_before_reading: 2,
        rewritten: RewriteCounts {
            head_mismatch: 2,
            ..RewriteCounts::default()
        },
        changed: 2,
        refused: 2,
        too_large: 2,
        unsupported: 2,
    };
    assert_eq!(report.files, twice);
}

#[test]
fn committed_numbers_add_up_over_transcripts() {
    let mut report = PassReport::default();
    for write in two_writes() {
        report.add_file(&write);
    }
    let expected = PassReport {
        files: FileCounts {
            read_to_end: 1,
            left_partial: 1,
            ..FileCounts::default()
        },
        lines: ParseCounters {
            read: 180,
            unread: 198,
            blank: 204,
            issues: 216,
            unknown_types: 222,
            unknown_fields: 238,
            mismatched_fields: 248,
            unknown_block_types: 258,
            invalid_blocks: 266,
            dropped_blocks: 274,
            dropped_result_items: 282,
            unknown_iteration_types: 370,
            dropped_usage_entries: 374,
        },
        messages: 48,
        blocks: 54,
        bad_lines: 60,
        parse_errors: 70,
        oversized_lines: 78,
        unparsed_times: 84,
        bytes_read: 34,
        lines_read: 42,
        commits: 31,
        ..PassReport::default()
    };
    assert_eq!(report, expected);
}

#[test]
fn plan_rewrite_counts_fill_the_six_fields() {
    let plan = full_plan();
    let mut report = PassReport::default();
    report.add_plan(&plan);
    let from_plan = RewriteCounts {
        key_changed: 3,
        shrunk: 5,
        missing_anchor: 7,
        anchor_mismatch: 11,
        head_mismatch: 13,
        invalid_state: 17,
    };
    let expected = PassReport {
        plan: full_plan(),
        files: FileCounts {
            rewritten: from_plan,
            ..FileCounts::default()
        },
        ..PassReport::default()
    };
    assert_eq!(report, expected);
    for reason in REASONS {
        report.add_open_error(ReadError::Rewritten(reason), false);
    }
    let with_opened = RewriteCounts {
        key_changed: 4,
        shrunk: 6,
        missing_anchor: 8,
        anchor_mismatch: 12,
        head_mismatch: 14,
        invalid_state: 18,
    };
    assert_eq!(report.files.rewritten, with_opened);
    assert_eq!(report.plan, full_plan(), "the plan counts stay as planned");

    let some = ScanCounts {
        rewritten: BTreeMap::from([(RewriteReason::Shrunk, 2), (RewriteReason::KeyChanged, 1)]),
        ..ScanCounts::default()
    };
    let mut report = PassReport::default();
    report.add_plan(&some);
    let expected = RewriteCounts {
        key_changed: 1,
        shrunk: 2,
        ..RewriteCounts::default()
    };
    assert_eq!(report.files.rewritten, expected);
}

#[test]
fn plan_rewrite_counts_add_to_those_counted_before() {
    let mut report = PassReport::default();
    for reason in REASONS {
        report.add_open_error(ReadError::Rewritten(reason), false);
    }
    report.add_open_error(ReadError::Rewritten(RewriteReason::Shrunk), false);
    report.add_plan(&full_plan());
    let added = RewriteCounts {
        key_changed: 4,
        shrunk: 7,
        missing_anchor: 8,
        anchor_mismatch: 12,
        head_mismatch: 14,
        invalid_state: 18,
    };
    assert_eq!(report.files.rewritten, added);
}

#[test]
fn a_second_plan_replaces_the_plan_counts_and_adds_its_rewrites_again() {
    let second = ScanCounts {
        unchanged: 5,
        rewritten: BTreeMap::from([(RewriteReason::Shrunk, 2), (RewriteReason::KeyChanged, 1)]),
        gone: 1,
        ..ScanCounts::default()
    };
    let mut report = PassReport::default();
    report.add_plan(&full_plan());
    report.add_plan(&second);
    assert_eq!(report.plan, second);
    let both = RewriteCounts {
        key_changed: 4,
        shrunk: 7,
        missing_anchor: 7,
        anchor_mismatch: 11,
        head_mismatch: 13,
        invalid_state: 17,
    };
    assert_eq!(report.files.rewritten, both);
}

#[test]
fn markings_count_each_changed_row_once() {
    let mut report = PassReport::default();
    report.add_marked(Marked { gone: 3, back: 5 });
    report.add_marked(Marked { gone: 1, back: 0 });
    report.add_open_error(ReadError::Gone, true);
    report.add_open_error(ReadError::Gone, false);
    let files = FileCounts {
        marked_gone: 5,
        revived: 5,
        vanished_before_reading: 1,
        ..FileCounts::default()
    };
    assert_eq!(
        report,
        PassReport {
            files,
            ..PassReport::default()
        }
    );
}

#[test]
fn reports_print_numbers_only() {
    let mut report = PassReport {
        roots_left_out: 1,
        cancelled: true,
        ..PassReport::default()
    };
    report.add_plan(&full_plan());
    for write in two_writes() {
        report.add_file(&write);
    }
    report.add_open_error(ReadError::Gone, true);
    report.add_open_error(ReadError::Refused(SafeFsError::Denied), false);
    let progress = PassProgress {
        files_done: 1,
        files_total: 2,
        bytes_done: 3,
        bytes_total: 4,
        bad_lines: 5,
    };
    let outputs = [
        format!("{report:?}"),
        format!("{:?}", report.files),
        format!("{:?}", report.files.rewritten),
        format!("{progress:?}"),
    ];
    for output in outputs {
        let printed = |c: char| c.is_ascii_alphanumeric() || " _{}:,".contains(c);
        assert!(output.chars().all(printed), "{output}");
    }
    assert!(
        format!("{report:?}").contains("rewritten: {KeyChanged: 3,"),
        "the plan prints reasons by name"
    );
}

#[test]
fn reports_print_the_counts_of_directories_not_listed_whole() {
    let mut report = PassReport::default();
    report.add_plan(&full_plan());
    for output in [format!("{report:?}"), format!("{report:#?}")] {
        for field in ["unlisted_transcript_dirs: 53", "unlisted_project_dirs: 59"] {
            assert!(output.contains(field), "{field} in {output}");
        }
    }
}

#[test]
fn report_types_are_send_and_sync() {
    fn send_and_sync<T: Send + Sync>() {}
    fn copy<T: Copy>() {}
    send_and_sync::<PassReport>();
    send_and_sync::<FileCounts>();
    send_and_sync::<RewriteCounts>();
    send_and_sync::<PassProgress>();
    send_and_sync::<WriteError>();
    copy::<FileCounts>();
    copy::<RewriteCounts>();
    copy::<PassProgress>();
    copy::<WriteError>();
}
