//! A bounded counter for an explicitly selected, read-only remote. Never
//! generates input, translates characters or infers isolation from evidence.
pub mod gate;
use std::collections::BTreeMap;

/// The allowlist only describes candidate positions. Power is never probed.
pub const KEYS: [&str; 12] = [
    "up",
    "down",
    "left",
    "right",
    "ok",
    "back",
    "home",
    "menu",
    "voice",
    "volumeUp",
    "volumeDown",
    "tv",
];

/// Aggregate counters, no event history, identifiers or raw key values.
#[derive(Default, Copy, Clone, Eq, PartialEq, Debug)]
pub struct Count {
    /// Distinct new presses, excluding repeats.
    pub presses: u32,
    /// Complete down/up pairs.
    pub pairs: u32,
    /// Repeated down without an intervening release.
    pub repeated: u32,
    /// Up without a matching down.
    pub orphan: u32,
    /// Complete pairs that exceeded the current hold threshold.
    pub long: u32,
    /// Last completed duration, milliseconds.
    pub duration: Option<u64>,
    since: Option<u64>,
}
impl Count {
    /// Presses without an observed release. Stopping never fabricates a pair.
    pub fn unmatched(self) -> u32 {
        self.presses.saturating_sub(self.pairs)
    }
    /// Active press at this moment.
    pub fn held(&self) -> bool {
        self.since.is_some()
    }
}

/// Counts are descriptive only. A complete pair is not proof of isolation
/// or a record of the command that the operating system may have performed.
#[derive(Default, Copy, Clone, Debug, Eq, PartialEq)]
pub struct Summary {
    /// Number of candidate positions with at least one complete pair.
    pub positions: u64,
    /// Distinct presses, excluding repeat events.
    pub presses: u64,
    /// Fully paired presses.
    pub pairs: u64,
    /// Additional downs while held.
    pub repeats: u64,
    /// Paired presses that reached the hold threshold.
    pub long: u64,
    /// Downs without a paired up.
    pub missing_up: u64,
    /// Ups without a paired down.
    pub missing_down: u64,
}

/// Native release and observation eligibility are separate facts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Completion {
    /// Requested review, confirmed release, and the same eligible observation.
    Verified,
    /// Released but discarded, incomplete or interrupted.
    Interrupted,
    /// A clean release was not confirmed. The host must not rearm.
    Uncertain,
}
impl Completion {
    /// Only an explicit positive response can preserve the sample.
    pub fn from_evidence(requested: bool, released: bool, eligible: bool) -> Self {
        if !released {
            Self::Uncertain
        } else if requested && eligible {
            Self::Verified
        } else {
            Self::Interrupted
        }
    }
}

