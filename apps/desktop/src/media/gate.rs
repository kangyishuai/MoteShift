//! Interrupt live uploads as soon as a stop is observed, including while the
//! application thread is inside a native credential prompt. No I/O under lock.
use super::Cancel;
use std::sync::{
    Arc, Mutex, Weak,
    atomic::{AtomicBool, AtomicU32, Ordering},
};

#[derive(Default)]
struct State {
    epoch: u64,
    speech: u64,
    jobs: Vec<Weak<Permit>>,
}

#[derive(Default, Clone)]
pub struct Gate(Arc<Mutex<State>>);

pub(super) struct Permit {
    job: String,
    service: String,
    related: Option<String>,
    cancel: Cancel,
    attempt: AtomicU32,
    discarded: AtomicBool,
}
impl Permit {
    pub(super) fn discarded(&self) -> bool {
        self.discarded.load(Ordering::Acquire)
    }
}

impl std::ops::Deref for Permit {
    type Target = Cancel;
    fn deref(&self) -> &Cancel {
        &self.cancel
    }
}

impl Gate {
    pub fn epoch(&self) -> u64 {
        self.0.lock().map_or(u64::MAX, |g| g.epoch)
    }

    pub fn speech_epoch(&self) -> u64 {
        self.0.lock().map_or(u64::MAX, |g| g.speech)
    }
    pub(super) fn speech_allowed(&self, stamp: u64) -> bool {
        stamp != u64::MAX && self.speech_epoch() == stamp
    }
    pub fn revoke_speech(&self) {
        let mut state = self.0.lock().unwrap_or_else(|p| p.into_inner());
        state.speech = state.speech.saturating_add(1);
        for p in state.jobs.iter().filter_map(Weak::upgrade) {
            if p.job.starts_with("tts-") {
                p.stop();
            }
        }
    }
    pub(super) fn arm(&self, epoch: u64, job: &str, service: &str) -> Arc<Permit> {
        self.register(epoch, job, service, None, Cancel::default(), 0)
    }
    /// Only a live take accepts cancellation from a segment button.
    /// Successful completion and retained failures keep their own data
    /// permissions but are no longer in-flight attempts.
    pub(super) fn arm_take(
        &self,
        epoch: u64,
        job: &str,
        service: &str,
        attempt: u32,
    ) -> Arc<Permit> {
        self.register(epoch, job, service, None, Cancel::default(), attempt)
    }
    pub(super) fn finish_take(&self, p: &Permit) -> bool {
        let Ok(_guard) = self.0.lock() else {
            p.stop();
            return false;
        };
        p.attempt.store(0, Ordering::Release);
        !p.stopped()
    }

    // During confirmation the UI knows the preview ID before it can know
    // the native job ID. Both must revoke exactly the same pending writes.
    pub(super) fn continue_stream(&self, epoch: u64, preview: &Permit, job: &str) -> Arc<Permit> {
        self.register(epoch, job, "@realtime", None, preview.cancel.clone(), 1)
    }

    pub(super) fn arm_review(
        &self,
        epoch: u64,
        token: &str,
        scope: &str,
        service: &str,
    ) -> Arc<Permit> {
        self.register(
            epoch,
            token,
            scope,
            Some(service.to_owned()),
            Cancel::default(),
            0,
        )
    }

    // Publish the alias before checking the old permit. A cancel observed
    // on either side of registration must reach the same worker.
    pub(super) fn link_take(&self, epoch: u64, old: &Permit, actual: &Permit) -> Arc<Permit> {
        let alias = self.register(
            epoch,
            &old.job,
            &old.service,
            old.related.clone(),
            actual.cancel.clone(),
            0,
        );
        if old.stopped() || old.related.as_deref() != Some(actual.service.as_str()) {
            alias.stop();
        }
        alias
    }

    // Linearize receipt and cancellation on the same lock. The live job
    // keeps its ordinary kill switch even after its offer is detached.
    // Only a local, nonblocking handoff may run here. Check the clock
    // after taking the same lock used by an incoming cancellation.
    pub(super) fn acknowledge(&self, alias: &Arc<Permit>, accept: impl FnOnce() -> bool) -> bool {
        let Ok(mut state) = self.0.lock() else {
            return false;
        };
        let candidate = Arc::downgrade(alias);
        let Some(index) = state.jobs.iter().position(|p| p.ptr_eq(&candidate)) else {
            return false;
        };
        if alias.stopped() {
            return false;
        }
        if !accept() {
            // The original attempt lost its deadline while this receipt
            // was being checked. Revoke before returning to UI cleanup.
            alias.stop();
            return false;
        }
        state.jobs.remove(index);
        true
    }

