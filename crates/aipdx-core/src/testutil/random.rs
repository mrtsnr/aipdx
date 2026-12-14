//! Seeded random cases for tests that hold new code to the code it replaced. The
//! generator has no dependency, and a seed always gives the same case, so a failure
//! names its seed and can be run again.

use std::fmt::Write as _;
use std::ops::{Range, RangeInclusive};

use crate::index::schema::{
    EDIT_FIELD_LIMIT, EDIT_FIELDS, EDIT_LIST_FIELD, KNOWN_TOOLS, NESTING_LIMIT, TOOL_INPUT_LIMIT,
};

/// Added to the state at each step.
const GOLDEN_GAMMA: u64 = 0x9E37_79B9_7F4A_7C15;
/// The multipliers and shifts of the output mix.
const MIX_FIRST: u64 = 0xBF58_476D_1CE4_E5B9;
const MIX_SECOND: u64 = 0x94D0_49BB_1331_11EB;
const SHIFT_FIRST: u32 = 30;
const SHIFT_SECOND: u32 = 27;
const SHIFT_LAST: u32 = 31;
/// The whole of a chance.
const PERCENT: u64 = 100;

/// Pieces of text that try the reminder rules: words, characters of two, three and
/// four bytes, angle brackets, and the tags whole, cut short and in another case.
const TEXT_PIECES: [&str; 14] = [
    "word",
    " ",
    "\u{e9}",
    "\u{4e2d}",
    "\u{1F600}",
    "\n",
    "<",
    ">",
    "<system-reminder>",
    "</system-reminder>",
    "<system-rem",
    "</system-remi",
    "<SYSTEM-REMINDER>",
    "<<system-reminder>",
];
/// Most pieces of a short text.
const SHORT_PIECES: usize = 40;
/// Chance that a text is long: around the limit instead of short.
const LONG_PERCENT: u64 = 20;
/// How far before the limit a long text may start its random tail.
const LONG_SPREAD: usize = 32;
/// A character of four bytes, put right at the limit in some long texts.
const WIDE: &str = "\u{1F600}";
/// Most places a text is split at.
const MOST_SPLITS: usize = 8;
/// Escapes that write no character of the text as it is: surrogates alone, in a pair,
/// cut off by another escape or by a character, and the escapes of one character.
const ODD_ESCAPES: [&str; 16] = [
    "\\ud800",
    "\\udc00",
    "\\uDBFF",
    "\\uDFFF",
    "\\ud800\\ud83d\\ude00",
    "\\ud800\\n",
    "\\ud800x",
    "\\uD83D\\uDE00",
    "\\ufffd",
    "\\/",
    "\\b",
    "\\f",
    "\\r",
    "\\t",
    "\\\"",
    "\\\\",
];
/// The characters with an escape of their own, and that escape.
const SHORT_ESCAPES: [(char, &str); 7] = [
    ('"', "\\\""),
    ('\\', "\\\\"),
    ('\n', "\\n"),
    ('\r', "\\r"),
    ('\t', "\\t"),
    ('\u{8}', "\\b"),
    ('\u{c}', "\\f"),
];
/// Items of a tool result list that are no text block with text, or that a text block
/// reads in a way of its own: text missing, of another type or given twice, a type
/// given twice, escaped or not a string, a key that no string holds, other blocks and
/// values that are no block.
pub(crate) const ODD_ITEMS: [&str; 24] = [
    r#"{"type":"text","text":null}"#,
    r#"{"type":"text","text":5}"#,
    r#"{"type":"text"}"#,
    r#"{"type":"text","text":"first","text":null}"#,
    r#"{"type":"text","text":null,"text":"last"}"#,
    r#"{"type":"text","text":"first","text":"last"}"#,
    r#"{"type":"text","text":"text","text":["x"]}"#,
    r#"{"type":"image","type":"text","text":"typed twice"}"#,
    r#"{"type":"text","type":"image","text":"typed twice"}"#,
    r#"{"type":"\u0074ext","text":"escaped type"}"#,
    r#"{"type":"text","t\u0065xt":"escaped key"}"#,
    r#"{"type":"text","\ud800":1,"text":"unpaired key"}"#,
    r#"{"type":"text\ud800","text":"unpaired type"}"#,
    r#"{"type":5,"text":"number type"}"#,
    r#"{"text":"no type"}"#,
    r#"{"type":"tool_reference","text":"other type"}"#,
    r#"{"type":"image","source":{"type":"base64","data":"x"}}"#,
    r#"{"type":"text","text":"","citations":[]}"#,
    r#""bare string""#,
    "7",
    "null",
    "[]",
    "{}",
    r#"[{"type":"text","text":"nested"}]"#,
];
/// Chance that an item is an odd one.
const ODD_ITEM_PERCENT: u64 = 40;
/// Most items of a random list.
const MOST_ITEMS: usize = 12;
/// Chance that an odd escape goes before a character.
const ODD_PERCENT: u64 = 5;
/// Chance that a character is written as its code units though it need not be.
const UNIT_PERCENT: u64 = 30;
/// Most code units of a character.
const MOST_UNITS: usize = 2;
/// The tool that random tool input goes to when it goes to no known one.
const OTHER_TOOL: &str = "mcp__x__y";
/// Chance that random tool input is no object.
const NOT_OBJECT_PERCENT: u64 = 5;
/// Most objects and arrays around a value of random tool input, beyond the input.
const MOST_INPUT_DEPTH: usize = 12;
/// Most keys of an object and items of an array of random tool input.
const MOST_ENTRIES: usize = 6;
/// Chance that the input object is wide, and how many keys it then has.
const WIDE_PERCENT: u64 = 5;
const WIDE_ENTRIES: RangeInclusive<usize> = 300..=1000;
/// For input of many keys: the chance that the input object is wide, the chance that
/// a key of it is numbered, and how many numbers there are, so that some repeat.
const MANY_KEYS_WIDE_PERCENT: u64 = 40;
const NUMBERED_PERCENT: u64 = 60;
const NUMBERED_KEYS: usize = 1500;
/// Marks a key that repeats in an object deeper than the nesting limit, which a
/// number then follows to make the key differ from the others.
const DEEP_REPEAT: char = '#';
/// Keys of random tool input: the fields that a known tool keeps, its list of edits,
/// keys close to the name of a field, which a known tool keeps none of: the name and a
/// letter, a control character or a line feed, the name cut short or in another case;
/// and others: empty, with a colon or a line feed, of two and four bytes, with brackets
/// and a comma, with a quote and a backslash before a bracket, and ending with a
/// backslash.
const INPUT_KEYS: [&str; 27] = [
    "command",
    "commands",
    "command\u{0}",
    "file_path\n",
    "comman",
    "Command",
    "description",
    "file_path",
    "path",
    "pattern",
    "url",
    "prompt",
    "old_string",
    "new_string",
    "edits",
    "timeout",
    "a",
    "b",
    "",
    "k:",
    "k\n",
    "\u{e9}",
    "\u{1F600}",
    "{[",
    "]},",
    "\\\"}",
    "k\\",
];
/// Keys of an edit in a list of edits: mostly its two fields.
const EDIT_ENTRY_KEYS: [&str; 6] = [
    "old_string",
    "new_string",
    "old_string",
    "new_string",
    "replace_all",
    "command",
];
/// Chance that the value of an `edits` key is a list of edits.
const EDIT_LIST_PERCENT: u64 = 70;
/// Chance that an item of a list of edits is an object of edit fields.
const EDIT_PERCENT: u64 = 70;
/// Chance that a list of edits is long, and how many items it then has.
const LONG_LIST_PERCENT: u64 = 5;
const LONG_LIST: RangeInclusive<usize> = 200..=600;
/// Chance that a list of edits starts full, and how many edits it then starts with:
/// edits of one field that ends around the limit of an edit field, more of them than
/// the whole text holds.
const FULL_LIST_PERCENT: u64 = 20;
const FULL_LIST: RangeInclusive<usize> = 5..=6;
/// Kinds of value: two of strings, numbers, literals, objects and arrays; leaves
/// take the first four, and values past the budget numbers and literals only.
const VALUE_KINDS: usize = 6;
const LEAF_KINDS: usize = 4;
const SCALAR_KINDS: Range<usize> = 2..4;
/// Bytes of random tool input after which every value is a number or a literal.
const INPUT_BUDGET: usize = 16 * 1024;
/// Numbers that a 64-bit float holds.
const NUMBERS: [&str; 6] = ["0", "-1", "1.5", "2e10", "-0.0", "1E+2"];
const LITERALS: [&str; 3] = ["true", "false", "null"];
/// Characters of strings of random tool input: letters, characters of two, three
/// and four bytes, white space, a control character, a colon, a backslash, a quote,
/// a line separator, the ellipsis of the cut marker, an angle bracket, and the
/// brackets and the comma of JSON, which a string holds as text.
const INPUT_CHARACTERS: [char; 20] = [
    'a',
    'z',
    ' ',
    '\u{e9}',
    '\u{4e2d}',
    '\u{1F600}',
    '\n',
    '\t',
    '\u{1}',
    ':',
    '\\',
    '"',
    '\u{2028}',
    '\u{2026}',
    '<',
    '{',
    '}',
    '[',
    ']',
    ',',
];
/// Chance that a string of random tool input is empty, and that one is long.
const EMPTY_PERCENT: u64 = 10;
const LONG_TEXT_PERCENT: u64 = 12;
/// Characters of a short string.
const SHORT_TEXT: RangeInclusive<usize> = 1..=20;
/// Bytes around which a long string ends: the limit of an edit field, the limit of
/// the whole text, and past it.
const LONG_LENGTHS: [usize; 3] = [1024, 4096, 5000];
/// How far a long string may end from its length.
const LONG_TEXT_SPREAD: usize = 6;
/// The character that most of a long string is made of, and how often.
const FILLER: char = 'a';
const FILLER_PERCENT: u64 = 85;
/// Chance that a string is written with escapes in random forms.
const ESCAPED_PERCENT: u64 = 30;
/// Chance that a value or a character of an escaped string of random tool input is
/// one that a JSON tree cannot hold, when there are such.
const UNREADABLE_PERCENT: u64 = 4;
/// Numbers past the range of a 64-bit float.
const OUT_OF_RANGE: [&str; 3] = ["1e400", "-1e400", "1E999"];
/// Nesting past the parser's recursion limit of 128.
const PAST_THE_PARSER: RangeInclusive<usize> = 129..=300;
/// A number that a JSON tree holds in place of such a number.
const READABLE_NUMBER: &str = "0";
/// Nesting deeper than the nesting limit, but within the parser's, that a JSON tree
/// holds in place of nesting past the parser's limit.
const READABLE_DEPTH: usize = 20;
/// Escapes of unpaired surrogates, leading and trailing, in either case.
const UNPAIRED: [&str; 4] = ["\\ud800", "\\udc00", "\\uDBFF", "\\uDFFF"];
/// The escape that a JSON tree holds in place of one: U+FFFD.
const READABLE_UNPAIRED: &str = "\\ufffd";
/// For input of long keys: the chance that a key is long, the lengths of the filler
/// it starts with, around one byte past the whole text and longer, and the characters
/// that may follow the filler: of one to four bytes, U+FFFD, and ones that JSON
/// escapes. Few lengths and characters, so that long keys often repeat and share long
/// starts.
const LONG_KEY_PERCENT: u64 = 3;
const LONG_KEY_LENGTHS: [usize; 6] = [
    TOOL_INPUT_LIMIT - 2,
    TOOL_INPUT_LIMIT - 1,
    TOOL_INPUT_LIMIT,
    TOOL_INPUT_LIMIT + 1,
    6000,
    8192,
];
const LONG_KEY_TAILS: [char; 8] = [
    'b',
    '\u{e9}',
    '\u{4e2d}',
    '\u{1F600}',
    char::REPLACEMENT_CHARACTER,
    '"',
    '\\',
    '\n',
];
const MOST_LONG_KEY_TAILS: usize = 2;
/// Chance that a long key is one written before in the same input, and the bytes of
/// input of long keys after which every value is a number or a literal.
const LONG_KEY_REPEAT_PERCENT: u64 = 50;
const LONG_KEY_BUDGET: usize = 64 * 1024;
/// Chance that U+FFFD in an escaped string of input of long keys is written as an
/// escape of an unpaired surrogate.
const UNPAIRED_REPLACEMENT_PERCENT: u64 = 50;
/// White space put between tokens, and how often.
const WHITE_SPACE: [&str; 4] = [" ", "\n", "\t", "\r"];
const SPACE_PERCENT: u64 = 10;

