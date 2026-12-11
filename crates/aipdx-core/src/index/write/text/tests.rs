//! Tests of the stored text: reminders dropped, then the rest cut on a character
//! boundary.

use super::{STORED_TEXT_LIMIT, StoredText, stored_text};
use crate::index::hash::xxh3;

/// The limit, written out here so that a change of it fails the tests.
const LIMIT: usize = 65_536;
const START: &str = "<system-reminder>";
const END: &str = "</system-reminder>";
/// A character of four bytes in UTF-8.
const WIDE: char = '\u{1F600}';

fn reminder(text: &str) -> String {
    format!("{START}{text}{END}")
}

/// Checks a stored form against the text it should hold, cut from `len` bytes.
fn assert_stored(stored: &StoredText, expected: &str, len: usize, truncated: bool) {
    let text = stored.text.as_ref().map(|text| text.expose().as_str());
    assert_eq!(text, Some(expected));
    assert_eq!(stored.len, len);
    assert_eq!(stored.truncated, truncated);
    assert_eq!(stored.hash, Some(xxh3(expected.as_bytes())));
}

fn assert_nothing(stored: &StoredText) {
    assert!(stored.text.is_none());
    assert_eq!(stored.len, 0);
    assert!(!stored.truncated);
    assert_eq!(stored.hash, None);
}

/// The stored text of `raw`, which is not cut.
fn kept(raw: &str) -> String {
    let stored = stored_text(raw);
    assert!(!stored.truncated, "{raw:?}");
    stored
        .text
        .map(|text| text.into_inner())
        .unwrap_or_default()
}

#[test]
fn the_limit_is_64_kib() {
    assert_eq!(STORED_TEXT_LIMIT, LIMIT);
}

#[test]
fn text_without_reminders_is_kept_whole() {
    let raw = "plain text, with <b>other</b> tags";
    assert_stored(&stored_text(raw), raw, raw.len(), false);
}

#[test]
fn removes_every_system_reminder() {
    let one = reminder("injected");
    let cases = [
        (format!("before {one} after"), "before  after"),
        (format!("{one}after"), "after"),
        (format!("before{one}"), "before"),
        (format!("a{one}b{one}c{one}d"), "abcd"),
        (format!("{one}{one}x{one}{one}"), "x"),
        (format!("a{START}{END}b"), "ab"),
        (format!("a{START}{START}{END}b"), "ab"),
    ];
    for (raw, expected) in cases {
        assert_eq!(kept(&raw), expected, "{raw:?}");
    }
}

#[test]
fn a_reminder_ends_at_the_first_end_tag() {
    let raw = format!("x{START}a{START}b{END}c{END}y");
    assert_eq!(kept(&raw), format!("xc{END}y"));
}

#[test]
fn unclosed_reminder_drops_the_rest() {
    assert_eq!(kept(&format!("keep{START}drop it all")), "keep");
    let raw = format!("a{}b{START}c{END}", reminder("x"));
    assert_eq!(kept(&raw), "ab");
    assert_eq!(kept(&format!("a{START}b{START}c")), "a");
}

#[test]
fn end_tag_alone_stays() {
    let raw = format!("a{END}b{END}");
    assert_eq!(kept(&raw), raw);
    // The end tag is looked for after the start tag only.
    let raw = format!("a{END}b{START}c{END}d");
    assert_eq!(kept(&raw), format!("a{END}bd"));
}

#[test]
fn end_tag_in_another_case_does_not_close_a_reminder() {
    let raw = format!("{START}x</SYSTEM-REMINDER>y");
    assert_nothing(&stored_text(&raw));
}

#[test]
fn other_spellings_of_the_tag_stay() {
    for raw in [
        "<SYSTEM-REMINDER>x</SYSTEM-REMINDER>",
        "<System-Reminder>x</System-Reminder>",
        "< system-reminder>x</system-reminder>",
        "<system-reminder >x</system-reminder>",
        "<system_reminder>x</system_reminder>",
        "system-reminder>x",
    ] {
        assert_eq!(kept(raw), raw);
    }
}

#[test]
fn empty_after_removal_stores_nothing() {
    assert_nothing(&stored_text(""));
    assert_nothing(&stored_text(&reminder("only injected text")));
    assert_nothing(&stored_text(&format!("{}{}", reminder("a"), reminder("b"))));
    assert_nothing(&stored_text(&format!("{START}unclosed")));
    // White space is text: it is stored.
    assert_stored(&stored_text(&format!(" {}", reminder("a"))), " ", 1, false);
}

