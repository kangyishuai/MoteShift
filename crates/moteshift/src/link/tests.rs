//! Offline only. Connections are direct 127.0.0.1 sockets. No multicast,
//! system credential lookup, assistant, device APIs or external data.
use super::*;
use crate::storage::Result;
use std::{
    net::{Ipv4Addr, TcpListener, TcpStream},
    time::Duration,
};

pub(super) fn sample() -> Result<(Pair, Pair)> {
    let a = Identity::create("same")?;
    let b = Identity::create("same")?;
    let left = a.trust(b.public(), &b.public().fingerprint()?)?;
    let right = b.trust(a.public(), &a.public().fingerprint()?)?;
    Ok((left, right))
}
pub(super) fn sockets() -> Result<(TcpStream, TcpStream)> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| IO)?;
    let first = TcpStream::connect(listener.local_addr().map_err(|_| IO)?).map_err(|_| IO)?;
    Ok((first, listener.accept().map_err(|_| IO)?.0))
}
fn round(
    pairs: (&Pair, &Pair),
    sender: &Sender,
    rx: &mut Receiver,
    selection: Option<&Selection>,
    command: Command,
    seen: &mut Vec<Command>,
) -> Result<Acknowledgement> {
    let (a, b) = sockets()?;
    let stop = selection
        .map(|v| v.switch.clone())
        .unwrap_or_else(|| Switch::window(Duration::from_secs(10)));
    let order = sender.plan(&stop, selection, command)?;
    std::thread::scope(|scope| {
        let srv = scope.spawn(|| {
            receive(
                wire::synthetic(b, false, &stop),
                pairs.1,
                &stop,
                rx,
                |msg| {
                    msg.apply(&stop, |action| {
                        seen.push(action);
                        true
                    });
                },
            )
        });
        let sent = wire::perform(a, pairs.0, sender, order);
        srv.join().map_err(|_| IO)??;
        sent
    })
}

