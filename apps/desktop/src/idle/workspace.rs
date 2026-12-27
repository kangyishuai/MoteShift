//! A fixed numeric stream used only by the hidden ordinary-mode test.
//! Live workers have neither the reporting flag nor a reopen command.
use crate::session::native;
use moteshift::storage::Result;
use serde_json::{Value, json};
use std::io::{Read, Write};

use std::time::{Duration, Instant};

/// A second clock check for the synthetic worker only. Independent from the
/// production timer so a shorter grace period cannot silently pass the trial.
#[derive(Default)]
pub(crate) struct Retention(Option<(u64, Instant)>);

impl Retention {
    pub(crate) fn close(&mut self, generation: u64, now: Instant) -> bool {
        self.0.replace((generation, now)).is_none()
    }
    pub(crate) fn reuse(&mut self, generation: u64, now: Instant) -> bool {
        self.0.take().is_some_and(|(owner, at)| {
            owner == generation
                && now
                    .checked_duration_since(at)
                    .is_some_and(|t| t < Duration::from_secs(3))
        })
    }
    pub(crate) fn released(&self, generation: u64, now: Instant) -> bool {
        self.0.is_some_and(|(owner, at)| {
            owner == generation && now.duration_since(at) >= Duration::from_secs(3)
        })
    }
}

const BAD: &str = "窗口计量不完整";
pub(crate) const OPEN: u8 = b'O';
pub(crate) const CLOSED: u8 = b'C';
pub(crate) const LEAVING: u8 = b'E';

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Usage {
    cpu: u64,
    private: u64,
    resident: u64,
}

pub(crate) fn send(stage: u8, generation: u64) -> Result<()> {
    let snapshot = native(json!({"type":"measureHost"}))?;
    let value = Usage::from_snapshot(&snapshot)?;
    let n = u8::try_from(generation).map_err(|_| BAD)?;
    let mut out = std::io::stdout().lock();
    out.write_all(&value.encode(stage, n))
        .and_then(|_| out.flush())
        .map_err(|_| BAD)
}

impl Usage {
    fn from_snapshot(value: &Value) -> Result<Self> {
        let data = Self {
            cpu: value["cpu_us"].as_u64().ok_or(BAD)?,
            private: value["private_bytes"].as_u64().ok_or(BAD)?,
            resident: value["resident_bytes"].as_u64().ok_or(BAD)?,
        };
        data.valid().then_some(data).ok_or(BAD)
    }
    fn valid(&self) -> bool {
        self.private != 0 && self.resident != 0
    }

    fn encode(self, stage: u8, n: u8) -> [u8; 26] {
        let mut bytes = [0; 26];
        bytes[0] = stage;
        bytes[1] = n;
        bytes[2..10].copy_from_slice(&self.cpu.to_le_bytes());
        bytes[10..18].copy_from_slice(&self.private.to_le_bytes());
        bytes[18..].copy_from_slice(&self.resident.to_le_bytes());
        bytes
    }
    pub(crate) fn read(stream: &mut impl Read, stage: u8, n: u8) -> Result<Self> {
        let mut bytes = [0; 26];
        stream.read_exact(&mut bytes).map_err(|_| BAD)?;
        if bytes[0] != stage || bytes[1] != n {
            return Err(BAD);
        }
        let number =
            |v: &[u8]| -> Result<u64> { Ok(u64::from_le_bytes(v.try_into().map_err(|_| BAD)?)) };
        let sample = Self {
            cpu: number(&bytes[2..10])?,
            private: number(&bytes[10..18])?,
            resident: number(&bytes[18..])?,
        };
        sample.valid().then_some(sample).ok_or(BAD)
    }
}

/// Keep the CPU already spent by retired workers, but only charge their
/// memory until the coordinator has confirmed process exit.
#[derive(Default)]
pub(super) struct Accounting {
    completed: u64,
    runs: u8,
    current: Option<Usage>,
}

impl Accounting {
    pub(super) fn finished(&self) -> bool {
        self.runs == 2 && self.current.is_none()
    }

