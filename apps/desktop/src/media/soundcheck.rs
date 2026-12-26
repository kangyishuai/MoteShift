//! One foreground RC003 meter. Never allocate a dictation segment, pass a
//! service, or return data from the editor in any sound-check message.
use super::*;
use moteshift_core::soundcheck::{Check, Event, Reading, Stage};

const OLD: &str = "本次试音已失效，请回到遥控器页面重新核对";
const BUSY: &str = "请先结束录音、验键、双机或其他正在进行的操作";
const DENIED: &str = "请先核对蓝牙权限和连接，再准备试音";

// Separate the irreversible local revocation from the native shutdown
// acknowledgement. Keep only the most recent job and a fixed status.
pub(super) struct Stop {
    id: String,
    status: &'static str,
}

const UNCONFIRMED: &str = "未确认上次试音已停止，请松开语音键，急停并退出轻遥";
const CLOSING: &str = "上次设备还在收尾，稍后再准备试音";

fn stopped(job: &str, result: Result<Value>) -> &'static str {
    let Ok(reply) = result else { return "unknown" };
    if job.is_empty() {
        return "unknown";
    }
    if reply == json!({"ok":true,"job":job,"pending":true}) {
        "requested"
    } else if reply == json!({"ok":true,"job":job,"pending":false}) {
        "retired"
    } else {
        "unknown"
    }
}

impl Stop {
    // Only a read of the pending job can change its receipt. An ambiguous
    // release is sticky, even if a delayed response subsequently arrives.
    fn observe_idle(&mut self, result: Result<Value>) -> Result<()> {
        match self.status {
            "retired" | "inactive" => return Ok(()),
            "requested" if !self.id.is_empty() => {}
            _ => return Err(UNCONFIRMED),
        }
        match result {
            Ok(reply) if reply == json!({"ok":true,"job":self.id,"idle":true}) => {
                self.status = "retired";
                Ok(())
            }
            Ok(reply) if reply == json!({"ok":true,"job":self.id,"idle":false}) => Err(CLOSING),
            _ => {
                self.status = "unknown";
                Err(UNCONFIRMED)
            }
        }
    }
}

pub(super) struct Trial {
    id: String,
    permit: Arc<Permit>,
    began: Instant,
    activated: Option<Instant>,
    view: u64,
    generation: u64,
    revision: u64,
    permission: bool,
    cycle: Check,
    sequence: u64,
}

impl Trial {
    pub(super) fn deadline(&self) -> Instant {
        self.began + Duration::from_millis(self.cycle.deadline())
    }

    fn current(&self, s: &Session, now: Instant) -> bool {
        !s.private_context()
            && s.monitored
            && s.revision == self.revision
            && s.view == self.view
            && s.inventory.unchanged(self.generation)
            && now >= self.began
            && now < self.deadline()
            && !self.permit.stopped()
    }

    fn step(&mut self, event: Event, now: Instant) -> Stage {
        self.sequence = self.sequence.saturating_add(1);
        let ms = now.saturating_duration_since(self.began).as_millis() as u64;
        self.cycle.apply(ms, now >= self.began, event)
    }

    fn response(&self) -> Value {
        let phase = match self.cycle.stage() {
            Stage::Preview => "preview",
            Stage::Connecting => "connecting",
            Stage::Ready => "ready",
            Stage::Measuring => "measuring",
            Stage::Stopped => "stopped",
            Stage::Complete(_) => "complete",
        };
        let mut data = json!({"type":"soundcheck","token":self.id,"phase":phase,
            "sequence":self.sequence,"level":self.cycle.level(),"permission":self.permission});
        if let Stage::Complete(r) = self.cycle.stage() {
            data["reading"] = json!({"packets":r.packets,"samples":r.samples,"peak":r.peak,
                "clipped":r.clipped,"first_us":r.first_us,"held_us":r.held_us,"released":true});
        }
        data
    }

    fn matches(&self, s: &Session, r: &Value) -> bool {
        r["token"] == self.id
            && r["revision"] == self.revision
            && r["permission"] == self.permission
            && s.draft_origin(r)
            && r["confirmed"] == true
            && self.cycle.stage() == Stage::Preview
            && self.current(s, Instant::now())
    }

    fn stop(mut self, s: &Session) -> (Value, Stop) {
        self.permit.stop();
        let status = if self.activated.is_some() {
            stopped(
                &self.id,
                s.call(json!({"type":"soundcheck_stop","job":self.id})),
            )
        } else {
            "inactive"
        };
        self.step(Event::Cancel, Instant::now());
        let mut event = self.response();
        event["stop"] = json!(status);
        (
            event,
            Stop {
                id: self.id,
                status,
            },
        )
    }
}

