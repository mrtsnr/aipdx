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

/// The escape of the code unit of the four hex digits `digits`.
fn unit(digits: &str) -> String {
    format!("\\u{digits}")
}

/// The bytes of the raw bodies of `left` and `right` that `skip_shared` passes over,
/// after checking that it passes over the same text in both, and that what is left of
/// each reads as the rest of its whole text.
fn skipped(left: &str, right: &str, case: &str) -> usize {
    let (left, right) = (parsed(left), parsed(right));
    let mut left_chars = lossy_chars(&left).expect("a string");
    let mut right_chars = lossy_chars(&right).expect("a string");
    let before = left_chars.as_str().len();
    let any = left_chars.skip_shared(&mut right_chars);
    let skip = before - left_chars.as_str().len();
    assert_eq!(any, skip > 0, "{case}");
    let left_rest: String = left_chars.collect();
    let right_rest: String = right_chars.collect();
    let left_text = lossy_string(&left).expect("a string");
    let right_text = lossy_string(&right).expect("a string");
    assert!(left_text.ends_with(&left_rest), "{case}: left rest");
    assert!(right_text.ends_with(&right_rest), "{case}: right rest");
    assert!(
        left_text[..left_text.len() - left_rest.len()]
            == right_text[..right_text.len() - right_rest.len()],
        "{case}: skipped text"
    );
    skip
}

#[test]
fn shared_raw_text_is_skipped_up_to_where_it_reads_alike() {
    let (lead, other_lead) = (unit("d83d"), unit("d800"));
    // Each case: two raw strings and the bytes of their bodies skipped.
    let cases = [
        // Plain text up to a character of two bytes that differs in its last byte.
        ("\"ab\u{e9}\"".to_owned(), "\"ab\u{e8}\"".to_owned(), 2),
        // An escape that differs in its last digit is not skipped.
        (
            format!("\"ab{}\"", unit("00e9")),
            format!("\"ab{}\"", unit("00e8")),
            2,
        ),
        // Nor a pair that differs in the escape of its trailing surrogate.
        (
            format!("\"{lead}{}x\"", unit("de00")),
            format!("\"{lead}{}x\"", unit("de01")),
            0,
        ),
        // Nor a leading surrogate whose next escape differs: it may be its pair.
        (
            format!("\"{other_lead}{}\"", unit("0041")),
            format!("\"{other_lead}{}\"", unit("dc00")),
            0,
        ),
        // Nor one that ends the shared text: what follows decides its pair.
        (
            format!("\"{other_lead}{}\"", unit("dc00")),
            format!("\"{other_lead}\u{1F600}\""),
            0,
        ),
        // A leading surrogate that a character follows has no pair: it is skipped.
        (
            format!("\"{other_lead}z1\""),
            format!("\"{other_lead}z2\""),
            7,
        ),
        // A leading surrogate at the end of both is not skipped.
        (format!("\"{other_lead}\""), format!("\"{other_lead}\""), 0),
        // Escaped backslashes are skipped; a backslash that differs in its escape is
        // not.
        (r#""a\\b1""#.to_owned(), r#""a\\b2""#.to_owned(), 4),
        (r#""x\\y""#.to_owned(), r#""x\"y""#.to_owned(), 1),
        (r#""x\\\\\ny""#.to_owned(), r#""x\\\\\nz""#.to_owned(), 7),
        // A whole string, and none.
        (
            format!("\"ab{}c\"", unit("0041")),
            format!("\"ab{}c\"", unit("0041")),
            9,
        ),
        (r#""a""#.to_owned(), r#""b""#.to_owned(), 0),
        (r#""""#.to_owned(), r#""a""#.to_owned(), 0),
    ];
    for (index, (left, right, skip)) in cases.iter().enumerate() {
        let case = format!("case {index}");
        assert_eq!(skipped(left, right, &case), *skip, "{case}");
        assert_eq!(skipped(right, left, &case), *skip, "{case}");
    }
}

#[test]
fn strings_written_alike_up_to_a_point_skip_only_what_reads_alike() {
    // Two texts that agree up to a random character, written with the same random
    // escapes as far as they agree, or the same text written two ways.
    let mut skipped_any = 0;
    for seed in 0..RANDOM_CASES / 4 {
        let mut rng = SplitMix64::new(seed);
        let text = random_text(&mut rng, TEXT_SIZE);
        let cut = text.floor_char_boundary(rng.below(text.len() + 1));
        let other = match rng.below(3) {
            0 => text.clone(),
            1 => format!("{}{}", &text[..cut], random_text(&mut rng, TEXT_SIZE)),
            _ => text[..cut].to_owned(),
        };
        let left = json_string(&mut SplitMix64::new(seed), &text);
        let right_seed = seed + u64::from(rng.below(2) == 1);
        let right = json_string(&mut SplitMix64::new(right_seed), &other);
        let skip = skipped(&left, &right, &format!("seed {seed}"));
        skipped_any += u32::from(skip > 0);
    }
    assert!(skipped_any > 0);
}
