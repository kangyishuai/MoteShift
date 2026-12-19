//! Explicit local task list. Never infer authority from an app name or a window title.
use crate::session::Session;
use moteshift::{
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
#[derive(Default)]
pub struct Inbox {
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
    pub fn invalidate(&mut self) {
        self.permit = None;
        self.probe = None;
        if let Some(job) = &self.running {
            job.cancel();
        }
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
        if self.running.is_some() && !matches!(kind, "task_list" | "task_abort") {
            return Err("正在核对，请稍候");
        }
        match kind {
            "task_list" | "task_abort" => {}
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
            }
            "task_remove" => {
                self.permit = None;
                let (id, rev) = args(r)?;
                session.store.unbind_task(id, rev)?;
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
