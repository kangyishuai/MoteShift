//! A continuous A draft with two ordered tickets. The host may leave and
//! return to A. The original A batch must remain sealed after the first change.
use super::*;
use crate::draft::{Book, Mode, Target, Ticket, WriteResult, Writer};

const A: Target = Target {
    machine: 1,
    app: 1,
    window: 1,
    field: 1,
    selection: 1,
    edit: 1,
    assistant: None,
    workflow: 1,
    privacy: 1,
};
const B: Target = Target { machine: 2, ..A };
const CHANGED: Target = Target { edit: 2, ..A };

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
enum Segment {
    Pending,
    Ready,
    Failed,
    Omitted,
}
#[derive(Clone, Copy, Debug)]
enum Event {
    Complete(usize),
    Fail,
    Retry,
    Retake,
    OldCallback,
    OmitSecond,
    Finish,
    Switch(Target),
    Revoke,
    Discard,
    Paste,
    Write(WriteResult),
}
#[derive(Clone, Hash, Eq, PartialEq)]
struct Draft {
    book: Book,
    original: Ticket,
    tickets: [Ticket; 2],
    progress: [Segment; 2],
    current: Target,
    sealed: bool,
    closed: bool,
    consumed: bool,
    discarded: bool,
}

impl Draft {
    fn text(&self, index: usize) -> &'static str {
        if index == 1 {
            "second"
        } else if self.tickets[0] == self.original {
            "first"
        } else {
            "replacement"
        }
    }
    fn ready(&self) -> Option<Vec<&'static str>> {
        if self.sealed
            || self.consumed
            || self.discarded
            || !self.closed
            || self.progress[0] != Segment::Ready
        {
            return None;
        }
        match self.progress[1] {
            Segment::Ready => Some(vec![self.text(0), self.text(1)]),
            Segment::Omitted => Some(vec![self.text(0)]),
            _ => None,
        }
    }
}

fn invariant(s: &Draft) -> Result<(), &'static str> {
    let id = s.original.batch();
    require(
        s.book.contains(id) != s.discarded,
        "revoked/discarded draft revived",
    )?;
    require(
        s.tickets.iter().all(|t| t.batch() == id),
        "retry changed recipient batch",
    )?;
    require(
        s.book.ready(id) == s.ready(),
        "sealed, consumed, unordered or incomplete write candidate",
    )?;
    for (i, ticket) in s.tickets.iter().enumerate() {
        require(
            !s.book.can_process(*ticket, B) && !s.book.can_process(*ticket, CHANGED),
            "projected A text into foreign scope",
        )?;
        if s.discarded || s.progress[i] != Segment::Ready {
            require(
                s.book.preview(*ticket).is_none(),
                "unexpected retained result",
            )?;
        } else {
            require(
                s.book.preview(*ticket) == Some(s.text(i)),
                "source result moved or changed",
            )?;
        }
    }
    Ok(())
}
fn step(s: &mut Draft, event: Event) -> Checks {
    let mut witness = 0;
    let live = !s.consumed && !s.discarded;
    let id = s.original.batch();
    match event {
        Event::Complete(i) => {
            let ok = s.book.complete(s.tickets[i], s.text(i));
            require(
                ok == (live && s.progress[i] == Segment::Pending),
                "invalid callback ownership",
            )?;
            if ok {
                s.progress[i] = Segment::Ready;
            }
        }
        Event::Fail => {
            let ok = s.book.fail(s.tickets[0]);
            require(
                ok == (live && s.progress[0] == Segment::Pending),
                "failure replaced completed text",
            )?;
            if ok {
                s.progress[0] = Segment::Failed;
            }
        }
        Event::Retry | Event::Retake => {
            // Bound the alphabet to one revision change of the first ticket.
            if s.tickets[0] != s.original {
                return Ok(0);
            }
            let retry = matches!(event, Event::Retry);
            let next = if retry {
                s.book.retry(s.original)
            } else {
                s.book.rerecord(s.original)
            };
            require(
                next.is_some() == (live && (!retry || s.progress[0] == Segment::Failed)),
                "incorrect replacement eligibility",
            )?;
            if let Some(ticket) = next {
                require(ticket != s.original, "replacement reused the first attempt")?;
                s.tickets[0] = ticket;
                s.progress[0] = Segment::Pending;
                witness |= if retry { 1 } else { 2 };
            }
        }
        Event::OldCallback => {
            if s.tickets[0] != s.original {
                require(
                    !s.book.complete(s.original, "stale"),
                    "accepted superseded callback",
                )?;
                witness |= 4;
            }
        }
        Event::OmitSecond => {
            let ok = s.book.omit(s.tickets[1]);
            require(
                ok == (live && s.progress[1] != Segment::Omitted),
                "omission changed a retired batch",
            )?;
            if ok {
                s.progress[1] = Segment::Omitted;
            }
        }
        Event::Finish => {
            s.book.finish();
            s.closed = true;
        }
        Event::Switch(target) => {
            s.book.focus(target);
            s.current = target;
            s.sealed |= target != A;
            if target == A && s.sealed {
                witness |= 8;
            }
        }
        Event::Revoke | Event::Discard => {
            if matches!(event, Event::Revoke) {
                s.book.revoke(A.privacy);
            } else {
                s.book.discard(id);
            }
            s.discarded = true;
        }
        Event::Paste => {
            let mut called = false;
            let result = s.book.write(id, Writer::Paste, |_, _| {
                called = true;
                WriteResult::Applied
            });
            require(
                !called && result == WriteResult::Refused,
                "paste bypassed conditional handoff",
            )?;
        }
        Event::Write(reply) => {
            let expected = s.ready();
            let mut observed = None;
            let result = s.book.write(id, Writer::Conditional, |bound, words| {
                observed = Some((bound, words.join("|")));
                reply
            });
            let expected_call = expected.as_ref().map(|words| (s.current, words.join("|")));
            require(
                observed == expected_call,
                "called wrong field or replayed consumed write",
            )?;
            if expected.is_some() {
                require(result == reply, "adapter result was rewritten")?;
                if reply != WriteResult::Refused {
                    s.consumed = true;
                }
                witness |= if reply == WriteResult::Unknown {
                    16
                } else if reply == WriteResult::Applied {
                    32
                } else {
                    64
                };
            } else {
                require(
                    result == WriteResult::Refused,
                    "unverified write reported as success",
                )?;
            }
        }
    }
    Ok(witness)
}

#[test]
fn switching_never_retargets_or_reopens_the_original() -> Result<(), String> {
    use Event::*;
    let mut book = Book::default();
    let first = book.begin(A, Mode::Continuous).ok_or("first")?;
    let second = book.begin(A, Mode::Continuous).ok_or("second")?;
    let initial = Draft {
        book,
        original: first,
        tickets: [first, second],
        progress: [Segment::Pending; 2],
        current: A,
        sealed: false,
        closed: false,
        consumed: false,
        discarded: false,
    };
    let events = [
        Complete(0),
        Complete(1),
        Fail,
        Retry,
        Retake,
        OldCallback,
        OmitSecond,
        Finish,
        Switch(A),
        Switch(B),
        Switch(CHANGED),
        Revoke,
        Discard,
        Paste,
        Write(WriteResult::Applied),
        Write(WriteResult::Unknown),
        Write(WriteResult::Refused),
    ];
    verified(
        "draft",
        explore(initial, &events, invariant, step)?,
        events.len(),
        127,
    )
}
