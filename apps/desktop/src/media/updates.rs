//! Manual checks only. Local files and fixed-host metadata use distinct
//! single-use prompts. Paths and raw remote documents never reach JS.
use super::*;
use moteshift::updates::{self, Expected, Platform, Selection};
use std::path::PathBuf;

const EXPIRED: &str = "核对已失效，请重新选择";
const HOLD: Duration = Duration::from_secs(90);
#[cfg(target_os = "macos")]
const HERE: Platform = Platform::Mac;
#[cfg(windows)]
const HERE: Platform = Platform::Windows;

enum Check {
    Local(Selection),
    Online,
}
impl Check {
    fn allowed(&self, s: &Session) -> bool {
        !s.private_context()
            && (matches!(self, Self::Local(..)) || s.preferences.boundary == Boundary::Cloud)
    }
    fn run(self, permit: &Permit, deadline: Instant) -> Result<(Value, Option<Expected>)> {
        if Instant::now() >= deadline {
            return Err(EXPIRED);
        }
        match self {
            Self::Online => updates::latest(HERE, permit).map(|info| {
                (
                    json!({"kind":"online","release":info}),
                    Some(info.expectation()),
                )
            }),
            Self::Local(selected) => {
                let spec = selected.expected().clone();
                selected
                    .compare(permit, deadline)
                    .map(|bytes| (json!({"kind":"local","bytes":bytes,"expected":spec}), None))
            }
        }
    }
}

struct Guard {
    token: String,
    permit: Arc<Permit>,
    view: u64,
    config: u64,
    expires: Instant,
}
impl Guard {
    fn valid(&self, s: &Session) -> bool {
        self.view == s.view
            && s.revision == self.config
            && !s.private_context()
            && !self.permit.stopped()
            && Instant::now() < self.expires
    }
}

/// Posted by a single background reader for the original work request.
pub struct Checked {
    token: String,
    result: Result<(Value, Option<Expected>)>,
}

struct Reference<T> {
    id: String,
    view: u64,
    revision: u64,
    until: Instant,
    value: T,
}
impl<T> Reference<T> {
    fn new(s: &Session, id: String, value: T) -> Self {
        Self {
            id,
            view: s.view,
            revision: s.revision,
            until: Instant::now() + HOLD,
            value,
        }
    }
    fn current(&self, s: &Session) -> bool {
        self.view == s.view
            && self.revision == s.revision
            && self.until > Instant::now()
            && !s.private_context()
    }
}

