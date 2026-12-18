//! Keys held to the parser's lossy reading of the whole key. The fixtures are
//! synthetic; a failure names its seed or case, never a text.

use std::cmp::Ordering;

use serde_json::value::RawValue;

use super::{KEY_START, Key};
use crate::index::schema::tool_use::read::Work;
use crate::index::schema::tool_use::read::reached::{self, Branch};
use crate::testutil::random::{SplitMix64, push_character};
use crate::transcript::lossy_string;

/// Random pairs of keys held to the lossy reading, and pairs written alike up to a
/// point.
const RANDOM_PAIRS: u64 = 300;
const ALIKE_PAIRS: u64 = 100;
/// The whole of a chance.
const PERCENT: u64 = 100;
/// Chance that a key is written with only the escapes that JSON needs.
const PLAIN_PERCENT: u64 = 30;
/// Chance that U+FFFD is written as an escape of an unpaired surrogate.
const UNPAIRED_PERCENT: u64 = 50;
/// Escapes of unpaired surrogates, each of which reads as U+FFFD.
const UNPAIRED: [&str; 4] = ["\\ud800", "\\udc00", "\\uDBFF", "\\uDFFF"];
/// Characters that end random keys: of one to four bytes, U+FFFD, and characters
/// that JSON escapes.
const TAILS: [char; 9] = [
    'a',
    'b',
    '\u{e9}',
    '\u{4e2d}',
    '\u{1F600}',
    '\u{FFFD}',
    '"',
    '\\',
    '\n',
];
/// Most characters after the filler of a random key.
const MOST_TAILS: usize = 3;
/// How far around the start of a key the filler of a random key may end.
const SPREAD: usize = 4;
/// Filler lengths of random keys besides those around the start: none, short, and
/// long ones.
const OTHER_LENGTHS: [usize; 4] = [0, 1, 6000, 8192];

thread_local! {
    /// Work without a bound, for the keys of the tests of one thread.
    static UNBOUNDED: &'static Work = Box::leak(Box::new(Work::new(usize::MAX)));
}

/// The key of the JSON string `json`.
fn key(json: &str) -> Key<'_> {
    Key::read(json, UNBOUNDED.with(|work| *work)).expect("a key")
}

/// The whole text of the JSON string `json`, read like the parser reads it lossily.
fn whole(json: &str) -> String {
    let raw: &RawValue = serde_json::from_str(json).expect("JSON");
    lossy_string(raw).expect("a string")
}

/// The text that a key of the JSON string `json` keeps, and whether it is cut there.
fn kept(json: &str) -> (String, bool) {
    let text = whole(json);
    if !json.contains('\\') {
        return (text, false);
    }
    let start = text.ceil_char_boundary(KEY_START);
    (text[..start].to_owned(), start < text.len())
}

/// Checks the text that `json` keeps and whether it is cut.
fn assert_kept(json: &str, case: &str) {
    let read = key(json);
    let (text, cut) = kept(json);
    assert!(*read.text == *text, "{case}: text");
    assert_eq!(read.rest.is_some(), cut, "{case}: cut");
}

/// Checks that two keys compare and are equal as their whole texts do, both ways.
fn assert_compare_like_text(left: &str, right: &str, case: &str) {
    let expected = whole(left).cmp(&whole(right));
    assert_eq!(key(left).cmp(&key(right)), expected, "{case}");
    assert_eq!(key(right).cmp(&key(left)), expected.reverse(), "{case}");
    assert_eq!(
        key(left) == key(right),
        expected == Ordering::Equal,
        "{case}"
    );
}

/// `text` as a JSON string, each character in a random form, U+FFFD at times as an
/// escape of an unpaired surrogate; at times with only the escapes JSON needs.
fn spelled(rng: &mut SplitMix64, text: &str) -> String {
    if rng.chance(PLAIN_PERCENT) {
        return serde_json::to_string(text).expect("a string takes any text");
    }
    let mut json = String::from("\"");
    for character in text.chars() {
        if character == char::REPLACEMENT_CHARACTER && rng.chance(UNPAIRED_PERCENT) {
            json.push_str(rng.pick(&UNPAIRED));
        } else {
            push_character(rng, &mut json, character);
        }
    }
    json.push('"');
    json
}

/// A random key text: filler that ends around the start of a key or elsewhere, and a
/// few characters of [`TAILS`].
fn random_text(rng: &mut SplitMix64) -> String {
    let length = if rng.chance(PERCENT / 2) {
        KEY_START - SPREAD + rng.below(2 * SPREAD + 1)
    } else {
        *rng.pick(&OTHER_LENGTHS)
    };
    let mut text = "a".repeat(length);
    for _ in 0..rng.below(MOST_TAILS + 1) {
        text.push(*rng.pick(&TAILS));
    }
    text
}

