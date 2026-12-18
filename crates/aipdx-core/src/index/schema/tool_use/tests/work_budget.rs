//! The budget of work for the flattening of one input. A reading that runs out of it
//! stops before a key or an item and gives the fields of the input read up to there,
//! as if every object and list open there ended there, and the marker on a line of its
//! own. Inputs that read like ordinary tool input, and objects read again once, stay
//! well within it; objects read again inside objects that are each read again do not.

use std::fmt::Write as _;
use std::thread;

use super::super::read::{Field, Work};
use super::super::{REREAD_LIMIT, fields_within, flatten_tool_input, flatten_within, input_budget};
use super::{MARKER, OTHER_TOOL, raw, tree_flatten};
use crate::index::schema::KNOWN_TOOLS;
use crate::index::schema::tool_use::read::reached::{self, Branch};
use crate::testutil::random::{
    SplitMix64, random_input_of_long_keys, random_input_of_many_keys, random_tool_input,
    random_unreadable_input,
};

/// Random inputs read with a random budget smaller than their work, and random inputs
/// of each kind held to the real budget.
const CUT_INPUTS: u64 = 600;
const BUDGET_INPUTS: u64 = 300;
const LONG_KEY_INPUTS: u64 = 40;

/// The white space of JSON.
const WHITE_SPACE: [char; 4] = [' ', '\t', '\n', '\r'];

/// Units of work that the reader counts, written out here so that a change of them
/// fails the tests: for each byte of a reading, each reading of an object and of a
/// list besides, each key, each key written with an escape besides, each item of a
/// list, each string and each line, and besides each line that the reading again of an
/// object keeps until its end.
const READ: usize = 2;
const OBJECT: usize = 130;
const LIST: usize = 48;
const KEY: usize = 92;
const ESCAPED_KEY: usize = 108;
const ITEM: usize = 3;
const STRING: usize = 28;
const LINE: usize = 94;
const KEPT_LINE: usize = 10;
/// Units for each comparison of two keys, and besides for one that sorts the keys of
/// an object read again.
const COMPARE: usize = 10;
const SORT: usize = 14;
/// Units for each byte read to compare the rest of two long keys, of either key.
const REST_BYTE: usize = 8;
/// Bytes of a key written with an escape that are decoded: the rest of a longer key is
/// read again from the input only to compare it.
const DECODED_KEY: usize = 4097;
/// Units for each byte of an input, and besides, that its flattening may take.
const PER_BYTE: usize = 80;
const PER_INPUT: usize = 1024;

/// The share of the budget, in tenths, that the inputs that read like ordinary tool
/// input and objects read again once may take at most: a tenth stays spare.
const MOST_TENTHS: usize = 9;

/// Characters of the keys that the shapes number, in the order of their bytes.
const KEY_DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
/// Characters of a numbered key: enough for every key of an object of a mebibyte.
const KEY_LENGTH: usize = 3;
/// A string whose line takes more than the whole text by itself.
const LONG: usize = 5000;
/// Bytes of an object read again inside one read again.
const SMALL_OBJECT: usize = 64 * 1024;

/// The work of reading `input` for `tool` with no bound.
fn work_of(tool: &str, input: &str) -> Work {
    let work = Work::new(usize::MAX);
    fields_within(tool, input, &work);
    work
}

/// The work that the reading of `input` for `tool` takes with no bound.
fn spent(tool: &str, input: &str) -> usize {
    work_of(tool, input).spent()
}

/// `input` up to `end`, as JSON text: white space and a comma at the end left out, and
/// every object and list open there closed.
fn closed(input: &str, end: usize) -> String {
    let mut text = input[..end].trim_end_matches(WHITE_SPACE).to_owned();
    if text.ends_with(',') {
        text.pop();
    }
    let open = still_open(&text);
    text.extend(open.iter().rev());
    text
}

/// What closes each object and list that is open at the end of the JSON text `text`,
/// the outermost first.
fn still_open(text: &str) -> Vec<char> {
    let bytes = text.as_bytes();
    let mut open = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                at += 1;
                while bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
            }
            b'{' => open.push('}'),
            b'[' => open.push(']'),
            b'}' | b']' => {
                open.pop();
            }
            _ => {}
        }
        at += 1;
    }
    open
}

