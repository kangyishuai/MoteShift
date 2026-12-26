//! Bounded 16 kHz mono PCM feasibility model. The caller supplies synthetic frames.
//! No hardware, codec, third-party service, background task or wall clock.

use crate::input::Lease;
use std::collections::{BTreeSet, VecDeque};

pub(crate) const REMOTE_SECONDS: usize = 65;

/// An RC003 take consists of whole decoded 15 ms packets (240 samples,
/// little-endian i16 at 16 kHz). This validates shape and non-silence only.
/// The adapter must independently establish release, order and device identity.
pub fn complete_remote_pcm(bytes: &[u8]) -> bool {
    bytes.len() <= REMOTE_SECONDS * 16_000 * 2
        && bytes.len().is_multiple_of(240 * 2)
        && bytes.iter().any(|byte| *byte != 0)
}

#[cfg(test)]
#[test]
fn remote_packet_bounds_do_not_round_up_the_last_frame() {
    assert!(complete_remote_pcm(&vec![1; 4333 * 480]));
    assert!(complete_remote_pcm(&[1; 480]));
    assert!(!complete_remote_pcm(&[0; 480]));
    for n in [0, 1, 2, 478, 481, 482, 65 * 32_000, 4334 * 480] {
        assert!(!complete_remote_pcm(&vec![1; n]));
    }
}

/// One local handoff of a completed remote take. The adapter binds the
/// generation before arming its native input. Hardware identity and active
/// permission must be verified separately. A rejection consumes the handoff.
pub struct RemoteTake(Option<u64>);

impl RemoteTake {
    /// Capture the most recently handled device generation. The maximum
    /// value marks an exhausted counter and cannot authorize another take.
    pub fn new(generation: u64) -> Self {
        Self((generation != u64::MAX).then_some(generation))
    }

    /// Accept once, using a fresh atomic observation immediately before
    /// transfer admission or retention. No generation change may intervene.
    pub fn accept(&mut self, observed: u64) -> bool {
        self.0.take() == Some(observed)
    }
}

#[cfg(test)]
mod generation_tests {
    use super::RemoteTake;

    #[test]
    fn all_six_step_orders_of_changes_and_current_or_old_replies() {
        // The producer advances its generation monotonically. Even a caller
        // presenting a cached observation after a refusal cannot retry.
        for start in [0_u64, 5, u64::MAX - 1, u64::MAX] {
            for mut sequence in 0..3_u32.pow(6) {
                let mut take = RemoteTake::new(start);
                let mut consumed = false;
                let mut current = start;
                for _ in 0..6 {
                    let step = sequence % 3;
                    sequence /= 3;
                    if step == 0 {
                        current = current.saturating_add(1);
                        continue;
                    }
                    let stamp = if step == 1 {
                        current
                    } else {
                        start.saturating_add(1)
                    };
                    let expected = !consumed && start != u64::MAX && current == start && step == 1;
                    assert_eq!(take.accept(stamp), expected);
                    consumed = true;
                }
            }
        }
        let mut take = RemoteTake::new(5);
        assert!(!take.accept(6) && !take.accept(5));
    }
}

/// One segment of a single connection. IDs must increase within the epoch.
#[derive(Clone, Copy, Eq, PartialEq, Debug, Ord, PartialOrd)]
#[cfg_attr(test, derive(Hash))]
pub struct Stream {
    /// Connection generation.
    pub epoch: u64,
    /// Segment identifier.
    pub segment: u64,
}

/// A 20 ms block. The queue accepts at most 160 ms on either side.
#[cfg_attr(test, derive(Clone, Eq, PartialEq, Hash))]
pub struct Frame {
    /// Recording of origin.
    pub stream: Stream,
    /// Sequence starting at zero.
    pub sequence: u64,
    /// 320 signed samples.
    pub pcm: [i16; 320],
}

const CAPACITY: usize = 8;

#[derive(Default)]
#[cfg_attr(test, derive(Clone, Eq, PartialEq, Hash))]
struct Queue {
    data: VecDeque<Frame>,
    next: u64,
}

impl Queue {
    fn push(&mut self, frame: Frame) -> bool {
        if frame.sequence != self.next || self.data.len() >= CAPACITY {
            return false;
        }
        let Some(next) = self.next.checked_add(1) else {
            return false;
        };
        self.next = next;
        self.data.push_back(frame);
        true
    }
}

