//! One deliberately armed remote take. This path has no network callback.
//! Valid audio becomes a memory-only segment until a second foreground review.
use super::*;

pub use moteshift_core::standby::{Stage, Wait};
impl Segment {
    pub(super) fn cutoff(&self) -> Instant {
        self.wait
            .as_ref()
            .map_or(self.started + Duration::from_secs(190), |w| w.deadline())
    }
    pub(super) fn deferred(&self) -> bool {
        self.wait.is_some()
            && self.sample.is_some()
            && self.failure.is_some()
            && !self.token.stopped()
            && self.started.elapsed() < KEEP
    }
}

impl Media {
    pub fn standby_check(&self, session: &Session, seconds: u64) -> Result<()> {
        Wait::new(seconds, Instant::now())?;
        if !session.inventory.verified()
            || session.preferences.microphone != "remote"
            || self.destination_active()
            || self.needs_foreground()
            || !session.monitored
            || session.private_context()
            || session.store.settings()?.0 != session.revision
            || session.testing
        {
            return Err("请确认使用遥控器，系统会话保护已就绪，其他操作已结束");
        }
        self.new_slot(false)?;
        selected(session, "asr")?;
        Ok(())
    }
    pub fn standby(&mut self, session: &Session, seconds: u64, epoch: u64) -> Result<String> {
        self.standby_check(session, seconds)?;
        Self::require_front(session)?;
        let wait = Wait::new(seconds, Instant::now())?;
        self.close_group();
        self.entered = epoch;
        let job = self.append(session, selected(session, "asr")?, vec![], String::new())?;
        let pos = self.index(&job)?;
        self.slots[pos].wait = Some(wait);
        self.meter.reset();
        self.capture = Some(job.clone());
        self.phase = "connecting".into();
        self.label = "正在核对遥控器".into();
        if !session.inventory.verified()
            || self.slots[pos].token.stopped()
            || session
                .call(json!({"type":"voice_start","source":"remote","job":job,"wait":seconds}))
                .is_err()
        {
            self.cancel_standby(session, &job);
            return Err("无法开始等待，请重新核对蓝牙和前台权限");
        }
        Ok(job)
    }
    pub fn standby_state(&self, job: &str) -> Stage {
        let Some(s) = self.slots.iter().find(|s| s.job == job) else {
            return Stage::Ended;
        };
        if s.deferred() {
            return Stage::Review;
        }
        if self.capture.as_deref() == Some(job)
            && !s.token.stopped()
            && let Some(w) = &s.wait
        {
            return w.phase();
        }
        Stage::Ended
    }
    pub fn cancel_standby(&mut self, session: &Session, job: &str) {
        if self.capture.as_deref() == Some(job) {
            self.capture = None;
            self.level = 0;
            self.remove(job);
            let _ = session.call(json!({"type":"voice_cancel","job":job}));
        } else if self.slots.iter().any(|s| s.job == job && s.wait.is_some()) {
            self.remove(job);
        }
        self.label = "等待已结束，未发送声音".into();
    }
    pub(super) fn retain_standby(
        &mut self,
        session: &Session,
        job: &str,
        bytes: Vec<u8>,
    ) -> Result<bool> {
        let i = self.index(job)?;
        let s = &mut self.slots[i];
        if s.token.stopped()
            || s.revision != session.revision
            || session.private_context()
            || !session.store.settings().is_ok_and(|(v, _)| v == s.revision)
            || s.wait.as_mut().is_none_or(|w| !w.seal(Instant::now()))
            || !complete_remote_pcm(&bytes)
            || s.seal_input(session).is_err()
            || !self.gate.finish_take(&s.token)
        {
            self.cancel_standby(session, job);
            return Err("本次等待已取消或未收到完整语音");
        }
        s.timing.duration = Some(bytes.len() as u64 / 32);
        s.started = Instant::now();
        s.sample = Some(Arc::new(bytes));
        self.book.fail(s.ticket);
        s.failure = Some("尚未交给识别服务。请在录音结束后 5 分钟内核对。");
        self.label = "收到一段录音，等待你确认识别".into();
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    fn arm(m: &mut Media, s: &Session) -> Result<String> {
        let id = m.append(s, selected(s, "asr")?, vec![], String::new())?;
        let index = m.index(&id)?;
        m.slots[index].wait = Some(Wait::new(900, Instant::now())?);
        m.capture = Some(id.clone());
        Ok(id)
    }
    fn report(m: &mut Media, s: &Session, id: &str, phase: &str) -> Result<()> {
        assert!(m.native_event(s, &json!({"type":"capture","job":id,"phase":phase}), |_| {})?);
        Ok(())
    }
    fn packet(job: &str) -> Value {
        json!({"type":"pcm","job":job,"data":STANDARD.encode([2u8;480])})
    }

    #[test]
    fn a_partial_or_oversize_remote_packet_is_never_reviewable() -> Result<()> {
        for length in [478, 482, 958, 4334 * 480] {
            fixture(|m, s| {
                let id = arm(m, s)?;
                for phase in ["ready", "starting", "listening"] {
                    report(m, s, &id, phase)?;
                }
                let data = json!({"type":"pcm","job":id,"data":STANDARD.encode(vec![1u8;length])});
                let result = m.native_event(s, &data, |_| panic!("no upload"));
                assert!(result.is_err(), "accepted {length} bytes");
                assert_eq!(m.standby_state(&id), Stage::Ended);
                assert!(!m.capturing() && m.workers.is_empty() && m.slots.is_empty());
                assert!(!m.native_event(s, &packet(&id), |_| panic!("late"))?);
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn a_complete_take_keeps_the_first_and_last_samples_in_order() -> Result<()> {
        fixture(|m, s| {
            let id = arm(m, s)?;
            for phase in ["ready", "starting", "listening"] {
                report(m, s, &id, phase)?;
            }
            let pcm: Vec<u8> = (-240i16..240).flat_map(i16::to_le_bytes).collect();
            let data = json!({"type":"pcm","job":id,"data":STANDARD.encode(&pcm)});
            assert!(m.native_event(s, &data, |_| panic!("no upload"))?);
            assert_eq!(m.standby_state(&id), Stage::Review);
            assert_eq!(m.slots[0].sample.as_deref(), Some(&pcm));
            assert_eq!(m.state()["rows"][0]["time"]["audio"], 30);
            assert!(m.workers.is_empty());
            Ok(())
        })
    }

    #[test]
    fn unplug_at_pcm_seal_discards_only_an_unfinished_remote_take() -> Result<()> {
        for changed in [true, false] {
            fixture(|m, s| {
                let id = arm(m, s)?;
                for phase in ["ready", "starting", "listening"] {
                    report(m, s, &id, phase)?;
                }
                s.replace_draft("编辑中的其他文字".into(), false)?;
                if changed {
                    s.inventory.changes.announce();
                }
                let result =
                    m.native_event(s, &packet(&id), |_| panic!("no recognition on standby"));
                assert_eq!(result.is_err(), changed);
                if !changed {
                    s.inventory.changes.announce();
                }
                m.gate.remote_change();
                s.inventory.pending();
                m.remote_change(s);
                assert_eq!(
                    m.standby_state(&id),
                    if changed { Stage::Ended } else { Stage::Review }
                );
                assert_eq!(s.scratch, "编辑中的其他文字");
                assert!(m.workers.is_empty());
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn a_completed_utterance_remains_local_and_has_no_implicit_upload() -> Result<()> {
        fixture(|m, s| {
            assert!(m.standby(s, 900, 0).is_err());
            let id = arm(m, s)?;
            for phase in ["connecting", "ready", "starting", "listening", "listening"] {
                report(m, s, &id, phase)?;
            }
            let data = packet(&id);
            assert!(m.native_event(s, &data, |_| {})?);
            assert!(!m.native_event(s, &data, |_| {})?);
            assert_eq!(m.standby_state(&id), Stage::Review);
            let state = m.state();
            assert!(state["rows"][0]["deferred"] == true && state["rows"][0]["retry"] == true);
            assert!(state["rows"][0]["time"]["pressFrame"].is_number());
            assert!(state["rows"][0]["time"]["response"].is_null());
            assert_eq!(state["rows"][0]["time"]["audio"], 15);
            assert!(!state.to_string().contains(&STANDARD.encode([2u8; 20])));
            assert!(m.workers.is_empty() && s.scratch.is_empty());
            assert!(m.handle(s,&json!({"type":"voice_retry","job":id,"revision":s.revision,"service":"local-asr","attempt":1}),|_|{}).is_err());
            assert_eq!(m.standby_state(&id), Stage::Review);
            m.slots[0].started = Instant::now() - KEEP;
            m.expire(s);
            assert_eq!(m.standby_state(&id), Stage::Ended);
            assert!(m.slots[0].sample.is_none());
            assert_eq!(m.state()["rows"][0]["retry"], false);
            Ok(())
        })
    }

    #[test]
    fn interruptions_before_and_after_release_retire_the_original_attempt() -> Result<()> {
        for sequence in [
            "before",
            "late",
            "lost_edge",
            "removed",
            "expired",
            "lock",
            "stale",
        ] {
            fixture(|m, s| {
                let id = arm(m, s)?;
                report(m, s, &id, "ready")?;
                if sequence == "expired" {
                    m.slots[0].wait =
                        Some(Wait::new(900, Instant::now() - Duration::from_secs(90))?);
                    m.expire(s);
                } else if sequence == "lost_edge" {
                    report(m, s, &id, "listening")?;
                } else {
                    report(m, s, &id, "starting")?;
                    report(m, s, &id, "listening")?;
                }
                match sequence {
                    "before" => m.cancel_standby(s, &id),
                    "late" => m.gate.revoke(),
                    "removed" => report(m, s, &id, "cancelled")?,
                    "stale" => s.revision += 1,
                    "lock" => {
                        m.native_event(s, &packet(&id), |_| {})?;
                        m.stop(s, false);
                    }
                    _ => {}
                }
                let _ = m.native_event(s, &packet(&id), |_| {});
                assert_eq!(m.standby_state(&id), Stage::Ended, "{sequence}");
                assert!(m.slots.iter().all(|slot| slot.sample.is_none()));
                assert!(m.workers.is_empty() && s.scratch.is_empty());
                Ok(())
            })?;
        }
        Ok(())
    }
}
