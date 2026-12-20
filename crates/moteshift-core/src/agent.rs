//! Session fences survive reconnects. Individual control requests do not.

mod mark;
pub use mark::MarkPermit;
use std::collections::{BTreeMap, BTreeSet};

/// Opaque local references. The connection epoch is deliberately not part of this key.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[cfg_attr(test, derive(Hash))]
pub struct Conversation {
    /// Paired machine, not its display name.
    pub device: u64,
    /// Stable host instance.
    pub host: u64,
    /// Conversation within that instance.
    pub session: u64,
}

impl Conversation {
    fn known(self) -> bool {
        self.device != 0 && self.host != 0 && self.session != 0
    }
}

/// Distinguish ordinary questions from requests that require host review.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RequestKind {
    /// Non-privileged question with verified choices.
    Question,
    /// Includes questions whose options would grant permission.
    Authorization,
    /// A turn-bound control request, never a question to answer.
    Turn,
}

/// Snapshot to compare with the still-pending host request at execution.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    /// Durable identity.
    pub target: Conversation,
    /// Ephemeral connection generation.
    pub epoch: u64,
    /// Current turn.
    pub turn: u64,
    /// Host request ID.
    pub id: u64,
    /// Increments on edits, including reordering choices.
    pub revision: u64,
    /// Semantic risk classification.
    pub kind: RequestKind,
    /// Exclusive local deadline based on a monotonic clock.
    pub expires_ms: u64,
}

impl Request {
    fn valid(self, now_ms: u64) -> bool {
        self.target.known()
            && self.epoch != 0
            && self.turn != 0
            && self.id != 0
            && self.revision != 0
            && now_ms < self.expires_ms
    }

    /// Compare at the point of effect. If the host cannot do so, hand off.
    pub fn can_answer(self, live: Self, now_ms: u64) -> bool {
        self.valid(now_ms) && self == live && self.kind == RequestKind::Question
    }
}

/// How the host protects a stop when it executes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Control {
    /// The host checks the turn as it applies the stop.
    TurnChecked,
    /// A single serialized writer keeps the turn stable through execution.
    Exclusive,
    /// The original ID is checked at admission, then a later operation
    /// may target a different turn. This is insufficient even on one host.
    AdmissionOnly,
    /// Other clients may advance the session. Hand off to the host.
    SharedSession,
}

/// Executed at the receiving boundary, never as a preflight for a later blind stop.
pub fn stop(sent: Request, live: Request, capability: Control, now_ms: u64) -> Option<u64> {
    (sent.kind == RequestKind::Turn
        && matches!(capability, Control::TurnChecked | Control::Exclusive)
        && sent.valid(now_ms)
        && sent == live)
        .then_some(sent.turn)
}

/// Read-only navigation. A stale or ambiguous reference cannot be used to reply.
pub fn oldest(pending: &[(u64, Request)], now_ms: u64) -> Option<Request> {
    pending
        .iter()
        .filter(|(since, r)| *since <= now_ms && r.valid(now_ms))
        .min_by_key(|(since, r)| (*since, r.target, r.id))
        .map(|(_, r)| *r)
}

/// Requested delivery semantics. None is a local draft.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Intent {
    /// Start an idle turn.
    Start,
    /// Explicitly queue for a later turn.
    Queue,
    /// Explicitly direct the current turn.
    Steer,
    /// A separately approved setting for one session, never a prompt.
    Configure,
    /// Stop just the specified active turn on a turn-aware host.
    Interrupt,
}

/// Identifies a single operation independently of the current connection.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[cfg_attr(test, derive(Hash))]
pub struct Operation {
    /// Original destination.
    pub target: Conversation,
    /// Monotonic operation number within the journal.
    pub serial: u64,
}

/// Evidence must be verified by the host adapter and refer to the original operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(test, derive(Hash))]
pub enum Evidence {
    /// Includes empty lists, ambiguous errors and interrupted recovery.
    Unknown,
    /// Receipt alone is not completion.
    Queued,
    /// Positive evidence of non-receipt.
    NotReceived,
    /// Observed completion or final failure, with no future queued effect.
    Terminal,
}

