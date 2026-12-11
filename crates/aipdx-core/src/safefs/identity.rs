//! Identities of files the gate never opens under any name.
//!
//! An identity is the device and inode number of a file with its birth time. A hard
//! link shares all three, so a secret is recognised under a new name even after its
//! original name is gone. A freed inode number goes to the next new file, which has
//! another birth time, so a transcript that reuses the number of a replaced credential
//! file is not refused.
//!
//! Some file systems report no birth time. Such an identity matches every file with
//! the same numbers, so it is forgotten once it has not been seen for
//! [`UNBORN_LIFETIME`]: a reused number is refused for at most that long, and a hard
//! link that outlives its secret by longer is no longer recognised.
//!
//! Identities live in memory: they are kept for the lifetime of the process and
//! forgotten when the application starts again.
//!
//! The set is bounded. Once it is full, it forgets the identities that went unseen
//! longest. Every observation marks each identity it finds as seen by it, so the
//! identity of a file that is still in place is renewed by each observation and stays,
//! while the identity of a file that was removed or moved away ages and goes first.
//! Identities seen by the same observation go in the order of their numbers, lowest
//! first. A hard link left to a secret whose original name was removed is therefore
//! recognised only until the set has seen as many other identities as its limit after
//! the secret was last seen, those of files still in place included.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use super::sys::FileId;

/// How long an identity without a birth time is kept after it was last seen.
pub(super) const UNBORN_LIFETIME: Duration = Duration::from_secs(60 * 60);
/// Bytes one identity takes in the table of a set, besides its control byte.
#[cfg(all(test, unix))]
pub(super) const ENTRY_BYTES: usize = size_of::<((u64, u64), Seen)>();

/// A bounded set of file identities.
pub(super) struct Identities {
    limit: usize,
    seen: HashMap<(u64, u64), Seen>,
    /// Number of observations recorded so far; the latest one is the newest.
    observations: u64,
}

/// What is kept of one identity.
#[derive(Clone, Copy)]
struct Seen {
    born: Option<SystemTime>,
    last_seen: Instant,
    /// The latest observation that saw the identity.
    observation: u64,
}

