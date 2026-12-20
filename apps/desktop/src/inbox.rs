//! Explicit local task list. Never infer authority from an app name or a window title.
mod command;
mod forms;
mod models;
#[cfg(any(target_os = "macos", windows))]
mod window;
use crate::session::Session;
use moteshift::{
    activity::{Shutoff, Watch},
    claude,
    codex::{self, Gate},
    storage::{Result, Store, local_ref},
    tasks::{Entry, Task},
};
use moteshift_core::agent::Evidence;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

// Publish the one-shot pipe permission before returning a preview. Native
// power/stop events can invalidate it even when the UI queue is full.
struct Active {
    owner: Option<String>,
    gate: Gate,
}
#[derive(Default, Clone)]
pub struct Abort(Arc<Mutex<Option<Active>>>);
impl Abort {
    fn issue(&self, expires: Instant) -> Result<Gate> {
        self.publish(expires, None)
    }
    fn publish(&self, expires: Instant, owner: Option<String>) -> Result<Gate> {
        let gate = Gate::until(expires);
        let mut current = self.0.lock().map_err(|_| "助手操作暂不可用")?;
        if let Some(old) = current.replace(Active {
            owner,
            gate: gate.clone(),
        }) {
            old.gate.cancel();
        }
        Ok(gate)
    }
    pub fn stop(&self) {
        if let Some(g) = self.0.lock().unwrap_or_else(|e| e.into_inner()).take() {
            g.gate.cancel();
        }
    }
    pub fn incoming(&self, r: &Value) {
        if r["type"] == "task_command_drop" || r["type"] == "task_window_drop" {
            let window = r["type"] == "task_window_drop";
            if let Some(active) = self
                .0
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .take_if(|p| {
                    p.owner.as_ref().is_some_and(|owner| {
                        owner.starts_with("window-") == window && r["owner"] == *owner
                    })
                })
            {
                active.gate.cancel();
            }
            return;
        }
        if matches!(
            r["type"].as_str(),
            Some(
                "task_abort"
                    | "private"
                    | "emergency"
                    | "lock"
                    | "save"
                    | "rollback"
                    | "import_apply"
                    | "draft"
                    | "correct_apply"
                    | "voice_adopt"
                    | "voice_group_adopt"
                    | "undo_draft"
                    | "voice_start"
                    | "live_confirm"
                    | "ime_adopt"
                    | "peer_adopt"
                    | "voice_retake"
                    | "launch"
                    | "vault_save"
                    | "vault_remove"
                    | "task_open"
            )
        ) {
            self.stop();
        }
    }
}

struct Seen {
    revision: u64,
    at: Instant,
    runtime: codex::Runtime,
}

struct ClaudeStatus {
    origin: Origin,
    info: claude::Status,
    until: Instant,
}
impl ClaudeStatus {
    fn valid(&self, s: &Session) -> bool {
        !s.private_context()
            && s.monitored
            && s.view == self.origin.view
            && s.revision == self.origin.config
            && Instant::now() < self.until
            && claude::allowed(&s.preferences.private_apps)
    }
}
struct LastTurn {
    origin: Origin,
    info: codex::Turn,
    until: Instant,
}
impl LastTurn {
    fn valid(&self, s: &Session) -> bool {
        !s.private_context()
            && s.view == self.origin.view
            && s.revision == self.origin.config
            && Instant::now() < self.until
    }
}

struct Permit {
    task: Task,
    claude: Option<Box<claude::Query>>,
    models: Option<models::Read>,
    switch: Option<Box<models::Switch>>,
    gate: Gate,
    view: u64,
    action: String,
    token: String,
    expires: Instant,
    body: String,
    config: u64,
    target: Option<codex::QueueTarget>,
    receipt: Option<codex::Receipt>,
    command: Option<command::Selection>,
    edit: u64,
}
impl Permit {
    fn matches_queue(&self, session: &Session, r: &Value) -> bool {
        self.edit == session.edit
            && match &self.command {
                Some(route) => {
                    route.matches(session, r, &self.body)
                        && self.task.id == r["id"]
                        && self.task.revision == r["revision"]
                        && self.task.entry.reference == r["reference"]
                }
                None => {
                    self.body == session.scratch
                        && [
                            "owner",
                            "id",
                            "revision",
                            "span",
                            "text",
                            "body",
                            "selection",
                            "range",
                        ]
                        .iter()
                        .all(|key| r.get(*key).is_none())
                }
            }
            && r["targetChecked"] == true
            && self.target.as_ref().is_some_and(|t| {
                r["directory"] == t.directory
                    && t.scope
                        .get(..12)
                        .is_some_and(|fingerprint| r["scope"] == fingerprint)
            })
    }
}
struct Enrollment {
    id: String,
    revision: u64,
    config: u64,
    view: u64,
    epoch: u64,
    token: String,
    expires: Instant,
}

#[derive(Default)]
pub struct Inbox {
    pub shutoff: Shutoff,
    pub abort: Abort,
    #[cfg(any(target_os = "macos", windows))]
    window: Option<window::Picker>,
    recent: BTreeMap<String, Seen>,
    catalog: Option<models::Snapshot>,
    forms: Option<Box<forms::Sheet>>,
    turn: Option<LastTurn>,
    claude: Option<ClaudeStatus>,
    enrollment: Option<Enrollment>,
    watch: Option<Watch>,
    command: Option<command::Offer>,
    permit: Option<Permit>,
    running: Option<Gate>,
    muted: bool,
    probe: Option<(String, u64, codex::QueueTarget, Instant)>,
}

pub struct Origin {
    id: String,
    revision: u64,
    view: u64,
    config: u64,
}
impl Origin {
    fn new(t: &Task, view: u64, config: u64) -> Self {
        Self {
            id: t.id.clone(),
            revision: t.revision,
            view,
            config,
        }
    }
    fn current(&self, s: &Session) -> bool {
        self.view == s.view
            && self.config == s.revision
            && s.store.task(&self.id, self.revision).is_ok()
    }
}
pub enum Completion {
    Done(Origin, Result<&'static str>),
    Inspected(String, u64, Instant, Result<codex::QueueTarget>),
    Command(String, Result<codex::QueueTarget>),
    Observed(String, u64, Instant, Result<codex::Runtime>),
    Models(Result<Box<models::Snapshot>>),
    Forms(Result<Box<forms::Sheet>>),
    Turn(Origin, Instant, Result<codex::Turn>),
    Claude(Origin, Instant, Result<claude::Status>),
}

fn navigation(task: &Task, bound: bool, mac: bool) -> Value {
    if !bound && mac && task.entry.provider == "codex" {
        json!({"type":"open_task","app":"codex","reference":task.entry.reference})
    } else {
        json!({"type":"launch","app":task.entry.provider})
    }
}

fn now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|t| t.as_secs())
        .map_err(|_| "时间无效")
}
fn args(request: &Value) -> Result<(&str, u64)> {
    Ok((
        request["id"].as_str().ok_or("无效的登记")?,
        request["revision"].as_u64().ok_or("任务已变更")?,
    ))
}