// The native permission prompt, when necessary on macOS, is a separate
// request. It cannot silently turn into a microphone trial after a grant.
fn permission_mode(d: &Value, mac: bool) -> Result<bool> {
    if d["identity"] != "single" || d["inventory_complete"] != true || d["matched"] != true {
        return Err("请只连接一只可核对的 RC003");
    }
    if !mac {
        return Ok(false);
    }
    match d["radioAccess"].as_str() {
        Some("allowed") if d["bluetooth"] == true => Ok(false),
        Some("undecided") => Ok(true),
        _ => Err(DENIED),
    }
}

const CHECKPOINTS: [&str; 10] = [
    "group", "access", "open", "profile", "channels", "control", "format", "audio", "wait",
    "stream",
];

// These diagnostics can only describe an interrupted trial. No phase
// transition, native receipt or device string is taken from the label.
fn cancelled_checkpoint(value: &Value, job: &str) -> Option<&'static str> {
    let point = value.get("checkpoint")?.as_str()?;
    let name = CHECKPOINTS.into_iter().find(|&k| k == point)?;
    (!job.is_empty()
        && value == &json!({"type":"soundcheck","phase":"cancelled","job":job,"level":0,"checkpoint":name}))
        .then_some(name)
}

fn describe_interruption(message: &mut Value, job: &str, point: &'static str) {
    if message["phase"] == "stopped" && message["token"] == job && message["stop"] == "retired" {
        message["checkpoint"] = json!(point);
    }
}

fn parse_event(value: &Value) -> Option<Event> {
    let fields = value.as_object()?;
    if value["type"] != "soundcheck"
        || fields.keys().any(|k| {
            !matches!(
                k.as_str(),
                "type"
                    | "phase"
                    | "job"
                    | "level"
                    | "packets"
                    | "samples"
                    | "peak"
                    | "clipped"
                    | "first_us"
                    | "held_us"
                    | "released"
            )
        })
    {
        return None;
    }
    match value["phase"].as_str()? {
        "ready" if fields.len() == 4 && value["level"] == 0 => Some(Event::Ready),
        "starting" if fields.len() == 4 && value["level"] == 0 => Some(Event::Press),
        "listening" if fields.len() == 4 => {
            Some(Event::Level(u8::try_from(value["level"].as_u64()?).ok()?))
        }
        "end" if fields.len() == 10 => Some(Event::End(Reading {
            packets: value["packets"].as_u64()?,
            samples: value["samples"].as_u64()?,
            peak: value["peak"].as_u64()?,
            clipped: value["clipped"].as_u64()?,
            first_us: match value.get("first_us")? {
                Value::Null => None,
                n => Some(n.as_u64()?),
            },
            held_us: value["held_us"].as_u64()?,
            released: value["released"].as_bool()?,
        })),
        _ => None,
    }
}

impl Media {
    pub fn sound_busy(&self) -> bool {
        self.sound.is_some()
    }

    // A lightweight worker must not exit as idle before its receipt is
    // settled. This does not block explicit quit or the same-job idle read.
    pub(super) fn unresolved_sound_stop(&self) -> bool {
        self.sound_stop
            .as_ref()
            .is_some_and(|receipt| !matches!(receipt.status, "inactive" | "retired"))
    }

    fn retire_check(&mut self, s: &Session, p: Trial) -> Value {
        let (message, stop) = p.stop(s);
        self.sound_stop = Some(stop);
        message
    }
    pub fn stop_sound(&mut self, s: &Session) -> Option<Value> {
        let p = self.sound.take()?;
        Some(self.retire_check(s, p))
    }

    /// A lost preview reply must not strand a reservation. Supersession
    /// applies only before the native check is authorized.
    pub fn retire_sound_preview(&mut self, s: &Session) -> Option<Value> {
        if self.sound.as_ref().is_some_and(|p| p.activated.is_none()) {
            return self.stop_sound(s);
        }
        None
    }

    pub fn reject_sound_preview(&mut self, s: &Session, r: &Value) {
        if self
            .sound
            .as_ref()
            .is_some_and(|p| p.cycle.stage() == Stage::Preview && r["token"] == p.id)
        {
            self.stop_sound(s);
        }
    }

