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
    DispatchReady,
    MediaBegin,
    MediaStopped,
    StoreBegin,
    StoreReturned,
    SnapshotReturned,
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

    /// Capture all endpoints before printing. Disk and console waits
    /// cannot be charged to a later step by the measurement itself.
    pub(super) fn save_report(
        &self,
        marks: Option<crate::session::SaveMarks>,
        processed: Instant,
        accepted: bool,
        queued: bool,
    ) {
        let submitted = Instant::now();
        let data = marks.unwrap_or_default();
        for (phase, at) in [
            (Phase::DispatchReady, data.dispatch),
            (Phase::MediaBegin, data.media),
            (Phase::MediaStopped, data.stopped),
            (Phase::StoreBegin, data.writing),
            (Phase::StoreReturned, data.written),
            (Phase::SnapshotReturned, data.snapshot),
            (
                if accepted {
                    Phase::SaveAccepted
                } else {
                    Phase::SaveRefused
                },
                Some(processed),
            ),
            (
                if queued {
                    Phase::ReplyQueued
                } else {
                    Phase::QueueFailed
                },
                Some(submitted),
            ),
        ] {
            if let Some(at) = at
                && let Some(start) = self.first(phase)
                && let Some(elapsed) = at.checked_duration_since(start)
            {
                eprintln!(
                    "Hidden view timing stage={phase:?} elapsed_ms={}",
                    elapsed.as_millis()
                );
            }
        }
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
    fn failed_save_marks_never_fabricate_a_store_or_snapshot() {
        let now = Instant::now();
        let trace = Trace::new(Some("--self-test"), now);
        assert!(trace.begin_save());
        let marks = crate::session::SaveMarks {
            dispatch: Some(now),
            media: Some(now),
            stopped: Some(now),
            ..Default::default()
        };
        trace.save_report(Some(marks), now, false, true);
        for stage in [
            Phase::DispatchReady,
            Phase::MediaBegin,
            Phase::MediaStopped,
            Phase::SaveRefused,
            Phase::ReplyQueued,
        ] {
            assert_eq!(trace.first(stage), None);
        }
        for stage in [
            Phase::StoreBegin,
            Phase::StoreReturned,
            Phase::SnapshotReturned,
            Phase::SaveAccepted,
            Phase::QueueFailed,
        ] {
            assert_eq!(trace.first(stage), Some(now));
        }
    }

    #[test]
    fn an_accepted_write_can_still_lose_its_reply() {
        let now = Instant::now();
        let trace = Trace::new(Some("--self-test"), now);
        assert!(trace.begin_save());
        trace.save_report(None, now, true, false);
        assert_eq!(trace.first(Phase::SaveAccepted), None);
        assert_eq!(trace.first(Phase::QueueFailed), None);
        assert_eq!(trace.first(Phase::SaveRefused), Some(now));
        assert_eq!(trace.first(Phase::ReplyQueued), Some(now));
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
