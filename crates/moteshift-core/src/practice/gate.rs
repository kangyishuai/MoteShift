//! Cancellation for one window's read-only practice attempts. Each run
//! number is single-use. Native ownership and actual release are separate.

/// What should happen to a stopped observation.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Stop {
    /// Request a review, still subject to fresh native release evidence.
    Review,
    /// No review even if the device was released successfully.
    Discard,
}

/// Remember at most one queued request and one started run. The host
/// serializes these short operations, never a device call under the lock.
#[derive(Default)]
#[cfg_attr(test, derive(Clone, Debug, Eq, Hash, PartialEq))]
pub struct Gate {
    requested: u64,
    withdrawn: bool,
    started: u64,
    epoch: Option<String>,
    stop: Option<Stop>,
}

impl Gate {
    /// Reordered or repeated requests cannot revive a withdrawn run.
    pub fn queue(&mut self, run: u64) {
        if run > self.requested {
            self.requested = run;
            self.withdrawn = false;
        }
    }
    /// Claim the latest request once. The host must still check permissions
    /// and context before starting and when the device responds.
    pub fn begin(&mut self, run: u64, observer_free: bool) -> bool {
        if run <= self.started || run != self.requested || self.withdrawn {
            return false;
        }
        // A dispatched start is single-use even when the observer is busy.
        // Reject only this queued offer, leaving an earlier stop intact.
        if !observer_free {
            self.withdrawn = true;
            return false;
        }
        self.started = run;
        self.epoch = None;
        self.stop = None;
        true
    }
    /// Attach the host-generated observation ID, never an incoming command's ID.
    pub fn publish(&mut self, run: u64, epoch: &str) -> bool {
        if !self.live(run) || self.epoch.is_some() || epoch.is_empty() {
            return false;
        }
        self.epoch = Some(epoch.to_owned());
        true
    }
    /// Only discard may precede publication. A later discard can tighten
    /// a review request. Neither a review nor a new start request may
    /// overwrite that decision. Returns whether to prioritize the message.
    pub fn request_stop(&mut self, run: u64, epoch: Option<&str>, action: Stop) -> bool {
        if run == 0 {
            return false;
        }
        let early = action == Stop::Discard && epoch.is_none();
        if run != self.started {
            if run == self.requested && early && !self.withdrawn {
                self.withdrawn = true;
                return true;
            }
            return false;
        }
        if !early && (epoch.is_none() || self.epoch.as_deref() != epoch) {
            return false;
        }
        if self
            .stop
            .is_some_and(|old| old == Stop::Discard || old == action)
        {
            return false;
        }
        self.stop = Some(action);
        true
    }
    /// This start has not been revoked. This does not attest to hardware state.
    pub fn live(&self, run: u64) -> bool {
        run != 0 && run == self.started && self.stop.is_none()
    }
    /// A queued withdrawal must not steal the active observer's stop.
    pub fn pending(&self) -> Option<(u64, Stop)> {
        self.stop.map(|action| (self.started, action))
    }
}
