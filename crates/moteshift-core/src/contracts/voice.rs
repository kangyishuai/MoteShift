//! Separate sender and receiver cuts. An already delivered packet cannot be
//! recalled. The receiver cut is a known cancellation or its own lease expiry.
use super::*;
use crate::audio::{Frame, Mode, Receiver, Sender, Stream};

const A: Stream = Stream {
    epoch: 1,
    segment: 1,
};
const B: Stream = Stream {
    epoch: 1,
    segment: 2,
};
const NEW: Stream = Stream {
    epoch: 2,
    segment: 1,
};

fn frame(id: Stream, sequence: u8) -> Frame {
    Frame {
        stream: id,
        sequence: sequence.into(),
        pcm: [sequence as i16 + 1; 320],
    }
}
#[derive(Clone, Copy, Debug)]
enum Output {
    Open(Mode),
    Data(u8),
    Finish(Mode),
    Cancel,
    Upload,
    Detach,
    Final,
    Revoke,
    Authorize,
}
#[derive(Default, Clone, Hash, Eq, PartialEq)]
struct Record {
    opened: Option<Mode>,
    retired: bool,
    captured: u8,
    sent: u8,
    finished: bool,
    detached: bool,
}
impl Record {
    fn live(&self) -> bool {
        self.opened.is_some() && !self.retired
    }
    fn attached(&self) -> bool {
        self.live() && !self.detached
    }
    fn drained(&self) -> bool {
        self.live() && self.finished && self.sent == self.captured
    }
}
#[derive(Clone, Hash, Eq, PartialEq)]
struct Out {
    source: Sender,
    streams: [Stream; 2],
    traces: [Record; 2],
    revoked: bool,
    latest: Option<Stream>,
}

fn tx_invariant(s: &Out) -> Result<(), &'static str> {
    use crate::audio::State;
    let mut phase = State::Idle;
    for trace in &s.traces {
        require(
            trace.sent <= trace.captured,
            "uploaded a frame without a capture",
        )?;
        require(
            !s.revoked || !trace.live(),
            "in-flight take survived revocation",
        )?;
        if trace.attached() {
            require(phase == State::Idle, "overlapping captures")?;
            phase = if !trace.finished {
                State::Recording
            } else if trace.drained() {
                State::AwaitingFinal
            } else {
                State::Draining
            };
        }
    }
    require(
        s.source.state() == phase,
        "implementation phase differs from observed obligations",
    )
}
fn tx(s: &mut Out, (i, e): (usize, Output)) -> Checks {
    let id = s.streams[i];
    let busy = s.traces.iter().any(Record::attached);
    let t = &mut s.traces[i];
    let mut witness = 0;
    match e {
        Output::Open(mode) => {
            let fresh = !s.revoked && s.latest.is_none_or(|prev| prev < id);
            let expected = fresh && !busy;
            require(
                s.source.start(id, mode) == expected,
                "duplicate, cancelled or busy start",
            )?;
            if fresh {
                s.latest = Some(id);
            }
            if expected {
                require(!t.retired && t.opened.is_none(), "retired take reopened")?;
                t.opened = Some(mode);
            } else if fresh && busy {
                witness |= 64;
            }
        }
        Output::Data(n) => {
            let possible = t.attached() && !t.finished;
            let expected = possible && t.captured == n;
            require(
                s.source.capture(frame(id, n)) == expected,
                "capture crossed a gap, close or stale take",
            )?;
            if expected {
                t.captured += 1;
            } else if possible && n > t.captured {
                t.retired = true;
                witness |= 128;
            }
        }
        Output::Finish(mode) => {
            let expected = t.attached() && !t.finished && t.opened == Some(mode);
            require(
                s.source.finish(id, mode) == expected,
                "drain entered with wrong mode or take",
            )?;
            if expected {
                t.finished = true;
            }
            if mode == Mode::Hold && !t.live() {
                t.retired = true;
                s.latest = s.latest.max(Some(id));
                witness |= 256;
            }
        }
        Output::Upload => {
            let expected = t.attached() && t.sent < t.captured;
            let result = s.source.upload(id);
            require(
                result.is_some() == expected,
                "missing permitted frame or new upload after cancellation",
            )?;
            if let Some(block) = result {
                require(
                    block.stream == id
                        && block.sequence == u64::from(t.sent)
                        && block.pcm == [t.sent as i16 + 1; 320],
                    "wrong stream, sequence or sample data",
                )?;
                t.sent += 1;
                if t.finished {
                    witness |= 1;
                }
            } else if t.retired && t.sent < t.captured {
                witness |= 2;
            }
        }
        Output::Cancel => {
            require(
                s.source.cancel(id) == t.live(),
                "cancel reported a different active take",
            )?;
            t.retired = true;
            s.latest = s.latest.max(Some(id));
        }
        Output::Detach => {
            let expected = t.drained() && !t.detached && t.sent > 0;
            require(
                s.source.detach(id) == expected,
                "detached without complete drain",
            )?;
            if expected {
                t.detached = true;
                witness |= 4;
            }
        }
        Output::Final => {
            let expected = t.drained() && t.sent > 0;
            require(
                s.source.accept_final(id) == expected,
                "revived, missing or incomplete final",
            )?;
            if expected {
                witness |= 8;
            } else if t.retired && t.finished {
                witness |= 16;
            }
            if t.drained() {
                t.retired = true;
            }
        }
        Output::Revoke => {
            s.source.revoke();
            s.revoked = true;
            for record in &mut s.traces {
                if record.live() {
                    record.retired = true;
                }
            }
        }
        Output::Authorize => {
            let expected = s.revoked && s.latest.is_none_or(|v| v.epoch < 2);
            require(
                s.source.authorize(2) == expected,
                "stale grant reset or fresh grant denied",
            )?;
            if expected {
                s.revoked = false;
                s.latest = Some(Stream {
                    epoch: 2,
                    segment: 0,
                });
                witness |= 32;
            }
        }
    }
    Ok(witness)
}
#[test]
fn sender_cancellation() -> Result<(), String> {
    use Output::*;
    let mut events = vec![(0, Revoke), (0, Authorize)];
    for i in 0..2 {
        for action in [
            Open(Mode::Hold),
            Open(Mode::Toggle),
            Data(0),
            Data(1),
            Finish(Mode::Hold),
            Finish(Mode::Toggle),
            Upload,
            Cancel,
            Detach,
            Final,
        ] {
            events.push((i, action));
        }
    }
    for (name, second) in [("tx-same", B), ("tx-new", NEW)] {
        let start = Out {
            source: Sender::default(),
            streams: [A, second],
            traces: Default::default(),
            revoked: false,
            latest: None,
        };
        verified(
            name,
            explore(start, &events, tx_invariant, tx)?,
            events.len(),
            511,
        )?;
    }
    Ok(())
}

