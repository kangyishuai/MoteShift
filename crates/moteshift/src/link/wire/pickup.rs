//! Explicit foreground collection. The receiver initiates TCP and TLS.
//! The offering side must already have selected the peer and approved the
//! exact operation. One new session per command. No general reverse channel.
use super::*;

mod one;
pub use one::{DraftOffer, collect_one};

#[cfg(test)]
mod tests;

const DRAFT: &[u8] = b"moteshift-pickup-draft/1";
pub(super) const AUDIO: &[u8] = b"moteshift-pickup-voice/1";

pub(super) fn client(
    stream: TcpStream,
    pair: &Pair,
    gate: &Switch,
    service: &[u8],
) -> Result<StreamOwned<ClientConnection, Pipe>> {
    gate.check()?;
    stream.set_nodelay(true).map_err(|_| IO)?;
    let mut pipe = Pipe::new(stream, gate, 6);
    let mut config = (*pair.client).clone();
    config.alpn_protocols = vec![service.to_vec()];
    let mut connection = ClientConnection::new(
        Arc::new(config),
        ServerName::try_from(NAME).map_err(|_| INVALID)?,
    )
    .map_err(|_| INVALID)?;
    connection.complete_io(&mut pipe).map_err(|_| INVALID)?;
    match_service(&connection, pair, service)?;
    gate.check()?;
    Ok(StreamOwned::new(connection, pipe))
}

pub(super) fn server(
    stream: TcpStream,
    pair: &Pair,
    gate: &Switch,
    service: &[u8],
    deadline: Instant,
) -> Result<StreamOwned<ServerConnection, Pipe>> {
    gate.check()?;
    stream.set_nodelay(true).map_err(|_| IO)?;
    let mut pipe = Pipe::new(stream, gate, 6);
    pipe.deadline = pipe.deadline.min(deadline);
    let mut config = (*pair.server).clone();
    config.alpn_protocols = vec![service.to_vec()];
    let mut connection = ServerConnection::new(Arc::new(config)).map_err(|_| INVALID)?;
    connection.complete_io(&mut pipe).map_err(|_| INVALID)?;
    match_service(&connection, pair, service)?;
    gate.check()?;
    Ok(StreamOwned::new(connection, pipe))
}

/// Convert a reviewed, current, fixed-port listener into a text-only
/// sender. A new selection must be confirmed. Stopping the original grant
/// invalidates every prepared operation. No connection is initiated here.
pub fn offer_drafts(
    listener: Listener,
    pair: Pair,
    local: Ipv4Addr,
    peer: Ipv4Addr,
    gate: &Switch,
) -> Result<Channel> {
    gate.check()?;
    if !listener.generation.same(gate)
        || listener.invitation
        || listener.temporary_peer.is_some()
        || listener.inner.local_addr().map_err(|_| IO)? != SocketAddr::from((local, TARGET))
    {
        return Err(INVALID);
    }
    super::super::validate_route(local, peer)?;
    let mut route = Channel::new(pair, local, peer)?.only_drafts();
    route.offer = Some(Arc::new(listener));
    Ok(route)
}

pub(super) fn offer(
    listener: &Listener,
    peer: Ipv4Addr,
    pair: &Pair,
    sender: &Sender,
    order: Order,
) -> Result<Acknowledgement> {
    loop {
        order.stop.check()?;
        if Instant::now() >= order.deadline {
            return Err(OFF);
        }
        if let Some(incoming) = listener.poll_from(&order.stop, peer)? {
            return serve(incoming.stream, pair, sender, order);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn serve(stream: TcpStream, pair: &Pair, sender: &Sender, order: Order) -> Result<Acknowledgement> {
    let mut wire = server(stream, pair, &order.stop, DRAFT, order.deadline)?;
    let deadline = wire.sock.deadline;
    send_command(&mut wire, deadline, pair, sender, order, true)
}

/// Request one selection or draft on the explicitly chosen network.
/// No listening port, discovery, callback address, or automatic retry.
/// A failure after acceptance never authorizes another delivery.
pub fn request_draft(
    local: Ipv4Addr,
    peer: Ipv4Addr,
    pair: &Pair,
    gate: &Switch,
    target: &mut Receiver,
    deliver: impl FnOnce(Incoming),
) -> Result<Receipt> {
    if !target.drafts_only() {
        return Err(INVALID);
    }
    request(
        connect(local, peer, TARGET, gate)?,
        pair,
        gate,
        target,
        deliver,
    )
}

fn request(
    stream: TcpStream,
    pair: &Pair,
    gate: &Switch,
    target: &mut Receiver,
    deliver: impl FnOnce(Incoming),
) -> Result<Receipt> {
    if !target.drafts_only() {
        return Err(INVALID);
    }
    let mut wire = client(stream, pair, gate, DRAFT)?;
    let deadline = wire.sock.deadline;
    let receipt = receive_command(&mut wire, deadline, gate, target, deliver)?;
    wire.conn.send_close_notify();
    let _ = wire.flush();
    Ok(receipt)
}
