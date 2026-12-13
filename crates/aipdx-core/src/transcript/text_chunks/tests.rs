//! Tests of a JSON string read in pieces, held to the parser's lossy reading of the
//! whole string. The fixtures are synthetic.

use std::ops::ControlFlow;

use serde_json::value::RawValue;

use super::{LossyChars, lossy_chars, lossy_chunks};
use crate::testutil::random::{SplitMix64, json_string, random_text};
use crate::transcript::lossy_string;
use crate::transcript::{Block, Record, parse_line, read_list};

/// Random strings held to the lossy reading.
const RANDOM_CASES: u64 = 2000;
/// The size the random texts are made around.
const TEXT_SIZE: usize = 4096;
/// Pieces after which a random case breaks off again.
const BREAKS: usize = 3;

fn parsed(json: &str) -> Box<RawValue> {
    RawValue::from_string(json.to_owned()).expect("JSON")
}

/// The pieces of `raw`, and what [`lossy_chunks`] returned.
fn pieces(raw: &RawValue) -> (Vec<String>, Option<ControlFlow<()>>) {
    let mut pieces = Vec::new();
    let flow = lossy_chunks(raw, |text| {
        pieces.push(text.to_owned());
        ControlFlow::Continue(())
    });
    (pieces, flow)
}

/// The text of `raw` up to and with its piece numbered `last`, when the taker breaks
/// there.
fn broken_after(raw: &RawValue, last: usize) -> (String, Option<ControlFlow<()>>) {
    let mut taken = 0;
    let mut text = String::new();
    let flow = lossy_chunks(raw, |piece| {
        text.push_str(piece);
        taken += 1;
        if taken > last {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    (text, flow)
}

/// The text of `chars`, taken a character at a time and, where there is no escape, in
/// runs of up to `most` bytes.
fn taken(mut chars: LossyChars<'_>, most: usize) -> String {
    let mut text = String::new();
    loop {
        let lent = chars.take_text(most);
        if !lent.is_empty() {
            text.push_str(lent);
        } else if let Some(character) = chars.next() {
            text.push(character);
        } else {
            return text;
        }
    }
}

/// Checks the characters of `json` against the lossy reading of the whole string,
/// one at a time and in runs of up to `most` bytes.
fn assert_chars_read_like_lossy_string(raw: &RawValue, expected: &str, most: usize, case: &str) {
    let chars = lossy_chars(raw).expect("a string");
    assert!(
        chars.as_str() == &raw.get()[1..raw.get().len() - 1],
        "{case}"
    );
    assert!(chars.clone().collect::<String>() == expected, "{case}");
    assert!(taken(chars, most) == expected, "{case}, runs of {most}");
}

/// Checks the pieces and the characters of `json` against the lossy reading of the
/// whole string, and the text up to each break against the start of it. The text is
/// not printed: a failure names its case only.
fn assert_reads_like_lossy_string(json: &str, case: &str, rng: &mut SplitMix64) {
    let raw = parsed(json);
    let expected = lossy_string(&raw).expect("a string");
    let most = rng.below(json.len() + 1);
    assert_chars_read_like_lossy_string(&raw, &expected, most, case);
    let (pieces, flow) = pieces(&raw);
    assert!(flow == Some(ControlFlow::Continue(())), "{case}");
    assert!(pieces.concat() == expected, "{case}");
    if pieces.is_empty() {
        return;
    }
    for _ in 0..BREAKS {
        let last = rng.below(pieces.len());
        let (text, flow) = broken_after(&raw, last);
        assert!(
            flow == Some(ControlFlow::Break(())),
            "{case}, break after {last}"
        );
        assert!(
            text == pieces[..=last].concat(),
            "{case}, break after {last}"
        );
    }
}

#[test]
fn lossy_chunks_read_like_lossy_string() {
    for seed in 0..RANDOM_CASES {
        let mut rng = SplitMix64::new(seed);
        let text = random_text(&mut rng, TEXT_SIZE);
        let json = json_string(&mut rng, &text);
        assert_reads_like_lossy_string(&json, &format!("seed {seed}"), &mut rng);
    }
}

#[test]
fn escapes_of_unpaired_surrogates_read_like_lossy_string() {
    let cases = [
        r#""a\ud800b""#,
        r#""a\udc00b""#,
        r#""\udc00\ud800""#,
        r#""\ud800\ud801\ud802""#,
        r#""\ud800\ud800\udc00""#,
        r#""\ud800\udbff\udfff\udc00""#,
        r#""\udfffabc""#,
        r#""abc\ud83d""#,
        "\"\u{1F600}\\ud83d\u{1F600}\u{FFFD}\"",
        r#""\ud800\n\ud800\\\ud800\u0041""#,
        r#""\u0000\ud800\u0000""#,
        r#""\"\\\/\b\f\n\r\t\ud800\ud83d\ude00""#,
        r#""\uD800""#,
        r#""\uDC00x\uDb7F""#,
        r#""\uDe00\uD83d""#,
        r#""\ud800\"""#,
        r#""""#,
    ];
    let mut rng = SplitMix64::new(0);
    for (index, json) in cases.iter().enumerate() {
        assert_reads_like_lossy_string(json, &format!("case {index}"), &mut rng);
    }
}

#[test]
fn lossy_chunks_lend_the_unescaped_text() {
    let raw = parsed("\"plain \\n text, \u{e9} \\u00e9 \u{1F600} tail\"");
    let held = raw.get().as_bytes().as_ptr_range();
    let mut lent = Vec::new();
    let mut given = 0;
    let flow = lossy_chunks(&raw, |text| {
        let range = text.as_bytes().as_ptr_range();
        if held.start <= range.start && range.end <= held.end {
            lent.push(text.to_owned());
        }
        given += 1;
        ControlFlow::Continue(())
    });
    assert!(flow == Some(ControlFlow::Continue(())));
    // The runs between the escapes are lent; the two escapes are not.
    assert_eq!(lent, ["plain ", " text, \u{e9} ", " \u{1F600} tail"]);
    assert_eq!(given, lent.len() + 2);
    // An empty string has no pieces.
    assert_eq!(
        pieces(&parsed(r#""""#)),
        (Vec::new(), Some(ControlFlow::Continue(())))
    );
}

#[test]
fn text_is_taken_up_to_the_first_character_boundary_past_its_limit() {
    let raw = parsed("\"a\u{e9}\u{1F600}b\\nc\"");
    let mut chars = lossy_chars(&raw).expect("a string");
    assert_eq!(chars.take_text(0), "");
    assert_eq!(chars.take_text(1), "a");
    assert_eq!(chars.take_text(1), "\u{e9}");
    assert_eq!(chars.take_text(2), "\u{1F600}");
    assert_eq!(chars.take_text(usize::MAX), "b");
    assert_eq!(chars.take_text(usize::MAX), "");
    assert_eq!(chars.as_str(), "\\nc");
    assert_eq!(chars.next(), Some('\n'));
    assert_eq!(chars.take_text(usize::MAX), "c");
    assert_eq!(chars.take_text(1), "");
    assert_eq!(chars.next(), None);
}

#[test]
fn only_a_json_string_has_chunks() {
    for json in [
        "0",
        "-1.5e3",
        "{}",
        r#"{"a":"b"}"#,
        "[]",
        r#"["x"]"#,
        "null",
        "true",
    ] {
        assert_eq!(pieces(&parsed(json)), (Vec::new(), None), "{json}");
        assert!(lossy_chars(&parsed(json)).is_none(), "{json}");
    }
    assert_eq!(LossyChars::default().next(), None);
    // A raw value holds no white space around the value.
    let spaced = parsed(" \t\"x\"\n ");
    assert_eq!(spaced.get(), "\"x\"");
    assert_eq!(pieces(&spaced).0.concat(), "x");
}

#[test]
fn each_lone_surrogate_in_a_run_is_one_replacement_character() {
    const R: char = char::REPLACEMENT_CHARACTER;
    let cases = [
        // Two trailing surrogates, a trailing before a leading one, two leading ones.
        (r#""\udc00\udfff""#, format!("{R}{R}")),
        (r#""\udc00\ud800""#, format!("{R}{R}")),
        (r#""\ud800\udbff""#, format!("{R}{R}")),
        // Two trailing surrogates before another escape, and before text.
        (r#""\udc00\udc00\n""#, format!("{R}{R}\n")),
        (r#""\udfff\udc00x""#, format!("{R}{R}x")),
        // Three trailing surrogates.
        (r#""\udc00\udc00\udc00""#, format!("{R}{R}{R}")),
    ];
    for (json, expected) in &cases {
        let raw = parsed(json);
        assert_eq!(pieces(&raw).0.concat(), *expected, "{json}");
        assert_eq!(lossy_string(&raw).as_ref(), Some(expected), "{json}");
        assert_chars_read_like_lossy_string(&raw, expected, 1, json);
    }
}

/// The raw content of the message of a user line; `None` when the line has none.
fn message_content(line: &str) -> Option<Box<RawValue>> {
    match parse_line(line.as_bytes(), 1) {
        Ok(Some(Record::User(user))) => user
            .message
            .and_then(|message| message.content)
            .map(|content| content.expose().to_owned()),
        _ => None,
    }
}

#[test]
fn raw_values_read_from_a_line_hold_no_white_space_around_them() {
    let string = r#"{"type":"user","message":{"content" :  "x"  , "role":"user"}}"#;
    let content = message_content(string).expect("string content");
    assert_eq!(content.get(), r#""x""#);
    assert_eq!(pieces(&content).0.concat(), "x");
    let list =
        r#"{"type":"user","message":{"content":[ {"type":"tool_result","content" :  "y"  } ]}}"#;
    let content = message_content(list).expect("list content");
    let mut results = Vec::new();
    read_list(&content, |item| {
        if let Block::ToolResult(block) = Block::parse(item) {
            results.extend(block.content.map(|content| content.expose().to_owned()));
        }
    });
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].get(), r#""y""#);
    assert_eq!(pieces(&results[0]).0.concat(), "y");
}
