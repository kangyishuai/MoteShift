pub mod pickup;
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

/// One explicit, high, temporary port read from the receiving terminal.
/// Never inferred from discovery, a peer message, a default or storage.
/// The caller must review it together with the peer, permission and address.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct TemporaryPort(u16);
impl TemporaryPort {
    /// Accept only the exact five ASCII digits displayed by the operator.
    pub fn read(text: &str) -> Result<Self> {
        if text.len() != 5 || !text.bytes().all(|c| c.is_ascii_digit()) {
            return Err("请核对接收端显示的五位临时端口");
        }
        text.parse::<u16>()
            .ok()
            .filter(|n| *n >= 49152)
            .map(Self)
            .ok_or("临时端口超出范围，请重新核对接收端")
    }
    /// Visible only while this explicit grant is active.
    pub fn number(self) -> u16 {
        self.0
    }
    fn bound(socket: &TcpListener) -> Result<Self> {
        let port = socket.local_addr().map_err(|_| IO)?.port();
        Self::read(&port.to_string()).map_err(|_| "系统分配的临时端口不在支持范围内，本次已停止")
    }
}

// Never try another port on failure. The operator must select a different
// mode on both machines before a new grant can bind an OS-assigned port.
fn open_listener(local: Ipv4Addr, port: u16, gate: &Switch) -> Result<TcpListener> {
    gate.check()?;
    if !private(local) {
        return Err(INVALID);
    }
    let socket = TcpListener::bind((local, port)).map_err(|e| listen_error(e.kind(), port))?;
    socket.set_nonblocking(true).map_err(|_| IO)?;
    gate.check()?;
    Ok(socket)
}
fn listen_error(kind: io::ErrorKind, port: u16) -> &'static str {
    match kind {
        io::ErrorKind::AddrInUse => match port {
            INVITE => "配对端口 48632 已被占用，请停止本次配对",
            TARGET => "接收端口 48633 已被占用，请停止本次接收",
            sound::PORT => "传音端口 48634 已被占用，请停止本次传音",
            _ => "本次临时接收端口不可用，请停止本轮",
        },
        io::ErrorKind::AddrNotAvailable => "所选网卡地址已不可用，请重新选择",
        io::ErrorKind::PermissionDenied => "系统未允许开启接收，本次已停止",
        _ => "无法在所选网络开启接收，请核对本机网络状态",
    }
}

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
    /// Narrow one operation without creating a new cancellation source.
    fn limited(&self, deadline: Instant) -> Self {
        Self {
            revoked: self.revoked.clone(),
            until: self.until.min(deadline),
        }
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
    temporary_peer: Option<Ipv4Addr>,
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
        let port = if invitation { INVITE } else { TARGET };
        Ok(Self {
            inner: open_listener(local, port, stop)?,
            invitation,
            generation: stop.clone(),
            temporary_peer: None,
        })
    }
    /// Opt into one OS-assigned port for a reviewed peer's text-only
    /// receiver. The socket stays bound throughout the selection.
    pub fn temporary_drafts(
        local: Ipv4Addr,
        peer: Ipv4Addr,
        stop: &Switch,
    ) -> Result<(Self, TemporaryPort)> {
        stop.check()?;
        super::validate_route(local, peer)?;
        let inner = open_listener(local, 0, stop)?;
        let number = TemporaryPort::bound(&inner)?;
        Ok((
            Self {
                inner,
                invitation: false,
                generation: stop.clone(),
                temporary_peer: Some(peer),
            },
            number,
        ))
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
        if !self.generation.same(stop)
            || self.invitation != peer.is_none()
            || self.temporary_peer.is_some_and(|p| peer != Some(p))
        {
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
                    drafts_only: self.temporary_peer.is_some(),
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
    drafts_only: bool,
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
    exchange_on(connect(local, remote, INVITE, switch)?, card, switch)
}

fn exchange_on(connection: TcpStream, card: &Card, switch: &Switch) -> Result<Candidate> {
    switch.check()?;
    let mut pipe = Pipe::new(connection, switch, 4);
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
    if incoming.invitation
        || !incoming.generation.same(stop)
        || (incoming.drafts_only && !target.drafts_only())
    {
        return Err(INVALID);
    }
    let mut pipe = Pipe::new(incoming.stream, stop, 6);
    let mut connection = ServerConnection::new(pair.server.clone()).map_err(|_| INVALID)?;
    connection.complete_io(&mut pipe).map_err(|_| INVALID)?;
    match_identity(&connection, pair)?;
    let deadline = pipe.deadline;
    let mut wire = StreamOwned::new(connection, pipe);
    let result = receive_command(&mut wire, deadline, stop, target, deliver)?;
    wire.conn.send_close_notify();
    let _ = wire.flush();
    Ok(result)
}

fn receive_command(
    wire: &mut (impl Read + Write),
    deadline: Instant,
    stop: &Switch,
    target: &mut Receiver,
    deliver: impl FnOnce(Incoming),
) -> Result<Receipt> {
    stop.check()?;
    let hello = target.hello()?;
    write_msg(wire, &hello, 1024)?;
    let packet: Packet = read_msg(wire, MAX_ACTION)?;
    let reply = target.accept(&hello, packet, stop, deadline, deliver)?;
    stop.check()?;
    write_msg(wire, &reply, 512)?;
    Ok(reply.status)
}

/// Explicit route. Tied to the interface and remote IP entered in the UI.
#[derive(Clone)]
pub struct Channel {
    pair: Pair,
    local: Ipv4Addr,
    remote: Ipv4Addr,
    port: u16,
    offer: Option<Arc<Listener>>,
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
            port: TARGET,
            offer: None,
            sender: Sender::new()?,
        })
    }
    /// Create a fresh text-only route to the single reviewed temporary
    /// port. An existing selection cannot be moved onto this channel.
    pub fn temporary_drafts(
        pair: Pair,
        local: Ipv4Addr,
        remote: Ipv4Addr,
        port: TemporaryPort,
    ) -> Result<Self> {
        let mut channel = Self::new(pair, local, remote)?.only_drafts();
        channel.port = port.number();
        Ok(channel)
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
        if self
            .offer
            .as_ref()
            .is_some_and(|listener| !listener.generation.same(stop))
        {
            return Err(INVALID);
        }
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
        if let Some(listener) = c.offer.as_deref() {
            return pickup::offer(listener, c.remote, &c.pair, &c.sender, self.order);
        }
        let stream = connect(c.local, c.remote, c.port, &self.order.stop)?;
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
    let deadline = pipe.deadline;
    let mut wire = StreamOwned::new(connection, pipe);
    send_command(&mut wire, deadline, pair, sender, order, false)
}

