//! One local loopback listener. The requester dials every TCP connection.
use super::*;
use crate::link::{
    Direction, Grants,
    tests::{sample, sockets},
};
use moteshift_core::draft::outbox::{Outbox, Outcome};

#[test]
fn the_requester_receives_once_even_when_it_cannot_return_the_receipt() -> Result<()> {
    for lose in [false, true] {
        let (host, join) = sample()?;
        let serve_gate = Switch::window(Duration::from_secs(7));
        let receive_gate = Switch::window(Duration::from_secs(7));
        let sender = Sender::new()?.only_drafts();
        let mut inbox = Receiver::new(Grants {
            text: true,
            pages: false,
        })?;
        let mut stored = Vec::new();
        let mut round = |order: Order, drop_after: bool| -> Result<Acknowledgement> {
            let (requester, provider) = sockets()?;
            std::thread::scope(|threads| {
                let serving = threads.spawn(|| serve(provider, &host, &sender, order));
                let got = request(requester, &join, &receive_gate, &mut inbox, |message| {
                    assert!(message.apply(&receive_gate, |action| {
                        match action {
                            Command::Select {} => true,
                            Command::Draft { text } => {
                                stored.push(text);
                                true
                            }
                            _ => false,
                        }
                    }));
                    if drop_after {
                        receive_gate.stop();
                    }
                });
                let result = serving.join().map_err(|_| IO)?;
                if drop_after {
                    assert_eq!(got, Err(OFF));
                    assert!(matches!(result, Err(UNKNOWN)));
                } else {
                    assert_eq!(got?, result.as_ref().map_err(|_| INVALID)?.receipt);
                }
                result
            })
        };
        let selection = round(sender.plan(&serve_gate, None, Command::Select {})?, false)?.selected;
        assert!(
            sender
                .plan(
                    &serve_gate,
                    Some(&selection),
                    Command::Page {
                        direction: Direction::Next
                    }
                )
                .is_err()
        );
        let mut book = Outbox::default();
        let turn = book.preview().ok_or(INVALID)?;
        assert!(book.submit(turn, false));
        let send = sender.plan(
            &serve_gate,
            Some(&selection),
            Command::Draft {
                text: "fixture".into(),
            },
        )?;
        let actual = match round(send, lose) {
            Ok(ack) if ack.receipt == Receipt::Stored => Outcome::Stored,
            Err(UNKNOWN) => Outcome::Unknown,
            _ => return Err(INVALID),
        };
        assert_eq!(
            actual,
            if lose {
                Outcome::Unknown
            } else {
                Outcome::Stored
            }
        );
        assert!(book.settle(turn, actual));
        assert!(!book.submit(turn, false) && !book.submit(turn, true));
        assert_eq!(stored, ["fixture"]);
    }
    Ok(())
}

#[test]
fn receiver_must_offer_only_text_and_the_right_service() -> Result<()> {
    let (host, join) = sample()?;
    let gate = Switch::window(Duration::from_secs(5));
    let mut expanded = Receiver::new(Grants {
        text: true,
        pages: true,
    })?;
    let (requester, _other) = sockets()?;
    assert_eq!(
        request(requester, &join, &gate, &mut expanded, |_| panic!(
            "no delivery"
        )),
        Err(INVALID)
    );
    let sender = Sender::new()?.only_drafts();
    assert!(!sender.accepts_pickup(&expanded.hello()?));
    for wrong in [ALPN, AUDIO] {
        let (a, b) = sockets()?;
        std::thread::scope(|scope| -> Result<()> {
            let server = scope.spawn(|| server(b, &host, &gate, DRAFT, gate.expires()));
            assert!(client(a, &join, &gate, wrong).is_err());
            assert!(server.join().map_err(|_| IO)?.is_err());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn cancelled_pickup_does_not_wait_or_release_a_command() -> Result<()> {
    let (host, join) = sample()?;
    let gate = Switch::window(Duration::from_secs(4));
    let sender = Sender::new()?.only_drafts();
    let order = sender.plan(&gate, None, Command::Select {})?;
    let (requester, provider) = sockets()?;
    let mut receiver = Receiver::new(Grants {
        text: true,
        pages: false,
    })?;
    gate.stop();
    assert!(matches!(serve(provider, &host, &sender, order), Err(OFF)));
    assert_eq!(
        request(requester, &join, &gate, &mut receiver, |_| panic!(
            "revoked"
        )),
        Err(OFF)
    );
    Ok(())
}
