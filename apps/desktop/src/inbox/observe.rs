//! Local queries share lifetime and cancellation only. Each adapter keeps
//! its own arguments, disclosure, program check and bounded response type.
use super::*;
use moteshift::{dsh, opencode};

pub(super) enum Request {
    Claude(Box<claude::Query>),
    Dsh(Box<dsh::Query>),
}
pub enum Reading {
    Claude(claude::Status),
    Dsh(dsh::Record),
    Permissions(opencode::Permissions, Box<moteshift::config::Service>),
}
impl Reading {
    pub(super) fn allowed(&self, s: &Session) -> bool {
        match self {
            Self::Claude(_) => claude::allowed(&s.preferences.private_apps),
            Self::Dsh(_) => dsh::allowed(&s.preferences.private_apps),
            Self::Permissions(_, source) => {
                opencode::allowed(&s.preferences.private_apps)
                    && s.preferences.services.contains(source)
            }
        }
    }
    pub(super) fn note(&self) -> &'static str {
        match self {
            Self::Claude(_) => "已读取 Claude Code 本机状态，未更改任务或发送内容。",
            Self::Permissions(_, _) => "已查本次待审批数量。请在 OpenCode 核对并操作。",
            Self::Dsh(_) => "指定目录中有该会话的保存记录。当前运行情况请回原宿主核对。",
        }
    }
}

impl Request {
    pub(super) fn new(s: &Session, t: &Task, r: &Value) -> Result<Option<Self>> {
        let action = r["action"].as_str().unwrap_or("");
        if !matches!(action, "claude_status" | "dsh_list") {
            return Ok(None);
        }
        if !s.monitored
            || s.private_context()
            || !s
                .call(json!({"type":"foreground"}))
                .is_ok_and(|w| w["active"] == true)
        {
            return Err("请先核对隐私清单和系统保护，再回到轻遥前台");
        }
        let private = &s.preferences.private_apps;
        match action {
            "claude_status" if claude::allowed(private) && claude::supported(t) => Ok(Some(
                Self::Claude(Box::new(claude::Query::prepare(t, s.revision)?)),
            )),
            "dsh_list"
                if dsh::allowed(private)
                    && t.entry.provider == "dsh"
                    && r["reviewPaths"] == true =>
            {
                let folder = r["workspace"].as_str().ok_or("请先指定工作目录")?;
                Ok(Some(Self::Dsh(Box::new(dsh::Query::prepare(
                    t, s.revision, folder, private,
                )?))))
            }
            _ => Err("请先核对本机程序、任务类型和私密清单"),
        }
    }
    pub(super) fn describe(&self, preview: &mut Value) -> Result<()> {
        match self {
            Self::Claude(q) => preview["claudeProgram"] = json!(q.program()?),
            Self::Dsh(q) => preview["dsh"] = q.summary()?,
        }
        Ok(())
    }
    pub(super) fn validate(&self, s: &Session, t: &Task, r: &Value) -> Result<()> {
        let private = &s.preferences.private_apps;
        let same = match self {
            Self::Claude(q) => {
                r["action"] == "claude_status"
                    && claude::allowed(private)
                    && claude::supported(t)
                    && r["activeMetadata"] == true
                    && r["claudeProgram"] == q.program()?
                    && r.get("dsh").is_none()
            }
            Self::Dsh(q) => {
                r["action"] == "dsh_list"
                    && t.entry.provider == "dsh"
                    && dsh::allowed(private)
                    && r["profileApproved"] == true
                    && r["dsh"] == q.summary()?
                    && r.get("claudeProgram").is_none()
            }
        };
        if !same
            || !s.monitored
            || s.private_context()
            || r["id"] != t.id
            || r["revision"] != t.revision
            || r["provider"] != t.entry.provider
            || r.get("text").is_some()
        {
            return Err("请重新确认本机程序和会话列表范围");
        }
        Ok(())
    }
    pub(super) fn run(self, db: &Store, gate: &Gate) -> Result<Reading> {
        match self {
            Self::Claude(q) => q
                .run(db, gate, moteshift_platform::read_pipe)
                .map(Reading::Claude),
            Self::Dsh(q) => q
                .run(db, gate, moteshift_platform::read_pipe)
                .map(Reading::Dsh),
        }
    }
}

pub(super) struct Observation {
    pub(super) origin: Origin,
    pub(super) info: Reading,
    pub(super) until: Instant,
}
impl Observation {
    pub(super) fn valid(&self, s: &Session) -> bool {
        !s.private_context()
            && s.monitored
            && s.view == self.origin.view
            && s.revision == self.origin.config
            && Instant::now() < self.until
            && self.info.allowed(s)
    }
}

pub(super) fn show(s: &Session, t: &Task, current: Option<&Observation>, out: &mut Value) {
    let private = &s.preferences.private_apps;
    match t.entry.provider.as_str() {
        "claude" if !claude::allowed(private) => out["claudePrivate"] = json!(true),
        "claude" if claude::supported(t) && s.monitored => out["canReadClaude"] = json!(true),
        "dsh" if !dsh::allowed(private) => out["dshPrivate"] = json!(true),
        "dsh" if s.monitored => out["canReadDsh"] = json!(true),
        "opencode" if !opencode::allowed(private) => out["opencodePrivate"] = json!(true),
        "opencode" if permissions::ready(s, t) => out["canReadPermissions"] = json!(true),
        _ => return,
    }
    if let Some(w) = current
        && w.valid(s)
        && t.id == w.origin.id
        && t.revision == w.origin.revision
    {
        let remaining = w
            .until
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        match &w.info {
            Reading::Claude(info) if out["canReadClaude"] == true => {
                out["claude"] = json!({"info":info,"remaining":remaining})
            }
            Reading::Permissions(info, source)
                if out["canReadPermissions"] == true
                    && info.current(&s.store, t, source, s.revision) =>
            {
                out["permissions"] =
                    json!({"info":info,"service":source.id,"url":source.url,"remaining":remaining})
            }
            Reading::Dsh(info) if out["canReadDsh"] == true => {
                out["dsh"] = json!({"info":info,"remaining":remaining})
            }
            _ => {}
        }
    }
}
