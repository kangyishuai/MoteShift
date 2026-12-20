//! Foreground history. Only snippets and opaque row references are sent
//! for browsing. Re-read and compare the live entry for every operation.
use super::*;
use moteshift::storage::{HistoryKey, SavedText};
use std::time::{SystemTime, UNIX_EPOCH};

const STALE: &str = "历史记录、当前草稿或本次许可已变化，请重新查看";
const OFF: &str = "历史记录已关闭。请先在隐私设置中选择保留期限";
const REVIEW: Duration = Duration::from_secs(120);
const PAGE: usize = 6;

fn time() -> Result<Duration> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "本机时钟不可用")
}
fn seconds() -> Result<u64> {
    Ok(time()?.as_secs())
}
fn nonce() -> Result<String> {
    Ok(format!("{:016x}{:016x}", local_ref()?, local_ref()?))
}
fn fold(text: &str) -> String {
    icu_normalizer::ComposingNormalizer::new_nfkc()
        .normalize(text)
        .to_lowercase()
}

struct Entry {
    key: HistoryKey,
    alias: String,
    visible: bool,
}

pub(super) struct Browser {
    token: String,
    permit: Arc<Permit>,
    revision: u64,
    view: u64,
    edit: u64,
    started: u64,
    expires: u64,
    until: Instant,
    recheck: Instant,
    entries: Vec<Entry>,
    filtered: bool,
    review: Option<Value>,
    save: Option<Scope>,
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.permit.stop();
    }
}

