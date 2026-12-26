//! Check a single remote-only meter with tied, regressing and expiring
//! callbacks. No device, host queue or real time is used in this graph.
use super::*;
use crate::soundcheck::{Check, Event, Reading, Stage};

const SIGNAL: Reading = Reading {
    packets: 2,
    samples: 480,
    first_us: Some(12_000),
    last_us: Some(27_000),
    max_gap_us: Some(15_000),
    held_us: 40_000,
    peak: 3000,
    clipped: 0,
    released: true,
};
const EMPTY: Reading = Reading {
    packets: 0,
    samples: 0,
    first_us: None,
    last_us: None,
    max_gap_us: None,
    peak: 0,
    ..SIGNAL
};

// Independent numerical examples. Do not obtain the boundaries from
// the implementation: the native stream and the host use different clocks.
const LAST: Reading = Reading {
    packets: 1,
    samples: 240,
    held_us: 5_999_999,
    first_us: Some(5_999_999),
    last_us: Some(5_999_999),
    max_gap_us: None,
    ..SIGNAL
};
const TAIL: Reading = Reading {
    held_us: 40_000,
    first_us: Some(119_999),
    last_us: Some(119_999),
    ..LAST
};

#[derive(Clone, Copy, Debug)]
enum Finish {
    Signal,
    Empty,
    Partial,
    MissingRelease,
    Last,
    LatePress,
    LatePacket,
    Tail,
    LateTail,
    TooShort,
    TooLong,
    Together,
}

