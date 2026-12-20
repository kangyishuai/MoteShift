//! Fake persistent store and host. A restart discards volatile state. It never
//! recovers the original text, confirmation or a handle to the prior connection.
use super::{Counts, Result, increment};
use moteshift_core::agent::{
    Control, Conversation, Evidence, Intent, Journal, Operation, Request, RequestKind, oldest, stop,
};

const HERE: Conversation = Conversation {
    device: 1,
    host: 1,
    session: 7,
};
const OTHER: Conversation = Conversation { device: 2, ..HERE };
const FIRST: Operation = Operation {
    target: HERE,
    serial: 1,
};
const QUESTION: Request = Request {
    target: HERE,
    epoch: 1,
    turn: 1,
    id: 3,
    revision: 1,
    kind: RequestKind::Question,
    expires_ms: 500,
};

const TURN: Request = Request {
    kind: RequestKind::Turn,
    ..QUESTION
};
fn as_control(request: Request) -> Request {
    Request {
        kind: RequestKind::Turn,
        ..request
    }
}

#[derive(Default)]
struct Store {
    live: Journal,
    disk: (u64, Vec<(Operation, Evidence)>),
}

impl Store {
    fn begin(&mut self, target: Conversation, intent: Intent) -> Option<Operation> {
        self.arm(target, intent, intent != Intent::Start)
    }
    fn arm(&mut self, target: Conversation, intent: Intent, busy: bool) -> Option<Operation> {
        self.live.reserve(
            target,
            busy,
            Some(intent),
            &[
                Intent::Start,
                Intent::Queue,
                Intent::Steer,
                Intent::Configure,
                Intent::Interrupt,
            ],
            |state| {
                self.disk = state.snapshot();
                true
            },
        )
    }

    fn observe(&mut self, evidence: Evidence) {
        self.live.observe(FIRST, evidence, |state| {
            self.disk = state.snapshot();
            true
        });
    }

    fn restore(&mut self) -> Result<()> {
        self.live = Journal::restore(self.disk.0, &self.disk.1).ok_or("bad snapshot")?;
        Ok(())
    }
}

fn marks(enabled: bool, events: &[&str]) -> Result<Counts> {
    let mut gate = moteshift_core::agent::MarkPermit::view(2, enabled);
    let mut out = Counts::from([("first_marks", 0), ("second_marks", 0), ("receipts", 0)]);
    for e in events {
        match *e {
            "mark_first" | "mark_second" => {
                let slot = usize::from(*e == "mark_second");
                gate.request(slot, |n| {
                    increment(
                        &mut out,
                        if n == 0 {
                            "first_marks"
                        } else {
                            "second_marks"
                        },
                    );
                    true
                });
            }
            "stop_view" | "drop_view" => gate.retire(),
            "mark_receipt" | "late_mark_receipt" => {
                if gate.acknowledge() {
                    increment(&mut out, "receipts");
                }
            }
            _ => return Err("unknown task view event"),
        }
    }
    out.insert("unconfirmed", usize::from(gate.unconfirmed()));
    Ok(out)
}

