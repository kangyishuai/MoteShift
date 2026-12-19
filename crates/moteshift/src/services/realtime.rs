//! Explicit single-utterance loopback WebSocket for the sherpa-onnx C++
//! online server. No directory discovery, redirects, proxies, credentials,
//! reconnect, fallback, disk spool or automatic resubmission.
use super::{Cancel, Service};
use crate::storage::Result;
use moteshift_core::live::{Effect, Event, LEASE_MS as LEASE, Order, renewed_until};
use std::{
    io::{self, Read, Write},
    net::TcpStream,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tungstenite::{
    Error, Message, WebSocket, client::client_with_config, protocol::WebSocketConfig,
};
use zeroize::Zeroizing;

const BAD: &str = "未能核对实时语音的顺序或结束标记，没有采用临时文字";
const STOP: &str = "实时听写已停止。已经交付的声音无法收回";
const HOST: &str = "无法连接所选的本机实时服务，请核对地址及协议";
const LOST: &str = "实时识别连接中断或超时，未把声音转交给其他服务";
const MAX_FRAMES: u32 = 65000 / 15;
const MAX_MSG: usize = 64 * 1024;

/// Immutable result with verified end-of-speech and stream terminators.
pub struct Final {
    /// Ordered final segments as plain text.
    pub text: String,
    /// Number of distinct 15 ms packets delivered on this connection.
    pub frames: u32,
}
/// An observation alone is never a draft, permission or receipt.
pub enum Update {
    /// The original connection is ready. The owner must check that it
    /// still has permission to start a capture.
    Connected,
    /// Replace the last provisional display. Never append this to a draft.
    Preview(String),
    /// The last audio frame was written. Await the server's final result.
    Finishing,
}

#[derive(Clone)]
struct Lease {
    cancel: Cancel,
    start: Instant,
    until: Arc<AtomicU64>,
    #[cfg(test)]
    clock: Option<Arc<AtomicU64>>,
}
impl Lease {
    fn now(&self) -> u64 {
        #[cfg(test)]
        if let Some(clock) = &self.clock {
            return clock.load(Ordering::Acquire);
        }
        self.start.elapsed().as_millis() as u64
    }
    fn check(&self) -> Result<()> {
        if self.cancel.stopped() || self.now() >= self.until.load(Ordering::Acquire) {
            return Err(STOP);
        }
        Ok(())
    }
    fn renew(&self, now: u64, issued: u64) -> Result<()> {
        if self.cancel.stopped()
            || self
                .until
                .try_update(Ordering::AcqRel, Ordering::Acquire, |old| {
                    renewed_until(old, now, issued)
                })
                .is_err()
        {
            self.cancel.stop();
            return Err(STOP);
        }
        Ok(())
    }
}
enum Packet {
    Samples(u32, Instant, Box<Zeroizing<[u8; 480]>>),
    Tail(u32),
    End(u32),
}
/// One native producer. Ordered packet admission is separate from delivery.
/// A full queue is an error. Never advance over a missing frame.
pub struct Input {
    lease: Lease,
    tx: mpsc::SyncSender<Packet>,
    next: u32,
    sealed: bool,
    tail: bool,
    handed_off: bool,
}
/// One worker, one connection, and no public raw network operations.
pub struct Stream {
    lease: Lease,
    rx: mpsc::Receiver<Packet>,
}
/// Bind one pre-authorized, cancellable input to a bounded 180 ms queue.
pub fn channel(cancel: &Cancel) -> (Input, Stream) {
    let (tx, rx) = mpsc::sync_channel(12);
    let lease = Lease {
        cancel: cancel.clone(),
        start: Instant::now(),
        until: Arc::new(AtomicU64::new(LEASE)),
        #[cfg(test)]
        clock: None,
    };
    (
        Input {
            tx,
            lease: lease.clone(),
            next: 0,
            sealed: false,
            tail: false,
            handed_off: false,
        },
        Stream { lease, rx },
    )
}
impl Drop for Input {
    fn drop(&mut self) {
        // A disconnected std channel drains queued data first. Revoke
        // before dropping the sender, even while waiting for the server.
        if !self.handed_off {
            self.cancel();
        }
    }
}
impl Input {
    /// Transfer a complete take only after the owner verified the same
    /// job's final response. All other drops immediately revoke the worker.
    pub fn release(mut self, frames: u32) -> Result<()> {
        self.check()?;
        if !self.sealed || frames == 0 || frames != self.next {
            return Err(BAD);
        }
        self.handed_off = true;
        Ok(())
    }
    /// A foreground owner can only renew a still-valid session.
    pub fn renew(&self, issued: Instant) -> Result<()> {
        let Some(n) = issued.checked_duration_since(self.lease.start) else {
            self.cancel();
            return Err(STOP);
        };
        self.lease.renew(self.lease.now(), n.as_millis() as u64)
    }
    /// Check for expiry without extending the lease.
    pub fn check(&self) -> Result<()> {
        self.lease.check()
    }
    /// Invalidate queued packets, pending writes and the final reply.
    pub fn cancel(&self) {
        self.lease.cancel.stop();
    }
    fn queue(&self, value: Packet) -> Result<()> {
        if self.lease.check().is_err() || self.tx.try_send(value).is_err() {
            self.cancel();
            return Err(STOP);
        }
        Ok(())
    }
    /// Exactly 240 mono little-endian signed samples, at 16 kHz.
    pub fn push(&mut self, seq: u32, pcm: [u8; 480], at: Instant) -> Result<()> {
        if self.sealed || self.tail || seq != self.next || seq >= MAX_FRAMES {
            self.cancel();
            return Err(BAD);
        }
        self.queue(Packet::Samples(seq, at, Box::new(Zeroizing::new(pcm))))?;
        self.next += 1;
        Ok(())
    }
    /// No more packets, but the platform may still be releasing GATT subscriptions.
    pub fn tail(&mut self, count: u32) -> Result<()> {
        if count != self.next || count == 0 || self.sealed || self.tail {
            self.cancel();
            return Err(BAD);
        }
        self.queue(Packet::Tail(count))?;
        self.tail = true;
        Ok(())
    }
    /// Only a normal, fully verified release may signal end of input.
    pub fn finish(&mut self, count: u32) -> Result<()> {
        if self.sealed || count != self.next || count == 0 {
            self.cancel();
            return Err(BAD);
        }
        self.queue(Packet::End(count))?;
        self.sealed = true;
        Ok(())
    }
}

#[derive(Default)]
struct Words {
    segment: u64,
    complete: String,
    current: String,
    order: Order,
    replies: u32,
    size: usize,
}
impl Words {
    fn snapshot(&self) -> String {
        match (self.complete.is_empty(), self.current.is_empty()) {
            (true, _) => self.current.clone(),
            (_, true) => self.complete.clone(),
            _ => format!("{}\n{}", self.complete, self.current),
        }
    }
    fn receive(&mut self, line: &str) -> Result<()> {
        if line.len() > MAX_MSG
            || self.replies >= 2048
            || self.size.saturating_add(line.len()) > 8 * 1024 * 1024
        {
            return Err(BAD);
        }
        self.replies += 1;
        self.size += line.len();
        let row = crate::response::parse(line.as_bytes()).ok_or(BAD)?;
        let text = row["text"].as_str().ok_or(BAD)?;
        let end = row["is_eof"].as_bool().ok_or(BAD)?;
        let mark = row["is_final"].as_bool().ok_or(BAD)?;
        if row["segment"].as_u64() != Some(self.segment)
            || self.segment >= 256
            || row.get("error").is_some_and(|e| !e.is_null())
            || end && !mark
            || text.chars().any(|c| {
                matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
                    || c.is_control() && !matches!(c, '\n' | '\r' | '\t')
            })
            || self.complete.len()
                + text.len()
                + usize::from(!self.complete.is_empty() && !text.is_empty())
                > 16384
        {
            return Err(BAD);
        }
        let effect = self
            .order
            .apply(if end { Event::Final } else { Event::Text });
        if !matches!(effect, Effect::Preview | Effect::Hold) {
            return Err(BAD);
        }
        self.current = text.into();
        if mark {
            self.complete = self.snapshot();
            self.current.clear();
            self.segment += 1;
        }
        Ok(())
    }
    fn close(mut self, frames: u32) -> Result<Final> {
        if self.order.apply(Event::Done) != Effect::Offer
            || frames == 0
            || self.complete.trim().is_empty()
        {
            return Err(BAD);
        }
        Ok(Final {
            text: self.complete,
            frames,
        })
    }
}

// Check the lease at the I/O boundary as well as at dequeue. Even the
// WebSocket implementation's buffered/control writes use this wrapper.
struct Socket {
    raw: TcpStream,
    lease: Lease,
    deadline: Instant,
    remaining: usize,
    nonblocking: bool,
}
impl Socket {
    fn check(&self) -> io::Result<()> {
        if Instant::now() >= self.deadline || self.lease.check().is_err() {
            return Err(io::Error::other("expired"));
        }
        Ok(())
    }
}
impl Read for Socket {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        if self.remaining == 0 {
            return Err(io::Error::other("over limit"));
        }
        let max = b.len().min(self.remaining);
        let n = self.raw.read(&mut b[..max])?;
        self.remaining -= n;
        Ok(n)
    }
}
impl Write for Socket {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        // The HTTP upgrade has no audio. During streaming cancellation
        // and a nonblocking write share a single admission boundary.
        let _guard = if self.nonblocking {
            Some(
                self.lease
                    .cancel
                    .admit()
                    .ok_or_else(|| io::Error::other("stopped"))?,
            )
        } else {
            None
        };
        self.check()?;
        self.raw.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.check()?;
        self.raw.flush()
    }
}