impl Finish {
    // The observation bit is earned only from a live, pressed meter.
    fn example(self) -> (Reading, bool, u32) {
        match self {
            Self::Signal => (SIGNAL, true, 256),
            Self::Empty => (EMPTY, true, 512),
            Self::Partial => (
                Reading {
                    samples: 479,
                    ..SIGNAL
                },
                false,
                1024,
            ),
            Self::MissingRelease => (
                Reading {
                    released: false,
                    ..SIGNAL
                },
                false,
                2048,
            ),
            Self::Last => (LAST, true, 16384),
            Self::LatePress => (
                Reading {
                    held_us: 6_000_000,
                    ..LAST
                },
                false,
                32768,
            ),
            Self::LatePacket => (
                Reading {
                    first_us: Some(6_000_000),
                    last_us: Some(6_000_000),
                    ..LAST
                },
                false,
                65536,
            ),
            Self::Tail => (TAIL, true, 131072),
            Self::LateTail => (
                Reading {
                    first_us: Some(120_000),
                    last_us: Some(120_000),
                    ..TAIL
                },
                false,
                262144,
            ),
            Self::TooShort => (
                Reading {
                    packets: 3,
                    samples: 720,
                    last_us: Some(42_001),
                    max_gap_us: Some(15_000),
                    ..SIGNAL
                },
                false,
                1 << 19,
            ),
            Self::TooLong => (
                Reading {
                    max_gap_us: Some(15_001),
                    ..SIGNAL
                },
                false,
                1 << 20,
            ),
            Self::Together => (
                Reading {
                    last_us: Some(12_000),
                    max_gap_us: Some(0),
                    ..SIGNAL
                },
                true,
                1 << 21,
            ),
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Input {
    Confirm,
    Ready,
    Press,
    Level(u8),
    End(Finish),
    RevokedResult,
    Cancel,
    Tick,
}

#[derive(Clone, Copy, Debug)]
enum When {
    Now,
    Origin,
    BeforeDeadline,
    AtDeadline,
    AfterDeadline,
}

#[derive(Clone, PartialEq, Eq, Hash, Default)]
struct Observation {
    meter: Check,
    last: u64,
    confirmed: Option<u64>,
    ready: Option<u64>,
    pressed: Option<u64>,
    report: Option<(u64, Reading)>,
    level: u8,
    retired: bool,
    cancelled: bool,
}

impl Observation {
    fn expiry(&self) -> u64 {
        if let Some((time, _)) = self.report {
            time + 60_000
        } else if let Some(time) = self.pressed {
            time + 15_000
        } else if let Some(time) = self.ready {
            time + 45_000
        } else if let Some(time) = self.confirmed {
            time + 40_000
        } else {
            30_000
        }
    }

    fn check(&self) -> Result<(), &'static str> {
        let expected = if self.retired {
            Stage::Stopped
        } else if let Some((_, result)) = self.report {
            Stage::Complete(result)
        } else if self.pressed.is_some() {
            Stage::Measuring
        } else if self.ready.is_some() {
            Stage::Ready
        } else if self.confirmed.is_some() {
            Stage::Connecting
        } else {
            Stage::Preview
        };
        require(
            self.meter.stage() == expected,
            "unexpected meter authority or result",
        )?;
        require(
            self.meter.level() == self.level,
            "stale or incorrect sound level",
        )?;
        require(
            self.retired || self.meter.deadline() == self.expiry(),
            "meter budget drifted",
        )
    }

    fn step(&mut self, (input, when): (Input, When)) -> Checks {
        let ms = match when {
            When::Now => self.last,
            When::Origin => 0,
            When::BeforeDeadline => self.expiry() - 1,
            When::AtDeadline => self.expiry(),
            When::AfterDeadline => self.expiry() + 1,
        };
        let event = match input {
            Input::Confirm => Event::Confirm,
            Input::Ready => Event::Ready,
            Input::Press => Event::Press,
            Input::Level(n) => Event::Level(n),
            Input::End(kind) => Event::End(kind.example().0),
            Input::RevokedResult => Event::End(SIGNAL),
            Input::Cancel => Event::Cancel,
            Input::Tick => Event::Tick,
        };
        let current = !matches!(input, Input::RevokedResult);
        let observed = self.meter.apply(ms, current, event);
        let mut hit = 0;
        if self.retired {
            if matches!(input, Input::End(Finish::Signal))
                && self.cancelled
                && self.pressed.is_some()
            {
                hit = 1;
            }
        } else if !current
            || ms < self.last
            || ms >= self.expiry()
            || matches!(input, Input::Cancel)
        {
            if self.report.is_some() && ms == self.expiry() && matches!(input, Input::Tick) {
                hit = 2;
            } else if self.report.is_some() && matches!(input, Input::Cancel) {
                hit = 4;
            } else if self.pressed.is_some() && self.report.is_none() {
                hit = match input {
                    Input::RevokedResult if ms == self.last => 8,
                    Input::End(Finish::Signal) if ms == self.expiry() => 16,
                    Input::End(Finish::Signal) if ms < self.last => 32,
                    Input::End(Finish::Signal) if ms > self.expiry() => 8192,
                    Input::Cancel if self.level > 0 && ms == self.last => 64,
                    _ => 0,
                };
            }
            self.cancelled =
                matches!(input, Input::Cancel) && self.report.is_none() && ms == self.last;
            self.retired = true;
        } else {
            self.last = ms;
            // Each input may add a fact once. Only levels are replaceable.
            // A second callback after completion cannot replace the result.
            match input {
                Input::Tick => {}
                _ if self.report.is_some() => {
                    if matches!(input, Input::End(Finish::Empty))
                        && self.report == Some((ms, SIGNAL))
                    {
                        hit = 128;
                    }
                }
                Input::Confirm if self.confirmed.is_none() => self.confirmed = Some(ms),
                Input::Ready if self.confirmed.is_some() && self.ready.is_none() => {
                    self.ready = Some(ms)
                }
                Input::Press if self.ready.is_some() && self.pressed.is_none() => {
                    self.pressed = Some(ms)
                }
                Input::Level(n) if self.pressed.is_some() && n <= 100 => self.level = n,
                Input::End(case) if self.pressed.is_some() => {
                    let (result, valid, observation) = case.example();
                    hit = observation;
                    if valid {
                        self.report = Some((ms, result));
                    } else {
                        self.retired = true;
                    }
                }
                _ => {
                    if self.pressed.is_some() && matches!(input, Input::Level(101)) {
                        hit = 4096;
                    }
                    self.retired = true;
                }
            }
        }
        if self.retired || self.report.is_some() {
            self.level = 0;
        }
        require(
            observed == self.meter.stage(),
            "meter returned a different stage",
        )?;
        Ok(hit)
    }
}

#[test]
fn only_a_confirmed_current_check_can_report() -> Result<(), String> {
    use Finish::*;
    use Input::*;
    let mut events = Vec::new();
    for input in [
        Confirm,
        Ready,
        Press,
        Level(0),
        Level(100),
        Level(101),
        End(Signal),
        End(Empty),
        End(MissingRelease),
        End(Partial),
        End(Last),
        End(LatePress),
        End(LatePacket),
        End(Tail),
        End(LateTail),
        End(TooShort),
        End(TooLong),
        End(Together),
        RevokedResult,
        Cancel,
        Tick,
    ] {
        for when in [
            When::Now,
            When::Origin,
            When::BeforeDeadline,
            When::AtDeadline,
            When::AfterDeadline,
        ] {
            events.push((input, when));
        }
    }
    let facts = explore(
        Observation::default(),
        &events,
        Observation::check,
        Observation::step,
    )?;
    verified("meter", facts, events.len(), 0x3fffff)
}
