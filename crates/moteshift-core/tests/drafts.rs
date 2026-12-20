//! Adversarial orderings and a fake conditional text sink.
use moteshift_core::draft::{Book, Mode, Target, Ticket, WriteResult, Writer};

fn target() -> Target {
    Target {
        machine: 1,
        app: 1,
        window: 11,
        field: 4,
        selection: 1,
        edit: 21,
        assistant: None,
        workflow: 2,
        privacy: 8,
    }
}

fn record(book: &mut Book, dest: Target) -> Ticket {
    let Some(ticket) = book.begin(dest, Mode::Continuous) else {
        panic!("valid recording rejected")
    };
    ticket
}

#[test]
fn all_completion_orders_preserve_sequence_and_commit_only_once() {
    for order in [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ] {
        let mut book = Book::default();
        let tickets = [
            record(&mut book, target()),
            record(&mut book, target()),
            record(&mut book, target()),
        ];
        let batch = tickets[0].batch();
        book.finish();
        for (index, i) in order.into_iter().enumerate() {
            assert!(book.complete(tickets[i], ["one", "two", "three"][i]));
            assert!(!book.complete(tickets[i], "duplicate"));
            if index < 2 {
                assert!(book.ready(batch).is_none());
            }
        }
        assert_eq!(
            book.ready(batch).as_deref(),
            Some(["one", "two", "three"].as_slice())
        );
        let mut effects = 0;
        for _ in 0..2 {
            book.write(batch, Writer::Conditional, |bound, words| {
                assert_eq!(bound, target());
                assert_eq!(words, ["one", "two", "three"]);
                effects += 1;
                WriteResult::Applied
            });
        }
        assert_eq!(effects, 1);
    }
}

#[test]
fn retry_replaces_attempt_and_rerecord_invalidates_late_results() {
    let mut book = Book::default();
    let first = record(&mut book, target());
    let second = record(&mut book, target());
    let third = record(&mut book, target());
    book.finish();
    assert!(book.complete(third, "C"));
    assert!(book.complete(first, "first wording"));
    assert!(book.fail(second));
    let Some(retry) = book.retry(second) else {
        panic!("retry")
    };
    assert!(!book.complete(second, "stale"));
    let Some(revision) = book.rerecord(first) else {
        panic!("revision")
    };
    assert!(!book.complete(first, "outdated"));
    assert!(book.complete(retry, "B"));
    assert!(book.ready(first.batch()).is_none());
    assert!(book.complete(revision, "A"));
    assert_eq!(
        book.ready(first.batch()).as_deref(),
        Some(["A", "B", "C"].as_slice())
    );
}

#[test]
fn focus_aba_never_reopens_the_original_batch() {
    let a = target();
    for b in [
        Target { machine: 2, ..a },
        Target { app: 9, ..a },
        Target { window: 12, ..a },
        Target { field: 5, ..a },
        Target { selection: 2, ..a },
        Target { edit: 22, ..a },
        Target {
            assistant: Some((4, 6)),
            ..a
        },
        Target { workflow: 3, ..a },
        Target { privacy: 5, ..a },
    ] {
        let mut book = Book::default();
        let original = record(&mut book, a);
        book.focus(b);
        book.focus(a);
        let next = record(&mut book, a);
        assert_ne!(original.batch(), next.batch());
        assert!(book.complete(original, "old"));
        assert_eq!(
            book.write(original.batch(), Writer::Conditional, |_, _| panic!(
                "sealed write"
            )),
            WriteResult::Refused
        );
    }
}

#[test]
fn no_blind_paste_or_duplicate_after_unknown_receipt() {
    let mut book = Book::default();
    let first = record(&mut book, target());
    book.finish();
    assert!(book.complete(first, "text"));
    assert_eq!(
        book.write(first.batch(), Writer::Paste, |_, _| panic!("paste")),
        WriteResult::Refused
    );
    let changed = Target {
        edit: 22,
        ..target()
    };
    assert_eq!(
        book.write(first.batch(), Writer::Conditional, |guard, _| {
            assert_ne!(guard, changed);
            WriteResult::Refused
        }),
        WriteResult::Refused
    );
    assert_eq!(
        book.write(first.batch(), Writer::Conditional, |_, _| {
            WriteResult::Unknown
        }),
        WriteResult::Unknown
    );
    assert_eq!(
        book.write(first.batch(), Writer::Conditional, |_, _| panic!(
            "duplicate"
        )),
        WriteResult::Refused
    );
    assert!(book.rerecord(first).is_none());
}
#[test]
fn revoked_grants_and_discarded_batches_stay_retired() {
    let mut book = Book::default();
    let ticket = record(&mut book, target());
    book.revoke(target().privacy);
    assert!(!book.complete(ticket, "late"));
    assert!(book.begin(target(), Mode::Single).is_none());
    let next = Target {
        privacy: 9,
        ..target()
    };
    let fresh = record(&mut book, next);
    assert_ne!(fresh.batch(), ticket.batch());
    assert!(book.discard(fresh.batch()));
    assert!(!book.complete(fresh, "discarded"));
    for _ in 0..20 {
        let batch = record(&mut book, next).batch();
        assert!(book.discard(batch));
    }
}

