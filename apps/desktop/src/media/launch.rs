//! Keep a keyed stop route from the time an offer is visible until the
//! initiating view acknowledges the exact segment and attempt. Neither
//! offering nor acknowledging starts a device or contacts a recognizer.
use super::hotwords::take_key;
use super::*;

use moteshift_core::handoff::Handoff;
const STALE: &str = "本次启动已过期或已取消，请核对片段后重新选择";
const LOST: &str = "未确认启动，已停止本次处理。已交付的内容无法收回";

pub(super) struct Pending {
    token: String,
    view: u64,
    revision: u64,
    destination: u64,
    generation: Option<u64>,
    key: Value,
    word_token: Value,
    permit: Arc<Permit>,
    handoff: Handoff,
    retained: Option<Arc<Permit>>,
}

impl Pending {
    pub(super) fn deadline_for(&self, job: &str) -> Option<Instant> {
        self.handoff
            .binding()
            .filter(|(id, _)| id == job)
            .map(|_| self.handoff.deadline())
    }
    pub(super) fn valid(&self, s: &Session, route: u64) -> bool {
        self.view == s.view
            && self.revision == s.revision
            && !s.private_context()
            && self.destination == route
            && self.generation.is_none_or(|v| s.inventory.unchanged(v))
            && !self.permit.stopped()
            && self.handoff.valid(Instant::now())
    }

    pub(super) fn link(
        mut self,
        gate: &Gate,
        epoch: u64,
        job: &str,
        attempt: u32,
        worker: &Permit,
    ) -> Result<Self> {
        self.permit = gate.link_take(epoch, &self.permit, worker);
        if self.permit.stopped() || !self.handoff.bind(job, attempt, Instant::now()) {
            self.permit.stop();
            return Err(STALE);
        }
        Ok(self)
    }
}

impl Media {
    pub fn offer_voice(&mut self, s: &Session, r: &Value) -> Result<Value> {
        Self::require_front(s)?;
        self.reserve_voice(s, r)
    }

    fn reserve_voice(&mut self, s: &Session, r: &Value) -> Result<Value> {
        self.expire_launch(s);
        let take = &r["take"];
        let words = &r["wordToken"];
        let dest = self.destination_number();
        if self.launch.is_some()
            || self.streaming()
            || self.has_input()
            || self.editor_busy()
            || self.capture.is_some() && take["type"] != "voice_retry"
            || s.private_context()
            || take["revision"] != s.revision
            || s.store.settings()?.0 != s.revision
            || take["destination"]
                .as_str()
                .and_then(|tag| tag.parse().ok())
                != Some(dest)
            || !matches!(
                take["type"].as_str(),
                Some("voice_start" | "voice_retake" | "voice_retry")
            )
            || !words.is_null() && !self.valid_words(s, words, take)
        {
            return Err(STALE);
        }
        if take["type"] == "voice_start" {
            self.new_slot(true)?;
        } else {
            self.work_room()?;
        }
        let service = self.audio_service(s, take)?;
        let device = !words.is_null()
            || take["type"] != "voice_retry" && s.preferences.microphone == "remote";
        let scope = if device { "@device-launch" } else { "@launch" };
        let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let pending = Pending {
            permit: self
                .gate
                .arm_review(self.entered, &token, scope, &service.id),
            token,
            view: s.view,
            revision: s.revision,
            destination: dest,
            generation: device.then(|| s.inventory.stamp()),
            key: take_key(take),
            word_token: words.clone(),
            handoff: Handoff::offer(Instant::now()),
            retained: None,
        };
        if !pending.valid(s, dest) {
            return Err(STALE);
        }
        let data = json!({"token":pending.token,"take":pending.key,"wordToken":pending.word_token,"remaining":12000});
        self.launch = Some(pending);
        Ok(data)
    }

