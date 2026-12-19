//! Explicit local task list. Never infer authority from an app name or a window title.
use crate::session::Session;
use moteshift::{
    activity::{Shutoff, Watch},
    codex::{self, Gate},
    storage::{Result, Store, local_ref},
    tasks::{Entry, Task},
};
use moteshift_core::agent::Evidence;
use serde_json::{Value, json};
use std::{
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Permit {
    task: Task,
    action: String,
    token: String,
    expires: Instant,
    body: String,
    config: u64,
    scope: String,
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
    enrollment: Option<Enrollment>,
    watch: Option<Watch>,
    permit: Option<Permit>,
    running: Option<Gate>,
    probe: Option<(String, u64, String, Instant)>,
}

pub enum Completion {
    Done(Result<&'static str>),
    Inspected(String, u64, Result<String>),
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
        self.running.is_some() || self.permit.is_some()
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub fn can_retire(&self) -> bool {
        !self.busy() && self.watch.is_none()
    }
    pub fn invalidate(&mut self) {
        self.enrollment = None;
        self.permit = None;
        self.probe = None;
        if let Some(job) = &self.running {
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
        self.watch.as_ref().and_then(Watch::deadline)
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

    pub fn receive(&mut self, complete: Completion) -> &'static str {
        // One worker at a time, including during cancellation.
        let gate = self.running.take();
        match complete {
            Completion::Done(outcome) => outcome.unwrap_or_else(|reason| reason),
            Completion::Inspected(id, revision, Ok(scope)) if gate.is_some_and(|g| g.valid()) => {
                self.probe = Some((
                    id,
                    revision,
                    scope,
                    Instant::now() + Duration::from_secs(60),
                ));
                "已核对本机运行实例。请打开任务核对正文。"
            }
            Completion::Inspected(_, _, Err(reason)) => reason,
            _ => "已停止核对，未提交正文",
        }
    }

    fn scope(&self, t: &Task) -> Option<&str> {
        self.probe
            .as_ref()
            .filter(|(id, rev, _, until)| {
                id == &t.id && *rev == t.revision && Instant::now() < *until
            })
            .map(|(_, _, scope, _)| scope.as_str())
    }

    fn board(&self, session: &Session) -> Result<Value> {
        let pending = session.store.journal()?.snapshot().1;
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
            value["canQueue"] = json!(task.can_queue());
            value["scope"] = json!(self.scope(&task).and_then(|s| s.get(..12)));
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
        if self.running.is_some()
            || session.testing
            || task.entry.provider != "codex"
            || codex::executable().is_none()
        {
            return Err("当前只支持本机定位");
        }
        let blocked = session.store.journal()?.blocked(task.target()?);
        let body = match action {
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
        let scope = if action == "queue" {
            self.scope(&task).ok_or("请先核对本机实例")?.to_string()
        } else {
            String::new()
        };
        self.probe = None;
        let preview = json!({"token":nonce,"target":task,"body":body,"scope":scope.get(..12)});
        self.permit = Some(Permit {
            task,
            action: action.to_string(),
            token: nonce,
            scope,
            expires: Instant::now() + Duration::from_secs(60),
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
        let permit = self.permit.take().ok_or("请重新核对任务")?;
        if Instant::now() >= permit.expires
            || r["token"] != permit.token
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
            || (permit.action == "queue" && (permit.body != session.scratch || !task.can_queue()))
        {
            return Err("目标或草稿已变更，请重新核对");
        }
        let dir = dir.to_path_buf();
        let gate = Gate::until(permit.expires);
        let authority = gate.clone();
        std::thread::Builder::new()
            .name("codex-receipt".into())
            .spawn(move || {
                let outcome = (|| -> Result<&'static str> {
                    let mut store = Store::open(&dir)?;
                    if permit.action == "check" {
                        codex::recheck_local(&mut store, &task, &authority)?;
                        Ok("找到原消息的终态。可重新发起操作，不会补发。")
                    } else {
                        codex::queue_local(
                            &mut store,
                            &task,
                            permit.config,
                            &permit.body,
                            &authority,
                            &permit.scope,
                        )?;
                        Ok("仅已入队。请回原会话查看执行情况。")
                    }
                })();
                send(Completion::Done(outcome));
            })
            .map_err(|_| "无法开始核对")?;
        self.running = Some(gate);
        Ok(())
    }

    pub fn handle(
        &mut self,
        session: &mut Session,
        r: &Value,
        dir: &Path,
        send: impl FnOnce(Completion) + Send + 'static,
    ) -> Result<Option<Value>> {
        let kind = r["type"].as_str().unwrap_or("");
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
                | "voice_retake"
                | "voice_adopt"
                | "voice_group_adopt"
                | "undo_draft"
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
                self.permit = None;
                let data: Entry =
                    serde_json::from_value(r["task"].clone()).map_err(|_| "请核对任务信息")?;
                session.store.bind_task(data, now()?)?;
            }
            "task_mark" => {
                self.permit = None;
                let (id, rev) = args(r)?;
                session
                    .store
                    .mark_task(id, rev, r["state"].as_str().ok_or("缺少状态")?, now()?)?;
                self.stop_watch(id);
            }
            "task_remove" => {
                self.permit = None;
                let (id, rev) = args(r)?;
                session.store.unbind_task(id, rev)?;
                self.stop_watch(id);
            }
            "task_open" => {
                let (id, rev) = args(r)?;
                let task = session.store.task(id, rev)?;
                return session
                    .call(json!({"type":"open_task","app":task.entry.provider,
                    "reference":task.entry.reference}))
                    .map(Some);
            }
            "task_probe" => {
                self.invalidate();
                let (id, rev) = args(r)?;
                let task = session.store.task(id, rev)?;
                if session.testing
                    || !task.can_queue()
                    || session.store.journal()?.blocked(task.target()?)
                    || session.preferences.boundary != moteshift::config::Boundary::Cloud
                    || r["confirmed"] != true
                    || session.call(json!({"type":"foreground"}))?["active"] != true
                {
                    return Err("当前只允许定位");
                }
                let gate = Gate::until(Instant::now() + Duration::from_secs(20));
                let authority = gate.clone();
                std::thread::Builder::new()
                    .name("codex-read".into())
                    .spawn(move || {
                        let result = codex::inspect_local(&task, &authority);
                        send(Completion::Inspected(task.id, rev, result));
                    })
                    .map_err(|_| "无法开始核对")?;
                self.running = Some(gate);
            }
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
        board.receive(Completion::Inspected(String::new(), 1, Ok(String::new())));
        assert!(board.probe.is_none() && board.running.is_none());
        drop(session);
        std::fs::remove_dir_all(dir).map_err(|_| "failed to clean fixture")
    }
}
