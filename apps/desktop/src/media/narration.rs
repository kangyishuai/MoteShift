//! A short-lived selection, a single synthesis request and an independent
//! local playback decision. Audio bytes are never UI data.
use super::*;
use moteshift::services::{Speech, check_speech};
use zeroize::Zeroizing;

const STALE: &str = "朗读授权已失效，请重新选择文字和服务";
const WAIT: &str = "请先结束当前播放、生成或收音，再核对朗读";
const STOPPED: &str = "已停止本机朗读，已经发给服务的文字无法收回。";
const REVIEW: Duration = Duration::from_secs(60);
const TICK: Duration = Duration::from_millis(120);

pub struct Generated {
    job: String,
    ready: Instant,
    result: Result<(Speech, Measurement)>,
}

enum Phase {
    Preview,
    Request,
    Ready(Speech),
    Playing(Box<speaker::Playback>),
}

struct Entry {
    token: String,
    view: u64,
    revision: u64,
    span: Scope,
    route: u64,
    service: Service,
    voice: String,
    credential: bool,
    permit: Arc<Permit>,
    until: Instant,
    phase: Phase,
    outputs: Option<Outputs>,
}
impl Drop for Entry {
    fn drop(&mut self) {
        self.permit.stop();
    }
}

impl Entry {
    fn status(&self) -> Value {
        let (phase, ms) = match &self.phase {
            Phase::Preview => ("preview", None),
            Phase::Request => ("request", None),
            Phase::Ready(clip) => ("ready", Some(clip.duration_ms())),
            Phase::Playing(_) => ("playing", None),
        };
        json!({"phase":phase,"job":self.token,"service":self.service.name,"voice":self.voice,"duration":ms})
    }
    fn valid(&self, s: &Session, route: u64) -> bool {
        !s.private_context()
            && self.view == s.view
            && self.revision == s.revision
            && self.route == route
            && Instant::now() < self.until
            && !self.permit.stopped()
            && self.span.fragment(s).is_ok()
            && s.preferences.selected.get("tts") == Some(&self.service.id)
            && s.preferences.services.contains(&self.service)
    }
    fn exact(&self, s: &Session, route: u64, r: &Value) -> Result<()> {
        if self.token != r["job"]
            || !self.valid(s, route)
            || s.store.settings()?.0 != self.revision
            || r["revision"] != self.revision
            || selected(s, "tts")? != self.service
            || Scope::read(s, &r["span"])? != self.span
        {
            return Err(STALE);
        }
        Ok(())
    }
    fn requested(&self, s: &Session, route: u64, r: &Value) -> Result<()> {
        self.exact(s, route, r)?;
        if !matches!(self.phase, Phase::Preview)
            || r["confirmed"] != true
            || r["voice"] != self.voice
            || r["service"] != self.service.id
            || r["credential"] != self.credential
        {
            return Err(STALE);
        }
        Ok(())
    }
    fn playback_target(&mut self, r: &Value) -> Result<(speaker::Choice, Arc<Permit>)> {
        if r["confirmed"] != true || !matches!(self.phase, Phase::Ready(_)) {
            return Err(STALE);
        }
        let mut list = self.outputs.take_if(|v| v.matches(r)).ok_or(STALE)?;
        let i = list
            .items
            .iter()
            .position(|d| d.ticket == r["ticket"] && d.label == r["label"])
            .ok_or(STALE)?;
        Ok((list.items.swap_remove(i), list.permit))
    }
}

struct Outputs {
    id: String,
    permit: Arc<Permit>,
    items: Vec<speaker::Choice>,
}
impl Outputs {
    fn matches(&self, r: &Value) -> bool {
        !self.permit.stopped() && r["list"] == self.id
    }
}

#[derive(Default)]
pub(super) struct Narration {
    current: Option<Entry>,
    worker: Option<String>,
    notice: Option<&'static str>,
    tick: Option<Instant>,
    system: bool,
}
impl Narration {
    pub(super) fn state(&self) -> Value {
        if let Some(e) = &self.current {
            return e.status();
        }
        json!({"phase":"idle","notice":self.notice,"waiting":self.worker.is_some()})
    }
    pub(super) fn busy(&self) -> bool {
        self.current.is_some()
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.current.as_ref().map(|e| e.until)
    }
    fn clear(&mut self, notice: Option<&'static str>) {
        self.current = None;
        self.tick = None;
        self.notice = notice;
    }
    pub(super) fn expire(&mut self, s: &Session, route: u64) {
        if self.current.as_ref().is_some_and(|e| !e.valid(s, route)) {
            self.clear(Some(STALE));
        }
    }
    pub(super) fn system_started(&mut self) {
        self.system = true;
        self.notice = None;
    }
    fn halt(&mut self, silent: bool, stop: impl FnOnce() -> Result<Value>) -> Result<()> {
        let notice = (!silent && self.busy()).then_some(STOPPED);
        self.clear(notice);
        if self.system {
            if !stop().is_ok_and(|v| v["ok"] == true) {
                let reason = "系统尚未确认停读，请再点停读，确认安静后再继续";
                self.notice = Some(reason);
                return Err(reason);
            }
            self.system = false;
        }
        Ok(())
    }
    pub(super) fn stop(&mut self, s: &Session, silent: bool) -> Result<()> {
        self.halt(silent, || s.call(json!({"type":"speech_stop"})))
    }
}