#[test]
fn text_at_the_limit_is_not_cut() {
    let raw = "a".repeat(LIMIT);
    assert_stored(&stored_text(&raw), &raw, LIMIT, false);
}

#[test]
fn text_one_byte_over_the_limit_is_cut() {
    let raw = "a".repeat(LIMIT + 1);
    assert_stored(&stored_text(&raw), &raw[..LIMIT], LIMIT + 1, true);
}

#[test]
fn cuts_on_a_character_boundary() {
    // The limit falls on the second, third and fourth byte of the wide character.
    for before in [LIMIT - 1, LIMIT - 2, LIMIT - 3] {
        let prefix = "a".repeat(before);
        let raw = format!("{prefix}{WIDE}");
        assert_stored(&stored_text(&raw), &prefix, raw.len(), true);
    }
    // The character ends at the limit: it is kept, and what follows is cut.
    let whole = format!("{}{WIDE}", "a".repeat(LIMIT - WIDE.len_utf8()));
    assert_stored(&stored_text(&format!("{whole}b")), &whole, LIMIT + 1, true);
    assert_stored(&stored_text(&whole), &whole, LIMIT, false);
}

#[test]
fn reports_length_before_cutting_and_hash_of_what_is_kept() {
    let body = "b".repeat(LIMIT + 100);
    let raw = format!("{}{body}", reminder(&"x".repeat(500)));
    let stored = stored_text(&raw);
    assert_stored(&stored, &body[..LIMIT], LIMIT + 100, true);
    assert_ne!(stored.hash, Some(xxh3(body.as_bytes())));
}

#[test]
fn reminders_are_dropped_before_cutting() {
    // A reminder before the limit makes room for the text after it.
    let body = "a".repeat(LIMIT);
    let raw = format!("{}{body}", reminder(&"x".repeat(100)));
    assert_stored(&stored_text(&raw), &body, LIMIT, false);
    // A reminder past the limit is dropped, not merely cut off.
    let raw = format!("{body}{}", reminder("x"));
    assert_stored(&stored_text(&raw), &body, LIMIT, false);
    // A reminder across the limit is dropped whole.
    let raw = format!("{}{}tail", "a".repeat(LIMIT - 5), reminder("xxxxxxxxxx"));
    let expected = format!("{}tail", "a".repeat(LIMIT - 5));
    assert_stored(&stored_text(&raw), &expected, LIMIT - 1, false);
}

#[test]
fn many_reminders_in_a_large_text_are_all_dropped() {
    const PIECES: usize = 30_000;
    let piece = format!("k{}", reminder("dropped"));
    let raw = piece.repeat(PIECES);
    assert!(raw.len() > 1 << 20);
    let stored = stored_text(&raw);
    assert_stored(&stored, &"k".repeat(PIECES), PIECES, false);
    let unclosed = format!("{}{}", piece.repeat(PIECES), START.repeat(PIECES));
    assert_stored(&stored_text(&unclosed), &"k".repeat(PIECES), PIECES, false);
}

#[test]
fn whole_text_is_stored_as_it_is() {
    let text = format!("command: {}", reminder("kept as written"));
    assert_stored(
        &StoredText::whole(text.clone(), false),
        &text,
        text.len(),
        false,
    );
    assert_stored(
        &StoredText::whole(text.clone(), true),
        &text,
        text.len(),
        true,
    );
    assert_nothing(&StoredText::whole(String::new(), false));
    assert_nothing(&StoredText::NONE);
}

#[test]
fn stored_text_holds_no_memory_beyond_the_limit() {
    // The allocator may round a request up, but the capacity a `String` reports is
    // what it asked for; the limit is a bound that holds either way.
    const LARGE: usize = 2 << 20;
    let capacity = |stored: StoredText| {
        stored
            .text
            .map(|text| text.into_inner().capacity())
            .unwrap_or_default()
    };
    let cut = stored_text(&format!("{}{}", "q".repeat(LARGE), reminder("r")));
    assert!(capacity(cut) <= LIMIT);
    let dropped = stored_text(&format!("short{}", reminder(&"r".repeat(LARGE))));
    assert!(capacity(dropped) <= LIMIT);
    let mut given = String::with_capacity(LARGE);
    given.push_str("command: x");
    assert!(capacity(StoredText::whole(given, false)) <= LIMIT);
}