/// A text to compare with `text`: the same, one character longer, with its last
/// character changed, or another random one.
fn other_text(rng: &mut SplitMix64, text: &str) -> String {
    let mut other = text.to_owned();
    match rng.below(4) {
        0 => {}
        1 => other.push(*rng.pick(&TAILS)),
        2 => {
            other.pop();
            other.push(*rng.pick(&TAILS));
        }
        _ => other = random_text(rng),
    }
    other
}

#[test]
fn keys_compare_like_their_whole_text() {
    // How many pairs took each branch of reading and comparing keys.
    let mut seen = [0_u32; reached::BRANCHES];
    reached::take();
    for seed in 0..RANDOM_PAIRS {
        let mut rng = SplitMix64::new(seed);
        let text = random_text(&mut rng);
        let other = other_text(&mut rng, &text);
        let left = spelled(&mut rng, &text);
        let right = spelled(&mut rng, &other);
        let case = format!("seed {seed}");
        assert_kept(&left, &case);
        assert_kept(&right, &case);
        assert_compare_like_text(&left, &right, &case);
        for (count, taken) in seen.iter_mut().zip(reached::take()) {
            *count += u32::from(taken > 0);
        }
    }
    let keys = &seen[reached::OBJECT_BRANCHES..];
    assert!(
        keys.iter().all(|count| *count > 0),
        "cut, cut in a character, rest equal, rest differs, rest ends, rest skipped: {keys:?}"
    );
}

#[test]
fn keys_written_alike_up_to_a_point_compare_like_their_whole_text() {
    // Long keys that agree up to a random character past their starts, written with
    // the same random escapes as far as they agree: the raw text that both go on with
    // is passed over, and they still compare as their whole texts do.
    let mut skipped = 0;
    for seed in 0..ALIKE_PAIRS {
        let mut rng = SplitMix64::new(seed);
        let mut text = "a".repeat(KEY_START - SPREAD + rng.below(2 * SPREAD + 1));
        let mut other = text.clone();
        for _ in 0..rng.below(2 * MOST_TAILS + 1) {
            let tail = *rng.pick(&TAILS);
            text.push(tail);
            other.push(tail);
        }
        if rng.chance(PERCENT / 2) {
            other.truncate(other.floor_char_boundary(rng.below(other.len() + 1)));
            for _ in 0..rng.below(MOST_TAILS + 1) {
                other.push(*rng.pick(&TAILS));
            }
        }
        let left = spelled(&mut SplitMix64::new(seed), &text);
        let right = spelled(&mut SplitMix64::new(seed), &other);
        reached::take();
        assert_compare_like_text(&left, &right, &format!("seed {seed}"));
        skipped += u32::from(reached::take()[Branch::RestSkipped as usize] > 0);
    }
    assert!(skipped > 0);
}

