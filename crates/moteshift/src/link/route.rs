use super::{INVALID, OFF, Switch, UNKNOWN, VERSION};
use crate::storage::{Result, local_ref};
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// Fresh receiving grants for the foreground session, never persisted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grants {
    /// Isolated text inbox only. Never inject keystrokes or paste automatically.
    pub text: bool,
    /// Move by one page in MoteShift only. No system-wide key events.
    pub pages: bool,
}

/// The only navigation operations accepted from another computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Move forward by one screen.
    Next,
    /// Move back by one screen.
    Previous,
}

/// A semantic action. No raw keyboard events, command lines or host approvals.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Negotiate connection and explicit receiving permissions.
    Select {},
    /// Place a single message in an isolated inbox.
    Draft {
        /// Plain, user-reviewed content.
        text: String,
    },
    /// One button release, translated by the receiver.
    Page {
        /// Next or previous screen.
        direction: Direction,
    },
}

impl Grants {
    pub(super) fn permits(self, command: &Command) -> bool {
        match command {
            Command::Select {} => self.text || self.pages,
            Command::Draft { text } => {
                self.text
                    && !text.trim().is_empty()
                    && text.len() <= 16384
                    && text
                        .chars()
                        .all(|c| !c.is_control() || matches!(c, '\n' | '\t' | '\r'))
            }
            Command::Page { .. } => self.pages,
        }
    }
}

