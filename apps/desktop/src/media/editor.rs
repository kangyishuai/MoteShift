//! Single-use editor handoff. Only the explicitly reviewed fragment can
//! enter the worker's one-slot channel. An acknowledgement is a preview.
use super::*;
use moteshift::services::editor::{self, Location, Outcome};
use std::sync::mpsc;
use zeroize::Zeroizing;

const STALE: &str = "原选区、接收位置或授权已变化，请重新准备";
const IN_USE: &str = "请先结束听写、连续口述、双机或返回窗口，再核对编辑器";
const TIMEOUT: Duration = Duration::from_secs(90);

struct Delivery {
    location: Location,
    text: Zeroizing<String>,
}
enum Step {
    Choosing,
    Connecting,
    Reviewing(Location, mpsc::SyncSender<Delivery>),
    Sent,
}

struct Active {
    id: String,
    permit: Arc<Permit>,
    scope: Scope,
    route: u64,
    until: Instant,
    step: Step,
}

fn private(s: &Session) -> bool {
    s.private_context()
        || s.preferences.private_apps.iter().any(|name| {
            let value = name.trim().to_lowercase();
            let leaf = value.rsplit(['\\', '/']).next().unwrap_or("");
            matches!(
                leaf,
                "code"
                    | "code.exe"
                    | "code - insiders"
                    | "code - insiders.exe"
                    | "visual studio code"
                    | "visual studio code.app"
                    | "visual studio code - insiders"
                    | "com.microsoft.vscode"
                    | "com.microsoft.vscodeinsiders"
                    | "vscode"
                    | "vs code"
            )
        })
}
impl Active {
    fn valid(&self, s: &Session, route: u64) -> bool {
        !private(s)
            && s.monitored
            && self.route == route
            && !self.permit.stopped()
            && self.scope.fragment(s).is_ok()
            && Instant::now() < self.until
    }
    fn check(&self, s: &Session, r: &Value, route: u64) -> Result<()> {
        if !self.valid(s, route)
            || r["token"] != self.id
            || r["confirmed"] != true
            || Scope::read(s, &r["span"])? != self.scope
            || s.store.settings()?.0 != s.revision
        {
            return Err(STALE);
        }
        Ok(())
    }
}
#[derive(Default)]
pub(super) struct Transfer {
    active: Option<Active>,
    worker: Option<String>,
}
impl Transfer {
    pub(super) fn busy(&self) -> bool {
        self.active.is_some() || self.worker.is_some()
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.active.as_ref().map(|v| v.until)
    }
    pub(super) fn stop(&mut self) {
        if let Some(old) = self.active.take() {
            old.permit.stop();
        }
    }
    pub(super) fn expire(&mut self, s: &Session, route: u64) {
        if self.active.as_ref().is_some_and(|v| !v.valid(s, route)) {
            self.stop();
        }
    }
}

enum Status {
    Review(Location, Instant, mpsc::SyncSender<Delivery>),
    Done(Outcome),
}
pub struct EditorEvent {
    id: String,
    status: Status,
}