fn connect(service: &Service, lease: &Lease) -> Result<WebSocket<Socket>> {
    let addr = service.realtime_address()?;
    lease.check()?;
    let timeout = Duration::from_secs(2);
    let raw = TcpStream::connect_timeout(&addr, timeout).map_err(|_| HOST)?;
    if raw.peer_addr().ok() != Some(addr) {
        return Err(HOST);
    }
    raw.set_read_timeout(Some(timeout)).map_err(|_| HOST)?;
    raw.set_write_timeout(Some(timeout)).map_err(|_| HOST)?;
    raw.set_nodelay(true).map_err(|_| HOST)?;
    let guarded = Socket {
        raw,
        lease: lease.clone(),
        deadline: Instant::now() + timeout,
        remaining: 16384,
        nonblocking: false,
    };
    let config = WebSocketConfig::default()
        .read_buffer_size(4096)
        .write_buffer_size(0)
        .max_write_buffer_size(16 * 1024)
        .max_frame_size(Some(MAX_MSG))
        .max_message_size(Some(MAX_MSG));
    let (mut ws, response) =
        client_with_config(format!("ws://{addr}/"), guarded, Some(config)).map_err(|_| HOST)?;
    if response.status().as_u16() != 101
        || response.headers().contains_key("sec-websocket-extensions")
    {
        return Err(HOST);
    }
    ws.get_mut().raw.set_nonblocking(true).map_err(|_| HOST)?;
    ws.get_mut().nonblocking = true;
    ws.get_mut().remaining = 9 * 1024 * 1024;
    ws.get_mut().deadline = lease.start + Duration::from_secs(180);
    Ok(ws)
}

