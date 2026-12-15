//! How often the indexing tells how far it has got. The limiter reads no clock: the
//! caller gives it the time.

use std::time::{Duration, Instant};

#[cfg(test)]
mod tests;

/// Lets updates through at most once per interval, at instants of the given time that
/// are at least the interval apart: at most four updates a second with an interval of
/// 250 ms. An update that may be dropped is let through only when its time is free
/// ([`Self::admit`]); one that must go out takes the next free instant
/// ([`Self::reserve`]).
pub struct Throttle {
    interval: Duration,
    /// The instant at which the last update was let through.
    last: Option<Instant>,
}

impl Throttle {
    /// A limiter that has let nothing through.
    pub const fn new(interval: Duration) -> Self {
        Self {
            interval,
            last: None,
        }
    }

    /// Whether an update at `now` goes out: the first one does, and so does one at
    /// least the interval after the last one let through, which it then is. An instant
    /// before the last one lets nothing through.
    pub fn admit(&mut self, now: Instant) -> bool {
        let free = self.last.is_none_or(|last| {
            now.checked_duration_since(last)
                .is_some_and(|since| since >= self.interval)
        });
        if free {
            self.last = Some(now);
        }
        free
    }

    /// Lets an update that must go out through at the first free instant from `now`,
    /// the end of the interval after the last one let through when that is later, and
    /// returns how long after `now` that instant is.
    pub fn reserve(&mut self, now: Instant) -> Duration {
        let free = self
            .last
            .and_then(|last| last.checked_add(self.interval))
            .map_or(now, |next| next.max(now));
        self.last = Some(free);
        free.duration_since(now)
    }

    /// Counts the last update let through from `at`, the instant it went out, when
    /// that is later than the instant it was let through: an update that went out late,
    /// after a wait that lasted longer than asked, holds back the next one from then.
    pub fn sent(&mut self, at: Instant) {
        self.last = self.last.max(Some(at));
    }
}
