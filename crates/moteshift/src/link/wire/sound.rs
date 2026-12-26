//! One short one-way voice grant, separate socket and ALPN. Up to four in-flight
//! packets, each acknowledged in order. A failed delivery is never retried or redirected.
use super::*;
use crate::storage::local_ref;
use std::sync::Arc;

const PROTOCOL: &[u8] = b"moteshift-voice/1";
pub(super) const PORT: u16 = 48634;
const MAX: u32 = 65000 / 15;
const IDLE: u8 = 1;
const AUDIO: u8 = 2;
const TAIL: u8 = 3;
const END: u8 = 4;
const START: u8 = 5;

/// Fixed 15 ms blocks only. No full recordings, filenames or application commands.
pub enum Piece {
    /// Keep the waiting connection alive while the physical button is up.
    Idle,
    /// Exactly 240 little-endian mono PCM16 samples.
    Audio(Box<[u8; 480]>),
    /// Input has ended. No more payloads while native cleanup runs.
    Tail,
    /// Confirm the final source count after exactly one Tail. Never infer
    /// device cleanup from a socket close or a missing tail marker.
    End,
}

/// A source is polled only after successful mutual TLS and an explicit ready
/// response. It may block briefly while waiting for the next 15 ms packet.
pub trait Source {
    /// Signal that it is now permissible to prepare local capture.
    fn ready(&mut self) -> Result<()>;
    /// One input block, idle pulse or end. Recheck cancellation on every poll.
    fn next(&mut self, n: u32) -> Result<Piece>;
    /// Number of frames individually confirmed by the receiving application.
    fn acknowledged(&mut self, _count: u32) -> Result<()> {
        Ok(())
    }
}

/// No data enters an application endpoint until the listener and the
/// device have both been authorized for this exact session.
pub trait Sink {
    /// Recheck that the selected virtual output is still available.
    fn ready(&mut self) -> Result<()>;
    /// Process one ordered packet, never replay missing data.
    fn block(&mut self, n: u32, bytes: [u8; 480]) -> Result<()>;
    /// Bound device cleanup time independently of the audio deadline.
    fn tail(&mut self, count: u32) -> Result<()>;
    /// Acknowledge only after the last device playback deadline.
    fn drain(&mut self, count: u32) -> Result<()>;
}

/// One inbound voice connection. An ordinary text grant cannot construct
/// this listener or reuse the socket for application operations.
pub struct SoundListener {
    listener: TcpListener,
    peer: Ipv4Addr,
    gate: Switch,
}
impl SoundListener {
    /// Open only after the receiving user authorizes the selected local interface.
    pub fn bind(local: Ipv4Addr, peer: Ipv4Addr, gate: &Switch) -> Result<Self> {
        Self::open(local, peer, gate, PORT)
    }
    /// Explicit alternative for a receiving grant on a busy network. The
    /// operating system assigns one port. No fallback or automatic retry.
    pub fn temporary(
        local: Ipv4Addr,
        peer: Ipv4Addr,
        gate: &Switch,
    ) -> Result<(Self, TemporaryPort)> {
        let ready = Self::open(local, peer, gate, 0)?;
        let port = TemporaryPort::bound(&ready.listener)?;
        Ok((ready, port))
    }
    fn open(local: Ipv4Addr, peer: Ipv4Addr, gate: &Switch, port: u16) -> Result<Self> {
        gate.check()?;
        super::super::validate_route(local, peer)?;
        Ok(Self {
            listener: open_listener(local, port, gate)?,
            peer,
            gate: gate.clone(),
        })
    }
    /// Consume the listening capability. Never rearm after disconnect.
    pub fn receive(self, pair: &Pair, sink: &mut impl Sink) -> Result<u32> {
        let stream = self.accept()?;
        drop(self.listener);
        receive_socket(stream, pair, &self.gate, sink)
    }

