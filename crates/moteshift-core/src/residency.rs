//! Lifetime of an empty workspace after a user-initiated close. The adapter
//! must establish that there is no pending input, retained work or live grant
//! both before the close and when the event queue is drained.
use std::time::{Duration, Instant};

/// Only the regular profile reuses a process briefly after a clean close.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Mode {
    /// Preserve the original foreground process until explicit exit.
    Single,
    /// Keep recent workspaces warm before returning to the resident menu.
    Regular,
    /// Return an empty workspace immediately.
    Light,
}

/// At most one retirement is pending. A deadline only wakes the event loop,
/// it never authorizes discarding a document by itself.
#[derive(Default)]
pub struct Grace {
    pending: Option<(u64, Instant)>,
}

impl Grace {
    /// Record an explicit, completed close. Return true for immediate release.
    pub fn closed(&mut self, mode: Mode, clean: bool, generation: u64, now: Instant) -> bool {
        self.cancel();
        if !clean {
            return false;
        }
        match mode {
            Mode::Single => false,
            Mode::Regular => {
                self.pending = now
                    .checked_add(Duration::from_secs(3))
                    .map(|t| (generation, t));
                false
            }
            Mode::Light => true,
        }
    }

    /// Next possible retirement, using the host monotonic clock.
    pub fn deadline(&self) -> Option<Instant> {
        self.pending.map(|(_, due)| due)
    }

    /// A new interaction invalidates any previous close.
    pub fn cancel(&mut self) {
        self.pending = None;
    }

    /// Check again after queued events. A changed or busy workspace must
    /// close explicitly again even if it later becomes empty.
    pub fn release(&mut self, generation: u64, clean: bool, now: Instant) -> bool {
        let Some((owner, due)) = self.pending else {
            return false;
        };
        if !clean || owner != generation {
            self.cancel();
            return false;
        }
        if now < due {
            return false;
        }
        self.cancel();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quiet_close_has_no_early_or_duplicate_release() {
        let at = Instant::now();
        for mode in [Mode::Regular, Mode::Light, Mode::Single] {
            for allowed in [false, true] {
                let mut delay = Grace::default();
                let immediate = delay.closed(mode, allowed, 7, at);
                assert_eq!(immediate, allowed && mode == Mode::Light);
                let warm = allowed && mode == Mode::Regular;
                assert_eq!(
                    delay.deadline(),
                    warm.then_some(at + Duration::from_secs(3))
                );
                assert!(!delay.release(7, true, at + Duration::from_millis(2999)));
                assert_eq!(delay.release(7, true, at + Duration::from_secs(3)), warm);
                assert!(!delay.release(7, true, at + Duration::from_secs(4)));
            }
        }
    }

    #[test]
    fn every_interrupt_or_new_generation_needs_a_new_close() {
        let at = Instant::now();
        for mut order in 0..6_u32.pow(6) {
            let mut grace = Grace::default();
            let mut generation = 1;
            let mut waiting = None;
            for tick in 0..6 {
                let now = at + Duration::from_secs(tick);
                match order % 6 {
                    0 | 1 => {
                        let clean = order % 6 == 0;
                        assert!(!grace.closed(Mode::Regular, clean, generation, now));
                        waiting = clean.then_some(tick);
                    }
                    2 => {
                        generation += 1;
                        assert!(!grace.release(generation, true, now));
                        waiting = None;
                    }
                    3 => {
                        assert!(!grace.release(generation, false, now));
                        waiting = None;
                    }
                    4 => {
                        grace.cancel();
                        waiting = None;
                    }
                    _ => {
                        let due = waiting.is_some_and(|close| tick - close >= 3);
                        assert_eq!(grace.release(generation, true, now), due);
                        if due {
                            waiting = None;
                        }
                    }
                }
                assert_eq!(
                    grace.deadline(),
                    waiting.map(|close| at + Duration::from_secs(close + 3))
                );
                order /= 6;
            }
        }
    }
}
