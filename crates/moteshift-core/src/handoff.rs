//! Ownership transfer for one confirmed voice operation. The adapter
//! separately checks the view, caller token, endpoint and cancellation gate.
use std::time::{Duration, Instant};

#[cfg_attr(test, derive(Clone, PartialEq, Eq, Hash))]
enum Phase {
    Offered,
    Awaiting((String, u32)),
    Closed,
}

/// A nonrenewable offer. Only the exact bound attempt can consume it.
/// Callers supply nondecreasing instants from the same clock. When a lease
/// expires, cancel it to recover the identity of the job that must stop.
#[cfg_attr(test, derive(Clone, PartialEq, Eq, Hash))]
pub struct Handoff {
    phase: Phase,
    until: Instant,
}

impl Handoff {
    /// An unanswered start remains cancellable for at most twelve seconds.
    pub fn offer(now: Instant) -> Self {
        Self {
            phase: Phase::Offered,
            until: now + Duration::from_secs(12),
        }
    }
    /// The original sample's lifetime also bounds a manual retry.
    pub fn restrict(&mut self, limit: Instant) {
        self.until = self.until.min(limit);
    }
    /// First instant at which binding and acceptance are forbidden.
    pub fn deadline(&self) -> Instant {
        self.until
    }
    /// A closed offer cannot be restarted even with its old token.
    pub fn valid(&self, now: Instant) -> bool {
        !matches!(self.phase, Phase::Closed) && now < self.until
    }
    /// Bind once before any take or transfer can begin. This does not
    /// authorize service I/O or override a stopped worker permit.
    pub fn bind(&mut self, job: &str, attempt: u32, now: Instant) -> bool {
        if !matches!(self.phase, Phase::Offered)
            || !self.valid(now)
            || job.is_empty()
            || attempt == 0
        {
            return false;
        }
        self.phase = Phase::Awaiting((job.to_owned(), attempt));
        true
    }
    /// Identity for the pending receipt, retained even at expiry for cleanup.
    pub fn binding(&self) -> Option<&(String, u32)> {
        match &self.phase {
            Phase::Awaiting(v) => Some(v),
            _ => None,
        }
    }
    /// Transfer stop responsibility to the identified job's own controls.
    /// A duplicate, late or unrelated reply grants no authority.
    pub fn accept(&mut self, job: &str, attempt: u32, now: Instant) -> bool {
        if !self.valid(now)
            || !self
                .binding()
                .is_some_and(|(id, n)| job == id && *n == attempt)
        {
            return false;
        }
        self.phase = Phase::Closed;
        true
    }
    /// Retire the offer and return at most one job to stop. After a
    /// successful handoff an old cancel must never affect the live job.
    pub fn cancel(&mut self) -> Option<(String, u32)> {
        match std::mem::replace(&mut self.phase, Phase::Closed) {
            Phase::Awaiting(v) => Some(v),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bound_to_the_original_sample_even_if_a_prompt_consumes_the_remaining_second() {
        let recorded = Instant::now();
        let second = |n| recorded + Duration::from_secs(n);
        let mut p = Handoff::offer(second(299));
        p.restrict(second(300));
        p.restrict(second(312));
        assert_eq!(p.deadline(), second(300));
        assert!(p.bind("sample", 2, second(299)));
        assert!(!p.valid(second(300)) && !p.accept("sample", 2, second(301)));
        assert_eq!(p.cancel(), Some(("sample".into(), 2)));
        assert!(p.cancel().is_none());
    }
    #[test]
    fn every_six_event_order_preserves_at_most_one_start_and_one_owner() {
        let begin = Instant::now();
        for mut sequence in 0..6_u32.pow(6) {
            let mut p = Handoff::offer(begin);
            let mut now = begin;
            let mut started = false;
            let mut ended = false;
            let mut claimed = 0;
            let mut stopped = 0;
            for _ in 0..6 {
                let step = sequence % 6;
                sequence /= 6;
                let open = now == begin && !ended;
                match step {
                    0 => {
                        let ok = p.bind("a", 2, now);
                        assert_eq!(ok, open && !started);
                        started |= ok;
                    }
                    1 => {
                        let ok = p.accept("a", 2, now);
                        assert_eq!(ok, open && started);
                        claimed += usize::from(ok);
                        ended |= ok;
                    }
                    2 => {
                        let target = p.cancel();
                        assert_eq!(target.is_some(), started && !ended);
                        if let Some((id, n)) = target {
                            assert_eq!((id.as_str(), n), ("a", 2));
                            stopped += 1;
                        }
                        ended = true;
                    }
                    3 => assert!(!p.accept("a", 1, now)),
                    4 => assert!(!p.accept("b", 2, now)),
                    _ => now = begin + Duration::from_secs(12),
                }
                assert_eq!(p.binding().is_some(), started && !ended);
                assert_eq!(p.valid(now), now == begin && !ended);
                assert!(claimed + stopped <= 1);
            }
            stopped += usize::from(p.cancel().is_some());
            assert_eq!(claimed + stopped, usize::from(started));
        }
    }
}
