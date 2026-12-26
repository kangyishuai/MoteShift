pub mod roster;
pub mod sound;
use super::{
    INVALID, IO, OFF, UNKNOWN,
    identity::{ALPN, Card, NAME, Pair},
    private,
    route::{
        Acknowledgement, Command, Hello, Incoming, Order, Packet, Receipt, Receiver, Reply,
        Selection, Sender,
    },
};
use crate::storage::Result;
use rustls::{ClientConnection, ServerConnection, StreamOwned, pki_types::ServerName};
use serde::{Serialize, de::DeserializeOwned};
use socket2::{Domain, Protocol, Socket, Type};
use std::{
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

pub(super) const INVITE: u16 = 48632;
const TARGET: u16 = 48633;
const MAX_CARD: usize = 1536;
const MAX_ACTION: usize = 131072;

/// Revoke all copies of an in-progress transport operation, including pending
/// writes and foreground callbacks. A later enable requires a new token.
#[derive(Clone)]
pub struct Switch {
    revoked: Arc<AtomicBool>,
    until: Instant,
}
impl Switch {
    /// Hard cap even if a client leaves a window open indefinitely.
    pub fn window(span: Duration) -> Self {
        Self {
            revoked: Arc::new(AtomicBool::new(false)),
            until: Instant::now() + span.min(Duration::from_secs(900)),
        }
    }
    /// Stop this generation. Idempotent.
    pub fn stop(&self) {
        self.revoked.store(true, Ordering::Release);
    }
    /// Compare opaque generation identity, not address, label or token text.
    pub fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.revoked, &other.revoked)
    }
    /// Hard deadline for this generation.
    pub fn expires(&self) -> Instant {
        self.until
    }
    /// Freshness check used at every boundary.
    pub fn check(&self) -> Result<()> {
        if self.revoked.load(Ordering::Acquire) || Instant::now() >= self.until {
            Err(OFF)
        } else {
            Ok(())
        }
    }
}

/// One socket bound to the explicitly selected private interface.
pub struct Listener {
    inner: TcpListener,
    generation: Switch,
    invitation: bool,
}
impl Listener {
    /// Public-card exchange is restricted to the pairing window.
    pub fn pairing(local: Ipv4Addr, stop: &Switch) -> Result<Self> {
        Self::bind(local, true, stop)
    }
    /// Mutual TLS is mandatory on this separate port.
    pub fn secured(local: Ipv4Addr, stop: &Switch) -> Result<Self> {
        Self::bind(local, false, stop)
    }
    fn bind(local: Ipv4Addr, invitation: bool, stop: &Switch) -> Result<Self> {
        stop.check()?;
        if !private(local) {
            return Err(INVALID);
        }
        let port = if invitation { INVITE } else { TARGET };
        let inner = TcpListener::bind((local, port))
            .map_err(|_| "无法在所选网络开启接收，请检查占用或权限")?;
        inner.set_nonblocking(true).map_err(|_| IO)?;
        Ok(Self {
            inner,
            invitation,
            generation: stop.clone(),
        })
    }
    /// Poll for a single selected private peer, including during the public
    /// invitation. Drop other sockets before reading or sending any card.
    /// Matching the address never replaces the subsequent identity checks.
    pub fn poll_from(&self, stop: &Switch, peer: Ipv4Addr) -> Result<Option<Inbound>> {
        if !private(peer) {
            return Err(INVALID);
        }
        let required = (!self.invitation).then_some(peer);
        Ok(self
            .poll(stop, required)?
            .filter(|request| request.ip == peer))
    }

    /// Polling the non-blocking listener never delivers a command. Untrusted
    /// peers may request an invitation only while pairing is active.
    pub fn poll(&self, stop: &Switch, peer: Option<Ipv4Addr>) -> Result<Option<Inbound>> {
        stop.check()?;
        if !self.generation.same(stop) || self.invitation != peer.is_none() {
            return Err(INVALID);
        }
        match self.inner.accept() {
            Ok((socket, SocketAddr::V4(remote)))
                if private(*remote.ip()) && peer.is_none_or(|ip| ip == *remote.ip()) =>
            {
                socket.set_nonblocking(false).map_err(|_| IO)?;
                Ok(Some(Inbound {
                    stream: socket,
                    generation: stop.clone(),
                    ip: *remote.ip(),
                    invitation: self.invitation,
                }))
            }
            Ok(_) => Ok(None),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(_) => Err(IO),
        }
    }
}

/// Connection has yet to prove its identity.
pub struct Inbound {
    generation: Switch,
    stream: TcpStream,
    ip: Ipv4Addr,
    invitation: bool,
}