fn send_command(
    wire: &mut (impl Read + Write),
    deadline: Instant,
    pair: &Pair,
    sender: &Sender,
    order: Order,
    pickup_only: bool,
) -> Result<Acknowledgement> {
    let stop = order.stop.clone();
    stop.check()?;
    let hello: Hello = read_msg(wire, 1024)?;
    if pickup_only && !sender.accepts_pickup(&hello) {
        return Err(INVALID);
    }
    send_reviewed(wire, deadline, pair, sender, order, hello)
}

fn send_reviewed(
    wire: &mut (impl Read + Write),
    deadline: Instant,
    pair: &Pair,
    sender: &Sender,
    order: Order,
    hello: Hello,
) -> Result<Acknowledgement> {
    let stop = order.stop.clone();
    if Instant::now() >= deadline {
        return Err(OFF);
    }
    let peer = pair.peer().fingerprint()?;
    let frame = sender.frame(&peer, &hello, order)?;
    stop.check()?;
    write_msg(wire, &frame, MAX_ACTION).map_err(|_| UNKNOWN)?;
    let ack: Reply = read_msg(wire, 512).map_err(|_| UNKNOWN)?;
    if Instant::now() >= deadline {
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
        drafts_only: false,
    }
}

#[cfg(test)]
mod port_tests {
    use super::*;
    use crate::link::{Direction, Grants, Identity};

    fn pair() -> Result<Pair> {
        let left = Identity::create("left")?;
        let right = Identity::create("right")?.public();
        left.trust(right.clone(), &right.fingerprint()?)
    }

