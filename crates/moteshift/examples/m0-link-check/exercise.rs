//! One bounded transfer in each direction. No application store or playback.
use super::{
    Progress, Side,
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
    pub temporary: bool,
    pub progress: &'a Progress,
}

struct Ports {
    drafts: Listener,
    markers: SoundListener,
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
        let assigned = self.temporary && self.side == Side::Join;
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
                let received = self.receive(pair, ports)?;
                let returned = if self.temporary {
                    eprintln!("请核对 B 屏的两个临时端口，按文字、标记的顺序输入，中间一个空格。");
                    Some(ReturnPorts::read(&prompt(&self.gate)?)?)
                } else {
                    None
                };
                (self.send(pair, returned)?, received)
            }
            Side::Join => {
                let counts = self.send(pair, None)?;
                if let (Some(text), Some(audio)) = (draft_port, marker_port) {
                    eprintln!("请在 A 屏输入本次临时端口（文字 标记）");
                    eprintln!("{} {}", text.number(), audio.number());
                }
                (counts, self.receive(pair, ports)?)
            }
        };
        self.gate.check()?;
        Ok(totals)
    }

    fn send(&self, pair: &Pair, returned: Option<ReturnPorts>) -> Result<Sent> {
        self.gate.check()?;
        if (self.side == Side::Host && self.temporary) != returned.is_some() {
            return Err(BAD);
        }
        let channel = if let Some(ports) = returned {
            Channel::temporary_drafts(pair.clone(), self.local, self.remote, ports.draft)?
        } else {
            Channel::new(pair.clone(), self.local, self.remote)?.only_drafts()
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
        self.progress.advance();
        let mut source = Markers::new(self.side as u8);
        let start = Instant::now();
        let delivered = if let Some(ports) = returned {
            sound::send_temporary(
                self.local,
                self.remote,
                ports.marker,
                pair,
                &self.gate,
                &mut source,
            )?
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

    fn receive(&self, pair: &Pair, ports: Ports) -> Result<Received> {
        let mut inbox = Receiver::new(TEXT_ONLY)?;
        let mut drafts = 0;
        let from = self.side.other();
        for (expected, status) in [
            (Command::Select {}, Receipt::Ready),
            (from.draft(), Receipt::Stored),
        ] {
            let incoming = self.next(&ports.drafts)?;
            let mut accepted = 0;
            let actual = link::receive(incoming, pair, &self.gate, &mut inbox, |request| {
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
            })?;
            if actual != status || accepted != 1 {
                return Err(BAD);
            }
            self.progress.advance();
        }
        drop(ports.drafts);
        let mut sink = Markers::new(from as u8);
        if ports.markers.receive(pair, &mut sink)? != BLOCKS || !sink.sealed() {
            return Err(BAD);
        }
        self.progress.advance();
        let (verified, _, tails, drains) = sink.observed();
        if drafts != 1 {
            return Err(BAD);
        }
        Ok(Received {
            drafts,
            verified,
            tails,
            drains,
        })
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
