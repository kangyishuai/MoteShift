//! A bounded set of drafts. No OS focus lookups, timers, clipboard or storage.
//! Changes to a recipient or privacy scope seal the old batch even on an ABA switch.

pub mod outbox;
pub mod receipts;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

// Tickets never cross processes. The adapter must discard its pending map on exit.
static NEXT_BATCH: AtomicU64 = AtomicU64::new(1);

/// Immutable binding, including changes inside a single window.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(test, derive(Hash))]
pub struct Target {
    /// Paired machine.
    pub machine: u64,
    /// Application instance.
    pub app: u64,
    /// Window or tab.
    pub window: u64,
    /// Editable control.
    pub field: u64,
    /// Selection revision.
    pub selection: u64,
    /// Edit revision.
    pub edit: u64,
    /// Optional assistant instance and conversation.
    pub assistant: Option<(u64, u64)>,
    /// Processing workflow revision.
    pub workflow: u64,
    /// Monotonic local privacy grant revision. Never reuse a revoked grant.
    pub privacy: u64,
}

impl Target {
    fn known(self) -> bool {
        [
            self.machine,
            self.app,
            self.window,
            self.field,
            self.selection,
            self.edit,
            self.workflow,
            self.privacy,
        ]
        .into_iter()
        .all(|n| n != 0)
            && self
                .assistant
                .is_none_or(|(host, session)| host != 0 && session != 0)
    }
}

/// Creating a continuous draft requires explicit intent.
#[derive(Default, Debug, Copy, Clone, Eq, PartialEq)]
pub enum Mode {
    /// One segment per batch.
    #[default]
    Single,
    /// Remain in this batch until finished or the context changes.
    Continuous,
}

/// Stable within a Book, never recycled after removal.
#[derive(Debug, Copy, Clone, Eq, PartialEq, Ord, PartialOrd)]
#[cfg_attr(test, derive(Hash))]
pub struct BatchId(u64);

/// A callback is valid only for this exact segment, revision and attempt.
#[derive(Debug, Copy, Clone, Eq, PartialEq)]
#[cfg_attr(test, derive(Hash))]
pub struct Ticket {
    batch: BatchId,
    index: usize,
    revision: u32,
    attempt: u32,
}

impl Ticket {
    /// Batch captured at recording start.
    pub fn batch(self) -> BatchId {
        self.batch
    }
}

#[cfg_attr(test, derive(Clone, Eq, PartialEq, Hash))]
enum State {
    Pending,
    Failed,
    Ready(String),
    Omitted,
}

#[cfg_attr(test, derive(Clone, Eq, PartialEq, Hash))]
struct Segment {
    ticket: Ticket,
    state: State,
    previous: Option<String>,
}

#[cfg_attr(test, derive(Clone, Eq, PartialEq, Hash))]
struct Batch {
    bound: Target,
    segments: Vec<Segment>,
    sealed: bool,
    finished: bool,
    consumed: bool,
}

/// Writer capabilities verified by the adapter. Only a pre-authorized ordinary
/// local control supporting an atomic target check may claim Conditional.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Writer {
    /// Bind the target and validate revisions as part of insertion.
    Conditional,
    /// Keyboard simulation cannot supply that guarantee.
    Paste,
}

/// Result of one conditional write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WriteResult {
    /// The guard rejected the write before applying it.
    Refused,
    /// The adapter observed the write.
    Applied,
    /// The request may have applied. Do not retry.
    Unknown,
}

/// In-memory M0 limit of 16 batches, 32 segments per batch, 16 KiB per result.
/// On saturation the caller must resolve or discard a draft, never silently evict.
#[derive(Default)]
#[cfg_attr(test, derive(Clone, Eq, PartialEq, Hash))]
pub struct Book {
    retired_grant: u64,
    open: Option<BatchId>,
    batches: BTreeMap<BatchId, Batch>,
}

