//! One offer, one owner. The reference only compares ordinal positions on
//! a finite clock. The actual policy receives real monotonic instants.
use super::{Checks, explore, require, verified};
use crate::handoff::Handoff;
use std::time::{Duration, Instant};

const TICKS: [u64; 11] = [
    0, 4_999, 5_000, 5_001, 7_999, 8_000, 8_001, 11_999, 12_000, 12_001, 15_000,
];
const SAMPLE: usize = 2;
const INTERMEDIATE: usize = 5;
const OFFER: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    First,
    Retry,
    Other,
    OtherRetry,
    Empty,
    Zero,
}

impl Key {
    fn values(self) -> (&'static str, u32) {
        match self {
            Self::First => ("a", 1),
            Self::Retry => ("a", 2),
            Self::Other => ("b", 1),
            Self::OtherRetry => ("b", 2),
            Self::Empty => ("", 1),
            Self::Zero => ("a", 0),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Limit {
    AlreadyExpired,
    Earlier,
    Intermediate,
    Later,
}

#[derive(Clone, Copy, Debug)]
enum Event {
    Bind(Key),
    Accept(Key),
    Cancel,
    Restrict(Limit),
    Advance,
}

// Once retired we still distinguish a job that took ownership from one
// that was stopped. Neither can return to a pending state.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Owner {
    Offer,
    Pending(Key),
    Transferred,
    Retired,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct State {
    actual: Handoff,
    owner: Owner,
    now: usize,
    until: usize,
}

impl State {
    fn pending(&self) -> Option<Key> {
        if let Owner::Pending(key) = self.owner {
            Some(key)
        } else {
            None
        }
    }

    fn check(&self, start: Instant) -> Result<(), &'static str> {
        let expected =
            matches!(self.owner, Owner::Offer | Owner::Pending(_)) && self.now < self.until;
        let at = start + Duration::from_millis(TICKS[self.now]);
        require(
            self.actual.deadline() == start + Duration::from_millis(TICKS[self.until]),
            "sample lifetime changed",
        )?;
        require(
            self.actual.valid(at) == expected,
            "expired or closed offer changed eligibility",
        )?;
        let current = self.actual.binding().map(|(name, n)| (name.as_str(), *n));
        require(
            current == self.pending().map(Key::values),
            "pending stop responsibility changed",
        )
    }

    fn apply(&mut self, start: Instant, event: Event) -> Checks {
        let at = start + Duration::from_millis(TICKS[self.now]);
        let pending = self.pending();
        let timely = self.now < self.until;
        // Bits are checked independently by the external runner. Require both
        // live and stale edges so an implementation rejecting everything fails.
        let witnessed = match event {
            Event::Bind(key) => {
                let (job, n) = key.values();
                let expected = timely
                    && self.owner == Owner::Offer
                    && matches!(key, Key::First | Key::Retry | Key::Other | Key::OtherRetry);
                require(
                    self.actual.bind(job, n, at) == expected,
                    "incorrect binding",
                )?;
                if expected {
                    self.owner = Owner::Pending(key);
                    1
                } else if self.owner == Owner::Offer && timely {
                    if key == Key::Empty { 2 } else { 1 << 21 }
                } else if pending.is_some() && timely {
                    4
                } else {
                    0
                }
            }
            Event::Accept(key) => {
                let (job, n) = key.values();
                let expected = timely && pending == Some(key);
                require(
                    self.actual.accept(job, n, at) == expected,
                    "incorrect handoff",
                )?;
                if expected {
                    self.owner = Owner::Transferred;
                    match key {
                        Key::First => 1 << 3,
                        Key::Retry => 1 << 4,
                        Key::Other => 1 << 5,
                        Key::OtherRetry => 1 << 20,
                        _ => return Err("invalid identity accepted"),
                    }
                } else {
                    match (self.owner, key) {
                        (Owner::Pending(want), got) if want == got && !timely => 1 << 6,
                        (Owner::Pending(Key::Retry), Key::First) if timely => 1 << 7,
                        (Owner::Pending(Key::First), Key::Other) if timely => 1 << 8,
                        (Owner::Transferred, _) => 1 << 9,
                        (Owner::Retired, _) => 1 << 10,
                        _ => 0,
                    }
                }
            }
            Event::Cancel => {
                let stopped = self.actual.cancel();
                require(
                    stopped.as_ref().map(|(s, n)| (s.as_str(), *n)) == pending.map(Key::values),
                    "lost, duplicate or retargeted stop",
                )?;
                let result = match self.owner {
                    Owner::Pending(_) if !timely => 1 << 11,
                    Owner::Pending(_) => 1 << 12,
                    Owner::Transferred => 1 << 13,
                    Owner::Retired => 1 << 14,
                    Owner::Offer => 1 << 15,
                };
                if self.owner != Owner::Transferred {
                    self.owner = Owner::Retired;
                }
                result
            }
            Event::Restrict(limit) => {
                let (seconds, seen) = match limit {
                    Limit::AlreadyExpired => {
                        self.until = 0;
                        (0, 0)
                    }
                    Limit::Earlier => {
                        let shrinks = self.until == INTERMEDIATE || self.until == OFFER;
                        if shrinks {
                            self.until = SAMPLE;
                        }
                        (
                            5,
                            if pending.is_some() && timely && shrinks {
                                1 << 16
                            } else {
                                0
                            },
                        )
                    }
                    Limit::Intermediate => {
                        if self.until == OFFER {
                            self.until = INTERMEDIATE;
                        }
                        // 12 -> 5 -> 8 must still expire at 5.
                        (
                            8,
                            if pending.is_some() && self.until == SAMPLE && timely {
                                1 << 22
                            } else {
                                0
                            },
                        )
                    }
                    Limit::Later => (
                        15,
                        if pending.is_some() && self.until == SAMPLE {
                            1 << 17
                        } else {
                            0
                        },
                    ),
                };
                self.actual.restrict(start + Duration::from_secs(seconds));
                seen
            }
            Event::Advance => {
                if self.now + 1 < TICKS.len() {
                    self.now += 1;
                }
                if self.now == self.until && pending.is_some() {
                    match self.until {
                        OFFER => 1 << 18,
                        INTERMEDIATE => 1 << 23,
                        SAMPLE => 1 << 19,
                        _ => 0,
                    }
                } else {
                    0
                }
            }
        };
        Ok(witnessed)
    }
}

#[test]
fn same_attempt_hands_off_or_returns_once() -> Result<(), String> {
    use Event::*;
    use Key::*;
    let events = [
        Bind(First),
        Bind(Retry),
        Bind(Other),
        Bind(OtherRetry),
        Bind(Empty),
        Bind(Zero),
        Accept(First),
        Accept(Retry),
        Accept(Other),
        Accept(OtherRetry),
        Accept(Empty),
        Accept(Zero),
        Cancel,
        Restrict(Limit::AlreadyExpired),
        Restrict(Limit::Earlier),
        Restrict(Limit::Intermediate),
        Restrict(Limit::Later),
        Advance,
    ];
    let start = Instant::now();
    let initial = State {
        actual: Handoff::offer(start),
        owner: Owner::Offer,
        now: 0,
        until: OFFER,
    };
    let facts = explore(
        initial,
        &events,
        |s| s.check(start),
        |s, e| s.apply(start, e),
    )?;
    verified("handoff", facts, events.len(), 0xffffff)
}
