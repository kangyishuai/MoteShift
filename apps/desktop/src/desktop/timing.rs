//! One-shot diagnostic markers for a hidden --self-test. No message, URL,
//! native error, user data or wall-clock timestamp is accepted here.
use std::{
    sync::{
        Arc,
        atomic::{AtomicU32, Ordering},
    },
    time::Instant,
};

#[derive(Clone, Copy, Debug)]
#[repr(u8)]
pub(super) enum Phase {
    Loop,
    PanelsReady,
    WindowBegin,
    WindowCreated,
    WindowVerified,
    #[cfg(windows)]
    ContextBegin,
    #[cfg(windows)]
    ContextReady,
    BrowserBegin,
    BrowserCreated,
    #[cfg(windows)]
    Navigation,
    #[cfg(windows)]
    Document,
    LoadStarted,
    LoadFinished,
    IpcReceived,
    IpcDispatched,
    FirstSave,
    SaveAccepted,
    SaveRefused,
    ReplyQueued,
    QueueFailed,
    DictionarySample,
    Mounted,
    OpeningFailed,
    TimedOut,
}

const _: () = assert!((Phase::TimedOut as u32) < u32::BITS);

struct Start {
    at: Instant,
    seen: AtomicU32,
}

#[derive(Clone)]
pub(super) struct Trace(Option<Arc<Start>>);

impl Trace {
    pub(super) fn new(mode: Option<&str>, at: Instant) -> Self {
        Self((mode == Some("--self-test")).then(|| {
            Arc::new(Start {
                at,
                seen: AtomicU32::new(0),
            })
        }))
    }

    fn first(&self, phase: Phase) -> Option<Instant> {
        let start = self.0.as_ref()?;
        let bit = 1u32 << (phase as u32);
        // No other data is published through the bit set. Callbacks may
        // be reentrant and their order is diagnostic, not a precondition.
        (start.seen.fetch_or(bit, Ordering::Relaxed) & bit == 0).then_some(start.at)
    }

    pub(super) fn note(&self, phase: Phase) {
        self.record(phase);
    }

    fn record(&self, phase: Phase) -> bool {
        let Some(start) = self.first(phase) else {
            return false;
        };
        let elapsed_ms = start.elapsed().as_millis();
        eprintln!("Hidden view timing stage={phase:?} elapsed_ms={elapsed_ms}");
        true
    }

    pub(super) fn begin_save(&self) -> bool {
        self.record(Phase::FirstSave)
    }
}

/// Once the event loop observes expiry, queued callbacks still fail but
/// the same attempt reports its timeout only once. This cannot preempt a
/// blocked native API call.
#[derive(Default)]
pub(super) struct Timeout(bool);

impl Timeout {
    pub(super) fn expired(&mut self, now: Instant, until: Instant, report: impl FnOnce()) -> bool {
        if !self.0 && now >= until {
            self.0 = true;
            report();
        }
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn only_the_standalone_hidden_run_can_emit_markers() {
        let at = Instant::now();
        for mode in [
            None,
            Some("--tray"),
            Some("--window-test"),
            Some("--cycle-test"),
            Some("--split-cycle-test"),
            Some("--resident-test"),
            Some("--self-test-more"),
        ] {
            assert!(Trace::new(mode, at).first(Phase::IpcReceived).is_none());
        }
        let trace = Trace::new(Some("--self-test"), at);
        let callback = trace.clone();
        // A callback can arrive while the native builder is still running.
        assert_eq!(trace.first(Phase::BrowserBegin), Some(at));
        assert_eq!(callback.first(Phase::IpcReceived), Some(at));
        assert_eq!(trace.first(Phase::IpcReceived), None);
        assert_eq!(trace.first(Phase::BrowserCreated), Some(at));
        assert_eq!(trace.first(Phase::IpcDispatched), Some(at));
        assert_eq!(callback.first(Phase::IpcDispatched), None);
        assert_eq!(callback.first(Phase::OpeningFailed), Some(at));
    }

    #[test]
    fn only_one_synthetic_save_can_own_the_reply_timing() {
        let now = Instant::now();
        for mode in [
            None,
            Some("--window-test"),
            Some("--resident-test"),
            Some("--cycle-test"),
        ] {
            assert!(!Trace::new(mode, now).begin_save());
        }
        let trace = Trace::new(Some("--self-test"), now);
        assert!(trace.begin_save());
        assert!(!trace.clone().begin_save());
        assert_eq!(trace.first(Phase::SaveAccepted), Some(now));
        assert_eq!(trace.first(Phase::ReplyQueued), Some(now));
        assert_eq!(trace.first(Phase::ReplyQueued), None);
    }

    #[test]
    fn seven_late_callbacks_report_one_failure_without_extending_the_deadline() {
        let now = Instant::now();
        let end = now + Duration::from_secs(40);
        let mut limit = Timeout::default();
        let mut warnings = 0;
        assert!(!limit.expired(end - Duration::from_millis(1), end, || warnings += 1));
        assert_eq!(warnings, 0);
        for millis in 0..7 {
            assert!(limit.expired(end + Duration::from_millis(millis), end, || warnings += 1));
        }
        assert_eq!(warnings, 1);
        assert!(limit.expired(now, end, || warnings += 1));
        assert_eq!(warnings, 1);
    }
}