    pub fn sound_drop(&mut self, s: &Session, r: &Value) -> Value {
        if self.sound.as_ref().is_some_and(|p| r["token"] == p.id) {
            self.stop_sound(s);
        }
        let receipt = self.sound_stop.as_ref().filter(|v| r["token"] == v.id);
        json!({"stop":receipt.map_or("inactive", |v|v.status)})
    }

    pub fn expire_sound(&mut self, s: &Session) -> Option<Value> {
        if self
            .sound
            .as_ref()
            .is_some_and(|p| !p.current(s, Instant::now()))
        {
            self.stop_sound(s)
        } else {
            None
        }
    }

    fn sound_idle(&self) -> bool {
        self.media_idle()
            && !self.battery_busy()
            && self.inspection.deadline().is_none()
            && self.probe.is_none()
            && self.mics.is_none()
            && self.computer.is_none()
            && self.slots.iter().all(|slot| slot.sample.is_none())
    }

    fn prepare_sound(&mut self, s: &Session, permission: bool) -> Result<Value> {
        if self
            .sound_stop
            .as_ref()
            .is_some_and(|v| v.status == "unknown")
        {
            return Err(UNCONFIRMED);
        }
        if self.sound_busy() || !self.sound_idle() || s.private_context() || !s.monitored {
            return Err(BUSY);
        }
        if let Some(previous) = self.sound_stop.as_mut().filter(|v| v.status == "requested") {
            previous.observe_idle(s.call(json!({"type":"soundcheck_idle","job":previous.id})))?;
        }
        let id = format!("meter-{:016x}{:016x}", local_ref()?, local_ref()?);
        let permit = self.gate.arm(self.entered, &id, "@soundcheck");
        if permit.stopped() {
            return Err(OLD);
        }
        let trial = Trial {
            id,
            permit,
            began: Instant::now(),
            view: s.view,
            generation: s.inventory.generation(),
            revision: s.revision,
            activated: None,
            permission,
            cycle: Check::default(),
            sequence: 0,
        };
        let reply = trial.response();
        self.sound = Some(trial);
        Ok(reply)
    }

    fn confirm_sound(&mut self, s: &Session, r: &Value) -> Result<Value> {
        if !self.sound_idle() {
            return Err(BUSY);
        }
        let p = self.sound.as_mut().ok_or(OLD)?;
        if !p.matches(s, r) || s.store.settings()?.0 != p.revision || !p.current(s, Instant::now())
        {
            return Err(OLD);
        }
        let now = Instant::now();
        if p.step(Event::Confirm, now) != Stage::Connecting {
            return Err(OLD);
        }
        // The renderer supplies no input device, service or routing fields.
        Ok(json!({"type":"soundcheck_start","job":p.id,"permission":p.permission}))
    }

    // Activation marks the call boundary. A cancelled preview has no native
    // resources to release. A lost reply still requires the matching stop.
    fn dispatch_check(
        &mut self,
        s: &Session,
        start: Value,
        call: impl FnOnce(Value) -> Result<Value>,
    ) -> Result<Value> {
        let p = self.sound.as_mut().ok_or(OLD)?;
        if p.activated.is_some() || p.cycle.stage() != Stage::Connecting || start["job"] != p.id {
            return Err(OLD);
        }
        let now = Instant::now();
        if !p.current(s, now) {
            self.stop_sound(s);
            return Err(OLD);
        }
        p.activated = Some(now);
        let reply = call(start);
        if !matches!(&reply,Ok(v) if *v==json!({"ok":true})) {
            if matches!(reply,Ok(v) if v==json!({"started":false,"job":p.id})) {
                p.activated = None;
            }
            self.stop_sound(s);
            return Err(DENIED);
        }
        if self.expire_sound(s).is_some() {
            return Err(OLD);
        }
        Ok(self.sound.as_ref().ok_or(OLD)?.response())
    }

    pub fn sound_request(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        Self::require_front(s)?;
        if !s.monitored
            || !s.inventory.current(r)
            || r["revision"] != s.revision
            || !s.draft_origin(r)
            || s.store.settings()?.0 != s.revision
            || !self.sound_idle()
        {
            return Err(OLD);
        }
        let d = s.handle(&json!({"type":"device"}))?;
        let permission = permission_mode(&d, cfg!(target_os = "macos"))?;
        if !s.inventory.current(r) {
            return Err(OLD);
        }
        Self::require_front(s)?;
        match r["type"].as_str() {
            Some("soundcheck_prepare") => self.prepare_sound(s, permission),
            Some("soundcheck_confirm") if r["permission"] == permission => {
                let start = self.confirm_sound(s, r)?;
                self.dispatch_check(s, start, |command| s.call(command))
            }
            _ => Err(OLD),
        }
    }

