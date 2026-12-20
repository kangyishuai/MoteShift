//! An unmatched command may be offered to one explicitly selected, already
//! running local thread. Picking and checking never enqueue any text.
use super::*;
use crate::selection::Scope;
use moteshift::{config::Boundary, text};

const LOST: &str = "口令、目标或确认时间已变化，请从草稿重新选择";
const UNAVAILABLE: &str = "暂无可核对的本机运行会话，请保留草稿或回助手查看";

pub(super) struct Selection {
    owner: String,
    region: Scope,
}
impl Selection {
    fn original<'a>(&self, s: &'a Session) -> Result<&'a str> {
        if s.private_context() || s.preferences.boundary != Boundary::Cloud {
            return Err(LOST);
        }
        let body = self.region.fragment(s)?;
        if text::page_command(body).is_some() || body.trim().is_empty() || body.contains('\0') {
            return Err(LOST);
        }
        Ok(body)
    }
    fn check(&self, s: &Session, r: &Value) -> Result<()> {
        if ["text", "body", "selection", "range"]
            .iter()
            .any(|key| r.get(*key).is_some())
            || r["owner"] != self.owner
            || Scope::read(s, &r["span"])? != self.region
            || s.store.settings()?.0 != s.revision
        {
            return Err(LOST);
        }
        self.original(s).map(|_| ())
    }
    pub(super) fn matches(&self, s: &Session, r: &Value, body: &str) -> bool {
        self.check(s, r).is_ok() && self.original(s) == Ok(body)
    }
}

enum Step {
    Choosing(Vec<Task>),
    Checking(Task),
    Reviewed(Task, codex::QueueTarget),
}
pub(super) struct Offer {
    selection: Selection,
    pub(super) gate: Gate,
    step: Step,
}

fn task_matches(task: &Task, r: &Value) -> bool {
    task.id == r["id"] && task.revision == r["revision"] && task.entry.reference == r["reference"]
}
fn recheck(s: &Session, task: &Task, r: &Value) -> Result<Task> {
    if !task_matches(task, r) {
        return Err(LOST);
    }
    let current = s.store.task(&task.id, task.revision)?;
    if !current.can_queue()
        || current.entry.reference != task.entry.reference
        || current.entry.project != task.entry.project
        || current.entry.title != task.entry.title
        || s.store.journal()?.blocked(current.target()?)
    {
        return Err(LOST);
    }
    Ok(current)
}
fn remaining(gate: &Gate) -> u64 {
    gate.deadline()
        .saturating_duration_since(Instant::now())
        .as_millis() as u64
}

impl Inbox {
    pub(super) fn expire_command(&mut self, s: &Session) {
        if let Some(offer) = self
            .command
            .take_if(|v| !v.gate.valid() || v.selection.original(s).is_err())
        {
            offer.gate.cancel();
        }
    }
    pub fn drop_command(&mut self, r: &Value) {
        self.abort.incoming(r);
        if let Some(old) = self.command.take_if(|v| r["owner"] == v.selection.owner) {
            old.gate.cancel();
        }
        if let Some(old) = self
            .permit
            .take_if(|v| v.command.as_ref().is_some_and(|c| c.owner == r["owner"]))
        {
            old.gate.cancel();
        }
    }

    fn command_choices(&mut self, s: &Session, r: &Value) -> Result<Value> {
        if self.running.is_some() || self.permit.is_some() || self.command.is_some() {
            return Err(LOST);
        }
        let selection = Selection {
            owner: format!("command-{:016x}{:016x}", local_ref()?, local_ref()?),
            region: Scope::read(s, &r["span"])?,
        };
        selection.original(s)?;
        if s.store.settings()?.0 != s.revision {
            return Err(LOST);
        }
        let ledger = s.store.journal()?;
        let mut choices = Vec::new();
        for task in s.store.tasks()? {
            if task.can_queue() && !ledger.blocked(task.target()?) {
                choices.push(task);
            }
        }
        if choices.is_empty() {
            return Err(UNAVAILABLE);
        }
        self.probe = None;
        let gate = self.abort.publish(
            Instant::now() + Duration::from_secs(60),
            Some(selection.owner.clone()),
        )?;
        let preview = json!({"owner":selection.owner,"items":choices,"remaining":remaining(&gate)});
        self.command = Some(Offer {
            selection,
            gate,
            step: Step::Choosing(choices),
        });
        Ok(preview)
    }

