//! Compare the real, constant-space gate with one independent record for
//! every run ever seen in a small window. The host supplies availability.
use super::{Checks, explore, require, verified};
use crate::practice::gate::{Gate, Stop};

const RUNS: usize = 3;
#[derive(Clone, Copy, Debug)]
enum Event {
    Queue(u64),
    Begin(u64, bool),
    Publish(u64, &'static str),
    Close(u64, Option<&'static str>, Stop),
}

#[derive(Default, Clone, Debug, Eq, Hash, PartialEq)]
struct Record {
    offered: bool,
    claimed: bool,
    nonce: Option<&'static str>,
    decision: Option<Stop>,
}
#[derive(Default, Clone, Debug, Eq, Hash, PartialEq)]
struct Model {
    gate: Gate,
    history: [Record; RUNS],
}

impl Model {
    fn current(&self) -> Option<usize> {
        self.history.iter().rposition(|r| r.claimed)
    }
    fn latest(&self) -> Option<usize> {
        self.history.iter().rposition(|r| r.offered)
    }
    fn invariant(&self) -> Result<(), &'static str> {
        let active = self.current();
        let stop = active.and_then(|i| {
            self.history[i]
                .decision
                .map(|action| (i as u64 + 1, action))
        });
        require(
            self.gate.pending() == stop,
            "active stop was lost or transferred",
        )?;
        for (index, record) in self.history.iter().enumerate() {
            let expected = active == Some(index) && record.decision.is_none();
            require(
                self.gate.live(index as u64 + 1) == expected,
                "unexpected start permit",
            )?;
            require(!record.claimed || record.offered, "unrequested observation")?;
        }
        Ok(())
    }

    fn step(&mut self, event: Event) -> Checks {
        let number = match event {
            Event::Queue(n) | Event::Begin(n, _) | Event::Publish(n, _) | Event::Close(n, _, _) => {
                n
            }
        };
        let i = number as usize - 1;
        let latest = self.latest() == Some(i);
        let current = self.current();
        let active = current == Some(i);
        let prior_stop = current.is_some_and(|n| self.history[n].decision.is_some());
        let row = &mut self.history[i];
        let mut hit = 0;
        match event {
            Event::Queue(run) => {
                row.offered = true;
                self.gate.queue(run);
            }
            Event::Begin(run, free) => {
                let allowed = latest && free && !row.claimed && row.decision.is_none();
                require(
                    self.gate.begin(run, free) == allowed,
                    "reused, busy or withdrawn observation started",
                )?;
                if allowed {
                    row.claimed = true;
                    hit |= 1;
                } else if latest && !row.claimed && row.decision.is_none() && !free {
                    row.decision = Some(Stop::Discard);
                    hit |= 2;
                } else if latest && row.claimed {
                    hit |= 4;
                }
            }
            Event::Publish(run, epoch) => {
                let accept = active && row.nonce.is_none() && row.decision.is_none();
                require(
                    self.gate.publish(run, epoch) == accept,
                    "epoch changed or rearmed a stopped observation",
                )?;
                if accept {
                    row.nonce = Some(epoch);
                    hit |= 8;
                }
            }
            Event::Close(run, epoch, action) => {
                let authorized = match epoch {
                    None => action == Stop::Discard && (active || latest),
                    Some(_) => active && epoch == row.nonce,
                };
                let stronger = matches!(
                    (row.decision, action),
                    (None, _) | (Some(Stop::Review), Stop::Discard)
                );
                let accept = authorized && stronger;
                require(
                    self.gate.request_stop(run, epoch, action) == accept,
                    "stop applied to wrong observation",
                )?;
                if accept {
                    if !active && prior_stop {
                        hit |= 16;
                    }
                    if row.decision.is_some() {
                        hit |= 32;
                    }
                    if active && action == Stop::Review {
                        hit |= 64;
                    }
                    row.decision = Some(action);
                } else if active && row.nonce.is_some() && epoch.is_some() && row.nonce != epoch {
                    hit |= 128;
                }
            }
        }
        Ok(hit)
    }
}

#[test]
fn observation_stops_stay_with_their_run() -> Result<(), String> {
    let mut events = Vec::new();
    for n in 1..=RUNS as u64 {
        events.extend([
            Event::Queue(n),
            Event::Begin(n, false),
            Event::Begin(n, true),
        ]);
        for token in ["a", "b"] {
            events.push(Event::Publish(n, token));
        }
        for token in [None, Some("a"), Some("b")] {
            for action in [Stop::Review, Stop::Discard] {
                events.push(Event::Close(n, token, action));
            }
        }
    }
    let facts = explore(Model::default(), &events, Model::invariant, Model::step)?;
    verified("practice", facts, events.len(), 0xff)
}

#[test]
fn malformed_identifiers_never_open_or_revoke_a_gate() {
    let mut g = Gate::default();
    g.queue(0);
    assert!(!g.begin(0, true));
    assert!(!g.request_stop(0, None, Stop::Discard));
    g.queue(u64::MAX);
    assert!(g.begin(u64::MAX, true));
    assert!(!g.publish(u64::MAX, ""));
    assert!(!g.request_stop(u64::MAX, Some(""), Stop::Review));
    assert!(g.live(u64::MAX));
}
