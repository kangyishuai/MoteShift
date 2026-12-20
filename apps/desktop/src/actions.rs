//! One foreground routine at a time. Preview is read-only, the only launch
//! authority comes from a fresh confirmation of the original version.
use crate::session::Session;
use moteshift::{
    routines::{Application, Program, Routine, Running, Step},
    storage::{Result, local_ref},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const EXPIRED: &str = "操作、页面或草稿已改变，请重新预览";
const BUSY: &str = "请先结束收音、双机或其他正在等待的操作";

#[derive(Default, Clone)]
pub struct Signal(std::sync::Arc<std::sync::atomic::AtomicU64>);
impl Signal {
    pub fn cancel(&self) {
        self.0.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
    }
    pub fn current(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::Acquire)
    }
}

struct Permit {
    version: u64,
    source: Routine,
    token: String,
    until: Instant,
    config: u64,
    edit: u64,
    view: u64,
    dry: bool,
}

struct Job {
    version: u64,
    control: Signal,
    token: String,
    run: Running,
    edit: u64,
    config: u64,
    view: u64,
    dry: bool,
    report: String,
}

struct Pick {
    application: Application,
    key: String,
    until: Instant,
}

#[derive(Default)]
pub struct Actions {
    pub control: Signal,
    latest_app: Option<(u64, String)>,
    permit: Option<Permit>,
    active: Option<Job>,
    pick: Option<Pick>,
}

fn identity(r: &Value) -> Result<(&str, u64)> {
    Ok((
        r["id"].as_str().ok_or(EXPIRED)?,
        r["revision"].as_u64().ok_or(EXPIRED)?,
    ))
}
fn nonce() -> Result<String> {
    Ok(format!("{:016x}{:016x}", local_ref()?, local_ref()?))
}
fn ready(s: &Session, dry: bool) -> bool {
    !s.private_context()
        && (s.testing && dry
            || !s.testing
                && s.call(json!({"type":"foreground"}))
                    .is_ok_and(|value| value["active"] == true))
}
fn describe(t: &Routine) -> Value {
    let steps = t
        .program
        .steps
        .iter()
        .map(|step| match step {
            Step::App(app) => json!({"kind":"app","value":app.path}),
            _ => json!(step),
        })
        .collect::<Vec<_>>();
    json!({"id":t.id,"revision":t.revision,"title":t.program.title,"steps":steps})
}

impl Actions {
    /// Another UI request retires any active routine and all pickers.
    /// Do not send an idle cancellation to the shared input barrier: doing
    /// so would also cancel the very request that initiated this cleanup.
    pub fn leave_for_input(&mut self) -> Option<Value> {
        if self.permit.is_some() || self.active.is_some() {
            return self.stop(true);
        }
        self.latest_app = None;
        self.pick = None;
        None
    }

    pub fn stop(&mut self, forget: bool) -> Option<Value> {
        self.control.cancel();
        if forget {
            self.latest_app = None;
            self.pick = None;
        }
        let had = self.permit.take().is_some() || self.active.is_some();
        self.active = None;
        had.then(||json!({"type":"routine","active":false,"message":"已停止后续步骤。之前完成的操作仍然有效。"}))
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.active
            .as_ref()
            .map(|j| j.run.deadline())
            .into_iter()
            .chain(self.permit.as_ref().map(|v| v.until))
            .min()
    }
    fn inspect(&self, s: &Session) -> Result<Value> {
        let entries = s.store.routines()?;
        let rows = entries.iter().map(describe).collect::<Vec<_>>();
        Ok(json!({"items":rows}))
    }

    fn chosen(&mut self, s: &Session) -> Result<Value> {
        self.pick = None;
        if !ready(s, false) {
            return Err(EXPIRED);
        }
        let result = s.call(json!({"type":"chooseApp"}))?;
        if result["cancelled"] == true {
            return Ok(result);
        }
        let application: Application =
            serde_json::from_value(result).map_err(|_| "请重新选择应用")?;
        let key = nonce()?;
        let view = json!({"path":application.path,"pick":key});
        self.pick = Some(Pick {
            application,
            key,
            until: Instant::now() + Duration::from_secs(180),
        });
        Ok(view)
    }