impl Inbox {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub fn busy(&self) -> bool {
        self.choosing_window()
            || self.running.is_some()
            || self.permit.is_some()
            || self.command.is_some()
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub fn can_retire(&self) -> bool {
        !self.busy() && self.watch.is_none()
    }
    pub fn invalidate(&mut self) {
        #[cfg(any(target_os = "macos", windows))]
        self.forget_windows();
        self.abort.stop();
        self.command = None;
        self.recent.clear();
        self.claude = None;
        self.turn = None;
        self.forms = None;
        self.catalog = None;
        self.enrollment = None;
        self.permit = None;
        self.probe = None;
        if let Some(job) = &self.running {
            self.muted = true;
            job.cancel();
        }
    }

    pub fn end(&mut self) {
        self.shutoff.revoke();
        self.invalidate();
        self.stop_every_watch();
    }

    fn stop_every_watch(&mut self) {
        if let Some(w) = self.watch.as_mut() {
            w.stop_all();
            if w.deadline().is_none() {
                self.watch = None;
            }
        }
    }

    fn stop_watch(&mut self, id: &str) {
        if let Some(w) = self.watch.as_mut() {
            w.stop(id);
            if w.deadline().is_none() {
                self.watch = None;
            }
        }
    }

    pub fn expire(&mut self, session: &Session) {
        #[cfg(any(target_os = "macos", windows))]
        self.expire_window(session);
        self.expire_command(session);
        if self.forms.as_ref().is_some_and(|v| !v.valid(session)) {
            self.forms = None;
        }
        if self.claude.as_ref().is_some_and(|w| !w.valid(session)) {
            self.claude = None;
        }
        if self.turn.as_ref().is_some_and(|w| !w.valid(session)) {
            self.turn = None;
        }
        if self.catalog.as_ref().is_some_and(|m| !m.valid(session)) {
            self.catalog = None;
        }
        if self
            .probe
            .as_ref()
            .is_some_and(|(_, _, _, until)| *until <= Instant::now())
        {
            self.probe = None;
        }
        if self.permit.as_ref().is_some_and(|p| {
            !p.gate.valid() || p.view != session.view || p.config != session.revision
        }) {
            self.permit = None;
        }
        self.recent
            .retain(|_, v| !session.private_context() && v.at.elapsed() < Duration::from_secs(60));
        if self.enrollment.as_ref().is_some_and(|plan| {
            plan.view != session.view
                || plan.config != session.revision
                || plan.epoch != self.shutoff.epoch()
                || plan.expires <= Instant::now()
        }) {
            self.enrollment = None;
        }
        if session.private_context() {
            self.enrollment = None;
            self.stop_every_watch();
        }
        if let Some(w) = self.watch.as_mut() {
            w.expire();
            if w.deadline().is_none() {
                self.watch = None;
            }
        }
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub fn deadline(&self) -> Option<Instant> {
        self.watch
            .as_ref()
            .and_then(Watch::deadline)
            .into_iter()
            .chain(self.permit.as_ref().map(|p| p.expires))
            .chain(self.window.as_ref().map(|p| p.deadline()))
            .chain(self.command.as_ref().map(|v| v.gate.deadline()))
            .chain(self.claude.as_ref().map(|w| w.until))
            .chain(self.turn.as_ref().map(|w| w.until))
            .chain(self.forms.as_ref().map(|w| w.until))
            .chain(self.catalog.as_ref().map(|m| m.expires))
            .chain(self.probe.as_ref().map(|v| v.3))
            .chain(self.recent.values().map(|v| v.at + Duration::from_secs(60)))
            .min()
    }

    pub fn hints(&self, session: &Session) -> Result<Value> {
        if session.private_context() {
            return Err("隐私或锁定状态下暂不显示会话");
        }
        let mut updates = Vec::new();
        if let Some(w) = &self.watch {
            for t in session.store.tasks()?.iter().filter(|t| w.subscribed(t)) {
                updates.push(json!({"id":t.id,"revision":t.revision,"hint":w.hint(t)}));
            }
        }
        Ok(json!(updates))
    }

    // The worker already updated the ledger. An unrelated view may refresh
    // its counts but must never display that worker's old notification.
    pub fn receive_in(&mut self, s: &Session, complete: Completion) -> Option<&'static str> {
        let muted = std::mem::take(&mut self.muted);
        if muted
            || self.running.is_none()
            || s.private_context()
            || matches!(&complete, Completion::Done(origin,_) | Completion::Turn(origin,_,_)| Completion::Claude(origin,_,_) if !origin.current(s))
        {
            self.running = None;
            return None;
        }
        if matches!(&complete, Completion::Claude(_, _, _))
            && (!s.monitored
                || !claude::allowed(&s.preferences.private_apps)
                || !s.store.settings().is_ok_and(|(rev, _)| rev == s.revision))
        {
            self.running = None;
            return None;
        }
        if let Completion::Forms(Ok(sheet)) = &complete
            && !sheet.current(s)
        {
            self.running = None;
            return None;
        }
        Some(self.receive(complete))
    }
    fn receive(&mut self, complete: Completion) -> &'static str {
        // One worker at a time, including during cancellation.
        let gate = self.running.take();
        match complete {
            Completion::Claude(origin, until, result) if gate.as_ref().is_some_and(Gate::valid) => {
                match result {
                    Ok(info) if until > Instant::now() => {
                        self.claude = Some(ClaudeStatus {
                            origin,
                            info,
                            until,
                        });
                        "已读取 Claude Code 本机状态，未更改任务或发送内容。"
                    }
                    Ok(_) => "查询结果已过期，请重新核对",
                    Err(reason) => reason,
                }
            }
            Completion::Command(owner, result) => {
                self.command_observed(owner, result, gate.as_ref())
            }
            Completion::Turn(origin, until, result) if gate.as_ref().is_some_and(Gate::valid) => {
                match result {
                    Ok(info) if until > Instant::now() => {
                        self.turn = Some(LastTurn {
                            origin,
                            info,
                            until,
                        });
                        "已读取最近一轮，打开原任务可查看。停止和答复请在原助手操作。"
                    }
                    Ok(_) => "轮次信息已失效。",
                    Err(e) => e,
                }
            }
            Completion::Forms(result) if gate.as_ref().is_some_and(Gate::valid) => {
                self.receive_forms(result)
            }
            Completion::Models(result) if gate.as_ref().is_some_and(Gate::valid) => match result {
                Ok(data) if Instant::now() < data.expires => {
                    self.catalog = Some(*data);
                    "已读取模型选项，请打开原任务查看。没有更改会话。"
                }
                Ok(_) => "模型列表已过期，请重新读取",
                Err(reason) => reason,
            },
            Completion::Done(_, outcome) => outcome.unwrap_or_else(|reason| reason),
            Completion::Observed(id, revision, at, Ok(runtime))
                if gate.as_ref().is_some_and(Gate::valid)
                    && at.elapsed() < Duration::from_secs(60) =>
            {
                if self.recent.len() >= 16
                    && let Some(old) = self
                        .recent
                        .iter()
                        .min_by_key(|(_, v)| v.at)
                        .map(|(id, _)| id.clone())
                {
                    self.recent.remove(&old);
                }
                self.recent.insert(
                    id,
                    Seen {
                        revision,
                        at,
                        runtime,
                    },
                );
                "已读取当前状态。不会更改标记、回执或发送权限。"
            }
            Completion::Observed(_, _, _, Err(reason))
                if gate.as_ref().is_some_and(Gate::valid) =>
            {
                reason
            }
            Completion::Inspected(id, revision, at, Ok(scope))
                if gate.is_some_and(|g| g.valid()) && at.elapsed() < Duration::from_secs(60) =>
            {
                self.probe = Some((id, revision, scope, at + Duration::from_secs(60)));
                "已核对本机运行实例。请打开任务核对正文。"
            }
            Completion::Inspected(_, _, _, Err(reason)) => reason,
            _ => "已停止核对，未提交正文",
        }
    }