impl Identities {
    /// An empty set that keeps at most `limit` identities.
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit,
            seen: HashMap::new(),
            observations: 0,
        }
    }

    /// Changes the limit, as when the locations that feed the set change.
    pub(super) fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
    }

    /// Records the identities one observation found at `now`, after dropping what has
    /// expired, then forgets the identities unseen longest beyond the limit. An
    /// identity seen before is renewed. An identity with the numbers of a recorded one
    /// replaces it: the numbers were freed and handed out again, so no file has the old
    /// identity any more.
    pub(super) fn record(&mut self, ids: impl IntoIterator<Item = FileId>, now: Instant) {
        self.expire(now);
        self.observations += 1;
        for id in ids {
            let seen = Seen {
                born: id.born(),
                last_seen: now,
                observation: self.observations,
            };
            self.seen.insert(id.number(), seen);
        }
        self.drop_unseen_longest();
    }

    /// Tells whether the file is one of the recorded files. Without a birth time on
    /// either side, the numbers alone decide.
    pub(super) fn contains(&self, id: FileId) -> bool {
        self.seen
            .get(&id.number())
            .is_some_and(|seen| match (seen.born, id.born()) {
                (Some(recorded), Some(born)) => recorded == born,
                _ => true,
            })
    }

    /// Number of identities kept.
    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.seen.len()
    }

    /// Most identities kept.
    #[cfg(all(test, unix))]
    pub(super) const fn limit(&self) -> usize {
        self.limit
    }

    /// Identities the table of the set holds without growing.
    #[cfg(test)]
    pub(super) fn capacity(&self) -> usize {
        self.seen.capacity()
    }

    fn expire(&mut self, now: Instant) {
        self.seen.retain(|_, seen| {
            seen.born.is_some() || now.saturating_duration_since(seen.last_seen) <= UNBORN_LIFETIME
        });
    }

    /// Forgets the identities beyond the limit: first those whose latest observation
    /// came earliest and, within one observation, the lowest numbers. Every key is
    /// distinct, so the identities that go are the same whatever the order of the map.
    fn drop_unseen_longest(&mut self) {
        let excess = self.seen.len().saturating_sub(self.limit);
        if excess == 0 {
            return;
        }
        let mut by_age: Vec<(u64, (u64, u64))> = self
            .seen
            .iter()
            .map(|(number, seen)| (seen.observation, *number))
            .collect();
        // Only which ones go matters, not their order: a partial sort in linear time.
        by_age.select_nth_unstable(excess - 1);
        for (_, number) in &by_age[..excess] {
            self.seen.remove(number);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant, SystemTime};

    use super::{FileId, Identities, UNBORN_LIFETIME};

    const LIMIT: usize = 16;
    const DEVICE: u64 = 7;

    fn born(seconds: u64) -> Option<SystemTime> {
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
    }

    fn id(inode: u64, born: Option<SystemTime>) -> FileId {
        FileId::made_up(DEVICE, inode, born)
    }

    #[test]
    fn tells_a_reused_inode_number_from_the_recorded_file_by_birth_time() {
        let mut set = Identities::new(LIMIT);
        set.record([id(1, born(10))], Instant::now());
        assert!(set.contains(id(1, born(10))));
        assert!(!set.contains(id(1, born(11))));
        assert!(!set.contains(id(2, born(10))));
        assert!(!set.contains(FileId::made_up(DEVICE + 1, 1, born(10))));
    }

    #[test]
    fn matches_on_the_numbers_alone_without_a_birth_time() {
        let mut set = Identities::new(LIMIT);
        set.record([id(1, None), id(2, born(10))], Instant::now());
        assert!(set.contains(id(1, born(10))));
        assert!(set.contains(id(1, None)));
        assert!(set.contains(id(2, None)));
    }

    #[test]
    fn forgets_an_identity_without_a_birth_time_after_its_lifetime() {
        let mut set = Identities::new(LIMIT);
        let start = Instant::now();
        set.record([id(1, None), id(2, born(10))], start);
        set.record([], start + UNBORN_LIFETIME);
        assert!(set.contains(id(1, None)));
        set.record([], start + UNBORN_LIFETIME + Duration::from_secs(1));
        assert!(!set.contains(id(1, None)));
        assert!(set.contains(id(2, born(10))));
    }

    #[test]
    fn seeing_an_identity_again_renews_its_lifetime() {
        let mut set = Identities::new(LIMIT);
        let start = Instant::now();
        set.record([id(1, None)], start);
        set.record([id(1, None)], start + UNBORN_LIFETIME);
        set.record([], start + UNBORN_LIFETIME + Duration::from_secs(1));
        assert!(set.contains(id(1, None)));
    }

    #[test]
    fn forgets_the_identities_unseen_longest_past_the_limit() {
        const SMALL: usize = 2;
        let mut set = Identities::new(SMALL);
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        set.record([id(1, born(1))], at(1));
        set.record([id(2, born(2))], at(2));
        // Seen again, so the second one is now the oldest.
        set.record([id(1, born(1))], at(3));
        set.record([id(3, born(3))], at(4));
        assert_eq!(set.len(), SMALL);
        assert!(set.contains(id(1, born(1))));
        assert!(!set.contains(id(2, born(2))));
        assert!(set.contains(id(3, born(3))));
    }

    #[test]
    fn renews_an_identity_seen_again_and_replaces_one_whose_number_was_handed_out_again() {
        const SMALL: usize = 2;
        let mut set = Identities::new(SMALL);
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        set.record([id(1, born(1)), id(2, born(2))], at(1));
        // Seen again, and a freed number handed out again: neither takes more room.
        set.record([id(1, born(1)), id(2, born(3))], at(2));
        assert_eq!(set.len(), SMALL);
        assert!(set.contains(id(1, born(1))));
        assert!(set.contains(id(2, born(3))));
        assert!(!set.contains(id(2, born(2))));
    }

    #[test]
    fn orders_identities_by_the_observations_that_saw_them_whatever_the_clock_says() {
        const SMALL: usize = 2;
        let mut set = Identities::new(SMALL);
        // Three observations at one clock reading, the first with the highest number.
        let now = Instant::now();
        set.record([id(9, born(9))], now);
        set.record([id(1, born(1))], now);
        set.record([id(5, born(5))], now);
        assert!(!set.contains(id(9, born(9))));
        assert!(set.contains(id(1, born(1))));
        assert!(set.contains(id(5, born(5))));
    }

    #[test]
    fn drops_the_lowest_numbers_first_among_identities_seen_by_one_observation() {
        const SMALL: usize = 2;
        let mut set = Identities::new(SMALL);
        set.record(
            [id(3, born(3)), id(1, born(1)), id(2, born(2))],
            Instant::now(),
        );
        assert_eq!(set.len(), SMALL);
        assert!(!set.contains(id(1, born(1))));
        assert!(set.contains(id(2, born(2))));
        assert!(set.contains(id(3, born(3))));
    }

    /// Slots of the table that a set bounded at [`FILLING`] identities fills: a table
    /// has a power of two of them and holds seven eighths as many identities.
    const TABLE_SLOTS: usize = 1 << 10;
    /// A bound that fills its table exactly, as the bound of the secret stores does.
    const FILLING: usize = TABLE_SLOTS / 8 * 7;
    /// New identities per observation, a sixteenth of the bound as for the stores.
    const CHURN: usize = FILLING / 16;
    /// Observations of the churn: many times as many as it takes the marks that
    /// removed entries leave to use up the room of the grown table.
    const CHURN_ROUNDS: u64 = 2000;
    /// Identities a table holds after doubling twice. A full table that must take one
    /// more identity is cleaned in place if the set fills at most half of it, and
    /// replaced by one of twice the slots otherwise. A bound that fills its first table
    /// fills more than half of the second, but at most half of the third even with
    /// one observation more, so the table doubles at most twice.
    const TWICE_GROWN: usize = 4 * FILLING;

    /// `count` identities with numbers from `first` on.
    fn identities(first: u64, count: usize) -> impl Iterator<Item = FileId> {
        (first..).take(count).map(|inode| id(inode, born(1)))
    }

    #[test]
    fn a_set_that_fills_its_table_grows_it_at_most_twice_however_long_it_churns() {
        let filled = u64::try_from(FILLING).expect("small");
        let churn = u64::try_from(CHURN).expect("small");
        let mut set = Identities::new(FILLING);
        let now = Instant::now();
        set.record(identities(0, FILLING), now);
        assert_eq!(set.capacity(), FILLING);
        for round in 0..CHURN_ROUNDS {
            set.record(identities(filled + round * churn, CHURN), now);
            assert_eq!(set.len(), FILLING);
            assert!(set.capacity() <= TWICE_GROWN, "{}", set.capacity());
        }
    }

    #[test]
    fn expired_identities_make_room_before_any_identity_is_dropped() {
        const SMALL: usize = 2;
        let mut set = Identities::new(SMALL);
        let start = Instant::now();
        set.record([id(1, born(1))], start);
        set.record([id(2, None)], start);
        let later = start + UNBORN_LIFETIME + Duration::from_secs(1);
        set.record([id(3, born(3))], later);
        assert!(set.contains(id(1, born(1))));
        assert!(!set.contains(id(2, None)));
        assert!(set.contains(id(3, born(3))));
    }
}