    fn save(&mut self, s: &Session, r: &Value) -> Result<()> {
        if !ready(s, true) || r["confirmed"] != true {
            return Err(EXPIRED);
        }
        let edit = if r["id"].is_null() {
            None
        } else {
            Some(identity(r)?)
        };
        let previous = edit.map(|(id, v)| s.store.routine(id, v)).transpose()?;
        let rows = r["steps"]
            .as_array()
            .filter(|v| v.len() <= 8)
            .ok_or(EXPIRED)?;
        let mut steps = Vec::new();
        for row in rows {
            if row["kind"] == "app" {
                let app = if let Some(key) = row["pick"].as_str() {
                    self.pick
                        .as_ref()
                        .filter(|p| p.key == key && p.until > Instant::now())
                        .map(|p| p.application.clone())
                } else {
                    previous
                        .as_ref()
                        .and_then(|old| old.program.steps.last())
                        .and_then(|step| match step {
                            Step::App(app) => Some(app.clone()),
                            _ => None,
                        })
                }
                .ok_or("请从系统选择器登记本机应用")?;
                if row["value"] != app.path {
                    return Err("本机应用已变化，请重新选择");
                }
                steps.push(Step::App(app));
            } else {
                let step: Step =
                    serde_json::from_value(row.clone()).map_err(|_| "步骤格式不合法")?;
                if matches!(step, Step::App(_)) {
                    return Err("不允许手填程序路径");
                }
                steps.push(step);
            }
        }
        let program = Program {
            title: r["title"].as_str().ok_or(EXPIRED)?.to_string(),
            steps,
        };
        s.store.save_routine(edit, program)?;
        self.pick = None;
        Ok(())
    }

    pub fn handle(&mut self, s: &Session, r: &Value, busy: bool) -> Result<Option<Value>> {
        let kind = r["type"].as_str().unwrap_or("");
        if !kind.starts_with("routine_") {
            return Ok(None);
        }
        if kind == "routine_stop" {
            self.stop(false);
            return Ok(Some(
                json!({"type":"routine","active":false,"message":"已停止后续步骤"}),
            ));
        }
        if s.private_context() {
            return Err("隐私或锁定期间暂停快捷操作");
        }
        if kind == "routine_list" {
            return self.inspect(s).map(Some);
        }
        if self.active.is_some() {
            return Err(BUSY);
        }
        if kind != "routine_start" {
            self.permit = None;
        }
        match kind {
            "routine_pick" => self.chosen(s).map(Some),
            "routine_save" => {
                self.save(s, r)?;
                self.inspect(s).map(Some)
            }
            "routine_remove" => {
                if !ready(s, true) || r["confirmed"] != true {
                    return Err(EXPIRED);
                }
                let (id, rev) = identity(r)?;
                s.store.forget_routine(id, rev)?;
                self.inspect(s).map(Some)
            }
            "routine_preview" => {
                if busy {
                    return Err(BUSY);
                }
                let (id, rev) = identity(r)?;
                let dry = r["dry"].as_bool().ok_or(EXPIRED)?;
                if !ready(s, dry) {
                    return Err(EXPIRED);
                }
                let source = s.store.routine(id, rev)?;
                let token = nonce()?;
                let rendered = json!({"token":token,"dry":dry,"source":describe(&source)});
                self.latest_app = None;
                self.permit = Some(Permit {
                    version: self.control.current(),
                    source,
                    token,
                    until: Instant::now() + Duration::from_secs(45),
                    config: s.revision,
                    edit: s.edit,
                    view: s.view,
                    dry,
                });
                Ok(Some(rendered))
            }
            "routine_start" => {
                let preview = self.permit.take().ok_or(EXPIRED)?;
                let p = &preview.source;
                if busy
                    || self.control.current() != preview.version
                    || r["token"] != preview.token
                    || r["confirmed"] != true
                    || r["dry"] != preview.dry
                    || preview.until <= Instant::now()
                    || !ready(s, preview.dry)
                    || s.revision != preview.config
                    || s.edit != preview.edit
                    || s.view != preview.view
                    || s.store.routine(&p.id, p.revision)?.program != p.program
                    || s.store.settings()?.0 != preview.config
                {
                    return Err(EXPIRED);
                }
                self.active = Some(Job {
                    version: preview.version,
                    control: self.control.clone(),
                    token: preview.token,
                    run: Running::begin(preview.source, Instant::now()),
                    edit: preview.edit,
                    config: preview.config,
                    view: preview.view,
                    dry: preview.dry,
                    report: String::new(),
                });
                Ok(Some(
                    json!({"type":"routine","active":true,"message":if preview.dry{"正在预演"}else{"已开始"}}),
                ))
            }
            _ => Err("未知快捷操作"),
        }
    }