fn encode(bytes: &[u8]) -> Vec<u8> {
    let mut message = Vec::with_capacity(960);
    for pair in bytes.as_chunks::<2>().0 {
        let value = f32::from(i16::from_le_bytes([pair[0], pair[1]])) / 32768.0;
        message.extend_from_slice(&value.to_le_bytes());
    }
    message
}

fn drain_open(ws: &mut WebSocket<Socket>, words: &mut Words, total: &mut u32) -> Result<()> {
    for _ in 0..32 {
        let message = match ws.read() {
            Ok(m) => m,
            Err(Error::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => return Ok(()),
            Err(_) => return Err(LOST),
        };
        *total += 1;
        if *total > 4096 {
            return Err(BAD);
        }
        match message {
            Message::Text(line) if line.as_str() != "Done!" => words.receive(&line)?,
            Message::Ping(_) | Message::Pong(_) => {}
            _ => return Err(BAD),
        }
    }
    Err(BAD)
}

fn finish_audio(ws: &mut WebSocket<Socket>, words: &mut Words, total: &mut u32) -> Result<()> {
    // Reject already readable terminal claims before we send our end marker.
    drain_open(ws, words, total)?;
    if words.order.apply(Event::Finish) != Effect::Seal {
        return Err(BAD);
    }
    ws.get_ref().lease.check()?;
    ws.send(Message::text("Done")).map_err(|_| LOST)
}

impl Stream {
    /// Process one explicitly approved local stream on its own worker.
    /// The observer returns false on loss of the original view. No network
    /// connection can be reused for another take.
    pub fn run(self, service: &Service, report: impl FnMut(Update) -> bool) -> Result<Final> {
        let result = self.exchange(service, report);
        if result.is_err() {
            self.lease.cancel.stop();
        }
        result
    }
    fn exchange(&self, service: &Service, mut report: impl FnMut(Update) -> bool) -> Result<Final> {
        let mut ws = connect(service, &self.lease)?;
        self.lease.check()?;
        if !report(Update::Connected) {
            return Err(STOP);
        }
        let mut latest = None;
        let mut frames = 0;
        let mut tail = false;
        let mut words = Words::default();
        let mut preview_at = Instant::now();
        let mut total = 0;
        let mut audible = false;
        loop {
            self.lease.check()?;
            let now = Instant::now();
            if now >= ws.get_ref().deadline
                || (!words.order.sealed()
                    && !tail
                    && latest.is_some_and(|t| {
                        now.saturating_duration_since(t) >= Duration::from_secs(1)
                    }))
            {
                return Err(LOST);
            }
            let wait = if frames > 0 { 10 } else { 35 };
            match self.rx.recv_timeout(Duration::from_millis(wait)) {
                Ok(packet) => {
                    self.lease.check()?;
                    match packet {
                        Packet::Samples(seq, at, bytes) => {
                            if words.order.apply(Event::Frame) != Effect::Write
                                || tail
                                || seq != frames
                                || at.elapsed() >= Duration::from_millis(250)
                            {
                                return Err(BAD);
                            }
                            let payload = encode(bytes.as_slice());
                            audible |= bytes.iter().any(|b| *b != 0);
                            self.lease.check()?;
                            ws.send(Message::binary(payload)).map_err(|_| LOST)?;
                            latest = Some(at);
                            frames += 1;
                        }
                        Packet::Tail(count) => {
                            if words.order.sealed() || tail || count != frames {
                                return Err(BAD);
                            }
                            tail = true;
                            ws.get_mut().deadline = Instant::now() + Duration::from_secs(12);
                        }
                        Packet::End(count) => {
                            if count != frames || !audible {
                                return Err(BAD);
                            }
                            finish_audio(&mut ws, &mut words, &mut total)?;
                            ws.get_mut().deadline = Instant::now()
                                + Duration::from_secs(u64::from(service.timeout_secs.min(20)));
                            if !report(Update::Finishing) {
                                return Err(STOP);
                            }
                        }
                    }
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(STOP),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            for _ in 0..8 {
                self.lease.check()?;
                let message = match ws.read() {
                    Ok(m) => m,
                    Err(Error::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(_) => return Err(LOST),
                };
                total += 1;
                if total > 4096 {
                    return Err(BAD);
                }
                match message {
                    Message::Text(line) if line.as_str() == "Done!" => {
                        self.lease.check()?;
                        return words.close(frames);
                    }
                    Message::Text(line) if frames > 0 => {
                        words.receive(&line)?;
                        if !words.order.sealed() && Instant::now() >= preview_at {
                            self.lease.check()?;
                            if !report(Update::Preview(words.snapshot())) {
                                return Err(STOP);
                            }
                            preview_at = Instant::now() + Duration::from_millis(160);
                        }
                    }
                    Message::Ping(_) | Message::Pong(_) => {}
                    _ => return Err(BAD),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        config::{Boundary, Preferences},
        services::Transfer,
    };
    use serde_json::json;
    use std::net::TcpListener;

    fn service(url: &str) -> Service {
        let mut s = Preferences::default().services.remove(0);
        s.kind = "stream".into();
        s.model = "sherpa-onnx-stream-v1".into();
        s.url = url.into();
        s.timeout_secs = 3;
        s
    }
    fn message(segment: u64, text: &str, mark: bool, end: bool) -> String {
        json!({"text":text,"segment":segment,"is_eof":end,"is_final":mark}).to_string()
    }
    #[test]
    fn no_file_protocol_no_wider_boundary_and_no_credential_route() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| HOST)?;
        listener.set_nonblocking(true).map_err(|_| HOST)?;
        let address = listener.local_addr().map_err(|_| HOST)?;
        let mut s = service(&format!("ws://{address}"));
        assert_eq!(s.realtime_address()?, address);
        let token = Cancel::default();
        let t = Transfer {
            service: &s,
            allowed: Boundary::Cloud,
            key: Some("test"),
            cancel: &token,
        };
        assert!(t.transcribe(&[1, 2], &[]).is_err() && t.test_format().is_err());
        let (_input, client) = channel(&token);
        token.stop();
        assert!(
            client
                .run(&s, |_| panic!("unauthorized connection"))
                .is_err()
        );
        assert!(listener.accept().is_err());
        for url in [
            "http://127.0.0.1:6006",
            "ws://localhost:9000",
            "ws://127.0.0.2:9000",
            "ws://127.0.0.1:9000/with-path",
            "ws://127.0.0.1:9000/?redirect=yes",
            "ws://127.0.0.1:22",
            "ws://127.0.0.1:0",
            "https://example.invalid",
            "ws://user@127.0.0.1:3000",
            "ws://192.168.1.1:8080",
            "ws://127.1:9000/",
        ] {
            s.url = url.into();
            assert!(s.realtime_address().is_err(), "{url}");
        }
        s.url = "ws://[::1]:9080/".into();
        assert!(s.realtime_address()?.ip().is_loopback());
        s.boundary = Boundary::Lan;
        assert!(s.realtime_address().is_err());
        Ok(())
    }
    #[test]
    fn replacement_is_local_to_the_current_segment_and_two_end_markers_are_required() -> Result<()>
    {
        let opened = |finish: bool| {
            let mut words = Words::default();
            assert_eq!(words.order.apply(Event::Frame), Effect::Write);
            if finish {
                assert_eq!(words.order.apply(Event::Finish), Effect::Seal);
            }
            words
        };
        let mut words = opened(false);
        words.receive(&message(0, "不要放", false, false))?;
        words.receive(&message(0, "不要发布", true, false))?;
        words.receive(&message(1, "检查", false, false))?;
        assert_eq!(words.snapshot(), "不要发布\n检查");
        assert_eq!(words.order.apply(Event::Finish), Effect::Seal);
        words.receive(&message(1, "检查 0.05", true, true))?;
        assert_eq!(words.close(3)?.text, "不要发布\n检查 0.05");
        for (line, sent) in [
            (message(0, "early", true, true), false),
            (message(0, "ambiguous", false, true), true),
            (message(1, "gap", true, false), true),
            (message(0, "a\u{202e}b", false, false), false),
            (message(0, &"a".repeat(16385), true, true), true),
            (
                r#"{"text":"a","segment":0,"segment":0,"is_eof":true,"is_final":true}"#.into(),
                true,
            ),
            (r#"{"segment":0,"text":"partial"}"#.into(), true),
        ] {
            assert!(opened(sent).receive(&line).is_err());
        }
        for mark in [false, true] {
            let mut words = opened(true);
            words.receive(&message(0, "text", mark, false))?;
            assert!(words.close(1).is_err());
        }
        let mut old = opened(true);
        old.receive(&message(0, "text", true, false))?;
        assert!(old.receive(&message(0, "dup", true, true)).is_err());
        assert!(old.close(1).is_err());
        Ok(())
    }
    #[test]
    fn overflow_out_of_order_expiry_and_late_audio_revoke_the_whole_stream() -> Result<()> {
        for case in 0..7 {
            let cancel = Cancel::default();
            let (mut input, _worker) = channel(&cancel);
            input.push(0, [0; 480], Instant::now())?;
            let bad = match case {
                0 => input.push(0, [2; 480], Instant::now()),
                1 => input.push(2, [2; 480], Instant::now()),
                2 => input.finish(2),
                3 => {
                    input.tail(1)?;
                    input.push(1, [2; 480], Instant::now())
                }
                4 => {
                    input.finish(1)?;
                    input.finish(1)
                }
                5 => {
                    for n in 1..12 {
                        input.push(n, [2; 480], Instant::now())?;
                    }
                    input.finish(12)
                }
                _ => input.lease.renew(LEASE, LEASE),
            };
            assert!(bad.is_err() && cancel.stopped() && input.check().is_err());
        }
        Ok(())
    }

    #[test]
    fn losing_the_sender_with_a_nonempty_queue_revokes_before_connect() -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| HOST)?;
        listener.set_nonblocking(true).map_err(|_| HOST)?;
        let source = service(&format!(
            "ws://{}/",
            listener.local_addr().map_err(|_| HOST)?
        ));
        for seal in [false, true] {
            let stop = Cancel::default();
            let (mut input, client) = channel(&stop);
            input.push(0, [3; 480], Instant::now())?;
            if seal {
                input.finish(1)?;
            }
            drop(input);
            assert!(stop.stopped());
            assert!(client.run(&source, |_| panic!("late connection")).is_err());
            assert!(matches!(listener.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
        }
        Ok(())
    }

    fn run_mock(mode: &'static str) -> Result<()> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| HOST)?;
        listener.set_nonblocking(true).map_err(|_| HOST)?;
        let s = service(&format!(
            "ws://{}",
            listener.local_addr().map_err(|_| HOST)?
        ));
        let early = matches!(mode, "cancel" | "forged-end" | "lost-view");
        let thread = std::thread::spawn(move || -> Result<Vec<String>> {
            let deadline = Instant::now() + Duration::from_secs(4);
            let tcp = loop {
                if let Ok((tcp, _)) = listener.accept() {
                    break tcp;
                }
                if Instant::now() >= deadline {
                    return Err(LOST);
                }
                std::thread::sleep(Duration::from_millis(2));
            };
            tcp.set_nonblocking(false).map_err(|_| LOST)?;
            tcp.set_read_timeout(Some(Duration::from_secs(2)))
                .map_err(|_| LOST)?;
            tcp.set_write_timeout(Some(Duration::from_secs(2)))
                .map_err(|_| LOST)?;
            let mut ws = tungstenite::accept_hdr(
                tcp,
                |request: &tungstenite::handshake::server::Request, response| {
                    assert_eq!(request.uri().path(), "/");
                    for forbidden in ["authorization", "cookie", "origin"] {
                        assert!(request.headers().get(forbidden).is_none());
                    }
                    Ok(response)
                },
            )
            .map_err(|_| HOST)?;
            let mut seen = Vec::new();
            let Message::Binary(pcm) = ws.read().map_err(|_| LOST)? else {
                return Err(BAD);
            };
            assert_eq!(pcm.len(), 960);
            assert_eq!(&pcm[..4], &(-1f32).to_le_bytes());
            assert_eq!(&pcm[4..8], &0.5f32.to_le_bytes());
            seen.push("first".into());
            if mode == "forged-end" {
                ws.send(Message::text(message(0, "early", true, true)))
                    .map_err(|_| LOST)?;
                let _ = ws.send(Message::text("Done!"));
                assert!(ws.read().is_err());
                return Ok(seen);
            }
            if mode != "tail-only" {
                ws.send(Message::text(message(0, "临时文字", false, false)))
                    .map_err(|_| LOST)?;
            }
            if early {
                assert!(ws.read().is_err());
                return Ok(seen);
            }
            let Message::Binary(last) = ws.read().map_err(|_| LOST)? else {
                return Err(BAD);
            };
            assert_eq!(last.len(), 960);
            seen.push("second".into());
            assert_eq!(ws.read().map_err(|_| LOST)?, Message::text("Done"));
            seen.push("end".into());
            if mode != "drop" {
                if mode == "tail-only" {
                    ws.send(Message::text(message(0, "第一段", true, false)))
                        .map_err(|_| LOST)?;
                }
                ws.send(Message::text(message(
                    u64::from(mode == "tail-only"),
                    "确认文字",
                    true,
                    mode != "partial",
                )))
                .map_err(|_| LOST)?;
                if mode != "no-done" {
                    ws.send(Message::text("Done!")).map_err(|_| LOST)?;
                }
            }
            Ok(seen)
        });
        let cancel = Cancel::default();
        let (mut input, mut client) = channel(&cancel);
        // Protocol scheduling is independent of the real CI machine.
        // Advance the foreground owner once per synthetic callback.
        let clock = Arc::new(AtomicU64::new(0));
        input.lease.clock = Some(clock.clone());
        client.lease.clock = Some(clock.clone());
        let mut updates = Vec::new();
        let result = client.run(&s, |event| {
            let now = clock.fetch_add(100, Ordering::AcqRel) + 100;
            if input
                .renew(input.lease.start + Duration::from_millis(now - 5))
                .is_err()
                || input.check().is_err()
            {
                return false;
            }
            match event {
                Update::Connected => {
                    updates.push("ready");
                    let mut pcm = [0u8; 480];
                    pcm[..4].copy_from_slice(&[0, 128, 0, 64]);
                    input.push(0, pcm, Instant::now()).is_ok()
                        && (mode != "tail-only"
                            || input.push(1, [3; 480], Instant::now()).is_ok()
                                && input.finish(2).is_ok())
                }
                Update::Preview(text) => {
                    assert_eq!(text, "临时文字");
                    updates.push("preview");
                    if mode == "lost-view" {
                        return false;
                    }
                    if early {
                        input.cancel();
                        return true;
                    }
                    input.push(1, [3; 480], Instant::now()).is_ok()
                        && input.tail(2).is_ok()
                        && input.finish(2).is_ok()
                }
                Update::Finishing => {
                    updates.push("finishing");
                    true
                }
            }
        });
        let observed = thread.join().map_err(|_| HOST)??;
        if early {
            assert_eq!(observed, ["first"]);
            if mode == "forged-end" {
                assert_eq!(updates, ["ready"]);
            } else {
                assert_eq!(updates, ["ready", "preview"]);
            }
        } else {
            assert_eq!(observed, ["first", "second", "end"]);
            if mode == "tail-only" {
                assert_eq!(updates, ["ready", "finishing"]);
            } else {
                assert_eq!(updates, ["ready", "preview", "finishing"]);
            }
        }
        if matches!(mode, "ok" | "tail-only") {
            let out = result?;
            input.release(out.frames)?;
            assert!(!cancel.stopped());
            assert_eq!(out.frames, 2);
            assert_eq!(
                out.text,
                if mode == "tail-only" {
                    "第一段\n确认文字"
                } else {
                    "确认文字"
                }
            );
        } else {
            assert!(result.is_err() && cancel.stopped());
        }
        Ok(())
    }
    #[test]
    fn real_loopback_websocket_shows_preview_before_last_packet_and_never_promotes_a_partial()
    -> Result<()> {
        for mode in [
            "ok",
            "tail-only",
            "drop",
            "partial",
            "no-done",
            "cancel",
            "forged-end",
            "lost-view",
        ] {
            run_mock(mode)?;
        }
        Ok(())
    }

    #[test]
    fn a_redirect_cannot_reach_a_second_local_origin() -> Result<()> {
        let next = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| HOST)?;
        next.set_nonblocking(true).map_err(|_| HOST)?;
        let target = next.local_addr().map_err(|_| HOST)?;
        let first = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| HOST)?;
        let s = service(&format!("ws://{}/", first.local_addr().map_err(|_| HOST)?));
        first.set_nonblocking(true).map_err(|_| HOST)?;
        let worker = std::thread::spawn(move || -> Result<()> {
            let start = Instant::now();
            let mut raw = loop {
                if let Ok((tcp, _)) = first.accept() {
                    break tcp;
                }
                if start.elapsed() > Duration::from_secs(3) {
                    return Err(HOST);
                }
                std::thread::sleep(Duration::from_millis(2));
            };
            raw.set_nonblocking(false).map_err(|_| HOST)?;
            raw.set_read_timeout(Some(Duration::from_secs(2)))
                .map_err(|_| HOST)?;
            let mut request = String::new();
            let mut reader = io::BufReader::new(&raw).take(16384);
            while !request.ends_with("\r\n\r\n") {
                if io::BufRead::read_line(&mut reader, &mut request).map_err(|_| HOST)? == 0 {
                    return Err(HOST);
                }
            }
            assert!(request.starts_with("GET / HTTP/1.1\r\n") && request.ends_with("\r\n\r\n"));
            write!(raw,"HTTP/1.1 307 Temporary Redirect\r\nLocation: ws://{target}/\r\nContent-Length: 0\r\n\r\n").map_err(|_|HOST)?;
            Ok(())
        });
        let token = Cancel::default();
        let (_input, stream) = channel(&token);
        assert!(stream.run(&s, |_| panic!("opened")).is_err());
        worker.join().map_err(|_| HOST)??;
        assert!(
            token.stopped()
                && matches!(next.accept(),Err(e) if e.kind()==io::ErrorKind::WouldBlock)
        );
        Ok(())
    }

    #[test]
    fn stop_wins_even_during_an_already_admitted_write() -> Result<()> {
        let cancel = Cancel::default();
        let active = cancel.admit().ok_or(STOP)?;
        assert!(cancel.admit().is_none());
        let other = cancel.clone();
        std::thread::spawn(move || other.stop())
            .join()
            .map_err(|_| STOP)?;
        assert!(cancel.stopped() && cancel.admit().is_none());
        drop(active);
        assert!(cancel.stopped() && cancel.admit().is_none());
        Ok(())
    }

    fn sockets() -> Result<(Socket, TcpStream, Input)> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| HOST)?;
        let raw = TcpStream::connect(listener.local_addr().map_err(|_| HOST)?).map_err(|_| HOST)?;
        let (remote, _) = listener.accept().map_err(|_| HOST)?;
        remote.set_nonblocking(true).map_err(|_| HOST)?;
        raw.set_nonblocking(true).map_err(|_| HOST)?;
        let stop = Cancel::default();
        let (input, _worker) = channel(&stop);
        let socket = Socket {
            raw,
            lease: input.lease.clone(),
            nonblocking: true,
            remaining: 4096,
            deadline: Instant::now() + Duration::from_secs(1),
        };
        Ok((socket, remote, input))
    }
    #[test]
    fn already_buffered_final_or_ack_cannot_answer_the_upcoming_end_marker() -> Result<()> {
        use tungstenite::protocol::Role;
        for extra in [
            Some(message(0, "early", true, true)),
            Some("Done!".into()),
            None,
        ] {
            let (socket, mut remote, _owner) = sockets()?;
            let mut server =
                WebSocket::from_raw_socket(io::Cursor::new(Vec::new()), Role::Server, None);
            server
                .send(Message::text(message(0, "partial", false, false)))
                .map_err(|_| HOST)?;
            if let Some(msg) = &extra {
                server.send(Message::text(msg.clone())).map_err(|_| HOST)?;
            }
            let wire = server.get_ref().get_ref().clone();
            let mut ws = WebSocket::from_partially_read(socket, wire, Role::Client, None);
            let mut words = Words::default();
            let mut total = 0;
            assert_eq!(words.order.apply(Event::Frame), Effect::Write);
            let result = finish_audio(&mut ws, &mut words, &mut total);
            assert_eq!(words.snapshot(), "partial");
            if extra.is_some() {
                assert_eq!(result, Err(BAD));
                assert_eq!(total, 2);
                let read = remote.read(&mut [0; 16]);
                assert!(matches!(read,Err(e) if e.kind()==io::ErrorKind::WouldBlock));
            } else {
                result?;
                assert_eq!(total, 1);
                assert!(words.order.sealed());
            }
        }
        Ok(())
    }

    #[test]
    fn a_cancelled_nonblocking_writer_admits_no_audio_after_stop() -> Result<()> {
        let (mut socket, mut remote, owner) = sockets()?;
        owner.cancel();
        assert!(socket.write_all(&[1; 960]).is_err());
        assert!(matches!(remote.read(&mut[0;16]),Err(e) if e.kind()==io::ErrorKind::WouldBlock));
        Ok(())
    }
}
