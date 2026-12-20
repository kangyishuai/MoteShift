//! One physical utterance after explicit foreground consent. Callers provide
//! monotonic timestamps. Nothing here can access a device or send a request.
use std::time::{Duration, Instant};

/// State of the one-time capture. The review stage grants no upload authority.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[cfg_attr(test, derive(Hash))]
pub enum Stage {
    /// Awaiting a verified device and negotiated codec.
    Connecting,
    /// Waiting for a physical stream-start event.
    Ready,
    /// The remote signalled a start, but no PCM has arrived.
    Starting,
    /// Received at least one valid frame.
    Hearing,
    /// Sealed for local inspection, never rearmed.
    Review,
    /// No late callback can become a fresh take.
    Ended,
}

/// One segment, consumed on normal completion or any interruption.
#[cfg_attr(test, derive(Clone, PartialEq, Eq, Hash))]
pub struct Wait {
    phase: Stage,
    last: Instant,
    armed_until: Instant,
    until: Instant,
}
impl Wait {
    /// Start the selected interval at approval, not at delayed device readiness.
    pub fn new(seconds: u64, now: Instant) -> Result<Self, &'static str> {
        if !matches!(seconds, 900 | 3600 | 90000) {
            return Err("请选择有效的等待时长");
        }
        let after = |n| {
            now.checked_add(Duration::from_secs(n))
                .ok_or("计时范围不支持")
        };
        Ok(Self {
            phase: Stage::Connecting,
            last: now,
            armed_until: after(seconds)?,
            until: after(80)?,
        })
    }
    /// Current phase, including any irrevocable invalidation.
    pub fn phase(&self) -> Stage {
        self.phase
    }
    /// Next expiration to schedule while capture is active.
    pub fn deadline(&self) -> Instant {
        self.until
    }

    fn step(&mut self, now: Instant) -> bool {
        if self.phase == Stage::Ended || now < self.last || now >= self.until {
            self.phase = Stage::Ended;
            return false;
        }
        self.last = now;
        true
    }
    /// Apply a native phase update. Repeated readiness, invalid order and
    /// disconnection all retire the permit. A clock regression is a failure.
    pub fn change(&mut self, code: &str, now: Instant) -> bool {
        if !self.step(now) {
            return false;
        }
        match (self.phase, code) {
            (Stage::Connecting, "connecting") => {}
            (Stage::Connecting, "ready") => {
                self.phase = Stage::Ready;
                self.until = self.armed_until;
            }
            (Stage::Ready, "starting") => {
                // The source accepts at most 65 s. The extra time permits
                // unsubscribe/teardown only. No new listening edges after 65 s.
                self.phase = Stage::Starting;
                self.until = now.checked_add(Duration::from_secs(85)).unwrap_or(now);
                if self.until == now {
                    self.phase = Stage::Ended;
                }
            }
            (Stage::Starting | Stage::Hearing, "listening")
                if self.until.saturating_duration_since(now) > Duration::from_secs(20) =>
            {
                self.phase = Stage::Hearing;
            }
            _ => self.phase = Stage::Ended,
        }
        self.phase != Stage::Ended
    }

    /// Consume once on a completed, verified PCM buffer. The caller must still
    /// check authorization, device generation, foreground, format and length.
    pub fn seal(&mut self, now: Instant) -> bool {
        let accepted = self.step(now) && self.phase == Stage::Hearing;
        self.phase = if accepted {
            Stage::Review
        } else {
            Stage::Ended
        };
        accepted
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn deadlines_are_distinct_and_consumption_is_final() -> Result<(), &'static str> {
        let start = Instant::now();
        for seconds in [0, 1, 46, 899, 901, 89999, 90001, u64::MAX] {
            assert!(Wait::new(seconds, start).is_err());
        }
        for outcome in [
            "normal",
            "expired",
            "ambiguous",
            "suspended",
            "new_audio",
            "late",
            "clock",
        ] {
            let mut w = Wait::new(90000, start)?;
            assert!(w.change("ready", start + Duration::from_secs(30)));
            let press = start + Duration::from_secs(86400);
            if outcome == "expired" {
                assert!(!w.change("starting", start + Duration::from_secs(90000)));
            } else if outcome == "ambiguous" {
                assert!(!w.change("ready", start + Duration::from_secs(31)));
            } else {
                assert!(w.change("starting", press));
                assert!(w.change("listening", press + Duration::from_millis(100)));
                match outcome {
                    "normal" => assert!(w.seal(press + Duration::from_secs(74))),
                    "suspended" => assert!(!w.change("cancelled", press + Duration::from_secs(1))),
                    "new_audio" => assert!(!w.change("listening", press + Duration::from_secs(66))),
                    "late" => assert!(!w.seal(press + Duration::from_secs(86))),
                    _ => assert!(!w.change("listening", press)),
                }
            }
            assert!(!w.seal(press + Duration::from_secs(76)));
            assert_eq!(w.phase(), Stage::Ended);
        }
        Ok(())
    }
}
