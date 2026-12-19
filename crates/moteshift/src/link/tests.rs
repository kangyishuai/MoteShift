//! Offline only. Connections are direct 127.0.0.1 sockets. No multicast,
//! system credential lookup, assistant, device APIs or external data.
use super::*;
use crate::storage::Result;
use std::{
    net::{Ipv4Addr, TcpListener, TcpStream},
    time::Duration,
};

fn sample() -> Result<(Pair, Pair)> {
    let a = Identity::create("same")?;
    let b = Identity::create("same")?;
    let left = a.trust(b.public(), &b.public().fingerprint()?)?;
    let right = b.trust(a.public(), &a.public().fingerprint()?)?;
    Ok((left, right))
}
fn sockets() -> Result<(TcpStream, TcpStream)> {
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