/// Minimal pending journal. It never stores payloads or credentials.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
#[cfg_attr(test, derive(Hash))]
pub struct Journal {
    high_water: u64,
    pending: BTreeMap<Operation, Evidence>,
}

impl Journal {
    /// Import a complete trusted snapshot. Never treat unreadable state as empty.
    pub fn restore(high_water: u64, entries: &[(Operation, Evidence)]) -> Option<Self> {
        if entries.len() > 64 {
            return None;
        }
        let mut state = Self {
            high_water,
            ..Self::default()
        };
        let mut serials = BTreeSet::new();
        for &(op, status) in entries {
            if !op.target.known()
                || op.serial == 0
                || op.serial > high_water
                || !serials.insert(op.serial)
                || !matches!(status, Evidence::Unknown | Evidence::Queued)
            {
                return None;
            }
            state.pending.insert(op, status);
        }
        Some(state)
    }

    /// Snapshot for a durable store, including the high-water mark after settlement.
    pub fn snapshot(&self) -> (u64, Vec<(Operation, Evidence)>) {
        (
            self.high_water,
            self.pending.iter().map(|(&op, &s)| (op, s)).collect(),
        )
    }

    /// Any pending action fences the entire original conversation.
    pub fn blocked(&self, target: Conversation) -> bool {
        !target.known() || self.pending.keys().any(|op| op.target == target)
    }

    /// Number of distinct conversations requiring reconciliation.
    pub fn blocked_count(&self) -> usize {
        self.pending
            .keys()
            .map(|op| op.target)
            .collect::<BTreeSet<_>>()
            .len()
    }

    /// A query with a wake-up side effect is never a recovery read.
    pub fn can_inspect(&self, target: Conversation, may_wake: bool) -> bool {
        target.known() && !may_wake
    }

    /// Record before delivery. Return no permission if the write fails, the host is
    /// incompatible, intent is absent, or prior work is unresolved. The caller
    /// supplies synchronous durable acknowledgement and serializes all writers.
    pub fn reserve(
        &mut self,
        target: Conversation,
        busy: bool,
        intent: Option<Intent>,
        supported: &[Intent],
        persist: impl FnOnce(&Self) -> bool,
    ) -> Option<Operation> {
        let wanted = intent?;
        if self.blocked(target)
            || self.pending.len() >= 64
            || !supported.contains(&wanted)
            || !matches!(
                (busy, wanted),
                (false, Intent::Start)
                    | (true, Intent::Queue | Intent::Steer | Intent::Interrupt)
                    | (_, Intent::Configure)
            )
        {
            return None;
        }
        let serial = self.high_water.checked_add(1)?;
        let op = Operation { target, serial };
        let mut next = self.clone();
        next.high_water = serial;
        next.pending.insert(op, Evidence::Unknown);
        if !persist(&next) {
            return None;
        }
        *self = next;
        Some(op)
    }

    /// Apply evidence to exactly one pending operation. Unknowns and failed
    /// durable writes never lift the fence. Returns true after durable change.
    pub fn observe(
        &mut self,
        op: Operation,
        evidence: Evidence,
        persist: impl FnOnce(&Self) -> bool,
    ) -> bool {
        let Some(previous) = self.pending.get(&op) else {
            return false;
        };
        if evidence == Evidence::Unknown || *previous == evidence {
            return false;
        }
        let mut next = self.clone();
        match evidence {
            Evidence::Unknown => return false,
            Evidence::Queued => {
                next.pending.insert(op, evidence);
            }
            Evidence::NotReceived if *previous == Evidence::Queued => return false,
            Evidence::Terminal | Evidence::NotReceived => {
                next.pending.remove(&op);
            }
        }
        if !persist(&next) {
            if evidence == Evidence::Queued {
                // A failed flush must not erase evidence of receipt. A missing
                // durable receipt remains fenced as Unknown on the next boot.
                self.pending.insert(op, Evidence::Queued);
            }
            return false;
        }
        *self = next;
        true
    }
}
