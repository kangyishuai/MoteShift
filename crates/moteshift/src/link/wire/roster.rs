//! A single foreground view of explicitly chosen aliases. A separate TLS
//! protocol on the existing port cannot carry drafts, commands or window IDs.
use super::*;
use serde::Deserialize;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};

const PROTOCOL: &[u8] = b"moteshift-task-view/1";
const BAD: &str = "待办摘要不匹配，请两端重新选择";
const ACK_LOST: &str = "标注结果未知，请在对方核对，不会重试";
const LEASE: Duration = Duration::from_secs(60);
const IDLE: Duration = Duration::from_secs(5);
const MAX_SUMMARY: usize = 4096;

/// A typed, display-only row. No local keys, conversation IDs, timestamps,
/// original titles, operation numbers, links or assistant capabilities.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    /// One of the five registered assistant kinds.
    pub provider: String,
    /// User-chosen public alias, never obtained from an application window.
    pub label: String,
    /// Optional public project alias.
    pub project: String,
    /// Manual mark, or a generic outstanding receipt.
    pub state: String,
    /// Approximate wait at preview. None when not waiting or the clock is suspect.
    pub minutes: Option<u16>,
}

/// The complete data set permitted for this one connection.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Summary {
    /// One to eight distinct short names in the approved order.
    pub rows: Vec<Row>,
    /// Separate permission to point out one row in the publisher's panel.
    pub mark: bool,
}

fn alias(text: &str) -> bool {
    !text.is_empty()
        && text.trim() == text
        && !text.contains("  ")
        && text.len() <= 72
        && text.chars().count() <= 24
        && text.chars().all(|c| {
            c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '·' | '(' | ')' | '（' | '）')
        })
}

