//! Explicit foreground remote-only transcription. The native feed and UI
//! share a short lease. Raw audio never goes through the browser event queue.
use super::*;
use moteshift::services::realtime::{self, Final, Update};
use std::sync::Mutex;

const STALE: &str = "实时听写已停止，未采用临时文字。已交付的音频不能收回";
const OFF: &str = "请先结束当前操作，选择遥控器麦克风，保持轻遥在前台";
const TICK: Duration = Duration::from_millis(100);

#[derive(PartialEq, Eq)]
enum Capture {
    Connecting,
    Ready,
    Started,
    Tail,
    Sealed,
}

struct Source {
    input: realtime::Input,
    job: String,
    phase: Capture,
    frames: u32,
    since: Option<Instant>,
}
impl Source {
    fn fresh(&self, now: Instant) -> bool {
        self.phase != Capture::Started
            || self.since.is_some_and(|t| {
                now.checked_duration_since(t)
                    .is_some_and(|age| age < Duration::from_secs(1))
            })
    }
    fn accept(&mut self, event: &Value, at: Instant) -> Result<()> {
        if !self.fresh(at) {
            return Err(STALE);
        }
        let sequence = || {
            event["sequence"]
                .as_u64()
                .and_then(|v| v.try_into().ok())
                .ok_or(STALE)
        };
        match event["type"].as_str() {
            Some("capture") => match event["phase"].as_str() {
                Some("connecting") if self.phase == Capture::Connecting => {}
                Some("ready") if self.phase == Capture::Connecting => self.phase = Capture::Ready,
                Some("starting") if self.phase == Capture::Ready => {
                    self.since = Some(at);
                    self.phase = Capture::Started;
                }
                Some("listening") if self.phase == Capture::Started => {}
                _ => return Err(STALE),
            },
            Some("audioPart") if self.phase == Capture::Started => {
                let data = event["data"]
                    .as_str()
                    .filter(|s| s.len() == 640)
                    .ok_or(STALE)?;
                let mut block = [0u8; 480];
                if STANDARD.decode_slice(data, &mut block).ok() != Some(block.len()) {
                    return Err(STALE);
                }
                self.input.push(sequence()?, block, at)?;
                self.frames += 1;
                self.since = Some(at);
            }
            Some("feedTail") if self.phase == Capture::Started => {
                self.input.tail(sequence()?)?;
                self.phase = Capture::Tail;
            }
            Some("feedFinish") if matches!(self.phase, Capture::Started | Capture::Tail) => {
                self.input.finish(sequence()?)?;
                self.phase = Capture::Sealed;
            }
            _ => return Err(STALE),
        }
        Ok(())
    }
}

#[derive(Clone, Default)]
pub struct Ingress(Arc<Mutex<Option<Source>>>);
impl Ingress {
    fn register(&self, job: &str, input: realtime::Input) -> Result<()> {
        let mut slot = self.0.lock().map_err(|_| STALE)?;
        if slot.is_some() {
            return Err(STALE);
        }
        *slot = Some(Source {
            input,
            job: job.into(),
            phase: Capture::Connecting,
            frames: 0,
            since: None,
        });
        Ok(())
    }
    fn detach(&self, job: &str, completed: Option<u32>) -> bool {
        let Ok(mut slot) = self.0.lock() else {
            return false;
        };
        let Some(old) = slot.take_if(|v| v.job == job) else {
            return false;
        };
        old.phase == Capture::Sealed
            && completed == Some(old.frames)
            && old.input.release(old.frames).is_ok()
    }
    fn check(&self, job: &str, issue: Option<Instant>) -> Result<()> {
        let lock = self.0.lock().map_err(|_| STALE)?;
        let source = lock.as_ref().filter(|s| s.job == job).ok_or(STALE)?;
        if !source.fresh(Instant::now()) {
            source.input.cancel();
            return Err(STALE);
        }
        match issue {
            Some(t) => source.input.renew(t),
            None => source.input.check(),
        }
    }
    /// Called on the native event source. Only consume the current stream.
    /// Other jobs continue to their own receiver. No I/O while locked.
    pub fn route(&self, raw: &str, at: Instant) -> bool {
        let Ok(mut slot) = self.0.lock() else {
            return false;
        };
        let Some(source) = slot.as_mut() else {
            return false;
        };
        if !raw.contains(&source.job) {
            return false;
        }
        if raw.len() > 8192 {
            source.input.cancel();
            return true;
        }
        let Ok(event) = serde_json::from_str::<Value>(raw) else {
            source.input.cancel();
            return true;
        };
        if event["job"] != source.job {
            return false;
        }
        if event["type"] == "battery" {
            return false;
        }
        let control = event["type"] == "capture";
        if source.accept(&event, at).is_err() {
            source.input.cancel();
        }
        !control
    }
}

