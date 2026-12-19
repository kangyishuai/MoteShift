//! A foreground, one-take computer input. Only complete button releases
//! enter this state machine. The owner checks the job, view, microphone,
//! permission and endpoint before applying an effect.
use std::time::{Duration, Instant};

/// An armed input has not yet been opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Waiting for an independent release on the start button.
    Armed,
    /// Opening exactly one input, no sample seen yet.
    Opening,
    /// Native input has reported a sample.
    Live,
    /// A separate finish was accepted, wait for the final payload.
    Finishing,
    /// Consumed or revoked. Cannot be renewed.
    Ended,
}
/// Explicit commands prevent a delayed start from becoming a stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// The user released the start control.
    Begin,
    /// A native opening acknowledgement.
    Connecting,
    /// First or subsequent sample from the original input.
    Sample,
    /// The user released the finish control.
    Finish,
    /// A complete bounded native recording.
    Audio,
    /// Cancellation, context loss or a transport error.
    Cancel,
}
/// Only these effects are issued. They do not access hardware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    /// May start the chosen input once.
    Open,
    /// May stop and drain that input once.
    Drain,
    /// May validate and consume the one recording once.
    Accept,
    /// Discard uncommitted contents.
    Discard,
    /// No effect, including duplicate user gestures.
    None,
}

/// A single monotonic, expiring authorization.
pub struct Take {
    phase: Stage,
    deadline: Instant,
    began: Option<Instant>,
}
impl Take {
    /// First press must occur within 45 seconds.
    pub fn arm(now: Instant) -> Self {
        Self {
            phase: Stage::Armed,
            began: None,
            deadline: now + Duration::from_secs(45),
        }
    }
    /// Current stage. A displayed stage never proves authority.
    pub fn stage(&self) -> Stage {
        self.phase
    }
    /// Exclusive monotonic cutoff, including startup and native drain.
    pub fn deadline(&self) -> Instant {
        self.deadline
    }
    /// A tick at or after expiry is a terminal discard. Repeated sample
    /// events cannot keep a disconnected or stalled source alive forever.
    pub fn apply(&mut self, event: Event, now: Instant) -> Effect {
        let (next, effect, lease) = transition(
            self.phase,
            if now >= self.deadline {
                Event::Cancel
            } else {
                event
            },
        );
        self.phase = next;
        if effect == Effect::Open {
            self.began = Some(now);
        }
        if let Some(seconds) = lease {
            let anchor = if next == Stage::Live {
                self.began.unwrap_or(now)
            } else {
                now
            };
            self.deadline = anchor + Duration::from_secs(seconds);
        }
        effect
    }
}

fn transition(from: Stage, event: Event) -> (Stage, Effect, Option<u64>) {
    use Stage::*;
    match (from, event) {
        (Ended, _) => (Ended, Effect::None, None),
        (_, Event::Cancel) => (Ended, Effect::Discard, None),
        (Armed, Event::Begin) => (Opening, Effect::Open, Some(45)),
        (Opening, Event::Sample) => (Live, Effect::None, Some(90)),
        (Live, Event::Finish) => (Finishing, Effect::Drain, Some(8)),
        (Finishing, Event::Audio) => (Ended, Effect::Accept, None),
        (_, Event::Audio) | (Armed, Event::Sample | Event::Connecting) => {
            (Ended, Effect::Discard, None)
        }
        _ => (from, Effect::None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn complete_press_sample_finish_and_audio_are_each_required() {
        let now = Instant::now();
        let mut t = Take::arm(now);
        assert_eq!(t.apply(Event::Begin, now), Effect::Open);
        assert_eq!(t.apply(Event::Finish, now), Effect::None);
        assert_eq!(t.apply(Event::Sample, now), Effect::None);
        let deadline = t.deadline();
        let later = now + Duration::from_secs(15);
        assert_eq!(t.apply(Event::Begin, later), Effect::None);
        assert_eq!(t.apply(Event::Sample, later), Effect::None);
        assert_eq!(deadline, t.deadline());
        assert_eq!(t.apply(Event::Finish, later), Effect::Drain);
        assert_eq!(t.apply(Event::Sample, later), Effect::None);
        assert_eq!(t.stage(), Stage::Finishing);
        assert_eq!(t.apply(Event::Audio, later), Effect::Accept);
        assert_eq!(t.apply(Event::Audio, later), Effect::None);
    }

    #[test]
    fn finish_before_cutoff_gets_a_separate_drain_window() {
        let now = Instant::now();
        for (end, audio, accepted) in [
            (89950, 90050, true),
            (90000, 90020, false),
            (89950, 97949, true),
            (89950, 97950, false),
        ] {
            let mut t = Take::arm(now);
            t.apply(Event::Begin, now);
            t.apply(Event::Sample, now + Duration::from_millis(100));
            assert_eq!(t.deadline(), now + Duration::from_secs(90));
            let _ = t.apply(Event::Finish, now + Duration::from_millis(end));
            assert_eq!(
                t.apply(Event::Audio, now + Duration::from_millis(audio)) == Effect::Accept,
                accepted
            );
        }
    }
    #[test]
    fn all_stages_and_events_including_cancellation_and_exclusive_expiry() {
        let now = Instant::now();
        let phases = [
            Stage::Armed,
            Stage::Opening,
            Stage::Live,
            Stage::Finishing,
            Stage::Ended,
        ];
        let events = [
            Event::Begin,
            Event::Connecting,
            Event::Sample,
            Event::Finish,
            Event::Audio,
            Event::Cancel,
        ];
        for (i, phase) in phases.into_iter().enumerate() {
            for ev in events {
                for expired in [false, true] {
                    let mut t = Take {
                        began: Some(now),
                        phase,
                        deadline: now + Duration::from_millis(10),
                    };
                    let effect = t.apply(ev, if expired { t.deadline() } else { now });
                    let j = phases.iter().position(|p| *p == t.stage());
                    assert!(j.is_some_and(|after| after >= i));
                    if expired || ev == Event::Cancel || phase == Stage::Ended {
                        assert_eq!(t.stage(), Stage::Ended);
                        assert!(!matches!(
                            effect,
                            Effect::Accept | Effect::Open | Effect::Drain
                        ));
                    }
                    match effect {
                        Effect::Open => assert_eq!(
                            (phase, ev, t.stage()),
                            (Stage::Armed, Event::Begin, Stage::Opening)
                        ),
                        Effect::Drain => assert_eq!(
                            (phase, ev, t.stage()),
                            (Stage::Live, Event::Finish, Stage::Finishing)
                        ),
                        Effect::Accept => assert_eq!(
                            (phase, ev, t.stage()),
                            (Stage::Finishing, Event::Audio, Stage::Ended)
                        ),
                        Effect::Discard => assert_eq!(t.stage(), Stage::Ended),
                        Effect::None => assert!(
                            j == Some(i)
                                || (phase == Stage::Opening
                                    && ev == Event::Sample
                                    && t.stage() == Stage::Live)
                        ),
                    }
                }
            }
        }
    }
}