/// One authenticated observation. It never claims that text reached another app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Receipt {
    /// Receiver was present and granted at least one operation.
    Ready,
    /// The isolated receiver inbox accepted the text.
    Stored,
    /// The receiving foreground view accepted the page request.
    Moved,
    /// No permission or no appropriate foreground surface.
    Refused,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Hello {
    #[serde(skip, default = "Instant::now")]
    issued: Instant,
    version: u8,
    epoch: u64,
    challenge: u64,
    grants: Grants,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Packet {
    budget_ms: u64,
    version: u8,
    epoch: u64,
    challenge: u64,
    origin: u64,
    serial: u64,
    command: Command,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Reply {
    epoch: u64,
    challenge: u64,
    origin: u64,
    serial: u64,
    status: Receipt,
}

/// Local only. Every copy shares the same monotonic sender counter.
#[derive(Clone)]
pub struct Sender {
    origin: u64,
    seq: Arc<AtomicU64>,
}

/// A target is usable only after the other endpoint acknowledges selection.
#[derive(Clone)]
pub struct Selection {
    pub(super) switch: Switch,
    epoch: u64,
    origin: u64,
    peer: String,
    expires: Instant,
    grants: Grants,
}
impl Selection {
    /// Receiver's current capability display.
    pub fn grants(&self) -> Grants {
        self.grants
    }
    /// Requires new user selection after expiry. Never fall back to the local host.
    pub fn expires(&self) -> Instant {
        self.expires
    }
}

/// A response from the selected endpoint.
pub struct Acknowledgement {
    /// Verified disposition of this operation.
    pub receipt: Receipt,
    /// The same target, with an updated short validity window.
    pub selected: Selection,
}

pub(super) struct Order {
    pub(super) stop: Switch,
    pub(super) deadline: Instant,
    serial: u64,
    selected: Option<Selection>,
    command: Command,
    origin: u64,
}

impl Sender {
    pub(super) fn plan(
        &self,
        stop: &Switch,
        selected: Option<&Selection>,
        command: Command,
    ) -> Result<Order> {
        stop.check()?;
        if let Some(s) = selected {
            if !s.switch.same(stop)
                || !s.grants.permits(&command)
                || s.expires <= Instant::now()
                || s.origin != self.origin
                || matches!(command, Command::Select {})
            {
                return Err(INVALID);
            }
        } else if !matches!(command, Command::Select {}) {
            return Err(INVALID);
        }
        let serial = self
            .seq
            .try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_add(1))
            .map_err(|_| OFF)?
            + 1;
        let ttl = match command {
            Command::Page { .. } => 1500,
            Command::Draft { .. } => 7000,
            _ => 9000,
        };
        let mut deadline = stop
            .expires()
            .min(Instant::now() + Duration::from_millis(ttl));
        if let Some(s) = selected {
            deadline = deadline.min(s.expires);
        }
        Ok(Order {
            stop: stop.clone(),
            deadline,
            serial,
            selected: selected.cloned(),
            command,
            origin: self.origin,
        })
    }
    /// Each local control session has its own sender identity.
    pub fn new() -> Result<Self> {
        Ok(Self {
            origin: local_ref()?,
            seq: Arc::new(AtomicU64::new(0)),
        })
    }
    pub(super) fn frame(&self, peer: &str, hello: &Hello, order: Order) -> Result<Packet> {
        order.stop.check()?;
        if order.deadline <= Instant::now()
            || order.origin != self.origin
            || self.seq.load(Ordering::Acquire) != order.serial
        {
            return Err(OFF);
        }
        let Order {
            selected,
            command,
            serial,
            ..
        } = order;
        if hello.version != VERSION
            || hello.epoch == 0
            || hello.challenge == 0
            || !hello.grants.permits(&command)
        {
            return Err("对方未开放这项功能");
        }
        if !matches!(command, Command::Select {}) {
            let s = selected.ok_or(INVALID)?;
            if s.peer != peer
                || s.epoch != hello.epoch
                || s.origin != self.origin
                || s.grants != hello.grants
                || s.expires <= Instant::now()
            {
                return Err("对方授权已变化，请重新选择目标");
            }
        } else if selected.is_some() {
            return Err(INVALID);
        }
        let budget_ms = order
            .deadline
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        if budget_ms == 0 {
            return Err(OFF);
        }
        Ok(Packet {
            budget_ms,
            version: VERSION,
            epoch: hello.epoch,
            challenge: hello.challenge,
            origin: self.origin,
            serial,
            command,
        })
    }
    pub(super) fn confirm(
        &self,
        peer: String,
        hello: Hello,
        p: Packet,
        r: Reply,
        stop: &Switch,
    ) -> Result<Acknowledgement> {
        if stop.check().is_err() || self.seq.load(Ordering::Acquire) != p.serial {
            return Err(UNKNOWN);
        }
        if (r.epoch, r.challenge, r.origin, r.serial)
            != (p.epoch, p.challenge, self.origin, p.serial)
        {
            return Err(UNKNOWN);
        }
        if r.status == Receipt::Refused {
            return Err("对方已拒绝，未自动改投");
        }
        if !matches!(
            (p.command, r.status),
            (Command::Select {}, Receipt::Ready)
                | (Command::Draft { .. }, Receipt::Stored)
                | (Command::Page { .. }, Receipt::Moved)
        ) {
            return Err(UNKNOWN);
        }
        Ok(Acknowledgement {
            receipt: r.status,
            selected: Selection {
                switch: stop.clone(),
                epoch: r.epoch,
                origin: self.origin,
                peer,
                expires: stop.expires().min(Instant::now() + Duration::from_secs(90)),
                grants: hello.grants,
            },
        })
    }
}

/// Incoming requests are serialized on one authenticated listener. Reopening
/// or regranting changes the epoch and discards all selection state.
pub struct Receiver {
    epoch: u64,
    origin: Option<u64>,
    retired: std::collections::BTreeSet<u64>,
    last: u64,
    grants: Grants,
}
impl Receiver {
    /// New explicit receiving window, one sender at a time.
    pub fn new(grants: Grants) -> Result<Self> {
        if !grants.permits(&Command::Select {}) {
            return Err("请至少选择一项接收许可");
        }
        Ok(Self {
            epoch: local_ref()?,
            origin: None,
            retired: Default::default(),
            last: 0,
            grants,
        })
    }
    pub(super) fn hello(&self) -> Result<Hello> {
        Ok(Hello {
            issued: Instant::now(),
            version: VERSION,
            epoch: self.epoch,
            challenge: local_ref()?,
            grants: self.grants,
        })
    }
    pub(super) fn accept(
        &mut self,
        h: &Hello,
        p: Packet,
        stop: &Switch,
        transport_until: Instant,
        deliver: impl FnOnce(Incoming),
    ) -> Result<Reply> {
        let selecting = matches!(p.command, Command::Select {});
        let different = self.origin != Some(p.origin);
        let max = match &p.command {
            Command::Page { .. } => 1500,
            Command::Draft { .. } => 7000,
            _ => 9000,
        };
        if p.budget_ms == 0
            || p.budget_ms > max
            || p.version != VERSION
            || p.epoch != self.epoch
            || p.challenge != h.challenge
            || p.origin == 0
            || p.serial == 0
            || (!different && p.serial <= self.last)
            || different
                && (!selecting || self.retired.contains(&p.origin) || self.retired.len() >= 128)
            || !self.grants.permits(&p.command)
        {
            return Err(INVALID);
        }
        stop.check()?;
        let active = Arc::new(AtomicBool::new(true));
        let (tx, rx) = mpsc::sync_channel(1);
        // The receiving host issued the challenge before the sender computed
        // its remaining budget. Start counting at that earlier local time.
        let deadline = transport_until
            .min(h.issued + Duration::from_millis(p.budget_ms))
            .min(stop.expires())
            .min(Instant::now() + Duration::from_millis(1250));
        if deadline <= Instant::now() {
            return Err(OFF);
        }
        let incoming = Incoming {
            stop: stop.clone(),
            command: p.command,
            active: active.clone(),
            deadline,
            reply: tx,
        };
        // Consume the serial even if the UI closes while processing.
        if !different {
            self.last = p.serial;
        }
        deliver(incoming);
        let result = rx.recv_timeout(deadline.saturating_duration_since(Instant::now()));
        active.store(false, Ordering::Release);
        stop.check()?;
        let status = result.map_err(|_| UNKNOWN)?;
        if selecting && status == Receipt::Ready {
            if different && let Some(old) = self.origin {
                self.retired.insert(old);
            }
            self.origin = Some(p.origin);
            self.last = p.serial;
        }
        Ok(Reply {
            epoch: p.epoch,
            challenge: p.challenge,
            origin: p.origin,
            serial: p.serial,
            status,
        })
    }
}

/// A single, expiring, foreground-only delivery. Resolve on the UI thread.
pub struct Incoming {
    stop: Switch,
    command: Command,
    active: Arc<AtomicBool>,
    deadline: Instant,
    reply: mpsc::SyncSender<Receipt>,
}
impl Incoming {
    /// Report only an allowed step direction before asking a foreground view
    /// to confirm readiness. Never expose pending text through this method.
    pub fn direction(&self) -> Option<Direction> {
        if let Command::Page { direction } = self.command {
            Some(direction)
        } else {
            None
        }
    }
    /// Remaining conservative time budget for foreground acknowledgement.
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
    /// Apply a command exactly once if the receiving window is still authorized.
    /// Return false in the closure without performing an action if focus changed.
    pub fn apply(self, current: &Switch, apply: impl FnOnce(Command) -> bool) -> bool {
        if !self.stop.same(current)
            || self.stop.check().is_err()
            || Instant::now() >= self.deadline
            || !self.active.swap(false, Ordering::AcqRel)
        {
            let _ = self.reply.try_send(Receipt::Refused);
            return false;
        }
        let actual = match &self.command {
            Command::Select {} => Receipt::Ready,
            Command::Draft { .. } => Receipt::Stored,
            Command::Page { .. } => Receipt::Moved,
        };
        let ok = apply(self.command);
        let _ = self
            .reply
            .try_send(if ok { actual } else { Receipt::Refused });
        ok
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_delayed_or_extended_page_budget_cannot_trigger_navigation() -> Result<()> {
        let mut r = Receiver::new(Grants {
            text: false,
            pages: true,
        })?;
        r.origin = Some(4);
        let mut hello = r.hello()?;
        hello.issued = Instant::now() - Duration::from_secs(2);
        let stop = Switch::window(Duration::from_secs(10));
        for budget_ms in [0, 600, 1500, 9999] {
            let packet = Packet {
                version: VERSION,
                epoch: hello.epoch,
                origin: 4,
                serial: 7,
                challenge: hello.challenge,
                command: Command::Page {
                    direction: Direction::Next,
                },
                budget_ms,
            };
            let mut delivered = false;
            assert!(
                r.accept(&hello, packet, &stop, stop.expires(), |_| delivered = true)
                    .is_err()
            );
            assert!(!delivered);
        }
        Ok(())
    }
}
