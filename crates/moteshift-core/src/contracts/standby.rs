//! A single foreground wait. Reference facts describe what the user has
//! authorized, independent of the native state string and its deadline.
use super::*;
use crate::standby::{Stage, Wait};
use std::time::{Duration, Instant};

const DAY: u64 = 86_400_000;
const AUDIO: u64 = 65_000;
const TEARDOWN: u64 = 20_000;

#[derive(Clone, Copy, Debug)]
enum Signal {
    Connecting,
    Ready,
    Press,
    Frame,
    Seal,
    Disconnected,
}

#[derive(Clone, Copy, Debug)]
enum When {
    Now,
    Origin,
    Day,
    BeforeDeadline,
    AtDeadline,
    AfterDeadline,
    LastFrame,
    FrameLimit,
}

#[derive(Clone, Eq, PartialEq, Hash)]
struct Trial {
    wait: Wait,
    ready: bool,
    pressed: Option<u64>,
    heard: bool,
    sealed: bool,
    ended: bool,
    disconnected: bool,
    last: u64,
}

impl Trial {
    fn limit(&self, approved_ms: u64) -> u64 {
        match self.pressed {
            Some(at) => at + AUDIO + TEARDOWN,
            None if self.ready => approved_ms,
            None => 80_000,
        }
    }

    fn check(&self, base: Instant, approved_ms: u64) -> Result<(), &'static str> {
        let expected = if self.ended {
            Stage::Ended
        } else if self.sealed {
            Stage::Review
        } else if self.heard {
            Stage::Hearing
        } else if self.pressed.is_some() {
            Stage::Starting
        } else if self.ready {
            Stage::Ready
        } else {
            Stage::Connecting
        };
        require(
            self.wait.phase() == expected,
            "wait no longer matches the observed prefix",
        )?;
        require(
            self.wait.deadline() == base + Duration::from_millis(self.limit(approved_ms)),
            "readiness or activity changed the permitted interval",
        )
    }

    fn step(&mut self, base: Instant, approved_ms: u64, (signal, when): (Signal, When)) -> Checks {
        let limit = self.limit(approved_ms);
        let stop = self.pressed.unwrap_or_default() + AUDIO;
        let ms = match when {
            When::Origin => 0,
            When::Now => self.last,
            When::Day => DAY,
            When::BeforeDeadline => limit - 1,
            When::AtDeadline => limit,
            When::AfterDeadline => limit + 1,
            When::LastFrame => stop - 1,
            When::FrameLimit => stop,
        };
        let now = base + Duration::from_millis(ms);
        let actual = match signal {
            Signal::Seal => self.wait.seal(now),
            Signal::Connecting => self.wait.change("connecting", now),
            Signal::Ready => self.wait.change("ready", now),
            Signal::Press => self.wait.change("starting", now),
            Signal::Frame => self.wait.change("listening", now),
            Signal::Disconnected => self.wait.change("disconnected", now),
        };
        let active = !self.ended && !self.sealed;
        let prompt = active && self.last <= ms && ms < limit;
        let allowed = prompt
            && match signal {
                Signal::Connecting | Signal::Ready => !self.ready,
                Signal::Press => self.ready && self.pressed.is_none(),
                Signal::Frame => self.pressed.is_some() && ms < stop,
                Signal::Seal => self.heard,
                Signal::Disconnected => false,
            };
        require(
            actual == allowed,
            "standby accepted the wrong event or time",
        )?;

        // Demand witnesses for both sides of every cutoff, including a
        // post-day start only under the longest explicit authorization.
        let hit = match signal {
            Signal::Press if allowed && ms == DAY => 1,
            Signal::Press if self.ready && self.pressed.is_none() && active && ms == DAY => 2,
            Signal::Press if self.ready && self.pressed.is_none() && allowed && ms + 1 == limit => {
                4
            }
            Signal::Press if self.ready && self.pressed.is_none() && active && ms == limit => 8,
            Signal::Frame if allowed && ms + 1 == stop => 16,
            Signal::Frame if prompt && self.pressed.is_some() && ms == stop => 32,
            Signal::Seal if allowed && self.pressed == Some(DAY) => 16384,
            Signal::Seal if allowed && ms + 1 == limit => 64,
            Signal::Seal if self.heard && active && ms == limit => 128,
            Signal::Seal if self.sealed && !self.ended => 256,
            Signal::Seal if self.heard && self.disconnected && ms == self.last => 512,
            Signal::Disconnected if prompt && self.heard => 1024,
            Signal::Ready if prompt && self.ready => 2048,
            Signal::Ready if active && !self.ready && ms == limit => 4096,
            _ if active && ms < self.last => 8192,
            _ => 0,
        };
        if allowed {
            self.last = ms;
            match signal {
                Signal::Ready => self.ready = true,
                Signal::Press => self.pressed = Some(ms),
                Signal::Frame => self.heard = true,
                Signal::Seal => self.sealed = true,
                Signal::Connecting | Signal::Disconnected => {}
            }
        } else {
            self.disconnected |= prompt && matches!(signal, Signal::Disconnected);
            self.ended = true;
        }
        Ok(hit)
    }
}

#[test]
fn foreground_wait_admits_only_one_timely_take() -> Result<(), String> {
    use Signal::*;
    use When::*;
    let mut events = Vec::new();
    for signal in [Connecting, Ready, Press, Frame, Seal, Disconnected] {
        for when in [
            Now,
            Origin,
            Day,
            BeforeDeadline,
            AtDeadline,
            AfterDeadline,
            LastFrame,
            FrameLimit,
        ] {
            events.push((signal, when));
        }
    }
    let base = Instant::now();
    for (name, seconds) in [
        ("standby-short", 900),
        ("standby-hour", 3_600),
        ("standby-night", 90_000),
    ] {
        let start = Trial {
            wait: Wait::new(seconds, base)?,
            ready: false,
            pressed: None,
            heard: false,
            sealed: false,
            ended: false,
            disconnected: false,
            last: 0,
        };
        let approved = seconds * 1000;
        let facts = explore(
            start,
            &events,
            |s| s.check(base, approved),
            |s, event| s.step(base, approved, event),
        )?;
        let day = if approved > DAY { 1 | 16384 } else { 2 };
        verified(name, facts, events.len(), 0x3ffc | day)?;
    }
    Ok(())
}
