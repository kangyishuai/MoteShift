//! Bounded foreground review model. The oracle invalidates a sheet at the
//! event that changes authority. It does not recompute epoch arithmetic.
use super::{Checks, explore, require, verified};
use crate::peer::{Action, Confirmation, Review};
use Action::{Forget, Receive, Select};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug)]
enum Event {
    Offer(Action),
    Dismiss(u8),
    Confirm(u8, Action),
    Decline(u8),
    Interrupt(u8),
    Tick,
    Reconfigure,
    Revoke,
    Stop,
    Sweep,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Reference {
    id: u8,
    action: Action,
    valid: bool,
    expired: bool,
}

#[derive(Clone, Default, PartialEq, Eq, Hash)]
struct Model {
    slot: Option<Review<u8>>,
    reference: Option<Reference>,
    issued: u8,
    used: u8,
    elapsed: u8,
    revision: u64,
    epoch: u64,
}

fn token(id: u8) -> &'static str {
    if id == 1 { "first" } else { "second" }
}

impl Model {
    fn invariant(&self) -> Result<(), &'static str> {
        require(
            match (&self.slot, self.reference) {
                (None, None) => true,
                (Some(p), Some(r)) => {
                    p.token == token(r.id)
                        && p.action == r.action
                        && p.parameters == r.id
                        && self.used & (1 << r.id) == 0
                }
                _ => false,
            },
            "wrong pending review or original arguments",
        )
    }

    fn invalidate(&mut self) {
        if let Some(r) = &mut self.reference {
            r.valid = false;
        }
    }

    fn step(&mut self, event: Event, origin: Instant) -> Checks {
        use Event::*;
        let mut witness = 0;
        match event {
            Offer(action) if self.issued < 2 => {
                if self.reference.is_some() {
                    witness |= 1;
                }
                self.issued += 1;
                self.elapsed = 0;
                let id = self.issued;
                self.slot = Some(Review {
                    action,
                    token: token(id).into(),
                    epoch: self.epoch,
                    revision: self.revision,
                    deadline: origin + Duration::from_secs(u64::from(4 * id + 1)),
                    parameters: id,
                });
                self.reference = Some(Reference {
                    id,
                    action,
                    valid: true,
                    expired: false,
                });
            }
            Dismiss(id) => {
                let expected = self.reference.take_if(|v| v.id == id).is_some();
                require(
                    Review::dismiss(&mut self.slot, token(id)) == expected,
                    "dismissed another review",
                )?;
                if !expected && self.reference.is_some() {
                    witness |= 16;
                }
            }
            Reconfigure if self.revision < 2 => {
                self.revision += 1;
                self.invalidate();
            }
            Revoke if self.epoch < 4 => {
                self.epoch += 1;
                self.invalidate();
            }
            Stop => {
                self.slot = None;
                self.reference = None;
                self.epoch = (self.epoch + 1).min(4);
            }
            Sweep => {
                let expected = self.reference.take_if(|r| r.expired).is_some();
                let now = origin + Duration::from_secs(u64::from(4 * self.issued + self.elapsed));
                require(
                    Review::expire(&mut self.slot, now) == expected,
                    "wrong timer expiration",
                )?;
                if expected {
                    witness |= 0x4000;
                } else if self.reference.is_some() {
                    witness |= 0x8000;
                }
            }
            Tick if self.elapsed < 2 => {
                self.elapsed += 1;
                if let Some(r) = &mut self.reference {
                    r.expired = true;
                }
            }
            Confirm(id, _) | Decline(id) | Interrupt(id) => {
                let action = if let Confirm(_, op) = event {
                    op
                } else {
                    Receive
                };
                let race = matches!(event, Interrupt(_));
                let confirmed = !matches!(event, Decline(_));
                if race && self.epoch == 4 {
                    return Ok(0);
                }
                let reference = self.reference.take_if(|r| r.id == id);
                let entered = self.epoch;
                if race {
                    self.epoch += 1;
                    self.invalidate();
                }
                let expected = reference
                    .filter(|r| r.valid && !r.expired && r.action == action && confirmed && !race)
                    .map(|r| (token(r.id).to_owned(), r.id));
                let observed = Review::consume(
                    &mut self.slot,
                    Confirmation {
                        token: token(id),
                        action,
                        confirmed,
                        entered,
                        current: self.epoch,
                        revision: self.revision,
                        now: origin
                            + Duration::from_secs(u64::from(4 * self.issued + self.elapsed)),
                    },
                );
                require(
                    observed == expected,
                    "incorrect approval or original arguments",
                )?;
                if observed.is_some() {
                    require(self.used & (1 << id) == 0, "review applied twice")?;
                    self.used |= 1 << id;
                    witness |= match action {
                        Receive => 2,
                        Select => 4,
                        Forget => 8,
                        _ => 0,
                    };
                    if id == 2 {
                        witness |= 4096;
                    }
                    if self.used == 6 {
                        witness |= 8192;
                    }
                } else if let Some(r) = reference {
                    if r.expired {
                        witness |= 32;
                    }
                    if !r.valid {
                        witness |= 128;
                    }
                    if race {
                        witness |= 256;
                    }
                    if !confirmed {
                        witness |= 512;
                    }
                    if action != r.action {
                        witness |= 1024;
                    }
                } else {
                    if self.used & (1 << id) != 0 {
                        witness |= 64;
                    }
                    if self.reference.is_some() {
                        witness |= 2048;
                    }
                }
            }
            // Reaching a finite domain bound disables only that input.
            Offer(_) | Tick | Reconfigure | Revoke => {}
        }
        Ok(witness)
    }
}

#[test]
fn a_review_can_only_release_its_own_frozen_action() -> Result<(), String> {
    use Event::*;
    let events = [
        Offer(Receive),
        Offer(Select),
        Offer(Forget),
        Dismiss(1),
        Dismiss(2),
        Confirm(1, Receive),
        Confirm(2, Receive),
        Confirm(1, Select),
        Confirm(2, Select),
        Confirm(1, Forget),
        Confirm(2, Forget),
        Decline(1),
        Decline(2),
        Interrupt(1),
        Interrupt(2),
        Tick,
        Reconfigure,
        Revoke,
        Stop,
        Sweep,
    ];
    let origin = Instant::now();
    let stats = explore(Model::default(), &events, Model::invariant, |m, e| {
        m.step(e, origin)
    })?;
    verified("peer-review", stats, events.len(), 0xffff)
}

#[test]
fn time_and_generation_limits_fail_closed() {
    let deadline = Instant::now() + Duration::from_secs(1);
    let almost = deadline - Duration::from_nanos(1);
    for (token, action, epoch, entered, now, allowed) in [
        ("", Receive, 0, 0, almost, false),
        ("a", Receive, 0, 0, almost, true),
        ("b", Receive, 0, 0, deadline, false),
        ("c", Receive, u64::MAX, u64::MAX, almost, false),
        ("d", Forget, u64::MAX, 0, almost, false),
        ("e", Forget, u64::MAX - 1, u64::MAX, almost, false),
        ("f", Forget, u64::MAX - 2, u64::MAX - 1, almost, false),
        ("g", Forget, u64::MAX - 2, u64::MAX - 2, almost, true),
    ] {
        let mut review = Some(Review {
            token: token.to_string(),
            action,
            parameters: (),
            epoch,
            revision: 1,
            deadline,
        });
        let reply = Confirmation {
            token,
            action,
            confirmed: true,
            entered,
            current: entered,
            revision: 1,
            now,
        };
        assert_eq!(Review::consume(&mut review, reply).is_some(), allowed);
        assert!(review.is_none());
    }
}
