//! Seeded random cases for tests that hold new code to the code it replaced. The
//! generator has no dependency, and a seed always gives the same case, so a failure
//! names its seed and can be run again.

use std::fmt::Write as _;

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
        let must_escape = character < ' ' || matches!(character, '"' | '\\');
        let short = SHORT_ESCAPES
            .iter()
            .find(|(escaped, _)| *escaped == character)
            .filter(|_| rng.chance(PERCENT / 2));
        if let Some((_, escape)) = short {
            json.push_str(escape);
        } else if must_escape || rng.chance(UNIT_PERCENT) {
            push_units(rng, &mut json, character);
        } else {
            json.push(character);
        }
    }
    json.push('"');
    json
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