    pub fn sound_event(&mut self, s: &Session, data: &Value, received: Instant) -> Option<Value> {
        if self.sound.is_none()
            && let Some(stop) = self.sound_stop.as_mut().filter(|v| v.status == "requested")
            && (data == &json!({"type":"soundcheck","phase":"cancelled","job":stop.id,"level":0})
                || cancelled_checkpoint(data, &stop.id).is_some())
        {
            // A late failure may arrive after the user closed the panel and
            // disconnected the remote. Read the receipt, never send Stop twice.
            let reply = s.call(json!({"type":"soundcheck_idle","job":stop.id}));
            if stop.observe_idle(reply) == Err(UNCONFIRMED) {
                return Some(json!({"type":"error","message":UNCONFIRMED}));
            }
            return None;
        }
        self.sound_progress(s, data, received, || Self::require_front(s).is_ok())
    }

    fn sound_progress(
        &mut self,
        s: &Session,
        data: &Value,
        received: Instant,
        front: impl FnOnce() -> bool,
    ) -> Option<Value> {
        let p = self.sound.as_mut()?;
        if data["job"] != p.id {
            return None;
        }
        let now = Instant::now();
        if p.permission
            || !p.current(s, now)
            || p.activated.is_none_or(|t| received < t || received > now)
            || !front()
        {
            return self.stop_sound(s);
        }
        if let Some(point) = cancelled_checkpoint(data, &p.id) {
            let job = p.id.clone();
            let mut message = self.stop_sound(s)?;
            describe_interruption(&mut message, &job, point);
            return Some(message);
        }
        let Some(event) = parse_event(data) else {
            return self.stop_sound(s);
        };
        if matches!(event, Event::End(_)) {
            let mut p = self.sound.take()?;
            if s.store
                .settings()
                .is_ok_and(|(revision, _)| revision == p.revision)
            {
                let permit = p.permit.clone();
                // The final state change shares the same lock as cancellation.
                let result = self.gate.commit_local(&permit, || {
                    let now = Instant::now();
                    if !p.current(s, now) || !matches!(p.step(event, now), Stage::Complete(_)) {
                        return Err(OLD);
                    }
                    Ok(p.response())
                });
                if let Ok(done) = result {
                    return Some(done);
                }
            }
            return Some(self.retire_check(s, p));
        }
        let now = Instant::now();
        if !p.current(s, now) || p.step(event, now) == Stage::Stopped || p.permit.stopped() {
            return self.stop_sound(s);
        }
        Some(p.response())
    }
}