struct Preflight {
    key: String,
    view: u64,
    revision: u64,
    edit: u64,
    route: u64,
    service: Service,
    permit: Arc<Permit>,
    expires: Instant,
}
impl Preflight {
    fn valid(&self, s: &Session, route: u64) -> bool {
        !s.private_context()
            && s.view == self.view
            && s.revision == self.revision
            && s.edit == self.edit
            && route == self.route
            && s.preferences.microphone == "remote"
            && s.preferences.services.contains(&self.service)
            && !self.permit.stopped()
            && Instant::now() < self.expires
    }
}

struct Running {
    plan: Preflight,
    job: String,
    connected: bool,
    challenge: u64,
    pending: Option<Instant>,
    opened: bool,
    finishing: bool,
    preview: String,
    next: Instant,
}
impl Running {
    fn accepts(&self, r: &Value) -> bool {
        self.job == r["job"]
            && self.plan.key == r["token"]
            && self.challenge == r["challenge"]
            && self.plan.revision == r["revision"]
            && self.pending.is_some()
            && !self.plan.permit.stopped()
    }
}
/// One original task receives every observation and its only final status.
pub struct StreamEvent {
    job: String,
    kind: Kind,
}
enum Kind {
    Notice(Update),
    Done(Result<Final>),
}

#[derive(Default)]
pub(super) struct Live {
    ingress: Ingress,
    plan: Option<Preflight>,
    active: Option<Running>,
}
impl Live {
    pub(super) fn retire(&mut self) {
        if let Some(plan) = self.plan.take() {
            plan.permit.stop();
        }
    }
    pub(super) fn status(&self) -> Value {
        let Some(t) = &self.active else {
            return Value::Null;
        };
        if t.plan.permit.stopped() {
            return Value::Null;
        }
        json!({"job":t.job,"owner":t.plan.key,"service":t.plan.service.name,"preview":t.preview,"finishing":t.finishing})
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.plan.as_ref().map(|v| v.expires)
    }
    pub(super) fn expire(&mut self, s: &Session, route: u64) {
        if self.plan.as_ref().is_some_and(|v| !v.valid(s, route)) {
            self.plan = None;
        }
    }
}

impl Media {
    pub fn stream_ingress(&self) -> Ingress {
        self.live.ingress.clone()
    }
    pub fn stream_tick(&self) -> Option<Instant> {
        self.live.active.as_ref().map(|v| v.next)
    }
    pub fn streaming(&self) -> bool {
        self.live.active.is_some()
    }
    pub fn drop_stream_prompt(&mut self, s: &Session, r: &Value) {
        if let Some(old) = self.live.plan.take_if(|v| v.key == r["token"]) {
            old.permit.stop();
        }
        if self
            .live
            .active
            .as_ref()
            .is_some_and(|v| v.plan.key == r["token"])
        {
            self.cancel_stream(s, STALE);
        }
    }

    fn can_stream(&self, s: &Session) -> Result<()> {
        self.new_slot(false)?;
        if s.private_context()
            || !s.monitored
            || s.preferences.microphone != "remote"
            || self.capturing()
            || self.has_input()
            || self.speech_active()
            || self.destination_active()
            || self.group.is_some()
            || self.preview.is_some()
            || !self.workers.is_empty()
            || s.store.settings()?.0 != s.revision
        {
            return Err(OFF);
        }
        Ok(())
    }