impl Summary {
    /// Apply the same restrictions in the preview, at release and on receipt.
    pub fn validate(&self) -> Result<()> {
        let mut names = std::collections::BTreeSet::new();
        if !(1..=8).contains(&self.rows.len())
            || !self.rows.iter().all(|r| {
                let waiting = matches!(r.state.as_str(), "approval" | "question");
                matches!(
                    r.provider.as_str(),
                    "codex" | "opencode" | "claude" | "dsh" | "antigravity"
                ) && (waiting
                    || matches!(
                        r.state.as_str(),
                        "running" | "unknown" | "offline" | "idle" | "review"
                    ))
                    && (r.minutes.is_none() || waiting && r.minutes.is_some_and(|m| m <= 43200))
                    && alias(&r.label)
                    && (r.project.is_empty() || alias(&r.project))
                    && names.insert(r.label.to_lowercase())
            })
        {
            return Err(
                "请选择 1 至 8 项，短名不重复。短名和项目限 24 字，仅用文字、数字、空格、中点、括号、横线和下划线",
            );
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sheet {
    summary: Summary,
    valid_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Open {},
    Stay { step: u8 },
    Mark { slot: u8 },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case", deny_unknown_fields)]
enum Reply {
    Present { step: u8 },
    Marked { slot: u8 },
}

/// One local opportunity to pick a position. It has no meaning outside this
/// exact, already established socket. Dropping it ends the view.
pub struct Choice {
    sender: SyncSender<u8>,
    count: usize,
    enabled: bool,
    stop: Switch,
    until: Instant,
}
impl Choice {
    /// Consume this capability without waiting for the network. Success here
    /// is local queueing, never evidence that the peer accepted the mark.
    pub fn select(self, index: usize) -> Result<()> {
        self.stop.check()?;
        if !self.enabled || index >= self.count || self.until <= Instant::now() {
            return Err(BAD);
        }
        self.sender.try_send(index as u8).map_err(|_| OFF)
    }
}

/// A received snapshot scoped to a monotonic deadline and one live generation.
pub struct View {
    /// Exactly the fields the publisher agreed to share.
    pub summary: Summary,
    /// Deadline subtracts all observed request time.
    pub until: Instant,
    /// May only be consumed if the peer offered marking.
    pub choice: Choice,
}

/// Publisher callbacks run on the network worker. Obtain the exact reviewed
/// snapshot and accept a single mark via bounded foreground checks.
pub trait Publisher {
    /// Release the reviewed fields once, after proving the viewer's identity.
    fn release(&mut self) -> Result<Summary>;
    /// Validate the original local registration and record one hint. No
    /// external application is opened and no user input is generated.
    fn mark(&mut self, slot: usize, until: Instant) -> Result<()>;
}

/// Consumes a single inbound connection. Do not call again on error, even
/// if the failure was reported while waiting for an acknowledgement.
pub fn publish(
    incoming: Inbound,
    pair: &Pair,
    gate: &Switch,
    owner: &mut impl Publisher,
) -> Result<()> {
    gate.check()?;
    if incoming.invitation || !incoming.generation.same(gate) {
        return Err(INVALID);
    }
    let mut pipe = Pipe::new(incoming.stream, gate, 6);
    let mut config = (*pair.server).clone();
    config.alpn_protocols = vec![PROTOCOL.to_vec()];
    let mut tls = ServerConnection::new(Arc::new(config)).map_err(|_| INVALID)?;
    tls.complete_io(&mut pipe).map_err(|_| INVALID)?;
    match_service(&tls, pair, PROTOCOL)?;
    let mut wire = StreamOwned::new(tls, pipe);
    if !matches!(read_msg(&mut wire, 128)?, Request::Open {}) {
        return Err(BAD);
    }
    gate.check()?;
    let rows = owner.release()?;
    rows.validate()?;
    let until = gate.expires().min(Instant::now() + LEASE);
    let valid_ms = until.saturating_duration_since(Instant::now()).as_millis() as u64;
    if valid_ms < 1000 {
        return Err(OFF);
    }
    let sheet = Sheet {
        summary: rows,
        valid_ms,
    };
    gate.check()?;
    write_msg(&mut wire, &sheet, MAX_SUMMARY)?;
    for expected in 1..=64 {
        gate.check()?;
        wire.sock.deadline = until.min(Instant::now() + IDLE);
        let request = read_msg(&mut wire, 128)?;
        gate.check()?;
        if Instant::now() >= wire.sock.deadline {
            return Err(OFF);
        }
        match request {
            Request::Stay { step } if step == expected => {
                write_msg(&mut wire, &Reply::Present { step }, 128)?;
            }
            Request::Mark { slot }
                if sheet.summary.mark && (slot as usize) < sheet.summary.rows.len() =>
            {
                owner.mark(usize::from(slot), wire.sock.deadline)?;
                gate.check()?;
                write_msg(&mut wire, &Reply::Marked { slot }, 128).map_err(|_| ACK_LOST)?;
                return Ok(());
            }
            _ => return Err(BAD),
        }
    }
    Err(OFF)
}

/// Make one connection on the selected private route, never a discovery,
/// retry or command. Run on a worker and discard the view on any return.
pub fn read(
    local: Ipv4Addr,
    remote: Ipv4Addr,
    pair: &Pair,
    gate: &Switch,
    display: impl FnOnce(View),
) -> Result<()> {
    read_socket(connect(local, remote, TARGET, gate)?, pair, gate, display)
}

fn read_socket(
    socket: TcpStream,
    pair: &Pair,
    gate: &Switch,
    display: impl FnOnce(View),
) -> Result<()> {
    gate.check()?;
    let mut pipe = Pipe::new(socket, gate, 7);
    let mut config = (*pair.client).clone();
    config.alpn_protocols = vec![PROTOCOL.to_vec()];
    let mut tls = ClientConnection::new(
        Arc::new(config),
        ServerName::try_from(NAME).map_err(|_| INVALID)?,
    )
    .map_err(|_| INVALID)?;
    tls.complete_io(&mut pipe).map_err(|_| INVALID)?;
    match_service(&tls, pair, PROTOCOL)?;
    let mut wire = StreamOwned::new(tls, pipe);
    let began = Instant::now();
    gate.check()?;
    write_msg(&mut wire, &Request::Open {}, 128)?;
    let sheet: Sheet = read_msg(&mut wire, MAX_SUMMARY)?;
    if !(1..=60000).contains(&sheet.valid_ms) {
        return Err(BAD);
    }
    sheet.summary.validate().map_err(|_| BAD)?;
    let until = (began + Duration::from_millis(sheet.valid_ms)).min(gate.expires());
    if Instant::now() >= until.min(wire.sock.deadline) {
        return Err(OFF);
    }
    let (sender, inbox) = mpsc::sync_channel(1);
    let choice = Choice {
        sender,
        count: sheet.summary.rows.len(),
        enabled: sheet.summary.mark,
        stop: gate.clone(),
        until,
    };
    gate.check()?;
    display(View {
        summary: sheet.summary,
        until,
        choice,
    });
    wait_for_choice(wire, gate, until, inbox)
}

fn wait_for_choice(
    mut wire: StreamOwned<ClientConnection, Pipe>,
    gate: &Switch,
    until: Instant,
    inbox: Receiver<u8>,
) -> Result<()> {
    // A pulse contains only its sequence number. Either endpoint may close
    // the scope without sharing titles, bookmarks or assistant activity.
    for step in 1..=64 {
        gate.check()?;
        let left = until.checked_duration_since(Instant::now()).ok_or(OFF)?;
        let request = match inbox.recv_timeout(left.min(Duration::from_secs(1))) {
            Ok(slot) => Request::Mark { slot },
            Err(RecvTimeoutError::Timeout) => Request::Stay { step },
            Err(RecvTimeoutError::Disconnected) => return Err(OFF),
        };
        gate.check()?;
        if Instant::now() >= until {
            return Err(OFF);
        }
        wire.sock.deadline = until.min(Instant::now() + IDLE);
        let err = if matches!(request, Request::Mark { .. }) {
            ACK_LOST
        } else {
            IO
        };
        write_msg(&mut wire, &request, 128).map_err(|_| err)?;
        let reply = read_msg(&mut wire, 128).map_err(|_| err)?;
        gate.check()?;
        if Instant::now() >= wire.sock.deadline {
            return Err(err);
        }
        match (request, reply) {
            (Request::Mark { slot }, Reply::Marked { slot: response }) if slot == response => {
                return Ok(());
            }
            (Request::Stay { step }, Reply::Present { step: response }) if step == response => {}
            _ => return Err(err),
        }
    }
    Err(OFF)
}

#[cfg(test)]
mod tests;
