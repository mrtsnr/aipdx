//! Seeded random cases for tests that hold new code to the code it replaced. The
//! generator has no dependency, and a seed always gives the same case, so a failure
//! names its seed and can be run again.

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