    fn stream_plan(&mut self, s: &Session, r: &Value) -> Result<Value> {
        self.can_stream(s)?;
        self.live.plan = None;
        let service = s
            .preferences
            .services
            .iter()
            .find(|v| r["service"] == v.id && v.is_realtime())
            .ok_or(OFF)?
            .clone();
        let address = service.realtime_address()?;
        if r["revision"] != s.revision || r["endpoint"] != format!("ws://{address}/") {
            return Err(STALE);
        }
        let key = format!("live-{:016x}{:016x}", local_ref()?, local_ref()?);
        let permit = self.gate.arm(self.entered, &key, "@stream-preview");
        if permit.stopped() {
            return Err(STALE);
        }
        let response =
            json!({"token":key,"service":service.id,"endpoint":r["endpoint"],"name":service.name});
        self.live.plan = Some(Preflight {
            key,
            service,
            view: s.view,
            revision: s.revision,
            edit: s.edit,
            route: self.destination_number(),
            permit,
            expires: Instant::now() + Duration::from_secs(60),
        });
        Ok(response)
    }
    fn take_stream(&mut self, s: &Session, r: &Value) -> Result<Preflight> {
        let plan = self
            .live
            .plan
            .take_if(|v| v.key == r["token"])
            .ok_or(STALE)?;
        self.can_stream(s)?;
        if !plan.valid(s, self.destination_number())
            || r["revision"] != plan.revision
            || r["confirmed"] != true
            || r["service"] != plan.service.id
            || r["endpoint"] != format!("ws://{}/", plan.service.realtime_address()?)
        {
            return Err(STALE);
        }
        Ok(plan)
    }
    pub fn stream_request(
        &mut self,
        s: &Session,
        r: &Value,
        send: impl Fn(StreamEvent) -> bool + Send + 'static,
    ) -> Result<Value> {
        Self::require_front(s)?;
        self.expire(s);
        if r["type"] == "live_prepare" {
            return self.stream_plan(s, r);
        }
        if r["type"] != "live_confirm" {
            return Err(OFF);
        }
        let mut plan = self.take_stream(s, r)?;
        let id = self.append(s, plan.service.clone(), vec![], String::new())?;
        let result = (|| -> Result<()> {
            let index = self.index(&id)?;
            let token = self.gate.continue_stream(self.entered, &plan.permit, &id);
            if !plan.valid(s, self.destination_number())
                || token.stopped()
                || self.slots[index].token.stopped()
            {
                return Err(STALE);
            }
            self.slots[index].token = token.clone();
            plan.expires = Instant::now() + Duration::from_secs(180);
            let (input, stream) = realtime::channel(&token);
            self.live.ingress.register(&id, input)?;
            let name = id.clone();
            let source = plan.service.clone();
            std::thread::Builder::new()
                .name("mote-realtime".into())
                .spawn(move || {
                    let result = stream.run(&source, |update| {
                        send(StreamEvent {
                            job: name.clone(),
                            kind: Kind::Notice(update),
                        })
                    });
                    send(StreamEvent {
                        job: name,
                        kind: Kind::Done(result),
                    });
                })
                .map_err(|_| "无法启动实时识别连接")?;
            self.workers.insert((id.clone(), 1), token);
            self.capture = Some(id.clone());
            self.phase = "connecting".into();
            self.label = "正在核对本机实时服务，麦克风尚未开启".into();
            self.meter.reset();
            self.live.active = Some(Running {
                plan,
                job: id.clone(),
                connected: false,
                challenge: 0,
                pending: None,
                opened: false,
                finishing: false,
                preview: String::new(),
                next: Instant::now() + TICK,
            });
            Ok(())
        })();
        if let Err(reason) = result {
            self.live.ingress.detach(&id, None);
            self.remove(&id);
            return Err(reason);
        }
        Ok(self.state())
    }

    pub(super) fn cancel_stream(&mut self, s: &Session, reason: &'static str) {
        let Some(current) = self.live.active.take() else {
            return;
        };
        current.plan.permit.stop();
        self.live.ingress.detach(&current.job, None);
        if self.capture.as_ref() == Some(&current.job) {
            self.capture = None;
        }
        self.remove(&current.job);
        self.phase = "idle".into();
        self.label = reason.into();
        self.level = 0;
        if current.opened {
            let _ = s.call(json!({"type":"voice_cancel","job":current.job}));
        }
    }

    fn check_stream(&self, s: &Session) -> Result<()> {
        let active = self.live.active.as_ref().ok_or(STALE)?;
        if !active.plan.valid(s, self.destination_number())
            || !s.monitored
            || self.capture.as_ref() != Some(&active.job)
            || self.destination_active()
            || self.group.is_some()
            || s.store.settings()?.0 != active.plan.revision
        {
            return Err(STALE);
        }
        Self::require_front(s)?;
        self.live.ingress.check(&active.job, None)
    }

