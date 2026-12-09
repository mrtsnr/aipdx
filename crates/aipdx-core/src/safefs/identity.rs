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
//! The set is bounded, and what happens past its limit depends on what it holds
//! ([`WhenFull`]). A set of secrets keeps every identity it has: one that does not fit
//! is not recorded, and the set reports the overflow for good, so that the gate can
//! refuse every file instead of forgetting a secret. A set of files that change all
//! the time drops the identities seen longest ago; an identity seen again counts as new.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use super::sys::FileId;

/// How long an identity without a birth time is kept after it was last seen.
pub(super) const UNBORN_LIFETIME: Duration = Duration::from_secs(60 * 60);

/// What a set does with an identity that does not fit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WhenFull {
    /// Keeps the identities it has, leaves the new one out and reports the overflow.
    Overflow,
    /// Drops the identities seen longest ago.
    DropOldest,
}

/// A bounded set of file identities.
pub(super) struct Identities {
    limit: usize,
    when_full: WhenFull,
    seen: HashMap<(u64, u64), Seen>,
    overflowed: bool,
}

/// What is kept of one identity.
#[derive(Clone, Copy)]
struct Seen {
    born: Option<SystemTime>,
    last_seen: Instant,
}

impl Identities {
    /// An empty set that keeps at most `limit` identities.
    pub(super) fn new(limit: usize, when_full: WhenFull) -> Self {
        Self {
            limit,
            when_full,
            seen: HashMap::new(),
            overflowed: false,
        }
    }

    /// Changes the limit, as when the locations that feed the set change.
    pub(super) fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
    }

    /// Records identities seen at `now`, after dropping what has expired. An identity
    /// with the numbers of a recorded one replaces it: the numbers were freed and
    /// handed out again, so no file has the old identity any more.
    pub(super) fn record(&mut self, ids: impl IntoIterator<Item = FileId>, now: Instant) {
        self.expire(now);
        for id in ids {
            let number = id.number();
            let fits = self.seen.len() < self.limit || self.seen.contains_key(&number);
            if !fits && self.when_full == WhenFull::Overflow {
                self.overflowed = true;
                continue;
            }
            let seen = Seen {
                born: id.born(),
                last_seen: now,
            };
            self.seen.insert(number, seen);
        }
        if self.when_full == WhenFull::DropOldest {
            self.drop_oldest();
        }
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

    /// Tells whether an identity was ever left out for want of room.
    pub(super) const fn overflowed(&self) -> bool {
        self.overflowed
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

    fn expire(&mut self, now: Instant) {
        self.seen.retain(|_, seen| {
            seen.born.is_some() || now.saturating_duration_since(seen.last_seen) <= UNBORN_LIFETIME
        });
    }

    fn drop_oldest(&mut self) {
        let excess = self.seen.len().saturating_sub(self.limit);
        if excess == 0 {
            return;
        }
        let mut by_age: Vec<(Instant, (u64, u64))> = self
            .seen
            .iter()
            .map(|(number, seen)| (seen.last_seen, *number))
            .collect();
        by_age.sort_unstable();
        for (_, number) in by_age.into_iter().take(excess) {
            self.seen.remove(&number);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant, SystemTime};

    use super::{FileId, Identities, UNBORN_LIFETIME, WhenFull};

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
        let mut set = Identities::new(LIMIT, WhenFull::Overflow);
        set.record([id(1, born(10))], Instant::now());
        assert!(set.contains(id(1, born(10))));
        assert!(!set.contains(id(1, born(11))));
        assert!(!set.contains(id(2, born(10))));
        assert!(!set.contains(FileId::made_up(DEVICE + 1, 1, born(10))));
    }

    #[test]
    fn matches_on_the_numbers_alone_without_a_birth_time() {
        let mut set = Identities::new(LIMIT, WhenFull::Overflow);
        set.record([id(1, None), id(2, born(10))], Instant::now());
        assert!(set.contains(id(1, born(10))));
        assert!(set.contains(id(1, None)));
        assert!(set.contains(id(2, None)));
    }

    #[test]
    fn forgets_an_identity_without_a_birth_time_after_its_lifetime() {
        let mut set = Identities::new(LIMIT, WhenFull::Overflow);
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
        let mut set = Identities::new(LIMIT, WhenFull::Overflow);
        let start = Instant::now();
        set.record([id(1, None)], start);
        set.record([id(1, None)], start + UNBORN_LIFETIME);
        set.record([], start + UNBORN_LIFETIME + Duration::from_secs(1));
        assert!(set.contains(id(1, None)));
    }

    #[test]
    fn drops_the_identities_seen_longest_ago_past_the_limit() {
        const SMALL: usize = 2;
        let mut set = Identities::new(SMALL, WhenFull::DropOldest);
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
    fn keeps_every_identity_and_reports_one_that_does_not_fit() {
        const SMALL: usize = 2;
        let mut set = Identities::new(SMALL, WhenFull::Overflow);
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        set.record([id(1, born(1)), id(2, born(2))], at(1));
        // Seen again, and a freed number handed out again: both fit.
        set.record([id(1, born(1)), id(2, born(3))], at(2));
        assert!(!set.overflowed());
        assert!(set.contains(id(2, born(3))));
        assert!(!set.contains(id(2, born(2))));
        set.record([id(3, born(4))], at(3));
        assert!(set.overflowed());
        assert_eq!(set.len(), SMALL);
        assert!(set.contains(id(1, born(1))));
        assert!(!set.contains(id(3, born(4))));
        // The overflow is not forgotten when room comes back.
        set.set_limit(SMALL + 1);
        set.record([id(3, born(4))], at(4));
        assert!(set.contains(id(3, born(4))));
        assert!(set.overflowed());
    }

    #[test]
    fn expired_identities_make_room_before_new_ones_are_recorded() {
        const SMALL: usize = 1;
        let mut set = Identities::new(SMALL, WhenFull::Overflow);
        let start = Instant::now();
        set.record([id(1, None)], start);
        let later = start + UNBORN_LIFETIME + Duration::from_secs(1);
        set.record([id(2, born(2))], later);
        assert!(!set.overflowed());
        assert!(set.contains(id(2, born(2))));
    }
}
