//! A one-shot level query shares a native transport with remote voice but has
//! no audio permissions, samples, destinations or service workers.
use super::*;
use moteshift_core::battery::{FRESH, Level};

const OLD: &str = "本次电量核对已失效，请重新查看";
const LIMIT: Duration = Duration::from_secs(30);
const BUSY: &str = "请先结束听写、按键观察或其他操作";

struct Request {
    id: String,
    view: u64,
    generation: u64,
    revision: u64,
    token: Arc<Permit>,
    until: Instant,
    reading: Option<Instant>,
}

impl Request {
    fn valid(&self, s: &Session, now: Instant) -> bool {
        self.view == s.view
            && self.generation == s.inventory.generation()
            && self.revision == s.revision
            && !s.private_context()
            && s.monitored
            && now < self.until
            && !self.token.stopped()
    }
}

#[derive(Default)]
pub(super) struct Meter {
    active: Option<Request>,
    sample: Option<(Level, Instant)>,
    source: Option<String>,
    note: &'static str,
}

impl Meter {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.active
            .as_ref()
            .map(|r| r.until)
            .or_else(|| self.sample.map(|(_, t)| t + FRESH))
    }

    pub(super) fn expire(&mut self, s: &Session) {
        let now = Instant::now();
        if self.active.as_ref().is_some_and(|p| !p.valid(s, now)) {
            self.clear(s);
            self.note = "电量核对已中断或超时";
        }
        if self
            .sample
            .is_some_and(|(v, t)| v.visible(now.checked_duration_since(t)).is_none())
        {
            self.reset();
            self.note = "上次读数已过期";
        }
    }

    pub(super) fn reset(&mut self) {
        self.sample = None;
        self.source = None;
        self.note = "";
    }

    fn receive(&mut self, value: &Value, received: Instant) {
        self.source = None;
        self.sample = Level::read(value.as_u64()).map(|v| (v, received));
        self.note = if self.sample.is_none() {
            "未读到有效电量，请检查连接和蓝牙权限"
        } else {
            ""
        };
    }

    pub(super) fn state(&self) -> Value {
        let now = Instant::now();
        let sample = self.sample.and_then(|(v, t)| {
            let age = now.checked_duration_since(t)?;
            let (level, low) = v.visible(Some(age))?;
            Some((level, low, age.as_millis() as u64))
        });
        json!({"source":self.source,"active":self.active.as_ref().map(|p|p.id.as_str()),
               "reading":self.active.as_ref().is_some_and(|p|p.reading.is_some()),
               "value":sample.map(|s|s.0),"low":sample.is_some_and(|s|s.1),
               "age":sample.map(|s|s.2),"note":self.note})
    }

    pub(super) fn clear(&mut self, s: &Session) -> bool {
        let changed = self.active.is_some() || self.sample.is_some() || !self.note.is_empty();
        self.reset();
        if let Some(p) = self.active.take() {
            p.token.stop();
            if p.reading.is_some() {
                let _ = s.call(json!({"type":"battery_stop","job":p.id}));
            }
        }
        changed
    }

    fn confirm(&mut self, s: &Session, r: &Value, now: Instant) -> Result<String> {
        let p = self.active.as_mut().ok_or(OLD)?;
        if r["token"] != p.id
            || r["confirmed"] != true
            || r["revision"] != p.revision
            || p.reading.is_some()
            || !p.valid(s, now)
            || s.store.settings()?.0 != p.revision
            || !p.valid(s, Instant::now())
        {
            return Err(OLD);
        }
        p.reading = Some(now);
        p.until = now + LIMIT;
        Ok(p.id.clone())
    }

    pub(super) fn result(
        &mut self,
        s: &Session,
        event: &Value,
        received: Instant,
        gate: &Gate,
        front: impl FnOnce() -> bool,
    ) -> bool {
        let Some(p) = self
            .active
            .take_if(|p| event["job"] == p.id && p.reading.is_some())
        else {
            return false;
        };
        let start = p.reading.unwrap_or(p.until);
        let now = Instant::now();
        let valid = (start..=now).contains(&received)
            && p.valid(s, now)
            && s.store.settings().is_ok_and(|(rev, _)| rev == p.revision)
            && front();
        self.reset();
        if valid {
            // Serialize the single in-memory update with an incoming drop. All
            // queries of the foreground and settings have already completed.
            let _ = gate.commit_local(&p.token, || {
                if !p.valid(s, Instant::now()) {
                    return Err(OLD);
                }
                self.receive(&event["value"], received);
                self.source = Some(p.id.clone());
                Ok(())
            });
        }
        p.token.stop();
        true
    }
}