    // A timer can check or expire a stream, never renew one. The page must
    // answer each fresh challenge while the original dialog choice is live.
    pub fn stream_pulse(&mut self, s: &Session) -> Option<Value> {
        if self.stream_tick().is_none_or(|t| Instant::now() < t) {
            return None;
        }
        if self.check_stream(s).is_err() {
            self.cancel_stream(s, STALE);
            return Some(self.state());
        }
        let active = self.live.active.as_mut()?;
        let now = Instant::now();
        active.next = now + TICK;
        if active.pending.is_some() {
            return None;
        }
        active.challenge = active.challenge.checked_add(1)?;
        active.pending = Some(now);
        Some(
            json!({"type":"livePulse","job":active.job,"token":active.plan.key,"challenge":active.challenge}),
        )
    }

    pub fn stream_ack(&mut self, s: &Session, r: &Value) -> bool {
        let Some(current) = self.live.active.as_ref() else {
            return false;
        };
        if !current.accepts(r) {
            return false;
        }
        if self.check_stream(s).is_err() {
            self.cancel_stream(s, STALE);
            return true;
        }
        let Some(active) = self.live.active.as_mut() else {
            return false;
        };
        let Some(issued) = active.pending.take() else {
            return false;
        };
        if self.live.ingress.check(&active.job, Some(issued)).is_err() {
            self.cancel_stream(s, STALE);
            return true;
        }
        if !active.connected || active.opened {
            return false;
        }
        active.opened = true;
        if active.plan.permit.stopped()
            || !s
                .call(json!({"type":"voice_start","source":"remote","job":active.job,"feed":true}))
                .is_ok_and(|v| v["ok"] == true)
            || active.plan.permit.stopped()
        {
            self.cancel_stream(s, "本机实时服务已连接，无法准备遥控器，已停止");
        } else {
            self.label = "已连接本机服务，正在核对遥控器".into();
        }
        true
    }

    pub fn stream_event(&mut self, s: &Session, event: StreamEvent) -> bool {
        if matches!(event.kind, Kind::Done(_)) {
            self.workers.remove(&(event.job.clone(), 1));
        }
        if self.live.active.as_ref().is_none_or(|v| v.job != event.job) {
            return false;
        }
        if let Kind::Done(Err(reason)) = &event.kind {
            self.cancel_stream(s, reason);
            return true;
        }
        if self.check_stream(s).is_err() {
            self.cancel_stream(s, STALE);
            return true;
        }
        let Some(active) = self.live.active.as_mut() else {
            return false;
        };
        match event.kind {
            Kind::Notice(Update::Connected) if !active.connected => {
                active.connected = true;
                active.pending = None;
                active.next = Instant::now() + TICK;
            }
            Kind::Notice(Update::Preview(text)) if active.opened && !active.finishing => {
                active.preview = text;
            }
            Kind::Notice(Update::Preview(_)) if active.finishing => return false,
            Kind::Notice(Update::Finishing) if active.opened && !active.finishing => {
                active.finishing = true;
                self.phase = "finishing".into();
                self.label = "正在等待整段确认，临时文字不能采用".into();
            }
            Kind::Done(Ok(finalized)) if active.opened && active.finishing => {
                self.complete_stream(s, &event.job, finalized);
            }
            _ => self.cancel_stream(s, STALE),
        }
        true
    }

