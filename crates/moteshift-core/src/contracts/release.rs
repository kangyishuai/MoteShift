//! Verify stop/read decisions after local revocation. Keep observations
//! (which worker answered, where did a read come from?) separate from
//! the production receipt. No transport, signal or real clock is needed.
use super::{Checks, explore, require, verified};
use crate::soundcheck::release::{Evidence, Receipt, State, Trigger};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Job {
    A,
    B,
}

impl Job {
    fn name(self) -> &'static str {
        match self {
            Self::A => "first",
            Self::B => "second",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum Reply {
    Busy,
    Idle,
    OtherBusy,
    OtherIdle,
    Lost,
}

impl Reply {
    fn evidence(self, job: Job) -> Evidence<'static> {
        let other = if job == Job::A { Job::B } else { Job::A };
        match self {
            Self::Busy => Evidence::Busy(job.name()),
            Self::Idle => Evidence::Idle(job.name()),
            Self::OtherBusy => Evidence::Busy(other.name()),
            Self::OtherIdle => Evidence::Idle(other.name()),
            Self::Lost => Evidence::Missing,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum Cause {
    End(Job),
    Cancel(Job),
    Close,
    Prepare,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum Input {
    Stop(Option<Reply>),
    Hint(Cause),
    Response(Reply),
}

#[derive(Clone, Default, Eq, PartialEq, Hash)]
struct Trace {
    actual: Option<Receipt>,
    worker: Option<Job>,
    // None is a preview which never reached the native adapter.
    last_answer: Option<Reply>,
    in_flight: Option<Cause>,
    callback_used: bool,
}

impl Trace {
    fn check(&self) -> Result<(), &'static str> {
        let Some(job) = self.worker else {
            return require(self.actual.is_none(), "invented worker");
        };
        let record = self.actual.as_ref().ok_or("missing worker")?;
        let expected = match self.last_answer {
            None => State::Inactive,
            Some(Reply::Idle) => State::Retired,
            Some(Reply::Busy) => State::Pending,
            _ => State::Unknown,
        };
        require(record.job() == job.name(), "changed release identity")?;
        require(
            record.state() == expected,
            "release evidence changed without authority",
        )?;
        require(
            record.settled() == matches!(self.last_answer, None | Some(Reply::Idle)),
            "incorrect reuse or idle exit permission",
        )
    }

    fn step(&mut self, input: Input) -> Checks {
        let Input::Stop(answer) = input else {
            return self.after_stop(input);
        };
        if self.actual.as_ref().is_some_and(|r| !r.settled()) {
            return Ok(if self.last_answer == Some(Reply::Busy) {
                1
            } else {
                2
            });
        }
        let job = match self.worker {
            None => Job::A,
            Some(Job::A) => Job::B,
            Some(Job::B) => return Ok(0),
        };
        self.worker = Some(job);
        self.last_answer = answer;
        self.in_flight = None;
        self.callback_used = false;
        self.actual = Some(match answer {
            None => Receipt::inactive(job.name().into()),
            Some(value) => Receipt::stopped(job.name().into(), value.evidence(job)),
        });
        Ok(if job == Job::B { 4 } else { 0 })
    }

    fn after_stop(&mut self, input: Input) -> Checks {
        let (Some(job), Some(record)) = (self.worker, self.actual.as_mut()) else {
            return Ok(0);
        };
        let busy = self.last_answer == Some(Reply::Busy);
        let mut hit = 0;
        match input {
            Input::Hint(cause) => {
                let trigger = match cause {
                    Cause::End(id) => Trigger::Finished(id.name()),
                    Cause::Cancel(id) => Trigger::Cancelled(id.name()),
                    Cause::Close => Trigger::Close,
                    Cause::Prepare => Trigger::Prepare,
                };
                let allowed = record.begin_read(trigger);
                let free = busy && self.in_flight.is_none();
                let callback = match cause {
                    Cause::End(id) | Cause::Cancel(id) => Some(id),
                    _ => None,
                };
                let expected = free && callback.is_none_or(|id| id == job && !self.callback_used);
                require(allowed == expected, "incorrect release read admission")?;
                if allowed {
                    self.in_flight = Some(cause);
                    self.callback_used |= callback.is_some();
                    hit = match cause {
                        Cause::End(_) => 8,
                        Cause::Cancel(_) => 16,
                        Cause::Close | Cause::Prepare => 0,
                    };
                } else if free && callback == Some(job) {
                    hit = 32; // duplicate after a busy read
                } else if free && job == Job::B && callback == Some(Job::A) {
                    hit = 64; // previous worker
                } else if self.in_flight.is_some() {
                    hit = 128;
                }
            }
            Input::Response(answer) => {
                let state = record.resolve(answer.evidence(job));
                require(
                    state == record.state(),
                    "resolve reported a different receipt",
                )?;
                if let Some(origin) = self.in_flight.take() {
                    self.last_answer = Some(answer);
                    hit = match (origin, answer) {
                        (Cause::Close, Reply::Idle) if !self.callback_used => 256,
                        (Cause::Prepare, Reply::Idle) if self.callback_used => 512,
                        (Cause::End(_), Reply::Idle) => 1024,
                        (Cause::Cancel(_), Reply::Idle) => 2048,
                        (_, Reply::OtherIdle) => 4096,
                        (_, Reply::Lost) => 8192,
                        _ => 0,
                    };
                } else if busy && answer == Reply::Idle {
                    hit = 16384; // no outstanding request
                }
            }
            Input::Stop(_) => return Err("invalid graph dispatcher"),
        }
        Ok(hit)
    }
}

#[test]
fn only_the_original_worker_can_retire_a_cancelled_check() -> Result<(), String> {
    use Cause::*;
    use Input::*;
    use Job::*;
    use Reply::*;
    let mut events = vec![
        Stop(None),
        Hint(End(A)),
        Hint(End(B)),
        Hint(Cancel(A)),
        Hint(Cancel(B)),
        Hint(Close),
        Hint(Prepare),
    ];
    for reply in [Busy, Idle, OtherBusy, OtherIdle, Lost] {
        events.extend([Stop(Some(reply)), Response(reply)]);
    }
    let choices: std::collections::HashSet<_> = events.iter().collect();
    assert_eq!(choices.len(), 17);
    assert_eq!(events.len(), choices.len());
    let graph = explore(Trace::default(), &events, Trace::check, Trace::step)?;
    verified("meter-release", graph, events.len(), 0x7fff)
}

#[test]
fn empty_jobs_are_never_usable() {
    for mut r in [
        Receipt::inactive(String::new()),
        Receipt::stopped(String::new(), Evidence::Idle("")),
        Receipt::stopped(String::new(), Evidence::Busy("")),
    ] {
        assert_eq!(r.state(), State::Unknown);
        assert!(!r.begin_read(Trigger::Prepare));
        assert_eq!(r.resolve(Evidence::Idle("")), State::Unknown);
        assert!(!r.settled());
    }
}
