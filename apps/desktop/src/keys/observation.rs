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
    withdrawn: bool,
    started: u64,
    epoch: Option<String>,
    stop: Option<bool>,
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
        if request["type"] == "practice_start" && request["confirmed"] == true {
            if run > s.requested {
                s.requested = run;
                s.withdrawn = false;
            }
            return false;
        }
        if request["type"] != "practice_stop" {
            return false;
        }
        let discard = request["discard"] == true;
        let early = discard && request.get("epoch").is_none();
        // The next queued start may be withdrawn while the previous
        // observer is still stopping. The two decisions must not compete.
        if run != s.started {
            if run == s.requested && early && !s.withdrawn {
                s.withdrawn = true;
                return true;
            }
            return false;
        }
        if !early
            && !s
                .epoch
                .as_ref()
                .is_some_and(|epoch| stop_matches(request, run, epoch))
        {
            return false;
        }
        if s.stop
            .is_some_and(|already_discard| already_discard || !discard)
        {
            return false;
        }
        s.stop = Some(discard);
        true
    }
    // The event loop calls this only once the previous observer has left.
    pub(crate) fn begin(&self, run: u64) -> bool {
        let mut s = self.state();
        if run <= s.started || run != s.requested || s.withdrawn {
            return false;
        }
        s.started = run;
        s.epoch = None;
        s.stop = None;
        true
    }
    pub(crate) fn publish(&self, start: &Value) {
        let mut s = self.state();
        if start["run"] == s.started
            && s.started != 0
            && s.epoch.is_none()
            && let Some(epoch) = start["epoch"].as_str()
        {
            s.epoch = Some(epoch.to_owned());
        }
    }
    pub(crate) fn live(&self, run: u64) -> bool {
        let s = self.state();
        run != 0 && run == s.started && s.stop.is_none()
    }
    pub(super) fn pending(&self) -> Option<(u64, bool)> {
        let s = self.state();
        s.stop.map(|discard| (s.started, discard))
    }
}

pub(super) fn completion(review: bool, receipt: &Value) -> moteshift_core::practice::Completion {
    moteshift_core::practice::Completion::from_evidence(
        review,
        receipt["ok"] == true,
        receipt["reviewable"] == true,
    )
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
        assert_eq!(gate.pending(), None);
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
        assert!(gate.live(7));
        let stop = json!({"type":"practice_stop","run":7,"epoch":"current"});
        assert!(gate.request(&stop));
        assert_eq!(gate.pending(), Some((7, false)));
        assert!(!gate.request(&stop));
    }
    #[test]
    fn a_withdrawn_next_start_cannot_replace_the_active_stop() {
        for early in [true, false] {
            let gate = ObservationGate::default();
            gate.request(&json!({"type":"practice_start","confirmed":true,"run":7}));
            assert!(gate.begin(7));
            gate.publish(&json!({"run":7,"epoch":"current"}));
            let stop = json!({"type":"practice_stop","run":7,"epoch":"current"});
            if early {
                assert!(gate.request(&stop));
            }
            gate.request(&json!({"type":"practice_start","confirmed":true,"run":8}));
            assert!(gate.request(&json!({"type":"practice_stop","run":8,"discard":true})));
            if !early {
                assert!(gate.request(&stop));
            }
            assert_eq!(gate.pending(), Some((7, false)));
            assert!(!gate.begin(8));
        }
    }
    #[test]
    fn a_naturally_retired_run_cannot_start_twice() {
        let gate = ObservationGate::default();
        let start = json!({"type":"practice_start","confirmed":true,"run":7});
        gate.request(&start);
        assert!(gate.begin(7));
        gate.publish(&json!({"run":7,"epoch":"first"}));
        // A natural expiry needs no cancellation to prevent a second start.
        gate.request(&start);
        assert!(gate.live(7));
        assert!(!gate.begin(7));
        gate.request(&json!({"type":"practice_start","confirmed":true,"run":8}));
        assert!(gate.begin(8));
        gate.request(&json!({"type":"practice_stop","run":7,"epoch":"first"}));
        gate.publish(&json!({"run":8,"epoch":"second"}));
        assert!(gate.live(8));
        assert!(gate.request(&json!({"type":"practice_stop","run":8,"epoch":"second"})));
        assert_eq!(gate.pending(), Some((8, false)));
    }

    #[test]
    fn closing_during_start_or_after_review_always_discards() {
        for early in [false, true] {
            let gate = ObservationGate::default();
            gate.request(&json!({"type":"practice_start","run":5,"confirmed":true}));
            assert!(gate.begin(5));
            let discard = json!({"type":"practice_stop","run":5,"discard":true});
            if early {
                assert!(gate.request(&discard));
            }
            gate.publish(&json!({"run":5,"epoch":"current"}));
            gate.publish(&json!({"run":5,"epoch":"different"}));
            let review = json!({"type":"practice_stop","run":5,"epoch":"current"});
            if !early {
                assert!(gate.request(&review));
                assert!(gate.request(&discard));
            }
            assert!(!gate.request(&review));
            assert_eq!(gate.pending(), Some((5, true)));
            assert!(!gate.live(5));
        }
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
