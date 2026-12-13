//! How often the reader took each of its branches, counted per thread in test builds
//! only, so that a random test can tell that its cases reach every branch.

use std::cell::Cell;

/// A branch of the reader.
#[derive(Clone, Copy)]
pub(in crate::index::schema::tool_use) enum Branch {
    /// The lines of the keys of an object took more than the stored text holds.
    Full,
    /// The largest key of an object was dropped.
    Dropped,
    /// A key from the smallest dropped one on was passed over.
    Hidden,
    /// A kept key repeated after a key was dropped, so the object was read again.
    ReadAgain,
    /// The items of a list after those that fill the stored text were passed over.
    RestOfList,
    /// An object or a list at the nesting limit held text and was left out.
    LeftOut,
    /// An object or a list at the nesting limit held no text.
    NoText,
    /// A key with an escape was decoded only up to its start.
    Cut,
    /// A key was decoded only up to its start, which a character of more than one
    /// byte ends past the bound.
    CutInCharacter,
    /// Two keys that agree up to the start of one that is cut were read on to the
    /// end of both, and were the same.
    RestEqual,
    /// Two keys read on like that differed in a character.
    RestDiffers,
    /// Two keys read on like that agreed until one of them ended.
    RestEnds,
    /// Raw text that two keys read on like that both went on with was passed over.
    RestSkipped,
}

/// How many branches there are, and how many of them read an object; those of keys
/// follow.
pub(in crate::index::schema::tool_use) const BRANCHES: usize = 13;
pub(in crate::index::schema::tool_use) const OBJECT_BRANCHES: usize = 7;

thread_local! {
    static COUNTS: Cell<[u32; BRANCHES]> = const { Cell::new([0; BRANCHES]) };
}

/// Counts that the reader took `branch`.
pub(super) fn note(branch: Branch) {
    COUNTS.with(|counts| {
        let mut all = counts.get();
        all[branch as usize] += 1;
        counts.set(all);
    });
}

/// The counts of this thread since the last call, in the order of [`Branch`]; starts
/// them again from zero.
pub(in crate::index::schema::tool_use) fn take() -> [u32; BRANCHES] {
    COUNTS.with(Cell::take)
}