    fn complete_stream(&mut self, s: &Session, job: &str, finalized: Final) {
        if !self.live.ingress.detach(job, Some(finalized.frames)) {
            self.cancel_stream(s, STALE);
            return;
        }
        // Keep the original preview permit registered until the
        // cancellation gate has serialized the local handoff.
        let Ok(index) = self.index(job) else {
            self.cancel_stream(s, STALE);
            return;
        };
        let segment = &mut self.slots[index];
        segment.timing.duration = Some(u64::from(finalized.frames) * 15);
        if !self
            .gate
            .commit_local(&segment.token, || {
                Ok(self.book.complete(segment.ticket, &finalized.text))
            })
            .unwrap_or(false)
        {
            self.remove(job);
            self.label = STALE.into();
        } else {
            self.label = "整段文字已返回，请核对后再采用".into();
        }
        self.live.active = None;
        self.capture = None;
        self.level = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    fn prime(input: &Ingress, job: &str, now: Instant) {
        for phase in ["connecting", "ready", "starting"] {
            let msg = json!({"job":job,"type":"capture","phase":phase}).to_string();
            assert!(!input.route(&msg, now));
        }
    }
    fn audio(job: &str) -> String {
        json!({"type":"audioPart","job":job,"data":STANDARD.encode([1u8;480]),"sequence":0})
            .to_string()
    }
    fn seal(input: &Ingress, job: &str, now: Instant, tail: bool) {
        assert!(input.route(&audio(job), now));
        if tail {
            assert!(input.route(
                &json!({"type":"feedTail","job":job,"sequence":1}).to_string(),
                now
            ));
        }
        assert!(input.route(
            &json!({"type":"feedFinish","job":job,"sequence":1}).to_string(),
            now
        ));
    }
    #[test]
    fn both_release_paths_need_real_frames_matching_the_job_and_count() -> Result<()> {
        for tail in [false, true] {
            for count in [None, Some(0), Some(1), Some(2)] {
                let cancel = Cancel::default();
                let (input, _stream) = realtime::channel(&cancel);
                let path = Ingress::default();
                let now = Instant::now();
                path.register("original", input)?;
                assert!(!path.route(&audio("other"), now));
                assert!(!path.route(&audio("original-2"), now));
                assert!(!path.detach("other", None));
                prime(&path, "original", now);
                seal(&path, "original", now, tail);
                assert_eq!(path.detach("original", count), count == Some(1));
                assert_eq!(cancel.stopped(), count != Some(1));
                assert!(!path.detach("original", count));
            }
        }
        Ok(())
    }

    #[test]
    fn abort_gaps_malformed_early_or_repeated_frames_stop_the_worker() -> Result<()> {
        for case in 0..10 {
            let cancel = Cancel::default();
            let (input, _worker) = realtime::channel(&cancel);
            let path = Ingress::default();
            let now = Instant::now();
            path.register("original", input)?;
            let stale = now.checked_sub(Duration::from_secs(1)).ok_or(STALE)?;
            if case != 0 {
                prime(
                    &path,
                    "original",
                    if case == 1 || case == 2 { stale } else { now },
                );
            }
            match case {
                0 | 1 => {
                    assert!(path.route(&audio("original"), now));
                }
                2 => assert!(path.check("original", None).is_err()),
                3 => {
                    assert!(path.route(&audio("original"), now));
                    assert!(path.route(&audio("original"), now));
                }
                4 => assert!(path.route(r#"{"job":"original","type":"pcm","data":""}"#, now)),
                5 => assert!(path.route(
                    r#"{"job":"original","type":"audioPart","sequence":0,"data":"wrong"}"#,
                    now
                )),
                6 => assert!(path.route(
                    r#"{"job":"original","type":"feedFinish","sequence":0}"#,
                    now
                )),
                7 => assert!(path.route(r#"{"job":"original","type":"feedAbort"}"#, now)),
                8 => {
                    seal(&path, "original", now, false);
                    assert!(path.route(&audio("original"), now));
                }
                _ => assert!(!path.route(
                    r#"{"job":"original","type":"capture","phase":"cancelled"}"#,
                    now
                )),
            }
            assert!(cancel.stopped(), "case {case}");
            assert!(!path.detach("original", Some(1)));
        }
        Ok(())
    }

    fn configure(s: &mut Session) -> Result<Value> {
        s.monitored = true;
        let mut prefs = s.preferences.clone();
        prefs.microphone = "remote".into();
        let mut profile = prefs.services[0].clone();
        profile.kind = "stream".into();
        profile.id = "live-example".into();
        profile.url = "ws://127.0.0.1:6006/".into();
        profile.model = "sherpa-onnx-stream-v1".into();
        prefs.services.push(profile);
        s.store.save(s.revision, &prefs)?;
        s.snapshot()?;
        Ok(
            json!({"revision":s.revision,"service":"live-example","endpoint":"ws://127.0.0.1:6006/","confirmed":true}),
        )
    }

    #[test]
    fn consent_is_exact_single_use_and_bound_to_the_same_foreground_context() -> Result<()> {
        fixture(|m, s| {
            let mut req = configure(s)?;
            for case in 0..11 {
                let mut stale = req.clone();
                stale["token"] = m.stream_plan(s, &req)?["token"].clone();
                let (view, edit, rev) = (s.view, s.edit, s.revision);
                match case {
                    0 => stale["endpoint"] = json!("ws://[::1]:6006/"),
                    1 => stale["service"] = json!("other"),
                    2 => s.edit += 1,
                    3 => s.view += 1,
                    4 => s.monitored = false,
                    5 => s.locked = true,
                    6 => s.preferences.microphone = "computer".into(),
                    7 => s.revision += 1,
                    8 => stale["confirmed"] = json!(false),
                    9 => m
                        .gate
                        .incoming(&json!({"type":"live_drop","token":stale["token"]})),
                    _ => m.live.plan.as_mut().ok_or(STALE)?.expires = Instant::now(),
                }
                assert!(m.take_stream(s, &stale).is_err(), "case {case}");
                s.edit = edit;
                s.view = view;
                s.revision = rev;
                s.monitored = true;
                s.locked = false;
                s.preferences.microphone = "remote".into();
                assert!(m.live.plan.is_none() && !m.capturing());
            }
            req["token"] = m.stream_plan(s, &req)?["token"].clone();
            let plan = m.take_stream(s, &req)?;
            assert!(m.take_stream(s, &req).is_err() && !plan.permit.stopped());
            // An ordinary --self-test call still cannot contact any device.
            assert!(
                m.stream_request(s, &req, |_| panic!("unexpected event"))
                    .is_err()
            );
            Ok(())
        })
    }

    #[test]
    fn challenges_and_final_text_require_the_same_uncancelled_attempt() -> Result<()> {
        fixture(|m, s| {
            let mut req = configure(s)?;
            for stop in ["preview", "job", "edit", "none"] {
                req["token"] = m.stream_plan(s, &req)?["token"].clone();
                let plan = m.take_stream(s, &req)?;
                let job = m.append(s, plan.service.clone(), vec![], String::new())?;
                let token = m.gate.continue_stream(m.entered, &plan.permit, &job);
                m.slots[0].token = token.clone();
                m.capture = Some(job.clone());
                let (input, _stream) = realtime::channel(&token);
                let now = Instant::now();
                m.live.ingress.register(&job, input)?;
                prime(&m.live.ingress, &job, now);
                seal(&m.live.ingress, &job, now, true);
                let mut active = Running {
                    plan,
                    job: job.clone(),
                    connected: true,
                    challenge: 5,
                    pending: Some(now),
                    opened: true,
                    finishing: true,
                    preview: "临时".into(),
                    next: now + TICK,
                };
                let pulse =
                    json!({"job":job,"token":req["token"],"revision":s.revision,"challenge":5});
                assert!(active.accepts(&pulse));
                for key in ["job", "token", "revision", "challenge"] {
                    let mut bad = pulse.clone();
                    bad[key] = Value::Null;
                    assert!(!active.accepts(&bad));
                }
                active.pending = None;
                assert!(!active.accepts(&pulse));
                m.live.active = Some(active);
                assert!(m.state()["rows"][0]["text"].is_null());
                match stop {
                    "preview" => m
                        .gate
                        .incoming(&json!({"type":"live_drop","token":req["token"]})),
                    "job" => m.gate.incoming(&json!({"type":"voice_cancel","job":job})),
                    "edit" => m.gate.incoming(&json!({"type":"draft"})),
                    _ => m
                        .gate
                        .incoming(&json!({"type":"live_drop","token":"different"})),
                }
                assert_eq!(token.stopped(), stop != "none");
                m.complete_stream(
                    s,
                    &job,
                    Final {
                        text: "最终".into(),
                        frames: 1,
                    },
                );
                assert!(!m.streaming() && !m.capturing() && s.scratch.is_empty());
                if stop == "none" {
                    let status = m.state();
                    assert_eq!(status["rows"][0]["text"], "最终");
                    assert_eq!(status["rows"][0]["retry"], false);
                    assert!(m.slots[0].sample.is_none());
                    let apply = json!({"type":"voice_adopt","job":job,"before":""});
                    m.handle(s, &apply, |_| {})?;
                    assert!(m.handle(s, &apply, |_| {}).is_err());
                    assert_eq!(s.scratch, "最终");
                } else {
                    assert!(m.slots.is_empty());
                }
            }
            Ok(())
        })
    }
}
