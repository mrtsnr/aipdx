//! Tests of the progress limiter, with made-up instants.

use std::time::{Duration, Instant};

use super::Throttle;

const INTERVAL: Duration = Duration::from_millis(250);
const SECOND: Duration = Duration::from_secs(1);
/// Most updates that may go out in any second.
const MOST_PER_SECOND: usize = 4;

/// How many of `sent` lie in each second that starts at one of them, the most of them.
fn most_in_a_second(sent: &[Instant]) -> usize {
    sent.iter()
        .map(|&start| {
            sent.iter()
                .filter(|&&at| at >= start && at.duration_since(start) < SECOND)
                .count()
        })
        .max()
        .unwrap_or(0)
}

/// Whether every two instants in order lie at least the interval apart.
fn spaced(sent: &[Instant]) -> bool {
    sent.windows(2).all(|pair| {
        pair[1]
            .checked_duration_since(pair[0])
            .is_some_and(|gap| gap >= INTERVAL)
    })
}

/// The instants at which `admit` lets updates at `times` through.
fn admitted(times: impl IntoIterator<Item = Instant>) -> Vec<Instant> {
    let mut throttle = Throttle::new(INTERVAL);
    times
        .into_iter()
        .filter(|&now| throttle.admit(now))
        .collect()
}

#[test]
fn the_first_update_goes_out() {
    let now = Instant::now();
    assert!(Throttle::new(INTERVAL).admit(now));
    assert_eq!(Throttle::new(INTERVAL).reserve(now), Duration::ZERO);
}

#[test]
fn updates_the_interval_apart_all_go_out() {
    let start = Instant::now();
    let times: Vec<Instant> = (0..12).map(|step| start + INTERVAL * step).collect();
    assert_eq!(admitted(times.clone()), times);
    assert_eq!(most_in_a_second(&times), MOST_PER_SECOND);
}

#[test]
fn an_update_just_before_the_interval_is_dropped() {
    let start = Instant::now();
    let mut throttle = Throttle::new(INTERVAL);
    assert!(throttle.admit(start));
    assert!(!throttle.admit(start + INTERVAL - Duration::from_nanos(1)));
    assert!(throttle.admit(start + INTERVAL));
}

#[test]
fn a_burst_lets_one_update_through() {
    let start = Instant::now();
    assert_eq!(admitted(vec![start; 1000]), [start]);
}

#[test]
fn at_most_four_updates_in_any_second() {
    let start = Instant::now();
    let times = (0..10_000).map(|step| start + Duration::from_millis(step));
    let sent = admitted(times);
    assert_eq!(sent.len(), 40);
    assert!(spaced(&sent));
    assert!(most_in_a_second(&sent) <= MOST_PER_SECOND);
}

#[test]
fn an_update_that_must_go_out_waits_for_the_rest_of_the_interval() {
    let start = Instant::now();
    let mut throttle = Throttle::new(INTERVAL);
    assert!(throttle.admit(start));
    let quarter = INTERVAL / 4;
    assert_eq!(throttle.reserve(start + quarter), INTERVAL - quarter);
    // The reserved instant is taken: the next free one is an interval after it.
    assert!(!throttle.admit(start + INTERVAL + quarter));
    assert!(throttle.admit(start + INTERVAL * 2));
    assert_eq!(throttle.reserve(start + INTERVAL * 5), Duration::ZERO);
}

#[test]
fn updates_that_must_go_out_keep_four_a_second_among_dropped_ones() {
    let start = Instant::now();
    let mut throttle = Throttle::new(INTERVAL);
    let mut sent = Vec::new();
    for step in 0..5_000_u32 {
        let now = start + Duration::from_millis(u64::from(step));
        if step % 97 == 0 {
            sent.push(now + throttle.reserve(now));
        } else if throttle.admit(now) {
            sent.push(now);
        }
    }
    sent.sort_unstable();
    assert!(spaced(&sent));
    assert!(most_in_a_second(&sent) <= MOST_PER_SECOND);
}

#[test]
fn an_update_that_went_out_late_counts_from_when_it_went_out() {
    let start = Instant::now();
    let late = Duration::from_millis(20);
    let mut throttle = Throttle::new(INTERVAL);
    assert!(throttle.admit(start));
    assert_eq!(throttle.reserve(start), INTERVAL);
    // The wait lasted longer than asked: the update went out after its instant.
    let went_out = start + INTERVAL + late;
    throttle.sent(went_out);
    assert!(!throttle.admit(start + INTERVAL * 2));
    assert!(!throttle.admit(went_out + INTERVAL - Duration::from_nanos(1)));
    // An instant before the last one does not move the limiter back.
    throttle.sent(start);
    assert!(!throttle.admit(went_out + INTERVAL - Duration::from_nanos(1)));
    assert!(throttle.admit(went_out + INTERVAL));
}

#[test]
fn an_update_that_must_go_out_after_a_quiet_spell_counts_from_now() {
    let start = Instant::now();
    let soon = Duration::from_millis(100);
    let mut throttle = Throttle::new(INTERVAL);
    assert_eq!(throttle.reserve(start), Duration::ZERO);
    // A second later the interval after the last update is long over: the update goes
    // out at once and holds back the next ones from now, not from the end of that
    // interval.
    let late = start + SECOND;
    assert_eq!(throttle.reserve(late), Duration::ZERO);
    assert!(!throttle.admit(late + soon));
    assert!(!throttle.admit(late + INTERVAL - Duration::from_nanos(1)));
    assert_eq!(throttle.reserve(late + soon), INTERVAL - soon);
}

#[test]
fn an_instant_going_back_lets_nothing_through_and_does_not_panic() {
    let start = Instant::now() + SECOND;
    let mut throttle = Throttle::new(INTERVAL);
    assert!(throttle.admit(start));
    let back = start - SECOND;
    assert!(!throttle.admit(back));
    assert!(!throttle.admit(start - Duration::from_nanos(1)));
    // The update that must go out waits until an interval after the last one.
    assert_eq!(throttle.reserve(back), SECOND + INTERVAL);
    assert!(!throttle.admit(start + INTERVAL));
    assert!(throttle.admit(start + INTERVAL * 2));
}
