//! The work of flattening one input, counted as it is done, and the budget it may
//! take.
//!
//! Each reading of an object, a list, the input of a known tool, an edit or a list of
//! edits counts [`READ_WORK`] units for each of its bytes, as a reading goes over all
//! of it, and [`OBJECT_WORK`] or [`LIST_WORK`] besides; so an object read again counts
//! again, and so does every object and list inside it, each time. Each key read from an
//! object counts [`KEY_WORK`], and [`ESCAPED_KEY_WORK`] more when it is written with an
//! escape; each item read from a list counts [`ITEM_WORK`]; each string value read
//! [`STRING_WORK`]; each line made of a value [`LINE_WORK`]; each comparison of two keys
//! [`COMPARE_WORK`], and [`SORT_WORK`] more when it sorts the keys of an object read
//! again; and each byte of the input read to compare the rest of two long keys
//! [`REST_BYTE_WORK`]. The weights were fitted to the times of several hundred shapes of
//! input, so that a unit takes about as long whatever the shape: on the laptop
//! measured, in a release build, at most about 0.7 ns, and the shapes that take the
//! longest for their size near that. Where a step is not counted, its cost is bound to
//! one that is: a key, a string and a value too deep to be walked into are gone over
//! within the reading of the object or list around them, at most a few times each, and
//! a comparison of the start of two keys reads no more bytes than the shorter key has,
//! which its reading counted.
//!
//! A reader looks at the budget before it reads the next key of an object or the next
//! item of a list; once the work counted is past the budget, it reads no further key or
//! item, and neither does any reader after it. The one exception is an object read
//! again that no other object read again holds: once its reading again has started, it
//! goes on to its end, objects inside it read once included, so that such an object is
//! never cut in the middle. That object has at most `REREAD_LIMIT` bytes, so this
//! bounds the work done past the budget by the reading of one such object; otherwise it
//! is bound by what one step does: the reading of one key or item, and an object or a
//! list that it opens up to its first key or item. So the reading stops at one place in
//! the input, the same place for the same input whatever the speed of the machine, and
//! what was read up to there gives the lines, as if every object and list open there
//! ended there.

use std::cell::Cell;

/// Units counted for each byte of each reading of an object, a list, the input of a
/// known tool, an edit or a list of edits.
const READ_WORK: usize = 2;

/// Units counted for each reading of an object, the input of a known tool or an edit,
/// and of a list or a list of edits, besides its bytes.
pub(super) const OBJECT_WORK: usize = 130;
pub(super) const LIST_WORK: usize = 48;

/// Units counted for each key read from an object, with its value, and besides for a
/// key written with an escape, which is decoded into a string of its own.
pub(super) const KEY_WORK: usize = 92;
pub(super) const ESCAPED_KEY_WORK: usize = 108;

/// Units counted for each item read from a list.
pub(super) const ITEM_WORK: usize = 3;

/// Units counted for each string value read.
pub(super) const STRING_WORK: usize = 28;

/// Units counted for each line made of a value, and besides for each line that the
/// reading again of an object keeps until it has read the whole object.
pub(super) const LINE_WORK: usize = 94;
pub(super) const KEPT_LINE_WORK: usize = 10;

/// Units counted for each comparison of two keys, and besides for one that puts the
/// keys of an object read again in order.
pub(super) const COMPARE_WORK: usize = 10;
pub(super) const SORT_WORK: usize = 14;

/// Units counted for each byte of the input read to compare the rest of two long keys,
/// of either key.
pub(super) const REST_BYTE_WORK: usize = 8;

/// The work done so far in flattening one input, and the most it may take.
pub(in crate::index::schema::tool_use) struct Work {
    spent: Cell<usize>,
    budget: usize,
    /// The address of the first key or item that a reader left unread because the
    /// work was past the budget, if one did.
    stop: Cell<Option<usize>>,
    /// How many readings again of objects the reader is inside.
    again: Cell<usize>,
}

impl Work {
    /// No work done yet, `budget` units at most.
    pub(in crate::index::schema::tool_use) const fn new(budget: usize) -> Self {
        Self {
            spent: Cell::new(0),
            budget,
            stop: Cell::new(None),
            again: Cell::new(0),
        }
    }

    /// Counts the work of one reading of `bytes` bytes of the input, and `units`
    /// besides.
    pub(super) fn read(&self, bytes: usize, units: usize) {
        self.spend(bytes.saturating_mul(READ_WORK).saturating_add(units));
    }

    /// Counts `units` of work.
    pub(super) fn spend(&self, units: usize) {
        self.spent.set(self.spent.get().saturating_add(units));
    }

    /// Whether a reader may read the key or item that starts `next`, the input from it
    /// on: whether the reading has not stopped and the work counted so far is within the
    /// budget, or the reader is inside the reading again of an object that no other
    /// object read again holds. Otherwise the reading stops there.
    pub(super) fn go_on(&self, next: &str) -> bool {
        if self.stop.get().is_some() {
            return false;
        }
        if self.spent.get() <= self.budget || self.again.get() == 1 {
            return true;
        }
        self.stop.set(Some(next.as_ptr().addr()));
        false
    }

    /// Runs `read`, the reading again of an object, counting it among those that the
    /// readers inside it are in.
    pub(super) fn again<T>(&self, read: impl FnOnce() -> T) -> T {
        self.again.set(self.again.get() + 1);
        let value = read();
        self.again.set(self.again.get() - 1);
        value
    }

    /// Whether a reader left a key or an item unread, so that the lines end early.
    pub(in crate::index::schema::tool_use) fn stopped(&self) -> bool {
        self.stop.get().is_some()
    }

    /// The work counted so far.
    #[cfg(test)]
    pub(in crate::index::schema::tool_use) fn spent(&self) -> usize {
        self.spent.get()
    }

    /// Where the reading stopped: the byte of `input`, the input that was read, at which
    /// the first key or item left unread starts.
    #[cfg(test)]
    pub(in crate::index::schema::tool_use) fn stop_in(&self, input: &str) -> Option<usize> {
        self.stop.get().map(|at| at - input.as_ptr().addr())
    }
}
