//! Explicit two-computer link. The public handshake exchanges identity cards
//! only. Commands require a pinned, mutually authenticated TLS session.
mod discovery;
mod identity;
mod route;
mod wire;

pub use discovery::{Announcement, interfaces, route as validate_route};
pub use identity::{Card, Identity, Pair};
pub use route::{
    Acknowledgement, Command, Direction, Grants, Incoming, Receipt, Receiver, Selection, Sender,
    WindowChoice,
};
pub use wire::{
    Candidate, Channel, Inbound, Listener, Prepared, Switch, TemporaryPort, answer, exchange,
    receive,
};
pub use wire::{pickup, roster, sound};

/// Current protocol is private IPv4 only. No hostname, proxy or relay.
pub fn private(ip: std::net::Ipv4Addr) -> bool {
    ip.is_private()
}

const OFF: &str = "双机连接已停止";
const INVALID: &str = "身份或协议不匹配，连接已拒绝";
const IO: &str = "对方不可达或连接超时，未自动重试";
/// A matched negative response. An I/O error never implies this outcome.
pub const DECLINED: &str = "对方已拒绝，未自动改投";
const UNKNOWN: &str = "回执未知。请在另一台电脑核对，不会补发。";
const VERSION: u8 = 1;
#[cfg(test)]
mod tests;
