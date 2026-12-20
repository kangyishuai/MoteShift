//! One explicit read of endpoint descriptions on a disposable worker.
//! No stream creation, signal, credentials, device selection or route change.
use super::*;
use crate::audio_inventory::{self, Devices};
use cpal::{
    Device, DeviceType, InterfaceType,
    traits::{DeviceTrait, HostTrait},
};

const STALE: &str = "音频检查已失效，请回到轻遥重新检查";
const BUSY: &str = "上一次系统查询尚未返回，稍后再检查";
const READY: Duration = Duration::from_secs(45);
const SCAN: Duration = Duration::from_secs(12);

fn permission(s: &Session) -> Result<&'static str> {
    if s.testing {
        return Err(STALE);
    }
    #[cfg(target_os = "macos")]
    {
        let answer = s.call(json!({"type":"audioAccess"}))?;
        Ok(match answer["microphone"].as_str() {
            Some("allowed") => "allowed",
            Some("denied") => "denied",
            Some("restricted") => "restricted",
            Some("undecided") => "undecided",
            _ => "unknown",
        })
    }
    #[cfg(windows)]
    {
        Ok("unchecked")
    }
}

fn describe(
    devices: impl Iterator<Item = Device>,
    input: bool,
    live: &impl Fn() -> bool,
) -> Devices {
    audio_inventory::collect(
        devices,
        live,
        |d| d.id().ok().map(|v| v.id().to_string()),
        |d| match d.description() {
            Ok(info) => {
                let kind = match info.interface_type() {
                    InterfaceType::Network => "network",
                    InterfaceType::Aggregate => "aggregate",
                    InterfaceType::Virtual => "virtual",
                    InterfaceType::Bluetooth => "bluetooth",
                    _ if info.device_type() == DeviceType::Virtual => "virtual",
                    _ => "other",
                };
                (Some(info.name().into()), kind)
            }
            Err(_) => (None, "other"),
        },
        |d| {
            let config = if input {
                d.default_input_config()
            } else {
                d.default_output_config()
            }
            .ok()?;
            Some((
                config.sample_rate(),
                config.channels(),
                config.sample_format().to_string().to_ascii_uppercase(),
            ))
        },
    )
}

fn scan(g: &Check) -> Option<Value> {
    let live = || g.live();
    if !live() {
        return None;
    }
    let host = cpal::default_host();
    audio_inventory::inspect(g.input(), live, |input| {
        if input {
            describe(host.input_devices().map_err(|_| "incomplete")?, true, &live)
        } else {
            describe(
                host.output_devices().map_err(|_| "incomplete")?,
                false,
                &live,
            )
        }
    })
}

#[derive(Clone)]
struct Check {
    token: String,
    permit: Arc<Permit>,
    view: u64,
    config: u64,
    generation: u64,
    access: &'static str,
    until: Instant,
    reading: bool,
}
impl Check {
    fn input(&self) -> bool {
        self.access == "allowed" || cfg!(windows) && self.access == "unchecked"
    }
    fn live(&self) -> bool {
        !self.permit.stopped() && Instant::now() < self.until
    }
    fn same(&self, s: &Session) -> bool {
        self.live()
            && s.view == self.view
            && s.monitored
            && !s.private_context()
            && s.revision == self.config
            && s.inventory.unchanged(self.generation)
    }
    fn metadata(&self) -> Value {
        json!({"token":self.token,"access":self.access,"inputs":self.input(),
            "remaining":self.until.saturating_duration_since(Instant::now()).as_millis() as u64})
    }
}

