//! One foreground computer-microphone take. Listing and arming cannot
//! start a recorder. The platform consumes only the reviewed endpoint.
use super::*;
use moteshift_core::tap::{Effect, Event, Stage, Take};
use std::collections::BTreeSet;

const STALE: &str = "麦克风或本次授权已变化，请重新选择";
const AMBIGUOUS: &str = "麦克风名称或编号无法区分，请先核对音源";
const UNAVAILABLE: &str = "请先选择电脑麦克风并结束其他录音";

pub(super) struct Menu {
    ticket: String,
    items: Vec<(String, String)>,
    permit: Arc<Permit>,
    view: u64,
    revision: u64,
    edit: u64,
    route: u64,
    pub(super) until: Instant,
}
impl Menu {
    pub(super) fn valid(&self, s: &Session, route: u64) -> bool {
        !self.permit.stopped()
            && Instant::now() < self.until
            && s.view == self.view
            && s.revision == self.revision
            && s.edit == self.edit
            && !s.private_context()
            && s.preferences.microphone == "computer"
            && self.route == route
    }
}

pub(super) struct Endpoint {
    id: String,
    label: String,
    menu: Menu,
}

pub(super) struct Panel {
    endpoint: Endpoint,
    token: Arc<Permit>,
    job: String,
    take: Take,
    last_sample: Option<Instant>,
}
impl Panel {
    pub(super) fn deadline(&self) -> Instant {
        let cutoff = self.take.deadline();
        if self.take.stage() == Stage::Live
            && let Some(previous) = self.last_sample
        {
            return cutoff.min(previous + Duration::from_secs(3));
        }
        cutoff
    }
    pub(super) fn valid(&self, s: &Session, route: u64) -> bool {
        let m = &self.endpoint.menu;
        !self.token.stopped()
            && !m.permit.stopped()
            && !s.private_context()
            && m.view == s.view
            && m.revision == s.revision
            && m.edit == s.edit
            && m.route == route
            && s.preferences.microphone == "computer"
            && Instant::now() < self.deadline()
    }
    pub(super) fn info(&self) -> Value {
        let step = match self.take.stage() {
            Stage::Armed => "armed",
            Stage::Opening => "opening",
            Stage::Live => "live",
            Stage::Finishing => "finishing",
            Stage::Ended => "ended",
        };
        json!({"name":self.endpoint.label,"step":step,"job":self.job})
    }
}

fn devices(raw: &Value) -> Result<Vec<(String, String)>> {
    let list = raw["items"]
        .as_array()
        .filter(|v| !v.is_empty() && v.len() <= 128)
        .ok_or(UNAVAILABLE)?;
    let mut tokens = BTreeSet::new();
    let mut names = BTreeSet::new();
    let mut choices = Vec::new();
    for row in list {
        let label = row["name"].as_str().ok_or(AMBIGUOUS)?;
        let token = row["id"].as_str().ok_or(AMBIGUOUS)?;
        if label.trim().is_empty()
            || label.chars().count() > 160
            || label.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
            || token.is_empty()
            || token.len() > 128
            || !token
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || !tokens.insert(token)
            || !names.insert(
                label
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .to_lowercase(),
            )
        {
            return Err(AMBIGUOUS);
        }
        choices.push((token.into(), label.into()));
    }
    Ok(choices)
}

impl Media {
    pub(super) fn prepare_inputs(&mut self, s: &Session, raw: &Value) -> Result<Value> {
        self.mics = None;
        if s.private_context() || s.preferences.microphone != "computer" || self.capture.is_some() {
            return Err(UNAVAILABLE);
        }
        let items = devices(raw)?;
        let ticket = format!("mic-{:016x}{:016x}", local_ref()?, local_ref()?);
        let permit = self.gate.arm(self.entered, &ticket, "@microphone");
        if permit.stopped() {
            return Err(STALE);
        }
        let out = json!({"items":items.iter().map(|(id,name)|json!({"id":id,"name":name})).collect::<Vec<_>>(),"list":ticket});
        self.mics = Some(Menu {
            ticket,
            items,
            permit,
            view: s.view,
            revision: s.revision,
            edit: s.edit,
            route: self.destination_number(),
            until: Instant::now() + Duration::from_secs(90),
        });
        Ok(out)
    }