fn exchange(
    ticket: editor::Ticket,
    id: &str,
    permit: &Permit,
    until: Instant,
    post: &impl Fn(EditorEvent) -> bool,
) -> Outcome {
    let Ok(peer) = ticket.connect(permit, until) else {
        return Outcome::NotSent;
    };
    let (tx, rx) = mpsc::sync_channel(1);
    if !post(EditorEvent {
        id: id.into(),
        status: Status::Review(peer.location().clone(), peer.deadline(), tx),
    }) {
        return Outcome::NotSent;
    }
    loop {
        if peer.waiting().is_err() {
            return Outcome::NotSent;
        }
        match rx.recv_timeout(Duration::from_millis(60)) {
            Ok(Delivery { location, text }) => return peer.stage(&location, &text),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Outcome::NotSent,
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
}

impl Media {
    pub fn editor_busy(&self) -> bool {
        self.editor.busy()
    }
    pub fn editor_drop(&mut self, r: &Value) {
        if self
            .editor
            .active
            .as_ref()
            .is_some_and(|v| v.id == r["token"])
        {
            self.editor.stop();
        }
    }
    fn editor_begin(&mut self, s: &Session, r: &Value) -> Result<Value> {
        if self.editor.busy()
            || !self.can_offer_editor()
            || private(s)
            || !s.monitored
            || s.store.settings()?.0 != s.revision
        {
            return Err(IN_USE);
        }
        let scope = Scope::read(s, &r["span"])?;
        editor::validate_text(scope.fragment(s)?)?;
        let id = format!("editor-{:016x}{:016x}", local_ref()?, local_ref()?);
        let permit = self.gate.arm(self.entered, &id, "@editor");
        if permit.stopped() {
            return Err(STALE);
        }
        let response =
            json!({"token":id,"span":scope.summary(),"remaining":TIMEOUT.as_millis() as u64});
        self.editor.active = Some(Active {
            id,
            permit,
            scope,
            route: self.destination_number(),
            until: Instant::now() + TIMEOUT,
            step: Step::Choosing,
        });
        Ok(response)
    }
    fn can_offer_editor(&self) -> bool {
        !self.capturing()
            && !self.has_input()
            && !self.speech_active()
            && self.group.is_none()
            && !self.destination_active()
            && self.preview.is_none()
            && self.workers.is_empty()
    }
    pub fn editor_request(
        &mut self,
        s: &Session,
        r: &Value,
        post: impl Fn(EditorEvent) -> bool + Send + 'static,
    ) -> Result<Value> {
        Self::require_front(s)?;
        self.editor.expire(s, self.destination_number());
        if !self.can_offer_editor() {
            return Err(IN_USE);
        }
        match r["type"].as_str() {
            Some("editor_begin") => self.editor_begin(s, r),
            Some("editor_connect") => {
                let route = self.destination_number();
                let p = self.editor.active.as_mut().ok_or(STALE)?;
                p.check(s, r, route)?;
                if !matches!(p.step, Step::Choosing) || self.editor.worker.is_some() {
                    return Err(STALE);
                }
                let ticket = editor::ticket(r["code"].as_str().ok_or(STALE)?)?;
                let id = p.id.clone();
                let permit = p.permit.clone();
                let until = p.until;
                std::thread::Builder::new()
                    .name("moteshift-editor".into())
                    .spawn(move || {
                        let result = exchange(ticket, &id, &permit, until, &post);
                        post(EditorEvent {
                            id,
                            status: Status::Done(result),
                        });
                    })
                    .map_err(|_| "无法启动本机连接")?;
                self.editor.worker = Some(p.id.clone());
                p.step = Step::Connecting;
                Ok(Value::Null)
            }
            Some("editor_send") => self.editor_send(s, r),
            _ => Err(STALE),
        }
    }

    fn editor_send(&mut self, s: &Session, r: &Value) -> Result<Value> {
        let route = self.destination_number();
        let p = self
            .editor
            .active
            .as_mut()
            .filter(|v| v.id == r["token"])
            .ok_or(STALE)?;
        p.check(s, r, route)?;
        if !matches!(p.step, Step::Reviewing(..)) {
            return Err(STALE);
        }
        let Step::Reviewing(location, sender) = std::mem::replace(&mut p.step, Step::Sent) else {
            p.permit.stop();
            return Err(STALE);
        };
        if self.editor.worker.as_ref() != Some(&p.id)
            || r["checked"] != true
            || r["location"] != json!(location)
            || r["expected"].as_str() != Some(p.scope.fragment(s)?)
        {
            p.permit.stop();
            return Err(STALE);
        }
        let text = Zeroizing::new(p.scope.fragment(s)?.to_owned());
        editor::validate_text(&text)?;
        if !p.valid(s, route) {
            return Err(STALE);
        }
        sender
            .try_send(Delivery { location, text })
            .map_err(|_| STALE)?;
        Ok(Value::Null)
    }

    pub fn editor_event(&mut self, s: &Session, event: EditorEvent) -> Option<Value> {
        if self.editor.worker.as_deref() != Some(event.id.as_str()) {
            return None;
        }
        if matches!(event.status, Status::Done(_)) {
            self.editor.worker = None;
        }
        let route = self.destination_number();
        let p = self.editor.active.as_mut().filter(|v| v.id == event.id)?;
        if !p.valid(s, route) || s.store.settings().ok()?.0 != s.revision {
            self.editor.stop();
            return None;
        }
        match event.status {
            Status::Review(location, until, sender) => {
                p.until = p.until.min(until);
                if !matches!(p.step, Step::Connecting)
                    || !p.valid(s, route)
                    || Self::require_front(s).is_err()
                {
                    self.editor.stop();
                    return None;
                }
                let content = p.scope.fragment(s).ok()?;
                let response = json!({"type":"editorReview","token":p.id,"location":location,"body":content,
                   "span":p.scope.summary(),"remaining":p.until.saturating_duration_since(Instant::now()).as_millis() as u64});
                p.step = Step::Reviewing(location, sender);
                Some(response)
            }
            Status::Done(result) => {
                let state = match result {
                    Outcome::Staged if matches!(p.step, Step::Sent) => "staged",
                    Outcome::NotSent => "notSent",
                    _ => "unknown",
                };
                self.editor.stop();
                Some(json!({"type":"editorDone","token":event.id,"state":state}))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    const WORD: &str = "中间一段";
    fn begin(m: &mut Media, s: &mut Session) -> Result<Value> {
        s.monitored = true;
        s.replace_draft(format!("🌲前\n{WORD}{WORD}\n私密后文"), false)?;
        let span = json!({"edit":s.edit.to_string(),"revision":s.revision,"selected":true,"start":4,"end":8,"text":WORD});
        let first = m.editor_begin(s, &json!({"span":span}))?;
        assert!(!first.to_string().contains(WORD));
        Ok(
            json!({"token":first["token"],"span":span,"location":target(),"confirmed":true,"checked":true,"expected":WORD}),
        )
    }
    fn target() -> Location {
        Location {
            name: "mock.txt".into(),
            line: 8,
            column: 3,
            version: 23,
        }
    }
    fn reviewing(m: &mut Media) -> Result<mpsc::Receiver<Delivery>> {
        let (tx, rx) = mpsc::sync_channel(1);
        let guard = m.editor.active.as_mut().ok_or(STALE)?;
        guard.step = Step::Reviewing(target(), tx);
        m.editor.worker = Some(guard.id.clone());
        Ok(rx)
    }
    #[test]
    fn only_the_exact_selection_can_enter_the_worker_once() -> Result<()> {
        fixture(|m, s| {
            let r = begin(m, s)?;
            let rx = reviewing(m)?;
            m.editor_drop(&json!({"token":"old"}));
            let permit = m.editor.active.as_ref().ok_or(STALE)?.permit.clone();
            assert!(rx.try_recv().is_err());
            m.editor_send(s, &r)?;
            assert!(m.editor_send(s, &r).is_err() && !permit.stopped());
            let packet = rx.try_recv().map_err(|_| STALE)?;
            assert_eq!(packet.text.as_str(), WORD);
            assert_eq!(packet.location, target());
            assert!(rx.try_recv().is_err());
            let done = |id: String| EditorEvent {
                id,
                status: Status::Done(Outcome::Staged),
            };
            assert!(m.editor_event(s, done("stale".into())).is_none());
            let id = r["token"].as_str().ok_or(STALE)?.to_string();
            let ack = m.editor_event(s, done(id.clone())).ok_or(STALE)?;
            assert_eq!(ack["state"], "staged");
            assert!(m.editor_event(s, done(id)).is_none());
            assert!(!m.editor_busy() && permit.stopped());
            assert!(s.scratch.ends_with("私密后文"));
            Ok(())
        })
    }
    #[test]
    fn stale_or_mismatched_metadata_never_places_text_on_the_pipe() -> Result<()> {
        for case in 0..16 {
            fixture(|m, s| {
                let mut r = begin(m, s)?;
                let rx = reviewing(m)?;
                match case {
                    0 => r["expected"] = json!(s.scratch),
                    1 => r["checked"] = json!(false),
                    2 => r["confirmed"] = json!(false),
                    3 => r["location"]["column"] = json!(1),
                    4 => r["location"]["version"] = json!(24),
                    5 => r["location"]["name"] = json!("same.md"),
                    6 => {
                        r["span"]["start"] = json!(8);
                        r["span"]["end"] = json!(12);
                    }
                    7 => s.replace_draft(s.scratch.clone(), false)?,
                    8 => s.end_view(),
                    9 => s.locked = true,
                    10 => s.sensitive = true,
                    11 => s.preferences.private_apps.push("Code.exe".into()),
                    12 => m
                        .gate
                        .incoming(&json!({"type":"editor_drop","token":r["token"]})),
                    13 => m.editor.active.as_mut().ok_or(STALE)?.until = Instant::now(),
                    14 => s.monitored = false,
                    _ => {
                        s.store.save(s.revision, &s.preferences)?;
                    }
                }
                assert!(m.editor_send(s, &r).is_err(), "case {case}");
                assert!(rx.try_recv().is_err(), "case {case}");
                Ok(())
            })?;
        }
        Ok(())
    }
    #[test]
    fn cancellation_before_browser_dispatch_wins_and_old_commands_cannot_cancel_a_new_one()
    -> Result<()> {
        fixture(|m, s| {
            let first = begin(m, s)?;
            let old = json!({"type":"editor_drop","token":first["token"]});
            m.editor_drop(&old);
            let next = begin(m, s)?;
            let rx = reviewing(m)?;
            m.gate.incoming(&old);
            m.editor_drop(&old);
            let guard = m.editor.active.as_ref().ok_or(STALE)?;
            assert!(!guard.permit.stopped());
            let other = m.gate.clone();
            std::thread::spawn(move || other.incoming(&json!({"type":"private"})))
                .join()
                .map_err(|_| STALE)?;
            assert!(m.editor_send(s, &next).is_err() && rx.try_recv().is_err());
            assert!(m.editor_request(s, &next, |_| panic!("native")).is_err());
            Ok(())
        })
    }
}
