//! Local RC003 signal check. This state machine accepts only aggregate
//! numbers, never a sample buffer, service, destination or user text.
//! The host owns one instance per confirmed editor and device generation.

pub mod release;

/// The native receiver stops taking new audio at this bound.
pub const MAX_US: u64 = 6_000_000;
/// Only 120-byte, 16 kHz mono frames of 240 samples are valid.
pub const FRAME_SAMPLES: u64 = 240;
const MAX_FRAMES: u64 = 400;
const TAIL_US: u64 = 80_000;

/// Relative times of complete RC003 audio callbacks on one adapter clock.
/// These observations never grant permission to accept or transmit audio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PacketTimes {
    /// Number of 15 ms blocks, including any accepted during drain.
    pub packets: u64,
    /// Control start to the first complete packet, in microseconds.
    pub first_us: u64,
    /// Control start to the final complete packet, in microseconds.
    pub last_us: u64,
    /// Largest adjacent gap. Absent only for a single packet.
    pub max_gap_us: Option<u64>,
    /// Control start to the first valid release, excluding drain.
    pub held_us: u64,
}

impl PacketTimes {
    /// Check observations against the exact byte length of separately
    /// validated 16-bit mono dictation audio. No inference about word loss.
    pub fn matches_pcm(self, bytes: usize) -> bool {
        let limit = crate::audio::REMOTE_SECONDS;
        self.packets <= limit as u64 * 16_000 / FRAME_SAMPLES
            && bytes as u64 == self.packets * FRAME_SAMPLES * 2
            && self.consistent(limit as u64 * 1_000_000)
    }

    fn consistent(self, limit: u64) -> bool {
        if self.packets == 0
            || self.held_us >= limit
            || self.last_us < self.first_us
            || self.last_us >= limit
            || self.last_us >= self.held_us + TAIL_US
        {
            return false;
        }
        if self.packets == 1 {
            return self.first_us == self.last_us && self.max_gap_us.is_none();
        }
        // There are exactly n-1 nonnegative gaps summing to the span.
        // Their maximum must be attainable, even for simultaneous arrivals.
        let span = self.last_us - self.first_us;
        self.max_gap_us
            .is_some_and(|gap| gap <= span && gap >= span.div_ceil(self.packets - 1))
    }
}

/// A measured, normally released stream. Silence is a valid observation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Hash))]
pub struct Reading {
    /// Only complete frames belonging to this stream.
    pub packets: u64,
    /// Decoder's independent sample count.
    pub samples: u64,
    /// Largest absolute signed 16-bit amplitude.
    pub peak: u64,
    /// Samples with magnitude at least 32767.
    pub clipped: u64,
    /// Control start to first accepted audio notification.
    pub first_us: Option<u64>,
    /// Control start to the last accepted notification, including drain.
    pub last_us: Option<u64>,
    /// Largest separation of consecutive callbacks. None with fewer than
    /// two packets. Simultaneous callbacks have a real gap of zero.
    pub max_gap_us: Option<u64>,
    /// Control start to physical release notification, excluding drain.
    pub held_us: u64,
    /// The adapter observed the exact normal release and closed the stream.
    pub released: bool,
}

impl Reading {
    /// The host separately checks identity, foreground and monotonic time.
    pub fn consistent(self) -> bool {
        if !self.released
            || self.held_us >= MAX_US
            || self.packets > MAX_FRAMES
            || self.samples != self.packets * FRAME_SAMPLES
            || self.peak > 32768
            || self.clipped > self.samples
            || (self.clipped > 0) != (self.peak >= 32767)
        {
            return false;
        }
        if self.packets == 0 {
            return self.peak == 0
                && self.first_us.is_none()
                && self.last_us.is_none()
                && self.max_gap_us.is_none();
        }
        let (Some(first), Some(last)) = (self.first_us, self.last_us) else {
            return false;
        };
        PacketTimes {
            packets: self.packets,
            first_us: first,
            last_us: last,
            max_gap_us: self.max_gap_us,
            held_us: self.held_us,
        }
        .consistent(MAX_US)
    }
}