// Only the tail of this one device stream matters. Another key, a
// repeated down, an overlapping hold or an orphan release breaks a pair.
#[derive(Clone, Copy, Default)]
enum ShortPress {
    #[default]
    None,
    Down(&'static str, Option<u64>),
    Up(&'static str, Option<u64>),
}

/// One short practice window. Monotonic timestamps are relative to its start.
pub struct Practice {
    generation: u64,
    hold_ms: u64,
    last: u64,
    recent: ShortPress,
    counts: BTreeMap<&'static str, Count>,
    active: bool,
}
impl Practice {
    /// Invalid epochs and thresholds never activate a device.
    pub fn new(generation: u64, hold_ms: u64) -> Option<Self> {
        (generation != 0 && (300..=1500).contains(&hold_ms)).then(|| Self {
            generation,
            hold_ms,
            last: 0,
            recent: ShortPress::None,
            counts: KEYS.iter().map(|key| (*key, Count::default())).collect(),
            active: true,
        })
    }
    /// Observe only this generation. A negative time, timeout, device change
    /// or loss of foreground must not later become a valid release.
    pub fn observe(&mut self, generation: u64, ms: u64, key: &str, down: bool) -> Option<Count> {
        if generation != self.generation || !self.active {
            return None;
        }
        if ms < self.last || ms >= 60000 {
            self.stop();
            return None;
        }
        let (&position, _) = self.counts.get_key_value(key)?;
        // A voice edge can be counted but must not start or complete
        // double-press timing. It breaks any pending comparison.
        let clean_start = down && position != "voice" && !self.counts.values().any(Count::held);
        let c = self.counts.get_mut(key)?;
        self.recent = match (down, c.since) {
            (true, None) if clean_start => {
                let gap = match self.recent {
                    ShortPress::Up(previous, _) if previous == position => Some(ms - self.last),
                    _ => None,
                };
                ShortPress::Down(position, gap)
            }
            (false, Some(at)) if ms - at < self.hold_ms => match self.recent {
                ShortPress::Down(previous, gap) if previous == position => {
                    ShortPress::Up(position, gap)
                }
                _ => ShortPress::None,
            },
            _ => ShortPress::None,
        };
        self.last = ms;
        match (down, c.since) {
            (true, None) => {
                c.presses = c.presses.saturating_add(1);
                c.since = Some(ms);
            }
            (true, Some(_)) => c.repeated = c.repeated.saturating_add(1),
            (false, None) => c.orphan = c.orphan.saturating_add(1),
            (false, Some(at)) => {
                c.pairs = c.pairs.saturating_add(1);
                c.duration = Some(ms - at);
                c.since = None;
                if ms - at >= self.hold_ms {
                    c.long = c.long.saturating_add(1);
                }
            }
        }
        Some(*c)
    }
    /// Return the release-to-press gap only when the latest two observed
    /// short presses were complete, adjacent and unambiguous. Never implies
    /// a double-click action. Voice is excluded. A verified finish preserves a completed sample.
    pub fn recent_gap(&self) -> Option<(&'static str, u64)> {
        match self.recent {
            ShortPress::Up(key, Some(gap)) => Some((key, gap)),
            _ => None,
        }
    }
    /// Whether this observation can accept more events.
    pub fn active(&self) -> bool {
        self.active
    }
    /// Recompute the totals from fixed positions, without recording a trace.
    pub fn summary(&self) -> Summary {
        let mut total = Summary::default();
        for (_, v) in self.rows() {
            total.positions += u64::from(v.pairs > 0);
            total.presses += u64::from(v.presses);
            total.pairs += u64::from(v.pairs);
            total.repeats += u64::from(v.repeated);
            total.long += u64::from(v.long);
            total.missing_up += u64::from(v.unmatched());
            total.missing_down += u64::from(v.orphan);
        }
        total
    }
    /// Return aggregate observations only.
    pub fn rows(&self) -> impl Iterator<Item = (&'static str, Count)> + '_ {
        KEYS.iter().map(|key| (*key, self.counts[key]))
    }
    /// Retire this observation. Only its first, verified close in the
    /// original live context may yield a review. A readback is not a close.
    pub fn finish(&mut self, end: Completion, same_context: bool) -> bool {
        let review = self.active && end == Completion::Verified && same_context;
        let previous = self.recent;
        self.stop();
        if review && matches!(previous, ShortPress::Up(_, Some(_))) {
            self.recent = previous;
        }
        review
    }

    /// Discard timing without inventing releases or crediting an incomplete pair.
    pub fn stop(&mut self) {
        self.active = false;
        self.recent = ShortPress::None;
        for c in self.counts.values_mut() {
            c.since = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gap_matches_the_tail_of_an_independent_trace() {
        // The test may keep a trace. Production retains only a fixed-size
        // state and the latest interval. Exercise all 7^6 orderings.
        for mut code in 0..7_u32.pow(6) {
            let Some(mut p) = Practice::new(1, 500) else {
                panic!("fixture")
            };
            let (mut running, mut now) = (true, 0);
            let mut raw = Vec::new();
            let mut pressed = [false; 2];
            for _ in 0..6 {
                let step = code % 7;
                code /= 7;
                match step {
                    0..=3 => {
                        let i = (step / 2) as usize;
                        let key = ["ok", "up"][i];
                        let down = step % 2 == 0;
                        p.observe(1, now, key, down);
                        if running {
                            raw.push((key, down, now, pressed == [false; 2]));
                            pressed[i] = down;
                        }
                    }
                    4 => {
                        p.observe(2, now, "ok", false);
                    }
                    5 => {
                        p.stop();
                        running = false;
                    }
                    _ => now += 400,
                }
                let expected = match raw.as_slice() {
                    [
                        ..,
                        (a, true, t0, true),
                        (b, false, t1, _),
                        (c, true, t2, _),
                        (d, false, t3, _),
                    ] if a == b && b == c && c == d && t1 - t0 < 500 && t3 - t2 < 500 => {
                        Some((*a, t2 - t1))
                    }
                    _ => None,
                };
                assert_eq!(
                    p.recent_gap(),
                    if running { expected } else { None },
                    "{raw:?}"
                );
                now += 50;
            }
        }
    }

    #[test]
    fn candidate_positions_cannot_pair_across_keys_or_with_voice() {
        for a in KEYS {
            for b in KEYS {
                let Some(mut p) = Practice::new(1, 500) else {
                    panic!("fixture")
                };
                for (at, key, down) in [
                    (10, a, true),
                    (60, a, false),
                    (160, b, true),
                    (200, b, false),
                ] {
                    p.observe(1, at, key, down);
                }
                assert_eq!(p.summary().pairs, 2);
                assert_eq!(
                    p.recent_gap(),
                    (a == b && a != "voice").then_some((a, 100)),
                    "{a} then {b}"
                );
            }
        }
    }

    #[test]
    fn only_complete_short_presses_can_supply_a_local_gap() {
        let sequence = |gap, first, second| {
            let Some(mut p) = Practice::new(1, 500) else {
                panic!("fixture")
            };
            for (at, down) in [
                (0, true),
                (first, false),
                (first + gap, true),
                (first + gap + second, false),
            ] {
                p.observe(1, at, "ok", down);
            }
            p
        };
        for gap in [0, 1, 249, 250, 251, 500, 5100] {
            let mut p = sequence(gap, 499, 499);
            assert_eq!(p.recent_gap(), Some(("ok", gap)));
            assert!(p.finish(Completion::Verified, true));
            assert_eq!(p.recent_gap(), Some(("ok", gap)));
            for (end, current) in [
                (Completion::Interrupted, true),
                (Completion::Uncertain, true),
                (Completion::Verified, false),
            ] {
                let mut invalid = sequence(gap, 499, 499);
                assert!(!invalid.finish(end, current));
                assert_eq!(invalid.recent_gap(), None);
                assert!(!invalid.finish(Completion::Verified, true));
                assert_eq!(invalid.recent_gap(), None);
            }
            assert_eq!(sequence(gap, 500, 499).recent_gap(), None);
            assert_eq!(sequence(gap, 499, 500).recent_gap(), None);
        }
        for at in [1, 60000] {
            let mut p = sequence(250, 40, 50);
            p.observe(1, at, "ok", true);
            assert!(!p.active() && p.recent_gap().is_none());
        }
        let mut p = sequence(250, 40, 50);
        p.observe(1, 350, "ok", true);
        assert_eq!(p.recent_gap(), None);
        p.observe(1, 351, "ok", false);
        assert_eq!(p.recent_gap(), Some(("ok", 10)));
        p.observe(1, 360, "ok", false);
        assert_eq!(p.recent_gap(), None);
    }
    #[test]
    fn every_pair_of_closure_decisions_is_single_use() {
        let signals =
            |mask: u8| Completion::from_evidence(mask & 1 != 0, mask & 2 != 0, mask & 4 != 0);
        for first in 0u8..16 {
            for second in 0u8..16 {
                let Some(mut p) = Practice::new(1, 500) else {
                    panic!("fixture")
                };
                p.observe(1, 0, "ok", true);
                let outcome = signals(first);
                assert_eq!(outcome == Completion::Uncertain, first & 2 == 0);
                assert_eq!(p.finish(outcome, first & 8 != 0), first == 15);
                assert!(p.observe(1, 5, "ok", false).is_none());
                assert!(!p.finish(signals(second), second & 8 != 0));
                assert_eq!(p.summary().missing_up, 1);
                assert_eq!(p.summary().pairs, 0);
            }
        }
    }

    #[test]
    fn all_six_event_observations_match_an_independent_pair_counter() {
        // Current down/up, late old-device up, unsupported power, second
        // position and explicit stop. Advance via synthetic monotonic time.
        for mut code in 0..6_u32.pow(6) {
            let Some(mut p) = Practice::new(1, 500) else {
                panic!("fixture")
            };
            let (mut down, mut other) = (None, false);
            let mut summary = Summary::default();
            let mut running = true;
            for i in 0..6_u64 {
                let step = code % 6;
                code /= 6;
                let ms = i * 250;
                match step {
                    0 => {
                        p.observe(1, ms, "ok", true);
                        if running {
                            if down.is_some() {
                                summary.repeats += 1;
                            } else {
                                summary.presses += 1;
                                down = Some(ms);
                            }
                        }
                    }
                    1 => {
                        p.observe(1, ms, "ok", false);
                        if running {
                            if let Some(time) = down.take() {
                                summary.pairs += 1;
                                summary.long += u64::from(ms - time >= 500);
                            } else {
                                summary.missing_down += 1;
                            }
                        }
                    }
                    2 => {
                        p.observe(2, ms, "ok", false);
                    }
                    3 => {
                        p.observe(1, ms, "power", true);
                    }
                    4 => {
                        p.observe(1, ms, "up", true);
                        if running {
                            if other {
                                summary.repeats += 1;
                            } else {
                                summary.presses += 1;
                                other = true;
                            }
                        }
                    }
                    _ => {
                        p.stop();
                        running = false;
                    }
                }
                summary.positions = u64::from(summary.pairs > 0);
                summary.missing_up = u64::from(down.is_some()) + u64::from(other);
                assert_eq!(p.summary(), summary);
                assert_eq!(p.active(), running);
            }
            p.stop();
            assert_eq!(p.summary(), summary);
        }
    }
    #[test]
    fn only_balanced_presses_from_this_remote_contribute() {
        let Some(mut p) = Practice::new(8, 500) else {
            panic!("setup")
        };
        assert!(p.observe(7, 10, "ok", true).is_none());
        assert!(p.observe(8, 11, "a", true).is_none());
        assert!(p.observe(8, 12, "power", true).is_none());
        assert!(p.observe(8, 35, "ok", true).is_some_and(|c| c.held()));
        p.observe(8, 36, "ok", true);
        p.observe(8, 535, "ok", false);
        p.observe(8, 536, "ok", false);
        let Some((_, row)) = p.rows().find(|(name, _)| *name == "ok") else {
            panic!("row")
        };
        assert_eq!(
            (
                row.presses,
                row.repeated,
                row.orphan,
                row.pairs,
                row.long,
                row.duration
            ),
            (1, 1, 1, 1, 1, Some(500))
        );
        assert!(p.observe(8, 59999, "up", true).is_some());
        assert!(p.observe(8, 60000, "up", false).is_none());
        assert!(p.rows().all(|(_, c)| !c.held()));
        assert!(p.observe(8, 10, "ok", false).is_none());
    }
}