/// The SplitMix64 generator.
pub(crate) struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    pub(crate) const fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    pub(crate) const fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(GOLDEN_GAMMA);
        let mut mixed = self.state;
        mixed = (mixed ^ (mixed >> SHIFT_FIRST)).wrapping_mul(MIX_FIRST);
        mixed = (mixed ^ (mixed >> SHIFT_SECOND)).wrapping_mul(MIX_SECOND);
        mixed ^ (mixed >> SHIFT_LAST)
    }

    /// A number below `bound`, which is not 0.
    pub(crate) fn below(&mut self, bound: usize) -> usize {
        let bound = u64::try_from(bound).expect("a bound that fits");
        usize::try_from(self.next_u64() % bound).expect("a number below the bound")
    }

    pub(crate) fn pick<'a, T>(&mut self, items: &'a [T]) -> &'a T {
        &items[self.below(items.len())]
    }

    /// True `percent` times in a hundred.
    pub(crate) const fn chance(&mut self, percent: u64) -> bool {
        self.next_u64() % PERCENT < percent
    }
}

/// A text of reminder pieces: mostly short; else random pieces, filler up to about
/// `limit` bytes and more random pieces, where a character of four bytes may fall on
/// the limit.
pub(crate) fn random_text(rng: &mut SplitMix64, limit: usize) -> String {
    let mut text = String::new();
    if rng.chance(LONG_PERCENT) {
        push_pieces(rng, &mut text);
        let filler = limit - rng.below(LONG_SPREAD) - text.len();
        text.push_str(&"a".repeat(filler));
        if rng.chance(PERCENT / 2) {
            text.push_str(WIDE);
        }
    }
    push_pieces(rng, &mut text);
    text
}