    pub fn native(&mut self, s: &Session, msg: &Value) -> Option<Value> {
        if msg["type"] != "applicationResult" {
            return None;
        }
        let (view, id) = self.latest_app.as_ref()?;
        if s.view != *view || msg["receipt"] != *id || s.private_context() {
            return None;
        }
        self.latest_app = None;
        let ok = msg["ok"] == true;
        Some(json!({"type":"routine","active":false,"error":!ok,
            "message":if ok{"系统已确认打开应用"}else{"系统未能打开应用，请重新核对程序"}}))
    }

    pub fn tick(&mut self, s: &mut Session) -> Option<Value> {
        let now = Instant::now();
        if self
            .active
            .as_ref()
            .is_some_and(|j| j.version != self.control.current())
            || self
                .permit
                .as_ref()
                .is_some_and(|j| j.version != self.control.current())
        {
            return self.stop(false);
        }
        if self.permit.as_ref().is_some_and(|p| p.until <= now) {
            self.permit = None;
            return Some(json!({"type":"routine","active":false,"message":"已过期，请重新预览"}));
        }
        let mut job = self.active.take()?;
        if job.run.deadline() > now {
            self.active = Some(job);
            return None;
        }
        let outcome = job.advance(s, now);
        match outcome {
            Ok(event) => {
                if event["requestedApp"] == true {
                    self.latest_app = Some((job.view, job.token.clone()));
                }
                if event["active"] == true {
                    self.active = Some(job);
                }
                Some(event)
            }
            Err(e) => Some(json!({"type":"routine","active":false,"error":true,"message":e})),
        }
    }
}

