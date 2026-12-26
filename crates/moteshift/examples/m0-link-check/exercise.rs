//! One bounded transfer in each direction. No application store or playback.
use super::{
    Progress, ReturnPath, Side,
    markers::{BLOCKS, Markers},
    prompt,
};
use moteshift::{
    link::{
        self, Channel, Command, Grants, Listener, Pair, Receipt, Receiver, Switch, TemporaryPort,
        sound::{self, SoundListener},
    },
    storage::Result,
};
use moteshift_core::draft::outbox::{Outbox, Outcome};
use std::{
    net::Ipv4Addr,
    time::{Duration, Instant},
};

const BAD: &str = "本轮内容、次数或回执不一致";
const TEXT_ONLY: Grants = Grants {
    text: true,
    pages: false,
};
#[derive(Clone, Copy)]
struct ReturnPorts {
    draft: TemporaryPort,
    marker: TemporaryPort,
}
impl ReturnPorts {
    fn read(line: &str) -> Result<Self> {
        let (draft, marker) = line.split_once(' ').ok_or(BAD)?;
        let draft = TemporaryPort::read(draft)?;
        let marker = TemporaryPort::read(marker)?;
        if draft == marker {
            return Err(BAD);
        }
        Ok(Self { draft, marker })
    }
}

pub(super) struct Trial<'a> {
    pub local: Ipv4Addr,
    pub remote: Ipv4Addr,
    pub side: Side,
    pub gate: Switch,
    pub path: ReturnPath,
    pub progress: &'a Progress,
}

struct Ports {
    drafts: Listener,
    markers: SoundListener,
}

struct Offered {
    drafts: Listener,
    markers: sound::Offer,
}
enum Outgoing {
    Fixed,
    Temporary(ReturnPorts),
    Requested(Box<Offered>),
}

pub(super) struct Received {
    pub drafts: u8,
    pub verified: u32,
    pub tails: u8,
    pub drains: u8,
}
pub(super) struct Sent {
    pub confirmed: u8,
    pub duplicate_refused: u8,
    pub sent: u32,
    pub acknowledged: usize,
    pub text_ms: u128,
    pub audio_ms: u128,
    pub ack95_ms: u64,
    pub ack_max_ms: u64,
}