    pub fn forget_inputs(&mut self, s: &Session, r: &Value) {
        if let Some(m) = self.mics.take_if(|v| r["list"] == v.ticket) {
            m.permit.stop();
            let _ = s.call(json!({"type":"inputs_clear"}));
        }
        if self
            .computer
            .as_ref()
            .is_some_and(|p| p.endpoint.menu.ticket == r["list"])
        {
            self.end_panel(s, STALE);
        }
    }
    pub(super) fn endpoint(&mut self, s: &Session, r: &Value) -> Result<Option<Endpoint>> {
        if s.preferences.microphone != "computer" {
            if r.get("input").is_some() || r.get("list").is_some() || r.get("tap").is_some() {
                return Err(STALE);
            }
            return Ok(None);
        }
        let mut menu = self.mics.take_if(|m| r["list"] == m.ticket).ok_or(STALE)?;
        if r["tap"] != true || !menu.valid(s, self.destination_number()) {
            return Err(STALE);
        }
        let (id, label) = menu
            .items
            .drain(..)
            .find(|(id, name)| *id == r["input"] && *name == r["inputName"])
            .ok_or(STALE)?;
        Ok(Some(Endpoint { id, label, menu }))
    }

    pub(super) fn arm_panel(&mut self, s: &Session, job: &str, endpoint: Endpoint) -> Result<()> {
        let slot = self.index(job)?;
        let panel = Panel {
            endpoint,
            job: job.to_owned(),
            token: self.slots[slot].token.clone(),
            take: Take::arm(Instant::now()),
            last_sample: None,
        };
        if self.capture.as_deref() != Some(job) || !panel.valid(s, self.destination_number()) {
            self.capture = None;
            self.cancel_take(job);
            return Err(STALE);
        }
        self.computer = Some(panel);
        self.label = "等待按键 · 麦克风尚未打开".into();
        self.phase = "armed".into();
        self.level = 0;
        Ok(())
    }

    pub(super) fn end_panel(&mut self, s: &Session, message: &str) {
        let Some(panel) = self.computer.take() else {
            return;
        };
        panel.token.stop();
        panel.endpoint.menu.permit.stop();
        if self.capture.as_deref() == Some(&panel.job) {
            self.capture = None;
            self.cancel_take(&panel.job);
            self.level = 0;
            self.label = message.to_owned();
        }
        if panel.take.stage() != Stage::Armed {
            let _ = s.call(json!({"type":"voice_cancel","job":panel.job}));
        }
        let _ = s.call(json!({"type":"inputs_clear"}));
    }