/// What a cut reading of random inputs reached: where it stopped, and whether one did
/// not stop below the work of its input.
#[derive(Default)]
struct CutCounts {
    in_object: u32,
    in_list: u32,
    in_known_tool: u32,
    in_edits: u32,
    not_stopped: u32,
    read_again: u32,
}

impl CutCounts {
    /// Reads `input` for `tool` with a random budget below its work and checks that the
    /// fields are those of the input read up to where the reading stopped.
    fn check(&mut self, rng: &mut SplitMix64, tool: &str, input: &str, case: &str) {
        let whole = work_of(tool, input);
        assert!(!whole.stopped(), "{case}");
        let budget = rng.below(whole.spent());
        let work = Work::new(budget);
        let fields = fields_within(tool, input, &work);
        let Some(stop) = work.stop_in(input) else {
            self.not_stopped += 1;
            assert_eq!(
                fields,
                fields_within(tool, input, &Work::new(usize::MAX)),
                "{case}"
            );
            return;
        };
        self.count_stop(tool, &input[..stop]);
        let prefix = closed(input, stop);
        let unbounded = Work::new(usize::MAX);
        let mut expected = fields_within(tool, &prefix, &unbounded);
        assert!(!unbounded.stopped(), "{case}");
        expected.push(Field::left_out());
        assert_eq!(fields, expected, "{case}: budget {budget}, read {prefix:?}");
        let flat = flatten_within(tool, input, budget);
        assert!(flat.truncated, "{case}");
        if let Some(tree) = tree_flatten(tool, &prefix) {
            let read = flatten_within(tool, &prefix, usize::MAX);
            assert_eq!(
                (read.text.into_inner(), read.truncated),
                tree,
                "{case}: {prefix:?}"
            );
        }
    }

    /// Counts the kind of the innermost object or list open at the end of `read`.
    fn count_stop(&mut self, tool: &str, read: &str) {
        let known = KNOWN_TOOLS.contains(&tool);
        match still_open(read).last() {
            Some('}') if known => self.in_known_tool += 1,
            Some(_) if known => self.in_edits += 1,
            Some('}') => self.in_object += 1,
            _ => self.in_list += 1,
        }
    }
}

#[test]
fn a_reading_out_of_budget_gives_the_fields_of_the_input_read_up_to_its_stop() {
    let mut counts = CutCounts::default();
    reached::take();
    for seed in 0..CUT_INPUTS {
        let mut rng = SplitMix64::new(seed);
        let (tool, input) = random_tool_input(&mut rng);
        counts.check(&mut rng, tool, &input, &format!("seed {seed}"));
        counts.check(&mut rng, OTHER_TOOL, &input, &format!("seed {seed} other"));
        let many = random_input_of_many_keys(&mut rng);
        counts.check(
            &mut rng,
            OTHER_TOOL,
            &many,
            &format!("seed {seed} many keys"),
        );
        let unreadable = random_unreadable_input(&mut rng).input;
        let tool = *rng.pick(&KNOWN_TOOLS);
        counts.check(
            &mut rng,
            tool,
            &unreadable,
            &format!("seed {seed} unreadable"),
        );
    }
    for seed in 0..LONG_KEY_INPUTS {
        let mut rng = SplitMix64::new(seed);
        let (tool, case) = random_input_of_long_keys(&mut rng);
        counts.check(
            &mut rng,
            tool,
            &case.input,
            &format!("seed {seed} long keys"),
        );
        counts.check(
            &mut rng,
            OTHER_TOOL,
            &case.input,
            &format!("seed {seed} long keys"),
        );
    }
    counts.read_again = reached::take()[Branch::ReadAgain as usize];
    for (count, kind) in [
        (counts.in_object, "in an object"),
        (counts.in_list, "in a list"),
        (
            counts.in_known_tool,
            "in the input or an edit of a known tool",
        ),
        (counts.in_edits, "in a list of edits"),
        (counts.not_stopped, "not stopped below the work"),
        (counts.read_again, "objects read again"),
    ] {
        assert!(count > 0, "no reading stopped {kind}");
    }
}

/// The texts that `input` gives for `tool` as the budget grows from nothing to the
/// whole work of the input, each once, in that order.
fn texts_by_budget(tool: &str, input: &str) -> Vec<(String, bool)> {
    let mut texts: Vec<(String, bool)> = Vec::new();
    for budget in 0..=spent(tool, input) {
        let flat = flatten_within(tool, input, budget);
        let text = (flat.text.into_inner(), flat.truncated);
        if texts.last() != Some(&text) {
            texts.push(text);
        }
    }
    texts
}

