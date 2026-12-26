//! Release evidence for a locally revoked sound check. The native adapter
//! owns the actual stop. This policy cannot send, accept or retry audio.

/// Status of the resources, independent of the discarded reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum State {
    /// The native call never started.
    Inactive,
    /// Stop was accepted and cleanup is not yet confirmed.
    Pending,
    /// The matching adapter has finished cleanup.
    Retired,
    /// Missing or contradictory evidence. Exit before attempting reuse.
    Unknown,
}

/// The adapter must check the exact reply shape before forwarding evidence.
#[derive(Clone, Copy, Debug)]
pub enum Evidence<'a> {
    /// The named worker is still shutting down.
    Busy(&'a str),
    /// The named worker confirmed release.
    Idle(&'a str),
    /// No unambiguous acknowledgement.
    Missing,
}

/// A hint to read the original worker's status, never a release receipt.
#[derive(Clone, Copy, Debug)]
pub enum Trigger<'a> {
    /// The worker returned a cancellation event.
    Cancelled(&'a str),
    /// The worker won its finish race just before local cancellation.
    Finished(&'a str),
    /// User requested another preview.
    Prepare,
    /// The current lightweight window is about to check for idle exit.
    Close,
}

/// Binds confirmation and one asynchronous wake-up to the same job.
/// The caller supplies a fresh nonempty identifier per trial and serializes
/// each read with its reply. A stale notification is ignored, whereas a
/// mismatched response to an explicit read is conclusive uncertainty.
#[cfg_attr(test, derive(Clone, Eq, PartialEq, Hash))]
pub struct Receipt {
    job: String,
    state: State,
    notified: bool,
    reading: bool,
}

impl Receipt {
    /// No call was made or the worker explicitly refused to start.
    pub fn inactive(job: String) -> Self {
        Self {
            state: if job.is_empty() {
                State::Unknown
            } else {
                State::Inactive
            },
            job,
            notified: false,
            reading: false,
        }
    }

    /// Record the one native stop response after local revocation.
    pub fn stopped(job: String, evidence: Evidence<'_>) -> Self {
        let mut receipt = Self::inactive(job);
        receipt.state = receipt.classify(evidence);
        receipt
    }

    fn classify(&self, evidence: Evidence<'_>) -> State {
        match evidence {
            Evidence::Idle(id) if !id.is_empty() && id == self.job => State::Retired,
            Evidence::Busy(id) if !id.is_empty() && id == self.job => State::Pending,
            _ => State::Unknown,
        }
    }

    /// Original native job. Never take the identity for a read from a callback.
    pub fn job(&self) -> &str {
        &self.job
    }

    /// Current evidence, including irreversible uncertainty.
    pub fn state(&self) -> State {
        self.state
    }

    /// Required for both another preview and automatic idle retirement.
    pub fn settled(&self) -> bool {
        matches!(self.state, State::Inactive | State::Retired)
    }

    /// Admit at most one read from either asynchronous outcome combined.
    /// Explicit later checks remain possible if the worker is still busy.
    pub fn begin_read(&mut self, trigger: Trigger<'_>) -> bool {
        if self.state != State::Pending || self.reading {
            return false;
        }
        match trigger {
            Trigger::Finished(id) | Trigger::Cancelled(id) => {
                if self.notified || id != self.job {
                    return false;
                }
                self.notified = true;
            }
            Trigger::Prepare | Trigger::Close => {}
        }
        self.reading = true;
        true
    }

    /// Consume only the reply to a permitted read. Missing evidence must
    /// be supplied as such and cannot be repaired by a later response.
    pub fn resolve(&mut self, evidence: Evidence<'_>) -> State {
        if self.reading {
            self.reading = false;
            self.state = self.classify(evidence);
        }
        self.state
    }
}