    fn register(
        &self,
        epoch: u64,
        job: &str,
        service: &str,
        related: Option<String>,
        cancel: Cancel,
        attempt: u32,
    ) -> Arc<Permit> {
        let permit = Arc::new(Permit {
            job: job.into(),
            service: service.into(),
            related,
            cancel,
            attempt: AtomicU32::new(attempt),
            discarded: AtomicBool::new(false),
        });
        if let Ok(mut state) = self.0.lock()
            && state.epoch == epoch
            && epoch != u64::MAX
        {
            state.jobs.retain(|j| j.strong_count() > 0);
            if state.jobs.len() < 32 {
                state.jobs.push(Arc::downgrade(&permit));
                return permit;
            }
        }
        permit.stop();
        permit
    }

    fn invalidate(&self, all: bool, matching: impl Fn(&Permit) -> bool) {
        let mut state = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if all {
            state.epoch = state.epoch.saturating_add(1);
            state.speech = state.speech.saturating_add(1);
        }
        for current in state.jobs.iter().filter_map(Weak::upgrade) {
            if all || matching(&current) {
                current.stop();
            }
        }
    }

    // Serialize one in-memory change with cancellation. Never call native
    // APIs or perform I/O in this closure.
    pub(super) fn commit_local<T>(
        &self,
        permit: &Permit,
        apply: impl FnOnce() -> moteshift::storage::Result<T>,
    ) -> moteshift::storage::Result<T> {
        let _lock = self.0.lock().map_err(|_| "已停止本机操作")?;
        if permit.stopped() {
            return Err("已停止本机操作");
        }
        let result = apply();
        permit.stop();
        result
    }

    pub fn remote_change(&self) {
        self.invalidate(false, |p| {
            matches!(
                p.service.as_str(),
                "@battery"
                    | "@soundcheck"
                    | "@realtime"
                    | "@stream-preview"
                    | "@practice-report"
                    | "@equipment"
                    | "@window-list"
                    | "@segments"
                    | "@hotwords"
                    | "@device-launch"
            )
        });
    }

    pub fn revoke(&self) {
        self.invalidate(true, |_| true);
    }