/// Stages for one foreground check.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(test, derive(Hash))]
pub enum Stage {
    /// No Bluetooth action has been authorized yet.
    Preview,
    /// Verifying the selected device and its capabilities.
    Connecting,
    /// Wait for a physical press, without opening a computer mic.
    Ready,
    /// Waiting for samples and a valid release.
    Measuring,
    /// A report is available for this check only.
    Complete(Reading),
    /// Cancelled, expired, interrupted, or malformed. No report.
    Stopped,
}

/// Events for this check, after the adapter has filtered unrelated jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The user confirmed the specific check.
    Confirm,
    /// Native checks of identity and profile succeeded.
    Ready,
    /// A valid physical start was observed.
    Press,
    /// Approximate local level. No waveform leaves the adapter.
    Level(u8),
    /// Normal end including the release evidence.
    End(Reading),
    /// Always retires this check, including its visible result.
    Cancel,
    /// Re-evaluate the deadline without changing a valid check.
    Tick,
}

/// One monotonic clock in milliseconds, relative to preview creation.
#[cfg_attr(test, derive(Clone, PartialEq, Eq, Hash))]
pub struct Check {
    stage: Stage,
    last: u64,
    due: u64,
    level: u8,
}

impl Default for Check {
    fn default() -> Self {
        Self {
            stage: Stage::Preview,
            last: 0,
            due: 30_000,
            level: 0,
        }
    }
}

impl Check {
    /// Current safe result or progress.
    pub fn stage(&self) -> Stage {
        self.stage
    }
    /// Local signal indicator, cleared at both terminal states.
    pub fn level(&self) -> u8 {
        self.level
    }
    /// Next deadline in milliseconds from preview creation.
    pub fn deadline(&self) -> u64 {
        self.due
    }