impl Media {
    pub fn speech_active(&self) -> bool {
        self.narration.busy() || self.narration.system
    }
    pub fn stop_reading(&mut self, s: &Session) -> Result<()> {
        self.narration.stop(s, false)
    }
    pub fn clear_outputs(&mut self, r: &Value) {
        if let Some(e) = self
            .narration
            .current
            .as_mut()
            .filter(|e| r["job"] == e.token)
            && let Some(v) = e.outputs.take_if(|v| r["list"] == v.id)
        {
            v.permit.stop();
        }
    }
    pub fn clear_speech_preview(&mut self, r: &Value) {
        if self
            .narration
            .current
            .as_ref()
            .is_some_and(|e| r["job"] == e.token && matches!(e.phase, Phase::Preview))
        {
            self.narration.clear(None);
        }
    }
    pub fn playback_tick(&self) -> Option<Instant> {
        self.narration.tick
    }
    pub fn keep_playing(&mut self, s: &Session) -> bool {
        if self.narration.tick.is_none_or(|t| Instant::now() < t) {
            return false;
        }
        let route = self.destination_number();
        let decision = (|| {
            let entry = self.narration.current.as_mut().ok_or(STALE)?;
            if !entry.valid(s, route) || s.store.settings()?.0 != entry.revision {
                return Err(STALE);
            }
            Self::require_front(s)?;
            let Phase::Playing(active) = &mut entry.phase else {
                return Err(STALE);
            };
            active.poll()
        })();
        match decision {
            Ok(false) => {
                self.narration.tick = Some(Instant::now() + TICK);
                false
            }
            Ok(true) => {
                self.narration.clear(Some("本机已播放完合成语音。"));
                true
            }
            Err(e) => {
                self.narration.clear(Some(e));
                true
            }
        }
    }

    pub fn generated(&mut self, s: &Session, reply: Generated) -> bool {
        if self.narration.worker.as_deref() != Some(&reply.job) {
            return false;
        }
        self.narration.worker = None;
        self.workers.remove(&(reply.job.clone(), 0));
        let route = self.destination_number();
        let Some(entry) = self
            .narration
            .current
            .as_mut()
            .filter(|e| e.token == reply.job && matches!(e.phase, Phase::Request))
        else {
            return !s.private_context();
        };
        if !entry.valid(s, route) || !s.store.settings().is_ok_and(|v| v.0 == entry.revision) {
            self.narration.clear(Some(STALE));
            return !s.private_context();
        }
        if reply.ready.elapsed() >= REVIEW {
            self.narration.clear(Some(STALE));
            return true;
        }
        match reply.result {
            Err(error) => self.narration.clear(Some(error)),
            Ok((clip, _timing)) => {
                entry.phase = Phase::Ready(clip);
                entry.until = reply.ready + REVIEW;
            }
        }
        true
    }

    fn speech_preview(&mut self, s: &Session, r: &Value) -> Result<Value> {
        if self.narration.worker.is_some()
            || self.narration.busy()
            || self.capturing()
            || self.has_input()
            || !self.workers.is_empty()
            || self.destination_active()
            || self.group.is_some()
        {
            return Err(WAIT);
        }
        if s.private_context() || r["revision"] != s.revision || s.store.settings()?.0 != s.revision
        {
            return Err(STALE);
        }
        let service = selected(s, "tts")?;
        if r["service"] != service.id {
            return Err(STALE);
        }
        let credential = r["credential"].as_bool().ok_or(STALE)?;
        let span = Scope::read(s, &r["span"])?;
        let voice = r["voice"].as_str().ok_or(STALE)?.to_owned();
        let raw = span.fragment(s)?;
        check_speech(&service, raw, &voice)?;
        self.narration.stop(s, true)?;
        let token = format!("tts-{:016x}{:016x}", local_ref()?, local_ref()?);
        let permit = self.gate.arm(self.entered, &token, &service.id);
        if permit.stopped() {
            return Err(STALE);
        }
        let response = json!({"job":token,"service":service,"voice":voice,"credential":credential,"text":raw,"span":span.summary()});
        self.narration.current = Some(Entry {
            token,
            service,
            credential,
            view: s.view,
            route: self.destination_number(),
            revision: s.revision,
            voice,
            span,
            permit,
            until: Instant::now() + REVIEW,
            phase: Phase::Preview,
            outputs: None,
        });
        Ok(response)
    }