impl Browser {
    fn new(
        s: &Session,
        rows: &[SavedText],
        gate: &Gate,
        epoch: u64,
        now: Duration,
    ) -> Result<Self> {
        let token = nonce()?;
        let permit = gate.arm(epoch, &token, "@history");
        let expires = rows.iter().map(|r| r.expires).min().unwrap_or(u64::MAX);
        let lifetime = Duration::from_secs(expires).saturating_sub(now).min(REVIEW);
        let mut entries = Vec::with_capacity(rows.len());
        for row in rows {
            entries.push(Entry {
                key: row.key,
                alias: nonce()?,
                visible: false,
            });
        }
        let list = Self {
            token,
            permit,
            revision: s.revision,
            view: s.view,
            edit: s.edit,
            started: now.as_secs(),
            expires,
            until: Instant::now() + lifetime,
            recheck: Instant::now() + Duration::from_secs(1),
            entries,
            filtered: false,
            review: None,
            save: None,
        };
        if !list.valid(s) {
            return Err(STALE);
        }
        Ok(list)
    }
    fn live(&self) -> bool {
        !self.permit.stopped()
            && Instant::now() < self.until
            && time().is_ok_and(|n| (self.started..self.expires).contains(&n.as_secs()))
    }
    fn valid(&self, s: &Session) -> bool {
        self.live()
            && !s.private_context()
            && s.view == self.view
            && s.revision == self.revision
            && s.edit == self.edit
            && s.preferences.history_minutes > 0
    }
    fn stamp(&self) -> Value {
        let remaining = self
            .until
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        json!({"token":self.token,"remaining":remaining,"revision":self.revision,"edit":self.edit.to_string(),
            "started":self.started,"expires":(self.expires!=u64::MAX).then_some(self.expires)})
    }
    fn read(&self, s: &mut Session) -> Result<Vec<SavedText>> {
        let items = s.store.saved_texts(s.revision, seconds)?;
        if !self.valid(s)
            || !self
                .entries
                .iter()
                .map(|r| r.key)
                .eq(items.iter().map(|v| v.key))
        {
            return Err(STALE);
        }
        Ok(items)
    }
    fn show(&mut self, rows: &[SavedText], query: &str, page: usize) -> Result<Value> {
        if self.save.is_some() || query.len() > 480 || query.chars().any(char::is_control) {
            return Err(STALE);
        }
        self.review = None;
        let q = fold(query.trim());
        self.filtered = !q.is_empty();
        let first = page.checked_mul(PAGE).ok_or(STALE)?;
        let mut matched = 0;
        let mut items = Vec::new();
        for (entry, row) in self.entries.iter_mut().zip(rows) {
            entry.visible = false;
            if self.filtered && !fold(&row.text).contains(&q) {
                continue;
            }
            if matched >= first && items.len() < PAGE {
                let short = row.text.chars().take(80).collect::<String>();
                let body_match = self.filtered && !fold(&short).contains(&q);
                items.push(
                    json!({"id":entry.alias,"saved":row.saved,"expires":row.expires,
                    "sample":short,"bodyMatch":body_match,"characters":row.text.chars().count()}),
                );
                entry.visible = true;
            }
            matched += 1;
        }
        if !self.live() || page > 0 && items.is_empty() {
            return Err(STALE);
        }
        let mut result = self.stamp();
        result["list"] = json!({"page":page,"size":PAGE,"total":rows.len(),"matches":matched,"query":query,"items":items});
        Ok(result)
    }
    fn chosen<'a>(&self, rows: &'a [SavedText], alias: &Value) -> Result<&'a SavedText> {
        let index = self
            .entries
            .iter()
            .position(|v| v.visible && v.alias == *alias)
            .ok_or(STALE)?;
        rows.get(index)
            .filter(|v| v.key == self.entries[index].key)
            .ok_or(STALE)
    }
    fn record(&self, rows: &[SavedText], id: &Value) -> Result<Value> {
        let row = self.chosen(rows, id)?;
        Ok(json!({"id":id,"saved":row.saved,"expires":row.expires,"text":row.text}))
    }
    fn proof(&mut self, operation: &str, data: Value) -> Result<Value> {
        if !self.live() {
            return Err(STALE);
        }
        let proof =
            json!({"token":self.token,"receipt":nonce()?,"operation":operation,"data":data});
        self.review = Some(proof.clone());
        let mut reply = self.stamp();
        reply["proof"] = proof;
        Ok(reply)
    }
    fn browse(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        if self.save.is_some() || !self.valid(s) {
            return Err(STALE);
        }
        self.review = None;
        let rows = self.read(s)?;
        match r["type"].as_str() {
            Some("history_search") => self.show(
                &rows,
                r["query"].as_str().ok_or(STALE)?,
                r["page"]
                    .as_u64()
                    .and_then(|n| usize::try_from(n).ok())
                    .ok_or(STALE)?,
            ),
            Some("history_detail") => {
                let mut result = self.stamp();
                result["record"] = self.record(&rows, &r["id"])?;
                Ok(result)
            }
            Some("history_review") => match r["operation"].as_str() {
                Some("clear") if !self.filtered && !rows.is_empty() && r["count"] == rows.len() => {
                    self.proof("clear", json!({"count":rows.len()}))
                }
                Some(op @ ("append" | "copy" | "remove")) => {
                    let data = self.record(&rows, &r["id"])?;
                    if op == "append"
                        && s.scratch.len()
                            + usize::from(!s.scratch.is_empty())
                            + data["text"].as_str().ok_or(STALE)?.len()
                            > 65536
                    {
                        return Err("追加后草稿会超过 64 KiB，请先缩短草稿或单独复制记录");
                    }
                    if data != r["record"] {
                        return Err(STALE);
                    }
                    self.proof(op, data)
                }
                _ => Err(STALE),
            },
            _ => Err(STALE),
        }
    }
}

impl Media {
    pub(super) fn history_deadline(&self) -> Option<Instant> {
        self.history
            .as_ref()
            .map(|v| v.until.min(v.recheck))
            .into_iter()
            .chain(self.next_purge)
            .min()
    }
    pub fn validate_history(&mut self, s: &Session, r: &Value) -> Result<Value> {
        let page = self
            .history
            .as_mut()
            .filter(|v| {
                v.token == r["token"]
                    && v.revision == r["revision"]
                    && r["edit"].as_str().and_then(|k| k.parse::<u64>().ok()) == Some(v.edit)
            })
            .ok_or(STALE)?;
        page.recheck = Instant::now();
        let event = self.check_history(s).ok_or(STALE)?;
        if event["type"] != "historyChecked" {
            return Err(STALE);
        }
        Ok(event)
    }