impl Media {
    pub fn battery_busy(&self) -> bool {
        self.meter.active.is_some()
    }
    pub fn forget_battery(&mut self, s: &Session) -> bool {
        self.meter.clear(s)
    }
    pub fn battery_drop(&mut self, s: &Session, r: &Value) -> bool {
        (self
            .meter
            .source
            .as_ref()
            .is_some_and(|id| id == &r["token"])
            || self
                .meter
                .active
                .as_ref()
                .is_some_and(|p| p.id == r["token"]))
            && self.forget_battery(s)
    }
    fn prepare_battery(&mut self, s: &Session) -> Result<Value> {
        if !self.command_ready() || !s.monitored || s.private_context() {
            return Err(BUSY);
        }
        let id = format!("power-{:016x}{:016x}", local_ref()?, local_ref()?);
        let token = self.gate.arm(self.entered, &id, "@battery");
        if token.stopped() {
            return Err(OLD);
        }
        let reply = json!({"token":id,"remaining":LIMIT.as_millis() as u64});
        self.meter.reset();
        self.meter.active = Some(Request {
            id,
            view: s.view,
            generation: s.inventory.generation(),
            revision: s.revision,
            token,
            until: Instant::now() + LIMIT,
            reading: None,
        });
        Ok(reply)
    }

    pub fn battery_request(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        Self::require_front(s)?;
        self.meter.expire(s);
        if !s.monitored || r["revision"] != s.revision || s.store.settings()?.0 != s.revision {
            return Err(OLD);
        }
        match r["type"].as_str() {
            Some("battery_prepare") => self.prepare_battery(s),
            Some("battery_read") => {
                if !self.media_idle()
                    || r["confirmed"] != true
                    || !self.meter.active.as_ref().is_some_and(|p| {
                        p.id == r["token"] && p.reading.is_none() && p.valid(s, Instant::now())
                    })
                {
                    return Err(OLD);
                }
                let device = s.handle(&json!({"type":"device"}))?;
                if device["identity"] != "single" || device["inventory_complete"] != true {
                    self.forget_battery(s);
                    self.meter.note = "请只连接一只可核对的 RC003";
                } else {
                    Self::require_front(s)?;
                    let job = self.meter.confirm(s, r, Instant::now())?;
                    if let Err(reason) = s.call(json!({"type":"battery_start","job":job})) {
                        self.forget_battery(s);
                        self.meter.note = "未能开始读取，请检查蓝牙权限和连接";
                        return Err(reason);
                    }
                }
                Ok(json!({"device":device,"state":self.state()}))
            }
            _ => Err(OLD),
        }
    }