    fn submit_speech(
        &mut self,
        s: &Session,
        r: &Value,
        send: impl FnOnce(Generated) + Send + 'static,
    ) -> Result<()> {
        let route = self.destination_number();
        let mut entry = self
            .narration
            .current
            .take_if(|e| r["job"] == e.token && matches!(e.phase, Phase::Preview))
            .ok_or(STALE)?;
        entry.requested(s, route, r)?;
        let secret = if entry.credential {
            Some(Zeroizing::new(
                key(s, &entry.service)?
                    .filter(|v| !v.is_empty())
                    .ok_or("没有此朗读服务的凭据，请在设置中核对")?,
            ))
        } else {
            None
        };
        Self::require_front(s)?;
        entry.requested(s, route, r)?;
        let text = Zeroizing::new(entry.span.fragment(s)?.to_owned());
        let job = entry.token.clone();
        let voice = entry.voice.clone();
        let permit = entry.permit.clone();
        let service = entry.service.clone();
        let allowed = s.preferences.boundary;
        let start_by = entry.until;
        entry.until = Instant::now() + Duration::from_secs(u64::from(service.timeout_secs) + 2);
        entry.phase = Phase::Request;
        std::thread::Builder::new()
            .name("mote-speech".into())
            .spawn(move || {
                let transfer = Transfer {
                    service: &service,
                    allowed,
                    key: secret.as_ref().map(|v| v.as_str()),
                    cancel: &permit,
                };
                let result = if Instant::now() >= start_by || permit.stopped() {
                    Err(STALE)
                } else {
                    transfer.synthesize(&text, &voice)
                };
                send(Generated {
                    job,
                    result,
                    ready: Instant::now(),
                });
            })
            .map_err(|_| "无法开始生成语音")?;
        // Keep cancelled network requests in the shared four-worker budget
        // until the transport actually returns.
        self.workers
            .insert((entry.token.clone(), 0), entry.permit.clone());
        self.narration.worker = Some(entry.token.clone());
        self.narration.current = Some(entry);
        Ok(())
    }