    pub fn check_history(&mut self, s: &Session) -> Option<Value> {
        let page = self.history.as_mut()?;
        let now = Instant::now();
        if page.valid(s) {
            if now < page.recheck {
                return None;
            }
            page.recheck = now + Duration::from_secs(1);
            let rows = page
                .save
                .is_none()
                .then(|| page.entries.iter().map(|v| v.key).collect::<Vec<_>>());
            if s.store
                .history_current(page.revision, rows.as_deref())
                .is_ok_and(|v| v)
                && page.valid(s)
                && let Ok(observed) = time()
            {
                // A late message may not extend the display lease relative
                // to its receipt time. Do not include text in this notice.
                return Some(
                    json!({"type":"historyChecked","token":page.token,"observed":observed.as_millis() as u64}),
                );
            }
        }
        self.history
            .take()
            .map(|v| json!({"type":"historyEnded","token":v.token}))
    }

    pub fn sweep_history(&mut self, s: &Session) {
        let before = Instant::now();
        let next = time().and_then(|now| {
            let stamp = s.store.prune_history(seconds)?;
            Ok(stamp.map(|expiry| Duration::from_secs(expiry).saturating_sub(now)))
        });
        // A busy or damaged store must not spin the UI. Every access also
        // purges independently and requires a fresh policy check.
        self.next_purge = match next {
            Ok(Some(after)) => {
                Some(before + after.clamp(Duration::from_millis(1), Duration::from_secs(7 * 86400)))
            }
            Ok(None) => None,
            Err(_) => Some(before + Duration::from_secs(60)),
        };
    }
    pub(super) fn expire_history(&mut self, s: &Session) {
        self.history.take_if(|v| !v.valid(s));
        if self.next_purge.is_some_and(|v| Instant::now() >= v) {
            self.sweep_history(s);
        }
    }
    pub fn forget_history(&mut self) {
        self.history = None;
    }
    pub fn drop_history(&mut self, r: &Value) {
        self.history.take_if(|v| v.token == r["token"]);
    }
    pub fn history_request(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        if s.private_context()
            || r["revision"] != s.revision
            || r["edit"].as_str() != Some(&s.edit.to_string())
            || self.entered != self.gate.epoch()
            || s.store.settings()?.0 != s.revision
        {
            return Err(STALE);
        }
        if s.preferences.history_minutes == 0 {
            return Err(OFF);
        }
        if !s.testing {
            Self::require_front(s)?;
        }
        let kind = r["type"].as_str().ok_or(STALE)?;
        if kind == "history_apply" {
            let mut active = self
                .history
                .take_if(|v| {
                    v.token == r["token"]
                        && v.review
                            .as_ref()
                            .is_some_and(|p| p["receipt"] == r["proof"]["receipt"])
                })
                .ok_or(STALE)?;
            if !active.valid(s)
                || r["confirmed"] != true
                || active.review.as_ref() != Some(&r["proof"])
            {
                return Err(STALE);
            }
            let effect = self.execute_history(s, &mut active, &r["proof"])?;
            self.sweep_history(s);
            return Ok(effect);
        }
        let mut current = match kind {
            "history_open" | "history_save_review" => {
                self.history = None;
                let rows = if kind == "history_open" {
                    s.store.saved_texts(s.revision, seconds)?
                } else {
                    vec![]
                };
                let mut sheet = Browser::new(s, &rows, &self.gate, self.entered, time()?)?;
                let data = if kind == "history_open" {
                    sheet.show(&rows, "", 0)?
                } else {
                    let span = Scope::read(s, &r["span"])?;
                    let data = json!({"text":span.fragment(s)?,"span":span.summary(),"minutes":s.preferences.history_minutes});
                    sheet.save = Some(span);
                    sheet.proof("save", data)?
                };
                self.history = Some(sheet);
                data
            }
            "history_search" | "history_detail" | "history_review" => {
                let sheet = self
                    .history
                    .as_mut()
                    .filter(|v| v.token == r["token"])
                    .ok_or(STALE)?;
                sheet.browse(s, r)?
            }
            _ => return Err(STALE),
        };
        if !s.testing {
            Self::require_front(s)?;
        }
        let sheet = self.history.as_ref().ok_or(STALE)?;
        if s.store.settings()?.0 != s.revision || !sheet.valid(s) {
            return Err(STALE);
        }
        current["remaining"] = sheet.stamp()["remaining"].clone();
        Ok(current)
    }
    fn execute_history(
        &mut self,
        s: &mut Session,
        active: &mut Browser,
        proof: &Value,
    ) -> Result<Value> {
        let op = proof["operation"].as_str().ok_or(STALE)?;
        let data = &proof["data"];
        let ok = json!({"receipt":proof["receipt"],"operation":op});
        if op == "save" {
            let span = active.save.as_ref().ok_or(STALE)?;
            let text = span.fragment(s)?.to_owned();
            if data["text"] != text
                || !s
                    .store
                    .remember_if(s.revision, &text, false, seconds, || active.live())?
            {
                return Err(STALE);
            }
            return Ok(ok);
        }
        let rows = active.read(s)?;
        if op == "clear" {
            if data["count"] != rows.len() || active.filtered {
                return Err(STALE);
            }
            let keys = rows.iter().map(|v| v.key).collect::<Vec<_>>();
            s.store
                .delete_saved(s.revision, &keys, true, seconds, || active.live())?;
            return Ok(ok);
        }
        let row = active.chosen(&rows, &data["id"])?;
        if data["text"] != row.text || !active.valid(s) {
            return Err(STALE);
        }
        match op {
            "remove" => {
                s.store
                    .delete_saved(s.revision, &[row.key], false, seconds, || active.live())?;
            }
            "append" => {
                if self.capturing()
                    || self.has_input()
                    || self.editor_busy()
                    || self.speech_active()
                    || self.launch.is_some()
                {
                    return Err("请先结束当前输入或播放，再追加历史");
                }
                let draft = if s.scratch.is_empty() {
                    row.text.clone()
                } else {
                    format!("{}\n{}", s.scratch, row.text)
                };
                self.gate.commit_local(&active.permit, || {
                    if !active.valid(s) {
                        return Err(STALE);
                    }
                    s.replace_draft(draft, true)
                })?;
                self.close_group();
                self.preview = None;
                return Ok(
                    json!({"receipt":proof["receipt"],"operation":op,"draft":s.scratch,"edit":s.edit.to_string(),"undo":true}),
                );
            }
            "copy" => {
                if self.has_input() || self.editor_busy() {
                    return Err("请先结束临时输入或编辑器交付");
                }
                Self::require_front(s)?;
                let permit = active.permit.clone();
                let (until, started, expires) = (active.until, active.started, active.expires);
                let payload = json!({"type":"targetCopy","text":row.text}).to_string();
                let result = moteshift_platform::guarded(&payload, move || {
                    !permit.stopped()
                        && Instant::now() < until
                        && time().is_ok_and(|t| (started..expires).contains(&t.as_secs()))
                });
                if !result.is_ok_and(|v| {
                    serde_json::from_str::<Value>(&v).is_ok_and(|data| data["ok"] == true)
                }) {
                    return Err("没有确认复制成功，请检查剪贴板");
                }
            }
            _ => return Err(STALE),
        }
        Ok(ok)
    }
}

#[cfg(test)]
mod tests;