    /// For an explicitly authorized two-direction trial, keep the same
    /// fixed listener for exactly one subsequent peer-initiated pickup.
    /// A failed first stream does not grant a second one.
    pub fn exchange(self, pair: &Pair, sink: &mut impl Sink) -> Result<(u32, Offer)> {
        if self.listener.local_addr().map_err(|_| IO)?.port() != PORT {
            return Err(INVALID);
        }
        let count = receive_socket(self.accept()?, pair, &self.gate, sink)?;
        self.gate.check()?;
        Ok((
            count,
            Offer {
                listener: self,
                pair: pair.clone(),
            },
        ))
    }
    fn accept(&self) -> Result<TcpStream> {
        let until = (Instant::now() + Duration::from_secs(45)).min(self.gate.expires());
        loop {
            self.gate.check()?;
            if Instant::now() >= until {
                return Err(IO);
            }
            match self.listener.accept() {
                Ok((socket, SocketAddr::V4(ip))) if *ip.ip() == self.peer => {
                    socket.set_nonblocking(false).map_err(|_| IO)?;
                    self.gate.check()?;
                    return Ok(socket);
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                _ => return Err(IO),
            }
            std::thread::sleep(Duration::from_millis(30));
        }
    }
}

/// A single approved stream offered only to a specific requesting receiver.
pub struct Offer {
    listener: SoundListener,
    pair: Pair,
}
impl Offer {
    /// Reserve a one-shot fixed listener without capturing anything.
    pub fn bind(local: Ipv4Addr, peer: Ipv4Addr, pair: &Pair, gate: &Switch) -> Result<Self> {
        Ok(Self {
            listener: SoundListener::bind(local, peer, gate)?,
            pair: pair.clone(),
        })
    }
    /// Consume the grant. Only a verified request can advance the source.
    pub fn send(self, source: &mut impl Source) -> Result<u32> {
        let stream = self.listener.accept()?;
        drop(self.listener.listener);
        offer_socket(stream, &self.pair, &self.listener.gate, source)
    }
}

fn offer_socket(
    stream: TcpStream,
    pair: &Pair,
    gate: &Switch,
    source: &mut impl Source,
) -> Result<u32> {
    let wire = pickup::server(stream, pair, gate, pickup::AUDIO, gate.expires())?;
    send_frames(wire, gate, source)
}

/// Initiate a connection to receive one approved stream. Never bind a
/// listener, reuse a draft session, or repeat a request on failure.
pub fn request(
    local: Ipv4Addr,
    peer: Ipv4Addr,
    pair: &Pair,
    gate: &Switch,
    sink: &mut impl Sink,
) -> Result<u32> {
    request_socket(connect(local, peer, PORT, gate)?, pair, gate, sink)
}
fn request_socket(
    stream: TcpStream,
    pair: &Pair,
    gate: &Switch,
    sink: &mut impl Sink,
) -> Result<u32> {
    let mut wire = pickup::client(stream, pair, gate, pickup::AUDIO)?;
    let count = receive_frames(&mut wire, gate, sink)?;
    wire.conn.send_close_notify();
    let _ = wire.flush();
    Ok(count)
}

/// Connect to an explicit private address using the expected paired identity.
pub fn send(
    local: Ipv4Addr,
    peer: Ipv4Addr,
    pair: &Pair,
    gate: &Switch,
    source: &mut impl Source,
) -> Result<u32> {
    send_socket(connect(local, peer, PORT, gate)?, pair, gate, source)
}

/// Send only on the port explicitly read from this grant's recipient.
/// Uses the same source approval, pairing and audio acknowledgement rules.
pub fn send_temporary(
    local: Ipv4Addr,
    peer: Ipv4Addr,
    port: TemporaryPort,
    pair: &Pair,
    gate: &Switch,
    source: &mut impl Source,
) -> Result<u32> {
    send_socket(
        connect(local, peer, port.number(), gate)?,
        pair,
        gate,
        source,
    )
}

fn verify(state: &rustls::CommonState, pair: &Pair) -> Result<()> {
    if state.is_handshaking()
        || state.alpn_protocol() != Some(PROTOCOL)
        || state.peer_certificates() != Some(std::slice::from_ref(&pair.pinned))
    {
        return Err(INVALID);
    }
    Ok(())
}

fn tag(kind: u8, epoch: u64, n: u32) -> [u8; 14] {
    let mut data = [0; 14];
    data[0] = 1;
    data[1] = kind;
    data[2..10].copy_from_slice(&epoch.to_be_bytes());
    data[10..].copy_from_slice(&n.to_be_bytes());
    data
}
fn packet(s: &mut impl Read) -> Result<[u8; 14]> {
    let mut data = [0u8; 14];
    s.read_exact(&mut data).map_err(|_| IO)?;
    Ok(data)
}
fn write(s: &mut impl Write, data: &[u8]) -> Result<()> {
    s.write_all(data).and_then(|_| s.flush()).map_err(|_| IO)
}

// Both ends use the same order. Idle pulses never close or reopen a source.
fn next_closing(kind: u8, count: u32, closing: bool) -> Result<bool> {
    if count > MAX || (closing && count == 0) {
        return Err(INVALID);
    }
    match kind {
        IDLE => Ok(closing),
        AUDIO if !closing && count < MAX => Ok(false),
        TAIL if !closing && count > 0 => Ok(true),
        END if closing => Ok(true),
        _ => Err(INVALID),
    }
}

fn send_socket(
    socket: TcpStream,
    pair: &Pair,
    gate: &Switch,
    source: &mut impl Source,
) -> Result<u32> {
    gate.check()?;
    socket.set_nodelay(true).map_err(|_| IO)?;
    let mut pipe = Pipe::new(socket, gate, 6);
    let mut config = (*pair.client).clone();
    config.alpn_protocols = vec![PROTOCOL.to_vec()];
    let mut client = ClientConnection::new(
        Arc::new(config),
        ServerName::try_from(NAME).map_err(|_| INVALID)?,
    )
    .map_err(|_| INVALID)?;
    client.complete_io(&mut pipe).map_err(|_| INVALID)?;
    verify(&client, pair)?;
    send_frames(StreamOwned::new(client, pipe), gate, source)
}

fn send_frames<C>(
    mut wire: StreamOwned<C, Pipe>,
    gate: &Switch,
    source: &mut impl Source,
) -> Result<u32>
where
    StreamOwned<C, Pipe>: Read + Write,
{
    let greeting = packet(&mut wire)?;
    let epoch = u64::from_be_bytes(greeting[2..10].try_into().map_err(|_| INVALID)?);
    if epoch == 0 || greeting != tag(START, epoch, 0) {
        return Err(INVALID);
    }
    gate.check()?;
    source.ready()?;
    let mut pending = std::collections::VecDeque::with_capacity(4);
    let mut count = 0;
    let mut closing = false;
    loop {
        gate.check()?;
        let part = source.next(count)?;
        let kind = match &part {
            Piece::Idle => IDLE,
            Piece::Audio(_) => AUDIO,
            Piece::Tail => TAIL,
            Piece::End => END,
        };
        closing = next_closing(kind, count, closing)?;
        gate.check()?;
        wire.sock.deadline =
            Instant::now() + Duration::from_millis(if kind == END { 1200 } else { 300 });
        let stamp = tag(kind, epoch, count);
        if let Piece::Audio(mut bytes) = part {
            let mut block = [0u8; 494];
            block[..14].copy_from_slice(&stamp);
            block[14..].copy_from_slice(bytes.as_slice());
            bytes.fill(0);
            write(&mut wire, &block)?;
            block.fill(0);
        } else {
            write(&mut wire, &stamp)?;
        }
        pending.push_back((stamp, wire.sock.deadline));
        if kind == AUDIO {
            count += 1;
            if pending.len() < 4 {
                continue;
            }
        }
        while let Some((expected, until)) = pending.pop_front() {
            wire.sock.deadline = until;
            let receipt = packet(&mut wire).map_err(|_| UNKNOWN)?;
            if gate.check().is_err() || Instant::now() >= until || receipt != expected {
                return Err(UNKNOWN);
            }
            if expected[1] == AUDIO {
                let n = u32::from_be_bytes(expected[10..14].try_into().map_err(|_| INVALID)?);
                source.acknowledged(n + 1)?;
            }
        }
        if kind == END {
            return Ok(count);
        }
    }
}

fn receive_socket(
    socket: TcpStream,
    pair: &Pair,
    gate: &Switch,
    sink: &mut impl Sink,
) -> Result<u32> {
    gate.check()?;
    socket.set_nodelay(true).map_err(|_| IO)?;
    let mut pipe = Pipe::new(socket, gate, 6);
    let mut config = (*pair.server).clone();
    config.alpn_protocols = vec![PROTOCOL.to_vec()];
    let mut server = ServerConnection::new(Arc::new(config)).map_err(|_| INVALID)?;
    server.complete_io(&mut pipe).map_err(|_| INVALID)?;
    verify(&server, pair)?;
    let mut wire = StreamOwned::new(server, pipe);
    let count = receive_frames(&mut wire, gate, sink)?;
    wire.conn.send_close_notify();
    let _ = wire.flush();
    Ok(count)
}

fn receive_frames<C>(
    wire: &mut StreamOwned<C, Pipe>,
    gate: &Switch,
    sink: &mut impl Sink,
) -> Result<u32>
where
    StreamOwned<C, Pipe>: Read + Write,
{
    let epoch = local_ref()?;
    gate.check()?;
    sink.ready()?;
    write(wire, &tag(START, epoch, 0))?;
    let mut count = 0;
    let mut closing = false;
    let mut fresh = Instant::now() + Duration::from_secs(105);
    loop {
        gate.check()?;
        wire.sock.deadline = fresh.min(Instant::now() + Duration::from_millis(300));
        let received = packet(wire)?;
        let kind = received[1];
        if received != tag(kind, epoch, count) || Instant::now() >= wire.sock.deadline {
            return Err(INVALID);
        }
        closing = next_closing(kind, count, closing)?;
        match kind {
            IDLE => {}
            AUDIO => {
                let mut samples = [0; 480];
                wire.read_exact(&mut samples).map_err(|_| IO)?;
                gate.check()?;
                if Instant::now() >= wire.sock.deadline {
                    return Err(IO);
                }
                sink.block(count, samples)?;
                samples.fill(0);
                count += 1;
                fresh = Instant::now() + Duration::from_millis(300);
            }
            TAIL => {
                gate.check()?;
                sink.tail(count)?;
                fresh = Instant::now() + Duration::from_millis(16500);
            }
            END => {
                gate.check()?;
                sink.drain(count)?;
                wire.sock.deadline = Instant::now() + Duration::from_millis(600);
            }
            _ => return Err(INVALID),
        }
        gate.check()?;
        write(wire, &received)?;
        if kind == END {
            return Ok(count);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::link::Identity;
    use std::collections::VecDeque;
    struct Synthetic {
        frames: VecDeque<Piece>,
        ready: bool,
        acknowledged: u32,
        peak: u32,
        simulation_ms: u64,
        worst: u64,
    }
    impl Source for Synthetic {
        fn ready(&mut self) -> Result<()> {
            self.ready = true;
            Ok(())
        }
        fn next(&mut self, n: u32) -> Result<Piece> {
            let piece = self.frames.pop_front().ok_or(INVALID)?;
            if matches!(&piece, Piece::Audio(_)) {
                let produced = 15 * u64::from(n);
                self.worst = self.worst.max(self.simulation_ms.saturating_sub(produced));
                self.simulation_ms = self.simulation_ms.max(produced);
                self.peak = self.peak.max(n + 1 - self.acknowledged);
            }
            Ok(piece)
        }
        fn acknowledged(&mut self, count: u32) -> Result<()> {
            if count != self.acknowledged + 1 {
                return Err(INVALID);
            }
            // The first receipt in a window costs one simulated 20ms RTT.
            // The other receipts were already travelling concurrently.
            if self.acknowledged.is_multiple_of(4) {
                self.simulation_ms += 20;
            }
            self.acknowledged = count;
            Ok(())
        }
    }
    #[derive(Default)]
    struct Virtual {
        values: Vec<u8>,
        payloads: Vec<[u8; 480]>,
        tails: Vec<u32>,
        ended: bool,
        lag: Duration,
        gate: Option<Switch>,
    }
    impl Sink for Virtual {
        fn ready(&mut self) -> Result<()> {
            Ok(())
        }
        fn block(&mut self, n: u32, mut packet: [u8; 480]) -> Result<()> {
            if self.values.len() != n as usize || !self.tails.is_empty() || self.ended {
                return Err(INVALID);
            }
            self.payloads.push(packet);
            self.values.push(packet[0]);
            packet.fill(0);
            if let Some(signal) = &self.gate {
                signal.stop();
            }
            Ok(())
        }
        fn tail(&mut self, n: u32) -> Result<()> {
            if self.values.len() != n as usize {
                return Err(INVALID);
            }
            self.tails.push(n);
            Ok(())
        }
        fn drain(&mut self, n: u32) -> Result<()> {
            if n as usize != self.values.len() {
                return Err(INVALID);
            }
            std::thread::sleep(self.lag);
            self.ended = true;
            Ok(())
        }
    }
    fn play(source: &mut Synthetic, sink: &mut Virtual, wrong: bool) -> Result<bool> {
        exercise(source, sink, wrong, false)
    }
    fn exercise(
        source: &mut Synthetic,
        sink: &mut Virtual,
        wrong: bool,
        requested: bool,
    ) -> Result<bool> {
        let a = Identity::create("same")?;
        let b = Identity::create("same")?;
        let c = Identity::create("same")?;
        let other = if wrong { c.public() } else { b.public() };
        let client = a.trust(other.clone(), &other.fingerprint()?)?;
        let server = b.trust(a.public(), &a.public().fingerprint()?)?;
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| IO)?;
        let sending = TcpStream::connect(listener.local_addr().map_err(|_| IO)?).map_err(|_| IO)?;
        let receiving = listener.accept().map_err(|_| IO)?.0;
        let tx = Switch::window(Duration::from_secs(5));
        let rx = sink
            .gate
            .clone()
            .unwrap_or_else(|| Switch::window(Duration::from_secs(5)));
        std::thread::scope(|threads| {
            let (sender, recipient, outgoing, incoming) = if requested {
                (receiving, sending, server, client)
            } else {
                (sending, receiving, client, server)
            };
            let remote = threads.spawn(move || {
                if requested {
                    request_socket(recipient, &incoming, &rx, sink)
                } else {
                    receive_socket(recipient, &incoming, &rx, sink)
                }
            });
            let sent = if requested {
                offer_socket(sender, &outgoing, &tx, source)
            } else {
                send_socket(sender, &outgoing, &tx, source)
            };
            let received = remote.join().map_err(|_| IO)?;
            Ok(sent.is_ok() && received == sent)
        })
    }
    fn clip(parts: Vec<Piece>) -> Synthetic {
        Synthetic {
            frames: parts.into(),
            ready: false,
            acknowledged: 0,
            peak: 0,
            worst: 0,
            simulation_ms: 0,
        }
    }
    fn block(value: u8) -> Piece {
        Piece::Audio(Box::new([value; 480]))
    }

    #[test]
    fn initiating_the_connection_can_receive_the_complete_stream_and_revoke_it() -> Result<()> {
        for situation in ["normal", "wrong", "stop", "missing"] {
            let mut frames = Vec::new();
            let mut expected = Vec::new();
            for i in 0..67 {
                let block = std::array::from_fn(|k| ((i * 31 + k * 13) % 256) as u8);
                expected.push(block);
                frames.push(Piece::Audio(Box::new(block)));
            }
            if situation != "missing" {
                frames.push(Piece::Tail);
            }
            frames.push(Piece::End);
            let mut tx = clip(frames);
            let mut rx = Virtual::default();
            if situation == "stop" {
                rx.gate = Some(Switch::window(Duration::from_secs(5)));
            }
            let ok = exercise(&mut tx, &mut rx, situation == "wrong", true)?;
            assert_eq!(ok, situation == "normal");
            assert_eq!(rx.ended, ok);
            match situation {
                "normal" => {
                    assert_eq!(rx.payloads, expected);
                    assert_eq!(tx.acknowledged, 67);
                    assert_eq!(rx.tails, [67]);
                    assert_eq!(tx.peak, 4);
                }
                "wrong" => assert!(!tx.ready && rx.payloads.is_empty()),
                "stop" => assert_eq!(rx.payloads, &expected[..1]),
                _ => assert!(rx.tails.is_empty()),
            }
        }
        Ok(())
    }

    #[test]
    fn four_packet_limit_keeps_up_in_the_simulated_rtt_schedule_and_waits_for_final_playout()
    -> Result<()> {
        let mut blocks = (0u8..252).map(block).collect::<Vec<_>>();
        blocks.push(Piece::Tail);
        blocks.push(Piece::End);
        let mut source = clip(blocks);
        let mut sink = Virtual {
            lag: Duration::from_millis(400),
            ..Default::default()
        };
        assert!(play(&mut source, &mut sink, false)?);
        assert_eq!(source.peak, 4);
        assert_eq!(source.acknowledged, 252);
        assert!(source.worst < 120);
        assert_eq!(sink.values, (0u8..252).collect::<Vec<_>>());
        assert_eq!(
            sink.payloads,
            (0u8..252).map(|b| [b; 480]).collect::<Vec<_>>()
        );
        assert_eq!(sink.tails, [252]);
        assert!(sink.ended);
        Ok(())
    }
    #[test]
    fn the_last_block_does_not_imply_permission_to_drain() -> Result<()> {
        assert!(next_closing(TAIL, 0, false).is_err());
        assert!(next_closing(AUDIO, MAX, false).is_err());
        assert!(next_closing(END, MAX + 1, true).is_err());
        for count in [1, 3, 4, MAX] {
            assert!(next_closing(END, count, false).is_err());
            let closed = next_closing(TAIL, count, false)?;
            assert!(closed && next_closing(IDLE, count, closed)?);
            assert!(next_closing(END, count, closed)?);
            for kind in [START, AUDIO, TAIL, 0, 255] {
                assert!(next_closing(kind, count, closed).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn every_byte_survives_the_final_partial_acknowledgement_window() -> Result<()> {
        for n in 1..=9 {
            let payloads: Vec<[u8; 480]> = (0..n)
                .map(|seq| std::array::from_fn(|i| ((seq * 37 + i * 13 + i / 256) % 256) as u8))
                .collect();
            let mut pieces: Vec<_> = payloads
                .iter()
                .map(|p| Piece::Audio(Box::new(*p)))
                .collect();
            pieces.extend([Piece::Tail, Piece::Idle, Piece::End]);
            let mut source = clip(pieces);
            let mut sink = Virtual::default();
            assert!(play(&mut source, &mut sink, false)?);
            assert_eq!(source.acknowledged, n as u32);
            assert!(source.frames.is_empty() && sink.ended);
            assert_eq!(sink.tails, [n as u32]);
            assert_eq!(sink.payloads, payloads);
        }
        Ok(())
    }

    #[test]
    fn only_a_verified_receiver_can_start_the_source_or_confirm_playout() -> Result<()> {
        for wrong in [true, false] {
            let mut out = clip(vec![
                Piece::Idle,
                block(1),
                block(2),
                block(3),
                Piece::Tail,
                Piece::Idle,
                Piece::End,
            ]);
            let mut input = Virtual::default();
            assert_eq!(play(&mut out, &mut input, wrong)?, !wrong);
            assert_eq!(out.ready, !wrong);
            assert_eq!(input.ended, !wrong);
            if wrong {
                assert!(input.values.is_empty());
            } else {
                assert_eq!(input.values, [1, 2, 3]);
            }
        }
        Ok(())
    }
    #[test]
    fn receiver_cancellation_bad_order_and_lost_tail_cannot_trigger_replay() -> Result<()> {
        let mut out = clip(vec![block(1), block(2), Piece::Tail, Piece::End]);
        let mut sink = Virtual {
            gate: Some(Switch::window(Duration::from_secs(5))),
            ..Default::default()
        };
        assert!(!play(&mut out, &mut sink, false)?);
        assert_eq!(sink.values, [1]);
        assert!(!sink.ended);
        for parts in [
            vec![Piece::End],
            vec![block(7)],
            vec![block(7), Piece::End],
            vec![block(7), Piece::Tail],
            vec![block(7), Piece::Tail, Piece::Tail, Piece::End],
            vec![block(8), Piece::Tail, block(9), Piece::End],
        ] {
            let mut sink = Virtual::default();
            let mut source = clip(parts);
            assert!(!play(&mut source, &mut sink, false)?);
            assert!(!sink.ended);
            assert!(!sink.values.contains(&9));
        }
        Ok(())
    }
}
