//! Only counts reach the regular inbox list. A foreground request may take
//! this short-lived set of labels once. There is no callback for an answer.
use super::*;
use moteshift::opencode;

const STALE: &str = "问题已失效，请重新查看原会话";

pub struct Sheet {
    identity: String,
    origin: Origin,
    source: models::Read,
    gate: Gate,
    pub(super) until: Instant,
    forms: opencode::Forms,
}
impl Sheet {
    pub(super) fn current(&self, s: &Session) -> bool {
        self.valid(s) && self.origin.current(s)
    }
    pub(super) fn valid(&self, s: &Session) -> bool {
        !s.private_context()
            && opencode::allowed(&s.preferences.private_apps)
            && self.origin.view == s.view
            && self.origin.config == s.revision
            && self.gate.valid()
            && Instant::now() < self.until
            && s.preferences.services.contains(&self.source.service)
    }
    pub(super) fn summary(&self, s: &Session, t: &Task) -> Option<Value> {
        if !self.valid(s)
            || t.id != self.origin.id
            || t.revision != self.origin.revision
            || t.entry.provider != "opencode"
        {
            return None;
        }
        let (count, omitted) = self.forms.counts();
        Some(
            json!({"identity":self.identity,"count":count,"omitted":omitted,
            "remaining":self.until.saturating_duration_since(Instant::now()).as_millis() as u64}),
        )
    }
    fn show(self, s: &Session, r: &Value) -> Result<Value> {
        let (id, rev) = args(r)?;
        let t = s.store.task(id, rev)?;
        if s.testing
            || !self.valid(s)
            || self.summary(s, &t).is_none()
            || r["config"] != s.revision
            || r["reference"] != t.entry.reference
            || s.store.settings()?.0 != s.revision
            || s.call(json!({"type":"foreground"}))?["active"] != true
            || !self.valid(s)
        {
            return Err(STALE);
        }
        Ok(
            json!({"identity":self.identity,"id":id,"revision":rev,"url":self.source.service.url,
            "content":self.forms,"remaining":self.until.saturating_duration_since(Instant::now()).as_millis() as u64}),
        )
    }
}
impl Inbox {
    pub(super) fn show_forms(&mut self, s: &Session, r: &Value) -> Result<Value> {
        self.forms
            .take_if(|v| v.identity == r["identity"])
            .ok_or(STALE)?
            .show(s, r)
    }
    pub(super) fn receive_forms(&mut self, result: Result<Box<Sheet>>) -> &'static str {
        let sheet = match result {
            Ok(sheet) => sheet,
            Err(e) => return e,
        };
        if Instant::now() >= sheet.until || !sheet.gate.valid() {
            return STALE;
        }
        match sheet.forms.counts() {
            (0, 0) => "本次没有待答问题。不会改变任务标记。",
            (0, _) => "这些问题需要在 OpenCode 中查看，没有发送任何答复。",
            _ => {
                self.forms = Some(sheet);
                "已读取可显示的选项，请重新打开原任务在本机查看。"
            }
        }
    }
    pub(super) fn begin_forms(
        &mut self,
        read: models::Read,
        session: &Session,
        task: Task,
        gate: Gate,
        dir: &Path,
        send: impl FnOnce(Completion) + Send + 'static,
    ) -> Result<()> {
        let secret = read.secret(session, &gate)?;
        if !gate.valid()
            || session.private_context()
            || session.call(json!({"type":"foreground"}))?["active"] != true
        {
            return Err(STALE);
        }
        let origin = Origin::new(&task, session.view, session.revision);
        let until = gate.deadline();
        let authority = gate.clone();
        let dir = dir.to_path_buf();
        std::thread::Builder::new()
            .name("opencode-questions".into())
            .spawn(move || {
                let result = (|| -> Result<_> {
                    let db = Store::open(&dir)?;
                    let forms = opencode::read_forms(
                        &db,
                        &task,
                        &read.service,
                        origin.config,
                        secret.as_ref().map(|v| v.as_str()),
                        &authority,
                    )?;
                    Ok(Box::new(Sheet {
                        identity: format!("{:016x}{:016x}", local_ref()?, local_ref()?),
                        origin,
                        source: read,
                        gate: authority,
                        until,
                        forms,
                    }))
                })();
                send(Completion::Forms(result));
            })
            .map_err(|_| "无法读取问题")?;
        self.running = Some(gate);
        Ok(())
    }
}
