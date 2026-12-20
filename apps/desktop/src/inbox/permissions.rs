//! A pending permission count is a short observation, not a decision or
//! a capability to reuse any of the underlying request identifiers.
use super::*;
use moteshift::opencode;

const INVALID: &str = "请重新核对 OpenCode 服务、会话和只读范围";
fn current(s: &Session) -> bool {
    s.monitored && !s.private_context() && opencode::allowed(&s.preferences.private_apps)
}

pub(super) fn ready(s: &Session, t: &Task) -> bool {
    current(s) && opencode::session_id(t).is_ok()
}

pub(super) fn permission_review(s: &Session, t: &Task, r: &Value) -> bool {
    ready(s, t)
        && r["id"] == t.id
        && r["revision"] == t.revision
        && r["provider"] == t.entry.provider
        && r["reference"] == t.entry.reference
        && r["config"] == s.revision
        && r["countOnly"] == true
        && r["action"] == "permissions"
        && r["confirmed"] == true
        && r.get("text").is_none()
        && r["operation"].is_null()
        && r["change"].is_null()
}

impl Inbox {
    pub(super) fn begin_permissions(
        &mut self,
        read: models::Read,
        s: &Session,
        t: Task,
        gate: Gate,
        dir: &Path,
        send: impl FnOnce(Completion) + Send + 'static,
    ) -> Result<()> {
        if !ready(s, &t) || !gate.valid() {
            return Err(INVALID);
        }
        let secret = read.secret(s, &gate)?;
        if !gate.valid()
            || !current(s)
            || s.store.settings()?.0 != s.revision
            || s.call(json!({"type":"foreground"}))?["active"] != true
        {
            return Err(INVALID);
        }
        let origin = Origin::new(&t, s.view, s.revision);
        let until = gate
            .deadline()
            .min(Instant::now() + Duration::from_secs(40));
        let authority = gate.clone();
        let dir = dir.to_path_buf();
        std::thread::Builder::new()
            .name("opencode-pending".into())
            .spawn(move || {
                let result = Store::open(&dir).and_then(|db| {
                    let summary = opencode::read_permissions(
                        &db,
                        &t,
                        &read.service,
                        origin.config,
                        secret.as_deref().map(String::as_str),
                        &authority,
                    )?;
                    Ok(observe::Reading::Permissions(
                        summary,
                        Box::new(read.service),
                    ))
                });
                send(Completion::Observation(origin, until, result));
            })
            .map_err(|_| "无法开始读取待审批数量")?;
        self.running = Some(gate);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn count_review_cannot_be_inherited_by_another_session_or_operation() -> Result<()> {
        let path = std::env::temp_dir().join(format!("mote-count-{}", local_ref()?));
        let mut s = Session::new(Store::open(&path)?, true)?;
        s.monitored = true;
        let id = s.store.bind_task(
            Entry {
                provider: "opencode".into(),
                instance: "local".into(),
                reference: "ses_demo".into(),
                title: "local".into(),
                project: String::new(),
                state: "running".into(),
            },
            1,
        )?;
        let t = s.store.task(&id, 1)?;
        let r = json!({"config":s.revision,"id":t.id,"reference":t.entry.reference,"revision":1,
            "provider":"opencode","confirmed":true,"countOnly":true,"action":"permissions"});
        assert!(permission_review(&s, &t, &r));
        for (field, wrong) in [
            ("provider", json!("codex")),
            ("config", json!(s.revision + 1)),
            ("action", json!("forms")),
            ("id", json!("other")),
            ("revision", json!(2)),
            ("reference", json!("ses_other")),
            ("confirmed", json!(false)),
            ("countOnly", json!(false)),
            ("text", json!("other")),
            ("operation", json!("42")),
            ("change", json!({"next":"model"})),
        ] {
            let mut other = r.clone();
            other[field] = wrong;
            assert!(!permission_review(&s, &t, &other));
        }
        s.locked = true;
        assert!(!permission_review(&s, &t, &r));
        s.locked = false;
        s.monitored = false;
        assert!(!permission_review(&s, &t, &r));
        s.monitored = true;
        s.preferences
            .private_apps
            .push("com.opencode.desktop".into());
        assert!(!permission_review(&s, &t, &r));
        let mut row = json!({});
        observe::show(&s, &t, None, &mut row);
        assert_eq!(row, json!({"opencodePrivate":true}));
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "fixture")
    }
}