fn texts(expected: &[(&str, bool)]) -> Vec<(String, bool)> {
    expected
        .iter()
        .map(|(text, truncated)| ((*text).to_owned(), *truncated))
        .collect()
}

#[test]
fn a_key_that_repeats_after_the_stop_keeps_its_earlier_value() {
    assert_eq!(
        texts_by_budget(OTHER_TOOL, r#"{"a":"old","b":"x","a":"new"}"#),
        texts(&[
            (MARKER, true),
            ("a: old\n\\\u{2026}", true),
            ("a: old\nb: x\n\\\u{2026}", true),
            ("a: new\nb: x", false),
        ])
    );
    assert_eq!(
        texts_by_budget(OTHER_TOOL, r#"{"a":["x","y"],"a":"z"}"#),
        texts(&[
            (MARKER, true),
            ("a: x\n\\\u{2026}", true),
            ("a: x\na: y\n\\\u{2026}", true),
            ("a: z", false),
        ])
    );
    assert_eq!(
        texts_by_budget(
            "Bash",
            r#"{"command":"old","description":"d","command":"new"}"#
        ),
        texts(&[
            (MARKER, true),
            ("command: old\n\\\u{2026}", true),
            ("command: old\ndescription: d\n\\\u{2026}", true),
            ("command: new\ndescription: d", false),
        ])
    );
    assert_eq!(
        texts_by_budget(
            "MultiEdit",
            r#"{"edits":[{"old_string":"a","new_string":"b"},{"old_string":"c"}]}"#
        ),
        texts(&[
            (MARKER, true),
            ("old_string: a\n\\\u{2026}", true),
            ("old_string: a\nnew_string: b\n\\\u{2026}", true),
            ("old_string: a\nnew_string: b\nold_string: c", false),
        ])
    );
}

#[test]
fn the_marker_shows_only_when_a_key_or_an_item_was_left_unread() {
    for seed in 0..BUDGET_INPUTS {
        let mut rng = SplitMix64::new(seed);
        let (tool, input) = random_tool_input(&mut rng);
        let whole = flatten_within(tool, &input, usize::MAX);
        // The last count of work follows the last look at the budget.
        let last = flatten_within(tool, &input, spent(tool, &input) - 1);
        assert_eq!(last, whole, "seed {seed}");
        let first = flatten_within(tool, &input, 0);
        // Only the reading of an object with a key counts more than its bytes and the
        // reading of the object.
        let has_key = spent(tool, &input) > READ * input.len() + OBJECT;
        assert_eq!(first.truncated, has_key, "seed {seed}");
        assert_eq!(
            first.text.expose().as_str(),
            if has_key { MARKER } else { "" },
            "seed {seed}"
        );
    }
}

#[test]
fn the_work_counts_each_reading_key_item_and_line() {
    let cases: [(&str, &str, usize); 8] = [
        (OTHER_TOOL, "{}", READ * 2 + OBJECT),
        (OTHER_TOOL, r#"{"a":0}"#, READ * 7 + OBJECT + KEY),
        (OTHER_TOOL, r#"{"a":""}"#, READ * 8 + OBJECT + KEY + STRING),
        (
            OTHER_TOOL,
            r#"{"a":"v"}"#,
            READ * 9 + OBJECT + KEY + STRING + LINE,
        ),
        (
            OTHER_TOOL,
            r#"{"a":["v","w"]}"#,
            READ * (15 + 9) + OBJECT + LIST + KEY + 2 * (ITEM + STRING + LINE),
        ),
        (
            OTHER_TOOL,
            r#"{"a\n":"v"}"#,
            READ * 11 + OBJECT + KEY + ESCAPED_KEY + STRING + LINE,
        ),
        (
            "Bash",
            r#"{"command":"ls"}"#,
            READ * 16 + OBJECT + KEY + STRING + LINE,
        ),
        (
            "MultiEdit",
            r#"{"edits":[{"old_string":"o"}]}"#,
            READ * (30 + 20 + 18) + 2 * OBJECT + LIST + 2 * KEY + ITEM + STRING + LINE,
        ),
    ];
    for (tool, input, expected) in cases {
        assert_eq!(spent(tool, input), expected, "{input}");
    }
    // Two keys are compared at least once to be put in order.
    let two = r#"{"b":"v","a":"w"}"#;
    let compared = spent(OTHER_TOOL, two) - (READ * two.len() + OBJECT + 2 * (KEY + STRING + LINE));
    assert!(
        compared >= COMPARE && compared.is_multiple_of(COMPARE),
        "{compared}"
    );
    // Read again at once, after a long key and a key that it drops: one string more in
    // the list counts in both readings, and the second keeps its line to the end.
    let read_again = |count: usize| {
        let input = format!(
            r#"{{"!":"{}","~~~":{},"!":"y"}}"#,
            "x".repeat(LONG),
            strings(count)
        );
        spent(OTHER_TOOL, &input)
    };
    let item = r#","v""#.len();
    assert_eq!(
        read_again(2) - read_again(1),
        2 * (READ * 2 * item + ITEM + STRING + LINE) + KEPT_LINE
    );
    assert_eq!(input_budget(1000), PER_BYTE * 1000 + PER_INPUT);
}

#[test]
fn a_reading_goes_on_while_the_work_is_within_the_budget() {
    let input = r#"{"a":"v"}"#;
    // The work counted when the reader looks at the budget before the only key.
    let at_the_look = READ * input.len() + OBJECT;
    let within = flatten_within(OTHER_TOOL, input, at_the_look);
    assert_eq!(
        (within.text.into_inner(), within.truncated),
        ("a: v".to_owned(), false)
    );
    let past = flatten_within(OTHER_TOOL, input, at_the_look - 1);
    assert_eq!(
        (past.text.into_inner(), past.truncated),
        (MARKER.to_owned(), true)
    );
}

#[test]
fn an_object_read_again_counts_its_bytes_again() {
    let head = format!(r#"{{"a":"{}","z":"x""#, "x".repeat(LONG));
    let once = format!(r#"{head},"b":"y"}}"#);
    let again = format!(r#"{head},"a":"y"}}"#);
    assert_eq!(once.len(), again.len());
    reached::take();
    let twice = spent(OTHER_TOOL, &again);
    assert_eq!(reached::take()[Branch::ReadAgain as usize], 1);
    assert!(
        twice >= spent(OTHER_TOOL, &once) + READ * again.len(),
        "{twice} {}",
        spent(OTHER_TOOL, &once)
    );
}

#[test]
fn a_key_passed_over_counts_its_work() {
    // The long value of `a` fills the text, so `b` is dropped and every key from it
    // on is passed over.
    let head = format!(r#"{{"a":"{}","b":"x","c":"y""#, "x".repeat(LONG));
    let more = r#","d":"z""#;
    reached::take();
    let added =
        spent(OTHER_TOOL, &format!("{head}{more}}}")) - spent(OTHER_TOOL, &format!("{head}}}"));
    assert_eq!(reached::take()[Branch::Hidden as usize], 3);
    assert!(added >= READ * more.len() + KEY, "{added}");
}

/// The number of comparisons that sorting `keys` takes.
fn comparisons_to_sort(mut keys: Vec<String>) -> usize {
    let mut count = 0;
    keys.sort_by(|left, right| {
        count += 1;
        left.cmp(right)
    });
    count
}

#[test]
fn sorting_the_keys_of_an_object_read_again_counts_each_comparison() {
    // Read again at once: the first reading reads the first three keys alone.
    let head = [
        ("!", "x".repeat(LONG)),
        ("~~~", "x".to_owned()),
        ("!", "y".to_owned()),
    ];
    let count = 300;
    let mut mixed: Vec<usize> = (0..count).collect();
    let mut rng = SplitMix64::new(1);
    for index in (1..count).rev() {
        mixed.swap(index, rng.below(index + 1));
    }
    let [rising, mixed] = [(0..count).collect(), mixed].map(|numbers: Vec<usize>| {
        let mut keys: Vec<String> = head.iter().map(|(key, _)| (*key).to_owned()).collect();
        keys.extend(numbers.iter().map(|&number| numbered_key(number)));
        let mut json = String::from("{");
        for (key, value) in &head {
            write!(json, r#""{key}":"{value}","#).expect("a string");
        }
        for number in numbers {
            write!(json, r#""{}":"v","#, numbered_key(number)).expect("a string");
        }
        json.pop();
        json.push('}');
        (spent(OTHER_TOOL, &json), comparisons_to_sort(keys))
    });
    assert_eq!(
        mixed.0 - rising.0,
        (mixed.1 - rising.1) * (COMPARE + SORT),
        "{mixed:?} {rising:?}"
    );
}

#[test]
fn an_object_read_again_inside_one_read_again_stops_while_it_is_read_again() {
    let inner = read_again_at_the_end(SMALL_OBJECT, true, &strings(8));
    let head = format!(r#"{{"m":{inner},"a":"{}""#, "x".repeat(LONG));
    let outer = format!(r#"{head},"a":"y"}}"#);
    // The work counted when the reader looks at the key that repeats: that of the
    // object without it, the bytes of the key besides.
    let at_the_look =
        spent(OTHER_TOOL, &format!("{head}}}")) + READ * (outer.len() - head.len() - 1);
    // The outer object is then read again to its end, but the inner one, read again
    // inside it, stops.
    let work = Work::new(at_the_look);
    fields_within(OTHER_TOOL, &outer, &work);
    let start = r#"{"m":"#.len();
    let stop = work.stop_in(&outer).expect("a stop");
    assert!(start < stop && stop < start + inner.len(), "{stop}");
}

#[test]
fn comparing_the_rest_of_two_long_keys_counts_the_bytes_read() {
    let start = "k".repeat(5000);
    let rest = 100_000;
    let same = format!(
        r#"{{"{start}{}\n":"x","{start}{}\u000a":"y"}}"#,
        "r".repeat(rest),
        "r".repeat(rest)
    );
    // The keys differ in their first byte, which their decoded start holds.
    let differ = format!(
        r#"{{"{start}{}\n":"x","s{}{}\u000a":"y"}}"#,
        "r".repeat(rest),
        &start[1..],
        "r".repeat(rest)
    );
    assert_eq!(same.len(), differ.len());
    let read_through = spent(OTHER_TOOL, &same);
    let read_little = spent(OTHER_TOOL, &differ);
    // Each key is decoded up to its first `DECODED_KEY` bytes; the rest of both, up to
    // the end of their escapes, is read to compare them, once.
    let rest_read = 2 * (start.len() + rest) + r"\n\u000a".len() - 2 * DECODED_KEY;
    assert_eq!(
        read_through - read_little,
        REST_BYTE * rest_read,
        "{read_through} {read_little}"
    );
}

/// A key numbered `number`, of [`KEY_LENGTH`] characters, the keys in the order of
/// their numbers.
fn numbered_key(number: usize) -> String {
    let mut key = vec![0; KEY_LENGTH];
    let mut rest = number;
    for byte in key.iter_mut().rev() {
        *byte = KEY_DIGITS[rest % KEY_DIGITS.len()];
        rest /= KEY_DIGITS.len();
    }
    assert_eq!(rest, 0, "a key of {KEY_LENGTH} characters");
    String::from_utf8(key).expect("ASCII")
}

/// An object of exactly `bytes` bytes: numbered keys, each with `value`, falling or
/// rising, then the smallest key again, which reads the object again, then white space.
fn read_again_at_the_end(bytes: usize, falling: bool, value: &str) -> String {
    let item = format!(r#""{}":{value},"#, numbered_key(0)).len();
    let count = (bytes - 64) / item;
    let mut json = String::from("{");
    for index in 0..count {
        let number = if falling { count - 1 - index } else { index };
        write!(json, r#""{}":{value},"#, numbered_key(number)).expect("a string");
    }
    write!(json, r#""{}":"y""#, numbered_key(0)).expect("a string");
    padded(json, bytes)
}

/// A long key and a key after it that is dropped, then the long key again, which
/// reads the object again; then `item` for each number, up to `bytes` bytes.
fn read_again_at_the_start(bytes: usize, item: &dyn Fn(usize) -> String) -> String {
    let mut json = format!(r#"{{"a":"{}","z":"x","a":"y""#, "x".repeat(LONG));
    for number in 0.. {
        let next = item(number);
        if json.len() + next.len() + 2 > bytes {
            break;
        }
        json.push(',');
        json.push_str(&next);
    }
    padded(json, bytes)
}

/// `json` with white space up to `bytes` bytes and the closing brace.
fn padded(mut json: String, bytes: usize) -> String {
    json.push_str(&" ".repeat(bytes - json.len() - 1));
    json.push('}');
    json
}

/// A long key, a key after it that is dropped, then long keys that share their first
/// bytes past the whole text and are written three ways, then the long key again,
/// which reads the object again; `bytes` bytes.
fn long_keys_read_again(bytes: usize) -> String {
    let start = "q".repeat(4097);
    let mut json = format!(r#"{{"a":"{}","b":"y""#, "x".repeat(LONG));
    for number in 0.. {
        let rest = match number % 3 {
            0 => "\\/".repeat(2000),
            1 => "\\u002f".repeat(2000),
            _ => "/".repeat(2000),
        };
        let key = format!(r#","c{start}{rest}{number:08}":"v""#);
        if json.len() + key.len() + 16 > bytes {
            break;
        }
        json.push_str(&key);
    }
    json.push_str(r#","a":0"#);
    padded(json, bytes)
}

/// A list of `count` one-byte strings.
fn strings(count: usize) -> String {
    format!("[{}]", vec![r#""v""#; count].join(","))
}

/// Records as a tool might take them, `bytes` bytes or a little more.
fn records(bytes: usize) -> String {
    let mut json = String::from(r#"{"query":"find","records":["#);
    for number in 0.. {
        if json.len() >= bytes {
            break;
        }
        if number > 0 {
            json.push(',');
        }
        write!(
            json,
            r#"{{"id":"r{number}","title":"Record {number}","body":"{}","tags":["a","b"],"score":{number},"meta":{{"author":{{"name":"A {number}"}},"flags":[true,null]}}}}"#,
            "lorem ipsum ".repeat(8)
        )
        .expect("a string");
    }
    json.push_str("]}");
    json
}

/// Inputs that read like the input of ordinary tools, of `bytes` bytes or a little
/// more: the tool and the input.
fn ordinary_inputs(bytes: usize) -> Vec<(&'static str, String)> {
    let mut deep = records(bytes);
    for level in 0..6 {
        deep = format!(r#"{{"level{level}":{deep},"note":"n"}}"#);
    }
    let wide: Vec<String> = (0..bytes / 24)
        .map(|number| format!(r#""key{number:08}":"value {number}""#))
        .collect();
    let paths: Vec<String> = (0..bytes / 80)
        .map(|number| {
            format!(
                r#""/home/u/project/src/m{}/file{number:07}.rs":{{"lines":{number}}}"#,
                number % 100
            )
        })
        .collect();
    let edit = format!(r#"{{"old_string":"{}","new_string":"n"}}"#, "o".repeat(200));
    vec![
        (OTHER_TOOL, records(bytes)),
        (OTHER_TOOL, deep),
        (OTHER_TOOL, format!("{{{}}}", wide.join(","))),
        (OTHER_TOOL, format!("{{{}}}", paths.join(","))),
        (
            OTHER_TOOL,
            format!(r#"{{"a":"ls","k":[{}]}}"#, vec!["0"; bytes / 2].join(",")),
        ),
        (
            OTHER_TOOL,
            format!(r#"{{"a":"ls","k":{}}}"#, strings(bytes / 4)),
        ),
        (
            "Write",
            format!(r#"{{"file_path":"/x","content":"{}"}}"#, "c".repeat(bytes)),
        ),
        ("Bash", format!(r#"{{"command":"{}"}}"#, "c".repeat(bytes))),
        (
            "MultiEdit",
            format!(
                r#"{{"file_path":"/f","edits":[{}]}}"#,
                vec![edit; bytes / 240].join(",")
            ),
        ),
    ]
}

/// Checks that `input` is read within a tenth less than its budget.
fn assert_well_within(tool: &str, input: &str, case: &str) {
    let work = Work::new(input_budget(input.len()));
    fields_within(tool, input, &work);
    assert!(!work.stopped(), "{case}");
    assert!(
        work.spent() * 10 <= input_budget(input.len()) * MOST_TENTHS,
        "{case}: {} of {}",
        work.spent(),
        input_budget(input.len())
    );
}

#[test]
fn ordinary_and_random_input_stays_within_the_budget() {
    for (tool, input) in ordinary_inputs(REREAD_LIMIT) {
        assert_well_within(tool, &input, &format!("{tool} {}", &input[..20]));
    }
    for seed in 0..BUDGET_INPUTS {
        let mut rng = SplitMix64::new(seed);
        let (tool, input) = random_tool_input(&mut rng);
        assert_well_within(tool, &input, &format!("seed {seed}"));
        assert_well_within(OTHER_TOOL, &input, &format!("seed {seed} other"));
        let many = random_input_of_many_keys(&mut rng);
        assert_well_within(OTHER_TOOL, &many, &format!("seed {seed} many keys"));
        let unreadable = random_unreadable_input(&mut rng).input;
        let tool = *rng.pick(&KNOWN_TOOLS);
        assert_well_within(tool, &unreadable, &format!("seed {seed} unreadable known"));
        assert_well_within(OTHER_TOOL, &unreadable, &format!("seed {seed} unreadable"));
    }
    for seed in 0..LONG_KEY_INPUTS {
        let mut rng = SplitMix64::new(seed);
        let (tool, case) = random_input_of_long_keys(&mut rng);
        assert_well_within(tool, &case.input, &format!("seed {seed} long keys"));
        assert_well_within(OTHER_TOOL, &case.input, &format!("seed {seed} long keys"));
    }
}

/// `levels` objects, each around the next and read again, around `bottom`.
fn nested_read_again(levels: usize, bottom: String) -> String {
    let long = "x".repeat(LONG);
    let mut json = bottom;
    for _ in 0..levels {
        json = format!(r#"{{"m":{json},"a":"{long}","a":"y"}}"#);
    }
    json
}

/// Inputs that objects read again inside objects that are each read again make take
/// more work than their budget.
fn nested_inputs() -> Vec<(&'static str, String)> {
    let bytes = 64 * 1024;
    vec![
        (
            "falling keys",
            nested_read_again(6, read_again_at_the_end(bytes, true, r#""v""#)),
        ),
        (
            "keys with strings",
            nested_read_again(3, read_again_at_the_end(bytes, true, &strings(8))),
        ),
        (
            "long keys",
            nested_read_again(6, long_keys_read_again(bytes)),
        ),
        (
            "escaped keys",
            nested_read_again(
                6,
                read_again_at_the_start(bytes, &|number| format!(r#""k{number:07}\n":"v""#)),
            ),
        ),
    ]
}

#[test]
fn objects_read_again_inside_objects_read_again_are_cut() {
    for (case, input) in nested_inputs() {
        let work = Work::new(input_budget(input.len()));
        fields_within(OTHER_TOOL, &input, &work);
        assert!(work.stopped(), "{case}");
        let flat = flatten_tool_input(OTHER_TOOL, &raw(&input));
        assert!(flat.truncated, "{case}");
        assert!(flat.text.expose().ends_with(MARKER), "{case}");
        assert!(
            work.spent() <= 2 * input_budget(input.len()),
            "{case}: past the budget by less than the budget"
        );
    }
}

#[test]
fn the_same_input_stops_at_the_same_place() {
    let mut inputs: Vec<(&str, String)> = nested_inputs()
        .into_iter()
        .map(|(_, input)| (OTHER_TOOL, input))
        .collect();
    for seed in 0..4 {
        let mut rng = SplitMix64::new(seed);
        inputs.push(random_tool_input(&mut rng));
    }
    let outcome = |tool: &str, input: &str| {
        let budget = input_budget(input.len()) / 7;
        let work = Work::new(budget);
        let fields = format!("{:?}", fields_within(tool, input, &work));
        (work.spent(), work.stop_in(input), fields)
    };
    let first: Vec<_> = inputs
        .iter()
        .map(|(tool, input)| outcome(tool, input))
        .collect();
    assert!(first.iter().any(|(_, stop, _)| stop.is_some()));
    let again: Vec<Vec<_>> = thread::scope(|scope| {
        let runs: Vec<_> = (0..4)
            .map(|_| {
                scope.spawn(|| {
                    inputs
                        .iter()
                        .rev()
                        .map(|(tool, input)| outcome(tool, input))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        runs.into_iter()
            .map(|run| run.join().expect("a run"))
            .collect()
    });
    for run in again {
        assert!(run.into_iter().rev().eq(first.iter().cloned()));
    }
}

#[test]
fn each_input_has_a_budget_of_its_own() {
    let costly = nested_inputs().swap_remove(0).1;
    let ordinary = read_again_at_the_end(64 * 1024, true, &strings(100));
    let alone = flatten_tool_input(OTHER_TOOL, &raw(&ordinary));
    assert_eq!(alone, flatten_within(OTHER_TOOL, &ordinary, usize::MAX));
    for _ in 0..2 {
        assert!(flatten_tool_input(OTHER_TOOL, &raw(&costly)).truncated);
        assert_eq!(flatten_tool_input(OTHER_TOOL, &raw(&ordinary)), alone);
    }
}
