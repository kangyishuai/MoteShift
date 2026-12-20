//! One foreground handoff to a known application or a reviewed local
//! bookmark. The platform owns the file identity. Never send a draft here.
use super::*;
use crate::targets::task::{eligible_provider, hidden};
use moteshift::routines::Application;

const RETIRED: &str = "应用、任务或许可已变化，请重新选择";
const UNCERTAIN: &str = "未确认打开结果，请在目标应用核对。不会自动重试";
const TIME: Duration = Duration::from_secs(30);

#[derive(PartialEq)]
struct Purpose {
    choice: Value,
    scope: Option<String>,
    native: Value,
}

pub(super) struct Offer {
    purpose: Purpose,
    file: Application,
    program: String,
    proof: Value,
    owner: String,
    gate: Gate,
    view: u64,
    config: u64,
    devices: u64,
}
impl Offer {
    pub(super) fn deadline(&self) -> Instant {
        self.gate.deadline()
    }
    fn current(&self, s: &Session) -> bool {
        !s.private_context()
            && self.config == s.revision
            && self.view == s.view
            && s.inventory.unchanged(self.devices)
            && self.gate.valid()
    }
}

fn allowed(s: &Session, app: &str) -> bool {
    !s.private_context()
        && eligible_provider(app, &s.preferences.private_apps)
        && !crate::session::blocked(app, &s.preferences.private_apps)
}

fn resolve(s: &Session, r: &Value, mac: bool) -> Result<Purpose> {
    let choice = &r["choice"];
    let provider = choice["app"].as_str().ok_or(RETIRED)?;
    if !allowed(s, provider)
        || !s.draft_origin(r)
        || r["config"] != s.revision
        || s.store.settings()?.0 != s.revision
        || !s.inventory.unchanged(s.inventory.stamp())
        || r["inventory"].as_str().and_then(|v| v.parse().ok()) != Some(s.inventory.stamp())
    {
        return Err(RETIRED);
    }
    let (card, scope, native) = if choice["task"].is_null() {
        (Value::Null, None, json!({"type":"launch","app":provider}))
    } else {
        let (id, revision) = args(&choice["task"])?;
        let task = s.store.task(id, revision)?;
        let entry = &task.entry;
        if entry.provider != provider
            || entry.instance != "local"
            || [&entry.title, &entry.project, &entry.reference]
                .iter()
                .any(|v| v.chars().any(hidden))
        {
            return Err(RETIRED);
        }
        let scope = s.store.task_scope(&task)?;
        let target = task.target()?;
        let pending=s.store.journal()?.snapshot().1.into_iter().find(|(op,_)| op.target==target)
            .map(|(op,status)|json!({"id":op.serial.to_string(),"queued":status==Evidence::Queued}));
        let card = json!({"id":id,"revision":revision,"state":entry.state,"title":entry.title,
            "reference":entry.reference,"project":entry.project,"pinned":scope.is_some(),"pending":pending});
        (card, scope.clone(), navigation(&task, scope.is_some(), mac))
    };
    let exact = json!({"app":provider,"task":card,"link":native["type"]=="open_task"});
    if exact != *choice {
        return Err(RETIRED);
    }
    Ok(Purpose {
        choice: exact,
        scope,
        native,
    })
}

fn program_name(s: &Session, file: &Application, mac: bool) -> Result<String> {
    let suffix = if mac { ".app" } else { ".exe" };
    let leaf = file.path.rsplit(['\\', '/']).next().unwrap_or("");
    let name = leaf
        .get(..leaf.len().saturating_sub(suffix.len()))
        .unwrap_or("");
    if !leaf.to_ascii_lowercase().ends_with(suffix)
        || name.trim().is_empty()
        || name.trim() != name
        || leaf.len() > 320
        || file.path.len() > 32768
        || file.stamp.is_empty()
        || file.stamp.len() > 512
        || file.path.chars().chain(file.stamp.chars()).any(hidden)
        || [name, leaf, &file.path]
            .iter()
            .any(|v| crate::session::blocked(v, &s.preferences.private_apps))
    {
        return Err(RETIRED);
    }
    Ok(leaf.to_owned())
}