    pub(super) fn begin_launch(&mut self, s: &Session, r: &Value) -> Result<Pending> {
        let pending = self
            .launch
            .take_if(|p| r["launch"] == p.token && p.handoff.binding().is_none())
            .ok_or(STALE)?;
        if !pending.valid(s, self.destination_number())
            || pending.key != take_key(r)
            || r["confirmed"] != true
            || r["terms"] != !pending.word_token.is_null()
            || r["wordReview"]["token"] != pending.word_token
        {
            pending.permit.stop();
            self.drop_words(&json!({"token":pending.word_token}));
            return Err(STALE);
        }
        Ok(pending)
    }

    pub(super) fn launch_valid(&self, s: &Session) -> bool {
        self.launch
            .as_ref()
            .is_some_and(|p| p.valid(s, self.destination_number()))
    }

    pub(super) fn stage_take(&mut self, session: &Session, r: &Value) -> Result<Option<String>> {
        if !matches!(r["type"].as_str(), Some("voice_start" | "voice_retake")) {
            return Err(STALE);
        }
        if self.capture.is_some() {
            return Err("当前仍在收音");
        }
        let launch = self.begin_launch(session, r)?;
        let (service, hints) = self.audio_target(session, r)?;
        let endpoint = self.endpoint(session, r)?;
        let p = &session.preferences;
        let id = if r["type"] == "voice_retake" {
            self.retake(session, r["job"].as_str().ok_or(STALE)?, hints)?
        } else {
            self.append(session, service, hints, String::new())?
        };
        let slot = &self.slots[self.index(&id)?];
        let linked = launch.link(&self.gate, self.entered, &id, slot.attempt, &slot.token);
        let pending = match linked {
            Ok(pending) => pending,
            Err(e) => {
                self.cancel_take(&id);
                return Err(e);
            }
        };
        if p.microphone == "remote" {
            self.meter.reset();
        }
        self.capture = Some(id.clone());
        if let Some(endpoint) = endpoint {
            self.arm_panel(session, &id, endpoint)?;
            self.launch = Some(pending);
            return Ok(None);
        }
        self.phase = "connecting".into();
        self.label = "准备收音".into();
        self.launch = Some(pending);
        Ok(Some(id))
    }

    pub(super) fn stage_retry(&mut self, session: &Session, r: &Value) -> Result<Source> {
        let job = r["job"]
            .as_str()
            .filter(|_| r["type"] == "voice_retry")
            .ok_or(STALE)?;
        let mut launch = self.begin_launch(session, r)?;
        let (service, hotwords) = self.audio_target(session, r)?;
        self.work_room()?;
        let s = self
            .slots
            .iter_mut()
            .find(|s| s.job == job)
            .ok_or("片段不存在")?;
        if s.token.stopped() || s.revision != session.revision || s.failure.is_none() {
            return Err("请重说这一段");
        }
        let bytes = s.sample.clone().ok_or("音频未保留，请重说")?;
        let attempt = s.attempt.checked_add(1).ok_or("重试已失效")?;
        let token = self.gate.arm_take(self.entered, job, &service.id, attempt);
        if token.stopped() {
            return Err("处理已取消");
        }
        launch.handoff.restrict(s.started + KEEP);
        let mut pending = launch.link(&self.gate, self.entered, job, attempt, &token)?;
        // The original, already retained sample has its own scope.
        // Losing a start receipt can stop the upload without renewing
        // the recording's lifetime or cancelling an unrelated attempt.
        let retained = self.gate.arm(self.entered, job, &service.id);
        if retained.stopped() || s.started.elapsed() >= KEEP || s.token.stopped() {
            return Err(STALE);
        }
        pending.retained = Some(retained);
        s.ticket = self.book.retry(s.ticket).ok_or("重试已失效")?;
        s.token.stop();
        s.token = token;
        s.service = service;
        s.wait = None;
        s.hints.clear();
        s.timing.transfer = None;
        s.failure = None;
        s.attempt = attempt;
        self.launch = Some(pending);
        Ok(Source::Audio { bytes, hotwords })
    }

