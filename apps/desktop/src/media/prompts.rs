//! A template can only change a local draft, the ordered library, or an
//! independent copy of the W12 instruction. It cannot dispatch a command.
use super::*;
use moteshift::text::prompts;
use std::collections::BTreeMap;

const STALE: &str = "模板、变量、选区或配置已变化，请重新预览";
const AGE: Duration = Duration::from_secs(90);

enum Action {
    Draft(Option<Scope>),
    Library(Box<prompts::Plan>),
}
pub(super) struct Pending {
    token: String,
    view: u64,
    revision: u64,
    edit: u64,
    route: u64,
    permit: Arc<Permit>,
    until: Instant,
    proof: Value,
    action: Action,
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.permit.stop();
    }
}
impl Pending {
    fn valid(&self, s: &Session, route: u64) -> bool {
        self.view == s.view
            && self.revision == s.revision
            && self.edit == s.edit
            && route == self.route
            && !s.private_context()
            && !self.permit.stopped()
            && Instant::now() < self.until
    }
}
fn content(s: &Session, span: Option<&Scope>, body: &str) -> Result<String> {
    let result = if let Some(range) = span {
        range.replace(s, range.fragment(s)?, body)?
    } else if s.scratch.is_empty() {
        body.to_owned()
    } else {
        format!("{}\n{}", s.scratch, body)
    };
    if result.len() > 65536 {
        return Err("应用后草稿会超过 64 KiB，请缩短文字或选择替换范围");
    }
    if result == s.scratch {
        return Err("生成内容与原文相同，没有修改");
    }
    Ok(result)
}

fn prepare_draft(s: &Session, r: &Value) -> Result<(Value, Action)> {
    let position = r["index"]
        .as_u64()
        .and_then(|i| usize::try_from(i).ok())
        .ok_or(STALE)?;
    let prompt = s.preferences.prompts.get(position).ok_or(STALE)?;
    if json!(prompt) != r["original"] {
        return Err(STALE);
    }
    let fields = prompts::fields(&prompt.text)?;
    let vars = r["variables"]
        .as_object()
        .filter(|v| v.len() == fields.len())
        .ok_or(STALE)?;
    let replace = match r["mode"].as_str() {
        Some("append") => false,
        Some("replace" | "replace_all") => true,
        _ => return Err(STALE),
    };
    let use_range = vars
        .get("selection")
        .is_some_and(|v| v["from"] == "selection");
    let range = if replace || use_range {
        Some(Scope::read(s, &r["span"])?)
    } else {
        if r.get("span").is_some() {
            return Err(STALE);
        }
        None
    };
    if replace
        && (r["mode"] == "replace") != range.as_ref().and_then(Scope::selected_range).is_some()
    {
        return Err("替换选区与替换全文不能沿用同一份确认");
    }
    let mut origins = BTreeMap::new();
    let mut values = BTreeMap::new();
    for name in &fields {
        let field = vars
            .get(*name)
            .filter(|v| v.as_object().is_some_and(|o| o.len() == 2))
            .ok_or(STALE)?;
        let origin = field["from"].as_str().ok_or(STALE)?;
        let value = field["value"].as_str().ok_or(STALE)?;
        match (*name, origin) {
            (_, "manual") => {}
            ("text", "draft") if value == s.scratch.replace("\r\n", "\n").replace('\r', "\n") => {}
            ("project", "dictionary") if value == s.preferences.dictionary => {}
            ("selection", "selection")
                if range.as_ref().and_then(Scope::selected_range).is_some()
                    && r["span"]["text"] == value => {}
            _ => return Err(STALE),
        }
        origins.insert(*name, origin);
        values.insert((*name).to_owned(), value.to_owned());
    }
    let body = prompts::render(&prompt.text, &values)?;
    let target = if replace { range.clone() } else { None };
    let _ = content(s, target.as_ref(), &body)?;
    let previous = target.as_ref().map(|scope| scope.fragment(s)).transpose()?;
    let review = json!({"index":position,"original":prompt,"fields":fields,"origins":origins,
        "body":body,"mode":r["mode"],"span":range.as_ref().map(Scope::summary),"previous":previous});
    Ok((review, Action::Draft(range)))
}