struct Pipe {
    inner: TcpStream,
    switch: Switch,
    deadline: Instant,
}
impl Pipe {
    fn new(inner: TcpStream, switch: &Switch, seconds: u64) -> Self {
        Self {
            inner,
            switch: switch.clone(),
            deadline: Instant::now() + Duration::from_secs(seconds),
        }
    }
    fn timeout(&self) -> io::Result<Duration> {
        self.switch.check().map_err(io::Error::other)?;
        self.deadline
            .min(self.switch.until)
            .checked_duration_since(Instant::now())
            .filter(|v| !v.is_zero())
            .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))
    }
}
impl Read for Pipe {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        loop {
            self.inner
                .set_read_timeout(Some(self.timeout()?.min(Duration::from_millis(180))))?;
            match self.inner.read(b) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    continue;
                }
                result => return result,
            }
        }
    }
}
impl Write for Pipe {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.inner
            .set_write_timeout(Some(self.timeout()?.min(Duration::from_millis(700))))?;
        self.inner.write(b)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn connect(local: Ipv4Addr, remote: Ipv4Addr, port: u16, switch: &Switch) -> Result<TcpStream> {
    switch.check()?;
    if !private(local) || !private(remote) || local == remote {
        return Err(INVALID);
    }
    super::discovery::route(local, remote)?;
    let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP)).map_err(|_| IO)?;
    socket
        .bind(&SocketAddr::new(IpAddr::V4(local), 0).into())
        .map_err(|_| IO)?;
    socket
        .connect_timeout(
            &SocketAddr::new(IpAddr::V4(remote), port).into(),
            Duration::from_secs(3),
        )
        .map_err(|_| IO)?;
    switch.check()?;
    let s: TcpStream = socket.into();
    s.set_nonblocking(false).map_err(|_| IO)?;
    Ok(s)
}

fn write_msg(s: &mut impl Write, data: &impl Serialize, max: usize) -> Result<()> {
    let body = serde_json::to_vec(data).map_err(|_| INVALID)?;
    if body.len() > max {
        return Err(INVALID);
    }
    s.write_all(&(body.len() as u32).to_be_bytes())
        .and_then(|_| s.write_all(&body))
        .and_then(|_| s.flush())
        .map_err(|_| IO)
}
fn read_msg<T: DeserializeOwned>(s: &mut impl Read, max: usize) -> Result<T> {
    let mut size = [0; 4];
    s.read_exact(&mut size).map_err(|_| IO)?;
    let len = u32::from_be_bytes(size) as usize;
    if len == 0 || len > max {
        return Err(INVALID);
    }
    let mut data = vec![0; len];
    s.read_exact(&mut data).map_err(|_| IO)?;
    serde_json::from_slice(&data).map_err(|_| INVALID)
}

/// A public offer belongs to one still-visible invitation. It cannot be
/// carried across cancellation, timeout or a new pairing window.
pub struct Candidate {
    pub(super) stop: Switch,
    pub(super) card: Card,
    pub(super) local: String,
}
impl Candidate {
    /// Untrusted until manually compared on both screens.
    pub fn card(&self) -> &Card {
        &self.card
    }
    /// Consume this exact offer. Do not persist anything before the UI confirms.
    pub fn approve(self, me: &super::Identity, active: &Switch, confirmed: &str) -> Result<Pair> {
        if !self.stop.same(active) || me.public().fingerprint()? != self.local {
            return Err(INVALID);
        }
        active.check()?;
        let pair = me.trust(self.card, confirmed)?;
        active.check()?;
        Ok(pair)
    }
}

/// Explicit invitation. The peer can see only the name, protocol and public certificate.
pub fn exchange(
    local: Ipv4Addr,
    remote: Ipv4Addr,
    card: &Card,
    switch: &Switch,
) -> Result<Candidate> {
    let mut pipe = Pipe::new(connect(local, remote, INVITE, switch)?, switch, 4);
    write_msg(&mut pipe, card, MAX_CARD)?;
    let response: Card = read_msg(&mut pipe, MAX_CARD)?;
    response.check()?;
    switch.check()?;
    Ok(Candidate {
        stop: switch.clone(),
        card: response,
        local: card.fingerprint()?,
    })
}

/// Accept an untrusted invitation. Only the UI can turn it into trust.
pub fn answer(incoming: Inbound, card: &Card, switch: &Switch) -> Result<(Ipv4Addr, Candidate)> {
    if !incoming.invitation || !incoming.generation.same(switch) {
        return Err(INVALID);
    }
    let mut pipe = Pipe::new(incoming.stream, switch, 3);
    let other: Card = read_msg(&mut pipe, MAX_CARD)?;
    other.check()?;
    write_msg(&mut pipe, card, MAX_CARD)?;
    switch.check()?;
    Ok((
        incoming.ip,
        Candidate {
            stop: switch.clone(),
            card: other,
            local: card.fingerprint()?,
        },
    ))
}

fn match_identity(state: &rustls::CommonState, pair: &Pair) -> Result<()> {
    match_service(state, pair, ALPN)
}

