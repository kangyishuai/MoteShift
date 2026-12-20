//! A model setting affects the session's next model call, not a particular
//! message. No prompt, tool answer, provider configuration or cancel is sent.
use super::*;
use moteshift_core::agent::{Evidence, Intent};
use rusqlite::params;
use serde_json::{Value, json};
use std::time::Instant;

const UNKNOWN: &str = "未核实本次更改的成功响应和回读。请在宿主核对，轻遥不会重试。";
const RECHECK: &str = "任务、选项或配置已变化，请重新读取模型";
const CLOUD: &str = "模型可能把内容交给外部提供方，需要允许外部服务并单独确认";

/// The selected server, exact live connection, original state and proposed
/// model. Constructible only from the preceding user-approved catalog.
pub struct Change {
    catalog: Catalog,
    next: Model,
}
impl Catalog {
    /// Use the full candidate value, not a display index. Unspecifiable,
    /// unsupported, unchanged or already stale choices cannot be approved.
    pub fn propose(self, candidate: &Value) -> Result<Change> {
        if self.lease <= Instant::now() || self.selected.is_none() {
            return Err(RECHECK);
        }
        let next = self
            .choices
            .iter()
            .find(|v| json!(v) == *candidate)
            .filter(|v| Some(*v) != self.selected.as_ref())
            .ok_or(RECHECK)?
            .clone();
        Ok(Change {
            catalog: self,
            next,
        })
    }
}

impl Change {
    /// Non-actionable review. No address configuration, auth or private path.
    pub fn preview(&self) -> Value {
        json!({"from":self.catalog.selected,"to":self.next,"fingerprint":self.catalog.fingerprint})
    }

    fn valid(
        &self,
        db: &Store,
        task: &Task,
        service: &Service,
        revision: u64,
        gate: &Gate,
    ) -> Result<()> {
        if !gate.valid() || Instant::now() >= self.catalog.lease {
            return Err(CANCEL);
        }
        let (rev, p) = db.settings()?;
        if !allowed(&p.private_apps) {
            return Err(CHANGED);
        }
        if p.boundary != Boundary::Cloud {
            return Err(CLOUD);
        }
        let origin = origin(service)?;
        let prefix = Instance::binding(service, session_id(task)?, &origin);
        if rev != revision
            || !p.services.contains(service)
            || self.catalog.link.origin != origin
            || self.catalog.link.reference != task.entry.reference
            || self.catalog.link.prefix != prefix
            || db
                .task_scope(task)?
                .is_some_and(|v| v != self.catalog.scope)
            || db.journal()?.blocked(task.target()?)
        {
            return Err(RECHECK);
        }
        Ok(())
    }

    /// Re-read session and choices on the same live connection, commit an
    /// anonymous hold, attempt exactly one change, and require its own 204
    /// plus a matching selection readback before releasing that hold.
    pub fn apply(
        self,
        db: &mut Store,
        task: &Task,
        service: &Service,
        rev: u64,
        password: Option<&str>,
        gate: &Gate,
    ) -> Result<&'static str> {
        let remaining = Duration::from_secs(2 * u64::from(service.timeout_secs.min(8)) + 1);
        let timely = || {
            gate.has_time(remaining)
                && self.catalog.lease.saturating_duration_since(Instant::now()) > remaining
        };
        if !self.catalog.auth.matches(password) || !timely() {
            return Err(RECHECK);
        }
        self.valid(db, task, service, rev, gate)?;
        if matches!(
            task.entry.state.as_str(),
            "approval" | "question" | "offline"
        ) {
            return Err(RECHECK);
        }
        let client = &self.catalog.link;
        let scope = &self.catalog.scope;
        let live = client.catalog(Some(scope), password, gate, || {
            self.valid(db, task, service, rev, gate)
        })?;
        if live.selected != self.catalog.selected || !live.choices.contains(&self.next) {
            return Err(RECHECK);
        }
        self.valid(db, task, service, rev, gate)?;
        // Last observation after the slower catalog read. The host offers
        // no compare-and-set, so never claim exclusive session control.
        let (_, last) = client.session(Some(scope), password, gate)?;
        if last.model != self.catalog.selected || !timely() {
            return Err(RECHECK);
        }
        self.valid(db, task, service, rev, gate)?;
        let new_binding = db.task_scope(task)?.is_none();
        let url = format!("{}/api/session/{}/model", client.origin, client.reference);
        let mut request = client
            .agent
            .post(&url)
            .header("Accept", "application/json")
            .header("Content-Type", "application/json");
        let auth = header(password)?;
        if let Some(value) = &auth {
            request = request.header("Authorization", value.as_str());
        }
        let body = serde_json::to_vec(&json!({"model":self.next})).map_err(|_| RECHECK)?;
        let op = db.reserve_if(
            task.target()?,
            task.entry.state == "running",
            Intent::Configure,
            &[Intent::Configure],
            |tx, _| {
                let touched=tx.execute(
                "UPDATE tasks SET scope=?1 WHERE id=?2 AND revision=?3 AND provider='opencode'
                  AND instance='local' AND reference=?4 AND (scope IS NULL OR scope=?1)
                  AND state NOT IN ('approval','question','offline')
                  AND (SELECT revision FROM config WHERE id=1)=?5",
                params![scope,task.id,task.revision,task.entry.reference,rev]
            ).map_err(|_|RECHECK)?;
                if touched != 1 || !timely() {
                    return Err(RECHECK);
                }
                Ok(())
            },
        )?;
        // No HTTP writer exists before this point. Only that negative fact,
        // never a timeout or missing response, can remove an unsent hold.
        if !timely() || gate.claim().is_err() {
            if !db.abandon_model(op, task, new_binding.then_some(scope.as_str()))? {
                return Err(UNKNOWN);
            }
            return Err(CANCEL);
        }
        let response = request.send(body.as_slice()).map_err(|_| UNKNOWN)?;
        if response.status().as_u16() != 204
            || response.headers().contains_key("transfer-encoding")
            || response
                .headers()
                .get_all("content-length")
                .iter()
                .any(|s| s.as_bytes() != b"0")
        {
            return Err(UNKNOWN);
        }
        drop(response);
        if !gate.can_read()
            || db.settings().map_err(|_| UNKNOWN)?.0 != rev
            || db.task_scope(task).map_err(|_| UNKNOWN)?.as_deref() != Some(scope)
        {
            return Err(UNKNOWN);
        }
        let (_, verified) = client
            .session(Some(scope), password, gate)
            .map_err(|_| UNKNOWN)?;
        if verified.model.as_ref() != Some(&self.next)
            || !gate.can_read()
            || db.settings().map_err(|_| UNKNOWN)?.0 != rev
            || db.task_scope(task).map_err(|_| UNKNOWN)?.as_deref() != Some(scope)
            || !db
                .observe_link(op, Evidence::Terminal, None, None)
                .map_err(|_| UNKNOWN)?
        {
            return Err(UNKNOWN);
        }
        Ok("已回读同一会话的模型选择。当前步骤或重试仍可能用旧模型。")
    }
}