#[derive(Default)]
pub(super) struct Versions {
    selection: Option<Reference<Selection>>,
    publication: Option<Reference<Expected>>,
    waiting: Option<(Check, Guard)>,
    running: Option<Guard>,
}
impl Versions {
    pub(super) fn stop(&mut self) {
        self.selection = None;
        self.publication = None;
        if let Some((_, g)) = self.waiting.take() {
            g.permit.stop();
        }
        if let Some(g) = &self.running {
            g.permit.stop();
        }
    }
    pub(super) fn expire(&mut self, s: &Session) {
        if self.selection.as_ref().is_some_and(|v| !v.current(s)) {
            self.selection = None;
        }
        if self.publication.as_ref().is_some_and(|v| !v.current(s)) {
            self.publication = None;
        }
        if self.waiting.as_ref().is_some_and(|(_, g)| !g.valid(s)) {
            self.waiting = None;
        }
        if let Some(g) = &self.running
            && !g.valid(s)
        {
            g.permit.stop();
        }
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        [
            self.selection.as_ref().map(|v| v.until),
            self.publication.as_ref().map(|v| v.until),
            self.waiting.as_ref().map(|(_, g)| g.expires),
            self.running
                .as_ref()
                .filter(|g| !g.permit.stopped())
                .map(|g| g.expires),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    // A native file dialog can take focus away from the main view. Its only
    // output is a selection ID. No permit to read bytes exists at this point.
    fn choose(&mut self, s: &Session, r: &Value) -> Result<Value> {
        if self.running.is_some()
            || s.private_context()
            || r["revision"] != s.revision
            || r["current"] != env!("CARGO_PKG_VERSION")
            || r["choose"] != true
            || s.store.settings()?.0 != s.revision
        {
            return Err(EXPIRED);
        }
        Media::require_front(s)?;
        let spec = if let Some(link) = r.get("publication") {
            self.publication
                .take_if(|v| v.current(s) && v.id == *link)
                .ok_or(EXPIRED)?
                .value
        } else {
            Expected::new(
                r["version"].as_str().ok_or(EXPIRED)?,
                r["digest"].as_str().ok_or(EXPIRED)?,
            )?
        };
        let choice = s.call(json!({"type":"pickUpdate"}))?;
        if choice["cancelled"] == true {
            return Ok(json!({"cancelled":true}));
        }
        let path = PathBuf::from(choice["path"].as_str().ok_or(EXPIRED)?);
        self.remember(s, path, spec)
    }
    fn remember(&mut self, s: &Session, path: PathBuf, spec: Expected) -> Result<Value> {
        let selected = spec.select(&path, HERE)?;
        let id = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        self.selection = Some(Reference::new(s, id.clone(), selected));
        Ok(json!({"selection":id}))
    }
    fn prepare(&mut self, s: &Session, r: &Value, gate: &Gate, epoch: u64) -> Result<Value> {
        if self.running.is_some() {
            return Err("上一次核对尚未结束");
        }
        if s.private_context()
            || r["revision"] != s.revision
            || r["current"] != env!("CARGO_PKG_VERSION")
            || s.store.settings()?.0 != s.revision
        {
            return Err(EXPIRED);
        }
        if !s.testing {
            Media::require_front(s)?;
        }
        let (work, info) = match r["kind"].as_str() {
            Some("online") if s.preferences.boundary == Boundary::Cloud => {
                (Check::Online, json!({"kind":"online"}))
            }
            Some("online") => return Err("当前处理范围不允许联网，仍可在本机核对文件"),
            Some("local") => {
                let selected = self
                    .selection
                    .take_if(|v| v.id == r["selection"] && v.current(s))
                    .ok_or(EXPIRED)?
                    .value;
                let info =
                    json!({"kind":"local","name":selected.name(),"expected":selected.expected()});
                (Check::Local(selected), info)
            }
            _ => return Err(EXPIRED),
        };
        let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let permit = gate.arm(epoch, &token, "@update");
        if permit.stopped() {
            return Err(EXPIRED);
        }
        self.waiting = Some((
            work,
            Guard {
                token: token.clone(),
                permit,
                view: s.view,
                config: s.revision,
                expires: Instant::now() + HOLD,
            },
        ));
        Ok(json!({"token":token,"details":info}))
    }
    fn consume(&mut self, s: &Session, r: &Value) -> Result<(Check, Guard)> {
        let (work, mut guard) = self
            .waiting
            .take_if(|(_, g)| r["token"] == g.token)
            .ok_or(EXPIRED)?;
        let kind = if matches!(work, Check::Online) {
            "online"
        } else {
            "local"
        };
        if r["kind"] != kind
            || r["confirmed"] != true
            || !guard.valid(s)
            || !work.allowed(s)
            || s.store.settings()?.0 != guard.config
        {
            return Err(EXPIRED);
        }
        guard.expires = Instant::now() + Duration::from_secs(60);
        Ok((work, guard))
    }
}

impl Media {
    pub fn drop_update(&mut self, r: &Value) {
        if self
            .versions
            .selection
            .as_ref()
            .is_some_and(|v| v.id == r["token"])
        {
            self.versions.selection = None;
        }
        if self
            .versions
            .waiting
            .as_ref()
            .is_some_and(|(_, g)| g.token == r["token"])
        {
            self.versions.waiting = None;
        }
        if let Some(g) = &self.versions.running
            && g.token == r["token"]
        {
            g.permit.stop();
        }
    }

    pub fn update_request(
        &mut self,
        s: &Session,
        r: &Value,
        post: impl FnOnce(Checked) + Send + 'static,
    ) -> Result<Value> {
        self.versions.expire(s);
        if self.needs_foreground() || self.destination_active() {
            return Err("请先结束当前录音、处理或窗口选择");
        }
        match r["type"].as_str() {
            Some("update_choose") => self.versions.choose(s, r),
            Some("update_prepare") => self.versions.prepare(s, r, &self.gate, self.entered),
            Some("update_confirm") => {
                let (work, g) = self.versions.consume(s, r)?;
                Self::require_front(s)?;
                let guard = g.permit.clone();
                let token = g.token.clone();
                let deadline = g.expires;
                std::thread::Builder::new()
                    .name("version-check".into())
                    .spawn(move || {
                        let result = work.run(&guard, deadline);
                        post(Checked { token, result });
                    })
                    .map_err(|_| "无法启动核对")?;
                self.versions.running = Some(g);
                Ok(Value::Null)
            }
            _ => Err(EXPIRED),
        }
    }

    pub fn checked(&mut self, s: &Session, reply: Checked) -> Option<Value> {
        if self.versions.running.as_ref()?.token != reply.token {
            return None;
        }
        let g = self.versions.running.take()?;
        if !g.valid(s) || s.store.settings().ok()?.0 != g.config {
            return None;
        }
        Some(match reply.result {
            Ok((data, spec)) => {
                self.versions.publication =
                    spec.map(|value| Reference::new(s, reply.token.clone(), value));
                json!({"type":"checked","token":reply.token,"data":data})
            }
            Err(message) => json!({"type":"checked","token":reply.token,"error":message}),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    fn request(s: &Session) -> Value {
        json!({"type":"update_prepare","kind":"online","revision":s.revision,"current":env!("CARGO_PKG_VERSION")})
    }

    #[test]
    fn local_scope_locked_stale_and_replayed_update_intents_never_open_a_socket() -> Result<()> {
        fixture(|m, s| {
            let never = |_: Checked| panic!("hidden workspace must not start an external check");
            let prepare = request(s);
            assert!(m.update_request(s, &prepare, never).is_err());
            s.preferences.boundary = Boundary::Cloud;
            s.revision = s.store.save(s.revision, &s.preferences)?;
            assert!(m.update_request(s, &prepare, never).is_err());
            for cause in [
                "mode",
                "token",
                "confirmed",
                "lock",
                "privacy",
                "view",
                "timeout",
                "lost",
                "drop",
                "testing",
            ] {
                let stamp = request(s);
                m.entered = m.gate.epoch();
                let review = m.update_request(s, &stamp, never)?;
                let mut r = json!({"type":"update_confirm","kind":"online","confirmed":true,"token":review["token"]});
                match cause {
                    "mode" => r["kind"] = json!("local"),
                    "token" => r["token"] = json!("other"),
                    "confirmed" => r["confirmed"] = json!(false),
                    "lock" => s.locked = true,
                    "privacy" => s.sensitive = true,
                    "view" => s.end_view(),
                    "timeout" => {
                        m.versions.waiting.as_mut().ok_or(EXPIRED)?.1.expires = Instant::now()
                    }
                    "lost" => m.gate.revoke(),
                    "drop" => m
                        .gate
                        .incoming(&json!({"type":"update_drop","token":review["token"]})),
                    _ => {}
                }
                assert!(m.update_request(s, &r, never).is_err());
                s.locked = false;
                s.sensitive = false;
                assert!(m.update_request(s, &r, never).is_err());
                assert!(m.versions.running.is_none());
            }
            Ok(())
        })
    }

    #[test]
    fn native_picker_only_stages_a_reference_until_new_foreground_consent() -> Result<()> {
        fixture(|m, s| {
            let name = match HERE {
                Platform::Mac => "MoteShift-1.2.3-macos-arm64.dmg",
                Platform::Windows => "MoteShift-1.2.3-windows-x64.msix",
            };
            let dir = std::env::temp_dir().join(format!("mote-check-{}", local_ref()?));
            std::fs::create_dir(&dir).map_err(|_| EXPIRED)?;
            let path = dir.join(name);
            let bytes = b"synthetic package contents";
            std::fs::write(&path, bytes).map_err(|_| EXPIRED)?;
            let digest: String = ring::digest::digest(&ring::digest::SHA256, bytes)
                .as_ref()
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            let spec = Expected::new("1.2.3", &digest)?;
            let choice = m.versions.remember(s, path.clone(), spec.clone())?;
            assert!(m.versions.waiting.is_none() && m.versions.running.is_none());
            assert!(!choice.to_string().contains("mote-check-"));
            m.gate.revoke(); // Modal window lost focus before consent.
            let mut prepare = request(s);
            prepare["kind"] = json!("local");
            prepare["selection"] = choice["selection"].clone();
            let preview = m.versions.prepare(s, &prepare, &m.gate, m.gate.epoch())?;
            assert_eq!(preview["details"]["name"], name);
            assert!(!preview.to_string().contains("mote-check-"));
            let confirm = json!({"confirmed":true,"kind":"local","token":preview["token"]});
            let (job, grant) = m.versions.consume(s, &confirm)?;
            let result = job.run(&grant.permit, grant.expires)?;
            assert_eq!(result.0["bytes"], bytes.len());
            assert!(
                m.versions
                    .prepare(s, &prepare, &m.gate, m.gate.epoch())
                    .is_err()
            );
            for case in ["lock", "scope", "expire", "drop", "view", "stop"] {
                let again = m.versions.remember(s, path.clone(), spec.clone())?;
                prepare["selection"] = again["selection"].clone();
                match case {
                    "lock" => s.locked = true,
                    "scope" => s.revision += 1,
                    "expire" => {
                        m.versions.selection.as_mut().ok_or(EXPIRED)?.until = Instant::now()
                    }
                    "drop" => m.drop_update(&json!({"token":again["selection"]})),
                    "view" => s.end_view(),
                    _ => m.versions.stop(),
                }
                m.versions.expire(s);
                assert!(
                    m.versions
                        .prepare(s, &prepare, &m.gate, m.gate.epoch())
                        .is_err()
                );
                s.locked = false;
                s.revision = s.store.settings()?.0;
            }
            std::fs::remove_dir_all(dir).map_err(|_| EXPIRED)
        })
    }

    #[test]
    fn an_old_confirmation_cannot_discard_the_new_preview() -> Result<()> {
        fixture(|m, s| {
            s.preferences.boundary = Boundary::Cloud;
            s.revision = s.store.save(s.revision, &s.preferences)?;
            let next = |m: &mut Media| -> Result<Value> {
                let v = m
                    .versions
                    .prepare(s, &request(s), &m.gate, m.gate.epoch())?;
                Ok(json!({"kind":"online","confirmed":true,"token":v["token"]}))
            };
            let a = next(m)?;
            let b = next(m)?;
            assert!(m.versions.consume(s, &a).is_err());
            assert!(m.versions.consume(s, &b).is_ok());
            assert!(m.versions.consume(s, &b).is_err());
            Ok(())
        })
    }
    #[test]
    fn stale_update_responses_never_displace_a_new_request() -> Result<()> {
        fixture(|m, s| {
            s.preferences.boundary = Boundary::Cloud;
            s.revision = s.store.save(s.revision, &s.preferences)?;
            let permit = |m: &mut Media| -> Result<String> {
                let view = m
                    .versions
                    .prepare(s, &request(s), &m.gate, m.gate.epoch())?;
                let data = json!({"kind":"online","confirmed":true,"token":view["token"]});
                let (_, guard) = m.versions.consume(s, &data)?;
                assert!(m.versions.consume(s, &data).is_err());
                let key = guard.token.clone();
                m.versions.running = Some(guard);
                Ok(key)
            };
            let a = permit(m)?;
            let done = |token: String| Checked {
                token,
                result: Ok((json!({"kind":"online"}), None)),
            };
            m.drop_update(&json!({"token":a}));
            assert!(m.checked(s, done(a.clone())).is_none());
            let b = permit(m)?;
            assert!(m.checked(s, done(a)).is_none());
            assert_eq!(m.checked(s, done(b.clone())).ok_or(EXPIRED)?["token"], b);
            assert!(m.checked(s, done(b)).is_none());
            Ok(())
        })
    }
}