/// Explicit gesture selection. A second notification for one physical press
/// must reuse its stream and must not toggle a second time.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[cfg_attr(test, derive(Hash))]
pub enum Mode {
    /// Hold down, release to finish.
    Hold,
    /// User opted into a source verified to continue after release.
    Toggle,
}

/// Capture, ordered drain, final recognition or terminal state.
#[derive(Debug, Default, Clone, Copy, Eq, PartialEq)]
#[cfg_attr(test, derive(Hash))]
pub enum State {
    /// No pending callbacks apply.
    #[default]
    Idle,
    /// Frames are accepted from one source.
    Recording,
    /// Source is closed, cancellation can still discard the tail.
    Draining,
    /// Only a current final result is eligible.
    AwaitingFinal,
}

/// Sender for one recording path. No fallback to a second microphone.
#[derive(Default)]
#[cfg_attr(test, derive(Clone, Eq, PartialEq, Hash))]
pub struct Sender {
    active: Option<(Stream, Mode)>,
    high_water: Option<Stream>,
    revoked: bool,
    pending: BTreeSet<Stream>,
    state: State,
    queue: Queue,
}

impl Sender {
    /// Open a fresh segment. Neither duplicate starts nor new starts may
    /// overwrite a recording being drained. The epoch is locally monotonic.
    pub fn start(&mut self, stream: Stream, mode: Mode) -> bool {
        if self.revoked
            || stream.epoch == 0
            || stream.segment == 0
            || self
                .high_water
                .is_some_and(|last| (stream.epoch, stream.segment) <= (last.epoch, last.segment))
        {
            return false;
        }
        self.high_water = Some(stream);
        if self.state != State::Idle || self.pending.len() >= 16 {
            return false;
        }
        self.active = Some((stream, mode));
        self.state = State::Recording;
        self.queue = Queue::default();
        true
    }

    /// Observable state for the current path.
    pub fn state(&self) -> State {
        self.state
    }

    /// Reject wrong-stream and duplicate frames. Overflow or an actual gap
    /// invalidates the segment instead of silently truncating a word.
    pub fn capture(&mut self, frame: Frame) -> bool {
        let id = frame.stream;
        if self.state != State::Recording
            || self.active.is_none_or(|(s, _)| s != id)
            || frame.sequence < self.queue.next
        {
            return false;
        }
        if !self.queue.push(frame) {
            self.cancel(id);
            return false;
        }
        true
    }

    /// Normal finish. A physical release does not stop an opted-in toggle.
    pub fn finish(&mut self, stream: Stream, mode: Mode) -> bool {
        if self.pending.contains(&stream) {
            return false;
        }
        if mode == Mode::Hold && self.active.is_none_or(|(id, _)| id != stream) {
            self.cancel(stream);
            return false;
        }
        if self.active != Some((stream, mode)) || self.state != State::Recording {
            return false;
        }
        self.state = if self.queue.data.is_empty() {
            State::AwaitingFinal
        } else {
            State::Draining
        };
        true
    }

    /// Take one still-authorized frame at the upload boundary. Cancellation
    /// invalidates the rest of the queue, even during drain.
    pub fn upload(&mut self, stream: Stream) -> Option<Frame> {
        if self.active.is_none_or(|(s, _)| s != stream) {
            return None;
        }
        let frame = self.queue.data.pop_front()?;
        if self.state == State::Draining && self.queue.data.is_empty() {
            self.state = State::AwaitingFinal;
        }
        Some(frame)
    }

    /// Resolve normal completion once. An empty recording never makes a draft.
    pub fn accept_final(&mut self, stream: Stream) -> bool {
        if self.pending.remove(&stream) {
            return true;
        }
        if self.state != State::AwaitingFinal || self.active.is_none_or(|(s, _)| s != stream) {
            return false;
        }
        let has_data = self.queue.next > 0;
        self.cancel(stream);
        has_data
    }

    /// Move a drained segment into a distinct, cancelable recognition slot.
    /// A subsequent physical recording can begin before its predecessor returns.
    pub fn detach(&mut self, stream: Stream) -> bool {
        if self.state != State::AwaitingFinal
            || self.active.is_none_or(|(s, _)| s != stream)
            || self.queue.next == 0
            || self.pending.len() >= 16
        {
            return false;
        }
        self.active = None;
        self.state = State::Idle;
        self.queue = Queue::default();
        self.pending.insert(stream)
    }

    /// Cancel every in-flight callback and the current recording on revocation.
    pub fn revoke(&mut self) {
        self.revoked = true;
        if let Some((active, _)) = self.active {
            self.cancel(active);
        }
        self.pending.clear();
    }