    pub(super) fn launch_receipt(&mut self, s: &Session) -> Result<Value> {
        self.expire_launch(s);
        let p = self.launch.as_ref().ok_or(STALE)?;
        let (job, attempt) = p.handoff.binding().ok_or(STALE)?;
        let mut data = self.state();
        data["handoff"] = json!({"token":p.token,"job":job,"attempt":attempt});
        Ok(data)
    }

    pub fn handoff_voice(&mut self, s: &Session, r: &Value) -> Result<Value> {
        self.finalize_handoff(s, r, Instant::now)
    }

    fn finalize_handoff(
        &mut self,
        s: &Session,
        r: &Value,
        now: impl FnOnce() -> Instant,
    ) -> Result<Value> {
        self.expire_launch(s);
        let offer = self
            .launch
            .as_mut()
            .filter(|p| r["token"] == p.token)
            .ok_or(STALE)?;
        let job = r["job"].as_str().ok_or(STALE)?;
        let attempt = r["attempt"]
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or(STALE)?;
        if !self
            .slots
            .iter()
            .any(|v| v.job == job && v.attempt == attempt)
            || !offer
                .handoff
                .binding()
                .is_some_and(|(id, n)| id == job && *n == attempt)
            || !self
                .gate
                .acknowledge(&offer.permit, || offer.handoff.accept(job, attempt, now()))
        {
            return Err(STALE);
        }
        // The job's independent permit remains addressable by job id.
        self.launch = None;
        Ok(Value::Null)
    }

    pub(super) fn launch_deadline(&self) -> Option<Instant> {
        self.launch.as_ref().map(|p| p.handoff.deadline())
    }

    pub(super) fn expire_launch(&mut self, s: &Session) {
        if self
            .launch
            .as_ref()
            .is_some_and(|p| !p.valid(s, self.destination_number()))
        {
            self.cancel_launch(s);
        }
    }

    pub(super) fn forget_service_launch(&mut self, s: &Session, service: &str) {
        if self
            .launch
            .as_ref()
            .is_some_and(|p| p.key["service"] == service)
        {
            self.cancel_launch(s);
        }
    }

    pub fn drop_launch(&mut self, s: &Session, r: &Value) -> bool {
        if self.launch.as_ref().is_none_or(|p| p.token != r["token"]) {
            return false;
        }
        self.cancel_launch(s)
    }

    fn cancel_launch(&mut self, s: &Session) -> bool {
        let Some(mut p) = self.launch.take() else {
            return false;
        };
        p.permit.stop();
        self.drop_words(&json!({"token":p.word_token}));
        let Some((job, attempt)) = p.handoff.cancel() else {
            return false;
        };
        let Some(slot) = self
            .slots
            .iter_mut()
            .find(|v| v.job == job && v.attempt == attempt)
        else {
            return false;
        };
        if self.capture.as_ref() == Some(&job) {
            if self.computer.is_some() {
                self.end_panel(s, LOST);
            } else {
                self.capture = None;
                self.level = 0;
                self.cancel_take(&job);
                self.label = if s.call(json!({"type":"voice_cancel","job":job})).is_ok() {
                    LOST
                } else {
                    "未确认停止遥控器，请使用托盘急停。已拒绝本段"
                }
                .into();
            }
        } else if slot.retaking {
            self.cancel_take(&job);
        } else if self.book.preview(slot.ticket).is_none() {
            self.book.fail(slot.ticket);
            slot.hints.clear();
            slot.wait = None;
            if let Some(retained) = p.retained.filter(|t| {
                !t.stopped()
                    && !s.private_context()
                    && s.view == p.view
                    && s.revision == p.revision
                    && s.revision == slot.revision
                    && s.store.settings().is_ok_and(|(v, _)| v == s.revision)
                    && slot.sample.is_some()
                    && slot.started.elapsed() < KEEP
            }) {
                slot.token = retained;
                slot.failure.get_or_insert(LOST);
            } else {
                slot.sample = None;
                slot.failure = Some(LOST);
            }
            if self.capture.is_none() {
                self.label = LOST.into();
            }
        }
        true
    }
}

#[cfg(test)]
mod tests;
