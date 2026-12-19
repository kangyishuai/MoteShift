//! Counterexamples for the independent policy layer. No clocks or device calls.
use moteshift_core::agent::{Control, Conversation, Request, RequestKind, stop};

fn session(id: u64) -> Conversation {
    Conversation {
        device: 1,
        host: 7,
        session: id,
    }
}

fn request() -> Request {
    Request {
        target: session(5),
        epoch: 1,
        turn: 11,
        id: 17,
        revision: 2,
        kind: RequestKind::Question,
        expires_ms: 100,
    }
}

#[test]
fn late_stop_does_not_stop_new_turn() {
    for kind in [RequestKind::Question, RequestKind::Authorization] {
        let other = Request { kind, ..request() };
        for capability in [Control::TurnChecked, Control::Exclusive] {
            assert_eq!(stop(other, other, capability, 40), None);
        }
    }
    let a = Request {
        kind: RequestKind::Turn,
        ..request()
    };
    assert!(!a.can_answer(a, 40));
    let b = Request {
        turn: a.turn + 1,
        ..a
    };
    assert_eq!(stop(a, b, Control::TurnChecked, 40), None);
    assert_eq!(stop(a, a, Control::SharedSession, 40), None);
    assert_eq!(stop(a, a, Control::AdmissionOnly, 40), None);
    assert_eq!(stop(a, a, Control::Exclusive, 40), Some(a.turn));
    assert_eq!(stop(a, a, Control::TurnChecked, 40), Some(a.turn));
    assert_eq!(stop(a, a, Control::TurnChecked, a.expires_ms), None);
}

#[test]
fn reply_requires_the_same_live_question_at_execution() {
    let original = request();
    assert!(original.can_answer(original, 99));
    for changed in [
        Request {
            revision: 3,
            ..original
        },
        Request {
            target: session(8),
            ..original
        },
        Request {
            epoch: 2,
            ..original
        },
        Request { id: 19, ..original },
        Request {
            turn: 100,
            ..original
        },
        Request {
            kind: RequestKind::Authorization,
            ..original
        },
    ] {
        assert!(!original.can_answer(changed, 15));
    }
    let approval = Request {
        kind: RequestKind::Authorization,
        ..original
    };
    assert!(!approval.can_answer(approval, 12));
    assert!(!original.can_answer(original, 100));
}
use moteshift_core::agent::{Evidence, Intent, Journal, Operation, oldest};

#[test]
fn missing_commit_record_blocks_delivery_and_failed_settlement_stays_frozen() {
    let mut log = Journal::default();
    let s = session(10);
    let reserve = |log: &mut Journal, ok| {
        log.reserve(s, false, Some(Intent::Start), &[Intent::Start], |_| ok)
    };
    assert!(reserve(&mut log, false).is_none());
    assert_eq!(log.snapshot(), (0, vec![]));
    let Some(op) = reserve(&mut log, true) else {
        panic!("expected persisted operation")
    };
    assert_eq!(log.snapshot(), (1, vec![(op, Evidence::Unknown)]));
    assert!(log.observe(op, Evidence::Queued, |_| true));
    for info in [Evidence::Unknown, Evidence::NotReceived] {
        assert!(!log.observe(op, info, |_| true));
    }
    assert!(!log.observe(op, Evidence::Terminal, |_| false));
    assert!(reserve(&mut log, true).is_none());
    assert!(!log.can_inspect(s, true));
    assert!(log.can_inspect(s, false));
    assert!(log.observe(op, Evidence::Terminal, |_| true));
    assert!(!log.observe(op, Evidence::Terminal, |_| true));
    assert_eq!(log.snapshot(), (1, vec![]));
    let next = reserve(&mut log, true);
    assert!(next.is_some_and(|new| new.serial > op.serial));
    assert!(!log.observe(op, Evidence::Terminal, |_| true));
    assert!(log.blocked(s));
}

#[test]
fn only_the_exact_operation_can_be_reconciled_after_reconnect() {
    let a = Operation {
        target: session(5),
        serial: 1,
    };
    let b = Operation { serial: 2, ..a };
    let Some(mut journal) = Journal::restore(2, &[(a, Evidence::Unknown), (b, Evidence::Unknown)])
    else {
        panic!("snapshot")
    };
    assert_eq!(journal.blocked_count(), 1);
    for target in [
        session(6),
        Conversation {
            device: 2,
            ..a.target
        },
        Conversation {
            host: 4,
            ..a.target
        },
    ] {
        assert!(!journal.blocked(target));
        assert!(!journal.observe(Operation { target, ..a }, Evidence::Terminal, |_| true));
    }
    assert!(journal.observe(b, Evidence::NotReceived, |_| true));
    assert!(journal.blocked(a.target));
    assert!(journal.observe(a, Evidence::Terminal, |_| true));
    assert!(!journal.blocked(a.target));
    assert!(Journal::restore(0, &[(b, Evidence::Unknown)]).is_none());
    assert!(Journal::restore(2, &[(b, Evidence::Unknown), (b, Evidence::Queued)]).is_none());
    assert!(Journal::restore(1, &[(a, Evidence::Terminal)]).is_none());
}

#[test]
fn busy_and_idle_delivery_do_not_substitute_for_one_another() {
    for busy in [true, false] {
        for intent in [
            None,
            Some(Intent::Queue),
            Some(Intent::Steer),
            Some(Intent::Start),
            Some(Intent::Configure),
            Some(Intent::Interrupt),
        ] {
            for supported in [
                Intent::Queue,
                Intent::Steer,
                Intent::Start,
                Intent::Configure,
                Intent::Interrupt,
            ] {
                let mut journal = Journal::default();
                let op = journal.reserve(session(5), busy, intent, &[supported], |_| true);
                let compatible = matches!(
                    (busy, intent),
                    (
                        true,
                        Some(Intent::Queue | Intent::Steer | Intent::Interrupt)
                    ) | (false, Some(Intent::Start))
                        | (_, Some(Intent::Configure))
                );
                assert_eq!(op.is_some(), compatible && intent == Some(supported));
            }
        }
    }
}

#[test]
fn one_hundred_jumps_keep_the_full_target_across_identical_titles() {
    let journal = Journal::default();
    for i in 0..100 {
        let oldest_target = Conversation {
            device: i % 2 + 1,
            host: i % 5 + 1,
            session: 1 + i,
        };
        let original = Request {
            target: oldest_target,
            kind: RequestKind::Authorization,
            ..request()
        };
        let other = Request {
            target: Conversation {
                device: 3 - oldest_target.device,
                ..oldest_target
            },
            ..original
        };
        let expired = Request {
            expires_ms: 21,
            ..other
        };
        let mut items = [(30, other), (10, original), (1, expired)];
        items.rotate_left(i as usize % 3);
        assert_eq!(oldest(&items, 40), Some(original));
        assert!(!original.can_answer(original, 40));
        assert_eq!(oldest(&items, 100), None);
        assert_eq!(journal.blocked_count(), 0);
    }
}
#[test]
fn failed_flush_never_forgets_a_positive_receipt() {
    let mut log = Journal::default();
    let Some(op) = log.reserve(
        session(1),
        false,
        Some(Intent::Start),
        &[Intent::Start],
        |_| true,
    ) else {
        panic!("reserve")
    };
    assert!(!log.observe(op, Evidence::Queued, |_| false));
    assert!(!log.observe(op, Evidence::NotReceived, |_| true));
    assert!(log.blocked(op.target));
    assert!(log.observe(op, Evidence::Terminal, |_| true));
}