fn inspect(s: &Session, provider: &str) -> Result<Application> {
    if s.testing || !allowed(s, provider) {
        return Err(RETIRED);
    }
    let file =
        s.call(json!({"type":"appIdentity","app":provider,"private":s.preferences.private_apps}))?;
    serde_json::from_value(file).map_err(|_| RETIRED)
}

fn front(s: &Session) -> bool {
    !s.testing
        && !s.private_context()
        && s.call(json!({"type":"foreground"}))
            .is_ok_and(|v| v["active"] == true)
}

fn handoff(native: &Value, permit: Box<dyn FnOnce() -> bool>) -> Result<Value> {
    let reply = moteshift_platform::guarded(&native.to_string(), permit)?;
    serde_json::from_str(&reply).map_err(|_| UNCERTAIN)
}

impl Inbox {
    fn installed_with(
        s: &Session,
        mac: bool,
        lookup: impl Fn(&Session, &str) -> Result<Application>,
    ) -> Result<Value> {
        if s.private_context() {
            return Ok(json!({"installed":{}}));
        }
        if s.store.settings()?.0 != s.revision {
            return Err(RETIRED);
        }
        let mut items = BTreeMap::new();
        for app in ["codex", "claude", "opencode", "dsh", "antigravity"] {
            let known = allowed(s, app)
                && lookup(s, app)
                    .and_then(|file| program_name(s, &file, mac))
                    .is_ok();
            items.insert(app, known);
        }
        if s.store.settings()?.0 != s.revision {
            return Err(RETIRED);
        }
        Ok(json!({"installed":items}))
    }
    pub fn available_apps(s: &Session) -> Result<Value> {
        Self::installed_with(s, cfg!(target_os = "macos"), inspect)
    }
    pub fn forget_open(&mut self) {
        if let Some(offer) = self.opening.take() {
            offer.gate.cancel();
        }
    }
    pub fn drop_open(&mut self, r: &Value) {
        if self.opening.as_ref().is_some_and(|p| r["owner"] == p.owner) {
            self.forget_open();
        }
    }
    pub(super) fn expire_open(&mut self, s: &Session) {
        if self.opening.as_ref().is_some_and(|p| !p.current(s)) {
            self.forget_open();
        }
    }

    fn offer_open(
        &mut self,
        s: &Session,
        r: &Value,
        mac: bool,
        lookup: impl FnOnce(&Session, &str) -> Result<Application>,
        ready: impl Fn() -> bool,
    ) -> Result<Value> {
        if self.busy() || r["review"] != true || r["type"] != "task_open_prepare" {
            return Err(RETIRED);
        }
        let start = Instant::now();
        // The renderer knows this cancellation address before the first
        // response. Only the independently issued proof can authorize opening.
        let owner = r["owner"]
            .as_str()
            .filter(|v| {
                v.strip_prefix("open-").is_some_and(|id| {
                    id.len() == 32
                        && id
                            .bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                })
            })
            .ok_or(RETIRED)?
            .to_owned();
        let gate = self.abort.publish(start + TIME, Some(owner.clone()))?;
        let result = (|| {
            if !ready() || !gate.valid() {
                return Err(RETIRED);
            }
            let purpose = resolve(s, r, mac)?;
            let devices = s.inventory.stamp();
            let file = lookup(s, purpose.choice["app"].as_str().ok_or(RETIRED)?)?;
            let program = program_name(s, &file, mac)?;
            if !ready() || purpose != resolve(s, r, mac)? || start.elapsed() >= TIME {
                return Err(RETIRED);
            }
            let approval = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
            let proof = json!({"choice":purpose.choice,"program":program,"approval":approval,"config":s.revision,"editorView":r["editorView"]});
            let response = json!({"owner":owner,"proof":proof,"remaining":gate.deadline().saturating_duration_since(Instant::now()).as_millis() as u64});
            let pending = Offer {
                owner,
                gate: gate.clone(),
                proof,
                program,
                purpose,
                file,
                view: s.view,
                config: s.revision,
                devices,
            };
            if !pending.current(s) {
                pending.gate.cancel();
                return Err(RETIRED);
            }
            self.opening = Some(pending);
            Ok(response)
        })();
        if result.is_err() {
            gate.cancel();
        }
        result
    }

