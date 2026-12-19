//! Two conversations, three operation IDs. The reference ledger is a fixed
//! history including settled entries, unlike the real pending-only journal.
use super::*;
use crate::agent::{Conversation, Evidence, Intent, Journal, Operation};

const A: Conversation = Conversation {
    device: 1,
    host: 1,
    session: 1,
};
const B: Conversation = Conversation { device: 2, ..A };
const INTENTS: [Intent; 5] = [
    Intent::Start,
    Intent::Queue,
    Intent::Steer,
    Intent::Configure,
    Intent::Interrupt,
];
const LIMIT: usize = 3;
type Image = (u64, Vec<(Operation, Evidence)>);

#[derive(Clone, Eq, PartialEq, Hash)]
struct Entry {
    op: Operation,
    live: Option<Evidence>,
    on_disk: Option<Evidence>,
}

#[derive(Default, Clone, Eq, PartialEq, Hash)]
struct Model {
    journal: Journal,
    history: Vec<Entry>,
    disk: Image,
}
impl Model {
    fn blocked(&self, t: Conversation) -> bool {
        self.history
            .iter()
            .any(|e| e.op.target == t && e.live.is_some())
    }
    fn flush(&mut self, snapshot: Image) {
        self.disk = snapshot;
        for e in &mut self.history {
            e.on_disk = e.live;
        }
    }
}

fn equivalent(entries: &[Entry], snapshot: &Image, disk: bool) -> bool {
    let mut expected: Vec<_> = entries
        .iter()
        .filter_map(|entry| {
            let e = if disk { entry.on_disk } else { entry.live };
            e.map(|kind| (entry.op, kind))
        })
        .collect();
    expected.sort_by_key(|(op, _)| *op);
    snapshot.0 == entries.len() as u64 && snapshot.1 == expected
}
fn invariant(m: &Model) -> Result<(), &'static str> {
    require(
        equivalent(&m.history, &m.disk, true),
        "persistent image does not match committed operations",
    )?;
    require(
        equivalent(&m.history, &m.journal.snapshot(), false),
        "changed the wrong receipt or operation",
    )?;
    for c in [A, B] {
        require(
            m.journal.blocked(c) == m.blocked(c),
            "fence missing or owned by wrong conversation",
        )?;
        require(
            !m.journal.can_inspect(c, true) && m.journal.can_inspect(c, false),
            "recovery could wake a session",
        )?;
        require(
            m.history
                .iter()
                .filter(|e| e.op.target == c && e.live.is_some())
                .count()
                <= 1,
            "two unresolved writes were authorized",
        )?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum Event {
    Issue(Conversation, Intent, bool, bool),
    Report(usize, Evidence, bool),
    WrongTarget(usize),
    Restart,
}

fn step(m: &mut Model, event: Event) -> Checks {
    let mut covered = 0;
    match event {
        Event::Issue(target, intent, busy, commit) => {
            let blocked = m.blocked(target);
            if m.history.len() == LIMIT && !blocked {
                return Ok(0);
            }
            let mut image = None;
            let outbound = m
                .journal
                .reserve(target, busy, Some(intent), &INTENTS, |next| {
                    image = Some(next.snapshot());
                    commit
                });
            require(
                outbound.is_some() == (!blocked && commit),
                "new outbound permission with no durable authority",
            )?;
            require(
                image.is_some() != blocked,
                "blocked request reached persistence",
            )?;
            if let Some(op) = outbound {
                require(
                    op.target == target && op.serial == m.history.len() as u64 + 1,
                    "reused or switched operation ID",
                )?;
                if m.history.iter().any(|e| e.live.is_some()) {
                    covered |= 1;
                }
                m.history.push(Entry {
                    op,
                    live: Some(Evidence::Unknown),
                    on_disk: None,
                });
                m.flush(image.ok_or("no snapshot before send")?);
            } else if blocked {
                covered |= 2;
            }
        }
        Event::Report(index, report, commit) => {
            let Some(entry) = m.history.get_mut(index) else {
                return Ok(0);
            };
            let mut image = None;
            let prior = entry.live;
            let changed = m.journal.observe(entry.op, report, |next| {
                image = Some(next.snapshot());
                commit
            });
            let valid = matches!(
                (prior, report),
                (
                    Some(Evidence::Unknown),
                    Evidence::Queued | Evidence::NotReceived | Evidence::Terminal
                ) | (Some(Evidence::Queued), Evidence::Terminal)
            );
            require(
                changed == (valid && commit) && image.is_some() == valid,
                "unverified evidence unlocked submission",
            )?;
            if valid {
                if report == Evidence::Queued {
                    entry.live = Some(Evidence::Queued);
                    if !commit {
                        covered |= 4;
                    }
                } else if commit {
                    entry.live = None;
                    covered |= 8;
                }
                if commit {
                    m.flush(image.ok_or("missing settlement image")?);
                }
            } else if prior.is_some() && report == Evidence::Unknown {
                covered |= 16;
            }
        }
        Event::WrongTarget(index) => {
            if let Some(entry) = m.history.get(index) {
                let stale = Operation {
                    target: if entry.op.target == A { B } else { A },
                    ..entry.op
                };
                require(
                    !m.journal.observe(stale, Evidence::Terminal, |_| true),
                    "same serial on another machine lifted fence",
                )?;
                covered |= 32;
            }
        }
        Event::Restart => {
            for e in &mut m.history {
                e.live = e.on_disk;
            }
            m.journal = Journal::restore(m.disk.0, &m.disk.1).ok_or("durable image unreadable")?;
            if m.history.iter().any(|e| e.live.is_some()) {
                covered |= 64;
            }
        }
    }
    Ok(covered)
}

#[test]
fn loss_of_receipt_never_authorizes_a_retry() -> Result<(), String> {
    let mut events = vec![Event::Restart];
    for target in [A, B] {
        for action in INTENTS {
            for saved in [true, false] {
                events.push(Event::Issue(target, action, action != Intent::Start, saved));
                if action == Intent::Configure {
                    events.push(Event::Issue(target, action, false, saved));
                }
            }
        }
    }
    for index in 0..LIMIT {
        events.push(Event::WrongTarget(index));
        for evidence in [
            Evidence::Queued,
            Evidence::Unknown,
            Evidence::NotReceived,
            Evidence::Terminal,
        ] {
            for commit in [true, false] {
                events.push(Event::Report(index, evidence, commit));
            }
        }
    }
    verified(
        "journal",
        explore(Model::default(), &events, invariant, step)?,
        events.len(),
        127,
    )
}
