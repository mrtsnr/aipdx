//! Keys longer than the stored text, written with escapes: their lines never show,
//! but they still compare, repeat and sort by their whole text. Expected texts come
//! from the tree flattening, or are written out where no tree reads the input.

use super::{MARKER, OTHER_TOOL, assert_other_tool_text, flatten_text, tree_flatten};
use crate::index::schema::KNOWN_TOOLS;
use crate::index::schema::tool_use::read::reached::{self, Branch};
use crate::testutil::random::{SplitMix64, random_input_of_long_keys};

/// Random inputs of long keys held to the tree flattening.
const LONG_KEY_INPUTS: u64 = 100;
/// The branches of the reader that such inputs reach in each hundred of the seeds
/// 0 to 999, not only in the hundred used. Two keys read past their starts that are
/// the same, that differ, or whose shared raw text is passed over are rare in them,
/// so that another hundred seeds can miss one: those branches are reached by hand in
/// `long_keys_read_past_their_start_reach_each_way_they_compare`.
const REACHED_AT_RANDOM: [Branch; 10] = [
    Branch::Full,
    Branch::Dropped,
    Branch::Hidden,
    Branch::ReadAgain,
    Branch::RestOfList,
    Branch::LeftOut,
    Branch::NoText,
    Branch::Cut,
    Branch::CutInCharacter,
    Branch::RestEnds,
];
/// One byte more than the whole stored text holds: a key decoded that far and cut
/// there has a line that never shows.
const PAST_THE_TEXT: usize = 4097;

/// `count` bytes of filler.
fn filler(count: usize) -> String {
    "a".repeat(count)
}

/// Checks the text of `input` for another tool and for a known one against the tree.
fn assert_reads_like_the_tree(input: &str, case: &str) {
    for tool in [OTHER_TOOL, "Bash"] {
        let expected = tree_flatten(tool, input).expect("a tree");
        assert!(flatten_text(tool, input) == expected, "{case}, {tool}");
    }
}

