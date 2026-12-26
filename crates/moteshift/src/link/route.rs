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

/// A recipient-chosen alias and fresh random ticket. This intentionally cannot
/// describe an OS window, native process or title.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WindowChoice {
    /// Random, per-offer ticket. Never a native reference.
    pub ticket: String,
    /// Short plain-text name, explicitly published for two minutes.
    pub label: String,
}

impl WindowChoice {
    /// Reject ambiguous or unmarked labels and unbounded lists.
    pub fn validate(items: &[Self]) -> bool {
        let mut ids = std::collections::BTreeSet::new();
        let mut names = std::collections::BTreeSet::new();
        (1..=3).contains(&items.len())
            && items.iter().all(|c| {
                c.ticket.len() == 32
                    && c.ticket
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                    && ids.insert(&c.ticket)
                    && crate::text::labels::alias(&c.label, 60)
                        .is_some_and(|name| names.insert(name))
            })
    }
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
    /// Choose a single previously offered window. No typed text or hotkey.
    Focus {
        /// Must identify a current entry in the recipient's list.
        ticket: String,
    },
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
    fn permits(self, command: &Command, choices: &[WindowChoice]) -> bool {
        if !choices.is_empty() {
            return !self.text
                && !self.pages
                && WindowChoice::validate(choices)
                && match command {
                    Command::Select {} => true,
                    Command::Focus { ticket } => choices.iter().any(|t| &t.ticket == ticket),
                    _ => false,
                };
        }
        match command {
            Command::Focus { .. } => false,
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
    /// Accepted a one-shot window selection, no proof of OS activation.
    Reserved,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    choices: Vec<WindowChoice>,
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
    pub(super) status: Receipt,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    window_ms: Option<u64>,
}

/// Local only. Every copy shares the same monotonic sender counter.
#[derive(Clone)]
pub struct Sender {
    drafts_only: bool,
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
    choices: Vec<WindowChoice>,
}
impl Selection {
    /// Only aliases and unrelated tickets supplied by this receiver.
    pub fn choices(&self) -> &[WindowChoice] {
        &self.choices
    }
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
        self.check_scope(&command)?;
        if let Some(s) = selected {
            if !s.switch.same(stop)
                || !s.grants.permits(&command, &s.choices)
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
            Command::Page { .. } | Command::Focus { .. } => 1500,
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
    fn check_scope(&self, op: &Command) -> Result<()> {
        if self.drafts_only && !matches!(op, Command::Draft { .. } | Command::Select {}) {
            return Err(INVALID);
        }
        Ok(())
    }
    pub(super) fn only_drafts(mut self) -> Self {
        self.drafts_only = true;
        self
    }
    /// Each local control session has its own sender identity.
    pub fn new() -> Result<Self> {
        Ok(Self {
            drafts_only: false,
            origin: local_ref()?,
            seq: Arc::new(AtomicU64::new(0)),
        })
    }
    pub(super) fn accepts_pickup(&self, hello: &Hello) -> bool {
        self.drafts_only && hello.grants.text && !hello.grants.pages && hello.choices.is_empty()
    }
    pub(super) fn verify_selection(&self, peer: &str, hello: &Hello, s: &Selection) -> Result<()> {
        s.switch.check()?;
        if hello.version != VERSION
            || hello.challenge == 0
            || s.peer != peer
            || s.epoch != hello.epoch
            || s.origin != self.origin
            || s.grants != hello.grants
            || s.choices != hello.choices
            || s.expires <= Instant::now()
        {
            return Err("对方授权已变化，请重新选择目标");
        }
        Ok(())
    }
    pub(super) fn frame(&self, peer: &str, hello: &Hello, order: Order) -> Result<Packet> {
        order.stop.check()?;
        self.check_scope(&order.command)?;
        if self.drafts_only && (!hello.grants.text || !hello.choices.is_empty()) {
            return Err("对方未开放草稿接收");
        }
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
            || !hello.grants.permits(&command, &hello.choices)
        {
            return Err("对方未开放这项功能");
        }
        if !matches!(command, Command::Select {}) {
            self.verify_selection(peer, hello, &selected.ok_or(INVALID)?)?;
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
            return Err(super::DECLINED);
        }
        if !matches!(
            (p.command, r.status),
            (Command::Select {}, Receipt::Ready)
                | (Command::Draft { .. }, Receipt::Stored)
                | (Command::Page { .. }, Receipt::Moved)
                | (Command::Focus { .. }, Receipt::Reserved)
        ) {
            return Err(UNKNOWN);
        }
        let expires = if hello.choices.is_empty() {
            if r.window_ms.is_some() {
                return Err(UNKNOWN);
            }
            Instant::now() + Duration::from_secs(90)
        } else {
            let ttl = r.window_ms.ok_or(UNKNOWN)?.min(90000);
            // The sender read the hello before the receiver sampled this TTL.
            // Never extend the receiver's permission by adding network time.
            let until = hello.issued + Duration::from_millis(ttl);
            if r.status == Receipt::Ready && until <= Instant::now() {
                return Err(OFF);
            }
            until
        };
        Ok(Acknowledgement {
            receipt: r.status,
            selected: Selection {
                switch: stop.clone(),
                epoch: r.epoch,
                origin: self.origin,
                peer,
                expires: stop.expires().min(expires),
                grants: hello.grants,
                choices: hello.choices,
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
    choices: Vec<WindowChoice>,
    window_spent: bool,
}
impl Receiver {
    /// New explicit receiving window, one sender at a time.
    pub fn new(grants: Grants) -> Result<Self> {
        Self::build(grants, Vec::new())
    }
    /// A one-use grant cannot also receive text or navigation.
    pub fn windows(choices: Vec<WindowChoice>) -> Result<Self> {
        Self::build(Grants::default(), choices)
    }
    fn build(grants: Grants, choices: Vec<WindowChoice>) -> Result<Self> {
        if !grants.permits(&Command::Select {}, &choices) {
            return Err("请至少选择一项接收许可");
        }
        Ok(Self {
            epoch: local_ref()?,
            origin: None,
            retired: Default::default(),
            last: 0,
            grants,
            choices,
            window_spent: false,
        })
    }
    pub(super) fn drafts_only(&self) -> bool {
        self.grants.text && !self.grants.pages && self.choices.is_empty()
    }
    /// A window decision permanently consumes its grant, even on refusal.
    pub fn spent(&self) -> bool {
        self.window_spent
    }
    pub(super) fn hello(&self) -> Result<Hello> {
        if self.window_spent {
            return Err(OFF);
        }
        Ok(Hello {
            issued: Instant::now(),
            version: VERSION,
            epoch: self.epoch,
            challenge: local_ref()?,
            grants: self.grants,
            choices: self.choices.clone(),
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
            Command::Page { .. } | Command::Focus { .. } => 1500,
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
            || self.window_spent
            || h.choices != self.choices
            || !self.grants.permits(&p.command, &self.choices)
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
        // Even if processing or the reply later fails, there is no second
        // chance to change the window under the same receiving approval.
        if matches!(p.command, Command::Focus { .. }) {
            self.window_spent = true;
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
            window_ms: (!self.choices.is_empty()).then(|| {
                stop.expires()
                    .saturating_duration_since(Instant::now())
                    .as_millis()
                    .min(120000) as u64
            }),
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
    /// No action or draft contents are exposed before foreground admission.
    pub(super) fn text_step(&self, expected: Receipt) -> bool {
        matches!(
            (&self.command, expected),
            (Command::Select {}, Receipt::Ready) | (Command::Draft { .. }, Receipt::Stored)
        )
    }
    /// Remaining conservative time budget for foreground acknowledgement.
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }
    /// Apply a command exactly once if the receiving window is still authorized.
    /// Return false in the closure without performing an action if focus changed.
    pub fn apply(self, current: &Switch, apply: impl FnOnce(Command) -> bool) -> bool {
        self.apply_if(current, || true, apply)
    }

    /// Run one final foreground check without exposing the command. A slow
    /// check cannot renew the lease. Recheck cancellation and the original
    /// deadline immediately before handing off, even if the check succeeded.
    pub fn apply_if(
        self,
        current: &Switch,
        foreground: impl FnOnce() -> bool,
        apply: impl FnOnce(Command) -> bool,
    ) -> bool {
        if !self.stop.same(current)
            || self.stop.check().is_err()
            || Instant::now() >= self.deadline
            || !foreground()
            || self.stop.check().is_err()
            || Instant::now() >= self.deadline
            || !self.active.swap(false, Ordering::AcqRel)
        {
            let _ = self.reply.try_send(Receipt::Refused);
            return false;
        }
        let actual = match &self.command {
            Command::Select {} => Receipt::Ready,
            Command::Focus { .. } => Receipt::Reserved,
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