impl Job {
    fn advance(&mut self, s: &mut Session, now: Instant) -> Result<Value> {
        let source = self.run.source();
        if !ready(s, self.dry)
            || s.edit != self.edit
            || s.view != self.view
            || s.revision != self.config
            || s.store.settings()?.0 != self.config
            || s.store.routine(&source.id, source.revision)?.program != source.program
        {
            return Err(EXPIRED);
        }
        let size = source.program.steps.len();
        let title = source.program.title.clone();
        let mut event = json!({"type":"routine","title":title,"total":size,"dry":self.dry});
        if !ready(s, self.dry) || self.control.current() != self.version {
            return Err(EXPIRED);
        }
        let step = self.run.take(Instant::now().max(now))?;
        let waiting = matches!(step, Some(Step::Wait(_)));
        match step {
            Some(step) if self.dry => {
                self.report = match step {
                    Step::Wait(ms) => format!("预演 · 等待 {ms} 毫秒"),
                    Step::Draft(_) => "预演 · 会追加文字到本机草稿".into(),
                    Step::Notice(text) => format!("预演 · {text}"),
                    Step::Web(_) => "预演 · 会请求浏览器打开网页".into(),
                    Step::App(_) => "预演 · 会请求打开本机应用".into(),
                    Step::Page(_) => "预演 · 会切换轻遥页面".into(),
                }
            }
            Some(Step::Notice(text)) => self.report = text,
            Some(Step::Wait(ms)) => self.report = format!("等待 {ms} 毫秒…"),
            Some(Step::Draft(text)) => {
                let mut next = s.scratch.clone();
                if !next.is_empty() {
                    next.push('\n');
                }
                next.push_str(&text);
                s.replace_draft(next, true)?;
                self.edit = s.edit;
                event["draft"] = json!({"text":s.scratch,"edit":s.edit.to_string()});
                self.report = "已追加到轻遥草稿".into();
            }
            Some(Step::Page(page)) => {
                event["page"] = json!(page);
                self.report = "已请求切页".into();
            }
            Some(Step::Web(url)) => {
                s.call(json!({"type":"openSite","url":url}))?;
                self.report = "已请求浏览器打开网页".into();
            }
            Some(Step::App(app)) => {
                s.call(json!({"type":"openLocalApp","path":app.path,"stamp":app.stamp,"receipt":self.token}))?;
                event["requestedApp"] = json!(true);
                self.report = "已请求系统打开应用".into();
            }
            None => {
                self.report = if self.dry {
                    "预演结束".into()
                } else {
                    "等待结束".into()
                }
            }
        }
        event["message"] = json!(self.report);
        event["active"] = json!(waiting || !self.run.finished());
        event["position"] = json!(self.run.position());
        Ok(event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moteshift::storage::Store;
    #[test]
    fn only_the_exact_preview_may_run_and_a_dry_run_never_launches() -> Result<()> {
        let path = std::env::temp_dir().join(format!("mote-actions-{}", local_ref()?));
        let mut session = Session::new(Store::open(&path)?, true)?;
        let mut board = Actions::default();
        let input = json!({"type":"routine_save","title":"example","confirmed":true,"steps":[
            {"kind":"draft","value":"not really written"},{"kind":"wait","value":400},
            {"kind":"web","value":"https://example.org/docs"}]});
        let list = board.handle(&session, &input, false)?.ok_or("save")?;
        let key = &list["items"][0]["id"];
        let preview = json!({"type":"routine_preview","id":key,"revision":1,"dry":true});
        let open = |b: &mut Actions, s: &Session| -> Result<Value> {
            let data = b.handle(s, &preview, false)?.ok_or("no preview")?;
            Ok(json!({"type":"routine_start","confirmed":true,"dry":true,"token":data["token"]}))
        };
        let bad = json!({"type":"routine_preview","id":key,"revision":1,"dry":"true"});
        assert!(board.handle(&session, &bad, false).is_err());
        let mut command = open(&mut board, &session)?;
        command["dry"] = json!(false);
        assert!(board.handle(&session, &command, false).is_err());
        let command = open(&mut board, &session)?;
        board.stop(true);
        assert!(board.handle(&session, &command, false).is_err());
        let before = board.control.current();
        assert!(board.leave_for_input().is_none());
        assert_eq!(before, board.control.current());
        let command = open(&mut board, &session)?;
        assert!(board.leave_for_input().is_some());
        assert_ne!(before, board.control.current());
        assert!(board.handle(&session, &command, false).is_err());
        let before = board.control.current();
        board.stop(true);
        assert_ne!(before, board.control.current());
        let command = open(&mut board, &session)?;
        board.handle(&session, &command, false)?;
        assert!(board.deadline().is_some());
        assert!(board.tick(&mut session).is_some());
        assert!(session.scratch.is_empty());
        board.control.cancel();
        assert_eq!(
            board.tick(&mut session).ok_or("cancelled")?["active"],
            false
        );
        let command = open(&mut board, &session)?;
        board.handle(&session, &command, false)?;
        board.tick(&mut session);
        let mut job = board.active.take().ok_or("no run")?;
        let second = job.advance(&mut session, job.run.deadline())?;
        assert_eq!(second["position"], 2);
        let last = job.advance(&mut session, job.run.deadline())?;
        assert_eq!(last["active"], false);
        assert!(session.scratch.is_empty());
        assert!(board.handle(&session, &command, false).is_err());
        let command = open(&mut board, &session)?;
        board.handle(&session, &command, false)?;
        session.replace_draft("user".into(), false)?;
        let blocked = board.tick(&mut session).ok_or("no feedback")?;
        assert_eq!(blocked["error"], true);
        assert_eq!(session.scratch, "user");
        let mut bad = input.clone();
        bad["steps"] = json!([{"kind":"app","value":"not picked"}]);
        assert!(board.handle(&session, &bad, false).is_err());
        assert!(board.handle(&session, &preview, true).is_err());
        assert!(
            board
                .handle(&session, &json!({"type":"routine_pick"}), false)
                .is_err()
        );
        board.latest_app = Some((session.view, "original".into()));
        assert!(
            board
                .native(
                    &session,
                    &json!({"type":"applicationResult","receipt":"wrong","ok":false})
                )
                .is_none()
        );
        assert_eq!(
            board
                .native(
                    &session,
                    &json!({"type":"applicationResult","receipt":"original","ok":false})
                )
                .ok_or("receipt")?["error"],
            true
        );
        drop(session);
        std::fs::remove_dir_all(&path).map_err(|_| "cleanup")
    }
}