impl Media {
    pub(super) fn prompt_deadline(&self) -> Option<Instant> {
        self.prompt.as_ref().map(|p| p.until)
    }
    pub(super) fn expire_prompt(&mut self, s: &Session) {
        let route = self.destination_number();
        self.prompt.take_if(|p| !p.valid(s, route));
    }
    pub fn drop_prompt(&mut self, r: &Value) {
        self.prompt.take_if(|p| p.token == r["token"]);
    }
    pub fn forget_prompt(&mut self) {
        self.prompt = None;
    }

    pub fn prompt_request(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        if s.private_context()
            || s.revision != r["revision"]
            || r["edit"].as_str().and_then(|v| v.parse::<u64>().ok()) != Some(s.edit)
            || self.gate.epoch() != self.entered
            || s.store.settings()?.0 != s.revision
            || r.get("preferences").is_some()
        {
            return Err(STALE);
        }
        if !s.testing {
            Self::require_front(s)?;
        }
        match r["type"].as_str() {
            Some("prompt_sample") => prompts::sample(r["source"].as_str().ok_or(STALE)?),
            Some("prompt_preview") => {
                self.prompt = None;
                let (proof, action) = match r["kind"].as_str() {
                    Some("draft") => prepare_draft(s, r)?,
                    Some("library") => {
                        let plan = prompts::plan(&s.preferences, &r["change"])?;
                        (plan.proof().clone(), Action::Library(Box::new(plan)))
                    }
                    _ => return Err(STALE),
                };
                let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
                let pending = Pending {
                    permit: self.gate.arm(self.entered, &token, "@prompt"),
                    token,
                    view: s.view,
                    revision: s.revision,
                    edit: s.edit,
                    route: self.destination_number(),
                    proof,
                    action,
                    until: Instant::now() + AGE,
                };
                if !pending.valid(s, self.destination_number()) {
                    return Err(STALE);
                }
                let reply = json!({"token":pending.token,"review":pending.proof,"revision":s.revision,"edit":s.edit.to_string(),
                    "kind":r["kind"],"remaining":90000});
                self.prompt = Some(pending);
                Ok(reply)
            }
            Some("prompt_apply" | "prompt_save") => self.apply_prompt(s, r),
            _ => Err(STALE),
        }
    }
    fn apply_prompt(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        let pending = self
            .prompt
            .take_if(|p| p.token == r["token"])
            .ok_or(STALE)?;
        let route = self.destination_number();
        if !pending.valid(s, route)
            || r["review"] != pending.proof
            || r["confirmed"] != true
            || r.get("variables").is_some()
            || r.get("change").is_some()
        {
            return Err(STALE);
        }
        match &pending.action {
            Action::Draft(original) if r["type"] == "prompt_apply" => {
                let observed = r.get("span").map(|v| Scope::read(s, v)).transpose()?;
                if &observed != original {
                    return Err(STALE);
                }
                let span = original
                    .as_ref()
                    .filter(|_| pending.proof["mode"] != "append");
                if self.has_input()
                    || self.editor_busy()
                    || self.capturing()
                    || self.speech_active()
                    || self.launch.is_some()
                    || self.history.is_some()
                {
                    return Err("请先结束输入、历史查看、录音或播放");
                }
                let body = pending.proof["body"].as_str().ok_or(STALE)?;
                let next = content(s, span, body)?;
                self.gate.commit_local(&pending.permit, || {
                    if !pending.valid(s, route) {
                        return Err(STALE);
                    }
                    s.replace_reviewed(next, span, body)
                })?;
                self.close_group();
                self.preview = None;
                let mut result = self.draft_state(s);
                result["promptReceipt"] = json!(pending.token);
                Ok(result)
            }
            Action::Library(plan) if r["type"] == "prompt_save" && r.get("span").is_none() => {
                if !self.can_change_defaults() {
                    return Err("请先核对未处理片段并结束其他操作，再保存提示词");
                }
                let (revision, expected) = s.store.save_prompts(s.revision, plan, || {
                    !pending.permit.stopped() && Instant::now() < pending.until
                })?;
                self.retire_defaults();
                s.cancel_correction();
                s.inventory.end();
                s.revision = revision;
                s.preferences = expected.clone();
                let fresh = s.snapshot();
                self.expire(s);
                if let Ok(mut data) = fresh
                    && s.revision == revision
                    && s.preferences == expected
                    && !s.private_context()
                {
                    data["promptReceipt"] = json!(pending.token);
                    return Ok(data);
                }
                Ok(json!({"committed":true,"reload":true,"savedVersion":revision.to_string()}))
            }
            _ => Err(STALE),
        }
    }
}

#[cfg(test)]
mod tests;