impl Batch {
    fn available(&self) -> bool {
        self.finished && !self.consumed && !self.sealed
    }
    fn ordered(segments: &[Segment]) -> Option<Vec<&str>> {
        let words = segments
            .iter()
            .filter(|s| !matches!(s.state, State::Omitted))
            .map(|s| match &s.state {
                State::Ready(body) => Some(body.as_str()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()?;
        (!words.is_empty()).then_some(words)
    }
}

impl Book {
    const BATCH_LIMIT: usize = 32;

    /// Remaining starts in the current continuous batch. Omitted positions
    /// are never reused. None means there is no open batch.
    pub fn open_remaining(&self) -> Option<usize> {
        self.batches
            .get(&self.open?)
            .map(|b| Self::BATCH_LIMIT.saturating_sub(b.segments.len()))
    }

    /// End collection across any change of context, including permission revision.
    pub fn focus(&mut self, target: Target) {
        for (id, batch) in &mut self.batches {
            if batch.bound != target {
                batch.sealed = true;
                if Some(*id) == self.open {
                    self.open = None;
                }
            }
        }
    }

    /// Capture the recipient before recognition. Returns None on missing
    /// identity, overflow or exhaustion of the explicit memory budget.
    pub fn begin(&mut self, target: Target, mode: Mode) -> Option<Ticket> {
        self.focus(target);
        if !target.known() || target.privacy <= self.retired_grant {
            return None;
        }
        if mode == Mode::Single {
            self.finish();
        }
        let id = if let Some(id) = self.open {
            id
        } else {
            if self.batches.len() >= 16 {
                return None;
            }
            let id = BatchId(
                NEXT_BATCH
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
                    .ok()?,
            );
            self.batches.insert(
                id,
                Batch {
                    bound: target,
                    segments: Vec::new(),
                    sealed: false,
                    finished: mode == Mode::Single,
                    consumed: false,
                },
            );
            if mode == Mode::Continuous {
                self.open = Some(id);
            }
            id
        };
        let batch = self.batches.get_mut(&id)?;
        if batch.segments.len() >= Self::BATCH_LIMIT {
            return None;
        }
        let ticket = Ticket {
            batch: id,
            index: batch.segments.len(),
            revision: 1,
            attempt: 1,
        };
        batch.segments.push(Segment {
            ticket,
            state: State::Pending,
            previous: None,
        });
        Some(ticket)
    }

    /// Close a continuous batch. A gap still prevents delivery.
    pub fn finish(&mut self) {
        if let Some(id) = self.open.take()
            && let Some(batch) = self.batches.get_mut(&id)
        {
            batch.finished = true;
        }
    }

    fn current(&mut self, ticket: Ticket) -> Option<&mut Segment> {
        let batch = self.batches.get_mut(&ticket.batch)?;
        if batch.consumed {
            return None;
        }
        batch
            .segments
            .get_mut(ticket.index)
            .filter(|s| s.ticket == ticket && !matches!(s.state, State::Omitted))
    }

    /// User explicitly removed a segment. Keep its index reserved forever;
    /// a late callback cannot fill the gap or mutate an adjacent take.
    pub fn omit(&mut self, ticket: Ticket) -> bool {
        let Some(s) = self.current(ticket) else {
            return false;
        };
        s.previous = None;
        s.state = State::Omitted;
        true
    }

    /// Forget one result in an already consumed batch after a local
    /// removal. This cannot reopen the batch or allow another delivery.
    pub fn forget_consumed(&mut self, ticket: Ticket) -> bool {
        let Some(batch) = self.batches.get_mut(&ticket.batch).filter(|b| b.consumed) else {
            return false;
        };
        let Some(row) = batch
            .segments
            .get_mut(ticket.index)
            .filter(|row| row.ticket == ticket && matches!(row.state, State::Ready(_)))
        else {
            return false;
        };
        row.previous = None;
        row.state = State::Omitted;
        true
    }

    /// Ignore old, failed, completed or superseded attempts. Oversize results
    /// are explicit failures, not truncated input.
    pub fn complete(&mut self, ticket: Ticket, text: &str) -> bool {
        let Some(segment) = self.current(ticket) else {
            return false;
        };
        if !matches!(segment.state, State::Pending) {
            return false;
        }
        if text.is_empty() || text.len() > 16 * 1024 {
            segment.state = State::Failed;
            return false;
        }
        segment.state = State::Ready(text.to_owned());
        true
    }

    /// Mark a still-pending attempt as failed.
    pub fn fail(&mut self, ticket: Ticket) -> bool {
        let Some(segment) = self.current(ticket) else {
            return false;
        };
        if !matches!(segment.state, State::Pending) {
            return false;
        }
        segment.state = State::Failed;
        true
    }

    /// Retry only this failed segment. The original recording order is retained.
    pub fn retry(&mut self, ticket: Ticket) -> Option<Ticket> {
        let s = self.current(ticket)?;
        if !matches!(s.state, State::Failed) {
            return None;
        }
        s.ticket.attempt = s.ticket.attempt.checked_add(1)?;
        s.state = State::Pending;
        Some(s.ticket)
    }

    /// Replace one segment, invalidating all callbacks from the previous take.
    pub fn rerecord(&mut self, ticket: Ticket) -> Option<Ticket> {
        let s = self.current(ticket)?;
        s.ticket.revision = s.ticket.revision.checked_add(1)?;
        s.ticket.attempt = 1;
        if let State::Ready(old) = std::mem::replace(&mut s.state, State::Pending) {
            s.previous = Some(old);
        }
        Some(s.ticket)
    }

    /// Undo one take, retiring even an in-flight callback for the new wording.
    pub fn undo_take(&mut self, ticket: Ticket) -> Option<Ticket> {
        let segment = self.current(ticket)?;
        let revision = segment.ticket.revision.checked_add(1)?;
        let old = segment.previous.take()?;
        segment.ticket.revision = revision;
        segment.ticket.attempt = 1;
        segment.state = State::Ready(old);
        Some(segment.ticket)
    }

    /// Recheck the workflow grant immediately before handing text to another stage.
    pub fn can_process(&self, ticket: Ticket, authorized: Target) -> bool {
        self.batches.get(&ticket.batch).is_some_and(|b| {
            !b.consumed
                && b.bound == authorized
                && b.segments
                    .get(ticket.index)
                    .is_some_and(|s| s.ticket == ticket && matches!(s.state, State::Ready(_)))
        })
    }

    /// A Book belongs to one grant lineage. Revocation also retires older
    /// revisions of that grant so a stale recording start cannot reopen it.
    pub fn revoke(&mut self, privacy: u64) {
        self.retired_grant = self.retired_grant.max(privacy);
        self.batches
            .retain(|_, b| b.bound.privacy > self.retired_grant);
        if self.open.is_some_and(|id| !self.batches.contains_key(&id)) {
            self.open = None;
        }
    }

    /// User discarded this batch. Outstanding callbacks cannot recreate it.
    pub fn discard(&mut self, id: BatchId) -> bool {
        if self.open == Some(id) {
            self.open = None;
        }
        self.batches.remove(&id).is_some()
    }

    /// Whether this exact batch still exists, including sealed drafts.
    pub fn contains(&self, id: BatchId) -> bool {
        self.batches.contains_key(&id)
    }

    /// Inspect one retained segment in its original scope, including a sealed draft.
    pub fn preview(&self, ticket: Ticket) -> Option<&str> {
        let s = self
            .batches
            .get(&ticket.batch)?
            .segments
            .get(ticket.index)?;
        match &s.state {
            State::Ready(text) if s.ticket == ticket => Some(text),
            _ => None,
        }
    }

    /// Only a finished and complete unconsumed batch can become a write candidate.
    pub fn ready(&self, id: BatchId) -> Option<Vec<&str>> {
        let batch = self.batches.get(&id)?;
        if !batch.available() {
            return None;
        }
        Batch::ordered(&batch.segments)
    }

    /// Apply inside a conditional adapter, never using a preceding focus check as
    /// permission. Before entering the callback the batch becomes consumed.
    /// Only an explicit refusal without side effects can restore eligibility.
    /// Unknown results and unwinding after handoff leave it consumed.
    pub fn write(
        &mut self,
        id: BatchId,
        writer: Writer,
        apply: impl FnOnce(Target, &[&str]) -> WriteResult,
    ) -> WriteResult {
        let Some(batch) = self.batches.get_mut(&id) else {
            return WriteResult::Refused;
        };
        if writer != Writer::Conditional || batch.bound.assistant.is_some() || !batch.available() {
            return WriteResult::Refused;
        }
        let Some(words) = Batch::ordered(&batch.segments) else {
            return WriteResult::Refused;
        };
        batch.consumed = true;
        let result = apply(batch.bound, &words);
        if result == WriteResult::Refused {
            batch.consumed = false;
        }
        result
    }
}