    fn scope(&self, t: &Task) -> Option<&codex::QueueTarget> {
        self.probe
            .as_ref()
            .filter(|(id, rev, _, until)| {
                id == &t.id && *rev == t.revision && Instant::now() < *until
            })
            .map(|(_, _, scope, _)| scope)
    }

    fn board(&self, session: &Session) -> Result<Value> {
        let pending = session.store.journal()?.snapshot().1;
        let pinned = session.store.bound_tasks()?;
        let mut items = Vec::new();
        for task in session.store.tasks()? {
            let target = task.target()?;
            let waiting = pending.iter().find(|(op, _)| op.target == target);
            let mut value = serde_json::to_value(&task).map_err(|_| "任务格式错误")?;
            value["pending"] = json!(waiting.map(|(op, state)| json!({"id":op.serial.to_string(),
                "queued":*state==Evidence::Queued})));
            if let Some(w) = &self.watch
                && w.subscribed(&task)
            {
                value["watching"] = json!(true);
                value["hint"] = json!(w.hint(&task));
            }
            if let Some(seen) = self.recent.get(&task.id)
                && seen.revision == task.revision
                && seen.at.elapsed() < Duration::from_secs(60)
            {
                value["runtime"] = json!({"info":seen.runtime,"age":seen.at.elapsed().as_secs()});
            }
            if let Some(info) = self.forms.as_ref().and_then(|v| v.summary(session, &task)) {
                value["forms"] = info;
            }
            if let Some(sheet) = &self.catalog
                && sheet.valid(session)
                && sheet.matches(&task)
            {
                value["catalog"] = sheet.summary();
            }
            value["pinned"] = json!(pinned.contains(&task.id));
            if let Some(w) = &self.turn
                && w.valid(session)
                && task.id == w.origin.id
                && task.revision == w.origin.revision
            {
                value["turn"] = json!({"info":w.info,"remaining":w.until.saturating_duration_since(Instant::now()).as_millis() as u64});
            }
            if task.entry.provider == "claude"
                && !claude::allowed(&session.preferences.private_apps)
            {
                value["claudePrivate"] = json!(true);
            }
            if claude::supported(&task)
                && claude::allowed(&session.preferences.private_apps)
                && session.monitored
            {
                value["canReadClaude"] = json!(true);
                if let Some(w) = &self.claude
                    && w.valid(session)
                    && w.origin.id == task.id
                    && w.origin.revision == task.revision
                {
                    value["claude"] = json!({"info":w.info,"remaining":w.until.saturating_duration_since(Instant::now()).as_millis() as u64});
                }
            }
            value["canQueue"] = json!(task.can_queue());
            if self.scope(&task).is_some()
                && let Some((_, _, _, expires)) = &self.probe
            {
                value["scopeRemaining"] = json!(
                    expires
                        .saturating_duration_since(Instant::now())
                        .as_millis() as u64
                );
            }
            value["scope"] = json!(self.scope(&task).and_then(|s| s.scope.get(..12)));
            items.push(value);
        }
        Ok(
            json!({"items":items,"queue":!session.testing && codex::executable().is_some(),
                  "sending":self.running.is_some()}),
        )
    }