    pub fn speech_request(
        &mut self,
        s: &Session,
        r: &Value,
        send: impl FnOnce(Generated) + Send + 'static,
    ) -> Result<Value> {
        Self::require_front(s)?;
        self.expire(s);
        if self.capturing() || self.has_input() || self.group.is_some() || self.destination_active()
        {
            return Err(WAIT);
        }
        let route = self.destination_number();
        match r["type"].as_str() {
            Some("tts_prepare") => self.speech_preview(s, r),
            Some("tts_generate") => {
                self.submit_speech(s, r, send)?;
                Ok(self.state())
            }
            Some("tts_outputs") => {
                let e = self.narration.current.as_mut().ok_or(STALE)?;
                e.exact(s, route, r)?;
                if !matches!(e.phase, Phase::Ready(_)) {
                    return Err(STALE);
                }
                e.outputs = None;
                let choices = speaker::list()?;
                Self::require_front(s)?;
                e.exact(s, route, r)?;
                let rows = choices
                    .iter()
                    .map(|v| json!({"ticket":v.ticket,"label":v.label}))
                    .collect::<Vec<_>>();
                let id = format!("menu-{:016x}{:016x}", local_ref()?, local_ref()?);
                let permit = self.gate.arm(self.entered, &id, "@speakers");
                if permit.stopped() {
                    return Err(STALE);
                }
                let result = json!({"job":e.token,"list":id,"items":rows,"voice":e.voice,"service":e.service.name,"text":e.span.fragment(s)?});
                e.outputs = Some(Outputs {
                    id,
                    items: choices,
                    permit,
                });
                Ok(result)
            }
            Some("tts_play") => {
                let mut e = self
                    .narration
                    .current
                    .take_if(|v| {
                        v.token == r["job"]
                            && matches!(v.phase, Phase::Ready(_))
                            && v.outputs.as_ref().is_some_and(|m| m.matches(r))
                    })
                    .ok_or(STALE)?;
                e.exact(s, route, r)?;
                let (choice, list_permit) = e.playback_target(r)?;
                let Phase::Ready(clip) = std::mem::replace(&mut e.phase, Phase::Request) else {
                    return Err(STALE);
                };
                let span = Duration::from_millis(clip.duration_ms()) + Duration::from_secs(3);
                let player = speaker::Playback::open(
                    clip,
                    choice,
                    e.permit.clone(),
                    list_permit.clone(),
                    || {
                        Self::require_front(s)?;
                        if list_permit.stopped() {
                            return Err(STALE);
                        }
                        e.exact(s, route, r)
                    },
                )?;
                e.until = Instant::now() + span;
                e.phase = Phase::Playing(Box::new(player));
                self.narration.current = Some(e);
                self.narration.tick = Some(Instant::now() + TICK);
                Ok(self.state())
            }
            _ => Err(STALE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    fn prepare(m: &mut Media, s: &mut Session) -> Result<Value> {
        let mut prefs = s.preferences.clone();
        let mut voice = prefs.services[0].clone();
        voice.kind = "tts".into();
        voice.id = "reader".into();
        voice.model = "test".into();
        voice.url = "http://127.0.0.1:12345/v1/audio/speech".into();
        prefs.selected.insert("tts".into(), voice.id.clone());
        prefs.services.push(voice);
        let rev = s.store.save(s.revision, &prefs)?;
        s.snapshot()?;
        let prefix = "private-a 🌲\r\n";
        let fragment = "请保留 0.05\r\n🌲";
        s.replace_draft(format!("{prefix}{fragment}\r\nprivate-b"), false)?;
        let start = prefix.replace("\r\n", "\n").encode_utf16().count();
        let shown = fragment.replace("\r\n", "\n");
        let mut request = json!({"service":"reader","voice":"sample","credential":false,"revision":rev,
            "span":{"selected":true,"edit":s.edit.to_string(),"revision":rev,"start":start,
                    "end":start+shown.encode_utf16().count(),"text":shown}});
        let preview = m.speech_preview(s, &request)?;
        assert_eq!(preview["text"], fragment);
        assert!(!preview.to_string().contains("private-"));
        request["job"] = preview["job"].clone();
        request["confirmed"] = json!(true);
        Ok(request)
    }
    fn deliver(m: &mut Media, request: &Value) -> Result<Generated> {
        let e = m.narration.current.as_mut().ok_or(STALE)?;
        if e.token != request["job"] {
            return Err(STALE);
        }
        e.phase = Phase::Request;
        m.narration.worker = Some(e.token.clone());
        m.workers.insert((e.token.clone(), 0), e.permit.clone());
        let wave = moteshift::services::wav(&[2; 160])?;
        Ok(Generated {
            job: e.token.clone(),
            ready: Instant::now(),
            result: Ok((Speech::from_wave(&wave)?, Measurement::default())),
        })
    }

    #[test]
    fn an_unconfirmed_system_stop_keeps_the_retry_path() {
        let mut state = Narration::default();
        state.system_started();
        for ack in [Err("failed"), Ok(json!({"ok":false})), Ok(json!({"ok":1}))] {
            assert!(state.halt(false, || ack).is_err());
            assert!(state.system && state.notice.is_some());
        }
        assert!(state.halt(false, || Ok(json!({"ok":true}))).is_ok());
        assert!(!state.system);
        assert!(state.halt(false, || panic!("already stopped")).is_ok());
    }

    #[test]
    fn selection_service_device_and_credential_choice_are_not_replaceable() -> Result<()> {
        fixture(|m, s| {
            let r = prepare(m, s)?;
            let route = m.destination_number();
            let e = m.narration.current.as_ref().ok_or(STALE)?;
            assert!(e.requested(s, route, &r).is_ok());
            assert!(e.requested(s, route + 1, &r).is_err());
            for (key, v) in [
                ("confirmed", json!(false)),
                ("credential", json!(true)),
                ("voice", json!("other")),
                ("service", json!("other")),
                ("job", json!("other")),
                ("revision", json!(0)),
                ("span", Value::Null),
            ] {
                let mut changed = r.clone();
                changed[key] = v;
                assert!(e.requested(s, route, &changed).is_err(), "{key}");
            }
            let mut range = r.clone();
            range["span"]["start"] = json!(0);
            assert!(e.requested(s, route, &range).is_err());
            let idx = s.preferences.services.len() - 1;
            let old = s.preferences.services[idx].url.clone();
            s.preferences.services[idx].url = "http://127.0.0.1:23456/another".into();
            assert!(e.requested(s, route, &r).is_err());
            s.preferences.services[idx].url = old;
            s.view += 1;
            assert!(e.requested(s, route, &r).is_err());
            s.view -= 1;
            s.replace_draft(s.scratch.clone(), false)?;
            assert!(e.requested(s, route, &r).is_err());
            Ok(())
        })
    }

    #[test]
    fn stale_and_cancelled_replies_cannot_prepare_playback() -> Result<()> {
        for mode in [
            "valid", "stopped", "private", "edit", "settings", "late", "view", "expired", "wrong",
        ] {
            fixture(|m, s| {
                let r = prepare(m, s)?;
                let mut reply = deliver(m, &r)?;
                match mode {
                    "stopped" => m.gate.incoming(&json!({"type":"speech_stop"})),
                    "private" => s.sensitive = true,
                    "edit" => s.replace_draft("changed".into(), false)?,
                    "settings" => {
                        s.store.save(s.revision, &s.preferences)?;
                    }
                    "late" => {
                        if let Some(instant) = Instant::now().checked_sub(REVIEW) {
                            reply.ready = instant;
                        } else {
                            return Ok(());
                        }
                    }
                    "view" => s.end_view(),
                    "expired" => m.narration.current.as_mut().ok_or(STALE)?.until = Instant::now(),
                    "wrong" => reply.job = "older".into(),
                    _ => {}
                }
                let posted = m.generated(s, reply);
                assert_eq!(posted, !matches!(mode, "private" | "wrong"), "{mode}");
                let info = m.narration.state();
                assert!(m.playback_tick().is_none() && !info.to_string().contains("private-"));
                if mode == "wrong" {
                    assert_eq!(info["phase"], "request");
                    assert_eq!(m.narration.worker.as_deref(), r["job"].as_str());
                } else {
                    assert_eq!(
                        info["phase"],
                        if mode == "valid" { "ready" } else { "idle" }
                    );
                    assert!(m.narration.worker.is_none() && m.workers.is_empty());
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn stopped_worker_holds_one_slot_until_its_late_message_is_discarded() -> Result<()> {
        fixture(|m, s| {
            let r = prepare(m, s)?;
            let reply = deliver(m, &r)?;
            m.stop_reading(s)?;
            assert!(
                m.narration.worker.is_some()
                    && m.workers.len() == 1
                    && m.workers.values().all(|v| v.stopped())
            );
            assert!(m.speech_preview(s, &r).is_err());
            m.generated(s, reply);
            assert!(m.workers.is_empty() && !m.narration.busy());
            let new = m.speech_preview(s, &r)?;
            assert_ne!(r["job"], new["job"]);
            m.clear_speech_preview(&r);
            assert!(m.narration.busy());
            Ok(())
        })
    }

    #[test]
    fn cancelled_output_menu_has_no_authority_over_a_new_one() -> Result<()> {
        fixture(|m, s| {
            let r = prepare(m, s)?;
            let reply = deliver(m, &r)?;
            assert!(m.generated(s, reply));
            let req = json!({"job":r["job"],"list":"first","type":"tts_unlist"});
            let bind = |m: &mut Media, id: &str| -> Result<Arc<Permit>> {
                let p = m.gate.arm(m.gate.epoch(), id, "@speakers");
                m.narration.current.as_mut().ok_or(STALE)?.outputs = Some(Outputs {
                    id: id.into(),
                    permit: p.clone(),
                    items: vec![],
                });
                Ok(p)
            };
            let first = bind(m, "first")?;
            m.gate.incoming(&req);
            assert!(first.stopped());
            m.clear_outputs(&req);
            let next = bind(m, "second")?;
            m.gate.incoming(&req);
            m.clear_outputs(&req);
            let outputs = m
                .narration
                .current
                .as_ref()
                .and_then(|e| e.outputs.as_ref())
                .ok_or(STALE)?;
            assert!(
                !outputs.matches(&req)
                    && outputs.matches(&json!({"list":"second"}))
                    && !next.stopped()
            );
            m.stop_reading(s)?;
            assert!(!m.speech_active());
            Ok(())
        })
    }

    #[test]
    fn stop_and_capture_revoke_system_queue_and_in_flight_audio() {
        for kind in [
            "speech_stop",
            "voice_leave",
            "emergency",
            "lock",
            "private",
            "voice_start",
            "voice_retake",
            "peer_stop",
            "draft",
            "ime_begin",
            "save",
        ] {
            let gate = Gate::default();
            let stamp = gate.speech_epoch();
            let pending = gate.arm(gate.epoch(), "tts-one", "speech");
            assert!(gate.speech_allowed(stamp));
            gate.incoming(&json!({"type":kind}));
            assert!(!gate.speech_allowed(stamp) && pending.stopped(), "{kind}");
        }
    }
}