#[derive(Clone, Hash, Eq, PartialEq)]
struct In {
    sink: Receiver,
    now: u64,
    expires: Option<u64>,
    retired: bool,
    received: u8,
    delivered: u8,
    last_sequence: u64,
}
impl In {
    fn retire(&mut self) {
        self.expires = None;
        self.retired = true;
    }
}
#[derive(Clone, Copy, Debug)]
enum Input {
    Open,
    Data(u8),
    Read,
    Cancel,
    Advance,
    Heartbeat(u64),
    End(u64),
    Foreign,
}
fn rx_invariant(s: &In) -> Result<(), &'static str> {
    require(s.received >= s.delivered, "delivered twice")?;
    require(
        !s.retired || s.expires.is_none(),
        "retired lease became active",
    )?;
    require(
        s.expires.is_none_or(|t| t > s.now && t <= s.now + 300),
        "receiver lease exceeds its local limit",
    )
}
fn rx(s: &mut In, e: Input) -> Checks {
    let mut witness = 0;
    let live = s.expires.is_some() && !s.retired;
    match e {
        Input::Open => {
            let opened = s.sink.open(A, s.now, s.now + 1000);
            require(
                opened == (!live && !s.retired),
                "replayed start or missed initial permission",
            )?;
            if opened {
                s.expires = Some(s.now + 300);
            }
        }
        Input::Data(n) => {
            let accepted = s.sink.receive(frame(A, n), s.now);
            require(
                accepted == (live && n == s.received),
                "accepted a stale or out-of-order frame",
            )?;
            if accepted {
                s.received += 1;
            } else if live && n > s.received {
                s.retire();
            }
        }
        Input::Read => {
            let packet = s.sink.deliver(s.now);
            require(
                packet.is_some() == (live && s.received > s.delivered),
                "read after receiver cut or lost an authorized frame",
            )?;
            if let Some(packet) = packet {
                require(
                    packet.stream == A && packet.sequence == u64::from(s.delivered),
                    "mixed or repeated output",
                )?;
                s.delivered += 1;
                witness |= 1;
            } else if s.retired && s.received > s.delivered {
                witness |= 2;
            }
        }
        Input::Cancel => {
            s.sink.cancel(A);
            s.retire();
        }
        Input::Advance => {
            if let Some(time) = [1, 150, 299, 300, 301, 450, 599, 600, 900]
                .into_iter()
                .find(|t| *t > s.now)
            {
                s.now = time;
            }
            if s.expires.is_some_and(|t| s.now >= t) {
                s.retire();
                witness |= 4;
            }
            s.sink.tick(s.now);
        }
        Input::Heartbeat(seq) => {
            let expected = live && seq > s.last_sequence;
            require(
                s.sink.renew(A, seq, s.now, s.now + 1000) == expected,
                "renewed expired or replayed heartbeat",
            )?;
            if expected {
                s.last_sequence = seq;
                s.expires = Some(s.now + 300);
                witness |= 8;
            }
        }
        Input::End(n) => {
            let finished = s.sink.finish(A, n, s.now);
            require(
                finished
                    == (live && n != 0 && s.received == s.delivered && u64::from(s.received) == n),
                "wrong completion count",
            )?;
            if finished {
                s.retire();
                witness |= 16;
            }
        }
        Input::Foreign => {
            s.sink.cancel(NEW);
            require(
                !s.sink.receive(frame(NEW, 0), s.now),
                "foreign frame entered this lease",
            )?;
        }
    }
    Ok(witness)
}
#[test]
fn receiver_cut_is_local() -> Result<(), String> {
    use Input::*;
    let actions = [
        Open,
        Data(0),
        Data(1),
        Read,
        Cancel,
        Advance,
        Heartbeat(1),
        Heartbeat(2),
        End(1),
        End(2),
        Foreign,
    ];
    let start = In {
        sink: Receiver::new(1),
        now: 0,
        expires: None,
        retired: false,
        received: 0,
        delivered: 0,
        last_sequence: 0,
    };
    verified(
        "rx",
        explore(start, &actions, rx_invariant, rx)?,
        actions.len(),
        31,
    )
}