#[test]
fn a_long_key_ends_the_text_where_its_line_would_start() {
    // The key sorts after `a` and before it, and holds an escape at its end, at its
    // start, or in every character.
    let long = filler(PAST_THE_TEXT);
    let after = ("a: ls\n".to_owned() + MARKER, true);
    let before = (MARKER.to_owned(), true);
    let cases = [
        (format!(r"{long}\n"), &after),
        (format!(r"\u0061{long}"), &after),
        ("\\u0061".repeat(PAST_THE_TEXT + 1), &after),
        (format!(r"\n{long}"), &before),
    ];
    for (index, (key, expected)) in cases.iter().enumerate() {
        let input = format!(r#"{{"{key}":"x","a":"ls"}}"#);
        assert_other_tool_text(&input, expected, &format!("case {index}"));
        // A known tool keeps none of it.
        let known = format!(r#"{{"{key}":"x","command":"ls"}}"#);
        assert!(
            flatten_text("Bash", &known) == ("command: ls".to_owned(), false),
            "case {index}"
        );
    }
}

#[test]
fn keys_around_the_start_of_a_key_read_like_the_tree() {
    // A key as long as a line that still fits, and longer, up to one cut a few bytes
    // past its start; its last character is plain or escaped, of one to four bytes.
    let tails = [
        "b",
        r"\n",
        r"\\",
        r"\u00e7",
        "\u{e7}",
        r"\u4e2d",
        "\u{1F600}",
        r"\uD83D\uDE00",
    ];
    for length in 4085..=PAST_THE_TEXT + 4 {
        for tail in tails {
            let key = format!(r"\u0061{}{tail}", filler(length));
            let input = format!(r#"{{"{key}":"v","{key}x":"w","z":{{"a":"y"}}}}"#);
            assert_reads_like_the_tree(&input, &format!("{length} {tail}"));
        }
    }
}

#[test]
fn a_long_key_written_two_ways_is_one_key() {
    // The last value counts, so the line of the first value goes: a number or an empty
    // string leaves no line, and the text after it shows. Written two ways, a key that
    // is cut is still the same key.
    let long = filler(PAST_THE_TEXT + 10);
    let spellings = [
        format!(r"{long}\n"),
        format!(r"{long}\u000a"),
        format!(r"{long}\u000A"),
        format!(r"\u0061{}\n", &long[1..]),
    ];
    for (index, first) in spellings.iter().enumerate() {
        for (other, last) in spellings.iter().enumerate() {
            for value in ["1", r#""""#, "null", r#"{"k":"v"}"#] {
                let input = format!(r#"{{"{first}":"x","{last}":{value},"b":"ls"}}"#);
                let case = format!("{index} {other} {value}");
                assert_reads_like_the_tree(&input, &case);
            }
        }
    }
    // With no tree to hold it to: U+FFFD of an unpaired surrogate is U+FFFD.
    let replaced = format!(r#"{{"{long}\ud800":"x","{long}\ufffd":1,"b":"ls"}}"#);
    assert!(tree_flatten(OTHER_TOOL, &replaced).is_none());
    assert!(flatten_text(OTHER_TOOL, &replaced) == ("b: ls".to_owned(), false));
}

#[test]
fn long_keys_that_differ_past_their_start_keep_their_order() {
    // The lines of objects under long keys show, so the order of the keys shows too;
    // the keys first differ after the bytes decoded of them, in a plain character,
    // an escaped one, a character of four bytes, or by one of them ending.
    let long = filler(PAST_THE_TEXT + 10);
    let pairs = [
        ("b", "c"),
        (r"\u0062", "c"),
        ("z", "\u{e9}"),
        ("\u{FF5E}", r"\ud83d\ude00"),
        ("", "b"),
        ("b", "bb"),
    ];
    let lines = ("p: small\np: large".to_owned(), false);
    for (index, (small, large)) in pairs.iter().enumerate() {
        let small = format!(r#""\n{long}{small}":{{"p":"small"}}"#);
        let large = format!(r#""\n{long}{large}":{{"p":"large"}}"#);
        for input in [
            format!("{{{small},{large}}}"),
            format!("{{{large},{small}}}"),
        ] {
            assert_other_tool_text(&input, &lines, &format!("pair {index}"));
        }
    }
}

#[test]
fn a_long_key_that_repeats_after_keys_were_dropped_reads_like_the_tree() {
    // A long key with lines of its own, then keys that make the reader drop larger
    // ones, then the long key again, written another way: the object is read again.
    let long = filler(PAST_THE_TEXT + 10);
    let keys: Vec<String> = (0..2048_u32)
        .rev()
        .map(|n| format!(r#""k{n:04}":"v""#))
        .collect();
    for (first, again) in [(r"\n", r"\u000a"), (r"\u000a", r"\n")] {
        let input = format!(
            r#"{{"{long}{first}":{{"x":"1"}},{},"{long}{again}":{{"y":"2"}}}}"#,
            keys.join(",")
        );
        reached::take();
        assert_reads_like_the_tree(&input, first);
        let taken = reached::take();
        assert!(taken[Branch::ReadAgain as usize] > 0, "{first}");
        assert!(taken[Branch::RestEqual as usize] > 0, "{first}");
    }
}

#[test]
fn a_repeat_of_a_dropped_long_key_is_passed_over() {
    // The lines of the long keys that start with `b` and `c` each take more than the
    // text, so the larger is dropped; its repeat, written another way, is passed over
    // like any key from it on.
    let long = filler(PAST_THE_TEXT + 10);
    let input =
        format!(r#"{{"a":"ls","b{long}\n":"x","c{long}\n":"y","c{long}\u000a":"z","d":"w"}}"#);
    reached::take();
    assert_other_tool_text(&input, &("a: ls\n".to_owned() + MARKER, true), "repeat");
    let taken = reached::take();
    assert!(taken[Branch::Dropped as usize] > 0);
    assert!(taken[Branch::Hidden as usize] >= 2);
    assert!(taken[Branch::RestEqual as usize] > 0);
}

#[test]
fn long_keys_read_past_their_start_reach_each_way_they_compare() {
    // Long keys that agree on their starts, under objects whose lines show, in both
    // orders, so that their order and whether they are one key show in the text. Each
    // pair is written alike up to where it differs, so the raw text that both go on
    // with is passed over first: up to a plain character, an escape of the same
    // character, and an escape that the shared raw text ends inside of, of a line feed
    // against a backslash, of a character in either case, and of a trailing surrogate
    // after the same leading one.
    let long = filler(PAST_THE_TEXT + 10);
    let skipped_then = |branch| [Branch::RestSkipped, branch];
    let pairs = [
        ("b", "c", skipped_then(Branch::RestDiffers)),
        (r"\n", r"\u000a", skipped_then(Branch::RestEqual)),
        (r"\n", r"\\", skipped_then(Branch::RestDiffers)),
        (r"\u00E9", r"\u00e8", skipped_then(Branch::RestDiffers)),
        (
            r"\ud83d\ude00",
            r"\ud83d\ude01",
            skipped_then(Branch::RestDiffers),
        ),
    ];
    for (index, (first, second, branches)) in pairs.iter().enumerate() {
        let first = format!(r#""\n{long}{first}":{{"p":"1"}}"#);
        let second = format!(r#""\n{long}{second}":{{"p":"2"}}"#);
        for input in [
            format!("{{{first},{second}}}"),
            format!("{{{second},{first}}}"),
        ] {
            reached::take();
            assert_reads_like_the_tree(&input, &format!("pair {index}"));
            let taken = reached::take();
            for branch in branches {
                assert!(taken[*branch as usize] > 0, "pair {index}");
            }
        }
    }
}

#[test]
fn input_of_long_keys_reads_like_the_tree() {
    // How many cases took each branch of the reader, gave input of a known tool, and
    // gave input that no tree reads.
    let mut seen = [0_u32; reached::BRANCHES];
    let (mut known, mut unreadable) = (0_u32, 0_u32);
    reached::take();
    for seed in 0..LONG_KEY_INPUTS {
        let mut rng = SplitMix64::new(seed);
        let (tool, case) = random_input_of_long_keys(&mut rng);
        let expected = tree_flatten(tool, &case.readable);
        assert!(expected.is_some(), "seed {seed}: the parser reads a tree");
        assert!(
            expected == Some(flatten_text(tool, &case.input)),
            "seed {seed}"
        );
        for (count, taken) in seen.iter_mut().zip(reached::take()) {
            *count += u32::from(taken > 0);
        }
        known += u32::from(KNOWN_TOOLS.contains(&tool));
        unreadable += u32::from(tree_flatten(tool, &case.input).is_none());
    }
    assert!(
        REACHED_AT_RANDOM
            .iter()
            .all(|branch| seen[*branch as usize] > 0),
        "full, dropped, hidden, read again, rest of a list, left out, no text, \
         cut, cut in a character, rest equal, rest differs, rest ends, rest skipped: {seen:?}"
    );
    assert!(
        known > 0 && unreadable > 0,
        "known tools, unreadable inputs: {known}, {unreadable}"
    );
}