    /// A new grant must use a fresh epoch, never resurrecting queued work.
    pub fn authorize(&mut self, epoch: u64) -> bool {
        if !self.revoked || epoch == 0 || self.high_water.is_some_and(|s| s.epoch >= epoch) {
            return false;
        }
        self.high_water = Some(Stream { epoch, segment: 0 });
        self.revoked = false;
        true
    }

    /// Cancel, panic, revoke and privacy denial all enter this terminal path.
    pub fn cancel(&mut self, stream: Stream) -> bool {
        if self.pending.remove(&stream) {
            return true;
        }
        // A cancellation can overtake its own queued start. Retire its ID
        // without allowing it to cancel another active recording.
        if stream.epoch != 0
            && stream.segment != 0
            && self
                .high_water
                .is_none_or(|last| (stream.epoch, stream.segment) > (last.epoch, last.segment))
        {
            self.high_water = Some(stream);
        }
        if self.active.is_none_or(|(s, _)| s != stream) {
            return false;
        }
        self.active = None;
        self.state = State::Idle;
        self.queue = Queue::default();
        true
    }
}

/// Independent receiving boundary for one connection. A lost cancellation
/// cannot extend authority beyond the last valid lease.
#[cfg_attr(test, derive(Clone, Eq, PartialEq, Hash))]
pub struct Receiver {
    lease: Lease,
    stream: Option<Stream>,
    queue: Queue,
}

impl Receiver {
    /// Begin one verified connection.
    pub fn new(epoch: u64) -> Self {
        Self {
            lease: Lease::new(epoch),
            stream: None,
            queue: Queue::default(),
        }
    }

    /// Start a segment using the receiver's local deadline.
    pub fn open(&mut self, id: Stream, now: u64, deadline: u64) -> bool {
        self.tick(now);
        if !self.lease.begin(id.epoch, id.segment, now, deadline) {
            return false;
        }
        self.stream = Some(id);
        self.queue = Queue::default();
        true
    }

    /// Extend only the same segment before expiry.
    pub fn renew(&mut self, id: Stream, seq: u64, now: u64, deadline: u64) -> bool {
        self.tick(now);
        self.lease.renew(id.epoch, id.segment, seq, now, deadline)
    }

    /// Drop the queue at or after the deadline, including when the control
    /// message was lost. The caller should also schedule an expiration timer.
    pub fn tick(&mut self, now: u64) {
        if self.lease.tick(now).is_some() {
            self.stream = None;
            self.queue = Queue::default();
        }
    }

    /// Stop this stream only. A delayed stop cannot invalidate the next one.
    pub fn cancel(&mut self, id: Stream) {
        if self.lease.release(id.epoch, id.segment) {
            self.stream = None;
            self.queue = Queue::default();
        }
    }

    /// Close only after the expected number of ordered frames reached the sink.
    pub fn finish(&mut self, id: Stream, delivered: u64, now: u64) -> bool {
        self.tick(now);
        if self.stream != Some(id)
            || !self.queue.data.is_empty()
            || delivered == 0
            || self.queue.next != delivered
        {
            return false;
        }
        self.cancel(id);
        true
    }

    /// Check identity and sequence before queuing for delivery.
    pub fn receive(&mut self, frame: Frame, now: u64) -> bool {
        self.tick(now);
        let id = frame.stream;
        if self.stream != Some(id) || frame.sequence < self.queue.next {
            return false;
        }
        if !self.queue.push(frame) {
            self.cancel(id);
            return false;
        }
        true
    }

    /// Recheck the lease immediately before final handoff.
    pub fn deliver(&mut self, now: u64) -> Option<Frame> {
        self.tick(now);
        self.queue.data.pop_front()
    }
}

/// Whether release of this external host's trigger could submit the prefix.
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum HostMode {
    /// Verified to remain a draft.
    Draft,
    /// A separate risk confirmation is required for this known mode.
    Direct,
    /// Trigger semantics unverified. Only navigate.
    Unknown,
}

impl HostMode {
    /// The UI must not trigger a host on evidence of calibration alone.
    pub fn may_trigger(self, confirmed_direct: bool) -> bool {
        self == Self::Draft || (self == Self::Direct && confirmed_direct)
    }
}

/// A non-empty payload may only go to its original approved endpoint. A
/// redirect, including a same-host hop, requires a new explicit decision.
pub fn permits_payload(approved: u64, destination: u64, redirect: bool) -> bool {
    approved != 0 && approved == destination && !redirect
}