// Inject only typed local events. No microphone, Bluetooth or provider is
// opened by these tests. The production confirmation path denies test mode.
#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    fn arm(m: &mut Media, s: &mut Session, permission: bool) -> Result<Value> {
        assert!(s.testing);
        m.sound_stop = None;
        s.monitored = true;
        m.entered = m.gate.epoch();
        let preview = m.prepare_sound(s, permission)?;
        assert_eq!(preview["phase"], "preview");
        assert!(m.sound_busy() && !m.command_ready() && m.needs_foreground() && m.has_local_work());
        assert!(m.prepare_sound(s, false).is_err());
        let review = json!({"confirmed":true,"revision":s.revision,"editorView":s.view.to_string(),
            "token":preview["token"],"permission":permission});
        Ok(review)
    }
    fn sample(r: &Value, phase: &str) -> Value {
        if phase == "end" {
            json!({"type":"soundcheck","phase":phase,"job":r["token"],"released":true,
                "peak":12000,"clipped":0,"samples":2400,"packets":10,"first_us":133000,"held_us":298000})
        } else {
            json!({"type":"soundcheck","phase":phase,"job":r["token"],"level":if phase=="listening"{66}else{0}})
        }
    }
    fn send(m: &mut Media, s: &Session, r: &Value, phase: &str) -> Result<Value> {
        m.sound_progress(s, &sample(r, phase), Instant::now(), || true)
            .ok_or("missing status")
    }
    fn measuring(m: &mut Media, s: &mut Session) -> Result<Value> {
        let r = arm(m, s, false)?;
        let start = m.confirm_sound(s, &r)?;
        assert_eq!(
            start,
            json!({"type":"soundcheck_start","job":r["token"],"permission":false})
        );
        m.dispatch_check(s, start, |_| Ok(json!({"ok":true})))?;
        assert!(m.confirm_sound(s, &r).is_err());
        m.reject_sound_preview(s, &r);
        assert!(m.sound_busy());
        assert_eq!(send(m, s, &r, "ready")?["phase"], "ready");
        assert_eq!(send(m, s, &r, "starting")?["phase"], "measuring");
        Ok(r)
    }
    #[test]
    fn diagnostic_is_closed_to_other_jobs_and_cannot_certify_release() {
        for point in CHECKPOINTS {
            let input = json!({"type":"soundcheck","phase":"cancelled","job":"trial","level":0,"checkpoint":point});
            assert_eq!(cancelled_checkpoint(&input, "trial"), Some(point));
            assert!(parse_event(&input).is_none());
            assert_eq!(cancelled_checkpoint(&input, "old"), None);
            for (key, value) in [
                ("phase", json!("end")),
                ("checkpoint", json!("other")),
                ("level", json!(1)),
                ("extra", json!("private")),
            ] {
                let mut bad = input.clone();
                bad[key] = value;
                assert!(cancelled_checkpoint(&bad, "trial").is_none());
            }
            for status in ["unknown", "requested", "inactive", "retired"] {
                let mut reply =
                    json!({"type":"soundcheck","phase":"stopped","stop":status,"token":"trial"});
                describe_interruption(&mut reply, "old", point);
                assert!(reply.get("checkpoint").is_none());
                describe_interruption(&mut reply, "trial", point);
                assert_eq!(
                    reply["checkpoint"].as_str(),
                    (status == "retired").then_some(point)
                );
                assert_eq!(reply["stop"], status);
                assert!(reply.get("reading").is_none());
            }
        }
    }

    #[test]
    fn native_interruption_retires_the_trial_and_never_revives_it() -> Result<()> {
        fixture(|m, s| {
            let r = measuring(m, s)?;
            let mut cancel = sample(&r, "cancelled");
            cancel["checkpoint"] = json!("stream");
            let result = m
                .sound_progress(s, &cancel, Instant::now(), || true)
                .ok_or(OLD)?;
            // The synthetic session refuses the real stop. The diagnostic
            // must not displace the more important release warning.
            assert_eq!(result["stop"], "unknown");
            assert_eq!(result["phase"], "stopped");
            assert!(result.get("checkpoint").is_none() && result.get("reading").is_none());
            assert!(m.sound_event(s, &cancel, Instant::now()).is_none());
            assert!(send(m, s, &r, "end").is_err());
            assert_eq!(m.prepare_sound(s, false), Err(UNCONFIRMED));
            Ok(())
        })
    }

    #[test]
    fn cancelled_before_dispatch_and_explicit_rejection_have_no_worker() -> Result<()> {
        fixture(|m, s| {
            let r = arm(m, s, false)?;
            let start = m.confirm_sound(s, &r)?;
            m.sound.as_ref().ok_or(OLD)?.permit.stop();
            assert_eq!(
                m.dispatch_check(s, start, |_| panic!("cancelled worker started")),
                Err(OLD)
            );
            assert_eq!(m.sound_drop(s, &r)["stop"], "inactive");
            m.entered = m.gate.epoch();
            let next = m.prepare_sound(s, false)?;
            let r = json!({"confirmed":true,"revision":s.revision,"editorView":s.view.to_string(),
                "token":next["token"],"permission":false});
            let start = m.confirm_sound(s, &r)?;
            assert_eq!(
                m.dispatch_check(s, start, |v| Ok(json!({"job":v["job"],"started":false}))),
                Err(DENIED)
            );
            assert_eq!(m.sound_drop(s, &r)["stop"], "inactive");
            Ok(())
        })
    }

    #[test]
    fn lost_start_and_late_shutdown_failures_stay_blocked() -> Result<()> {
        for response in [
            Err("unavailable"),
            Ok(json!({"job":"wrong","started":false})),
            Ok(json!({"ok":true,"started":false})),
        ] {
            fixture(|m, s| {
                let r = arm(m, s, false)?;
                let start = m.confirm_sound(s, &r)?;
                assert_eq!(m.dispatch_check(s, start, |_| response), Err(DENIED));
                assert_eq!(m.sound_drop(s, &r)["stop"], "unknown");
                assert_eq!(m.prepare_sound(s, false), Err(UNCONFIRMED));
                Ok(())
            })?;
        }
        fixture(|m, s| {
            let r = measuring(m, s)?;
            m.sound_drop(s, &r);
            m.sound_stop.as_mut().ok_or(OLD)?.status = "requested";
            let mut late = json!({"type":"soundcheck","phase":"cancelled","job":"old","level":0});
            assert!(m.sound_event(s, &late, Instant::now()).is_none());
            assert_eq!(m.sound_drop(s, &r)["stop"], "requested");
            late["job"] = r["token"].clone();
            assert_eq!(
                m.sound_event(s, &late, Instant::now()),
                Some(json!({"type":"error","message":UNCONFIRMED}))
            );
            assert!(m.sound_event(s, &late, Instant::now()).is_none());
            assert_eq!(m.sound_drop(s, &r)["stop"], "unknown");
            assert!(send(m, s, &r, "end").is_err());
            assert_eq!(m.prepare_sound(s, false), Err(UNCONFIRMED));
            Ok(())
        })
    }

    #[test]
    fn idle_retirement_waits_for_the_original_shutdown_receipt() -> Result<()> {
        fixture(|m, s| {
            let preview = arm(m, s, false)?;
            assert_eq!(m.sound_drop(s, &preview)["stop"], "inactive");
            assert!(!m.has_local_work());
            let trial = measuring(m, s)?;
            m.sound_drop(s, &trial);
            assert!(m.has_local_work() && !m.sound_busy());
            let job = trial["token"].clone();
            let idle = json!({"ok":true,"job":job,"idle":true});
            assert_eq!(
                m.sound_stop
                    .as_mut()
                    .ok_or(OLD)?
                    .observe_idle(Ok(idle.clone())),
                Err(UNCONFIRMED)
            );
            assert!(m.has_local_work());
            let pending = measuring(m, s)?;
            m.sound_drop(s, &pending);
            m.sound_stop.as_mut().ok_or(OLD)?.status = "requested";
            assert!(!m.sound_busy() && m.has_local_work());
            let mut late = sample(&trial, "cancelled");
            late["checkpoint"] = json!("audio");
            assert!(m.sound_event(s, &late, Instant::now()).is_none());
            assert!(m.has_local_work());
            let receipt = m.sound_stop.as_mut().ok_or(OLD)?;
            receipt.observe_idle(Ok(json!({"ok":true,"job":pending["token"],"idle":true})))?;
            assert!(!m.has_local_work());
            Ok(())
        })
    }

    #[test]
    fn missing_or_contradictory_release_evidence_is_not_confirmation() {
        for reply in [
            json!({"ok":true}),
            json!({"ok":false,"job":"one","pending":false}),
            json!({"ok":true,"job":"one","pending":"false"}),
            json!({"ok":true,"job":"one","pending":false,"error":"failed"}),
            json!({"ok":true,"job":"another","pending":false}),
            json!({"ok":true,"job":"one","idle":true}),
        ] {
            assert_eq!(stopped("one", Ok(reply)), "unknown");
        }
        assert_eq!(
            stopped("", Ok(json!({"ok":true,"job":"","pending":false}))),
            "unknown"
        );
        assert_eq!(stopped("one", Err("fixture")), "unknown");
        assert_eq!(
            stopped("one", Ok(json!({"ok":true,"job":"one","pending":true}))),
            "requested"
        );
        assert_eq!(
            stopped("one", Ok(json!({"ok":true,"job":"one","pending":false}))),
            "retired"
        );
    }

    #[test]
    fn only_the_matching_idle_read_can_retire_a_pending_worker() {
        let pending = || Stop {
            id: "one".into(),
            status: "requested",
        };
        let done = || Ok(json!({"ok":true,"job":"one","idle":true}));
        let mut good = pending();
        for _ in 0..2 {
            assert_eq!(
                good.observe_idle(Ok(json!({"ok":true,"job":"one","idle":false}))),
                Err(CLOSING)
            );
            assert_eq!(good.status, "requested");
        }
        assert_eq!(good.observe_idle(done()), Ok(()));
        assert_eq!(good.status, "retired");
        for result in [
            Err("fixture"),
            Ok(json!({"ok":true,"idle":true})),
            Ok(json!({"ok":true,"job":"other","idle":true})),
            Ok(json!({"ok":true,"job":"one","idle":1})),
            Ok(json!({"ok":true,"job":"one","idle":true,"pending":true})),
            Ok(json!({"ok":false,"job":"one","idle":true})),
            Ok(json!({"ok":true,"job":"one","pending":false})),
        ] {
            let mut stop = pending();
            assert_eq!(stop.observe_idle(result), Err(UNCONFIRMED));
            assert_eq!(stop.observe_idle(done()), Err(UNCONFIRMED));
            assert_eq!(stop.status, "unknown");
        }
    }

    #[test]
    fn first_conclusive_or_unknown_idle_read_is_terminal() {
        // Five possible replies over four read-only checks. A missing response
        // cannot be repaired with a later result for this or any other job.
        for mut sequence in 0..5_usize.pow(4) {
            let mut stop = Stop {
                id: "one".into(),
                status: "requested",
            };
            let mut final_reply = None;
            for _ in 0..4 {
                let step = sequence % 5;
                sequence /= 5;
                let value = match step {
                    0 => Ok(json!({"ok":true,"job":"one","idle":false})),
                    1 => Ok(json!({"ok":true,"job":"one","idle":true})),
                    2 => Ok(json!({"ok":true,"job":"other","idle":true})),
                    3 => Ok(json!({"ok":true,"job":"one","idle":null})),
                    _ => Err("missing"),
                };
                if step != 0 && final_reply.is_none() {
                    final_reply = Some(step == 1);
                }
                let (reply, status) = match final_reply {
                    None => (Err(CLOSING), "requested"),
                    Some(false) => (Err(UNCONFIRMED), "unknown"),
                    Some(true) => (Ok(()), "retired"),
                };
                assert_eq!(stop.observe_idle(value), reply);
                assert_eq!(stop.status, status);
            }
        }
    }

    #[test]
    fn cancellation_preserves_the_native_result_even_if_expiry_arrives_first() -> Result<()> {
        fixture(|m, s| {
            let pending = arm(m, s, false)?;
            let cancelled = m.sound_drop(s, &pending);
            assert_eq!(cancelled["stop"], "inactive");
            let r = measuring(m, s)?;
            let retire = json!({"type":"soundcheck_drop","token":r["token"]});
            m.gate.incoming(&retire);
            // The fake platform cannot acknowledge a device release.
            assert_eq!(m.expire_sound(s).ok_or(OLD)?["stop"], "unknown");
            assert_eq!(m.sound_drop(s, &retire)["stop"], "unknown");
            assert_eq!(m.sound_drop(s, &pending)["stop"], "inactive");
            assert!(m.prepare_sound(s, false).is_err());
            assert!(send(m, s, &r, "end").is_err());
            Ok(())
        })
    }

    #[test]
    fn local_confirmation_excludes_ordinary_dictation_and_service_configuration() -> Result<()> {
        fixture(|m, s| {
            s.replace_draft("synthetic: keep inside editor".into(), false)?;
            let before = s.scratch.clone();
            let edit = s.edit;
            let r = measuring(m, s)?;
            let level = send(m, s, &r, "listening")?;
            assert_eq!(level["level"], 66);
            assert!(!m.capturing() && m.workers.is_empty() && m.slots.is_empty());
            let end = send(m, s, &r, "end")?;
            assert_eq!(end["phase"], "complete");
            assert_eq!(end["reading"]["held_us"], 298000);
            for key in [
                "draft",
                "data",
                "service",
                "token_name",
                "input",
                "text",
                "rows",
            ] {
                assert!(end.get(key).is_none());
            }
            assert!(!end.to_string().contains("synthetic"));
            assert!(
                m.sound_progress(s, &sample(&r, "end"), Instant::now(), || true)
                    .is_none()
            );
            assert_eq!((s.edit, &s.scratch), (edit, &before));
            assert!(m.command_ready() && m.slots.is_empty() && m.workers.is_empty());
            Ok(())
        })
    }

    #[test]
    fn device_generation_permission_and_foreground_are_checked_at_the_last_edge() -> Result<()> {
        for change in 0..11 {
            fixture(|m, s| {
                let r = measuring(m, s)?;
                let device = s.inventory.changes.clone();
                let gate = m.gate.clone();
                let drop = json!({"type":"soundcheck_drop","token":r["token"]});
                match change {
                    0 => {
                        device.announce();
                    }
                    1 => s.locked = true,
                    2 => s.monitored = false,
                    3 => s.end_view(),
                    4 => {
                        s.store.save(s.revision, &s.preferences)?;
                    }
                    5 => gate.remote_change(),
                    6 => gate.revoke(),
                    7 => gate.incoming(&drop),
                    _ => {}
                }
                let result = m
                    .sound_progress(s, &sample(&r, "end"), Instant::now(), || {
                        if change == 8 {
                            device.announce();
                        }
                        if change == 9 {
                            gate.incoming(&drop);
                        }
                        change != 10
                    })
                    .ok_or("missing stop")?;
                assert_eq!(result["phase"], "stopped", "{change}");
                assert!(result.get("reading").is_none() && !m.sound_busy());
                assert!(send(m, s, &r, "end").is_err());
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn wrong_device_extra_payload_partial_results_and_old_jobs_never_pass() -> Result<()> {
        let mut d = json!({"identity":"single","inventory_complete":true,"matched":true,"radioAccess":"undecided"});
        assert_eq!(permission_mode(&d, true), Ok(true));
        assert_eq!(permission_mode(&d, false), Ok(false));
        d["radioAccess"] = json!("denied");
        assert!(permission_mode(&d, true).is_err());
        d["radioAccess"] = json!("allowed");
        d["bluetooth"] = json!(true);
        assert_eq!(permission_mode(&d, true), Ok(false));
        d["identity"] = json!("multiple");
        assert!(permission_mode(&d, false).is_err() && permission_mode(&d, true).is_err());
        fixture(|m, s| {
            let old = arm(m, s, true)?;
            let start = m.confirm_sound(s, &old)?;
            m.dispatch_check(s, start, |_| Ok(json!({"ok":true})))?;
            assert_eq!(send(m, s, &old, "ready")?["phase"], "stopped");
            let r = measuring(m, s)?;
            let late = json!({"type":"soundcheck_drop","token":old["token"]});
            m.gate.incoming(&late);
            m.sound_drop(s, &late);
            assert!(send(m, s, &old, "end").is_err() && m.sound_busy());
            let mut extra = sample(&r, "end");
            extra["data"] = json!("no audio");
            assert_eq!(
                m.sound_progress(s, &extra, Instant::now(), || true)
                    .ok_or(OLD)?["phase"],
                "stopped"
            );
            let r = measuring(m, s)?;
            let mut incomplete = sample(&r, "end");
            incomplete["released"] = json!(false);
            assert_eq!(
                m.sound_progress(s, &incomplete, Instant::now(), || true)
                    .ok_or(OLD)?["phase"],
                "stopped"
            );
            let r = measuring(m, s)?;
            m.stop(s, false);
            assert!(send(m, s, &r, "listening").is_err() && !m.sound_busy());
            Ok(())
        })
    }

    #[test]
    fn orphaned_preview_yields_immediately_but_running_and_pending_shutdown_do_not() -> Result<()> {
        fixture(|m, s| {
            let orphan = arm(m, s, false)?;
            let gone = m.retire_sound_preview(s).ok_or(OLD)?;
            assert_eq!(gone["token"], orphan["token"]);
            assert_eq!(gone["stop"], "inactive");
            assert!(m.command_ready() && m.confirm_sound(s, &orphan).is_err());
            let next = m.prepare_sound(s, false)?;
            let r = json!({"confirmed":true,"revision":s.revision,"editorView":s.view.to_string(),
                "permission":false,"token":next["token"]});
            let start = m.confirm_sound(s, &r)?;
            m.dispatch_check(s, start, |_| Ok(json!({"ok":true})))?;
            assert!(m.retire_sound_preview(s).is_none() && m.sound_busy());
            m.sound_drop(s, &r);
            // The fake platform cannot prove the worker has finished.
            m.sound_stop.as_mut().ok_or(OLD)?.status = "requested";
            assert_eq!(m.prepare_sound(s, false), Err(UNCONFIRMED));
            assert_eq!(m.sound_drop(s, &r)["stop"], "unknown");
            assert_eq!(m.prepare_sound(s, false), Err(UNCONFIRMED));
            assert!(!m.sound_busy() && !m.capturing());
            Ok(())
        })
    }

    #[test]
    fn expired_or_changed_preview_cannot_begin_and_jobs_never_restart() -> Result<()> {
        fixture(|m, s| {
            let review = arm(m, s, false)?;
            for (key, value) in [
                ("confirmed", json!(false)),
                ("editorView", json!("0")),
                ("token", json!("stale")),
                ("permission", json!(true)),
                ("revision", json!(s.revision + 1)),
            ] {
                let mut changed = review.clone();
                changed[key] = value;
                assert!(m.confirm_sound(s, &changed).is_err());
            }
            m.sound.as_mut().ok_or(OLD)?.began = Instant::now() - Duration::from_secs(31);
            assert!(m.confirm_sound(s, &review).is_err());
            assert!(m.expire_sound(s).is_some() && !m.sound_busy());
            let r = measuring(m, s)?;
            let retired = json!({"type":"soundcheck_drop","token":r["token"]});
            m.gate.incoming(&retired);
            m.sound_drop(s, &retired);
            assert!(!m.sound_busy() && m.confirm_sound(s, &r).is_err());
            Ok(())
        })
    }
}
