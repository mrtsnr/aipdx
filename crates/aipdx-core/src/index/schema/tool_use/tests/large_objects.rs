//! Objects around the size up to which an object is read again when a kept key repeats
//! after a larger key was dropped. Up to that size the text is that of the tree
//! flattening; past it the text holds the lines before those of the dropped keys and
//! ends with the marker on a line of its own.

use super::{MARKER, OTHER_TOOL, flatten_text, tree_flatten};
use crate::index::schema::tool_use::read::reached::{self, Branch};

/// The most bytes of an object that is read again, written out: 1 MiB.
const READ_AGAIN_BYTES: usize = 1 << 20;
/// A string whose line takes more than the whole text by itself.
const LONG: usize = 5000;

/// `head`, a key `c` whose string fills the object up to `size` bytes, then `tail`.
fn sized(head: &str, tail: &str, size: usize) -> String {
    let frame = head.len() + r#","c":"""#.len() + tail.len() + 1;
    let input = format!(r#"{head},"c":"{}"{tail}}}"#, "f".repeat(size - frame));
    assert!(input.len() == size, "{size}");
    input
}

/// `b` is dropped once the long `a` follows it; `a` then repeats, before `c` and
/// `command`, which sort after `b` and are passed over.
fn repeat_after_a_drop(size: usize) -> String {
    let head = format!(
        r#"{{"b":"y","a":"{}","a":"z","command":"ls""#,
        "x".repeat(LONG)
    );
    sized(&head, "", size)
}

/// Two long strings, so the larger key `b` is dropped; `a` repeats last, with a number,
/// which takes its line away.
fn repeat_at_the_end(size: usize) -> String {
    let head = format!(
        r#"{{"command":"ls","a":"{}","b":"{}""#,
        "x".repeat(LONG),
        "w".repeat(LONG)
    );
    sized(&head, r#","a":0"#, size)
}

/// Keys that repeat but are not read again: `b` after it was dropped, and `a` before
/// any key was, followed by a string that fills the text or by white space after a
/// number, which leaves the text whole.
fn repeats_without_reading_again(size: usize) -> [String; 3] {
    let dropped = format!(r#"{{"b":"y","a":"{}","b":"v""#, "x".repeat(LONG));
    let mut spaced = r#"{"a":"1","a":"2","c":0"#.to_owned();
    spaced.push_str(&" ".repeat(size - spaced.len() - 1));
    spaced.push('}');
    [
        sized(&dropped, "", size),
        sized(r#"{"a":"1","a":"2""#, "", size),
        spaced,
    ]
}

/// The text of `input` for another tool, and whether the reader read an object again.
fn text_and_reading_again(input: &str) -> ((String, bool), bool) {
    reached::take();
    let text = flatten_text(OTHER_TOOL, input);
    (text, reached::take()[Branch::ReadAgain as usize] > 0)
}

#[test]
fn an_object_up_to_the_size_limit_is_read_again_and_a_larger_one_is_not() {
    let sizes = [READ_AGAIN_BYTES - 1, READ_AGAIN_BYTES, READ_AGAIN_BYTES + 1];
    for size in sizes {
        let larger = size > READ_AGAIN_BYTES;
        let cases = [
            (repeat_after_a_drop(size), "a: z\n".to_owned() + MARKER),
            (repeat_at_the_end(size), MARKER.to_owned()),
        ];
        for (index, (input, cut)) in cases.iter().enumerate() {
            let tree = tree_flatten(OTHER_TOOL, input).expect("a tree");
            let (text, again) = text_and_reading_again(input);
            if larger {
                assert!(text == (cut.clone(), true), "{size} case {index}");
            } else {
                assert!(text == tree, "{size} case {index}");
            }
            assert!(again != larger, "{size} case {index}");
            // A known tool keeps its own fields alone, and reads no object again.
            let known = tree_flatten("Bash", input).expect("a tree");
            assert!(known == ("command: ls".to_owned(), false));
            assert!(flatten_text("Bash", input) == known, "{size} case {index}");
        }
        for (index, input) in repeats_without_reading_again(size).iter().enumerate() {
            let tree = tree_flatten(OTHER_TOOL, input).expect("a tree");
            assert!(
                text_and_reading_again(input) == (tree, false),
                "{size} case {index}"
            );
        }
    }
}

#[test]
fn the_text_of_a_larger_object_keeps_what_comes_before_its_dropped_keys() {
    // 6000 bytes leave 954 for the string of `c`.
    let small = repeat_after_a_drop(6000);
    let large = repeat_after_a_drop(READ_AGAIN_BYTES + 1);
    let small_lines = format!("a: z\nb: y\nc: {}\ncommand: ls", "f".repeat(954));
    let cases = [
        // The lines left out end the text wherever the object lies.
        (format!(r#"{{"i":{large},"z":"w"}}"#), "a: z".to_owned()),
        (
            format!(r#"{{"k":[{{"o":{large}}},"x"],"z":"w"}}"#),
            "a: z".to_owned(),
        ),
        (
            format!(r#"{{"p":{small},"q":{large},"r":"w"}}"#),
            format!("{small_lines}\na: z"),
        ),
        (
            format!(r#"{{"p":{large},"q":{small},"r":"w"}}"#),
            "a: z".to_owned(),
        ),
    ];
    for (index, (input, lines)) in cases.iter().enumerate() {
        let expected = (format!("{lines}\n{MARKER}"), true);
        assert!(
            tree_flatten(OTHER_TOOL, input) != Some(expected.clone()),
            "case {index}: the tree"
        );
        assert!(flatten_text(OTHER_TOOL, input) == expected, "case {index}");
    }
    // An object read again inside a larger one that is not, a larger object with a
    // repeated key that does not ask for that, lines before a larger object that fill
    // the text, and lines of a larger object that fill it before those left out: each
    // as the tree has it.
    let filled = repeat_after_a_drop(100_000);
    let not_again = &repeats_without_reading_again(READ_AGAIN_BYTES + 1)[0];
    let full_before = format!(r#"{{"a":"{}","z":"x","a":"y""#, "x".repeat(LONG));
    let cases = [
        (
            format!(r#"{{"i":{small},"z":"{}"}}"#, "s".repeat(READ_AGAIN_BYTES)),
            true,
        ),
        (format!(r#"{{"i":{not_again},"z":"w"}}"#), false),
        (format!(r#"{{"p":{filled},"q":{large}}}"#), true),
        (sized(&full_before, "", READ_AGAIN_BYTES + 1), false),
    ];
    for (index, (input, again)) in cases.iter().enumerate() {
        let tree = tree_flatten(OTHER_TOOL, input).expect("a tree");
        assert!(tree.1, "case {index}: the tree cuts the text");
        assert!(
            text_and_reading_again(input) == (tree, *again),
            "case {index}"
        );
    }
}