    fn select_command(&mut self, s: &Session, r: &Value) -> Result<(Task, Gate)> {
        let offer = self
            .command
            .as_mut()
            .filter(|v| v.gate.valid())
            .ok_or(LOST)?;
        offer.selection.check(s, r)?;
        let Step::Choosing(items) = &offer.step else {
            return Err(LOST);
        };
        if r["confirmed"] != true {
            return Err(LOST);
        }
        let selected = items.iter().find(|v| task_matches(v, r)).ok_or(LOST)?;
        let task = recheck(s, selected, r)?;
        offer.step = Step::Checking(task.clone());
        Ok((task, offer.gate.clone()))
    }

    pub(super) fn command_observed(
        &mut self,
        owner: String,
        result: Result<codex::QueueTarget>,
        running: Option<&Gate>,
    ) -> &'static str {
        let Some(offer) = self.command.as_mut().filter(|v| v.selection.owner == owner) else {
            return "本次核对已取消，未提交文字";
        };
        if let Step::Checking(task) = &offer.step
            && offer.gate.valid()
            && running.is_some_and(Gate::valid)
            && let Ok(destination) = result
        {
            offer.step = Step::Reviewed(task.clone(), destination);
            return "会话已核对，尚未提交文字";
        }
        offer.gate.cancel();
        self.command = None;
        result.err().unwrap_or(LOST)
    }

    fn command_review(&mut self, s: &Session, r: &Value) -> Result<Value> {
        if self.permit.is_some() {
            return Err(LOST);
        }
        let offer = self
            .command
            .as_ref()
            .filter(|c| c.gate.valid())
            .ok_or(LOST)?;
        offer.selection.check(s, r)?;
        if let Step::Checking(t) = &offer.step
            && task_matches(t, r)
            && self.running.is_some()
        {
            return Ok(json!({"waiting":true}));
        }
        let Step::Reviewed(old, target) = &offer.step else {
            return Err(LOST);
        };
        let task = recheck(s, old, r)?;
        if s.store
            .task_scope(&task)?
            .is_some_and(|v| v != target.scope)
        {
            return Err(LOST);
        }
        let body = offer.selection.original(s)?.to_owned();
        let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let preview = json!({"owner":offer.selection.owner,"token":token,"target":task,"body":body,
            "span":offer.selection.region.summary(),"scope":target.scope.get(..12).ok_or(LOST)?,
            "directory":target.directory,"remaining":remaining(&offer.gate)});
        let Offer {
            selection,
            gate,
            step,
        } = self.command.take().ok_or(LOST)?;
        let Step::Reviewed(_, target) = step else {
            return Err(LOST);
        };
        let expires = gate.deadline();
        self.permit = Some(Permit {
            lookup: None,
            task,
            gate,
            view: s.view,
            config: s.revision,
            edit: s.edit,
            body,
            expires,
            action: "queue".into(),
            command: Some(selection),
            target: Some(target),
            token,
            receipt: None,
            models: None,
            switch: None,
        });
        Ok(preview)
    }

    pub(super) fn command_request(
        &mut self,
        s: &Session,
        r: &Value,
        dir: &Path,
        send: impl FnOnce(Completion) + Send + 'static,
    ) -> Result<Value> {
        if s.testing
            || s.private_context()
            || s.preferences.boundary != Boundary::Cloud
            || s.call(json!({"type":"foreground"}))?["active"] != true
        {
            return Err(UNAVAILABLE);
        }
        match r["type"].as_str() {
            Some("task_command_list") if codex::executable().is_some() => {
                self.command_choices(s, r)
            }
            Some("task_command_review") => self.command_review(s, r),
            Some("task_command_probe") if self.running.is_none() => {
                let (task, gate) = self.select_command(s, r)?;
                let owner = r["owner"].as_str().ok_or(LOST)?.to_owned();
                let pinned = s.store.task_scope(&task)?;
                let issued = gate.clone();
                let dir = dir.to_path_buf();
                let revision = s.revision;
                std::thread::Builder::new()
                    .name("codex-command-check".into())
                    .spawn(move || {
                        let result = (|| {
                            let db = Store::open(&dir)?;
                            if !issued.valid()
                                || db.settings()?.0 != revision
                                || db.task_scope(&task)? != pinned
                                || db.journal()?.blocked(task.target()?)
                            {
                                return Err(LOST);
                            }
                            codex::inspect_local(&task, &issued, pinned.as_deref())
                        })();
                        send(Completion::Command(owner, result));
                    })
                    .map_err(|_| UNAVAILABLE)?;
                self.running = Some(gate);
                Ok(json!({"waiting":true}))
            }
            _ => Err(UNAVAILABLE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "11111111-1111-4111-8111-111111111111";
    const OTHER: &str = "22222222-2222-4222-8222-222222222222";
    const PHRASE: &str = "核对这份工作";
    fn run(check: impl FnOnce(&mut Inbox, &mut Session, Value) -> Result<()>) -> Result<()> {
        let dir = std::env::temp_dir().join(format!("command-test-{}", local_ref()?));
        let mut s = Session::new(Store::open(&dir)?, true)?;
        let mut p = s.preferences.clone();
        p.boundary = Boundary::Cloud;
        s.store.save(s.revision, &p)?;
        s.snapshot()?;
        let mut original = String::new();
        for (reference, state) in [
            (FIRST, "running"),
            (OTHER, "running"),
            ("33333333-3333-4333-8333-333333333333", "approval"),
        ] {
            let id = s.store.bind_task(
                Entry {
                    provider: "codex".into(),
                    instance: "local".into(),
                    reference: reference.into(),
                    title: "相同名字".into(),
                    project: "示例".into(),
                    state: state.into(),
                },
                1,
            )?;
            if reference == FIRST {
                original = id;
            }
        }
        let start = "前文🌲\r\n";
        s.replace_draft(format!("{start}{PHRASE}\n{PHRASE} 后文"), false)?;
        let offset = "前文🌲\n".encode_utf16().count();
        let span = json!({"edit":s.edit.to_string(),"revision":s.revision,"start":offset,
            "end":offset+PHRASE.encode_utf16().count(),"selected":true,"text":PHRASE});
        let r = json!({"id":original,"revision":1,"reference":FIRST,"span":span,"confirmed":true});
        let result = check(&mut Inbox::default(), &mut s, r);
        assert_eq!(s.store.journal()?.blocked_count(), 0);
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|_| "cleanup")?;
        result
    }

    fn choose(inbox: &mut Inbox, s: &Session, r: &mut Value) -> Result<()> {
        let choices = inbox.command_choices(s, r)?;
        assert_eq!(choices["items"].as_array().map(Vec::len), Some(2));
        assert!(!choices.to_string().contains(PHRASE));
        r["owner"] = choices["owner"].clone();
        Ok(())
    }
    fn inspect(inbox: &mut Inbox, s: &Session, r: &Value) -> Result<Gate> {
        let (_, gate) = inbox.select_command(s, r)?;
        inbox.running = Some(gate.clone());
        assert!(inbox.select_command(s, r).is_err());
        assert_eq!(inbox.command_review(s, r)?["waiting"], true);
        Ok(gate)
    }
    fn inspected(r: &Value) -> Result<Completion> {
        Ok(Completion::Command(
            r["owner"].as_str().ok_or(LOST)?.to_string(),
            Ok(codex::QueueTarget {
                scope: "123456789abc123456".into(),
                directory: "synthetic".into(),
                program: None,
            }),
        ))
    }
    #[test]
    fn one_span_one_task_one_review_no_full_draft_or_local_command() -> Result<()> {
        run(|inbox, s, mut r| {
            let mut unsafe_request = r.clone();
            unsafe_request["type"] = json!("task_command_list");
            assert!(
                inbox
                    .command_request(s, &unsafe_request, std::path::Path::new(""), |_| panic!(
                        "real host"
                    ))
                    .is_err()
            );
            choose(inbox, s, &mut r)?;
            let mut wrong = r.clone();
            wrong["reference"] = json!(OTHER);
            assert!(inbox.select_command(s, &wrong).is_err());
            let gate = inspect(inbox, s, &r)?;
            assert!(inbox.receive_in(s, inspected(&r)?).is_some());
            assert!(inbox.probe.is_none());
            assert!(inbox.command_review(s, &wrong).is_err());
            let preview = inbox.command_review(s, &r)?;
            assert_eq!(preview["target"]["reference"], FIRST);
            assert_eq!(preview["body"], PHRASE);
            assert!(!preview.to_string().contains("前文") && !preview.to_string().contains("后文"));
            assert!(inbox.command_review(s, &r).is_err());
            let permit = inbox.permit.as_ref().ok_or(LOST)?;
            assert_eq!(permit.expires, gate.deadline());
            r["targetChecked"] = json!(true);
            r["scope"] = preview["scope"].clone();
            r["directory"] = preview["directory"].clone();
            assert!(permit.matches_queue(s, &r));
            for field in [
                "owner",
                "span",
                "directory",
                "id",
                "revision",
                "reference",
                "targetChecked",
            ] {
                let mut invalid = r.clone();
                invalid[field] = Value::Null;
                assert!(!permit.matches_queue(s, &invalid));
            }
            let mut dup = r.clone();
            let start = r["span"]["end"].as_u64().ok_or(LOST)? + 1;
            dup["span"]["start"] = json!(start);
            dup["span"]["end"] = json!(start + PHRASE.encode_utf16().count() as u64);
            assert!(!permit.matches_queue(s, &dup));
            let same = s.scratch.clone();
            s.replace_draft(same, false)?;
            assert!(!permit.matches_queue(s, &r));
            inbox.drop_command(&json!({"type":"task_command_drop","owner":r["owner"]}));
            assert!(!gate.valid() && inbox.permit.is_none());
            s.replace_draft("打开设置".into(), false)?;
            let page = json!({"span":{"text":"打开设置","start":0,"end":4,"selected":false,"edit":s.edit.to_string(),"revision":s.revision}});
            assert!(inbox.command_choices(s, &page).is_err());
            Ok(())
        })
    }

    #[test]
    fn a_cancelled_or_moved_command_never_becomes_a_queue_preview() -> Result<()> {
        for case in 0..8 {
            run(|i, s, mut r| {
                choose(i, s, &mut r)?;
                let gate = inspect(i, s, &r)?;
                match case {
                    0 => i
                        .abort
                        .incoming(&json!({"type":"task_command_drop","owner":r["owner"]})),
                    1 => s.end_view(),
                    2 => s.replace_draft("other".into(), false)?,
                    3 => s.locked = true,
                    4 => s.preferences.boundary = Boundary::Local,
                    5 => s
                        .store
                        .mark_task(r["id"].as_str().ok_or(LOST)?, 1, "question", 3)?,
                    6 => i.abort.incoming(&json!({"type":"private"})),
                    _ => {
                        let mut prefs = s.preferences.clone();
                        prefs.theme = "dark".into();
                        s.store.save(s.revision, &prefs)?;
                    }
                }
                i.expire(s);
                i.receive_in(s, inspected(&r)?);
                assert!(
                    i.command_review(s, &r).is_err() && i.permit.is_none() && i.probe.is_none()
                );
                assert!(!gate.valid() || matches!(case, 5 | 7));
                Ok(())
            })?;
        }
        Ok(())
    }
    #[test]
    fn late_cancellation_is_scoped_to_the_original_owner() -> Result<()> {
        run(|i, s, mut r| {
            choose(i, s, &mut r)?;
            let old = json!({"type":"task_command_drop","owner":r["owner"]});
            i.drop_command(&old);
            choose(i, s, &mut r)?;
            let current = inspect(i, s, &r)?;
            i.abort.incoming(&old);
            i.drop_command(&old);
            assert!(current.valid());
            i.receive_in(s, inspected(&r)?);
            let preview = i.command_review(s, &r)?;
            let fail = |_: Completion| panic!("no effect");
            let dir = std::path::Path::new("");
            let stale = json!({"type":"task_prepare","action":"queue"});
            assert!(i.handle(s, &stale, dir, fail).is_err());
            let mixed = json!({"type":"task_confirm","token":preview["token"],"reference":FIRST,"action":"queue","confirmed":true,"scope":preview["scope"],"directory":preview["directory"],"targetChecked":true});
            assert!(i.handle(s, &mixed, dir, fail).is_err());
            assert!(
                i.permit
                    .as_ref()
                    .is_some_and(|p| p.token == preview["token"])
            );
            i.drop_command(&old);
            assert!(current.valid() && i.permit.is_some());
            i.abort
                .incoming(&json!({"type":"task_command_drop","owner":preview["owner"]}));
            assert!(!current.valid());
            Ok(())
        })
    }
}
