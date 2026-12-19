//! A bounded counter for an explicitly selected, read-only remote. Never
//! generates input, translates characters or infers isolation from evidence.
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
    /// Active press at this moment.
    pub fn held(&self) -> bool {
        self.since.is_some()
    }
}

/// One short practice window. Monotonic timestamps are relative to its start.
pub struct Practice {
    generation: u64,
    hold_ms: u64,
    last: u64,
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
        let c = self.counts.get_mut(key)?;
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
    /// Return aggregate observations only.
    pub fn rows(&self) -> impl Iterator<Item = (&'static str, Count)> + '_ {
        KEYS.iter().map(|key| (*key, self.counts[key]))
    }
    /// Stop without inventing releases or crediting an incomplete pair.
    pub fn stop(&mut self) {
        self.active = false;
        for c in self.counts.values_mut() {
            c.since = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
