//! Front-window observation cancellation and completion decisions.
//! No OS calls or device queries run while the ingress lock is held.
use moteshift_core::practice::gate::{Gate, Stop};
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
/// A matching cancellation takes effect before queueing the command.
#[derive(Default)]
pub(crate) struct ObservationGate(std::sync::Mutex<Gate>);

impl ObservationGate {
    fn state(&self) -> std::sync::MutexGuard<'_, Gate> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
    // Validate on both sides of the queue. An invalid message might have
    // the same run as a later valid one by the time it is dispatched.
    fn start_run(request: &Value) -> Option<u64> {
        const MAX_JS_INTEGER: u64 = 9_007_199_254_740_991;
        if request["type"] != "practice_start"
            || request["confirmed"] != true
            || !["seq", "run"].iter().all(|k| {
                request[*k]
                    .as_u64()
                    .is_some_and(|v| (1..=MAX_JS_INTEGER).contains(&v))
            })
        {
            return None;
        }
        let inventory = request["inventory"].as_str()?;
        if inventory.parse::<u64>().ok()?.to_string() != inventory {
            return None;
        }
        request["run"].as_u64()
    }
    pub(crate) fn incoming(&self, request: &Value, admitted: bool) -> bool {
        if request["type"] == "practice_start" && (!admitted || Self::start_run(request).is_none())
        {
            return false;
        }
        self.request(request)
    }
    fn request(&self, request: &Value) -> bool {
        let Some(run) = request["run"].as_u64() else {
            return false;
        };
        if request["type"] == "practice_start" && request["confirmed"] == true {
            self.state().queue(run);
            return false;
        }
        if request["type"] != "practice_stop" {
            return false;
        }
        // Explicit null or a wrong type cannot act like an omitted epoch.
        let epoch = match request.get("epoch") {
            Some(Value::String(id)) => Some(id.as_str()),
            None => None,
            _ => return false,
        };
        let action = if request["discard"] == true {
            Stop::Discard
        } else {
            Stop::Review
        };
        self.state().request_stop(run, epoch, action)
    }
    pub(crate) fn admit(&self, request: &Value, free: bool) -> bool {
        Self::start_run(request).is_some_and(|run| self.begin(run, free))
    }
    fn begin(&self, run: u64, free: bool) -> bool {
        self.state().begin(run, free)
    }
    pub(super) fn publish(&self, start: &Value) -> bool {
        if let (Some(run), Some(epoch)) = (start["run"].as_u64(), start["epoch"].as_str()) {
            return self.state().publish(run, epoch);
        }
        false
    }
    pub(crate) fn live(&self, run: u64) -> bool {
        self.state().live(run)
    }
    pub(super) fn pending(&self) -> Option<(u64, bool)> {
        self.state()
            .pending()
            .map(|(run, step)| (run, step == Stop::Discard))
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
    fn a_malformed_earlier_start_cannot_claim_the_same_number() {
        let valid =
            json!({"type":"practice_start","run":7,"seq":12,"inventory":"3","confirmed":true});
        for (field, bad) in [
            ("seq", json!(0)),
            ("seq", json!(null)),
            ("seq", json!(u64::MAX)),
            ("inventory", json!("invalid")),
            ("inventory", json!("03")),
            ("confirmed", json!(false)),
            ("confirmed", json!(1)),
        ] {
            let gate = ObservationGate::default();
            let mut earlier = valid.clone();
            earlier[field] = bad;
            assert!(!gate.incoming(&earlier, true));
            assert!(!gate.incoming(&valid, true));
            assert!(
                !gate.admit(&earlier, true),
                "invalid {field} consumed the valid attempt"
            );
            assert!(gate.admit(&valid, true));
            assert!(!gate.admit(&valid, true));
        }
    }
    #[test]
    fn rejected_starts_never_displace_a_waiting_attempt() {
        let gate = ObservationGate::default();
        let first =
            json!({"type":"practice_start","run":7,"seq":12,"inventory":"3","confirmed":true});
        let next =
            json!({"type":"practice_start","run":8,"seq":13,"inventory":"3","confirmed":true});
        assert!(!gate.incoming(&first, true));
        assert!(!gate.incoming(&next, false));
        for (field, bad) in [
            ("seq", json!(null)),
            ("run", json!(u64::MAX)),
            ("seq", json!(0)),
            ("confirmed", json!(false)),
            ("inventory", json!("invalid")),
        ] {
            let mut broken = next.clone();
            broken[field] = bad;
            assert!(!gate.incoming(&broken, true));
        }
        assert!(gate.begin(7, true));
        assert!(gate.publish(&json!({"run":7,"epoch":"first"})));
        assert!(gate.incoming(
            &json!({"type":"practice_stop","run":7,"epoch":"first"}),
            false
        ));
        assert!(!gate.incoming(&next, true));
        assert!(!gate.begin(8, false));
        assert_eq!(gate.pending(), Some((7, false)));
        assert!(!gate.incoming(&next, true));
        assert!(!gate.begin(8, true));
    }
    #[test]
    fn queued_stops_are_bound_to_the_published_epoch_or_pending_start() {
        let start = json!({"type":"practice_start","run":7,"confirmed":true});
        let pending = json!({"type":"practice_stop","run":7,"discard":true});
        let gate = ObservationGate::default();
        assert!(!gate.request(&pending));
        assert!(!gate.request(&start));
        assert!(gate.request(&pending));
        assert!(!gate.begin(7, true));
        gate.publish(&json!({"run":7,"epoch":"current"}));
        assert_eq!(gate.pending(), None);
        assert!(!gate.request(&pending));
        let gate = ObservationGate::default();
        assert!(!gate.request(&start));
        assert!(gate.begin(7, true));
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
            assert!(gate.begin(7, true));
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
            assert!(!gate.begin(8, true));
        }
    }
    #[test]
    fn a_naturally_retired_run_cannot_start_twice() {
        let gate = ObservationGate::default();
        let start = json!({"type":"practice_start","confirmed":true,"run":7});
        gate.request(&start);
        assert!(gate.begin(7, true));
        gate.publish(&json!({"run":7,"epoch":"first"}));
        // A natural expiry needs no cancellation to prevent a second start.
        gate.request(&start);
        assert!(gate.live(7));
        assert!(!gate.begin(7, true));
        gate.request(&json!({"type":"practice_start","confirmed":true,"run":8}));
        assert!(gate.begin(8, true));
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
            assert!(gate.begin(5, true));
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