    pub(super) fn observe(&mut self, usage: Usage) -> Result<()> {
        if let Some(prev) = self.current {
            if usage.cpu < prev.cpu {
                return Err(BAD);
            }
        } else {
            if self.runs >= 2 {
                return Err(BAD);
            }
            self.runs += 1;
        }
        self.current = Some(usage);
        Ok(())
    }
    pub(super) fn exited(&mut self, last: Usage) -> Result<()> {
        if self.current.is_none_or(|s| last.cpu < s.cpu) {
            return Err(BAD);
        }
        self.completed = self.completed.checked_add(last.cpu).ok_or(BAD)?;
        self.current = None;
        Ok(())
    }
    pub(super) fn combine(&self, stage: &str, closed: u8, result: &mut Value) -> Result<()> {
        let expected = match stage {
            "baseline" if self.runs == 0 => 0,
            "idle" if self.runs == 1 => 0,
            "open" if closed < super::OPENINGS => 1,
            "closed" if closed <= super::OPENINGS => 1,
            "open" | "closed" => 2,
            _ => return Err(BAD),
        };
        if expected != self.current.map_or(0, |_| self.runs) {
            return Err(BAD);
        }
        let usage = self.current;
        let cpu = self
            .completed
            .checked_add(usage.map_or(0, |u| u.cpu))
            .ok_or(BAD)?;
        result["workspace_run"] = json!(expected);
        for (key, add) in [
            ("cpu_us", cpu),
            ("private_bytes", usage.map_or(0, |u| u.private)),
            ("resident_bytes", usage.map_or(0, |u| u.resident)),
        ] {
            let total = result[key]
                .as_u64()
                .and_then(|v| v.checked_add(add))
                .ok_or(BAD)?;
            result[key] = json!(total);
            result[format!("workspace_{key}")] = json!(add);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_probe_rejects_a_short_hold_or_a_late_reuse() {
        let mut time = Retention::default();
        let at = Instant::now();
        let early = at + Duration::from_millis(2999);
        let due = at + Duration::from_secs(3);
        assert!(time.close(1, at));
        assert!(!time.released(1, early));
        assert!(time.reuse(1, early));
        assert!(!time.released(1, due));
        assert!(time.close(2, at));
        assert!(time.released(2, due));
        assert!(!time.released(1, due));
        assert!(!time.reuse(2, due));
    }

    const FIRST: Usage = Usage {
        cpu: 620,
        private: 1500,
        resident: 3800,
    };
    fn host() -> Value {
        json!({"cpu_us":300,"private_bytes":400,"resident_bytes":500})
    }

    #[test]
    fn reports_cannot_skip_an_open_or_mix_two_lifetimes() -> Result<()> {
        for phase in [OPEN, CLOSED, LEAVING] {
            let bytes = FIRST.encode(phase, 30);
            assert_eq!(Usage::read(&mut &bytes[..], phase, 30)?, FIRST);
            for len in 0..bytes.len() {
                assert!(Usage::read(&mut &bytes[..len], phase, 30).is_err());
            }
            assert!(Usage::read(&mut &bytes[..], phase, 29).is_err());
            assert!(Usage::read(&mut &bytes[..], 0, 30).is_err());
        }
        let bad = Usage {
            private: 0,
            ..FIRST
        }
        .encode(CLOSED, 30);
        assert!(Usage::read(&mut &bad[..], CLOSED, 30).is_err());
        Ok(())
    }
    #[test]
    fn a_live_window_cannot_be_omitted_from_the_idle_sample() -> Result<()> {
        let mut account = Accounting::default();
        account.combine("baseline", 0, &mut host())?;
        assert!(account.combine("open", 0, &mut host()).is_err());
        account.observe(FIRST)?;
        let mut total = host();
        account.combine("closed", 30, &mut total)?;
        assert_eq!(total["private_bytes"], 1900);
        assert_eq!(total["resident_bytes"], 4300);
        assert_eq!(total["workspace_run"], 1);
        assert!(account.combine("idle", 30, &mut host()).is_err());
        assert!(account.observe(Usage { cpu: 619, ..FIRST }).is_err());
        assert!(account.exited(Usage { cpu: 619, ..FIRST }).is_err());
        assert!(account.combine("open", 30, &mut host()).is_err());
        account.exited(Usage { cpu: 700, ..FIRST })?;
        let mut idle = host();
        account.combine("idle", 30, &mut idle)?;
        assert_eq!(idle["workspace_run"], 0);
        assert_eq!(idle["private_bytes"], 400);
        assert_eq!(idle["cpu_us"], 1000);
        assert!(account.exited(FIRST).is_err());
        account.observe(Usage { cpu: 1, ..FIRST })?;
        let mut reopened = host();
        account.combine("open", 30, &mut reopened)?;
        assert_eq!(reopened["workspace_run"], 2);
        assert_eq!(reopened["cpu_us"], 1001);
        account.exited(FIRST)?;
        assert!(account.observe(FIRST).is_err());
        Ok(())
    }
}