    fn prepare(&mut self, session: &Session, r: &Value) -> Result<Value> {
        self.permit = None;
        let (id, rev) = args(r)?;
        let task = session.store.task(id, rev)?;
        let action = r["action"].as_str().ok_or("操作不支持")?;
        if self.running.is_some() || session.testing {
            return Err("当前只支持本机登记");
        }
        let observation = if action == "claude_status" {
            if !session.monitored
                || !claude::allowed(&session.preferences.private_apps)
                || !session
                    .call(json!({"type":"foreground"}))
                    .is_ok_and(|w| w["active"] == true)
            {
                return Err("请先核对隐私清单和系统保护，再回到轻遥前台");
            }
            self.claude = None;
            Some(Box::new(claude::Query::prepare(&task, session.revision)?))
        } else {
            None
        };
        let switch = if action == "switch_model" {
            Some(self.choose_model(session, &task, r)?)
        } else {
            None
        };
        let models = if matches!(action, "models" | "forms") {
            Some(models::Read::new(session, &task, r)?)
        } else if switch.is_some() || observation.is_some() {
            None
        } else {
            if task.entry.provider != "codex" || codex::executable().is_none() {
                return Err("当前只支持本机定位");
            }
            None
        };
        let blocked = session.store.journal()?.blocked(task.target()?);
        let body = match action {
            "status" | "claude_status" | "models" | "forms" | "switch_model" | "turn" => {
                String::new()
            }
            "probe"
                if !blocked
                    && task.can_queue()
                    && session.preferences.boundary == moteshift::config::Boundary::Cloud =>
            {
                String::new()
            }
            "check" if blocked => String::new(),
            "queue" if !blocked && task.can_queue() => {
                if session.preferences.boundary != moteshift::config::Boundary::Cloud {
                    return Err("助手可能把内容送往云端，当前处理范围不允许");
                }
                let text = r["text"].as_str().ok_or("请先编辑草稿")?;
                if text != session.scratch || text.trim().is_empty() || text.len() > 16384 {
                    return Err("草稿内容不一致、为空或过长");
                }
                text.to_string()
            }
            _ => return Err("会话尚未核对或当前操作不可用"),
        };
        let nonce = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let target = if action == "queue" {
            Some(self.scope(&task).ok_or("请先核对本机实例")?.clone())
        } else {
            None
        };
        let receipt = if action == "check" {
            let operation = r["operation"].as_str().ok_or("请选择要核对的操作")?;
            Some(codex::Receipt::preview(
                &session.store,
                &task,
                session.revision,
                operation,
            )?)
        } else {
            None
        };
        let old = self.probe.take();
        let mut expires = switch
            .as_ref()
            .map_or_else(|| Instant::now() + Duration::from_secs(60), |v| v.until);
        if target.is_some() {
            expires = expires.min(old.ok_or("请先核对本机实例")?.3);
        }
        let program = observation.as_ref().map(|q| q.program()).transpose()?;
        let preview = json!({"token":nonce,"target":task,"body":body,"claudeProgram":program,
                "scope":target.as_ref().and_then(|v|v.scope.get(..12)),
                "directory":target.as_ref().map(|v|&v.directory),"operation":receipt.as_ref().map(codex::Receipt::number),
                "models":models.as_ref().map(models::Read::summary),"change":switch.as_ref().map(|c|c.summary()),
                "remaining":expires.saturating_duration_since(Instant::now()).as_millis() as u64});
        self.turn = None;
        self.forms = None;
        if action == "forms" {
            self.catalog = None;
        }
        let gate = self.abort.issue(expires)?;
        self.permit = Some(Permit {
            claude: observation,
            task,
            models,
            switch,
            gate,
            view: session.view,
            action: action.to_string(),
            token: nonce,
            target,
            receipt,
            command: None,
            edit: session.edit,
            expires,
            body,
            config: session.revision,
        });
        Ok(preview)
    }

