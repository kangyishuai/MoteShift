//! Front-window observation cancellation and completion decisions.
//! No OS calls or device queries run while the ingress lock is held.
use serde_json::Value;
use std::time::Duration;

// Before a start reply, the page knows only its own incrementing run.
// After that reply a normal stop must also match the native observation.
pub(super) fn stop_matches(request: &Value, run: u64, epoch: &str) -> bool {
    request["run"] == run
        && match request.get("epoch") {
            Some(id) => id.as_str() == Some(epoch),
            None => request["discard"] == true,
        }
}
#[derive(Default)]
struct Stops {
    requested: u64,
    started: u64,
    active: Option<(u64, String)>,
    closed: u64,
    discard: bool,
}

/// Per-window ingress. A matching cancellation is effective even when the
/// ordinary IPC queue is full or a native start has not yet returned.
#[derive(Default)]
pub(crate) struct ObservationGate(std::sync::Mutex<Stops>);

impl ObservationGate {
    fn state(&self) -> std::sync::MutexGuard<'_, Stops> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    pub(crate) fn request(&self, request: &Value) -> bool {
        let Some(run) = request["run"].as_u64().filter(|id| *id > 0) else {
            return false;
        };
        let mut s = self.state();
        if run <= s.closed {
            return false;
        }
        if request["type"] == "practice_start" && request["confirmed"] == true {
            s.requested = s.requested.max(run);
            return false;
        }
        if request["type"] != "practice_stop" {
            return false;
        }
        let pending =
            request.get("epoch").is_none() && request["discard"] == true && run == s.requested;
        if pending
            || s.active
                .as_ref()
                .is_some_and(|(r, epoch)| stop_matches(request, *r, epoch))
        {
            s.closed = run;
            s.discard = request["discard"] == true;
            return true;
        }
        false
    }
    pub(crate) fn begin(&self, run: u64) -> bool {
        let mut s = self.state();
        if run <= s.closed || run <= s.started || run != s.requested {
            return false;
        }
        s.started = run;
        true
    }
    pub(crate) fn publish(&self, start: &Value) {
        if let (Some(run), Some(epoch)) = (start["run"].as_u64(), start["epoch"].as_str()) {
            self.state().active = Some((run, epoch.to_owned()));
        }
    }
    pub(crate) fn closed(&self) -> u64 {
        self.state().closed
    }
    pub(super) fn pending(&self) -> (u64, bool) {
        let s = self.state();
        (s.closed, s.discard)
    }
}

// Releasing the observer and retaining its results are distinct decisions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Completion {
    Verified,
    Interrupted,
    Uncertain,
}
impl Completion {
    pub(super) fn from_receipt(review: bool, receipt: &Value) -> Self {
        if receipt["ok"] != true {
            Self::Uncertain
        } else if review && receipt["reviewable"] == true {
            Self::Verified
        } else {
            Self::Interrupted
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(super) enum ObservationEvent {
    Lost,
    NativeEnd,
    Timeout,
    Input,
    Ignore,
}
pub(super) fn observation_event(
    kind: &str,
    same_device: bool,
    front: bool,
    age: Duration,
) -> ObservationEvent {
    if !same_device || !front {
        return ObservationEvent::Lost;
    }
    if kind == "practiceEnd" {
        return ObservationEvent::NativeEnd;
    }
    if age >= Duration::from_secs(60) {
        return ObservationEvent::Timeout;
    }
    if kind == "practiceInput" {
        ObservationEvent::Input
    } else {
        ObservationEvent::Ignore
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn queued_stops_are_bound_to_the_published_epoch_or_pending_start() {
        let start = json!({"type":"practice_start","run":7,"confirmed":true});
        let pending = json!({"type":"practice_stop","run":7,"discard":true});
        let gate = ObservationGate::default();
        assert!(!gate.request(&pending));
        assert!(!gate.request(&start));
        assert!(gate.request(&pending));
        assert!(!gate.begin(7));
        gate.publish(&json!({"run":7,"epoch":"current"}));
        assert_eq!(gate.pending(), (7, true));
        assert!(!gate.request(&pending));
        let gate = ObservationGate::default();
        assert!(!gate.request(&start));
        assert!(gate.begin(7));
        gate.publish(&json!({"run":7,"epoch":"current"}));
        for id in [json!("old"), json!(null), json!(""), json!(7)] {
            for discard in [false, true] {
                assert!(!gate.request(
                    &json!({"type":"practice_stop","run":7,"epoch":id,"discard":discard})
                ));
            }
        }
        assert!(!gate.request(&json!({"type":"practice_stop","run":7})));
        assert!(!gate.request(&json!({"type":"practice_stop","run":9,"epoch":"current"})));
        assert_eq!(gate.closed(), 0);
        let stop = json!({"type":"practice_stop","run":7,"epoch":"current"});
        assert!(gate.request(&stop));
        assert_eq!(gate.pending(), (7, false));
        assert!(!gate.request(&stop));
    }
    #[test]
    fn a_naturally_retired_run_cannot_start_twice() {
        let gate = ObservationGate::default();
        let start = json!({"type":"practice_start","confirmed":true,"run":7});
        gate.request(&start);
        assert!(gate.begin(7));
        gate.publish(&json!({"run":7,"epoch":"first"}));
        // A natural expiry does not advance the cancellation watermark.
        gate.request(&start);
        assert_eq!(gate.closed(), 0);
        assert!(!gate.begin(7));
        gate.request(&json!({"type":"practice_start","confirmed":true,"run":8}));
        assert!(gate.begin(8));
        gate.request(&json!({"type":"practice_stop","run":7,"epoch":"first"}));
        gate.publish(&json!({"run":8,"epoch":"second"}));
        assert!(gate.closed() < 8);
        assert!(gate.request(&json!({"type":"practice_stop","run":8,"epoch":"second"})));
        assert_eq!(gate.pending(), (8, false));
    }

    #[test]
    fn delayed_fault_beats_timer_and_replaced_device_beats_a_queued_release() {
        use ObservationEvent::*;
        for age in [59990, 60000, 60010] {
            let elapsed = Duration::from_millis(age);
            assert_eq!(
                observation_event("practiceInput", false, true, elapsed),
                Lost
            );
            assert_eq!(
                observation_event("practiceInput", true, false, elapsed),
                Lost
            );
            assert_eq!(observation_event("practiceEnd", false, true, elapsed), Lost);
            assert_eq!(
                observation_event("practiceEnd", true, true, elapsed),
                NativeEnd
            );
            assert_eq!(
                observation_event("practiceInput", true, true, elapsed),
                if age < 60000 { Input } else { Timeout }
            );
        }
    }
}