fn match_service(state: &rustls::CommonState, pair: &Pair, service: &[u8]) -> Result<()> {
    if state.is_handshaking()
        || state.alpn_protocol() != Some(service)
        || state.peer_certificates() != Some(std::slice::from_ref(&pair.pinned))
    {
        return Err(INVALID);
    }
    Ok(())
}

/// One request per freshly authenticated session. Never accept a raw operation
/// on the invitation socket. Only deliver after version and target checks.
pub fn receive(
    incoming: Inbound,
    pair: &Pair,
    stop: &Switch,
    target: &mut Receiver,
    deliver: impl FnOnce(Incoming),
) -> Result<Receipt> {
    if incoming.invitation || !incoming.generation.same(stop) {
        return Err(INVALID);
    }
    let mut pipe = Pipe::new(incoming.stream, stop, 6);
    let mut connection = ServerConnection::new(pair.server.clone()).map_err(|_| INVALID)?;
    connection.complete_io(&mut pipe).map_err(|_| INVALID)?;
    match_identity(&connection, pair)?;
    let mut wire = StreamOwned::new(connection, pipe);
    let hello = target.hello()?;
    write_msg(&mut wire, &hello, 1024)?;
    let packet: Packet = read_msg(&mut wire, MAX_ACTION)?;
    let reply = target.accept(&hello, packet, stop, wire.sock.deadline, deliver)?;
    stop.check()?;
    write_msg(&mut wire, &reply, 512)?;
    wire.conn.send_close_notify();
    let _ = wire.flush();
    Ok(reply.status)
}

/// Explicit route. Tied to the interface and remote IP entered in the UI.
#[derive(Clone)]
pub struct Channel {
    pair: Pair,
    local: Ipv4Addr,
    remote: Ipv4Addr,
    sender: Sender,
}
impl Channel {
    /// Authorize a particular route. No DNS, proxies or automatic redirects.
    pub fn new(pair: Pair, local: Ipv4Addr, remote: Ipv4Addr) -> Result<Self> {
        if !private(local) || !private(remote) || local == remote {
            return Err(INVALID);
        }
        Ok(Self {
            pair,
            local,
            remote,
            sender: Sender::new()?,
        })
    }
    /// Irreversibly narrow this sending channel before selecting a peer.
    /// An offer of additional permissions cannot upgrade any future order.
    pub fn only_drafts(mut self) -> Self {
        self.sender = self.sender.only_drafts();
        self
    }
    /// Freeze a release or confirmation before handing it to a worker.
    pub fn prepare(
        &self,
        stop: &Switch,
        selected: Option<&Selection>,
        action: Command,
    ) -> Result<Prepared> {
        Ok(Prepared {
            channel: self.clone(),
            order: self.sender.plan(stop, selected, action)?,
        })
    }
}

/// A single-use frame. The type is not cloneable; a lost receipt never
/// creates another operation or selects another target.
pub struct Prepared {
    channel: Channel,
    order: Order,
}
impl Prepared {
    /// Deliver exactly once with the original identity, address and deadline.
    pub fn send(self) -> Result<Acknowledgement> {
        if Instant::now() >= self.order.deadline {
            return Err(OFF);
        }
        let c = self.channel;
        let stream = connect(c.local, c.remote, TARGET, &self.order.stop)?;
        perform(stream, &c.pair, &c.sender, self.order)
    }
}

pub(super) fn perform(
    stream: TcpStream,
    pair: &Pair,
    sender: &Sender,
    order: Order,
) -> Result<Acknowledgement> {
    let stop = order.stop.clone();
    stop.check()?;
    let mut pipe = Pipe::new(stream, &stop, 7);
    pipe.deadline = pipe.deadline.min(order.deadline);
    let name = ServerName::try_from(NAME).map_err(|_| INVALID)?;
    let mut connection = ClientConnection::new(pair.client.clone(), name).map_err(|_| INVALID)?;
    connection.complete_io(&mut pipe).map_err(|_| INVALID)?;
    match_identity(&connection, pair)?;
    let mut wire = StreamOwned::new(connection, pipe);
    let peer = pair.peer().fingerprint()?;
    let hello: Hello = read_msg(&mut wire, 1024)?;
    let frame = sender.frame(&peer, &hello, order)?;
    stop.check()?;
    write_msg(&mut wire, &frame, MAX_ACTION).map_err(|_| UNKNOWN)?;
    let ack: Reply = read_msg(&mut wire, 512).map_err(|_| UNKNOWN)?;
    if Instant::now() >= wire.sock.deadline {
        return Err(UNKNOWN);
    }
    sender.confirm(peer, hello, frame, ack, &stop)
}

#[cfg(test)]
pub(super) fn synthetic(stream: TcpStream, invitation: bool, stop: &Switch) -> Inbound {
    Inbound {
        stream,
        ip: Ipv4Addr::LOCALHOST,
        generation: stop.clone(),
        invitation,
    }
}
