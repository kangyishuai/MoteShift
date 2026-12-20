//! Single-use navigation from one explicitly registered local task. The
//! window offers no session proof and cannot become an input destination.
use super::*;
use crate::targets::task::{Choices, Selected, eligible_provider};

const LOST: &str = "任务、连接、前台或窗口已变化，请重新选择";
const UNVERIFIED: &str = "未确认切换结果，请核对原窗口。不会改用其他窗口";
const LIMIT: Duration = Duration::from_secs(60);

enum Stage {
    Consent,
    List(Choices),
    Review(String, Selected),
}

pub(super) struct Picker {
    owner: String,
    task: Task,
    view: u64,
    config: u64,
    generation: u64,
    gate: Gate,
    stage: Stage,
}

fn matches_task(s: &Session, t: &Task, r: &Value) -> bool {
    t.id == r["id"]
        && t.revision == r["revision"]
        && t.entry.provider == r["provider"]
        && t.entry.instance == "local"
        && t.entry.reference == r["reference"]
        && t.entry.title == r["title"]
        && t.entry.project == r["project"]
        && t.entry.state == r["state"]
        && !t
            .entry
            .title
            .chars()
            .chain(t.entry.project.chars())
            .any(crate::targets::task::hidden)
        && eligible_provider(&t.entry.provider, &s.preferences.private_apps)
}

fn context(s: &Session, r: &Value) -> Result<Task> {
    if s.private_context()
        || !s.monitored
        || r["config"] != s.revision
        || r["confirmed"] != true
        || s.store.settings()?.0 != s.revision
    {
        return Err(LOST);
    }
    let (id, revision) = args(r)?;
    let task = s.store.task(id, revision)?;
    if !matches_task(s, &task, r) {
        return Err(LOST);
    }
    Ok(task)
}

impl Picker {
    pub(super) fn deadline(&self) -> Instant {
        self.gate.deadline()
    }
    fn current(&self, s: &Session) -> bool {
        self.view == s.view
            && self.config == s.revision
            && s.monitored
            && !s.private_context()
            && s.inventory.unchanged(self.generation)
            && self.gate.valid()
    }
    fn review(
        self,
        s: &Session,
        r: &Value,
        bind: impl FnOnce(Choices, &Session, &str, &Value) -> Result<Selected>,
    ) -> Result<Self> {
        let ticket = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let choice = &r["choice"];
        let Stage::List(candidates) = self.stage else {
            return Err(LOST);
        };
        let target = bind(candidates, s, &self.task.entry.provider, choice)?;
        Ok(Self {
            stage: Stage::Review(ticket, target),
            ..self
        })
    }
    fn take(self, s: &Session, r: &Value) -> Result<(Selected, String)> {
        if !self.current(s)
            || self.owner != r["owner"]
            || !matches_task(s, &self.task, r)
            || r["checked"] != true
        {
            return Err(LOST);
        }
        context(s, r)?;
        let Stage::Review(ticket, target) = self.stage else {
            return Err(LOST);
        };
        if ticket != r["ticket"] || target.label() != &r["choice"] || !self.gate.valid() {
            return Err(LOST);
        }
        Ok((target, self.task.entry.provider))
    }
}

impl Abort {
    fn allow_window(&self, owner: &str) -> bool {
        // One side wins: foreground handoff or cancellation. No OS calls
        // while holding this lock, no message or approval permission.
        let Ok(mut guard) = self.0.lock() else {
            return false;
        };
        let Some(p) = guard.take_if(|p| p.owner.as_deref() == Some(owner)) else {
            return false;
        };
        let valid = p.gate.valid();
        p.gate.cancel();
        valid
    }
}
impl Inbox {
    pub fn forget_windows(&mut self) {
        if let Some(p) = self.window.take() {
            p.gate.cancel();
        }
    }
    pub fn drop_window(&mut self, r: &Value) {
        if self.window.as_ref().is_some_and(|p| p.owner == r["owner"]) {
            self.forget_windows();
        }
    }
    pub fn choosing_window(&self) -> bool {
        self.window.is_some()
    }
    pub(super) fn expire_window(&mut self, s: &Session) {
        if self.window.as_ref().is_some_and(|p| !p.current(s)) {
            self.forget_windows();
        }
    }