impl Trial<'_> {
    pub fn next(&self, listener: &Listener) -> Result<link::Inbound> {
        loop {
            self.gate.check()?;
            if let Some(incoming) = listener.poll_from(&self.gate, self.remote)? {
                return Ok(incoming);
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    pub fn both(&self, pair: &Pair) -> Result<(Sent, Received)> {
        if !self.path.opens_receiver(self.side) {
            let counts = self.send(pair, Outgoing::Fixed)?;
            let (receipt, left) = self.receive(pair, None)?;
            if left.is_some() {
                return Err(BAD);
            }
            self.gate.check()?;
            return Ok((counts, receipt));
        }
        let assigned = self.path == ReturnPath::Temporary && self.side == Side::Join;
        let (drafts, draft_port) = if assigned {
            let (s, p) = Listener::temporary_drafts(self.local, self.remote, &self.gate)?;
            (s, Some(p))
        } else {
            (Listener::secured(self.local, &self.gate)?, None)
        };
        self.progress.advance();
        let (markers, marker_port) = if assigned {
            let (s, p) = SoundListener::temporary(self.local, self.remote, &self.gate)?;
            (s, Some(p))
        } else {
            (
                SoundListener::bind(self.local, self.remote, &self.gate)?,
                None,
            )
        };
        self.progress.advance();
        let ports = Ports { drafts, markers };
        let totals = match self.side {
            Side::Host => {
                eprintln!("已就绪，请在另一台电脑确认。");
                let (received, offer) = self.receive(pair, Some(ports))?;
                let returned = match self.path {
                    ReturnPath::Temporary => {
                        eprintln!(
                            "请核对 B 屏的两个临时端口，按文字、标记的顺序输入，中间一个空格。"
                        );
                        Outgoing::Temporary(ReturnPorts::read(&prompt(&self.gate)?)?)
                    }
                    ReturnPath::Client => Outgoing::Requested(offer.ok_or(BAD)?),
                    ReturnPath::Fixed => Outgoing::Fixed,
                };
                (self.send(pair, returned)?, received)
            }
            Side::Join => {
                let counts = self.send(pair, Outgoing::Fixed)?;
                if let (Some(text), Some(audio)) = (draft_port, marker_port) {
                    eprintln!("请在 A 屏输入本次临时端口（文字 标记）");
                    eprintln!("{} {}", text.number(), audio.number());
                }
                (counts, self.receive(pair, Some(ports))?.0)
            }
        };
        self.gate.check()?;
        Ok(totals)
    }

    fn send(&self, pair: &Pair, outgoing: Outgoing) -> Result<Sent> {
        self.gate.check()?;
        let (channel, temporary, offered) = match (self.side, self.path, outgoing) {
            (Side::Host, ReturnPath::Temporary, Outgoing::Temporary(ports)) => (
                Channel::temporary_drafts(pair.clone(), self.local, self.remote, ports.draft)?,
                Some(ports.marker),
                None,
            ),
            (Side::Host, ReturnPath::Client, Outgoing::Requested(ports)) => (
                link::pickup::offer_drafts(
                    ports.drafts,
                    pair.clone(),
                    self.local,
                    self.remote,
                    &self.gate,
                )?,
                None,
                Some(ports.markers),
            ),
            (Side::Join, _, Outgoing::Fixed) | (Side::Host, ReturnPath::Fixed, Outgoing::Fixed) => {
                (
                    Channel::new(pair.clone(), self.local, self.remote)?.only_drafts(),
                    None,
                    None,
                )
            }
            _ => return Err(BAD),
        };
        let choice = channel
            .prepare(&self.gate, None, Command::Select {})?
            .send()?;
        if choice.receipt != Receipt::Ready || choice.selected.grants() != TEXT_ONLY {
            return Err(BAD);
        }
        self.progress.advance();
        let mut outbox = Outbox::default();
        let turn = outbox.preview().ok_or(BAD)?;
        let start = Instant::now();
        if !outbox.submit(turn, false) {
            return Err(BAD);
        }
        let receipt = channel
            .prepare(&self.gate, Some(&choice.selected), self.side.draft())?
            .send();
        let text_ms = start.elapsed().as_millis();
        let confirmed = matches!(receipt, Ok(ack) if ack.receipt==Receipt::Stored);
        if !confirmed {
            outbox.stop();
            return Err("未确认收件，已停止且不会重发");
        }
        if !outbox.settle(turn, Outcome::Stored) {
            return Err(BAD);
        }
        let duplicate_refused = !outbox.submit(turn, true);
        if !duplicate_refused {
            return Err(BAD);
        }
        drop(channel);
        self.progress.advance();
        let mut source = Markers::new(self.side as u8);
        let start = Instant::now();
        let delivered = if let Some(offer) = offered {
            offer.send(&mut source)?
        } else if let Some(port) = temporary {
            sound::send_temporary(self.local, self.remote, port, pair, &self.gate, &mut source)?
        } else {
            sound::send(self.local, self.remote, pair, &self.gate, &mut source)?
        };
        if delivered != BLOCKS {
            return Err(BAD);
        }
        let audio_ms = start.elapsed().as_millis();
        let (ack95_ms, ack_max_ms) = source.summary()?;
        self.progress.advance();
        let (sent, acknowledged, _, _) = source.observed();
        Ok(Sent {
            confirmed: u8::from(confirmed),
            duplicate_refused: u8::from(duplicate_refused),
            sent,
            acknowledged,
            text_ms,
            audio_ms,
            ack95_ms,
            ack_max_ms,
        })
    }

    fn receive(
        &self,
        pair: &Pair,
        ports: Option<Ports>,
    ) -> Result<(Received, Option<Box<Offered>>)> {
        if self.path.opens_receiver(self.side) != ports.is_some() {
            return Err(BAD);
        }
        let mut inbox = Receiver::new(TEXT_ONLY)?;
        let mut drafts = 0;
        let from = self.side.other();
        for (expected, status) in [
            (Command::Select {}, Receipt::Ready),
            (from.draft(), Receipt::Stored),
        ] {
            let mut accepted = 0;
            let check = |request: link::Incoming| {
                request.apply(&self.gate, |action| {
                    if action != expected {
                        return false;
                    }
                    accepted += 1;
                    if matches!(action, Command::Draft { .. }) {
                        drafts += 1;
                    }
                    true
                });
            };
            let actual = if let Some(ports) = ports.as_ref() {
                link::receive(
                    self.next(&ports.drafts)?,
                    pair,
                    &self.gate,
                    &mut inbox,
                    check,
                )?
            } else {
                link::pickup::request_draft(
                    self.local,
                    self.remote,
                    pair,
                    &self.gate,
                    &mut inbox,
                    check,
                )?
            };
            if actual != status || accepted != 1 {
                return Err(BAD);
            }
            self.progress.advance();
        }
        let mut sink = Markers::new(from as u8);
        let (n, offer) = match ports {
            Some(ports) if self.path == ReturnPath::Client => {
                let (n, markers) = ports.markers.exchange(pair, &mut sink)?;
                (
                    n,
                    Some(Box::new(Offered {
                        drafts: ports.drafts,
                        markers,
                    })),
                )
            }
            Some(ports) => {
                drop(ports.drafts);
                (ports.markers.receive(pair, &mut sink)?, None)
            }
            None => (
                sound::request(self.local, self.remote, pair, &self.gate, &mut sink)?,
                None,
            ),
        };
        if n != BLOCKS || !sink.sealed() {
            return Err(BAD);
        }
        self.progress.advance();
        let (verified, _, tails, drains) = sink.observed();
        if drafts != 1 {
            return Err(BAD);
        }
        Ok((
            Received {
                drafts,
                verified,
                tails,
                drains,
            },
            offer,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_return_route_needs_two_distinct_presented_ports() -> Result<()> {
        for bad in [
            "49152",
            "49152 49152",
            "49152 48634",
            "65536 49152",
            "49152  49153",
            "49152 49153 49154",
        ] {
            assert!(ReturnPorts::read(bad).is_err());
        }
        let ports = ReturnPorts::read("49152 65535")?;
        assert_eq!(ports.draft.number(), 49152);
        assert_eq!(ports.marker.number(), 65535);
        Ok(())
    }
}
