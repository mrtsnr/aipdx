use super::{
    TEXT_PREFIX, TEXT_PREVIEW, TOOL_INPUT_PREVIEW, TOOL_RESULT_PREVIEW, cut, preview_limit, take,
};
use crate::dto::session::BlockKind;
use crate::index::schema::TOOL_INPUT_LIMIT;

/// Characters of one to four bytes.
const WIDE: [&str; 4] = ["a", "\u{e9}", "\u{20ac}", "\u{1f600}"];

#[test]
fn each_kind_has_its_preview() {
    let limits = [
        (BlockKind::Text, 8192),
        (BlockKind::Title, 8192),
        (BlockKind::ToolUse, 4096),
        (BlockKind::ToolResult, 2048),
        (BlockKind::Thinking, 0),
        (BlockKind::RedactedThinking, 0),
        (BlockKind::Image, 0),
        (BlockKind::Document, 0),
        (BlockKind::Other, 0),
    ];
    for (kind, limit) in limits {
        assert_eq!(preview_limit(kind), limit, "{kind:?}");
    }
    assert_eq!(TEXT_PREFIX, 8193);
}

#[test]
fn a_stored_tool_input_is_never_cut() {
    const { assert!(TOOL_INPUT_PREVIEW >= TOOL_INPUT_LIMIT) };
    for preview in [TEXT_PREVIEW, TOOL_INPUT_PREVIEW, TOOL_RESULT_PREVIEW] {
        assert!(
            preview < TEXT_PREFIX,
            "a cut of {preview} bytes would not show"
        );
    }
}

#[test]
fn text_within_the_limit_is_whole() {
    for most in [0, 1, 5, 6, 100] {
        let text = "x".repeat(most);
        assert_eq!(cut(text.as_bytes(), most), Some((text.as_str(), false)));
        assert_eq!(cut(text.as_bytes(), most + 1), Some((text.as_str(), false)));
    }
    assert_eq!(cut(b"", 0), Some(("", false)));
}

#[test]
fn text_past_the_limit_is_cut_by_bytes() {
    assert_eq!(cut(b"abcdef", 5), Some(("abcde", true)));
    assert_eq!(cut(b"abcdef", 0), Some(("", true)));
    // Bytes, not characters: five bytes hold two characters of two bytes.
    let text = "\u{e9}\u{e9}\u{e9}";
    assert_eq!(cut(text.as_bytes(), 5), Some(("\u{e9}\u{e9}", true)));
}

#[test]
fn a_cut_inside_a_character_keeps_the_characters_before_it() {
    for wide in WIDE {
        for before in 0..4 {
            let text = format!("{}{wide}z", "a".repeat(before));
            let start = before;
            let end = before + wide.len();
            for most in 0..text.len() {
                let (shown, cut_short) = cut(text.as_bytes(), most).expect("UTF-8");
                let expected = if most < start {
                    &text[..most]
                } else if most < end {
                    &text[..start]
                } else {
                    &text[..most]
                };
                assert_eq!(shown, expected, "{text:?} at {most}");
                assert!(cut_short, "{text:?} at {most}");
            }
        }
    }
}

#[test]
fn a_prefix_cut_anywhere_reads_as_its_text_would() {
    // The query reads only the first bytes of a stored text, which may end inside a
    // character: the cut of the prefix equals the cut of the whole text.
    let text = format!("{}{}", "\u{1f600}".repeat(3), "\u{20ac}".repeat(3));
    for read in 1..=text.len() {
        let prefix = &text.as_bytes()[..read];
        for most in 0..read {
            assert_eq!(
                cut(prefix, most),
                cut(text.as_bytes(), most),
                "{read} read, {most} kept"
            );
        }
    }
}

#[test]
fn bytes_that_are_not_text_are_refused() {
    assert_eq!(cut(b"ab\xffcd", 10), None);
    assert_eq!(cut(b"ab\xffcd", 4), None);
    assert_eq!(cut(b"ab\xffcd", 2), Some(("ab", true)));
    assert_eq!(cut(b"ab\xe9", 3), None);
    // A broken character cut off by the limit is not shown either way.
    assert_eq!(cut(b"ab\xe9zz", 3), Some(("ab", true)));
}

#[test]
fn a_text_counts_the_bytes_that_json_takes_for_it() {
    let mut texts: Vec<String> = (0..=0x7f_u8)
        .map(|byte| char::from(byte).to_string())
        .collect();
    texts.extend(WIDE.iter().map(|wide| wide.repeat(3)));
    texts.push("a\"b\\c\nd\u{1}e\u{7f}f\u{2028}g\u{0}".to_owned());
    for text in &texts {
        let mut room = usize::MAX;
        let json = serde_json::to_string(text).expect("serializes").len() - 2;
        assert_eq!(
            take(text, &mut room),
            (text.as_str(), false, json),
            "{text:?}"
        );
        assert_eq!(room, usize::MAX - json, "{text:?}");
    }
}

#[test]
fn a_text_keeps_the_characters_that_fit_in_the_room() {
    // Text, room; what is kept, whether it is cut, the bytes it takes, the room left.
    let cases = [
        ("abc", 4, "abc", false, 3, 1),
        ("abc", 3, "abc", false, 3, 0),
        ("abc", 2, "ab", true, 2, 0),
        ("\u{1}a", 7, "\u{1}a", false, 7, 0),
        ("\u{1}a", 6, "\u{1}", true, 6, 0),
        ("\u{1}a", 5, "", true, 0, 0),
        ("\"\"", 3, "\"", true, 2, 0),
        ("a\u{20ac}b", 5, "a\u{20ac}b", false, 5, 0),
        ("a\u{20ac}b", 4, "a\u{20ac}", true, 4, 0),
        ("a\u{20ac}b", 3, "a", true, 1, 0),
        ("\u{1f600}", 3, "", true, 0, 0),
        ("a", 0, "", true, 0, 0),
        ("", 0, "", false, 0, 0),
    ];
    for (text, room, kept, cut, bytes, left) in cases {
        let mut at = room;
        assert_eq!(
            take(text, &mut at),
            (kept, cut, bytes),
            "{text:?} in {room}"
        );
        assert_eq!(at, left, "{text:?} in {room}");
    }
}
