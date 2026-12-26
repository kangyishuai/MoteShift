//! Single-use path for an already reviewed draft. Human wait time precedes
//! the short-lived selection and command. Neither command can be retried.
use super::*;
use crate::link::Grants;

const TEXT: Grants = Grants {
    text: true,
    pages: false,
};

/// One foreground-only offer on the fixed draft port, for one paired peer.
/// The receiver must initiate both authenticated connections. No content is
/// passed to this object when it starts waiting. Drop to close the listener.
pub struct DraftOffer {
    listener: Listener,
    gate: Switch,
    pair: Pair,
    peer: Ipv4Addr,
}

impl DraftOffer {
    /// Bind only after the user has approved this exact text and recipient.
    /// Never extend the original review beyond its deadline or 45 seconds.
    pub fn bind(
        local: Ipv4Addr,
        peer: Ipv4Addr,
        pair: Pair,
        scope: &Switch,
        until: Instant,
    ) -> Result<Self> {
        let gate = scope.limited(until.min(Instant::now() + Duration::from_secs(45)));
        gate.check()?;
        crate::link::validate_route(local, peer)?;
        let listener = Listener::secured(local, &gate)?;
        Ok(Self {
            listener,
            gate,
            pair,
            peer,
        })
    }

    /// Block on a worker until pickup or expiry. Ask the caller to revalidate
    /// the approved text only after both identities and the inbox match.
    /// A missing result after release is not permission to try again.
    pub fn send(self, release: impl FnOnce() -> Result<String>) -> Result<Receipt> {
        let Self {
            listener,
            gate,
            pair,
            peer,
        } = self;
        let stop = gate.clone();
        offer_steps(
            &pair,
            &gate,
            move |deadline| {
                loop {
                    stop.check()?;
                    if Instant::now() >= deadline {
                        return Err(OFF);
                    }
                    if let Some(next) = listener.poll_from(&stop, peer)? {
                        return Ok(next.stream);
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
            },
            release,
        )
    }
}

fn offer_steps(
    pair: &Pair,
    gate: &Switch,
    mut next: impl FnMut(Instant) -> Result<TcpStream>,
    release: impl FnOnce() -> Result<String>,
) -> Result<Receipt> {
    gate.check()?;
    let sender = Sender::new()?.only_drafts();
    let first = next(gate.expires())?;
    let ack = serve(
        first,
        pair,
        &sender,
        sender.plan(gate, None, Command::Select {})?,
    )?;
    if ack.receipt != Receipt::Ready
        || ack.selected.grants() != TEXT
        || !ack.selected.choices().is_empty()
    {
        return Err(INVALID);
    }
    gate.check()?;
    let until = ack
        .selected
        .expires()
        .min(Instant::now() + Duration::from_secs(7));
    let second = next(until)?;
    drop(next);
    let mut wire = server(second, pair, gate, DRAFT, until)?;
    let deadline = wire.sock.deadline.min(until);
    let hello: Hello = read_msg(&mut wire, 1024)?;
    if !sender.accepts_pickup(&hello) {
        return Err(INVALID);
    }
    sender.verify_selection(&pair.peer().fingerprint()?, &hello, &ack.selected)?;
    gate.check()?;
    if Instant::now() >= deadline {
        return Err(OFF);
    }
    let text = release()?;
    let mut order = sender.plan(gate, Some(&ack.selected), Command::Draft { text })?;
    order.deadline = order.deadline.min(deadline);
    Ok(send_reviewed(&mut wire, deadline, pair, &sender, order, hello)?.receipt)
}

/// Request exactly one draft from the reviewed peer, using a new text-only
/// inbox and two short connections. Deliver selection then text for separate
/// foreground admission. An error after admission may mean the reply was lost.
pub fn collect_one(
    local: Ipv4Addr,
    peer: Ipv4Addr,
    pair: &Pair,
    scope: &Switch,
    deliver: impl FnMut(Incoming),
) -> Result<Receipt> {
    let gate = scope.limited(Instant::now() + Duration::from_secs(20));
    collect_steps(pair, &gate, || connect(local, peer, TARGET, &gate), deliver)
}

fn collect_steps(
    pair: &Pair,
    gate: &Switch,
    mut connect_once: impl FnMut() -> Result<TcpStream>,
    mut deliver: impl FnMut(Incoming),
) -> Result<Receipt> {
    gate.check()?;
    let mut target = Receiver::new(TEXT)?;
    for required in [Receipt::Ready, Receipt::Stored] {
        gate.check()?;
        let result = request(connect_once()?, pair, gate, &mut target, |message| {
            if message.text_step(required) {
                deliver(message);
            }
        })?;
        if result != required {
            return Err(INVALID);
        }
    }
    gate.check()?;
    Ok(Receipt::Stored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::tests::{sample, sockets};

    #[test]
    fn one_review_delivers_only_the_selected_text_and_cannot_reconnect() -> Result<()> {
        for fault in [
            "complete",
            "cancel-before-text",
            "cancel-at-release",
            "lost-reply",
            "refuse",
            "cancel-at-selection",
            "release-declined",
            "empty",
            "oversize",
        ] {
            let (offer, pickup) = sample()?;
            let give = Switch::window(Duration::from_secs(5));
            let take = Switch::window(Duration::from_secs(5));
            let (a, b) = sockets()?;
            let (c, d) = sockets()?;
            let offered = [b, d].into_iter();
            let mut requested = [a, c].into_iter();
            let mut inbox = Vec::new();
            let mut releases = 0;
            let mut accepted = 0;
            let (sent, got) = std::thread::scope(|scope| {
                let worker = scope.spawn(|| {
                    let mut offered = offered;
                    offer_steps(
                        &offer,
                        &give,
                        |_| {
                            accepted += 1;
                            offered.next().ok_or(INVALID)
                        },
                        || {
                            releases += 1;
                            if fault == "cancel-at-release" {
                                give.stop();
                            }
                            match fault {
                                "release-declined" => Err(OFF),
                                "empty" => Ok(" ".into()),
                                "oversize" => Ok("a".repeat(16385)),
                                _ => Ok("only this".into()),
                            }
                        },
                    )
                });
                let got = collect_steps(
                    &pickup,
                    &take,
                    || requested.next().ok_or(INVALID),
                    |m| {
                        m.apply(&take, |action| match action {
                            Command::Select {} => {
                                if fault == "cancel-before-text" {
                                    give.stop();
                                }
                                if fault == "cancel-at-selection" {
                                    take.stop();
                                }
                                true
                            }
                            Command::Draft { text } if fault != "refuse" => {
                                inbox.push(text);
                                true
                            }
                            _ => false,
                        });
                        if !inbox.is_empty() && fault == "lost-reply" {
                            take.stop();
                        }
                    },
                );
                drop(requested);
                (worker.join().map_err(|_| IO).and_then(|v| v), got)
            });
            assert!(matches!(accepted, 1 | 2));
            assert_eq!(
                inbox.len(),
                usize::from(matches!(fault, "complete" | "lost-reply")),
                "{fault}"
            );
            assert!(inbox.iter().all(|s| s == "only this"));
            assert_eq!(
                releases,
                usize::from(!matches!(
                    fault,
                    "cancel-before-text" | "cancel-at-selection"
                ))
            );
            match fault {
                "complete" => {
                    assert_eq!(sent?, Receipt::Stored);
                    assert_eq!(got?, Receipt::Stored);
                }
                "lost-reply" => {
                    assert_eq!(sent, Err(UNKNOWN));
                    assert!(got.is_err());
                }
                "refuse" => {
                    assert_eq!(sent, Err(crate::link::DECLINED));
                    assert!(got.is_err());
                }
                _ => {
                    assert!(got.is_err() && sent.is_err());
                }
            }
        }
        Ok(())
    }

    #[test]
    fn ready_without_a_second_connection_never_asks_for_the_text() -> Result<()> {
        let (host, partner) = sample()?;
        let (client, server) = sockets()?;
        let mut first = Some(server);
        let mut calls = 0;
        let gate = Switch::window(Duration::from_secs(5));
        std::thread::scope(|scope| -> Result<()> {
            let worker = scope.spawn(|| {
                offer_steps(
                    &host,
                    &gate,
                    |_| {
                        calls += 1;
                        first.take().ok_or(OFF)
                    },
                    || panic!("not ready for the draft"),
                )
            });
            let mut target = Receiver::new(TEXT)?;
            let initial = request(client, &partner, &gate, &mut target, |incoming| {
                incoming.apply(&gate, |c| matches!(c, Command::Select {}));
            })?;
            assert_eq!(initial, Receipt::Ready);
            assert_eq!(worker.join().map_err(|_| IO)?, Err(OFF));
            Ok(())
        })?;
        assert_eq!(calls, 2);
        assert!(gate.check().is_ok());
        Ok(())
    }

    #[test]
    fn a_fresh_inbox_or_different_peer_cannot_receive_the_second_step() -> Result<()> {
        for change_peer in [false, true] {
            let (host, partner) = sample()?;
            let (_, other) = sample()?;
            let gate = Switch::window(Duration::from_secs(5));
            let (a, b) = sockets()?;
            let (c, d) = sockets()?;
            let mut offered = [b, d].into_iter();
            std::thread::scope(|scope| -> Result<()> {
                let worker = scope.spawn(|| {
                    offer_steps(
                        &host,
                        &gate,
                        |_| offered.next().ok_or(INVALID),
                        || panic!("do not release"),
                    )
                });
                let mut original = Receiver::new(TEXT)?;
                let mut changed = Receiver::new(TEXT)?;
                assert_eq!(
                    request(a, &partner, &gate, &mut original, |m| {
                        m.apply(&gate, |action| matches!(action, Command::Select {}));
                    })?,
                    Receipt::Ready
                );
                let second = if change_peer { &other } else { &partner };
                assert!(request(c, second, &gate, &mut changed, |_| panic!("unselected")).is_err());
                assert!(worker.join().map_err(|_| IO)?.is_err());
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn the_second_connection_cannot_request_another_selection() -> Result<()> {
        let (host, partner) = sample()?;
        let (a, b) = sockets()?;
        let (c, d) = sockets()?;
        let gate = Switch::window(Duration::from_secs(6));
        let mut steps = [a, c].into_iter();
        let sender = Sender::new()?.only_drafts();
        let mut displayed = Vec::new();
        std::thread::scope(|scope| -> Result<()> {
            let worker = scope.spawn(|| -> Result<()> {
                for (i, stream) in [b, d].into_iter().enumerate() {
                    let choice = sender.plan(&gate, None, Command::Select {})?;
                    let result = serve(stream, &host, &sender, choice);
                    if i == 0 {
                        assert_eq!(result?.receipt, Receipt::Ready);
                    } else {
                        assert!(result.is_err());
                    }
                }
                Ok(())
            });
            let result = collect_steps(
                &partner,
                &gate,
                || steps.next().ok_or(INVALID),
                |incoming| {
                    incoming.apply(&gate, |c| {
                        displayed.push(c);
                        true
                    });
                },
            );
            worker.join().map_err(|_| IO)??;
            assert!(result.is_err());
            Ok(())
        })?;
        assert_eq!(displayed, [Command::Select {}]);
        Ok(())
    }

    #[test]
    fn expired_or_cancelled_review_cannot_start_a_transport_or_release_text() -> Result<()> {
        let (host, partner) = sample()?;
        let original = Switch::window(Duration::from_secs(10));
        let short = original.limited(Instant::now());
        assert!(short.same(&original) && short.check().is_err() && original.check().is_ok());
        assert_eq!(
            original
                .limited(Instant::now() + Duration::from_secs(20))
                .expires(),
            original.expires()
        );
        for (gate, cancel) in [(short, false), (original.clone(), true)] {
            if cancel {
                original.stop();
            }
            assert_eq!(original.check().is_err(), cancel);
            assert!(offer_steps(&host, &gate, |_| panic!("accept"), || panic!("release")).is_err());
            assert!(
                collect_steps(&partner, &gate, || panic!("connect"), |_| panic!("apply")).is_err()
            );
        }
        Ok(())
    }
}