    // The state transition consumes the exact action before native I/O.
    // Beginning twice cannot turn the second Begin into a Finish.
    fn command(&mut self, s: &Session, r: &Value) -> Result<Value> {
        let job = r["job"].as_str().ok_or(STALE)?;
        let route = self.destination_number();
        let panel = self
            .computer
            .as_mut()
            .filter(|p| p.job == job)
            .ok_or(STALE)?;
        if self.capture.as_deref() != Some(job)
            || r["confirmed"] != true
            || r["revision"] != s.revision
            || !panel.valid(s, route)
            || s.store.settings()?.0 != s.revision
        {
            return Err(STALE);
        }
        let event = match r["type"].as_str() {
            Some("voice_begin") => Event::Begin,
            Some("voice_finish") => Event::Finish,
            _ => return Err(STALE),
        };
        match panel.take.apply(event, Instant::now()) {
            Effect::Open => {
                self.phase = "connecting".into();
                self.label = "正在打开所选电脑麦克风".into();
                let now = Instant::now();
                let slot = self.slots.iter_mut().find(|v| v.job == job).ok_or(STALE)?;
                slot.started = now;
                slot.timing.press = Some(0);
                Ok(
                    json!({"type":"voice_start","source":"computer","job":job,"input":panel.endpoint.id}),
                )
            }
            Effect::Drain => {
                self.phase = "finishing".into();
                self.label = "正在收尾，等待最后的音频".into();
                Ok(json!({"type":"voice_finish","job":job}))
            }
            _ => Err(STALE),
        }
    }
    pub(super) fn press_panel(&mut self, s: &Session, r: &Value) -> Result<()> {
        self.check_pin(s)?;
        Self::require_front(s)?;
        let command = self.command(s, r)?;
        let current = |this: &Self| {
            this.computer
                .as_ref()
                .is_some_and(|p| p.valid(s, this.destination_number()))
        };
        if !current(self) || !s.call(command).is_ok_and(|v| v["ok"] == true) || !current(self) {
            self.end_panel(s, "未确认麦克风状态，本段已取消");
            return Err(STALE);
        }
        Ok(())
    }