    pub(super) fn capture_battery(&mut self, event: &Value, received: Instant) {
        let now = Instant::now();
        if self.slots.iter().any(|p| {
            p.job == event["job"]
                && !p.token.stopped()
                && (p.started..=now).contains(&received)
                && now < p.cutoff()
        }) {
            self.meter.receive(&event["value"], received);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    fn issue(m: &mut Media, s: &mut Session) -> Result<Value> {
        s.monitored = true;
        let preview = m.prepare_battery(s)?;
        let request = json!({"token":preview["token"],"revision":s.revision,"confirmed":true});
        assert!(m.battery_busy() && !m.command_ready());
        assert!(m.prepare_battery(s).is_err());
        Ok(request)
    }
    fn answer(r: &Value, value: Value) -> Value {
        json!({"type":"battery_result","job":r["token"],"value":value})
    }
    #[test]
    fn a_change_during_foreground_recheck_invalidates_the_reply() -> Result<()> {
        fixture(|m, s| {
            let r = issue(m, s)?;
            m.meter.confirm(s, &r, Instant::now())?;
            let stamp = s.inventory.changes.clone();
            assert!(
                m.meter
                    .result(s, &answer(&r, json!(60)), Instant::now(), &m.gate, || {
                        stamp.announce();
                        true
                    })
            );
            assert!(m.state()["meter"]["value"].is_null());
            Ok(())
        })
    }
    #[test]
    fn one_explicit_read_no_capture_and_no_replay() -> Result<()> {
        fixture(|m, s| {
            assert!(m.prepare_battery(s).is_err());
            let r = issue(m, s)?;
            let reply = answer(&r, json!(0));
            assert!(!m.native_event(s, &reply, |_| panic!("unexpected worker"))?);
            for key in ["token", "confirmed", "revision"] {
                let mut altered = r.clone();
                altered[key] = Value::Null;
                assert!(m.meter.confirm(s, &altered, Instant::now()).is_err());
            }
            m.meter.confirm(s, &r, Instant::now())?;
            assert!(m.meter.confirm(s, &r, Instant::now()).is_err());
            let wrong = answer(&json!({"token":"other"}), json!(90));
            assert!(!m.native_event(s, &wrong, |_| panic!("unexpected worker"))?);
            assert!(m.meter.result(s, &reply, Instant::now(), &m.gate, || true));
            assert_eq!(m.state()["meter"]["value"], 0);
            assert_eq!(m.state()["meter"]["low"], true);
            assert!(m.command_ready() && m.slots.is_empty() && !m.capturing());
            assert!(!m.native_event(s, &answer(&r, json!(90)), |_| panic!("unexpected worker"))?);
            assert_eq!(m.state()["meter"]["value"], 0);
            assert!(m.battery_drop(s, &r)); // UI closed while the reply was in transit.
            assert!(m.state()["meter"]["value"].is_null());
            Ok(())
        })
    }

    #[test]
    fn obsolete_receipts_never_restore_a_level() -> Result<()> {
        for case in 0..15 {
            fixture(|m, s| {
                let r = issue(m, s)?;
                let id = m.meter.confirm(s, &r, Instant::now())?;
                let drop = json!({"type":"battery_drop","token":id});
                let mut reply = answer(&r, json!(78));
                let mut at = Instant::now();
                match case {
                    0 => m.gate.incoming(&drop),
                    1 => m.gate.revoke(),
                    2 => s.end_view(),
                    3 => s.sensitive = true,
                    4 => s.locked = true,
                    5 => s.monitored = false,
                    6 => m.meter.active.as_mut().ok_or(OLD)?.until = at,
                    7 => {
                        s.store.save(s.revision, &s.preferences)?;
                    }
                    8 => at += Duration::from_secs(50),
                    9 => at -= Duration::from_secs(1),
                    10 => reply["value"] = json!(101),
                    11 => reply["value"] = Value::Null,
                    12 => reply["value"] = json!(52.5),
                    _ => {}
                }
                let gate = m.gate.clone();
                assert!(m.meter.result(s, &reply, at, &m.gate, || {
                    if case == 13 {
                        gate.incoming(&drop);
                    }
                    case != 14
                }));
                assert!(
                    m.state()["meter"]["value"].is_null() && !m.battery_busy(),
                    "case {case}"
                );
                Ok(())
            })?;
        }
        Ok(())
    }
    #[test]
    fn late_cancellation_cannot_retire_a_new_request_and_expiry_clears_the_sample() -> Result<()> {
        fixture(|m, s| {
            let old = issue(m, s)?;
            m.meter.confirm(s, &old, Instant::now())?;
            m.forget_battery(s);
            let r = issue(m, s)?;
            m.gate
                .incoming(&json!({"type":"battery_drop","token":old["token"]}));
            assert!(!m.battery_drop(s, &old));
            m.meter.confirm(s, &r, Instant::now())?;
            assert!(!m.native_event(s, &answer(&old, json!(40)), |_| panic!("unexpected worker"))?);
            assert!(
                m.meter
                    .result(s, &answer(&r, json!(100)), Instant::now(), &m.gate, || true)
            );
            assert_eq!(m.state()["meter"]["value"], 100);
            m.meter.sample.as_mut().ok_or(OLD)?.1 -= FRESH;
            assert!(m.state()["meter"]["value"].is_null());
            m.expire(s);
            assert!(m.meter.deadline().is_none());
            assert_eq!(m.state()["meter"]["note"], "上次读数已过期");
            Ok(())
        })
    }

    #[test]
    fn a_voice_sample_requires_its_original_live_job() -> Result<()> {
        fixture(|m, s| {
            let id = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            m.capture = Some(id.clone());
            assert!(issue(m, s).is_err());
            let event = json!({"type":"battery","job":id,"value":20});
            assert!(m.native_event(s, &event, |_| panic!("unexpected worker"))?);
            assert_eq!(m.state()["meter"]["value"], 20);
            m.slots[0].token.stop();
            m.forget_battery(s);
            m.native_event(s, &event, |_| panic!("unexpected worker"))?;
            assert!(m.state()["meter"]["value"].is_null());
            Ok(())
        })
    }
}