/// `text` split at up to [`MOST_SPLITS`] random character boundaries.
pub(crate) fn random_pieces<'a>(rng: &mut SplitMix64, text: &'a str) -> Vec<&'a str> {
    let mut cuts: Vec<usize> = (0..rng.below(MOST_SPLITS + 1))
        .map(|_| text.floor_char_boundary(rng.below(text.len() + 1)))
        .collect();
    cuts.push(text.len());
    cuts.sort_unstable();
    let mut start = 0;
    cuts.into_iter()
        .map(|end| {
            let piece = &text[start..end];
            start = end;
            piece
        })
        .collect()
}

/// Adds up to [`SHORT_PIECES`] random pieces to `text`.
fn push_pieces(rng: &mut SplitMix64, text: &mut String) {
    for _ in 0..rng.below(SHORT_PIECES) {
        text.push_str(rng.pick(&TEXT_PIECES));
    }
}

/// A JSON string, quotes included, of `text` with odd escapes put in at random. Each
/// character is written as it is or as its code units, in hex digits of either case;
/// one that must be escaped is written as its short escape, if it has one, or as its
/// code units.
pub(crate) fn json_string(rng: &mut SplitMix64, text: &str) -> String {
    let mut json = String::from("\"");
    for character in text.chars() {
        if rng.chance(ODD_PERCENT) {
            json.push_str(rng.pick(&ODD_ESCAPES));
        }
        push_character(rng, &mut json, character);
    }
    json.push('"');
    json
}