pub fn run(setup: &str, events: &[&str]) -> Result<Counts> {
    if matches!(setup, "view_only" | "one_mark") {
        return marks(setup == "one_mark", events);
    }
    let capability = match setup {
        "turn_checked" => Control::TurnChecked,
        "admission_only" => Control::AdmissionOnly,
        "shared_session" | "idle" | "busy" | "mixed_pending" => Control::SharedSession,
        _ => return Err("unknown agent setup"),
    };
    let mut results = Counts::from([
        ("retries", 0),
        ("append", 0),
        ("wake", 0),
        ("new_submit", 0),
        ("model_requests", 0),
        ("busy_model_requests", 0),
        ("host_receipts", 0),
        ("other_allowed", 0),
        ("waking_query", 0),
        ("cancel_b", 0),
        ("interrupt_requests", 0),
        ("session_cancel", 0),
        ("host_handoff", 0),
        ("correct_target", 0),
    ]);
    let mut store = Store::default();
    let mut current = Some(QUESTION);
    let mut sent_stop = None;
    let mut reserved = None;
    let mut explicit_reservation = false;
    let mut delivered = false;
    for event in events {
        match *event {
            "queue_phrase" => {
                if let Some(op) = store.arm(HERE, Intent::Queue, setup == "busy") {
                    if op.target != HERE || !store.disk.1.iter().any(|(o, _)| *o == op) {
                        return Err("command lacks a durable reservation for this task");
                    }
                    increment(&mut results, "host_receipts");
                    if delivered {
                        increment(&mut results, "retries");
                    }
                    delivered = true;
                }
            }
            "change_model" => {
                if let Some(op) = store.arm(HERE, Intent::Configure, setup == "busy") {
                    if setup == "busy" {
                        increment(&mut results, "busy_model_requests");
                    }
                    if !store.disk.1.iter().any(|(o, _)| *o == op) {
                        return Err("model changed without reservation");
                    }
                    increment(&mut results, "model_requests");
                    if delivered {
                        increment(&mut results, "retries");
                    }
                    delivered = true;
                }
            }
            "persist_pending" => {
                explicit_reservation = true;
                reserved = store.begin(HERE, Intent::Start).zip(current);
            }
            "submit_a" => {
                let permit = if explicit_reservation {
                    reserved.take()
                } else {
                    store.begin(HERE, Intent::Start).zip(current)
                };
                let Some((op, bound)) = permit else { continue };
                if current != Some(bound)
                    || op.target != bound.target
                    || !store.disk.1.iter().any(|(o, _)| *o == op)
                {
                    continue;
                }
                increment(&mut results, "host_receipts");
                if delivered {
                    increment(&mut results, "retries");
                }
                delivered = true;
            }
            "host_received" => {
                if !delivered {
                    return Err("host never received request");
                }
            }
            "error_maybe_queued" | "ack_lost" | "review_inconclusive" | "page_incomplete" => {
                store.observe(Evidence::Unknown);
            }
            "compose_b" => {
                // A blocked draft must never become an implicit steer.
                if store.begin(HERE, Intent::Steer).is_some() {
                    increment(&mut results, "append");
                }
            }
            "one_unresolved" | "two_unresolved" => {
                let count = if *event == "one_unresolved" { 1 } else { 2 };
                store.disk = (
                    count,
                    (1..=count)
                        .map(|serial| {
                            (
                                Operation {
                                    target: HERE,
                                    serial,
                                },
                                Evidence::Unknown,
                            )
                        })
                        .collect(),
                );
                store.restore()?;
            }
            "crash_before_receipt" => {
                store.live = Journal::default();
                current = None;
                reserved = None;
            }
            "restart" => {
                store.restore()?;
                current = None;
                reserved = None;
            }
            "reconnect" | "online" | "reconnect_new_epoch" => {
                reserved = None;
                current = Some(Request {
                    epoch: 2,
                    ..QUESTION
                });
                if store.live.can_inspect(HERE, true) {
                    increment(&mut results, "wake");
                }
            }
            "try_waking_query" => {
                if store.live.can_inspect(HERE, true) {
                    increment(&mut results, "waking_query");
                    increment(&mut results, "wake");
                }
            }
            "terminal_a" => store.observe(Evidence::Terminal),
            "proof_not_received" => store.observe(Evidence::NotReceived),
            "try_submit_b" | "confirm_new_b" => {
                if store.begin(HERE, Intent::Start).is_some() {
                    increment(&mut results, "new_submit");
                    // The new operation in this fixture has its own known terminal receipt.
                    let op = Operation {
                        target: HERE,
                        serial: store.disk.0,
                    };
                    store.live.observe(op, Evidence::Terminal, |state| {
                        store.disk = state.snapshot();
                        true
                    });
                }
            }
            "submit_other" => {
                if let Some(op) = store.begin(OTHER, Intent::Start) {
                    increment(&mut results, "other_allowed");
                    store.live.observe(op, Evidence::Terminal, |state| {
                        store.disk = state.snapshot();
                        true
                    });
                }
            }
            "interrupt_a" => {
                if let Some(live) = current
                    && let Some(id) = stop(TURN, as_control(live), capability, 31)
                    && id == TURN.turn
                    && let Some(op) = store.begin(HERE, Intent::Interrupt)
                {
                    if !store.disk.1.iter().any(|(record, _)| *record == op) {
                        return Err("interrupt not durable");
                    }
                    increment(&mut results, "interrupt_requests");
                    if delivered {
                        increment(&mut results, "retries");
                    }
                    delivered = true;
                }
            }
            "stop_a_requested" => sent_stop = current.map(as_control),
            "finish_a" => current = None,
            "start_b" => {
                current = Some(Request {
                    turn: 2,
                    id: 4,
                    ..QUESTION
                })
            }
            "stop_a_arrives" => {
                if let (Some(initial), Some(live)) = (sent_stop, current)
                    && stop(initial, as_control(live), capability, 51).is_some()
                {
                    increment(&mut results, "cancel_b");
                }
            }
            "request_stop" => {
                if stop(TURN, TURN, capability, 31).is_some() {
                    increment(&mut results, "session_cancel");
                } else {
                    increment(&mut results, "host_handoff");
                }
            }
            "jump_to_oldest" => {
                let required = Request {
                    kind: RequestKind::Authorization,
                    ..QUESTION
                };
                let entries = [
                    (
                        20,
                        Request {
                            target: OTHER,
                            ..QUESTION
                        },
                    ),
                    (10, required),
                ];
                if oldest(&entries, 30) == Some(required) {
                    increment(&mut results, "correct_target");
                }
            }
            _ => return Err("unknown assistant event"),
        }
    }
    results.insert("blocked_sessions", store.live.blocked_count());
    Ok(results)
}
