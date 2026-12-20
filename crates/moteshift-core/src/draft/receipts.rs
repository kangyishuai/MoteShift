//! Receipts for local draft changes. No text or session identifiers cross
//! processes. The adapter owns the editor and serializes mutations.

/// Host-owned generation, settings revision, and monotonic draft version.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Version {
    /// Increases when the host retires the current view.
    pub view: u64,
    /// Current settings revision.
    pub settings: u64,
    /// Increases even when the text is changed back to an older value.
    pub edit: u64,
}

/// Each operation has a different review or undo precondition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    /// Adopt one result.
    Adopt,
    /// Merge a sealed batch.
    Merge,
    /// Apply a reviewed correction.
    Correct,
    /// Append an explicitly accepted incoming draft to the local editor.
    Receive,
    /// Empty the originally confirmed draft and drop the undo entry.
    Clear,
    /// Restore the one undo entry.
    Undo,
}

/// A local correlation key, never an authorization to edit or send.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Request {
    /// Original editor version.
    pub before: Version,
    /// Increasing positive number within a single view.
    pub turn: u64,
    /// The operation that was requested.
    pub action: Operation,
}

impl Request {
    fn leads_to(self, after: Version) -> bool {
        self.before.settings == after.settings
            && self.before.view == after.view
            && self.before.edit.checked_add(1) == Some(after.edit)
    }
}

/// Dropping the reservation leaves its turn consumed, without recording a change.
#[must_use]
pub struct Reservation(Request);

impl Reservation {
    /// Recheck the exact reserved operation after routing. This read does
    /// not mint a second reservation.
    pub fn request(&self) -> Request {
        self.0
    }
}

/// Only the most recent successful change can match the current editor.
/// Keep across focus changes, discard at process exit. Calls are serialized.
#[derive(Default)]
pub struct Receipts {
    high: (u64, u64),
    written: Option<Request>,
}

impl Receipts {
    /// Reserve before calling a checked mutation. Recheck permissions and
    /// content separately. A retry cannot reuse a failed or successful turn.
    pub fn reserve(&mut self, intent: Request, current: Version) -> Option<Reservation> {
        let key = (intent.before.view, intent.turn);
        if current.view != intent.before.view
            || current.view == 0
            || intent.turn == 0
            || key <= self.high
        {
            return None;
        }
        self.high = key;
        // A view may optimistically send the version of a preceding change.
        // Refusal must not become replayable when that change finally arrives.
        (current == intent.before && current.edit != u64::MAX).then_some(Reservation(intent))
    }

    /// The host observed the write. Record it before returning the IPC reply.
    /// Any other generation, version delta or superseding attempt fails closed.
    pub fn commit(&mut self, reservation: Reservation, observed: Version) -> bool {
        let r = reservation.0;
        if self.high != (r.before.view, r.turn) || !r.leads_to(observed) {
            return false;
        }
        self.written = Some(r);
        true
    }

    /// Read-only, repeatable. A negative answer supplies no permission to retry.
    pub fn confirms(&self, request: Request, current: Version) -> bool {
        self.written == Some(request) && request.leads_to(current)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn start() -> Version {
        Version {
            view: 1,
            settings: 1,
            edit: 1,
        }
    }
    fn request(before: Version, turn: u64) -> Request {
        Request {
            before,
            turn,
            action: Operation::Merge,
        }
    }

    #[test]
    fn only_an_immediate_matching_transition_can_have_a_receipt() -> Result<(), &'static str> {
        let v = start();
        let r = request(v, 1);
        let after = Version { edit: 2, ..v };
        let mut ledger = Receipts::default();
        for invalid in [
            v,
            Version { edit: 3, ..v },
            Version { view: 2, ..after },
            Version {
                settings: 2,
                ..after
            },
        ] {
            let mut isolated = Receipts::default();
            let permit = isolated.reserve(r, v).ok_or("fresh")?;
            assert!(!isolated.commit(permit, invalid));
            assert!(!isolated.confirms(r, after));
            assert!(isolated.reserve(r, v).is_none());
        }
        assert!(ledger.reserve(request(v, 0), v).is_none());
        let limit = Version {
            edit: u64::MAX,
            ..v
        };
        let mut exhausted = Receipts::default();
        assert!(exhausted.reserve(request(limit, 1), limit).is_none());
        assert!(exhausted.reserve(r, v).is_none());
        let stale = ledger.reserve(r, v).ok_or("first")?;
        let fresh = ledger.reserve(request(v, 2), v).ok_or("next")?;
        assert!(!ledger.commit(stale, after));
        assert!(ledger.commit(fresh, after));
        assert!(!ledger.confirms(r, after));
        for action in [
            Operation::Adopt,
            Operation::Correct,
            Operation::Receive,
            Operation::Clear,
            Operation::Undo,
        ] {
            assert!(!ledger.confirms(
                Request {
                    action,
                    ..request(v, 2)
                },
                after
            ));
        }
        assert!(ledger.confirms(request(v, 2), after));
        Ok(())
    }

    #[test]
    fn every_short_order_checks_only_the_last_observed_local_change() {
        // Independent oracle: remember only the last successful operation
        // since the last manual edit, setting change or retirement.
        for mut code in 0..8_u32.pow(6) {
            let mut log = Receipts::default();
            let mut v = start();
            let mut expected = None;
            let mut next = 1;
            let mut last_request = None;
            for _ in 0..6 {
                let event = code % 8;
                code /= 8;
                match event {
                    0 | 1 | 7 => {
                        let mut r = request(v, next);
                        if event == 7 {
                            r.action = Operation::Clear;
                        }
                        next += 1;
                        last_request = Some(r);
                        let permit = log.reserve(r, v);
                        assert!(permit.is_some());
                        if event != 1 {
                            v.edit += 1;
                            assert!(permit.is_some_and(|p| log.commit(p, v)));
                            expected = Some(r);
                        }
                    }
                    2 => {
                        if let Some(r) = last_request {
                            assert!(log.reserve(r, v).is_none());
                        }
                    }
                    3 => {
                        v.edit += 1;
                        expected = None;
                    }
                    4 => {
                        v.settings += 1;
                        expected = None;
                    }
                    5 => {
                        v.view += 1;
                        next = 1;
                        expected = None;
                    }
                    _ => {
                        let future = request(
                            Version {
                                edit: v.edit + 1,
                                ..v
                            },
                            next,
                        );
                        next += 1;
                        last_request = Some(future);
                        assert!(log.reserve(future, v).is_none());
                    }
                }
                for r in [expected, last_request].into_iter().flatten() {
                    let retained = log.confirms(r, v);
                    assert_eq!(retained, expected == Some(r));
                    assert_eq!(log.confirms(r, v), retained);
                    let other = if r.action == Operation::Clear {
                        Operation::Merge
                    } else {
                        Operation::Clear
                    };
                    assert!(!log.confirms(Request { action: other, ..r }, v));
                    assert!(!log.confirms(
                        Request {
                            action: Operation::Adopt,
                            ..r
                        },
                        v
                    ));
                }
            }
        }
    }
}