/// Writes `character` into a JSON string as it is, as its short escape or as its code
/// units, at random among the forms that JSON allows for it.
pub(crate) fn push_character(rng: &mut SplitMix64, json: &mut String, character: char) {
    let must_escape = character < ' ' || matches!(character, '"' | '\\');
    let short = SHORT_ESCAPES
        .iter()
        .find(|(escaped, _)| *escaped == character)
        .filter(|_| rng.chance(PERCENT / 2));
    if let Some((_, escape)) = short {
        json.push_str(escape);
    } else if must_escape || rng.chance(UNIT_PERCENT) {
        push_units(rng, json, character);
    } else {
        json.push(character);
    }
}

/// Writes `character` as the escapes of its UTF-16 code units.
fn push_units(rng: &mut SplitMix64, json: &mut String, character: char) {
    let upper = rng.chance(PERCENT / 2);
    let mut units = [0; MOST_UNITS];
    for unit in character.encode_utf16(&mut units) {
        if upper {
            write!(json, "\\u{unit:04X}").expect("a string takes any text");
        } else {
            write!(json, "\\u{unit:04x}").expect("a string takes any text");
        }
    }
}

/// A tool result list of up to [`MOST_ITEMS`] items of [`random_item`].
pub(crate) fn random_list(rng: &mut SplitMix64, limit: usize) -> String {
    let items: Vec<String> = (0..rng.below(MOST_ITEMS + 1))
        .map(|_| random_item(rng, limit))
        .collect();
    format!("[{}]", items.join(","))
}