#[test]
fn only_explicit_private_interfaces_are_accepted() {
    for ip in [
        "127.0.0.1",
        "0.0.0.0",
        "169.254.1.1",
        "192.0.2.20",
        "224.0.0.1",
        "100.64.0.1",
    ] {
        assert!(!ip.parse::<Ipv4Addr>().is_ok_and(private));
    }
    assert!(
        Listener::pairing(
            Ipv4Addr::UNSPECIFIED,
            &Switch::window(Duration::from_secs(1))
        )
        .is_err()
    );
    assert!(
        Listener::secured(Ipv4Addr::LOCALHOST, &Switch::window(Duration::from_secs(1))).is_err()
    );
    assert!(private(Ipv4Addr::new(192, 168, 0, 1)));
    let host = Ipv4Addr::new(10, 0, 0, 5);
    assert!(discovery::unicast(
        host,
        Ipv4Addr::new(255, 255, 0, 0),
        Ipv4Addr::new(10, 0, 1, 0)
    ));
    for bad in [0, 127] {
        assert!(!discovery::unicast(
            host,
            Ipv4Addr::new(255, 255, 255, 128),
            Ipv4Addr::new(10, 0, 0, bad)
        ));
    }
    assert!(Receiver::new(Grants::default()).is_err());
    for msg in [
        r#"{"type":"shell"}"#,
        r#"{"type":"select","run":true}"#,
        r#"{"type":"page","direction":"confirm"}"#,
        r#"{"type":"approve"}"#,
    ] {
        assert!(serde_json::from_str::<Command>(msg).is_err());
    }
}
#[test]
fn a_card_carries_no_command_or_secret_and_trust_is_specific() -> Result<()> {
    let own = Identity::create("Desk")?;
    let other = Identity::create("Desk")?;
    assert!(
        own.trust(own.public(), &own.public().fingerprint()?)
            .is_err()
    );
    assert!(
        own.trust(other.public(), &own.public().fingerprint()?)
            .is_err()
    );
    let mut raw = serde_json::to_value(own.public()).map_err(|_| INVALID)?;
    assert_eq!(raw.as_object().ok_or(INVALID)?.len(), 3);
    raw["action"] = serde_json::json!("confirm");
    assert!(serde_json::from_value::<Card>(raw).is_err());
    let pair = own.trust(other.public(), &other.public().fingerprint()?)?;
    let stored = pair.seal_for_vault()?;
    let restored = Pair::from_vault(&stored)?;
    assert_eq!(restored.local().fingerprint()?, own.public().fingerprint()?);
    assert_eq!(
        restored.peer().fingerprint()?,
        other.public().fingerprint()?
    );
    assert!(Pair::from_vault("{}").is_err());
    let (a, b) = sockets()?;
    let sw = Switch::window(Duration::from_secs(1));
    assert!(answer(wire::synthetic(a, false, &sw), &own.public(), &sw).is_err());
    assert!(
        receive(
            wire::synthetic(b, true, &sw),
            &pair,
            &sw,
            &mut Receiver::new(Grants {
                text: true,
                pages: false
            })?,
            |_| {}
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn mutual_tls_both_directions_and_one_shot_drafts() -> Result<()> {
    let (a, b) = sample()?;
    for (local, remote) in [(&a, &b), (&b, &a)] {
        let mut rx = Receiver::new(Grants {
            text: true,
            pages: false,
        })?;
        let mut seen = Vec::new();
        let tx = Sender::new()?;
        let link = (local, remote);
        let s = round(link, &tx, &mut rx, None, Command::Select {}, &mut seen)?.selected;
        let draft = Command::Draft {
            text: "保留 0.05。不要提交。".into(),
        };
        let ack = round(link, &tx, &mut rx, Some(&s), draft.clone(), &mut seen)?;
        assert_eq!(ack.receipt, Receipt::Stored);
        assert!(
            round(
                link,
                &tx,
                &mut rx,
                Some(&s),
                Command::Page {
                    direction: Direction::Next
                },
                &mut seen
            )
            .is_err()
        );
        assert_eq!(seen, [Command::Select {}, draft.clone()]);
        let mut restarted = Receiver::new(s.grants())?;
        assert!(round(link, &tx, &mut restarted, Some(&s), draft, &mut seen).is_err());
        assert_eq!(seen.len(), 2);
    }
    Ok(())
}

#[test]
fn changing_identity_with_the_same_name_cannot_deliver() -> Result<()> {
    let (a, b) = sample()?;
    let (other, _) = sample()?;
    let source = Sender::new()?;
    let rx = &mut Receiver::new(Grants {
        text: false,
        pages: true,
    })?;
    let mut seen = Vec::new();
    for pair in [(&other, &b), (&a, &other)] {
        assert!(round(pair, &source, rx, None, Command::Select {}, &mut seen).is_err());
    }
    assert!(seen.is_empty());
    let s = round((&a, &b), &source, rx, None, Command::Select {}, &mut seen)?.selected;
    let action = Command::Page {
        direction: Direction::Previous,
    };
    let ack = round((&a, &b), &source, rx, Some(&s), action.clone(), &mut seen)?;
    assert_eq!(ack.receipt, Receipt::Moved);
    assert!(
        round(
            (&a, &b),
            &source,
            rx,
            Some(&s),
            Command::Draft { text: "x".into() },
            &mut seen
        )
        .is_err()
    );
    assert_eq!(seen, [Command::Select {}, action]);
    Ok(())
}

#[test]
fn invalidation_before_ui_delivery_and_replayed_packets_have_zero_effects() -> Result<()> {
    let src = Sender::new()?;
    let mut rx = Receiver::new(Grants {
        text: true,
        pages: true,
    })?;
    let gate = Switch::window(Duration::from_secs(5));
    let h = rx.hello()?;
    let p = src.frame("example", &h, src.plan(&gate, None, Command::Select {})?)?;
    let data = serde_json::to_vec(&p).map_err(|_| INVALID)?;
    let mut seen = 0;
    rx.accept(&h, p, &gate, gate.expires(), |r| {
        r.apply(&gate, |_| {
            seen += 1;
            true
        });
    })?;
    let p = serde_json::from_slice(&data).map_err(|_| INVALID)?;
    assert!(
        rx.accept(&h, p, &gate, gate.expires(), |_| seen += 1)
            .is_err()
    );
    let h = rx.hello()?;
    let p = src.frame("example", &h, src.plan(&gate, None, Command::Select {})?)?;
    assert!(
        rx.accept(&h, p, &gate, gate.expires(), |r| {
            gate.stop();
            r.apply(&gate, |_| {
                seen += 1;
                true
            });
        })
        .is_err()
    );
    assert_eq!(seen, 1);
    assert!(Switch::window(Duration::ZERO).check().is_err());
    Ok(())
}

#[test]
fn revocation_is_bound_to_the_original_window_on_both_sides() -> Result<()> {
    let old = Switch::window(Duration::from_secs(3));
    let fresh = Switch::window(Duration::from_secs(3));
    let (a, b) = sockets()?;
    let handshake = wire::synthetic(a, true, &old);
    let data = wire::synthetic(b, false, &old);
    let local = Identity::create("left")?;
    let other = Identity::create("right")?;
    let proof = other.public().fingerprint()?;
    let offer = Candidate {
        stop: old.clone(),
        local: local.public().fingerprint()?,
        card: other.public(),
    };
    old.stop();
    assert!(offer.approve(&local, &fresh, &proof).is_err());
    assert!(answer(handshake, &local.public(), &fresh).is_err());
    let pair = sample()?;
    let mut rx = Receiver::new(Grants {
        text: true,
        pages: true,
    })?;
    assert!(receive(data, &pair.1, &fresh, &mut rx, |_| {}).is_err());
    let tx = Sender::new()?;
    let mut seen = Vec::new();
    let selected = round(
        (&pair.0, &pair.1),
        &tx,
        &mut rx,
        None,
        Command::Select {},
        &mut seen,
    )?
    .selected;
    let step = Command::Page {
        direction: Direction::Next,
    };
    let first = tx.plan(&selected.switch, Some(&selected), step.clone())?;
    let second = tx.plan(&selected.switch, Some(&selected), step.clone())?;
    let h = rx.hello()?;
    assert!(tx.frame(&pair.1.local().fingerprint()?, &h, first).is_err());
    let packet = tx.frame(&pair.1.local().fingerprint()?, &h, second)?;
    assert!(
        rx.accept(&h, packet, &fresh, std::time::Instant::now(), |_| seen
            .push(step.clone()))
            .is_err()
    );
    assert_eq!(seen.len(), 1);
    selected.switch.stop();
    assert!(tx.plan(&fresh, Some(&selected), step).is_err());
    Ok(())
}

#[test]
fn reselect_replaces_the_old_origin_without_reopening_the_receiver() -> Result<()> {
    let (a, b) = sample()?;
    let mut rx = Receiver::new(Grants {
        text: true,
        pages: true,
    })?;
    let mut seen = Vec::new();
    let first = Sender::new()?;
    let old = round(
        (&a, &b),
        &first,
        &mut rx,
        None,
        Command::Select {},
        &mut seen,
    )?
    .selected;
    let fresh = Sender::new()?;
    let now = round(
        (&a, &b),
        &fresh,
        &mut rx,
        None,
        Command::Select {},
        &mut seen,
    )?
    .selected;
    let press = Command::Page {
        direction: Direction::Next,
    };
    assert!(
        round(
            (&a, &b),
            &first,
            &mut rx,
            Some(&old),
            press.clone(),
            &mut seen
        )
        .is_err()
    );
    assert!(
        round(
            (&a, &b),
            &first,
            &mut rx,
            None,
            Command::Select {},
            &mut seen
        )
        .is_err()
    );
    round(
        (&a, &b),
        &fresh,
        &mut rx,
        Some(&now),
        press.clone(),
        &mut seen,
    )?;
    assert_eq!(seen, [Command::Select {}, Command::Select {}, press]);
    Ok(())
}

#[test]
fn a_shared_window_is_a_single_alias_never_a_general_input_grant() -> Result<()> {
    let (a, b) = sample()?;
    for (left, right) in [(&a, &b), (&b, &a)] {
        let sender = Sender::new()?;
        let offer = WindowChoice {
            ticket: "3a".repeat(16),
            label: "演示窗口 1".into(),
        };
        let mut receiver = Receiver::windows(vec![offer.clone()])?;
        let mut seen = Vec::new();
        let selected = round(
            (left, right),
            &sender,
            &mut receiver,
            None,
            Command::Select {},
            &mut seen,
        )?
        .selected;
        assert_eq!(selected.choices(), std::slice::from_ref(&offer));
        assert_eq!(selected.grants(), Grants::default());
        for bad in [
            Command::Page {
                direction: Direction::Next,
            },
            Command::Draft {
                text: "secret".into(),
            },
            Command::Focus {
                ticket: "3b".repeat(16),
            },
        ] {
            assert!(sender.plan(&selected.switch, Some(&selected), bad).is_err());
        }
        let take = Command::Focus {
            ticket: offer.ticket,
        };
        let ack = round(
            (left, right),
            &sender,
            &mut receiver,
            Some(&selected),
            take.clone(),
            &mut seen,
        )?;
        assert_eq!(ack.receipt, Receipt::Reserved);
        assert_eq!(seen, [Command::Select {}, take]);
        assert!(receiver.hello().is_err());
    }
    Ok(())
}

#[test]
fn matching_public_labels_are_not_distinct_window_choices() {
    for (a, b) in [
        ("A", "Ａ"),
        ("x（1）", "X(1)"),
        ("A", "Ⓐ"),
        ("Ⅰ", "i"),
        ("正常", "a\u{3164}b"),
    ] {
        let rows = [
            WindowChoice {
                label: a.into(),
                ticket: "ab".repeat(16),
            },
            WindowChoice {
                label: b.into(),
                ticket: "cd".repeat(16),
            },
        ];
        assert!(!WindowChoice::validate(&rows));
        assert!(Receiver::windows(rows.into()).is_err());
    }
    let names = [
        WindowChoice {
            label: "文稿 Ａ".into(),
            ticket: "aa".repeat(16),
        },
        WindowChoice {
            label: "文稿 B".into(),
            ticket: "bb".repeat(16),
        },
    ];
    assert!(WindowChoice::validate(&names));
    assert_eq!(names[0].label, "文稿 Ａ");
}
#[test]
fn alias_limits_and_single_surface_receipts() {
    let c = WindowChoice {
        ticket: "ae".repeat(16),
        label: "Demo".into(),
    };
    assert!(Receiver::windows(Vec::new()).is_err());
    assert!(Receiver::windows(vec![c.clone(), c.clone()]).is_err());
    for name in [
        "",
        " A",
        "A\nB",
        "a/B",
        "<b>escape</b>",
        "a\u{202e}b",
        "abcdefghijklmnopqrstuvwxyz",
    ] {
        assert!(
            Receiver::windows(vec![WindowChoice {
                label: name.into(),
                ..c.clone()
            }])
            .is_err()
        );
    }
    assert!(
        Receiver::windows(vec![
            c,
            WindowChoice {
                ticket: "7a".repeat(16),
                label: "dEmO".into()
            }
        ])
        .is_err()
    );
    let d = WindowChoice {
        ticket: "actual title".into(),
        label: "普通窗口".into(),
    };
    assert!(Receiver::windows(vec![d]).is_err());
}

#[test]
fn expired_window_and_late_refusal_consume_the_same_permission() -> Result<()> {
    let choice = WindowChoice {
        label: "A".into(),
        ticket: "11".repeat(16),
    };
    let mut rx = Receiver::windows(vec![choice.clone()])?;
    let src = Sender::new()?;
    let gate = Switch::window(Duration::from_secs(3));
    let hello = rx.hello()?;
    let payload = src.frame(
        "example",
        &hello,
        src.plan(&gate, None, Command::Select {})?,
    )?;
    let serialized = serde_json::to_vec(&payload).map_err(|_| INVALID)?;
    let reply = rx.accept(&hello, payload, &gate, gate.expires(), |r| {
        r.apply(&gate, |_| true);
    })?;
    let frame = serde_json::from_slice(&serialized).map_err(|_| INVALID)?;
    let selected = src
        .confirm("example".into(), hello, frame, reply, &gate)?
        .selected;
    assert!(selected.expires() <= gate.expires());
    let raw = Command::Focus {
        ticket: choice.ticket,
    };
    let hello = rx.hello()?;
    let payload = src.frame("example", &hello, src.plan(&gate, Some(&selected), raw)?)?;
    let mut called = 0;
    let result = rx.accept(&hello, payload, &gate, gate.expires(), |r| {
        r.apply(&gate, |_| {
            called += 1;
            false
        });
    })?;
    assert_eq!(result.status, Receipt::Refused);
    assert_eq!(called, 1);
    assert!(rx.spent() && rx.hello().is_err());
    Ok(())
}

#[test]
fn a_draft_only_sender_cannot_use_an_extra_page_grant_on_the_wire() -> Result<()> {
    let (a, b) = sample()?;
    let pair = (&a, &b);
    let mut seen = vec![];
    let tx = Sender::new()?.only_drafts();
    let mut rx = Receiver::new(Grants {
        text: true,
        pages: true,
    })?;
    let s = round(pair, &tx, &mut rx, None, Command::Select {}, &mut seen)?.selected;
    assert!(s.grants().pages);
    for direction in [Direction::Next, Direction::Previous] {
        assert!(
            tx.plan(&s.switch, Some(&s), Command::Page { direction })
                .is_err()
        );
    }
    let message = Command::Draft {
        text: "sample".into(),
    };
    let ack = round(pair, &tx, &mut rx, Some(&s), message.clone(), &mut seen)?;
    assert_eq!(ack.receipt, Receipt::Stored);
    assert_eq!(seen, [Command::Select {}, message]);
    let rx = Receiver::new(Grants {
        text: false,
        pages: true,
    })?;
    let hello = rx.hello()?;
    let gate = Switch::window(Duration::from_secs(3));
    let select = tx.plan(&gate, None, Command::Select {})?;
    assert!(tx.frame(&b.local().fingerprint()?, &hello, select).is_err());
    Ok(())
}

#[test]
fn foreground_lost_or_stop_during_final_check_cannot_store_a_draft() -> Result<()> {
    for stop in [false, true] {
        let (local, remote) = sample()?;
        let sender = Sender::new()?.only_drafts();
        let mut receiver = Receiver::new(Grants {
            text: true,
            pages: false,
        })?;
        let mut seen = Vec::new();
        let choice = round(
            (&local, &remote),
            &sender,
            &mut receiver,
            None,
            Command::Select {},
            &mut seen,
        )?
        .selected;
        let gate = Switch::window(Duration::from_secs(5));
        let h = receiver.hello()?;
        let order = sender.plan(
            &choice.switch,
            Some(&choice),
            Command::Draft {
                text: "合成".into(),
            },
        )?;
        let p = sender.frame(&local.peer().fingerprint()?, &h, order)?;
        let mut checks = 0;
        let reply = receiver.accept(&h, p, &gate, gate.expires(), |request| {
            assert!(!request.apply_if(
                &gate,
                || {
                    checks += 1;
                    if stop {
                        gate.stop();
                    }
                    stop
                },
                |cmd| {
                    seen.push(cmd);
                    true
                }
            ));
        });
        if stop {
            assert!(matches!(reply, Err(OFF)));
        } else {
            assert_eq!(reply?.status, Receipt::Refused);
        }
        assert_eq!(checks, 1);
        assert_eq!(seen, [Command::Select {}]);
    }
    Ok(())
}

#[test]
fn an_inbox_commit_followed_by_a_lost_wire_receipt_is_not_sent_again() -> Result<()> {
    use moteshift_core::draft::outbox::{Outbox, Outcome};
    let (local, remote) = sample()?;
    let sender = Sender::new()?.only_drafts();
    let mut receiver = Receiver::new(Grants {
        text: true,
        pages: false,
    })?;
    let mut seen = Vec::new();
    let selected = round(
        (&local, &remote),
        &sender,
        &mut receiver,
        None,
        Command::Select {},
        &mut seen,
    )?
    .selected;
    let mut book = Outbox::default();
    let turn = book.preview().ok_or(INVALID)?;
    assert!(book.submit(turn, false));
    let action = Command::Draft {
        text: "合成草稿".into(),
    };
    let order = sender.plan(&selected.switch, Some(&selected), action.clone())?;
    let (a, b) = sockets()?;
    let inbox = Switch::window(Duration::from_secs(5));
    std::thread::scope(|scope| -> Result<()> {
        let server = scope.spawn(|| {
            receive(
                wire::synthetic(b, false, &inbox),
                &remote,
                &inbox,
                &mut receiver,
                |message| {
                    assert!(message.apply(&inbox, |cmd| {
                        seen.push(cmd);
                        true
                    }));
                    // Lose the connection after the inbox commits, before the TLS reply.
                    inbox.stop();
                },
            )
        });
        let result = wire::perform(a, &local, &sender, order);
        assert_eq!(server.join().map_err(|_| IO)?, Err(OFF));
        assert!(matches!(result, Err(UNKNOWN)));
        Ok(())
    })?;
    assert!(selected.switch.check().is_ok());
    assert!(book.settle(turn, Outcome::Unknown));
    for checked in [false, true] {
        assert!(!book.submit(turn, checked));
    }
    let next = book.preview().ok_or(INVALID)?;
    assert!(!book.submit(next, false));
    assert_eq!(book.last(), Some((turn, Outcome::Unknown)));
    assert_eq!(seen, [Command::Select {}, action]);
    Ok(())
}

// The synthetic inbox actually receives the text. Lose the observation
// only at the sending application's boundary, after transport completed.
#[test]
fn first_inbox_delivery_survives_a_lost_ui_receipt_without_an_automatic_repeat() -> Result<()> {
    use moteshift_core::draft::outbox::{Outbox, Outcome};
    let (local, remote) = sample()?;
    let link = (&local, &remote);
    let sender = Sender::new()?.only_drafts();
    let mut receiver = Receiver::new(Grants {
        text: true,
        pages: true,
    })?;
    let mut seen = Vec::new();
    let choice = round(
        link,
        &sender,
        &mut receiver,
        None,
        Command::Select {},
        &mut seen,
    )?
    .selected;
    let mut book = Outbox::default();
    let turn = book.preview().ok_or("review")?;
    let selected = "第二行 🪶\r\n只传这段";
    let mut calls = 0;
    for _ in 0..3 {
        if book.submit(turn, false) {
            calls += 1;
            let ack = round(
                link,
                &sender,
                &mut receiver,
                Some(&choice),
                Command::Draft {
                    text: selected.into(),
                },
                &mut seen,
            )?;
            assert_eq!(ack.receipt, Receipt::Stored);
            book.stop();
            assert!(!book.settle(turn, Outcome::Stored));
        }
    }
    assert_eq!(calls, 1);
    assert_eq!(book.last(), Some((turn, Outcome::Unknown)));
    assert_eq!(
        seen,
        [
            Command::Select {},
            Command::Draft {
                text: selected.into()
            }
        ]
    );
    Ok(())
}