    fn begin_window(&mut self, s: &Session, r: &Value) -> Result<Value> {
        if self.busy() {
            return Err("请先结束助手操作");
        }
        let task = context(s, r)?;
        let owner = format!("window-{:016x}{:016x}", local_ref()?, local_ref()?);
        let gate = self
            .abort
            .publish(Instant::now() + LIMIT, Some(owner.clone()))?;
        let p = Picker {
            owner,
            view: s.view,
            config: s.revision,
            generation: s.inventory.stamp(),
            gate,
            task,
            stage: Stage::Consent,
        };
        if !p.current(s) {
            p.gate.cancel();
            return Err(LOST);
        }
        let reply = json!({"owner":p.owner,"remaining":p.deadline().saturating_duration_since(Instant::now()).as_millis() as u64});
        self.window = Some(p);
        Ok(reply)
    }
    fn open_picker(
        &mut self,
        s: &Session,
        r: &Value,
        query: impl FnOnce(&Session, &str) -> Result<Choices>,
        front: impl FnOnce() -> bool,
    ) -> Result<Value> {
        let mut p = self.pull_window(s, r)?;
        if !matches!(p.stage, Stage::Consent) || r["allowTitles"] != true {
            p.gate.cancel();
            return Err(LOST);
        }
        let choices = match query(s, &p.task.entry.provider) {
            Ok(result) => result,
            Err(reason) => {
                p.gate.cancel();
                return Err(reason);
            }
        };
        let rows = choices.rows();
        if context(s, r).is_err() || !front() || !p.current(s) {
            p.gate.cancel();
            return Err(LOST);
        }
        let reply = json!({"owner":p.owner,"items":rows,"remaining":p.deadline().saturating_duration_since(Instant::now()).as_millis() as u64});
        p.stage = Stage::List(choices);
        self.window = Some(p);
        Ok(reply)
    }
    fn pull_window(&mut self, s: &Session, r: &Value) -> Result<Picker> {
        let p = self.window.take_if(|p| p.owner == r["owner"]).ok_or(LOST)?;
        if !p.current(s) || !matches_task(s, &p.task, r) || context(s, r).is_err() {
            p.gate.cancel();
            return Err(LOST);
        }
        Ok(p)
    }
    pub fn window_request(&mut self, s: &Session, r: &Value) -> Result<Value> {
        if s.testing
            || s.private_context()
            || s.call(json!({"type":"foreground"}))?["active"] != true
        {
            return Err(LOST);
        }
        match r["type"].as_str() {
            Some("task_window_begin") => self.begin_window(s, r),
            Some("task_window_list") => self.open_picker(s, r, Choices::query, || {
                s.call(json!({"type":"foreground"}))
                    .is_ok_and(|v| v["active"] == true)
            }),
            Some("task_window_review") => {
                let p = self.pull_window(s, r)?.review(s, r, Choices::select)?;
                let Stage::Review(ticket, target) = &p.stage else {
                    return Err(LOST);
                };
                if context(s, r).is_err()
                    || !s
                        .call(json!({"type":"foreground"}))
                        .is_ok_and(|v| v["active"] == true)
                    || !p.current(s)
                {
                    p.gate.cancel();
                    return Err(LOST);
                }
                let response = json!({"owner":p.owner,"ticket":ticket,"choice":target.label(),
                    "remaining":p.deadline().saturating_duration_since(Instant::now()).as_millis() as u64});
                self.window = Some(p);
                Ok(response)
            }
            Some("task_window_focus") => {
                let p = self.pull_window(s, r)?;
                let owner = p.owner.clone();
                let signal = s.inventory.changes.clone();
                let generation = p.generation;
                let (target, provider) = p.take(s, r)?;
                let gate = self.abort.clone();
                if target.focus(s, &provider, &r["choice"], move || {
                    signal.matches(generation) && gate.allow_window(&owner)
                }) {
                    Ok(json!({"requested":true}))
                } else {
                    Err(UNVERIFIED)
                }
            }
            _ => Err(LOST),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(run: impl FnOnce(&mut Session) -> Result<()>) -> Result<()> {
        let path = std::env::temp_dir().join(format!("mote-task-window-{}", local_ref()?));
        let mut s = Session::new(Store::open(&path)?, true)?;
        let result = run(&mut s);
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "fixture")?;
        result
    }

    fn task(s: &mut Session) -> Result<Value> {
        s.monitored = true;
        let id = s.store.bind_task(
            Entry {
                provider: "claude".into(),
                instance: "local".into(),
                reference: "example-one".into(),
                title: "任务".into(),
                project: "示例".into(),
                state: "approval".into(),
            },
            1,
        )?;
        let t = s
            .store
            .tasks()?
            .into_iter()
            .find(|t| t.id == id)
            .ok_or(LOST)?;
        Ok(
            json!({"config":s.revision,"id":id,"revision":t.revision,"title":"任务","provider":"claude",
            "project":"示例","state":"approval","reference":"example-one","confirmed":true}),
        )
    }
    fn start(m: &mut Inbox, s: &Session, r: &Value) -> Result<Value> {
        let begin = m.begin_window(s, r)?;
        let mut approval = r.clone();
        approval["owner"] = begin["owner"].clone();
        approval["allowTitles"] = json!(true);
        let opened = m.open_picker(s, &approval, |_, _| Choices::example(), || true)?;
        assert!(!opened.to_string().contains("hidden-os-id"));
        let mut picked = r.clone();
        picked["choice"] = opened["items"][0].clone();
        picked["owner"] = opened["owner"].clone();
        let p = m
            .pull_window(s, &picked)?
            .review(s, &picked, |list, _, _, choice| list.simulate(choice))?;
        let Stage::Review(ticket, _) = &p.stage else {
            return Err(LOST);
        };
        picked["ticket"] = json!(ticket);
        picked["checked"] = json!(true);
        m.window = Some(p);
        Ok(picked)
    }
    #[test]
    fn one_hundred_synthetic_focus_requests_leave_task_draft_and_ledger_alone() -> Result<()> {
        fixture(|s| {
            let r = task(s)?;
            s.replace_draft("local synthetic text".into(), false)?;
            let mut m = Inbox::default();
            let mut calls = 0;
            for _ in 0..100 {
                let p = start(&mut m, s, &r)?;
                assert!(m.window_request(s, &p).is_err()); // real adapters unavailable in tests
                let stale = json!({"type":"task_window_drop","owner":"window-old"});
                m.abort.incoming(&stale);
                m.drop_window(&stale);
                let owner = p["owner"].as_str().ok_or(LOST)?;
                let (target, provider) = m.pull_window(s, &p)?.take(s, &p)?;
                assert_eq!(provider, "claude");
                assert!(target.simulate_focus(&p["choice"], |row| {
                    if m.abort.allow_window(owner) {
                        calls += 1;
                        return row["id"] == "hidden-os-id";
                    }
                    false
                }));
                assert!(!m.abort.allow_window(owner));
                assert!(m.pull_window(s, &p).is_err());
            }
            assert_eq!(calls, 100);
            assert_eq!(s.scratch, "local synthetic text");
            assert_eq!(s.store.tasks()?[0].entry.state, "approval");
            assert!(s.store.journal()?.snapshot().1.is_empty());
            assert!(m.running.is_none() && m.permit.is_none());
            Ok(())
        })
    }
    #[test]
    fn no_window_on_replacement_cancellation_wrong_task_or_late_review() -> Result<()> {
        for case in 0..19 {
            fixture(|s| {
                let r = task(s)?;
                let mut m = Inbox::default();
                let mut p = start(&mut m, s, &r)?;
                match case {
                    0 => p["reference"] = json!("other"),
                    1 => p["provider"] = json!("opencode"),
                    2 => p["choice"]["title"] = json!("other"),
                    3 => p["ticket"] = json!("old"),
                    4 => p["owner"] = json!("other"),
                    5 => p["title"] = json!("different task"),
                    6 => p["checked"] = json!(false),
                    7 => p["confirmed"] = json!(false),
                    8 => s.locked = true,
                    9 => s.sensitive = true,
                    10 => s.end_view(),
                    11 => s.preferences.private_apps.push("Claude.app".into()),
                    12 => s.monitored = false,
                    13 => {
                        s.inventory.changes.announce();
                    }
                    14 => {
                        s.store.save(s.revision, &s.preferences)?;
                    }
                    15 => m
                        .abort
                        .incoming(&json!({"type":"task_window_drop","owner":p["owner"]})),
                    16 => m.abort.incoming(&json!({"type":"emergency"})),
                    17 => m.window.as_mut().ok_or(LOST)?.gate = Gate::until(Instant::now()),
                    _ => {
                        s.store.mark_task(
                            p["id"].as_str().ok_or(LOST)?,
                            p["revision"].as_u64().ok_or(LOST)?,
                            "running",
                            2,
                        )?;
                    }
                }
                assert!(
                    m.pull_window(s, &p).and_then(|v| v.take(s, &p)).is_err(),
                    "case {case}"
                );
                Ok(())
            })?;
        }
        Ok(())
    }
    #[test]
    fn listing_needs_distinct_consent_and_remains_revocable_until_return() -> Result<()> {
        for case in 0..4 {
            fixture(|s| {
                let mut r = task(s)?;
                let mut m = Inbox::default();
                let begin = m.begin_window(s, &r)?;
                assert!(begin.get("items").is_none());
                r["owner"] = begin["owner"].clone();
                r["allowTitles"] = json!(case != 0);
                let abort = m.abort.clone();
                let cancel = json!({"type":"task_window_drop","owner":r["owner"]});
                assert!(
                    m.open_picker(
                        s,
                        &r,
                        |_, _| {
                            assert_ne!(case, 0);
                            if case == 1 {
                                abort.incoming(&cancel);
                            }
                            if case == 2 {
                                s.inventory.changes.announce();
                            }
                            Choices::example()
                        },
                        || case != 3
                    )
                    .is_err()
                );
                assert!(!m.choosing_window());
                Ok(())
            })?;
        }
        Ok(())
    }
    #[test]
    fn abort_between_review_and_platform_dispatch_wins() -> Result<()> {
        fixture(|s| {
            let r = task(s)?;
            let mut m = Inbox::default();
            let p = start(&mut m, s, &r)?;
            let (target, _) = m.pull_window(s, &p)?.take(s, &p)?;
            let owner = p["owner"].as_str().ok_or(LOST)?;
            let abort = m.abort.clone();
            let drop = json!({"type":"task_window_drop","owner":owner});
            std::thread::spawn(move || abort.incoming(&drop))
                .join()
                .map_err(|_| LOST)?;
            assert!(!target.simulate_focus(&p["choice"], |_| m.abort.allow_window(owner)));
            Ok(())
        })
    }
}