    /// true handles an intermediate notification, false passes the
    /// terminal payload to the ordinary capture code exactly once.
    pub(super) fn computer_event(
        &mut self,
        s: &Session,
        event: &Value,
        received: Instant,
    ) -> Result<bool> {
        let route = self.destination_number();
        let Some(panel) = self.computer.as_mut() else {
            return Ok(false);
        };
        if event["job"] != panel.job || !panel.valid(s, route) {
            self.end_panel(s, STALE);
            return Err(STALE);
        }
        let edge = match (event["type"].as_str(), event["phase"].as_str()) {
            (Some("capture"), Some("connecting")) => Event::Connecting,
            (Some("capture"), Some("listening")) => Event::Sample,
            (Some("pcm"), _) => Event::Audio,
            _ => Event::Cancel,
        };
        match panel.take.apply(edge, Instant::now()) {
            Effect::Accept => {
                self.computer = None;
                Ok(false)
            }
            Effect::None if matches!(edge, Event::Connecting | Event::Sample) => {
                if panel.take.stage() == Stage::Live && edge == Event::Sample {
                    if received.elapsed() >= Duration::from_secs(3)
                        || panel.last_sample.is_some_and(|old| received < old)
                    {
                        self.end_panel(s, "音频更新迟到，已取消本段");
                        return Ok(true);
                    }
                    panel.last_sample = Some(received);
                    self.phase = "listening".into();
                    self.label = "正在听 · 再按一次 OK 完成".into();
                    self.level = event["level"].as_f64().unwrap_or(0.).clamp(0., 100.) as u64;
                    if let Some(slot) = self.slots.iter_mut().find(|v| v.job == panel.job)
                        && let Some(delta) = received.checked_duration_since(slot.started)
                    {
                        slot.timing.first.get_or_insert(delta.as_millis() as u64);
                    }
                }
                Ok(true)
            }
            _ => {
                self.end_panel(s, "电脑麦克风已停止，请核对设备和权限");
                Ok(true)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    fn input() -> Value {
        json!({"items":[{"id":"one","name":"Headset","path":"private-path"},{"id":"two","name":"Desktop"}]})
    }
    fn select(m: &mut Media, s: &mut Session) -> Result<Value> {
        if s.preferences.microphone != "computer" {
            let mut config = s.preferences.clone();
            config.microphone = "computer".into();
            s.store.save(s.revision, &config)?;
            s.snapshot()?;
        }
        let list = m.prepare_inputs(s, &input())?;
        assert!(!list.to_string().contains("private-path"));
        Ok(
            json!({"input":"two","inputName":"Desktop","list":list["list"],"tap":true,"revision":s.revision,"confirmed":true}),
        )
    }
    fn prepared(m: &mut Media, s: &mut Session) -> Result<Value> {
        let mut r = select(m, s)?;
        let endpoint = m.endpoint(s, &r)?.ok_or(STALE)?;
        assert!(m.endpoint(s, &r).is_err());
        let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
        m.capture = Some(job.clone());
        m.arm_panel(s, &job, endpoint)?;
        r["job"] = json!(job);
        r["type"] = json!("voice_begin");
        Ok(r)
    }
    fn notify(m: &mut Media, s: &Session, r: &Value, phase: &str) -> Result<bool> {
        m.computer_event(
            s,
            &json!({"job":r["job"],"type":"capture","phase":phase,"level":50}),
            Instant::now(),
        )
    }

    #[test]
    fn finished_computer_audio_need_only_contain_whole_samples() -> Result<()> {
        fixture(|m, s| {
            let mut r = prepared(m, s)?;
            m.command(s, &r)?;
            assert!(notify(m, s, &r, "listening")?);
            r["type"] = json!("voice_finish");
            m.command(s, &r)?;
            let event = json!({"type":"pcm","job":r["job"],"data":STANDARD.encode([1u8;478])});
            assert_eq!(
                m.native_event(s, &event, |_| panic!("no upload")),
                Err("自测模式不连接真实服务")
            );
            assert_eq!(m.slots[0].sample.as_ref().map(|v| v.len()), Some(478));
            assert!(!m.capturing() && m.workers.is_empty());
            Ok(())
        })
    }

    #[test]
    fn a_hid_change_cannot_stop_a_computer_take() -> Result<()> {
        fixture(|m, s| {
            let r = prepared(m, s)?;
            m.command(s, &r)?;
            assert!(notify(m, s, &r, "listening")?);
            s.inventory.changes.announce();
            m.gate.remote_change();
            s.inventory.pending();
            assert!(!m.remote_change(s));
            assert_eq!(m.state()["computer"]["step"], "live");
            assert_eq!(m.state()["job"], r["job"]);
            assert!(m.slots[0].unsealed_remote.is_none() && !m.slots[0].token.stopped());
            Ok(())
        })
    }
    #[test]
    fn explicit_endpoint_and_expiring_list_no_implicit_first_or_fallback() -> Result<()> {
        fixture(|m, s| {
            for x in [
                json!({"items":[]}),
                json!({"items":[{"id":"1","name":"Mic A"},{"id":"2","name":"mic  a"}]}),
                json!({"items":[{"id":"1","name":"a"},{"id":"1","name":"b"}]}),
                json!({"items":[{"id":"x","name":"\u{202e}X"}]}),
            ] {
                assert!(devices(&x).is_err());
            }
            for field in ["tap", "input", "inputName"] {
                let mut r = select(m, s)?;
                r[field] = Value::Null;
                assert!(m.endpoint(s, &r).is_err());
            }
            let old = select(m, s)?;
            let current = select(m, s)?;
            m.gate
                .incoming(&json!({"type":"voice_unlist","list":old["list"]}));
            m.forget_inputs(s, &old);
            assert!(m.endpoint(s, &old).is_err());
            let exact = m.endpoint(s, &current)?.ok_or(STALE)?;
            assert_eq!(
                (exact.label.as_str(), exact.id.as_str()),
                ("Desktop", "two")
            );
            let next = select(m, s)?;
            m.mics.as_mut().ok_or(STALE)?.until = Instant::now();
            assert!(m.endpoint(s, &next).is_err());
            let later = select(m, s)?;
            s.end_view();
            assert!(m.endpoint(s, &later).is_err());
            Ok(())
        })
    }

    #[test]
    fn repeat_press_is_not_a_toggle_and_no_audio_is_accepted_early() -> Result<()> {
        fixture(|m, s| {
            let mut r = prepared(m, s)?;
            assert_eq!(m.state()["computer"]["step"], "armed");
            assert!(m.workers.is_empty());
            let start = m.command(s, &r)?;
            assert_eq!(
                start,
                json!({"type":"voice_start","source":"computer","input":"two","job":r["job"]})
            );
            assert!(m.command(s, &r).is_err());
            let mut finish = r.clone();
            finish["type"] = json!("voice_finish");
            assert!(m.command(s, &finish).is_err());
            assert!(notify(m, s, &r, "listening")?);
            assert!(m.command(s, &r).is_err());
            assert_eq!(m.state()["computer"]["step"], "live");
            assert_eq!(m.command(s, &finish)?["type"], "voice_finish");
            assert!(m.command(s, &finish).is_err());
            assert!(notify(m, s, &r, "listening")?);
            assert_eq!(m.state()["computer"]["step"], "finishing");
            r["type"] = json!("pcm");
            assert!(!m.computer_event(s, &r, Instant::now())?);
            assert!(m.computer.is_none() && m.workers.is_empty());
            Ok(())
        })
    }

    #[test]
    fn no_recognition_before_finish_or_after_a_revocation() -> Result<()> {
        for mode in [
            "cancel", "urgent", "unlist", "edited", "offline", "private", "lock", "changed",
            "early", "draining",
        ] {
            fixture(|m, s| {
                let mut r = prepared(m, s)?;
                let job = r["job"].clone();
                m.command(s, &r)?;
                notify(m, s, &r, "listening")?;
                let stopped = json!({"type":"voice_cancel","job":job});
                match mode {
                    "cancel" => {
                        m.gate.incoming(&stopped);
                        m.handle(s, &stopped, |_| panic!("bad"))?;
                    }
                    "urgent" => m.gate.revoke(),
                    "unlist" => m
                        .gate
                        .incoming(&json!({"type":"voice_unlist","list":r["list"]})),
                    "edited" => s.replace_draft("other".into(), false)?,
                    "offline" => {
                        notify(m, s, &r, "cancelled")?;
                    }
                    "private" => s.sensitive = true,
                    "lock" => s.locked = true,
                    "changed" => s.end_view(),
                    "draining" => {
                        r["type"] = json!("voice_finish");
                        m.command(s, &r)?;
                        m.gate.incoming(&stopped);
                    }
                    _ => {}
                }
                m.expire(s);
                let _ = m.native_at(
                    s,
                    &json!({"type":"pcm","data":"AQE=","job":job}),
                    Instant::now(),
                    |_| panic!("no transfer"),
                );
                assert!(
                    m.workers.is_empty()
                        && !m.capturing()
                        && m.slots.is_empty()
                        && m.computer.is_none(),
                    "{mode}"
                );
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn lost_audio_stops_a_connected_but_stalled_source() -> Result<()> {
        fixture(|m, s| {
            let mut r = prepared(m, s)?;
            m.command(s, &r)?;
            notify(m, s, &r, "listening")?;
            let Some(old) = Instant::now().checked_sub(Duration::from_secs(4)) else {
                return Ok(());
            };
            m.computer.as_mut().ok_or(STALE)?.last_sample = Some(old);
            assert!(m.deadline().is_some_and(|d| d <= Instant::now()));
            r["type"] = json!("voice_finish");
            assert!(m.command(s, &r).is_err());
            m.expire(s);
            assert!(!m.capturing() && m.slots.is_empty() && m.workers.is_empty());
            Ok(())
        })
    }

    #[test]
    fn an_old_ack_does_not_close_the_next_capture() -> Result<()> {
        fixture(|m, s| {
            let first = prepared(m, s)?;
            m.end_panel(s, "cancel");
            let next = prepared(m, s)?;
            m.forget_inputs(s, &first);
            assert!(!m.native_at(
                s,
                &json!({"type":"capture","phase":"cancelled","job":first["job"]}),
                Instant::now(),
                |_| panic!("no service")
            )?);
            assert!(m.command(s, &first).is_err());
            assert_eq!(m.command(s, &next)?["input"], "two");
            assert_eq!(m.state()["computer"]["step"], "opening");
            Ok(())
        })
    }
}
