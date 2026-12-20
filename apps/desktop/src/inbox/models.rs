//! A local session-model observation carries no prompt or execution grant.
use super::*;
use moteshift::{config::Service, opencode};
use zeroize::Zeroizing;

const EXPIRED: &str = "请重新核对本机服务和任务";
pub(super) struct Read {
    pub(super) service: Service,
    with_password: bool,
}
impl Read {
    pub(super) fn new(session: &Session, task: &Task, r: &Value) -> Result<Self> {
        opencode::session_id(task)?;
        let with_password = r["withPassword"].as_bool().ok_or(EXPIRED)?;
        let service = session
            .preferences
            .services
            .iter()
            .find(|v| v.id == r["service"])
            .ok_or(EXPIRED)?;
        opencode::origin(service)?;
        if r["revision"] != task.revision
            || r["config"] != session.revision
            || r["reference"] != task.entry.reference
            || r["url"] != service.url
            || session.private_context()
            || !opencode::allowed(&session.preferences.private_apps)
        {
            return Err(EXPIRED);
        }
        Ok(Self {
            service: service.clone(),
            with_password,
        })
    }

    pub(super) fn summary(&self) -> Value {
        json!({"url":self.service.url,"service":self.service.id,"withPassword":self.with_password})
    }

    pub(super) fn secret(&self, s: &Session, gate: &Gate) -> Result<Option<Zeroizing<String>>> {
        if s.testing
            || s.private_context()
            || !gate.valid()
            || !opencode::allowed(&s.preferences.private_apps)
            || !s.preferences.services.contains(&self.service)
        {
            return Err(EXPIRED);
        }
        if !self.with_password {
            return Ok(None);
        }
        let mut response =
            s.call(json!({"type":"vaultGet","slot":opencode::password_slot(&self.service)}))?;
        if let Value::String(value) = response["value"].take()
            && !value.is_empty()
        {
            return Ok(Some(Zeroizing::new(value)));
        }
        Err("没有该地址的独立密码，请在服务设置里核对")
    }
}

pub struct Snapshot {
    identity: String,
    id: String,
    revision: u64,
    config: u64,
    view: u64,
    source: Read,
    pub(super) expires: Instant,
    catalog: opencode::Catalog,
}
impl Snapshot {
    pub(super) fn matches(&self, t: &Task) -> bool {
        self.id == t.id && self.revision == t.revision && t.entry.provider == "opencode"
    }
    pub(super) fn valid(&self, s: &Session) -> bool {
        !s.private_context()
            && opencode::allowed(&s.preferences.private_apps)
            && self.view == s.view
            && self.config == s.revision
            && Instant::now() < self.expires
            && s.preferences.services.contains(&self.source.service)
    }
    pub(super) fn summary(&self) -> Value {
        json!({"identity":self.identity,"models":self.catalog,"source":self.source.summary(),
               "remaining":self.expires.saturating_duration_since(Instant::now()).as_millis() as u64})
    }
}

impl Inbox {
    pub(super) fn begin_models(
        &mut self,
        read: Read,
        session: &Session,
        task: Task,
        gate: Gate,
        dir: &Path,
        send: impl FnOnce(Completion) + Send + 'static,
    ) -> Result<()> {
        let secret = read.secret(session, &gate)?;
        if !gate.valid()
            || session.private_context()
            || session.call(json!({"type":"foreground"}))?["active"] != true
        {
            return Err(EXPIRED);
        }
        self.catalog = None;
        let authority = gate.clone();
        let config = session.revision;
        let view = session.view;
        let dir = dir.to_path_buf();
        std::thread::Builder::new()
            .name("opencode-models".into())
            .spawn(move || {
                let expires = Instant::now() + Duration::from_secs(60);
                let result = (|| -> Result<_> {
                    let db = Store::open(&dir)?;
                    let catalog = opencode::read_models(
                        &db,
                        &task,
                        &read.service,
                        config,
                        secret.as_ref().map(|v| v.as_str()),
                        &authority,
                    )?;
                    Ok(Box::new(Snapshot {
                        identity: format!("{:016x}{:016x}", local_ref()?, local_ref()?),
                        id: task.id,
                        revision: task.revision,
                        config,
                        view,
                        source: read,
                        expires,
                        catalog,
                    }))
                })();
                send(Completion::Models(result));
            })
            .map_err(|_| "无法开始检查模型")?;
        self.running = Some(gate);
        Ok(())
    }
}