    pub fn incoming(&self, r: &serde_json::Value) {
        if matches!(
            r["type"].as_str(),
            Some(
                "voice_edit"
                    | "voice_undo"
                    | "voice_cancel"
                    | "voice_discard"
                    | "voice_start"
                    | "voice_retake"
                    | "voice_retry"
                    | "voice_leave"
                    | "voice_split"
                    | "voice_group"
                    | "voice_adopt"
                    | "voice_group_adopt"
                    | "segments_review"
                    | "draft"
                    | "undo_draft"
                    | "correct_apply"
                    | "peer_adopt"
                    | "ime_adopt"
            )
        ) {
            self.invalidate(false, |p| p.service == "@segments");
        }
        if matches!(
            r["type"].as_str(),
            Some("ime_begin" | "ime_adopt" | "editor_begin")
        ) {
            self.invalidate(false, |p| {
                matches!(p.service.as_str(), "@history" | "@prompt")
            });
        }
        if matches!(
            r["type"].as_str(),
            Some(
                "voice_leave"
                    | "draft"
                    | "correct_apply"
                    | "undo_draft"
                    | "voice_group"
                    | "voice_adopt"
                    | "voice_group_adopt"
                    | "peer_adopt"
            )
        ) {
            self.invalidate(false, |p| {
                matches!(
                    p.service.as_str(),
                    "@realtime" | "@stream-preview" | "@editor" | "@history" | "@prompt"
                )
            });
        }
        match r["type"].as_str() {
            Some("lock" | "private" | "emergency" | "rollback" | "import_apply" | "save") => {
                self.revoke()
            }
            Some("voice_offer_drop") => self.invalidate(false, |p| {
                matches!(p.service.as_str(), "@launch" | "@device-launch") && r["token"] == p.job
            }),
            Some("hotwords_drop") => {
                self.invalidate(false, |p| p.service == "@hotwords" && r["token"] == p.job)
            }
            Some("prompt_drop") => {
                self.invalidate(false, |p| p.service == "@prompt" && r["token"] == p.job)
            }
            Some("prompt_preview") => self.invalidate(false, |p| p.service == "@prompt"),
            Some("history_drop") => {
                self.invalidate(false, |p| p.service == "@history" && r["token"] == p.job)
            }
            Some("history_open" | "history_save_review") => {
                self.invalidate(false, |p| p.service == "@history")
            }
            Some("segments_drop") => {
                self.invalidate(false, |p| p.service == "@segments" && r["token"] == p.job)
            }
            Some("switch_list") => self.invalidate(false, |p| p.service == "@window-list"),
            Some("switch_drop") => self.invalidate(false, |p| {
                p.service == "@window-list" && r["token"] == p.job
            }),
            Some("restore_drop") => {
                self.invalidate(false, |p| p.service == "@restore" && r["token"] == p.job)
            }
            Some("dictionary_drop") => {
                self.invalidate(false, |p| p.service == "@dictionary" && r["token"] == p.job)
            }
            Some("equipment_drop") => {
                self.invalidate(false, |p| p.service == "@equipment" && r["token"] == p.job)
            }
            Some("soundcheck_drop") => {
                self.invalidate(false, |p| p.service == "@soundcheck" && r["token"] == p.job)
            }
            Some("battery_drop") => {
                self.invalidate(false, |p| p.service == "@battery" && r["token"] == p.job)
            }
            Some("editor_drop") => {
                self.invalidate(false, |p| p.service == "@editor" && r["token"] == p.job)
            }
            Some("live_drop") => self.invalidate(false, |p| {
                p.service == "@stream-preview" && r["token"] == p.job
            }),
            Some("tts_unlist") => {
                self.invalidate(false, |p| p.service == "@speakers" && r["list"] == p.job)
            }
            Some("tts_drop") => {
                self.invalidate(false, |p| p.job.starts_with("tts-") && r["job"] == p.job)
            }
            Some(
                "speech_stop" | "live_prepare" | "live_confirm" | "voice_start" | "voice_begin"
                | "voice_retake" | "speak" | "peer_stop" | "ime_begin" | "cable_start"
                | "standby_open" | "draft" | "undo_draft" | "voice_adopt" | "voice_group_adopt"
                | "correct_apply" | "peer_adopt",
            ) => self.revoke_speech(),
            Some("voice_unlist") => {
                self.invalidate(false, |p| p.service == "@microphone" && r["list"] == p.job)
            }
            Some("ime_drop") => {
                self.invalidate(false, |p| p.service == "@ime" && r["token"] == p.job)
            }
            Some("update_drop") => {
                self.invalidate(false, |p| p.service == "@update" && r["token"] == p.job)
            }
            Some("practice_start") => self.invalidate(false, |p| p.service == "@practice-report"),
            Some("diagnostic_drop") => self.invalidate(false, |p| {
                matches!(p.service.as_str(), "@report" | "@practice-report") && r["token"] == p.job
            }),
            Some("destination_cancel") => self.invalidate(false, |p| {
                p.service == "@return-window" && r["token"] == p.job
            }),
            Some("voice_leave" | "destination_clear") => {
                self.revoke_speech();
                self.invalidate(false, |p| {
                    matches!(
                        p.service.as_str(),
                        "@return-window"
                            | "@ime"
                            | "@microphone"
                            | "@hotwords"
                            | "@launch"
                            | "@device-launch"
                    )
                });
            }
            Some("voice_cancel" | "voice_discard") => {
                self.invalidate(false, |p| {
                    let n = p.attempt.load(Ordering::Acquire);
                    // A recording (including a retake) has a fresh job
                    // and ordinal 1. Retried uploads share the job id.
                    let matches = r["job"] == p.job
                        && n != 0
                        && (r["attempt"] == n
                            || r["type"] == "voice_cancel" && r["attempt"].is_null() && n == 1);
                    if matches && r["type"] == "voice_discard" {
                        p.discarded.store(true, Ordering::Release);
                    }
                    matches
                })
            }
            Some("service_stop") => self.invalidate(false, |p| {
                r["job"] == p.job && p.attempt.load(Ordering::Acquire) == 0
            }),
            Some("vault_save" | "vault_remove") if r["confirmed"] == true => {
                self.invalidate(false, |p| {
                    p.related.as_ref().is_some_and(|id| r["id"] == *id)
                        || r["type"] == "vault_remove" && r["id"] == p.service
                })
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn an_unrelated_cancellation_cannot_consume_an_equipment_or_word_preview() {
        let gate = Gate::default();
        let audio = gate.arm(gate.epoch(), "same", "@equipment");
        let words = gate.arm(gate.epoch(), "same", "@dictionary");
        gate.incoming(&json!({"type":"diagnostic_drop","token":"same"}));
        assert!(!audio.stopped() && !words.stopped());
        gate.incoming(&json!({"type":"dictionary_drop","token":"same"}));
        assert!(!audio.stopped() && words.stopped());
        gate.incoming(&json!({"type":"equipment_drop","token":"same"}));
        assert!(audio.stopped());
    }
    #[test]
    fn urgent_stop_reaches_workers_before_the_dispatcher_returns() {
        let g = Gate::default();
        let stamp = g.epoch();
        let a = g.arm(stamp, "a", "one");
        let b = g.arm(stamp, "b", "two");
        g.incoming(&json!({"type":"service_stop","job":"a"}));
        assert!(a.stopped() && !b.stopped());
        let next = g.arm(stamp, "c", "one");
        g.incoming(&json!({"type":"vault_remove","id":"one","confirmed":true}));
        assert!(next.stopped() && !b.stopped());
        let other = g.clone();
        let thread = std::thread::spawn(move || other.revoke());
        assert!(thread.join().is_ok());
        assert!(b.stopped());
        assert!(g.arm(stamp, "late", "two").stopped());
        for _ in 0..100 {
            assert!(!g.arm(g.epoch(), "new", "two").stopped());
        }
    }
}
