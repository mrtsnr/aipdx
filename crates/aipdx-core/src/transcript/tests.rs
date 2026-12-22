//! Tests of the parser counters: adding up those of several transcripts.

use super::ParseCounters;

/// Counters with a different prime in each field, so that a field added to another
/// one or left out shows in the sum.
const FIRST: ParseCounters = ParseCounters {
    read: 2,
    unread: 3,
    blank: 5,
    issues: 7,
    unknown_types: 11,
    unknown_fields: 13,
    mismatched_fields: 17,
    unknown_block_types: 19,
    invalid_blocks: 23,
    dropped_blocks: 29,
    dropped_result_items: 31,
    unknown_iteration_types: 83,
    dropped_usage_entries: 89,
};
/// Other primes, none of them in [`FIRST`].
const SECOND: ParseCounters = ParseCounters {
    read: 37,
    unread: 41,
    blank: 43,
    issues: 47,
    unknown_types: 53,
    unknown_fields: 59,
    mismatched_fields: 61,
    unknown_block_types: 67,
    invalid_blocks: 71,
    dropped_blocks: 73,
    dropped_result_items: 79,
    unknown_iteration_types: 97,
    dropped_usage_entries: 101,
};

#[test]
fn parser_counters_add_up_field_by_field() {
    let mut sum = ParseCounters::default();
    sum.add_counts(&FIRST);
    assert_eq!(sum, FIRST);
    sum.add_counts(&SECOND);
    let expected = ParseCounters {
        read: 39,
        unread: 44,
        blank: 48,
        issues: 54,
        unknown_types: 64,
        unknown_fields: 72,
        mismatched_fields: 78,
        unknown_block_types: 86,
        invalid_blocks: 94,
        dropped_blocks: 102,
        dropped_result_items: 110,
        unknown_iteration_types: 180,
        dropped_usage_entries: 190,
    };
    assert_eq!(sum, expected);
}

#[test]
fn adding_no_counts_changes_nothing() {
    let mut sum = FIRST;
    sum.add_counts(&ParseCounters::default());
    assert_eq!(sum, FIRST);
}
