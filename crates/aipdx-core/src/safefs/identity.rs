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
//! The set is bounded: past its limit the identities seen longest ago are dropped
//! first. An identity seen again is kept as new.

use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use super::sys::FileId;

/// How long an identity without a birth time is kept after it was last seen.
pub(super) const UNBORN_LIFETIME: Duration = Duration::from_secs(60 * 60);

/// A bounded set of file identities.
pub(super) struct Identities {
    limit: usize,
    seen: HashMap<(u64, u64), Seen>,
}

/// What is kept of one identity.
#[derive(Clone, Copy)]
struct Seen {
    born: Option<SystemTime>,
    last_seen: Instant,
}

impl Identities {
    /// An empty set that keeps at most `limit` identities.
    pub(super) fn new(limit: usize) -> Self {
        Self {
            limit,
            seen: HashMap::new(),
        }
    }

    /// Records identities seen at `now`, then drops what has expired or no longer
    /// fits.
    pub(super) fn record(&mut self, ids: impl IntoIterator<Item = FileId>, now: Instant) {
        for id in ids {
            let seen = Seen {
                born: id.born(),
                last_seen: now,
            };
            self.seen.insert(id.number(), seen);
        }
        self.prune(now);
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

    fn prune(&mut self, now: Instant) {
        self.seen.retain(|_, seen| {
            seen.born.is_some() || now.saturating_duration_since(seen.last_seen) <= UNBORN_LIFETIME
        });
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
    fn drops_the_identities_seen_longest_ago_past_the_limit() {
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
}