#[test]
fn full_book_keeps_the_first_draft_and_refuses_excess_instead_of_evicting() {
    let mut book = Book::default();
    let Some(first) = book.begin(target(), Mode::Single) else {
        panic!("first")
    };
    assert!(book.complete(first, "saved"));
    for _ in 1..16 {
        assert!(book.begin(target(), Mode::Single).is_some());
    }
    assert!(book.begin(target(), Mode::Single).is_none());
    assert_eq!(book.preview(first), Some("saved"));
    assert!(book.discard(first.batch()));
    assert!(book.begin(target(), Mode::Single).is_some());
}
#[test]
fn callbacks_cannot_cross_book_lifetimes() {
    let mut a = Book::default();
    let old = record(&mut a, target());
    let mut b = Book::default();
    let current = record(
        &mut b,
        Target {
            machine: 2,
            ..target()
        },
    );
    assert!(!b.complete(old, "old destination"));
    assert!(!b.discard(old.batch()));
    assert!(b.complete(current, "new destination"));
}
#[test]
fn undo_take_changes_ticket_and_ignores_in_flight_completion() {
    let mut book = Book::default();
    let old = record(&mut book, target());
    assert!(book.complete(old, "original"));
    let Some(inflight) = book.rerecord(old) else {
        panic!("rerecord")
    };
    let Some(active) = book.undo_take(inflight) else {
        panic!("undo")
    };
    assert_eq!(book.preview(active), Some("original"));
    assert!(!book.complete(inflight, "overwritten"));
    assert!(book.undo_take(active).is_none());
}

#[test]
fn explicit_omission_has_a_stable_index_and_does_not_make_empty_batches_ready() {
    let mut book = Book::default();
    let a = record(&mut book, target());
    let b = record(&mut book, target());
    let c = record(&mut book, target());
    book.finish();
    assert!(book.complete(a, "A") && book.complete(c, "C") && book.fail(b));
    assert!(book.ready(a.batch()).is_none());
    assert!(book.omit(b));
    assert!(!book.complete(b, "late"));
    assert!(book.retry(b).is_none() && book.rerecord(b).is_none());
    assert_eq!(book.ready(a.batch()), Some(vec!["A", "C"]));
    assert!(book.omit(a) && book.omit(c));
    assert!(book.ready(a.batch()).is_none());
}

#[test]
fn side_effect_then_unwind_is_never_an_automatic_retry() {
    let mut book = Book::default();
    let t = record(&mut book, target());
    book.finish();
    assert!(book.complete(t, "already handed off"));
    let mut count = 0;
    let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        book.write(t.batch(), Writer::Conditional, |_, _| {
            count += 1;
            panic!("adapter lost its receipt after the effect");
        })
    }));
    assert!(interrupted.is_err());
    let outcome = book.write(t.batch(), Writer::Conditional, |_, _| {
        count += 1;
        WriteResult::Applied
    });
    assert_eq!(count, 1);
    assert_eq!(outcome, WriteResult::Refused);
}

#[test]
fn crossing_hosts_and_completing_both_batches_delivers_only_the_new_text() {
    let a = target();
    let b = Target { machine: 2, ..a };
    for order in [[0, 1], [1, 0]] {
        let mut book = Book::default();
        let take = [record(&mut book, a), record(&mut book, b)];
        assert_ne!(take[0].batch(), take[1].batch());
        book.finish();
        for i in order {
            assert!(book.complete(take[i], ["old A", "live B"][i]));
        }
        let mut writes = Vec::new();
        for index in [0, 1, 1, 0] {
            book.write(take[index].batch(), Writer::Conditional, |dest, words| {
                writes.push((dest, words.join("/")));
                WriteResult::Applied
            });
        }
        book.focus(a);
        assert_eq!(
            book.write(take[0].batch(), Writer::Conditional, |dest, words| {
                writes.push((dest, words.join("/")));
                WriteResult::Applied
            }),
            WriteResult::Refused
        );
        assert_eq!(writes, vec![(b, "live B".to_string())]);
    }
}

#[test]
fn removed_positions_never_reset_the_continuous_batch_limit() {
    let mut book = Book::default();
    assert_eq!(book.open_remaining(), None);
    let first = record(&mut book, target());
    assert!(book.complete(first, "first"));
    for n in 1..32 {
        assert_eq!(book.open_remaining(), Some(32 - n));
        let t = record(&mut book, target());
        assert!(book.omit(t));
        assert!(!book.complete(t, "late"));
    }
    assert_eq!(book.open_remaining(), Some(0));
    assert!(book.begin(target(), Mode::Continuous).is_none());
    book.finish();
    assert_eq!(book.open_remaining(), None);
    assert_eq!(
        book.ready(first.batch()).as_deref(),
        Some(["first"].as_slice())
    );
    let another = record(&mut book, target());
    assert_ne!(first.batch(), another.batch());
    assert_eq!(book.open_remaining(), Some(31));
}

#[test]
fn local_removal_never_reopens_a_consumed_batch_or_reassigns_its_old_ticket() {
    let mut book = Book::default();
    let a = record(&mut book, target());
    let b = record(&mut book, target());
    assert!(book.complete(a, "A") && book.complete(b, "B"));
    assert!(!book.forget_consumed(a));
    book.finish();
    assert_eq!(
        book.write(a.batch(), Writer::Conditional, |_, _| WriteResult::Applied),
        WriteResult::Applied
    );
    assert!(book.forget_consumed(a));
    assert!(book.preview(a).is_none());
    assert!(!book.forget_consumed(a) && !book.complete(a, "late"));
    assert_eq!(book.preview(b), Some("B"));
    assert!(book.ready(a.batch()).is_none());
    assert_eq!(
        book.write(a.batch(), Writer::Conditional, |_, _| panic!("replayed")),
        WriteResult::Refused
    );
}