/// A single immutable choice and the exact connection which produced it.
pub(super) struct Switch {
    source: Read,
    change: opencode::Change,
    pub(super) until: Instant,
}
impl Switch {
    pub(super) fn summary(&self) -> Value {
        json!({"source":self.source.summary(),"choice":self.change.preview()})
    }

    pub(super) fn start(
        self,
        session: &Session,
        task: Task,
        gate: Gate,
        dir: &Path,
        send: impl FnOnce(Completion) + Send + 'static,
    ) -> Result<()> {
        if !eligible(session, &task)? || self.until <= Instant::now() {
            return Err(EXPIRED);
        }
        let secret = self.source.secret(session, &gate)?;
        if !gate.valid()
            || !eligible(session, &task)?
            || self.until <= Instant::now()
            || session.call(json!({"type":"foreground"}))?["active"] != true
        {
            return Err(EXPIRED);
        }
        let dir = dir.to_path_buf();
        let rev = session.revision;
        let origin = Origin::new(&task, session.view, rev);
        std::thread::Builder::new()
            .name("opencode-choice".into())
            .spawn(move || {
                let result = Store::open(&dir).and_then(|mut db| {
                    self.change.apply(
                        &mut db,
                        &task,
                        &self.source.service,
                        rev,
                        secret.as_ref().map(|v| v.as_str()),
                        &gate,
                    )
                });
                send(Completion::Done(origin, result));
            })
            .map_err(|_| "无法启动会话核对")?;
        Ok(())
    }
}

fn eligible(s: &Session, t: &Task) -> Result<bool> {
    Ok(!s.testing
        && !s.private_context()
        && opencode::allowed(&s.preferences.private_apps)
        && s.preferences.boundary == moteshift::config::Boundary::Cloud
        && t.entry.provider == "opencode"
        && !matches!(t.entry.state.as_str(), "approval" | "question" | "offline")
        && !s.store.journal()?.blocked(t.target()?)
        && s.store.settings()?.0 == s.revision)
}

impl Inbox {
    pub(super) fn choose_model(&mut self, s: &Session, t: &Task, r: &Value) -> Result<Box<Switch>> {
        if !eligible(s, t)?
            || r["reference"] != t.entry.reference
            || r["config"] != s.revision
            || s.call(json!({"type":"foreground"}))?["active"] != true
        {
            return Err(EXPIRED);
        }
        let snapshot = self
            .catalog
            .take_if(|v| v.matches(t) && v.valid(s) && r["catalog"] == v.identity)
            .ok_or(EXPIRED)?;
        let change = snapshot.catalog.propose(&r["next"])?;
        Ok(Box::new(Switch {
            source: snapshot.source,
            change,
            until: snapshot.expires,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn endpoints_and_password_choice_are_explicit_and_view_specific() -> Result<()> {
        let path = std::env::temp_dir().join(format!("mote-check-{}", local_ref()?));
        let mut s = Session::new(Store::open(&path)?, true)?;
        let mut service = s.preferences.services[0].clone();
        service.id = "sample".into();
        service.kind = "agent".into();
        service.model = "opencode-v2".into();
        service.url = "http://127.0.0.1:50505".into();
        s.preferences.services.push(service.clone());
        s.revision = s.store.save(s.revision, &s.preferences)?;
        let id = s.store.bind_task(
            Entry {
                provider: "opencode".into(),
                project: "sample".into(),
                title: "test".into(),
                reference: "ses_synthetic".into(),
                instance: "local".into(),
                state: "unknown".into(),
            },
            1,
        )?;
        let task = s.store.task(&id, 1)?;
        let r = json!({"revision":1,"reference":"ses_synthetic","service":service.id,"url":service.url,
            "withPassword":false,"config":s.revision});
        let read = Read::new(&s, &task, &r)?;
        assert_eq!(read.summary()["withPassword"], false);
        s.preferences
            .private_apps
            .push("ai.opencode.desktop".into());
        assert!(Read::new(&s, &task, &r).is_err());
        s.preferences.private_apps.pop();
        assert!(
            read.secret(&s, &Gate::until(Instant::now() + Duration::from_secs(2)))
                .is_err()
        );
        for (field, wrong) in [
            ("service", json!("local-asr")),
            ("url", json!("http://127.0.0.1:6000")),
            ("config", json!(999)),
            ("revision", json!(2)),
            ("reference", json!("ses_other")),
            ("withPassword", Value::Null),
        ] {
            let mut stale = r.clone();
            stale[field] = wrong;
            assert!(Read::new(&s, &task, &stale).is_err());
        }
        s.locked = true;
        assert!(Read::new(&s, &task, &r).is_err());
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "fixture")
    }
}