    fn commit_open(
        &mut self,
        s: &Session,
        r: &Value,
        mac: bool,
        ready: impl Fn() -> bool,
        dispatch: impl FnOnce(&Value, Box<dyn FnOnce() -> bool>) -> Result<Value>,
    ) -> Result<Value> {
        let offer = self
            .opening
            .take_if(|p| p.owner == r["owner"])
            .ok_or(RETIRED)?;
        let result = (|| {
            if r["type"] != "task_open_confirm"
                || !offer.current(s)
                || !ready()
                || r["confirmed"] != true
                || r["proof"] != offer.proof
                || resolve(s, r, mac)? != offer.purpose
                || program_name(s, &offer.file, mac)? != offer.program
            {
                return Err(RETIRED);
            }
            let link = offer.purpose.native["type"] == "open_task";
            let mut native = json!({"type":"openReviewedApp","link":link,"app":offer.purpose.native["app"],
                "path":offer.file.path,"stamp":offer.file.stamp,"private":s.preferences.private_apps});
            if link {
                native["reference"] = offer.purpose.native["reference"].clone();
            }
            let owner = offer.owner.clone();
            let generation = offer.devices;
            let changed = s.inventory.changes.clone();
            let stop = self.abort.clone();
            let accepted = std::rc::Rc::new(std::cell::Cell::new(false));
            let sent = accepted.clone();
            let permit = move || {
                let allowed =
                    changed.matches(generation) && stop.consume_navigation(&owner, "open-");
                sent.set(allowed);
                allowed
            };
            if !ready() || !offer.current(s) {
                return Err(RETIRED);
            }
            let reply = dispatch(&native, Box::new(permit)).map_err(|_| UNCERTAIN)?;
            if !accepted.get()
                || reply.get("error").is_some()
                || reply["requested"] != true
                || reply["linked"] != link
            {
                return Err(UNCERTAIN);
            }
            Ok(json!({"owner":offer.owner,"linked":link,"requested":true}))
        })();
        offer.gate.cancel();
        result
    }