#[test]
fn a_key_is_cut_at_the_first_character_boundary_past_its_start() {
    // The character after the filler comes as a plain character, as an escape, and as
    // characters of two, three and four bytes, written as they are or escaped, and as
    // U+FFFD from an unpaired surrogate; the filler ends from four bytes before the
    // start of a key to one after it.
    let tails = [
        "b",
        r"\n",
        r"\\",
        r#"\""#,
        "\u{e9}",
        r"\u00e9",
        "\u{4e2d}",
        r"\u4E2D",
        "\u{1F600}",
        r"\ud83d\ude00",
        r"\ud800",
        r"\udfff",
        r"\ud800\ud83d\ude00",
    ];
    for length in KEY_START - 4..=KEY_START + 1 {
        for tail in tails {
            for after in ["", "z"] {
                // Escaped once at the front, and only in the tail.
                let filler = "a".repeat(length);
                let front = format!(r#""\u0061{}{tail}{after}""#, &filler[1..]);
                let back = format!(r#""{filler}{tail}{after}""#);
                let case = format!("{length} {tail} {after}");
                assert_kept(&front, &case);
                assert_kept(&back, &case);
                assert_compare_like_text(&front, &back, &case);
            }
        }
    }
}

#[test]
fn a_key_without_an_escape_is_lent_whole() {
    let json = format!(r#""{}""#, "a".repeat(3 * KEY_START));
    let read = key(&json);
    assert!(read.rest.is_none());
    assert!(read.text.len() == 3 * KEY_START);
    let held = json.as_bytes().as_ptr_range();
    let lent = read.text.as_bytes().as_ptr_range();
    assert!(held.start <= lent.start && lent.end <= held.end);
    // It compares with the same text written with an escape.
    let escaped = format!(r#""{}\u0061""#, "a".repeat(3 * KEY_START - 1));
    assert!(key(&escaped).rest.is_some());
    assert!(key(&json) == key(&escaped));
}

#[test]
fn a_key_of_exactly_its_start_is_not_cut() {
    // The start of a key is one byte more than the 4 KiB of the whole stored text:
    // 4097 bytes, written out here.
    for length in [4096, 4097] {
        let json = format!(r#""\n{}""#, "a".repeat(length - 1));
        assert!(key(&json).rest.is_none(), "{length}");
        assert!(key(&json).text.len() == length, "{length}");
    }
    let json = format!(r#""\n{}""#, "a".repeat(4097));
    assert!(key(&json).rest.is_some());
    assert!(key(&json).text.len() == 4097);
}

#[test]
fn the_rest_of_two_keys_decides_after_their_starts() {
    let start = "a".repeat(KEY_START);
    // Each case: two keys that agree on their starts, and how the first compares.
    let cases = [
        (
            format!(r#""\n{start}b""#),
            format!(r#""\u000a{start}b""#),
            Ordering::Equal,
        ),
        (
            format!(r#""\n{start}b""#),
            format!(r#""\n{start}c""#),
            Ordering::Less,
        ),
        (
            format!(r#""\n{start}c""#),
            format!(r#""\n{start}b""#),
            Ordering::Greater,
        ),
        (
            format!(r#""\n{start}""#),
            format!(r#""\n{start}b""#),
            Ordering::Less,
        ),
        (
            format!(r#""\n{start}bb""#),
            format!(r#""\n{start}b""#),
            Ordering::Greater,
        ),
        // A character of one byte sorts before one of more, an escaped one too.
        (
            format!(r#""\n{start}z""#),
            format!(r#""\n{start}\u00e9""#),
            Ordering::Less,
        ),
        // U+FFFD from an unpaired surrogate is U+FFFD written out.
        (
            format!(r#""\n{start}\ud800""#),
            format!(r#""\n{start}\ufffd""#),
            Ordering::Equal,
        ),
        (
            format!(r#""\n{start}\ud800x""#),
            format!("\"\\n{start}\u{FFFD}x\""),
            Ordering::Equal,
        ),
        // A pair and the character it writes; U+FFFD sorts before U+1F600.
        (
            format!(r#""\n{start}\uD83D\uDE00""#),
            format!("\"\\n{start}\u{1F600}\""),
            Ordering::Equal,
        ),
        (
            format!(r#""\n{start}\ud800""#),
            format!(r#""\n{start}\ud83d\ude00""#),
            Ordering::Less,
        ),
        // Written alike up to the escape of a trailing surrogate or right after the
        // escape of a leading one, whose pair the next escape may be.
        (
            format!(r#""\n{start}\uD83D\uDE00""#),
            format!(r#""\n{start}\uD83D\uDE01""#),
            Ordering::Less,
        ),
        (
            format!(r#""\n{start}\ud800\udc00""#),
            format!("\"\\n{start}\\ud800\u{1F600}\""),
            Ordering::Greater,
        ),
        (
            format!(r#""\n{start}\ud800\u0041""#),
            format!(r#""\n{start}\ud800\udc00""#),
            Ordering::Less,
        ),
        // A key without an escape that is longer than the start of another.
        (
            format!(r#""\n{start}b""#),
            format!(r#""{start}b""#),
            Ordering::Less,
        ),
        (
            format!(r#""a{start}\n""#),
            format!(r#""a{start}""#),
            Ordering::Greater,
        ),
    ];
    for (index, (left, right, order)) in cases.iter().enumerate() {
        let case = format!("case {index}");
        assert_eq!(whole(left).cmp(&whole(right)), *order, "{case}");
        assert_compare_like_text(left, right, &case);
    }
}

#[test]
fn a_key_is_a_name_only_when_it_is_that_whole_name() {
    assert!(key(r#""command""#).is("command"));
    assert!(key(r#""comm\u0061nd""#).is("command"));
    assert!(!key(r#""command\n""#).is("command"));
    assert!(!key(r#""Command""#).is("command"));
    let long = format!(r#""command\n{}""#, "a".repeat(KEY_START));
    assert!(!key(&long).is("command"));
    assert!(!key(&long).is(&whole(&long)[..KEY_START]));
    // Every branch of the comparison counts here too.
    reached::take();
    assert!(key(&long) != key(r#""command""#));
    assert!(reached::take()[Branch::RestEnds as usize] > 0);
}