/// An item of a tool result list: a text block with a random JSON string of
/// [`random_text`], its text before or after its type, or an odd item.
pub(crate) fn random_item(rng: &mut SplitMix64, limit: usize) -> String {
    if rng.chance(ODD_ITEM_PERCENT) {
        return (*rng.pick(&ODD_ITEMS)).to_owned();
    }
    let text = random_text(rng, limit);
    let text = json_string(rng, &text);
    if rng.chance(PERCENT / 2) {
        format!(r#"{{"type":"text","text":{text}}}"#)
    } else {
        format!(r#"{{"text":{text},"type":"text"}}"#)
    }
}

/// A random input of a tool call: the name of a known tool or of [`OTHER_TOOL`], half
/// of the time each, and the input as JSON text that the parser reads into a tree.
/// Mostly an object of keys that a known tool keeps and others, given twice at times,
/// with values of every JSON type nested up to [`MOST_INPUT_DEPTH`] deep; strings of
/// up to 20 characters or around the limits of a stored field and of the whole text;
/// lists of edits, at times long or full; at times a wide object; escapes and white
/// space put in at random.
pub(crate) fn random_tool_input(rng: &mut SplitMix64) -> (&'static str, String) {
    let tool = if rng.chance(PERCENT / 2) {
        *rng.pick(&KNOWN_TOOLS)
    } else {
        OTHER_TOOL
    };
    (tool, InputWriter::write(rng, PLAIN).json)
}

/// Random input of a tool call like that of [`random_tool_input`], whose input object
/// is wide more often, with keys numbered at random, so that many of them differ and
/// some repeat.
pub(crate) fn random_input_of_many_keys(rng: &mut SplitMix64) -> String {
    InputWriter::write(rng, MANY_KEYS).json
}

/// Random input of a tool call like that of [`random_tool_input`], whose input object
/// is wide more often, with keys numbered at random, and with long keys at times: of
/// thousands of bytes, few of them, so that they often repeat and share their first
/// thousands of bytes, in any object, written with escapes in random forms at times.
/// U+FFFD in such a key is written at times as an escape of an unpaired surrogate;
/// the input comes with the same input where each such escape is that of U+FFFD.
pub(crate) fn random_input_of_long_keys(rng: &mut SplitMix64) -> (&'static str, UnreadableInput) {
    let tool = if rng.chance(PERCENT / 2) {
        *rng.pick(&KNOWN_TOOLS)
    } else {
        OTHER_TOOL
    };
    (tool, readable_twin(InputWriter::write(rng, LONG_KEYS)))
}

/// Random tool input like that of [`random_tool_input`], with values put in at
/// random that a JSON tree cannot hold: numbers past the float range, values nested
/// past the parser's recursion limit and escapes of unpaired surrogates, in values
/// and in keys. It comes with the same input where each such value is one that a tree
/// holds and that the flattening reads alike: the number 0 for a number, the same
/// nesting [`READABLE_DEPTH`] deep for a nested value, the escape of U+FFFD for an
/// escape of a surrogate.
pub(crate) fn random_unreadable_input(rng: &mut SplitMix64) -> UnreadableInput {
    readable_twin(InputWriter::write(rng, UNREADABLE))
}

/// The input that `writer` wrote, and the same input where each value that a JSON
/// tree cannot hold is the one noted for it.
fn readable_twin(writer: InputWriter<'_>) -> UnreadableInput {
    let mut readable = String::with_capacity(writer.json.len());
    let mut end = 0;
    for (range, replacement) in &writer.replaced {
        readable.push_str(&writer.json[end..range.start]);
        readable.push_str(replacement);
        end = range.end;
    }
    readable.push_str(&writer.json[end..]);
    UnreadableInput {
        input: writer.json,
        readable,
        counts: writer.counts,
    }
}

/// Tool input that a JSON tree cannot hold, and the same input as one that it can.
pub(crate) struct UnreadableInput {
    pub(crate) input: String,
    pub(crate) readable: String,
    pub(crate) counts: UnreadableCounts,
}

/// How many values of each kind that a JSON tree cannot hold some input has.
#[derive(Clone, Copy, Default)]
pub(crate) struct UnreadableCounts {
    /// Numbers past the float range.
    pub(crate) numbers: u32,
    /// Values nested past the parser's recursion limit.
    pub(crate) deep: u32,
    /// Escapes of unpaired surrogates.
    pub(crate) surrogates: u32,
}

/// The string `x` inside `depth` arrays, or inside `depth` objects under the key `k`.
fn nested(in_lists: bool, depth: usize) -> String {
    if in_lists {
        format!("{}\"x\"{}", "[".repeat(depth), "]".repeat(depth))
    } else {
        format!("{}\"x\"{}", "{\"k\":".repeat(depth), "}".repeat(depth))
    }
}

/// A number from `range`.
fn between(rng: &mut SplitMix64, range: RangeInclusive<usize>) -> usize {
    range.start() + rng.below(range.end() - range.start() + 1)
}

/// A text of [`INPUT_CHARACTERS`]: empty, short, or around one of [`LONG_LENGTHS`]
/// bytes, mostly of one letter then.
fn input_text(rng: &mut SplitMix64) -> String {
    let mut text = String::new();
    if rng.chance(EMPTY_PERCENT) {
        return text;
    }
    if !rng.chance(LONG_TEXT_PERCENT) {
        for _ in 0..between(rng, SHORT_TEXT) {
            text.push(*rng.pick(&INPUT_CHARACTERS));
        }
        return text;
    }
    let length = rng.pick(&LONG_LENGTHS) - LONG_TEXT_SPREAD + rng.below(2 * LONG_TEXT_SPREAD + 1);
    while text.len() < length {
        if rng.chance(FILLER_PERCENT) {
            text.push(FILLER);
        } else {
            text.push(*rng.pick(&INPUT_CHARACTERS));
        }
    }
    text
}

/// What random tool input holds beyond its common shape.
#[derive(Clone, Copy)]
struct Shape {
    /// Chance that a value or a character of an escaped string is one that a JSON
    /// tree cannot hold.
    unreadable_percent: u64,
    /// Chance that the input object is wide.
    wide_percent: u64,
    /// Chance that a key of a wide input object is numbered.
    numbered_percent: u64,
    /// Chance that a key of any object is long.
    long_key_percent: u64,
    /// Bytes of input after which every value is a number or a literal.
    budget: usize,
}

/// Input that a tree holds; input with values that it does not; input of many keys;
/// input of many keys and of long ones.
const PLAIN: Shape = Shape {
    unreadable_percent: 0,
    wide_percent: WIDE_PERCENT,
    numbered_percent: 0,
    long_key_percent: 0,
    budget: INPUT_BUDGET,
};
const UNREADABLE: Shape = Shape {
    unreadable_percent: UNREADABLE_PERCENT,
    ..PLAIN
};
const MANY_KEYS: Shape = Shape {
    wide_percent: MANY_KEYS_WIDE_PERCENT,
    numbered_percent: NUMBERED_PERCENT,
    ..PLAIN
};
const LONG_KEYS: Shape = Shape {
    long_key_percent: LONG_KEY_PERCENT,
    budget: LONG_KEY_BUDGET,
    ..MANY_KEYS
};

/// Writes random tool input as JSON text.
struct InputWriter<'a> {
    rng: &'a mut SplitMix64,
    json: String,
    /// Most objects and arrays around a value of this input.
    most_depth: usize,
    shape: Shape,
    /// Where values that a JSON tree cannot hold stand in the input, and what a tree
    /// can hold in their place.
    replaced: Vec<(Range<usize>, String)>,
    counts: UnreadableCounts,
    /// The long keys written so far.
    long_keys: Vec<String>,
}

impl<'a> InputWriter<'a> {
    /// Writes an input: an object or, by chance, another value.
    fn write(rng: &'a mut SplitMix64, shape: Shape) -> Self {
        let most_depth = rng.below(MOST_INPUT_DEPTH + 1);
        let mut writer = Self {
            rng,
            json: String::new(),
            most_depth,
            shape,
            replaced: Vec::new(),
            counts: UnreadableCounts::default(),
            long_keys: Vec::new(),
        };
        if writer.rng.chance(NOT_OBJECT_PERCENT) {
            writer.value(0);
        } else {
            writer.object(1, &INPUT_KEYS, true);
        }
        writer
    }

    /// A value inside `depth` objects and arrays.
    fn value(&mut self, depth: usize) {
        self.space();
        if self.unreadable() {
            self.unreadable_value();
            self.space();
            return;
        }
        let kind = if self.json.len() > self.shape.budget {
            SCALAR_KINDS.start + self.rng.below(SCALAR_KINDS.len())
        } else if depth < self.most_depth {
            self.rng.below(VALUE_KINDS)
        } else {
            self.rng.below(LEAF_KINDS)
        };
        match kind {
            0 | 1 => self.string(),
            2 => self.word(&NUMBERS),
            3 => self.word(&LITERALS),
            4 => self.object(depth + 1, &INPUT_KEYS, false),
            _ => self.array(depth + 1),
        }
        self.space();
    }

    /// An object whose values `depth` objects and arrays surround, of keys from
    /// `keys`; a wide one if `wide` and by chance. In an object deeper than the
    /// nesting limit no key repeats: the flattening tells whether such an object holds
    /// text from all its values, where a JSON tree holds only the last value of a key.
    fn object(&mut self, depth: usize, keys: &[&str], wide: bool) {
        let wide = wide && self.rng.chance(self.shape.wide_percent);
        let count = if wide {
            between(self.rng, WIDE_ENTRIES)
        } else {
            self.rng.below(MOST_ENTRIES + 1)
        };
        let deep = depth > NESTING_LIMIT;
        let mut deep_keys = Vec::new();
        self.json.push('{');
        for index in 0..count {
            if index > 0 {
                self.json.push(',');
            }
            self.space();
            let key = self.key(keys, wide);
            self.quoted(&key);
            if deep && deep_keys.contains(&key) {
                self.json.pop();
                write!(self.json, "{DEEP_REPEAT}{index}\"").expect("a string takes any text");
            }
            if deep {
                deep_keys.push(key.clone());
            }
            self.space();
            self.json.push(':');
            if key == EDIT_LIST_FIELD && self.rng.chance(EDIT_LIST_PERCENT) {
                self.edits(depth);
            } else {
                self.value(depth);
            }
        }
        self.space();
        self.json.push('}');
    }

    /// A key from `keys`, or a numbered one by chance in a `wide` object.
    fn key(&mut self, keys: &[&str], wide: bool) -> String {
        if self.shape.long_key_percent > 0 && self.rng.chance(self.shape.long_key_percent) {
            return self.long_key();
        }
        if wide && self.shape.numbered_percent > 0 && self.rng.chance(self.shape.numbered_percent) {
            return format!("k{:04}", self.rng.below(NUMBERED_KEYS));
        }
        (*self.rng.pick(keys)).to_owned()
    }

    /// A long key: by chance one written before, else filler of one of
    /// [`LONG_KEY_LENGTHS`] and a few characters of [`LONG_KEY_TAILS`]. U+FFFD never
    /// follows U+FFFD, so that no two escapes of unpaired surrogates written for them
    /// make a pair.
    fn long_key(&mut self) -> String {
        if !self.long_keys.is_empty() && self.rng.chance(LONG_KEY_REPEAT_PERCENT) {
            return self.rng.pick(&self.long_keys).clone();
        }
        let mut key = FILLER.to_string().repeat(*self.rng.pick(&LONG_KEY_LENGTHS));
        for _ in 0..self.rng.below(MOST_LONG_KEY_TAILS + 1) {
            let tail = *self.rng.pick(&LONG_KEY_TAILS);
            if !(tail == char::REPLACEMENT_CHARACTER && key.ends_with(tail)) {
                key.push(tail);
            }
        }
        self.long_keys.push(key.clone());
        key
    }

    /// An array whose items `depth` objects and arrays surround.
    fn array(&mut self, depth: usize) {
        self.json.push('[');
        for index in 0..self.rng.below(MOST_ENTRIES + 1) {
            if index > 0 {
                self.json.push(',');
            }
            self.value(depth);
        }
        self.space();
        self.json.push(']');
    }

    /// A list of edits, at times long, inside `depth` objects and arrays: mostly
    /// objects of edit fields, else any value; before the budget, at times after the
    /// edits of a full list.
    fn edits(&mut self, depth: usize) {
        self.space();
        let full = if self.json.len() <= self.shape.budget && self.rng.chance(FULL_LIST_PERCENT) {
            between(self.rng, FULL_LIST)
        } else {
            0
        };
        let count = if self.rng.chance(LONG_LIST_PERCENT) {
            between(self.rng, LONG_LIST)
        } else {
            self.rng.below(MOST_ENTRIES + 1)
        };
        self.json.push('[');
        for index in 0..full + count {
            if index > 0 {
                self.json.push(',');
            }
            if index < full {
                self.full_edit();
            } else if self.rng.chance(EDIT_PERCENT) {
                self.space();
                self.object(depth + 2, &EDIT_ENTRY_KEYS, false);
            } else {
                self.value(depth + 1);
            }
        }
        self.json.push(']');
        self.space();
    }

    /// An edit of a full list: one of its fields, of a string that ends around the
    /// limit of an edit field.
    fn full_edit(&mut self) {
        let length = EDIT_FIELD_LIMIT - LONG_TEXT_SPREAD + self.rng.below(2 * LONG_TEXT_SPREAD + 1);
        let name = *self.rng.pick(&EDIT_FIELDS);
        self.json.push('{');
        self.quoted(name);
        self.json.push(':');
        self.quoted(&FILLER.to_string().repeat(length));
        self.json.push('}');
    }

    fn string(&mut self) {
        let text = input_text(self.rng);
        self.quoted(&text);
    }

    /// `text` as a JSON string, with escapes in random forms at times.
    fn quoted(&mut self, text: &str) {
        if self.rng.chance(ESCAPED_PERCENT) {
            self.escaped(text);
        } else {
            self.plain(text);
        }
    }

    /// `text` as a JSON string with only the escapes that JSON needs.
    fn plain(&mut self, text: &str) {
        let json = serde_json::to_string(text).expect("a string takes any text");
        self.json.push_str(&json);
    }

    /// `text` as a JSON string of characters written in random forms.
    fn escaped(&mut self, text: &str) {
        self.json.push('"');
        for character in text.chars() {
            if self.unreadable() {
                let escape = *self.rng.pick(&UNPAIRED);
                self.replaced(escape, READABLE_UNPAIRED.to_owned());
                self.counts.surrogates += 1;
            }
            if character == char::REPLACEMENT_CHARACTER
                && self.shape.long_key_percent > 0
                && self.rng.chance(UNPAIRED_REPLACEMENT_PERCENT)
            {
                let escape = *self.rng.pick(&UNPAIRED);
                self.replaced(escape, READABLE_UNPAIRED.to_owned());
                self.counts.surrogates += 1;
                continue;
            }
            push_character(self.rng, &mut self.json, character);
        }
        self.json.push('"');
    }

    fn word(&mut self, words: &[&str]) {
        let word = *self.rng.pick(words);
        self.json.push_str(word);
    }

    /// Whether the next value or character is one that a JSON tree cannot hold.
    fn unreadable(&mut self) -> bool {
        self.shape.unreadable_percent > 0 && self.rng.chance(self.shape.unreadable_percent)
    }

    /// Writes `json`, which a JSON tree cannot hold, and notes `readable` for it.
    fn replaced(&mut self, json: &str, readable: String) {
        let start = self.json.len();
        self.json.push_str(json);
        self.replaced.push((start..self.json.len(), readable));
    }

    /// A number past the float range or a value nested past the parser's limit.
    fn unreadable_value(&mut self) {
        if self.rng.chance(PERCENT / 2) {
            let number = *self.rng.pick(&OUT_OF_RANGE);
            self.replaced(number, READABLE_NUMBER.to_owned());
            self.counts.numbers += 1;
            return;
        }
        let depth = between(self.rng, PAST_THE_PARSER);
        let in_lists = self.rng.chance(PERCENT / 2);
        self.replaced(&nested(in_lists, depth), nested(in_lists, READABLE_DEPTH));
        self.counts.deep += 1;
    }

    fn space(&mut self) {
        if self.rng.chance(SPACE_PERCENT) {
            self.word(&WHITE_SPACE);
        }
    }
}