#[derive(Default)]
pub(super) struct Inspection {
    check: Option<Check>,
    // A driver may block inside an OS call. Never join it on the UI thread
    // and never admit a second scan until the worker really returned.
    worker: Option<std::thread::JoinHandle<()>>,
}
pub struct AudioReport {
    token: String,
    data: Value,
}
impl Inspection {
    pub(super) fn stop(&mut self) {
        if let Some(active) = self.check.take() {
            active.permit.stop();
        }
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.check.as_ref().map(|v| v.until)
    }
    pub(super) fn expire(&mut self, s: &Session) {
        if self.check.as_ref().is_some_and(|v| !v.same(s)) {
            self.stop();
        }
    }
    fn free(&self) -> bool {
        self.worker.as_ref().is_none_or(|w| w.is_finished())
    }
    fn prepare(
        &mut self,
        s: &Session,
        gate: &Gate,
        epoch: u64,
        access: &'static str,
    ) -> Result<Value> {
        if !self.free() || self.check.is_some() {
            return Err(BUSY);
        }
        let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let request = Check {
            permit: gate.arm(epoch, &token, "@equipment"),
            token,
            view: s.view,
            config: s.revision,
            generation: s.inventory.stamp(),
            access,
            until: Instant::now() + READY,
            reading: false,
        };
        if !request.same(s) {
            return Err(STALE);
        }
        let info = request.metadata();
        self.check = Some(request);
        Ok(info)
    }
    fn begin(&mut self, s: &Session, r: &Value, access: &str) -> Result<Check> {
        if !self.free() {
            return Err(BUSY);
        }
        let request = self
            .check
            .as_mut()
            .filter(|v| r["token"] == v.token && !v.reading)
            .ok_or(STALE)?;
        if !request.same(s)
            || access != request.access
            || r["access"] != request.access
            || r["inputs"] != request.input()
            || r["revision"] != request.config
            || r["confirmed"] != true
        {
            self.stop();
            return Err(STALE);
        }
        request.reading = true;
        request.until = Instant::now() + SCAN;
        Ok(request.clone())
    }
    fn finish(
        &mut self,
        s: &Session,
        gate: &Gate,
        access: &str,
        report: AudioReport,
    ) -> Option<Value> {
        let valid = self
            .check
            .take_if(|v| v.token == report.token && v.reading)?;
        let result = gate.commit_local(&valid.permit, || {
            if !valid.same(s) {
                return Err(STALE);
            }
            Ok((valid.access == access).then_some(report.data))
        });
        valid.permit.stop();
        result.ok().map(|data| match data {
            Some(snapshot) => {
                json!({"type":"audioReport","token":report.token,"access":access,"data":snapshot})
            }
            None => json!({"type":"audioReport","token":report.token,"invalid":"access"}),
        })
    }
}

