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

/// `head`, then white space up to `size` bytes, then the closing brace.
fn spaced(head: &str, size: usize) -> String {
    let mut input = head.to_owned();
    input.push_str(&" ".repeat(size - head.len() - 1));
    input.push('}');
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
    [
        sized(&dropped, "", size),
        sized(r#"{"a":"1","a":"2""#, "", size),
        spaced(r#"{"a":"1","a":"2","c":0"#, size),
    ]
}

/// The text of `input` for another tool, and whether the reader read an object again.
fn text_and_reading_again(input: &str) -> ((String, bool), bool) {
    reached::take();
    let text = flatten_text(OTHER_TOOL, input);
    (text, reached::take()[Branch::ReadAgain as usize] > 0)
}

/// An object one byte past the size limit: `b`, dropped once the long `a` follows it,
/// then `rest`, then a key `c` that fills the object and sorts after `b`.
fn past_a_drop(rest: &str) -> String {
    let head = format!(r#"{{"b":"y","a":"{}"{rest}"#, "x".repeat(LONG));
    sized(&head, "", READ_AGAIN_BYTES + 1)
}

/// The text of `lines`, then the marker on a line of its own, cut.
fn cut_after(lines: &str) -> (String, bool) {
    if lines.is_empty() {
        return (MARKER.to_owned(), true);
    }
    (format!("{lines}\n{MARKER}"), true)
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

#[test]
fn keys_after_a_repeat_in_a_larger_object_leave_its_text_cut() {
    // `a` repeats after `b` was dropped; a key after the repeat that sorts below `b`
    // adds its lines, and those of `b` and `c` are still left out.
    let long = "x".repeat(LONG);
    let size = READ_AGAIN_BYTES + 1;
    let after_drop = past_a_drop(r#","a":"z","0":"q""#);
    let cases = [
        (after_drop.clone(), "0: q\na: z"),
        // Repeated twice after the drop, and twice before it as well.
        (past_a_drop(r#","a":"m","a":"z","0":"q""#), "0: q\na: z"),
        (
            sized(
                &format!(r#"{{"a":"1","a":"2","b":"y","a":"{long}","a":"m","a":"z","0":"q""#),
                "",
                size,
            ),
            "0: q\na: z",
        ),
        // The dropped key comes after the long one, and the key after the repeat sorts
        // between the two.
        (
            spaced(&format!(r#"{{"a":"{long}","z":"x","a":"y","m":"q""#), size),
            "a: y\nm: q",
        ),
        // A number, an object, and two keys after the repeat; a list as its last value.
        (past_a_drop(r#","a":"z","0":1"#), "a: z"),
        (past_a_drop(r#","a":"z","0":{"o":"q"}"#), "o: q\na: z"),
        (
            past_a_drop(r#","a":["z","z"],"0":"q","1":"r""#),
            "0: q\n1: r\na: z\na: z",
        ),
        // Inside an object, and inside an object in a list: nothing after it is written.
        (format!(r#"{{"i":{after_drop},"z":"w"}}"#), "0: q\na: z"),
        (
            format!(r#"{{"k":[{{"o":{after_drop}}},"x"],"z":"w"}}"#),
            "0: q\na: z",
        ),
    ];
    for (index, (input, lines)) in cases.iter().enumerate() {
        let expected = cut_after(lines);
        assert!(
            tree_flatten(OTHER_TOOL, input) != Some(expected.clone()),
            "case {index}: the tree"
        );
        assert!(flatten_text(OTHER_TOOL, input) == expected, "case {index}");
    }
}

#[test]
fn a_key_that_repeats_after_holding_a_larger_object_leaves_the_keys_after_it() {
    // The larger object under `k` keeps the line of `0`, `n` letters `o`, and `a: z`,
    // which take `n` + 7 bytes, and leaves out the rest. Up to 4096 bytes they take no
    // more than the whole text, so `z` is not dropped, and `k` repeating with a small
    // value is no repeat after a drop: the text is that of the tree.
    let inner = |n: usize| {
        let head = format!(
            r#"{{"b":"y","0":"{}","a":"{}","a":"z""#,
            "o".repeat(n),
            "x".repeat(LONG)
        );
        sized(&head, "", READ_AGAIN_BYTES + 1)
    };
    let replaced = |n: usize, last: &str| format!(r#"{{"k":{},"z":"w","k":{last}}}"#, inner(n));
    let whole = [
        (replaced(4086, r#""small""#), "k: small\nz: w"),
        (replaced(4087, r#""small""#), "k: small\nz: w"),
        (replaced(4088, r#""small""#), "k: small\nz: w"),
        (replaced(4089, r#""small""#), "k: small\nz: w"),
        // `z` first, the larger object one object or one list deeper, and a number as
        // the last value of `k`.
        (
            format!(r#"{{"z":"w","k":{},"k":"small"}}"#, inner(4086)),
            "k: small\nz: w",
        ),
        (
            format!(r#"{{"k":{{"j":{}}},"z":"w","k":"small"}}"#, inner(4087)),
            "k: small\nz: w",
        ),
        (
            format!(r#"{{"k":[{}],"z":"w","k":"small"}}"#, inner(4088)),
            "k: small\nz: w",
        ),
        (replaced(4089, "0"), "z: w"),
    ];
    for (index, (input, text)) in whole.iter().enumerate() {
        assert!(
            flatten_text(OTHER_TOOL, input) == ((*text).to_owned(), false),
            "case {index}"
        );
    }
    // With one byte more they take more than the whole text, so `z` is dropped, and `k`
    // repeating after that leaves out every line after its own.
    let cut = [
        (replaced(4090, r#""small""#), "k: small"),
        (replaced(4090, "0"), ""),
    ];
    for (index, (input, lines)) in cut.iter().enumerate() {
        assert!(
            flatten_text(OTHER_TOOL, input) == cut_after(lines),
            "cut case {index}"
        );
    }
}

#[test]
fn a_larger_object_is_marked_cut_even_when_no_line_is_left_out() {
    // `a` repeats after `b` was dropped, so the lines after those of `a` are left out
    // and the text is marked as cut, also when `b` and every key after it end with a
    // value that gives no line and nothing follows the object: the tree then has the
    // same lines and no cut.
    let long = "x".repeat(LONG);
    let size = READ_AGAIN_BYTES + 1;
    let no_line = |rest: &str| spaced(&format!(r#"{{"b":"y","a":"{long}","a":"z"{rest}"#), size);
    let last = no_line(r#","b":0"#);
    let cases = [
        (last.clone(), "a: z"),
        (no_line(r#","b":"""#), "a: z"),
        (no_line(r#","b":null"#), "a: z"),
        (no_line(r#","b":[1],"c":{}"#), "a: z"),
        (
            spaced(&format!(r#"{{"b":"y","a":"{long}","b":0,"a":"z""#), size),
            "a: z",
        ),
        (format!(r#"{{"0":"w","i":{last}}}"#), "0: w\na: z"),
    ];
    for (index, (input, lines)) in cases.iter().enumerate() {
        assert!(
            tree_flatten(OTHER_TOOL, input) == Some(((*lines).to_owned(), false)),
            "case {index}: the tree"
        );
        assert!(
            flatten_text(OTHER_TOOL, input) == cut_after(lines),
            "case {index}"
        );
    }
}