    pub fn open_request(
        &mut self,
        s: &Session,
        r: &Value,
        live: impl Fn() -> bool + Clone + 'static,
    ) -> Result<Value> {
        let mac = cfg!(target_os = "macos");
        match r["type"].as_str() {
            Some("task_open_prepare") => self.offer_open(s, r, mac, inspect, || live() && front(s)),
            Some("task_open_confirm") => {
                let bound = live.clone();
                self.commit_open(
                    s,
                    r,
                    mac,
                    || live() && front(s),
                    move |native, permit| handoff(native, Box::new(move || bound() && permit())),
                )
            }
            _ => Err(RETIRED),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moteshift_core::agent::Intent;
    use std::cell::Cell;

    fn fixture(run: impl FnOnce(&mut Inbox, &mut Session, &Path) -> Result<()>) -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mote-open-{}", local_ref()?));
        let mut s = Session::new(Store::open(&dir)?, true)?;
        s.replace_draft("留在本机的草稿".into(), false)?;
        let result = run(&mut Inbox::default(), &mut s, &dir);
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|_| "cleanup")?;
        result
    }
    fn application(mac: bool) -> Application {
        Application {
            path: if mac {
                "/synthetic/Example.app"
            } else {
                r"C:\synthetic\Example.exe"
            }
            .into(),
            stamp: "synthetic-version".into(),
        }
    }
    fn proposal(s: &Session, app: &str, task: &Value, link: bool) -> Value {
        json!({"type":"task_open_prepare","owner":"open-0123456789abcdef0123456789abcdef","editorView":s.view.to_string(),"inventory":s.inventory.stamp().to_string(),
            "choice":{"app":app,"task":task,"link":link},"config":s.revision,"review":true})
    }
    fn bookmark(s: &Session, app: &str) -> Result<Value> {
        let reference = if app == "codex" {
            "11111111-0000-4000-8000-000000000001"
        } else {
            "task-one"
        };
        let id = s.store.bind_task(
            Entry {
                provider: app.into(),
                title: "同名任务".into(),
                project: "相同项目".into(),
                reference: reference.into(),
                state: "approval".into(),
                instance: "local".into(),
            },
            1,
        )?;
        let task = s
            .store
            .tasks()?
            .into_iter()
            .find(|t| t.id == id)
            .ok_or(RETIRED)?;
        Ok(
            json!({"id":id,"revision":task.revision,"reference":reference,"title":"同名任务","state":"approval",
            "project":"相同项目","pending":null,"pinned":false}),
        )
    }
    fn preview(i: &mut Inbox, s: &Session, r: &Value, mac: bool) -> Result<Value> {
        let mut start = r.clone();
        start["owner"] = json!(format!("open-{:016x}{:016x}", local_ref()?, local_ref()?));
        let offer = i.offer_open(s, &start, mac, |_, _| Ok(application(mac)), || true)?;
        assert!(!offer.to_string().contains("synthetic"));
        assert!(!offer.to_string().contains("留在本机"));
        let mut next = r.clone();
        next["type"] = json!("task_open_confirm");
        next["confirmed"] = json!(true);
        next["owner"] = offer["owner"].clone();
        next["proof"] = offer["proof"].clone();
        Ok(next)
    }
    fn no_action(i: &mut Inbox, s: &Session, r: &Value, mac: bool) -> bool {
        i.commit_open(
            s,
            r,
            mac,
            || true,
            |_, _| panic!("unexpected platform operation"),
        )
        .is_err()
    }
    #[test]
    fn five_apps_and_two_platform_policies_only_emit_the_authorized_request_once() -> Result<()> {
        fixture(|i, s, _| {
            let mut accepted = 0;
            for app in ["codex", "claude", "opencode", "antigravity", "dsh"] {
                let row = bookmark(s, app)?;
                for mac in [true, false] {
                    for card in [&Value::Null, &row] {
                        let link = app == "codex" && mac && !card.is_null();
                        let begin = proposal(s, app, card, link);
                        let mixed = proposal(s, app, card, !link);
                        assert!(preview(i, s, &mixed, mac).is_err());
                        for _ in 0..5 {
                            let request = preview(i, s, &begin, mac)?;
                            assert!(preview(i, s, &begin, mac).is_err());
                            let stale = json!({"type":"task_open_drop","owner":"open-old"});
                            i.abort.incoming(&stale);
                            i.drop_open(&stale);
                            for other in ["task_window_drop", "task_command_drop"] {
                                i.abort
                                    .incoming(&json!({"type":other,"owner":request["owner"]}));
                            }
                            let result = i.commit_open(
                                s,
                                &request,
                                mac,
                                || true,
                                |r, permit| {
                                    assert_eq!(r["app"], app);
                                    assert_eq!(r["link"], link);
                                    assert_eq!(r["stamp"], "synthetic-version");
                                    assert_eq!(r["path"], application(mac).path);
                                    assert_eq!(r.get("reference").is_some(), link);
                                    if link {
                                        assert_eq!(r["reference"], row["reference"]);
                                    }
                                    for field in [
                                        "text",
                                        "title",
                                        "project",
                                        "action",
                                        "task",
                                        "confirmed",
                                        "state",
                                        "prompt",
                                        "arguments",
                                    ] {
                                        assert!(r.get(field).is_none());
                                    }
                                    assert!(permit());
                                    accepted += 1;
                                    Ok(json!({"requested":true,"linked":link}))
                                },
                            )?;
                            assert_eq!(result["linked"], link);
                            assert!(no_action(i, s, &request, mac));
                        }
                    }
                }
            }
            assert_eq!(accepted, 100);
            assert_eq!(s.scratch, "留在本机的草稿");
            assert_eq!(s.store.journal()?.blocked_count(), 0);
            assert!(s.store.tasks()?.iter().all(|t| t.entry.state == "approval"));
            Ok(())
        })
    }
    #[test]
    fn cancellation_during_lookup_cannot_publish_an_open_and_private_apps_are_not_listed()
    -> Result<()> {
        fixture(|i, s, dir| {
            let r = proposal(s, "codex", &Value::Null, false);
            let signal = i.abort.clone();
            assert!(
                i.offer_open(
                    s,
                    &r,
                    true,
                    |_, _| {
                        signal.incoming(&json!({"type":"emergency"}));
                        Ok(application(true))
                    },
                    || true
                )
                .is_err()
            );
            assert!(!i.busy());
            let signal = i.abort.clone();
            let abort = json!({"type":"task_open_drop","owner":r["owner"]});
            let offer = i.offer_open(
                s,
                &r,
                true,
                |_, _| {
                    signal.incoming(&abort);
                    Ok(application(true))
                },
                || true,
            );
            assert!(offer.is_err() && !i.busy());
            let saved = i.offer_open(s, &r, true, |_, _| Ok(application(true)), || true)?;
            i.drop_open(&abort);
            assert!(!i.busy());
            let fresh = i.offer_open(s, &r, true, |_, _| Ok(application(true)), || true)?;
            assert_ne!(saved["proof"]["approval"], fresh["proof"]["approval"]);
            let mut stale = r.clone();
            stale["type"] = json!("task_open_confirm");
            stale["proof"] = saved["proof"].clone();
            stale["confirmed"] = json!(true);
            assert!(no_action(i, s, &stale, true));
            let mut prefs = s.preferences.clone();
            prefs.private_apps = vec!["Example.app".into(), "Claude.exe".into()];
            s.store.save(s.revision, &prefs)?;
            assert!(Inbox::installed_with(s, true, |_, _| panic!("old settings")).is_err());
            s.snapshot()?;
            let list = Inbox::installed_with(s, true, |_, p| {
                assert_ne!(p, "claude");
                Ok(application(true))
            })?;
            assert_eq!(list["installed"]["codex"], false);
            assert_eq!(list["installed"]["claude"], false);
            assert!(!list.to_string().contains("Example"));
            let updated = Cell::new(false);
            assert!(
                Inbox::installed_with(s, false, |session, _| {
                    if !updated.replace(true) {
                        let mut next = session.preferences.clone();
                        next.private_apps.push("Other.exe".into());
                        Store::open(dir)?.save(session.revision, &next)?;
                    }
                    Ok(application(false))
                })
                .is_err()
            );
            Ok(())
        })
    }
    #[test]
    fn changed_task_config_file_proof_or_receipt_never_substitutes_an_application() -> Result<()> {
        fixture(|i, s, _| {
            let task = bookmark(s, "codex")?;
            let original = proposal(s, "codex", &task, true);
            assert!(i.open_request(s, &original, || true).is_err());
            for field in [
                "id",
                "revision",
                "reference",
                "state",
                "title",
                "pinned",
                "pending",
                "project",
            ] {
                let mut bad = preview(i, s, &original, true)?;
                let reuse = bad.clone();
                bad["choice"]["task"][field] = json!("replacement");
                bad["proof"]["choice"] = bad["choice"].clone();
                assert!(no_action(i, s, &bad, true));
                assert!(no_action(i, s, &reuse, true));
            }
            for fault in 0..11 {
                let mut bad = preview(i, s, &original, true)?;
                match fault {
                    0 => bad["choice"]["link"] = json!(false),
                    1 => bad["choice"]["app"] = json!("claude"),
                    2 => bad["proof"]["program"] = json!("Changed.app"),
                    3 => bad["editorView"] = json!("0"),
                    4 => bad["confirmed"] = json!(false),
                    5 => bad["inventory"] = json!("1"),
                    6 => bad["config"] = json!(s.revision + 1),
                    7 => s.locked = true,
                    8 => s.preferences.private_apps.push("Ｃｏｄｅｘ.app".into()),
                    9 => s
                        .preferences
                        .private_apps
                        .push("/synthetic/Example.app".into()),
                    _ => i.opening.as_mut().ok_or(RETIRED)?.gate = Gate::until(Instant::now()),
                }
                assert!(no_action(i, s, &bad, true), "{fault}");
                s.locked = false;
                s.preferences.private_apps.clear();
            }
            let request = preview(i, s, &original, true)?;
            let (id, rev) = args(&task)?;
            let target = s.store.task(id, rev)?.target()?;
            s.store
                .reserve(target, true, Intent::Queue, &[Intent::Queue])?;
            assert!(no_action(i, s, &request, true));
            assert_eq!(s.store.journal()?.blocked_count(), 1);
            assert!(preview(i, s, &original, true).is_err());
            Ok(())
        })
    }
    #[test]
    fn cancellation_and_an_unknown_system_reply_do_not_reopen_or_repeat() -> Result<()> {
        fixture(|i, s, _| {
            let app = proposal(s, "opencode", &Value::Null, false);
            for case in 0..7 {
                let r = preview(i, s, &app, false)?;
                let abort = i.abort.clone();
                let calls = Cell::new(0);
                let result = i.commit_open(
                    s,
                    &r,
                    false,
                    || case != 0,
                    |_, permit| {
                        match case {
                            0 => panic!("background"),
                            1 => {
                                abort.incoming(&json!({"type":"task_open_drop","owner":r["owner"]}))
                            }
                            2 => abort.incoming(&json!({"type":"lock"})),
                            3 => return Ok(json!({"requested":true,"linked":false})),
                            _ => {}
                        }
                        if permit() {
                            calls.set(calls.get() + 1);
                        }
                        if case == 4 {
                            return Err("missing");
                        }
                        if case == 5 {
                            return Ok(json!({"requested":true,"linked":true}));
                        }
                        Ok(json!({"requested":true,"linked":false}))
                    },
                );
                assert_eq!(result.is_ok(), case == 6);
                assert_eq!(calls.get(), usize::from(case >= 4));
                assert!(no_action(i, s, &r, false));
                assert_eq!(s.scratch, "留在本机的草稿");
            }
            Ok(())
        })
    }
    #[test]
    fn another_bookmark_and_a_late_cancel_cannot_spend_the_current_review() -> Result<()> {
        fixture(|i, s, _| {
            let task = bookmark(s, "claude")?;
            let v = proposal(s, "claude", &task, false);
            let r = preview(i, s, &v, true)?;
            let (id, rev) = args(&task)?;
            s.store.mark_task(id, rev, "idle", 5)?;
            assert!(no_action(i, s, &r, true));
            let app = proposal(s, "claude", &Value::Null, false);
            let fresh = preview(i, s, &app, true)?;
            assert!(no_action(i, s, &r, true));
            i.abort
                .incoming(&json!({"type":"task_open_drop","owner":r["owner"]}));
            let signals = s.inventory.changes.clone();
            let check = i.commit_open(
                s,
                &fresh,
                true,
                || true,
                |_, permit| {
                    signals.announce();
                    assert!(!permit());
                    Ok(json!({"requested":true,"linked":false}))
                },
            );
            assert!(check.is_err());
            assert!(no_action(i, s, &fresh, true));
            Ok(())
        })
    }
}