    #[test]
    fn direct_introduction_needs_both_approvals_on_the_original_contacts() -> Result<()> {
        let a = Identity::create("same")?;
        let b = Identity::create("same")?;
        let other = Identity::create("same")?;
        let left = Switch::window(Duration::from_secs(5));
        let right = Switch::window(Duration::from_secs(5));
        let exchange = || -> Result<(Candidate, Candidate)> {
            let (inbound, outbound) = crate::link::tests::sockets()?;
            std::thread::scope(|scope| {
                let reply =
                    scope.spawn(|| answer(synthetic(inbound, true, &left), &a.public(), &left));
                let request = exchange_on(outbound, &b.public(), &right);
                Ok((reply.join().map_err(|_| IO)??.1, request?))
            })
        };
        let a_print = a.public().fingerprint()?;
        let b_print = b.public().fingerprint()?;
        let (on_a, on_b) = exchange()?;
        assert_eq!(on_a.card().fingerprint()?, b_print);
        assert_eq!(on_b.card().fingerprint()?, a_print);
        assert_eq!(
            on_a.approve(&a, &left, &b_print)?.peer().fingerprint()?,
            b_print
        );
        assert_eq!(
            on_b.approve(&b, &right, &a_print)?.peer().fingerprint()?,
            a_print
        );
        let (on_a, on_b) = exchange()?;
        assert!(on_a.approve(&other, &left, &b_print).is_err());
        assert!(on_b.approve(&b, &right, &b_print).is_err());
        let (on_a, on_b) = exchange()?;
        left.stop();
        assert!(on_a.approve(&a, &left, &b_print).is_err());
        assert!(
            on_b.approve(&b, &Switch::window(Duration::from_secs(5)), &a_print)
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn a_presented_port_is_one_exact_high_number() -> Result<()> {
        for invalid in [
            "0",
            "00000",
            "48632",
            "48633",
            "48634",
            "49151",
            "+9999",
            " 49152",
            "49152 ",
            "１２３４５",
            "65536",
            "50000/1",
        ] {
            assert!(TemporaryPort::read(invalid).is_err());
        }
        for valid in [49152, 50000, 65535] {
            assert_eq!(TemporaryPort::read(&valid.to_string())?.number(), valid);
        }
        for port in [INVITE, TARGET, sound::PORT, 0] {
            let busy = listen_error(io::ErrorKind::AddrInUse, port);
            assert_ne!(busy, listen_error(io::ErrorKind::PermissionDenied, port));
            assert_ne!(busy, listen_error(io::ErrorKind::AddrNotAvailable, port));
            if port != 0 {
                assert!(busy.contains(&port.to_string()));
            }
        }
        Ok(())
    }

    #[test]
    fn sender_cannot_redirect_an_existing_review_or_enable_navigation() -> Result<()> {
        let a = Ipv4Addr::new(10, 2, 1, 20);
        let b = Ipv4Addr::new(10, 2, 1, 21);
        let gate = Switch::window(Duration::from_secs(3));
        let pair = pair()?;
        let temporary =
            Channel::temporary_drafts(pair.clone(), a, b, TemporaryPort::read("55555")?)?;
        let fixed = Channel::new(pair, a, b)?;
        let prepared = temporary.prepare(&gate, None, Command::Select {})?;
        assert_eq!(prepared.channel.port, 55555);
        assert_eq!(
            fixed.prepare(&gate, None, Command::Select {})?.channel.port,
            TARGET
        );
        let mut receiver = Receiver::new(Grants {
            text: true,
            pages: true,
        })?;
        let hello = receiver.hello()?;
        let peer = temporary.pair.peer().fingerprint()?;
        let order = temporary.sender.frame(&peer, &hello, prepared.order)?;
        let copy = serde_json::from_slice(&serde_json::to_vec(&order).map_err(|_| INVALID)?)
            .map_err(|_| INVALID)?;
        let reply = receiver.accept(&hello, copy, &gate, gate.expires(), |request| {
            request.apply(&gate, |action| matches!(action, Command::Select {}));
        })?;
        let grant = temporary
            .sender
            .confirm(peer, hello, order, reply, &gate)?
            .selected;
        let draft = Command::Draft {
            text: "sample".into(),
        };
        assert!(fixed.prepare(&gate, Some(&grant), draft.clone()).is_err());
        assert!(
            temporary
                .prepare(
                    &gate,
                    Some(&grant),
                    Command::Page {
                        direction: Direction::Next
                    }
                )
                .is_err()
        );
        assert!(
            temporary
                .prepare(&gate, Some(&grant), draft.clone())
                .is_ok()
        );
        gate.stop();
        assert!(temporary.prepare(&gate, Some(&grant), draft).is_err());
        Ok(())
    }

    #[test]
    fn bound_temporary_receiver_cannot_switch_peers_or_accept_more_permissions() -> Result<()> {
        let gate = Switch::window(Duration::from_secs(3));
        let other = Ipv4Addr::new(10, 2, 1, 21);
        // A connected client does not guarantee that nonblocking accept
        // can already see it. Finish the fixture before testing empty polls.
        let socket = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| "回环测试监听失败")?;
        let address = socket.local_addr().map_err(|_| "无法确认回环监听地址")?;
        let client = TcpStream::connect(address).map_err(|_| "回环测试连接失败")?;
        let (srv, source) = socket.accept().map_err(|_| "回环测试未接纳连接")?;
        assert_eq!(source, client.local_addr().map_err(|_| "无法确认回环来源")?);
        socket
            .set_nonblocking(true)
            .map_err(|_| "回环测试切换轮询失败")?;
        drop(client);
        let listener = Listener {
            inner: socket,
            generation: gate.clone(),
            invitation: false,
            temporary_peer: Some(other),
        };
        assert!(listener.poll(&gate, None).is_err());
        assert!(
            listener
                .poll_from(&gate, Ipv4Addr::new(10, 2, 1, 22))
                .is_err()
        );
        assert!(listener.poll_from(&gate, other)?.is_none());
        let mut request = synthetic(srv, false, &gate);
        request.drafts_only = true;
        let mut inbox = Receiver::new(Grants {
            text: true,
            pages: true,
        })?;
        assert_eq!(
            receive(request, &pair()?, &gate, &mut inbox, |_| panic!(
                "extra permissions"
            )),
            Err(INVALID)
        );
        gate.stop();
        assert!(listener.poll_from(&gate, other).is_err());
        Ok(())
    }
}