impl Media {
    pub fn drop_equipment(&mut self, r: &Value) {
        if self
            .inspection
            .check
            .as_ref()
            .is_some_and(|v| r["token"] == v.token)
        {
            self.inspection.stop();
        }
    }
    pub fn inspect_audio(
        &mut self,
        s: &Session,
        r: &Value,
        post: impl FnOnce(AudioReport) + Send + 'static,
    ) -> Result<Value> {
        self.inspection.expire(s);
        if !s.monitored
            || self.working_foreground()
            || self.destination_active()
            || s.revision != r["revision"]
            || s.store.settings()?.0 != s.revision
            || !s.inventory.unchanged(s.inventory.stamp())
            || r["inventory"].as_str().and_then(|v| v.parse::<u64>().ok())
                != Some(s.inventory.stamp())
        {
            return Err(STALE);
        }
        Self::require_front(s)?;
        let access = permission(s)?;
        match r["type"].as_str() {
            Some("equipment_prepare") => {
                self.inspection.prepare(s, &self.gate, self.entered, access)
            }
            Some("equipment_check") => {
                let g = self.inspection.begin(s, r, access)?;
                let result = std::thread::Builder::new()
                    .name("audio-inventory".into())
                    .spawn(move || {
                        if let Some(data) = scan(&g)
                            && g.live()
                        {
                            post(AudioReport {
                                token: g.token,
                                data,
                            });
                        }
                    });
                match result {
                    Ok(worker) => {
                        self.inspection.worker = Some(worker);
                        Ok(Value::Null)
                    }
                    Err(_) => {
                        self.inspection.stop();
                        Err("无法开始本机音频检查")
                    }
                }
            }
            _ => Err(STALE),
        }
    }
    pub fn audio_report(&mut self, s: &Session, report: AudioReport) -> Option<Value> {
        let check = self.inspection.check.as_ref()?;
        if check.token != report.token || !check.reading {
            return None;
        }
        if !check.same(s)
            || Self::require_front(s).is_err()
            || s.store.settings().ok()?.0 != s.revision
        {
            self.inspection.stop();
            return None;
        }
        self.inspection.finish(
            s,
            &self.gate,
            permission(s).unwrap_or("unavailable"),
            report,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    fn ask(m: &mut Media, s: &mut Session) -> Result<Value> {
        s.monitored = true;
        let mut r = m
            .inspection
            .prepare(s, &m.gate, m.gate.epoch(), "allowed")?;
        r["confirmed"] = json!(true);
        r["revision"] = json!(s.revision);
        Ok(r)
    }
    fn response(g: &Check) -> AudioReport {
        AudioReport {
            token: g.token.clone(),
            data: json!({"inputs":{"status":"empty"},"outputs":{"status":"empty"}}),
        }
    }
    #[test]
    fn changing_scope_or_access_requires_fresh_review() -> Result<()> {
        fixture(|m, s| {
            for (key, v) in [
                ("confirmed", json!(false)),
                ("access", json!("unknown")),
                ("inputs", json!(false)),
                ("revision", json!(u64::MAX)),
            ] {
                let r = ask(m, s)?;
                let mut edited = r.clone();
                edited[key] = v;
                assert!(m.inspection.begin(s, &edited, "allowed").is_err());
                assert!(m.inspection.begin(s, &r, "allowed").is_err());
            }
            let r = ask(m, s)?;
            assert!(m.inspection.begin(s, &r, "denied").is_err());
            let denied = m.inspection.prepare(s, &m.gate, m.gate.epoch(), "denied")?;
            assert_eq!(denied["inputs"], false);
            m.drop_equipment(&denied);
            Ok(())
        })
    }
    #[test]
    fn obsolete_stop_or_late_result_cannot_take_the_next_report() -> Result<()> {
        fixture(|m, s| {
            let r = ask(m, s)?;
            let previous = m.inspection.begin(s, &r, "allowed")?;
            assert!(m.inspection.begin(s, &r, "allowed").is_err());
            m.drop_equipment(&r);
            assert!(!previous.live());
            let next = ask(m, s)?;
            let scope = m.inspection.begin(s, &next, "allowed")?;
            m.drop_equipment(&r);
            m.gate
                .incoming(&json!({"type":"equipment_drop","token":r["token"]}));
            assert!(
                m.inspection
                    .finish(s, &m.gate, "allowed", response(&previous))
                    .is_none()
            );
            let first = m
                .inspection
                .finish(s, &m.gate, "allowed", response(&scope))
                .ok_or(STALE)?;
            assert_eq!(first["token"], next["token"]);
            assert!(!scope.live());
            assert!(
                m.inspection
                    .finish(s, &m.gate, "allowed", response(&scope))
                    .is_none()
            );
            Ok(())
        })
    }
    #[test]
    fn a_revocation_drops_both_stages_and_unchanged_input_is_not_sufficient() -> Result<()> {
        fixture(|m, s| {
            for stage in [false, true] {
                for event in [
                    "blur", "lock", "private", "revoke", "expired", "save", "new_view", "monitor",
                    "device", "revision", "cancel",
                ] {
                    let old_rev = s.revision;
                    let r = ask(m, s)?;
                    let started = stage
                        .then(|| m.inspection.begin(s, &r, "allowed"))
                        .transpose()?;
                    let mut access = "allowed";
                    match event {
                        "blur" => m.gate.revoke(),
                        "lock" => s.locked = true,
                        "private" => s.sensitive = true,
                        "save" => m.gate.incoming(&json!({"type":"save"})),
                        "cancel" => m
                            .gate
                            .incoming(&json!({"type":"equipment_drop","token":r["token"]})),
                        "expired" => {
                            m.inspection.check.as_mut().ok_or(STALE)?.until = Instant::now()
                        }
                        "new_view" => s.view += 1,
                        "revision" => s.revision += 1,
                        "monitor" => s.monitored = false,
                        "device" => m.gate.remote_change(),
                        "revoke" => access = "denied",
                        _ => return Err(STALE),
                    }
                    if let Some(g) = started {
                        let reply = m.inspection.finish(s, &m.gate, access, response(&g));
                        if event == "revoke" {
                            assert_eq!(
                                reply,
                                Some(
                                    json!({"type":"audioReport","token":g.token,"invalid":"access"})
                                )
                            );
                        } else {
                            assert!(reply.is_none());
                        }
                    } else {
                        assert!(m.inspection.begin(s, &r, access).is_err());
                    }
                    m.inspection.expire(s);
                    assert!(m.inspection.deadline().is_none());
                    s.locked = false;
                    s.sensitive = false;
                    s.revision = old_rev;
                    s.monitored = true;
                }
            }
            Ok(())
        })
    }
    #[test]
    fn native_self_test_cannot_enumerate_or_queue_real_io() -> Result<()> {
        fixture(|m, s| {
            s.monitored = true;
            for cmd in ["equipment_prepare", "equipment_check"] {
                let r = json!({"type":cmd,"revision":s.revision,"confirmed":true,"inventory":s.inventory.stamp().to_string()});
                assert!(
                    m.inspect_audio(s, &r, |_| panic!("unexpected audio report"))
                        .is_err()
                );
            }
            assert!(m.inspection.worker.is_none());
            let (tx, rx) = std::sync::mpsc::channel();
            m.inspection.worker = Some(std::thread::spawn(move || {
                let _ = rx.recv_timeout(Duration::from_secs(10));
            }));
            assert_eq!(ask(m, s), Err(BUSY));
            tx.send(()).map_err(|_| STALE)?;
            m.inspection
                .worker
                .take()
                .ok_or(STALE)?
                .join()
                .map_err(|_| STALE)?;
            assert!(ask(m, s).is_ok());
            Ok(())
        })
    }
}
