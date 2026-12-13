//! The iteration list of a usage, held to the reading that kept one raw value for
//! each item. The fixtures are synthetic.

use std::collections::BTreeMap;

use serde_json::value::RawValue;

use super::{AssistantLine, Iterations};
use crate::testutil::random::SplitMix64;
use crate::transcript::envelope::{FieldTally, Lenient, from_raw_json, lenient_struct};
use crate::transcript::{Record, parse_line};

/// Random values held to the old reading.
const RANDOM_CASES: u64 = 2000;
/// Most items of a long random list.
const MOST_ITEMS: usize = 32;
/// Most items of a list or an object inside a list.
const MOST_INNER_ITEMS: usize = 4;
/// How far lists and objects inside a random list go down.
const MOST_DEPTH: usize = 3;
/// Most levels of a deeply nested item: more than the parser reads into a type, but
/// an item is skipped, not read into one.
const MOST_LEVELS: usize = 160;
/// Chance that a random value is a list.
const LIST_PERCENT: u64 = 70;
/// Chance that a deeply nested item is a list rather than an object.
const DEEP_LIST_PERCENT: u64 = 50;
/// White space between the parts of a list, and around the value in a line.
const WHITE_SPACE: [&str; 6] = ["", " ", "\n", "\t", "\r\n", "  \n\t "];
const NUMBERS: [&str; 8] = [
    "0",
    "-0",
    "7",
    "-12",
    "3.25",
    "1e5",
    "-2.5E-3",
    "18446744073709551616",
];
/// Strings plain and escaped, with surrogates paired and alone, characters of two to
/// four bytes, and the brackets and commas of a list.
const STRINGS: [&str; 9] = [
    r#""""#,
    r#""a""#,
    r#""\"\\\/\b\f\n\r\t""#,
    r#""\u00e9\ud83d\ude00""#,
    r#""\ud800""#,
    "\"\u{e9}\u{4e2d}\u{1F600}\"",
    r#""]""#,
    r#""[,""#,
    r#"",]""#,
];
const LITERALS: [&str; 3] = ["true", "false", "null"];
const BOOLEANS: [&str; 2] = ["true", "false"];
const KEYS: [&str; 4] = [r#""a""#, r#""type""#, r#""\u0074ype""#, r#""""#];
/// Every kind of value and item that the random cases must make.
const KINDS: [&str; 16] = [
    "empty list",
    "list of one item",
    "list of many items",
    "list with white space",
    "number item",
    "string item",
    "escaped string item",
    "literal item",
    "deeply nested item",
    "object item",
    "list item",
    "object",
    "string",
    "number",
    "null",
    "true or false",
];

/// The reading that this type replaced: one raw value for each item.
pub struct OldIterations(Vec<Box<RawValue>>);

impl Lenient for OldIterations {
    fn from_raw(raw: &RawValue) -> Option<Self> {
        from_raw_json(raw).map(Self)
    }
}

lenient_struct! {
    /// A usage that reads its iteration list the old way.
    pub struct OldUsage ignoring [] {
        /// The iteration list.
        iterations: OldIterations = "iterations",
    }
}

/// What the old reading gives for a usage that holds `value`: the number of items,
/// the tally and whether a line with that usage alone is final.
fn old_reading(value: &str, space: &str) -> (Option<usize>, FieldTally, bool) {
    let usage: OldUsage =
        serde_json::from_str(&format!(r#"{{"iterations":{space}{value}{space}}}"#))
            .expect("a usage");
    let len = usage.iterations.as_ref().map(|list| list.0.len());
    (len, usage.field_tally(), len.is_some_and(|len| len > 0))
}

/// What this type gives for the same: read from a whole assistant line.
fn new_reading(value: &str, space: &str) -> (Option<usize>, FieldTally, bool) {
    let line = assistant_line(value, space);
    let usage = line
        .message
        .as_ref()
        .and_then(|message| message.usage.as_ref());
    let len = usage
        .and_then(|usage| usage.iterations.as_ref())
        .map(Iterations::len);
    (len, line.field_tally(), line.is_final())
}

/// An assistant line whose usage holds `value` alone, with `space` around it.
fn assistant_line(value: &str, space: &str) -> AssistantLine {
    let text = format!(
        r#"{{"type":"assistant","message":{{"usage":{{"iterations":{space}{value}{space}}}}}}}"#
    );
    match parse_line(text.as_bytes(), 1) {
        Ok(Some(Record::Assistant(line))) => *line,
        _ => panic!("an assistant line"),
    }
}

/// The iteration list of the assistant line of [`assistant_line`].
fn iterations_of(value: &str, space: &str) -> Iterations {
    assistant_line(value, space)
        .message
        .and_then(|message| message.usage)
        .and_then(|usage| usage.iterations)
        .expect("an iteration list")
}

fn raw(json: &str) -> Box<RawValue> {
    RawValue::from_string(json.to_owned()).expect("JSON")
}

/// Holds both readings of `value` to each other: alone and in a line.
fn assert_same_reading(value: &str, space: &str, case: &str) {
    let old = OldIterations::from_raw(&raw(value)).map(|list| list.0.len());
    let new = Iterations::from_raw(&raw(value));
    assert_eq!(new.as_ref().map(Iterations::len), old, "length, {case}");
    assert_eq!(
        new.as_ref().map(Iterations::is_empty),
        old.map(|len| len == 0),
        "emptiness, {case}"
    );
    assert_eq!(
        new_reading(value, space),
        old_reading(value, space),
        "line, {case}"
    );
}

/// Random values for an iteration list, which count the kinds they make.
struct RandomValues {
    rng: SplitMix64,
    seen: BTreeMap<&'static str, usize>,
}

impl RandomValues {
    fn see(&mut self, kind: &'static str) {
        *self.seen.entry(kind).or_default() += 1;
    }

    fn space(&mut self) -> &'static str {
        self.rng.pick(&WHITE_SPACE)
    }

    /// A list mostly; else another JSON value.
    fn value(&mut self) -> String {
        if self.rng.chance(LIST_PERCENT) {
            self.top_list()
        } else {
            self.other_value()
        }
    }

    fn top_list(&mut self) -> String {
        let count = match self.rng.below(4) {
            0 => 0,
            1 => 1,
            _ => 2 + self.rng.below(MOST_ITEMS - 1),
        };
        self.see(match count {
            0 => "empty list",
            1 => "list of one item",
            _ => "list of many items",
        });
        let list = self.list(count, MOST_DEPTH);
        if list.contains([' ', '\n', '\t', '\r']) {
            self.see("list with white space");
        }
        list
    }

    fn list(&mut self, count: usize, depth: usize) -> String {
        let mut list = String::from("[");
        list.push_str(self.space());
        for index in 0..count {
            if index > 0 {
                list.push_str(self.space());
                list.push(',');
                list.push_str(self.space());
            }
            let item = self.item(depth);
            list.push_str(&item);
        }
        list.push_str(self.space());
        list.push(']');
        list
    }

    fn item(&mut self, depth: usize) -> String {
        let kinds = if depth == 0 { 4 } else { 6 };
        match self.rng.below(kinds) {
            0 => {
                self.see("number item");
                String::from(*self.rng.pick(&NUMBERS))
            }
            1 => {
                let text = *self.rng.pick(&STRINGS);
                self.see(if text.contains('\\') {
                    "escaped string item"
                } else {
                    "string item"
                });
                text.to_owned()
            }
            2 => {
                self.see("literal item");
                String::from(*self.rng.pick(&LITERALS))
            }
            3 => {
                self.see("deeply nested item");
                self.deep()
            }
            4 => {
                self.see("object item");
                self.object(depth - 1)
            }
            _ => {
                self.see("list item");
                let count = self.rng.below(MOST_INNER_ITEMS + 1);
                self.list(count, depth - 1)
            }
        }
    }

    fn object(&mut self, depth: usize) -> String {
        let mut object = String::from("{");
        for index in 0..self.rng.below(MOST_INNER_ITEMS + 1) {
            if index > 0 {
                object.push(',');
            }
            object.push_str(self.space());
            object.push_str(self.rng.pick(&KEYS));
            object.push(':');
            let item = self.item(depth);
            object.push_str(&item);
        }
        object.push('}');
        object
    }

    /// A list or an object nested up to [`MOST_LEVELS`] deep.
    fn deep(&mut self) -> String {
        let levels = 1 + self.rng.below(MOST_LEVELS);
        if self.rng.chance(DEEP_LIST_PERCENT) {
            format!("{}{}", "[".repeat(levels), "]".repeat(levels))
        } else {
            format!("{}0{}", r#"{"a":"#.repeat(levels), "}".repeat(levels))
        }
    }

    fn other_value(&mut self) -> String {
        match self.rng.below(5) {
            0 => {
                self.see("object");
                self.object(MOST_DEPTH)
            }
            1 => {
                self.see("string");
                String::from(*self.rng.pick(&STRINGS))
            }
            2 => {
                self.see("number");
                String::from(*self.rng.pick(&NUMBERS))
            }
            3 => {
                self.see("null");
                "null".to_owned()
            }
            _ => {
                self.see("true or false");
                String::from(*self.rng.pick(&BOOLEANS))
            }
        }
    }
}

#[test]
fn random_values_read_as_the_old_reading_read_them() {
    let mut values = RandomValues {
        rng: SplitMix64::new(0),
        seen: BTreeMap::new(),
    };
    for seed in 0..RANDOM_CASES {
        values.rng = SplitMix64::new(seed);
        let value = values.value();
        let space = values.space();
        assert_same_reading(&value, space, &format!("seed {seed}"));
    }
    for kind in KINDS {
        assert!(
            values.seen.get(kind).is_some_and(|count| *count > 0),
            "{kind}"
        );
    }
    assert_eq!(values.seen.len(), KINDS.len(), "{:?}", values.seen.keys());
}

#[test]
fn lists_count_their_items_at_the_top_level_only() {
    let cases = [
        ("[]", 0),
        ("[ \n\t ]", 0),
        ("[0]", 1),
        ("[[]]", 1),
        (r#"[{"type":"message","input_tokens":3}]"#, 1),
        (r#"[1,"a",null,true,{},[],{"a":[1,2]},-1.5e3]"#, 8),
        ("[[1,2],[3],[[4,5,6]]]", 3),
        (r#"["]","[,",",","\"]"]"#, 4),
        ("[ 1 ,\n2\t, 3 ]", 3),
    ];
    for (value, len) in cases {
        let list = Iterations::from_raw(&raw(value)).expect("a list");
        assert_eq!((list.len(), list.is_empty()), (len, len == 0), "{value}");
        let tally = FieldTally::default();
        assert_eq!(
            new_reading(value, ""),
            (Some(len), tally, len > 0),
            "{value}"
        );
        assert_same_reading(value, "", value);
    }
    let deep = format!("[{}{},0]", "[".repeat(MOST_LEVELS), "]".repeat(MOST_LEVELS));
    let tally = FieldTally::default();
    assert_eq!(new_reading(&deep, ""), (Some(2), tally, true));
    assert_same_reading(&deep, "", "deeply nested item");
}

#[test]
fn a_value_that_is_no_list_is_left_out_and_counted_unless_it_is_null() {
    let mismatched = FieldTally {
        unknown: 0,
        mismatched: 1,
    };
    for value in [
        "{}",
        r#"{"type":"message"}"#,
        r#""[1]""#,
        r#""""#,
        "0",
        "-2.5",
        "true",
        "false",
    ] {
        assert!(Iterations::from_raw(&raw(value)).is_none(), "{value}");
        assert_eq!(new_reading(value, ""), (None, mismatched, false), "{value}");
        assert_same_reading(value, "", value);
    }
    assert!(Iterations::from_raw(&raw("null")).is_none());
    assert_eq!(
        new_reading("null", " "),
        (None, FieldTally::default(), false)
    );
    assert_same_reading("null", " ", "null");
}

#[test]
fn white_space_around_a_value_never_reaches_the_reading() {
    let mismatched = FieldTally {
        unknown: 0,
        mismatched: 1,
    };
    for space in WHITE_SPACE {
        assert_eq!(raw(&format!("{space}[1, 2]{space}")).get(), "[1, 2]");
        let tally = FieldTally::default();
        assert_eq!(new_reading("[1, 2]", space), (Some(2), tally, true));
        assert_eq!(new_reading("[]", space), (Some(0), tally, false));
        assert_eq!(new_reading("null", space), (None, tally, false));
        assert_eq!(new_reading(r#""[1]""#, space), (None, mismatched, false));
    }
}

#[test]
fn a_list_keeps_nothing_but_the_number_of_its_items() {
    let value = "[ \"\\u00e9\" ,\n\t{\"a\" : [ 1 , 2 ] }\r\n, \"\\ud800\" ]";
    let list = iterations_of(value, " \n ");
    assert_eq!(list.len(), 3);
    assert_eq!(size_of::<Iterations>(), size_of::<usize>());
}

#[test]
fn debug_prints_the_number_of_items_only() {
    let list = iterations_of(r#"[{"note":"secret canary"},{}]"#, "");
    assert_eq!(format!("{list:?}"), "Iterations { len: 2 }");
    assert_eq!(format!("{list:#?}"), "Iterations {\n    len: 2,\n}");
}