    fn confirm(
        &mut self,
        session: &Session,
        r: &Value,
        dir: &Path,
        send: impl FnOnce(Completion) + Send + 'static,
    ) -> Result<()> {
        let permit = self
            .permit
            .take_if(|p| r["token"] == p.token)
            .ok_or("请重新核对任务")?;
        if Instant::now() >= permit.expires
            || !permit.gate.valid()
            || session.view != permit.view
            || session.store.settings()?.0 != permit.config
            || r["action"] != permit.action
            || r["confirmed"] != true
            || session.revision != permit.config
            || session.testing
            || self.running.is_some()
            || session.call(json!({"type":"foreground"}))?["active"] != true
        {
            return Err("确认已失效");
        }
        let task = session.store.task(&permit.task.id, permit.task.revision)?;
        if r["reference"] != task.entry.reference
            || task.target()? != permit.task.target()?
            || (permit.action == "queue"
                && (!permit.matches_queue(session, r) || !task.can_queue()))
        {
            return Err("目标或草稿已变更，请重新核对");
        }
        if let Some(read) = permit.claude {
            if permit.action != "claude_status"
                || !session.monitored
                || !claude::allowed(&session.preferences.private_apps)
                || !claude::supported(&task)
                || r["activeMetadata"] != true
                || r["claudeProgram"] != read.program()?
                || r["id"] != task.id
                || r["revision"] != task.revision
                || r["provider"] != "claude"
                || r.get("text").is_some()
            {
                return Err("请重新确认本机程序和会话列表范围");
            }
            let authority = permit.gate.clone();
            let origin = Origin::new(&task, permit.view, permit.config);
            let until = permit.expires.min(Instant::now() + Duration::from_secs(40));
            let dir = dir.to_path_buf();
            std::thread::Builder::new()
                .name("claude-observe".into())
                .spawn(move || {
                    let result = Store::open(&dir)
                        .and_then(|db| read.run(&db, &authority, moteshift_platform::read_pipe));
                    send(Completion::Claude(origin, until, result));
                })
                .map_err(|_| "无法开始状态核对")?;
            self.running = Some(permit.gate);
            return Ok(());
        }
        if let Some(change) = permit.switch {
            if permit.action != "switch_model" || r["change"] != change.summary() {
                return Err("选择已经改变");
            }
            let job = permit.gate;
            change.start(session, task, job.clone(), dir, send)?;
            self.running = Some(job);
            return Ok(());
        }
        if let Some(read) = permit.models {
            if !matches!(permit.action.as_str(), "models" | "forms")
                || r["models"] != read.summary()
            {
                return Err("连接参数已变化");
            }
            if permit.action == "forms" {
                return self.begin_forms(read, session, task, permit.gate, dir, send);
            }
            return self.begin_models(read, session, task, permit.gate, dir, send);
        }
        if permit.action == "check" {
            let serial = r["operation"].as_str().ok_or("请核对原操作编号")?;
            permit
                .receipt
                .as_ref()
                .ok_or("原操作预览不存在")?
                .validate(&session.store, &task, serial)?;
        }
        let pinned = session.store.task_scope(&task)?;
        if permit.action == "probe"
            && (!task.can_queue()
                || session.store.journal()?.blocked(task.target()?)
                || session.preferences.boundary != moteshift::config::Boundary::Cloud)
        {
            return Err("不能为此任务准备入队");
        }
        self.recent.remove(&task.id);
        let dir = dir.to_path_buf();
        let gate = permit.gate;
        let authority = gate.clone();
        std::thread::Builder::new()
            .name("codex-receipt".into())
            .spawn(move || {
                // Age from the start of the worker, never from UI delivery.
                let at = Instant::now();
                if permit.action == "turn" {
                    let result = Store::open(&dir).and_then(|db| {
                        if db.task_scope(&task)? != pinned {
                            return Err("任务实例已改变");
                        }
                        codex::read_turn(&db, &task, permit.config, &authority)
                    });
                    let until = permit.expires.min(at + Duration::from_secs(40));
                    send(Completion::Turn(
                        Origin::new(&task, permit.view, permit.config),
                        until,
                        result,
                    ));
                    return;
                }
                if permit.action == "status" {
                    let result = Store::open(&dir).and_then(|db| {
                        if db.settings()?.0 != permit.config || db.task_scope(&task)? != pinned {
                            return Err("会话或设置已变化");
                        }
                        codex::read_status(&db, &task, &authority)
                    });
                    send(Completion::Observed(task.id, task.revision, at, result));
                    return;
                }
                if permit.action == "probe" {
                    let result = codex::inspect_local(&task, &authority, pinned.as_deref());
                    send(Completion::Inspected(task.id, task.revision, at, result));
                    return;
                }
                let outcome = (|| -> Result<&'static str> {
                    let mut store = Store::open(&dir)?;
                    if permit.action == "check" {
                        permit
                            .receipt
                            .as_ref()
                            .ok_or("原操作预览不存在")?
                            .recheck_local(&mut store, &task, &authority)?;
                        Ok("找到原消息的终态。可重新发起操作，不会补发。")
                    } else if permit.action == "queue" {
                        codex::queue_local(
                            &mut store,
                            &task,
                            permit.config,
                            &permit.body,
                            &authority,
                            permit.target.as_ref().ok_or("缺少本机工作目录核对")?,
                        )?;
                        Ok("仅已入队。请回原会话查看执行情况。")
                    } else {
                        Err("未知助手操作")
                    }
                })();
                send(Completion::Done(
                    Origin::new(&task, permit.view, permit.config),
                    outcome,
                ));
            })
            .map_err(|_| "无法开始核对")?;
        self.running = Some(gate);
        Ok(())
    }

    /// Cleanup for an abandoned preview has no authority over a newer one.
    pub fn discard_preview(&mut self, r: &Value) {
        if let Some(permit) = self.permit.take_if(|p| p.token == r["token"]) {
            permit.gate.cancel();
        }
    }

    pub fn handle(
        &mut self,
        session: &mut Session,
        r: &Value,
        dir: &Path,
        send: impl FnOnce(Completion) + Send + 'static,
    ) -> Result<Option<Value>> {
        let kind = r["type"].as_str().unwrap_or("");
        self.abort.incoming(r);
        self.shutoff.incoming(r);
        self.expire(session);
        if matches!(
            kind,
            "lock" | "emergency" | "private" | "save" | "rollback" | "import_apply"
        ) {
            self.end();
        }
        if matches!(
            kind,
            "lock"
                | "emergency"
                | "private"
                | "save"
                | "rollback"
                | "import_apply"
                | "draft"
                | "correct_apply"
                | "task_abort"
                | "voice_start"
                | "live_confirm"
                | "ime_adopt"
                | "peer_adopt"
                | "voice_retake"
                | "voice_adopt"
                | "voice_group_adopt"
                | "undo_draft"
                | "vault_save"
                | "vault_remove"
                | "task_open"
                | "launch"
        ) {
            self.invalidate();
        }
        if !kind.starts_with("task_") {
            return Ok(None);
        }
        if session.private_context() {
            return Err("隐私或锁定状态下暂不显示会话");
        }
        if kind == "task_command_drop" {
            self.drop_command(r);
            return Ok(Some(Value::Null));
        }
        if kind.starts_with("task_command_") {
            return self.command_request(session, r, dir, send).map(Some);
        }
        let reserved = self.permit.as_ref().filter(|p| p.command.is_some());
        let original_confirm = kind == "task_confirm"
            && reserved.is_some_and(|p| {
                p.token == r["token"] && p.action == r["action"] && p.matches_queue(session, r)
            });
        if (self.command.is_some() || reserved.is_some())
            && !original_confirm
            && !matches!(
                kind,
                "task_abort"
                    | "task_list"
                    | "task_hints"
                    | "task_watch_stop"
                    | "task_watch_end"
                    | "task_watch_cancel"
            )
        {
            return Err("请先结束这次口令核对");
        }
        if self.running.is_some()
            && !matches!(
                kind,
                "task_list"
                    | "task_abort"
                    | "task_watch_stop"
                    | "task_watch_end"
                    | "task_watch_cancel"
                    | "task_hints"
            )
        {
            return Err("正在核对，请稍候");
        }
        match kind {
            "task_list" | "task_abort" => {}
            "task_hints" => return self.hints(session).map(Some),
            "task_drop" => {
                self.discard_preview(r);
                return Ok(Some(Value::Null));
            }
            "task_watch_stop" => {
                let (id, _) = args(r)?;
                self.stop_watch(id);
            }
            "task_watch_end" => self.stop_every_watch(),
            "task_watch_cancel" => return Ok(Some(Value::Null)),
            "task_watch_start" | "task_watch_help" => {
                let previous = self.enrollment.take();
                let epoch = self.shutoff.epoch();
                let (id, rev) = args(r)?;
                let task = session.store.task(id, rev)?;
                if r["reference"] != task.entry.reference
                    || r["provider"] != task.entry.provider
                    || r["config"] != session.revision
                    || self.permit.is_some()
                    || (!session.testing
                        && session.call(json!({"type":"foreground"}))?["active"] != true)
                {
                    return Err("请回到前台，重新核对本机任务");
                }
                if kind == "task_watch_help" {
                    let exe = if session.testing {
                        "MoteShift".into()
                    } else {
                        std::env::current_exe()
                            .ok()
                            .filter(|p| p.is_absolute() && p.is_file())
                            .and_then(|p| p.into_os_string().into_string().ok())
                            .filter(|path| !path.chars().any(char::is_control))
                            .ok_or("请核对轻遥的安装路径")?
                    };
                    let token = if self.watch.as_ref().is_some_and(|w| w.subscribed(&task)) {
                        None
                    } else {
                        let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
                        self.enrollment = Some(Enrollment {
                            id: id.into(),
                            revision: rev,
                            config: session.revision,
                            view: session.view,
                            epoch,
                            token: token.clone(),
                            expires: Instant::now() + Duration::from_secs(60),
                        });
                        Some(token)
                    };
                    return Ok(Some(
                        json!({"executable":exe,"args":["--status-hook",task.entry.provider],"token":token}),
                    ));
                }
                if r["confirmed"] != true || !session.monitored && !session.testing {
                    return Err("请先确认，并在设置中启用系统锁定监听");
                }
                let plan = previous
                    .filter(|p| {
                        p.id == id
                            && p.revision == rev
                            && p.token == r["token"]
                            && p.config == session.revision
                            && p.view == session.view
                            && p.epoch == epoch
                            && p.expires > Instant::now()
                    })
                    .ok_or("本次确认已失效，请重新核对任务")?;
                if self.watch.is_none() {
                    self.watch = Some(Watch::open(dir)?);
                }
                self.watch.as_mut().ok_or("状态接收不可用")?.enroll(
                    &task,
                    &self.shutoff,
                    plan.epoch,
                    &plan.token,
                )?;
            }
            "task_add" => {
                self.invalidate();
                let data: Entry =
                    serde_json::from_value(r["task"].clone()).map_err(|_| "请核对任务信息")?;
                session.store.bind_task(data, now()?)?;
            }
            "task_mark" => {
                self.invalidate();
                let (id, rev) = args(r)?;
                session
                    .store
                    .mark_task(id, rev, r["state"].as_str().ok_or("缺少状态")?, now()?)?;
                self.stop_watch(id);
            }
            "task_remove" => {
                self.invalidate();
                let (id, rev) = args(r)?;
                session.store.unbind_task(id, rev)?;
                self.stop_watch(id);
            }
            "task_open" => {
                let (id, rev) = args(r)?;
                let task = session.store.task(id, rev)?;
                let bound = session.store.task_scope(&task)?.is_some();
                return session
                    .call(navigation(&task, bound, cfg!(target_os = "macos")))
                    .map(Some);
            }
            "task_view_forms" => return self.show_forms(session, r).map(Some),
            "task_prepare" => return self.prepare(session, r).map(Some),
            "task_confirm" => self.confirm(session, r, dir, send)?,
            _ => return Err("此任务操作不可用"),
        }
        self.board(session).map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delayed_preflight_has_no_new_lease_from_the_ui_queue() {
        let mut inbox = Inbox::default();
        let at = Instant::now();
        inbox.running = Some(Gate::until(at + Duration::from_secs(120)));
        let start = at.checked_sub(Duration::from_secs(51)).unwrap_or(at);
        inbox.receive(Completion::Inspected(
            "task".into(),
            1,
            start,
            Ok(codex::QueueTarget {
                scope: "scope".into(),
                directory: "synthetic".into(),
                program: None,
            }),
        ));
        assert_eq!(
            inbox.probe.as_ref().map(|p| p.3),
            Some(start + Duration::from_secs(60))
        );
        inbox.invalidate();
        if let Some(old) = at.checked_sub(Duration::from_secs(61)) {
            inbox.running = Some(Gate::until(at + Duration::from_secs(120)));
            inbox.receive(Completion::Inspected(
                "task".into(),
                1,
                old,
                Ok(codex::QueueTarget {
                    scope: "scope".into(),
                    directory: "synthetic".into(),
                    program: None,
                }),
            ));
            assert!(inbox.probe.is_none());
        }
    }

    #[test]
    fn abort_retires_the_published_permission_before_the_next_ui_event() -> Result<()> {
        let interlock = Abort::default();
        for kind in [
            "task_abort",
            "lock",
            "private",
            "emergency",
            "save",
            "rollback",
            "import_apply",
            "draft",
            "correct_apply",
            "voice_adopt",
            "voice_group_adopt",
            "undo_draft",
            "voice_start",
            "voice_retake",
            "launch",
            "task_open",
        ] {
            let g = interlock.issue(Instant::now() + Duration::from_secs(2))?;
            interlock.incoming(&json!({"type":"task_hints"}));
            assert!(g.valid());
            let handle = interlock.clone();
            std::thread::spawn(move || handle.incoming(&json!({"type":kind})))
                .join()
                .map_err(|_| "interrupt")?;
            assert!(!g.valid());
        }
        Ok(())
    }

    #[test]
    fn old_notifications_stay_silent_and_leave_the_ledger_intact() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mote-message-{}", local_ref()?));
        let mut s = Session::new(Store::open(&dir)?, true)?;
        let id = s.store.bind_task(
            Entry {
                provider: "codex".into(),
                instance: "local".into(),
                reference: "11111111-1111-4111-8111-111111111111".into(),
                title: "same".into(),
                project: "sample".into(),
                state: "running".into(),
            },
            1,
        )?;
        let t = s.store.task(&id, 1)?;
        let mut inbox = Inbox::default();
        for mode in ["current", "closed", "blurred", "config", "revision"] {
            inbox.running = Some(
                inbox
                    .abort
                    .issue(Instant::now() + Duration::from_secs(10))?,
            );
            let reply = Completion::Done(Origin::new(&t, s.view, s.revision), Ok("test"));
            match mode {
                "closed" => s.end_view(),
                "blurred" => inbox.invalidate(),
                "config" => s.revision += 1,
                "revision" => s.store.mark_task(&id, 1, "idle", 2)?,
                _ => {}
            }
            assert_eq!(
                inbox.receive_in(&s, reply),
                (mode == "current").then_some("test")
            );
            assert!(inbox.running.is_none() && !inbox.muted);
            assert_eq!(s.store.journal()?.blocked_count(), 0);
        }
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|_| "cleanup")
    }

    #[test]
    fn only_the_original_task_directory_and_edit_can_authorize_the_queue() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mote-check-{}", local_ref()?));
        let mut s = Session::new(Store::open(&dir)?, true)?;
        let mut inbox = Inbox::default();
        s.replace_draft("只核对本句".into(), false)?;
        let register = |reference: &str| -> Result<Task> {
            let id = s.store.bind_task(
                Entry {
                    provider: "codex".into(),
                    title: "同名".into(),
                    instance: "local".into(),
                    project: "项目".into(),
                    reference: reference.into(),
                    state: "running".into(),
                },
                1,
            )?;
            s.store.task(&id, 1)
        };
        let a = register("11111111-0000-4000-8000-000000000001")?;
        let b = register("11111111-0000-4000-8000-000000000002")?;
        let target = codex::QueueTarget {
            scope: "123456abcdef0000".into(),
            directory: "synthetic directory".into(),
            program: None,
        };
        let expires = Instant::now() + Duration::from_secs(30);
        inbox.probe = Some((a.id.clone(), a.revision, target.clone(), expires));
        assert!(inbox.scope(&a).is_some() && inbox.scope(&b).is_none());
        let board = inbox.board(&s)?;
        assert!(!board.to_string().contains("synthetic directory"));
        let permit = Permit {
            claude: None,
            task: a,
            models: None,
            switch: None,
            gate: inbox.abort.issue(expires)?,
            view: s.view,
            action: "queue".into(),
            token: "synthetic".into(),
            expires,
            body: s.scratch.clone(),
            config: s.revision,
            target: Some(target),
            receipt: None,
            command: None,
            edit: s.edit,
        };
        let r =
            json!({"directory":"synthetic directory","scope":"123456abcdef","targetChecked":true});
        assert!(permit.matches_queue(&s, &r));
        for key in [
            "span",
            "owner",
            "id",
            "revision",
            "text",
            "body",
            "selection",
            "range",
        ] {
            let mut mixed = r.clone();
            mixed[key] = json!({"selected":true,"text":"疑似选区"});
            assert!(!permit.matches_queue(&s, &mixed));
            mixed[key] = Value::Null;
            assert!(!permit.matches_queue(&s, &mixed));
        }
        for (k, v) in [
            ("directory", json!("other")),
            ("targetChecked", json!(false)),
            ("scope", json!("123456abcdee")),
            ("targetChecked", Value::Null),
        ] {
            let mut bad = r.clone();
            bad[k] = v;
            assert!(!permit.matches_queue(&s, &bad));
        }
        s.replace_draft("其他内容".into(), false)?;
        s.replace_draft("只核对本句".into(), false)?;
        assert!(!permit.matches_queue(&s, &r));
        assert_eq!(s.store.journal()?.blocked_count(), 0);
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|_| "fixture")
    }

    #[test]
    fn an_old_token_cannot_consume_or_change_a_new_preview() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mote-permit-{}", local_ref()?));
        let session = Session::new(Store::open(&dir)?, true)?;
        let mut inbox = Inbox::default();
        let reference = "11111111-0000-4000-8000-000000000001";
        let id = session.store.bind_task(
            Entry {
                provider: "codex".into(),
                title: "test".into(),
                instance: "local".into(),
                project: "sample".into(),
                reference: reference.into(),
                state: "unknown".into(),
            },
            1,
        )?;
        let task = session.store.task(&id, 1)?;
        assert_eq!(navigation(&task, false, true)["reference"], reference);
        for (bound, mac) in [(true, true), (true, false), (false, false)] {
            assert_eq!(
                navigation(&task, bound, mac),
                json!({"type":"launch","app":"codex"})
            );
        }
        let expires = Instant::now() + Duration::from_secs(10);
        let gate = inbox.abort.issue(expires)?;
        inbox.permit = Some(Permit {
            claude: None,
            task,
            models: None,
            switch: None,
            action: "status".into(),
            view: session.view,
            gate: gate.clone(),
            token: "new".into(),
            expires,
            body: String::new(),
            config: session.revision,
            target: None,
            receipt: None,
            command: None,
            edit: session.edit,
        });
        let never = |_: Completion| panic!("no requests should reach an assistant");
        inbox.discard_preview(&json!({"token":"old"}));
        assert!(gate.valid() && inbox.permit.is_some());
        let old = json!({"type":"task_confirm","token":"old","reference":reference,"action":"queue","confirmed":true});
        assert!(inbox.confirm(&session, &old, &dir, never).is_err() && gate.valid());
        assert!(inbox.permit.is_some());
        let wrong = json!({"type":"task_confirm","token":"new","reference":reference,"action":"queue","confirmed":true});
        assert!(inbox.confirm(&session, &wrong, &dir, never).is_err());
        assert!(inbox.permit.is_none() && inbox.running.is_none());
        assert_eq!(session.store.journal()?.blocked_count(), 0);
        drop(session);
        std::fs::remove_dir_all(dir).map_err(|_| "fixture")
    }

    #[test]
    fn claude_observation_has_no_authority_and_never_releases_a_pending_task() -> Result<()> {
        use moteshift_core::agent::Intent;
        let dir = std::env::temp_dir().join(format!("mote-claude-status-{}", local_ref()?));
        let mut s = Session::new(Store::open(&dir)?, true)?;
        s.monitored = true;
        s.replace_draft("local scratch".into(), false)?;
        let reference = "11111111-1111-4111-8111-111111111114";
        let id = s.store.bind_task(
            Entry {
                provider: "claude".into(),
                instance: "local".into(),
                reference: reference.into(),
                title: "synthetic".into(),
                project: "example".into(),
                state: "running".into(),
            },
            1,
        )?;
        let task = s.store.task(&id, 1)?;
        let target = task.target()?;
        s.store
            .reserve(target, true, Intent::Queue, &[Intent::Queue])?;
        let listing = json!([{"kind":"background","id":"xx","cwd":"/not-logged","startedAt":1720000000000_u64,
            "state":"done","name":"other-sensitive-label","sessionId":reference}]);
        let parsed = claude::interpret(listing.to_string().as_bytes(), &task)?;
        let mut inbox = Inbox::default();
        let until = Instant::now() + Duration::from_secs(40);
        let event = |s: &Session| {
            Completion::Claude(Origin::new(&task, s.view, s.revision), until, Ok(parsed))
        };
        inbox.running = Some(Gate::until(until));
        assert!(inbox.receive_in(&s, event(&s)).is_some());
        let board = inbox.board(&s)?;
        assert_eq!(board["items"][0]["claude"]["info"]["state"], "done");
        assert!(board["items"][0]["pending"].is_object());
        assert_eq!(board["items"][0]["state"], "running");
        assert_eq!(board["items"][0]["canQueue"], false);
        for denied in ["other-sensitive-label", "not-logged", "local scratch"] {
            assert!(!board.to_string().contains(denied));
        }
        assert!(inbox.permit.is_none() && inbox.probe.is_none());
        inbox.claude.as_mut().ok_or("observation")?.until = Instant::now();
        inbox.expire(&s);
        assert!(inbox.claude.is_none());
        let stale = event(&s);
        s.end_view();
        inbox.running = Some(Gate::until(until));
        assert!(inbox.receive_in(&s, stale).is_none());
        inbox.running = Some(Gate::until(until));
        s.preferences.private_apps.push("Claude.exe".into());
        assert!(inbox.receive_in(&s, event(&s)).is_none());
        let hidden = inbox.board(&s)?;
        assert_eq!(hidden["items"][0]["claudePrivate"], true);
        assert!(hidden["items"][0]["canReadClaude"].is_null() && inbox.claude.is_none());
        s.preferences.private_apps.clear();
        inbox.running = Some(Gate::until(until));
        let last = event(&s);
        inbox.invalidate();
        assert!(inbox.receive_in(&s, last).is_none());
        assert!(inbox.claude.is_none() && s.store.journal()?.blocked(target));
        assert_eq!(s.scratch, "local scratch");
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|_| "fixture")
    }
    #[test]
    fn status_cannot_create_authority_release_a_hold_or_survive_privacy() -> Result<()> {
        use moteshift_core::agent::Intent;
        let dir = std::env::temp_dir().join(format!("moteshift-inbox-sample-{}", local_ref()?));
        let mut session = Session::new(Store::open(&dir)?, true)?;
        let mut inbox = Inbox::default();
        let noop = |_: Completion| panic!("status must not send anything");
        let reference = "11111111-1111-4111-8111-111111111119";
        let id = session.store.bind_task(
            Entry {
                provider: "claude".into(),
                reference: reference.into(),
                instance: "local".into(),
                state: "running".into(),
                title: "mock".into(),
                project: "demo".into(),
            },
            1,
        )?;
        let task = session.store.task(&id, 1)?;
        let target = task.target()?;
        let pending = session
            .store
            .reserve(target, true, Intent::Queue, &[Intent::Queue])?;
        let mut r = json!({"type":"task_watch_start","id":id,"revision":1,"provider":"claude","reference":reference,
            "config":session.revision,"confirmed":true});
        let mut help = r.clone();
        help["type"] = json!("task_watch_help");
        let prepare = |inbox: &mut Inbox, session: &mut Session| -> Result<Value> {
            let plan = inbox
                .handle(session, &help, &dir, noop)?
                .ok_or("no enrollment")?;
            assert!(plan["token"].is_string());
            Ok(plan["token"].clone())
        };
        for (k, wrong) in [
            ("provider", json!("opencode")),
            ("reference", json!("other")),
            ("config", json!(999)),
            ("revision", json!(2)),
            ("confirmed", json!(false)),
        ] {
            let mut stale = r.clone();
            stale["token"] = prepare(&mut inbox, &mut session)?;
            stale[k] = wrong;
            assert!(inbox.handle(&mut session, &stale, &dir, noop).is_err());
        }
        assert!(inbox.watch.is_none());
        r["token"] = prepare(&mut inbox, &mut session)?;
        inbox.invalidate();
        assert!(inbox.handle(&mut session, &r, &dir, noop).is_err());
        r["token"] = prepare(&mut inbox, &mut session)?;
        session.end_view();
        assert!(inbox.handle(&mut session, &r, &dir, noop).is_err());
        r["token"] = prepare(&mut inbox, &mut session)?;
        inbox.enrollment.as_mut().ok_or("missing plan")?.expires = Instant::now();
        assert!(inbox.handle(&mut session, &r, &dir, noop).is_err());
        r["token"] = prepare(&mut inbox, &mut session)?;
        inbox
            .shutoff
            .incoming(&json!({"type":"task_watch_cancel","token":r["token"]}));
        assert!(inbox.handle(&mut session, &r, &dir, noop).is_err());
        let note = json!({"v":1,"reference":reference,"event":"stopped"}).to_string();
        for stop in [
            "task_watch_stop",
            "private",
            "save",
            "import_apply",
            "rollback",
            "lock",
            "emergency",
            "task_watch_end",
        ] {
            r["token"] = prepare(&mut inbox, &mut session)?;
            inbox.handle(&mut session, &r, &dir, noop)?;
            inbox.invalidate();
            std::thread::sleep(Duration::from_millis(12));
            moteshift::activity::ingest(&dir, "claude", note.as_bytes())?;
            let hints = inbox.hints(&session)?;
            assert_eq!(hints[0]["hint"]["kind"], "stopped");
            assert!(!hints.to_string().contains(reference));
            let b = inbox.board(&session)?;
            assert_eq!(b["items"][0]["state"], "running");
            assert_eq!(b["items"][0]["pending"]["id"], pending.serial.to_string());
            assert!(inbox.permit.is_none() && inbox.probe.is_none() && inbox.running.is_none());
            // Simulate the native interrupt before the (possibly full) UI queue.
            inbox
                .shutoff
                .incoming(&json!({"type":stop,"id":id,"revision":1}));
            assert!(moteshift::activity::ingest(&dir, "claude", note.as_bytes()).is_err());
            inbox.handle(
                &mut session,
                &json!({"type":stop,"id":id,"revision":1}),
                &dir,
                noop,
            )?;
            assert!(inbox.watch.is_none());
            assert!(inbox.handle(&mut session, &r, &dir, noop).is_err());
            assert!(moteshift::activity::ingest(&dir, "claude", note.as_bytes()).is_err());
            assert!(session.store.journal()?.blocked(target));
        }
        r["token"] = prepare(&mut inbox, &mut session)?;
        inbox.handle(&mut session, &r, &dir, noop)?;
        r["type"] = json!("task_mark");
        r["state"] = json!("idle");
        inbox.handle(&mut session, &r, &dir, noop)?;
        assert!(inbox.watch.is_none() && session.store.journal()?.blocked(target));
        drop(session);
        let again = Store::open(&dir)?;
        assert!(again.journal()?.blocked(target));
        drop(again);
        std::fs::remove_dir_all(dir).map_err(|_| "failed to clean isolated board")
    }

    #[test]
    fn ipc_ignores_untrusted_receipts_and_never_launches_from_a_label() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("moteshift-board-{}", local_ref()?));
        let mut session = Session::new(Store::open(&dir)?, true)?;
        let mut board = Inbox::default();
        let add = json!({"type":"task_add","task":{"provider":"codex","title":"本地模拟",
            "reference":"11111111-1111-4111-8111-111111111111","project":"sample","instance":"local","state":"running"}});
        let blocked = |_: Completion| panic!("self test must not contact assistants");
        let first = board
            .handle(&mut session, &add, &dir, blocked)?
            .ok_or("no items")?;
        assert_eq!(first["queue"], false);
        let id = &first["items"][0]["id"];
        assert!(id.is_string());
        for kind in [
            "task_open",
            "task_confirm",
            "task_interrupt",
            "task_view_forms",
            "task_answer",
            "task_approve",
            "task_probe",
            "task_prepare",
            "task_settle",
        ] {
            let forged = json!({"type":kind,"confirmed":true,"id":id,"revision":1,"action":"settle","receipt":"terminal"});
            assert!(board.handle(&mut session, &forged, &dir, blocked).is_err());
        }
        let mark = json!({"type":"task_mark","id":id,"revision":1,"state":"approval"});
        let next = board
            .handle(&mut session, &mark, &dir, blocked)?
            .ok_or("missing")?;
        assert_eq!(next["items"][0]["canQueue"], false);
        assert!(board.handle(&mut session, &mark, &dir, blocked).is_err());
        let gate = Gate::until(Instant::now() + Duration::from_secs(5));
        board.running = Some(gate.clone());
        let lock = json!({"type":"lock"});
        board.handle(&mut session, &lock, &dir, blocked)?;
        assert!(!gate.valid());
        assert!(board.running.is_some());
        session.handle(&lock)?;
        assert!(
            board
                .handle(&mut session, &json!({"type":"task_list"}), &dir, blocked)
                .is_err()
        );
        board.receive(Completion::Inspected(
            String::new(),
            1,
            Instant::now(),
            Ok(codex::QueueTarget {
                scope: "scope".into(),
                directory: "synthetic".into(),
                program: None,
            }),
        ));
        assert!(board.probe.is_none() && board.running.is_none());
        drop(session);
        std::fs::remove_dir_all(dir).map_err(|_| "failed to clean fixture")
    }
}