    /// Apply a single event. The caller must supply a fresh context check.
    /// The only authorization edge is Preview -> Connecting. A repeated
    /// click cannot produce a second start, even after failure.
    pub fn apply(&mut self, at: u64, current: bool, event: Event) -> Stage {
        if !current || at < self.last || at >= self.due || event == Event::Cancel {
            self.stage = Stage::Stopped;
            self.level = 0;
            return self.stage;
        }
        self.last = at;
        let (next, duration) = match (self.stage, event) {
            (Stage::Stopped | Stage::Complete(_), _) | (_, Event::Tick) => return self.stage,
            (Stage::Preview, Event::Confirm) => (Stage::Connecting, 40_000),
            (Stage::Connecting, Event::Ready) => (Stage::Ready, 45_000),
            // Audio is capped independently at six seconds in the native
            // adapter. This larger budget allows bounded device teardown.
            (Stage::Ready, Event::Press) => (Stage::Measuring, 15_000),
            (Stage::Measuring, Event::Level(v)) if v <= 100 => {
                self.level = v;
                return self.stage;
            }
            (Stage::Measuring, Event::End(r)) if r.consistent() => (Stage::Complete(r), 60_000),
            _ => (Stage::Stopped, 0),
        };
        self.stage = next;
        self.due = at.saturating_add(duration);
        self.level = 0;
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers() -> Reading {
        Reading {
            packets: 6,
            samples: 1440,
            peak: 712,
            clipped: 0,
            first_us: Some(125_000),
            last_us: Some(200_000),
            max_gap_us: Some(15_000),
            held_us: 230_000,
            released: true,
        }
    }

    #[test]
    fn whole_dictation_needs_the_same_number_of_packets_and_observations() {
        let edge = PacketTimes {
            packets: 1,
            first_us: 64_999_999,
            last_us: 64_999_999,
            max_gap_us: None,
            held_us: 64_920_000,
        };
        assert!(edge.matches_pcm(480));
        assert!(!edge.matches_pcm(0));
        assert!(!edge.matches_pcm(479));
        assert!(!edge.matches_pcm(481));
        assert!(!edge.matches_pcm(960));
        assert!(
            !PacketTimes {
                held_us: 64_919_999,
                ..edge
            }
            .matches_pcm(480)
        );
        assert!(
            !PacketTimes {
                held_us: 65_000_000,
                ..edge
            }
            .matches_pcm(480)
        );
        assert!(
            !PacketTimes {
                held_us: u64::MAX,
                ..edge
            }
            .matches_pcm(480)
        );
        assert!(
            !PacketTimes {
                first_us: 65_000_000,
                last_us: 65_000_000,
                held_us: 64_999_999,
                ..edge
            }
            .matches_pcm(480)
        );
        let burst = PacketTimes {
            packets: 4333,
            first_us: 0,
            last_us: 0,
            max_gap_us: Some(0),
            held_us: 0,
        };
        assert!(burst.matches_pcm(4333 * 480));
        assert!(
            !PacketTimes {
                packets: 4334,
                ..burst
            }
            .matches_pcm(4334 * 480)
        );
        assert!(
            !PacketTimes {
                packets: 0,
                ..burst
            }
            .matches_pcm(0)
        );
        assert!(
            !PacketTimes {
                packets: u64::MAX,
                ..burst
            }
            .matches_pcm(480)
        );
    }

    #[test]
    fn packet_timings_are_exactly_the_summaries_of_ordered_callbacks() {
        // Independent, small oracle: enumerate actual callback lists, not
        // inequalities derived from the policy. Seven possible tick values.
        let mut cases = 0;
        let mut take_cases = 0;
        let ticks: Vec<_> = [None].into_iter().chain((0..=6_u64).map(Some)).collect();
        for packets in 0..=5_u32 {
            let mut summaries = std::collections::HashSet::new();
            for mut index in 0..7_u64.pow(packets) {
                let times: Vec<_> = (0..packets)
                    .map(|_| {
                        let tick = index % 7;
                        index /= 7;
                        tick
                    })
                    .collect();
                if times.is_sorted() {
                    let maximum = times.windows(2).map(|pair| pair[1] - pair[0]).max();
                    summaries.insert((times.first().copied(), times.last().copied(), maximum));
                }
            }
            for &first_us in &ticks {
                for &last_us in &ticks {
                    for &max_gap_us in &ticks {
                        let r = Reading {
                            packets: u64::from(packets),
                            samples: u64::from(packets) * 240,
                            first_us,
                            last_us,
                            max_gap_us,
                            held_us: 6,
                            peak: 0,
                            ..numbers()
                        };
                        assert_eq!(
                            r.consistent(),
                            summaries.contains(&(first_us, last_us, max_gap_us)),
                            "{r:?}"
                        );
                        if let (Some(first_us), Some(last_us)) = (first_us, last_us) {
                            let take = PacketTimes {
                                packets: r.packets,
                                first_us,
                                last_us,
                                held_us: r.held_us,
                                max_gap_us,
                            };
                            let expected =
                                summaries.contains(&(Some(first_us), Some(last_us), max_gap_us));
                            assert_eq!(
                                take.matches_pcm(packets as usize * 480),
                                expected,
                                "{take:?}"
                            );
                            take_cases += 1;
                        }
                        cases += 1;
                    }
                }
            }
        }
        assert_eq!(cases, 3072);
        assert_eq!(take_cases, 2352);
        let valid = numbers();
        for r in [
            Reading {
                first_us: Some(u64::MAX),
                ..valid
            },
            Reading {
                last_us: Some(u64::MAX),
                ..valid
            },
            Reading {
                max_gap_us: Some(u64::MAX),
                ..valid
            },
            Reading {
                last_us: Some(310_000),
                max_gap_us: Some(50_000),
                ..valid
            },
            Reading {
                last_us: Some(6_000_000),
                held_us: 5_999_999,
                max_gap_us: Some(2_000_000),
                ..valid
            },
        ] {
            assert!(!r.consistent(), "{r:?}");
        }
        assert!(
            Reading {
                last_us: Some(309_999),
                max_gap_us: Some(50_000),
                ..valid
            }
            .consistent()
        );
    }

    #[test]
    fn quiet_is_distinct_from_no_frames_and_release_is_mandatory() {
        let valid = numbers();
        let none = Reading {
            packets: 0,
            samples: 0,
            first_us: None,
            last_us: None,
            max_gap_us: None,
            peak: 0,
            ..valid
        };
        let full = Reading {
            packets: 400,
            samples: 96_000,
            first_us: Some(0),
            last_us: Some(5_985_000),
            max_gap_us: Some(15_000),
            held_us: MAX_US - 1,
            peak: 32768,
            clipped: 1,
            ..valid
        };
        for r in [
            valid,
            none,
            full,
            Reading { peak: 0, ..valid },
            Reading {
                first_us: Some(valid.held_us + TAIL_US - 1),
                last_us: Some(valid.held_us + TAIL_US - 1),
                max_gap_us: Some(0),
                ..valid
            },
        ] {
            assert!(r.consistent());
        }
        for r in [
            Reading {
                packets: 401,
                samples: 96240,
                ..full
            },
            Reading {
                packets: u64::MAX,
                ..valid
            },
            Reading {
                samples: 1439,
                ..valid
            },
            Reading {
                peak: 32769,
                ..full
            },
            Reading {
                clipped: 96_001,
                ..full
            },
            Reading {
                peak: 32767,
                ..valid
            },
            Reading {
                clipped: 1,
                ..valid
            },
            Reading {
                first_us: None,
                ..valid
            },
            Reading {
                first_us: Some(1),
                ..none
            },
            Reading {
                first_us: Some(valid.held_us + TAIL_US),
                last_us: Some(valid.held_us + TAIL_US),
                max_gap_us: Some(0),
                ..valid
            },
            Reading {
                first_us: Some(MAX_US),
                last_us: Some(MAX_US),
                max_gap_us: Some(0),
                held_us: MAX_US - 1,
                ..full
            },
            Reading {
                held_us: MAX_US,
                ..full
            },
            Reading {
                held_us: u64::MAX,
                ..valid
            },
            Reading {
                released: false,
                ..valid
            },
        ] {
            assert!(!r.consistent(), "{r:?}");
        }
    }

    #[test]
    fn deadlines_and_authority_apply_at_every_step() {
        let mut c = Check::default();
        for (i, event) in [
            Event::Confirm,
            Event::Ready,
            Event::Press,
            Event::Level(87),
            Event::End(numbers()),
            Event::Tick,
        ]
        .into_iter()
        .enumerate()
        {
            let mut expired = Check { ..c };
            assert_eq!(expired.apply(c.deadline(), true, event), Stage::Stopped);
            let mut revoked = Check { ..c };
            assert_eq!(revoked.apply(i as u64, false, event), Stage::Stopped);
            assert_eq!(
                revoked.apply(i as u64 + 1, true, Event::Confirm),
                Stage::Stopped
            );
            c.apply(i as u64, true, event);
        }
        assert_eq!(c.stage(), Stage::Complete(numbers()));
        assert_eq!(c.level(), 0);
        assert_eq!(c.apply(0, true, Event::Tick), Stage::Stopped);
    }

    #[test]
    fn all_short_orders_require_confirmation_press_and_release_in_order() {
        // Independent trace oracle. Only confirm, ready, press, zero or
        // more levels, then one normal end can produce a visible result.
        let events = [
            Event::Confirm,
            Event::Ready,
            Event::Press,
            Event::Level(45),
            Event::End(numbers()),
            Event::Cancel,
            Event::End(Reading {
                released: false,
                ..numbers()
            }),
        ];
        for mut code in 0..events.len().pow(6) {
            let mut c = Check::default();
            let mut prefix = 0;
            let mut starts = 0;
            let mut cancelled = false;
            for step in 0..6 {
                let event = events[code % events.len()];
                code /= events.len();
                if event == Event::Cancel {
                    cancelled = true;
                }
                if prefix < 4 {
                    prefix = match (prefix, event) {
                        (0, Event::Confirm) => 1,
                        (1, Event::Ready) => 2,
                        (2, Event::Press) | (3, Event::Level(_)) => 3,
                        (3, Event::End(m)) if m.released => 4,
                        _ => 5,
                    };
                }
                let previous = c.stage();
                let got = c.apply(step, true, event);
                if got == Stage::Connecting && previous == Stage::Preview {
                    starts += 1;
                }
                assert!(starts <= 1);
                assert_eq!(got == Stage::Complete(numbers()), prefix == 4 && !cancelled);
                if cancelled {
                    assert_eq!(got, Stage::Stopped);
                }
            }
        }
    }
}
