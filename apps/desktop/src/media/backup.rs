//! Machine-local, read-only previews followed by one explicit write. The
//! WebView can select groups but never supplies replacement settings.
use super::*;
use moteshift::config::RestorePlan;

const STALE: &str = "本次恢复已过期或内容已变化，请重新预览";
const BUSY: &str = "请先结束录音、操作或未处理的片段，再备份或恢复设置";
const REVIEW: Duration = Duration::from_secs(180);

fn reference() -> Result<String> {
    Ok(format!("{:016x}{:016x}", local_ref()?, local_ref()?))
}

struct Selection {
    id: String,
    view: u64,
    revision: u64,
    until: Instant,
    plan: RestorePlan,
}
impl Selection {
    fn current(&self, s: &Session) -> bool {
        self.view == s.view
            && self.revision == s.revision
            && Instant::now() < self.until
            && !s.private_context()
    }
}

struct Review {
    content: Selection,
    previous: Option<String>,
    permit: Arc<Permit>,
    approved: Option<Value>,
}

impl Review {
    fn source(&self) -> &'static str {
        if self.previous.is_some() {
            "previous"
        } else {
            "file"
        }
    }
    fn current(&self, s: &Session) -> bool {
        self.content.current(s) && !self.permit.stopped()
    }
    fn matches(&self, s: &Session, r: &Value) -> bool {
        self.current(s)
            && self.content.id == r["token"]
            && r["source"] == self.source()
            && r["revision"] == self.content.revision
    }
}
impl Drop for Review {
    fn drop(&mut self) {
        self.permit.stop();
    }
}

#[derive(Default)]
pub(super) struct Backups {
    selection: Option<Selection>,
    review: Option<Review>,
}

impl Backups {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.selection
            .as_ref()
            .map(|v| v.until)
            .into_iter()
            .chain(self.review.as_ref().map(|v| v.content.until))
            .min()
    }
    pub(super) fn expire(&mut self, s: &Session) {
        self.selection.take_if(|v| !v.current(s));
        self.review.take_if(|v| !v.current(s));
    }
    fn selected(&mut self, s: &Session, text: &str) -> Result<Value> {
        let plan = RestorePlan::read(&s.preferences, text)?;
        let id = reference()?;
        self.selection = Some(Selection {
            id: id.clone(),
            view: s.view,
            revision: s.revision,
            until: Instant::now() + Duration::from_secs(30),
            plan,
        });
        // The file chooser may have taken focus. Only a new request from
        // the foreground can turn this local selection into a preview.
        Ok(json!({"selection":id}))
    }
    fn preview(&mut self, s: &Session, r: &Value, gate: &Gate, epoch: u64) -> Result<Value> {
        self.expire(s);
        let previous;
        let mut content = match r["source"].as_str() {
            Some("previous") if r.get("selection").is_none() => {
                let raw = s.store.previous(s.revision)?;
                let plan = RestorePlan::read(&s.preferences, &raw)?;
                previous = Some(raw);
                Selection {
                    id: String::new(),
                    view: s.view,
                    revision: s.revision,
                    until: Instant::now(),
                    plan,
                }
            }
            Some("file") => {
                previous = None;
                self.selection
                    .take_if(|v| r["selection"] == v.id && v.current(s))
                    .ok_or(STALE)?
            }
            _ => return Err(STALE),
        };
        *self = Self::default();
        content.id = reference()?;
        content.until = Instant::now() + REVIEW;
        let review = Review {
            permit: gate.arm(epoch, &content.id, "@restore"),
            content,
            previous,
            approved: None,
        };
        if !review.current(s) {
            return Err(STALE);
        }
        let value = json!({"token":review.content.id,"revision":s.revision,"source":review.source(),
            "summary":review.content.plan.summary(),"remaining":180000});
        self.review = Some(review);
        Ok(value)
    }
    fn page(&self, s: &Session, r: &Value) -> Result<Value> {
        let v = self
            .review
            .as_ref()
            .filter(|v| v.matches(s, r))
            .ok_or(STALE)?;
        let page = r["page"]
            .as_u64()
            .and_then(|v| usize::try_from(v).ok())
            .ok_or(STALE)?;
        let data = v.content.plan.filtered_page(
            r["group"].as_str().ok_or(STALE)?,
            page,
            match r.get("query") {
                Some(q) => q.as_str().ok_or(STALE)?,
                None => "",
            },
        )?;
        if !v.current(s) {
            return Err(STALE);
        }
        Ok(json!({"token":v.content.id,"data":data}))
    }
    fn approve(&mut self, s: &Session, r: &Value) -> Result<Value> {
        let v = self
            .review
            .as_mut()
            .filter(|v| v.matches(s, r))
            .ok_or(STALE)?;
        v.approved = None;
        let groups = groups(&r["groups"])?;
        v.content.plan.selected(&s.preferences, &groups)?;
        if !v.current(s) {
            return Err(STALE);
        }
        let proof = json!({"token":v.content.id,"source":v.source(),"revision":s.revision,
            "groups":groups,"summary":v.content.plan.summary(),"receipt":reference()?});
        v.approved = Some(proof.clone());
        Ok(proof)
    }
}

fn groups(values: &Value) -> Result<Vec<String>> {
    values
        .as_array()
        .filter(|v| (1..=6).contains(&v.len()))
        .ok_or(STALE)?
        .iter()
        .map(|v| {
            v.as_str()
                .filter(|k| k.len() <= 16)
                .map(str::to_owned)
                .ok_or(STALE)
        })
        .collect()
}

impl Media {
    pub fn drop_restore(&mut self, r: &Value) {
        self.backups.selection.take_if(|v| v.id == r["token"]);
        self.backups.review.take_if(|v| v.content.id == r["token"]);
    }

    pub fn backup_request(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        let cmd = r["type"].as_str().ok_or(STALE)?;
        if !s.testing || matches!(cmd, "backup_export" | "restore_choose") {
            Self::require_front(s)?;
        }
        if s.private_context()
            || s.revision != r["revision"]
            || self.entered != self.gate.epoch()
            || s.store.settings()?.0 != s.revision
            || r.get("preferences").is_some()
            || r.get("text").is_some()
            || r.get("path").is_some()
        {
            return Err(STALE);
        }
        if !self.can_change_defaults() {
            return Err(BUSY);
        }
        match cmd {
            "backup_export" if r["confirmed"] == true => self.export_backup(s),
            "restore_choose" if r["choose"] == true => {
                self.backups = Backups::default();
                let raw = moteshift_platform::backup_document(None)?;
                let response: Value = serde_json::from_str(&raw).map_err(|_| "未能读取配置备份")?;
                if response.get("error").is_some() {
                    return Err("请选择不超过 256 KiB 的普通 UTF-8 JSON 文件");
                }
                if response["cancelled"] == true {
                    return Ok(json!({"cancelled":true}));
                }
                self.backups
                    .selected(s, response["text"].as_str().ok_or("未读取到有效配置")?)
            }
            "restore_preview" => self.backups.preview(s, r, &self.gate, self.entered),
            "restore_page" => self.backups.page(s, r),
            "restore_review" => self.backups.approve(s, r),
            "restore_apply" => self.apply_backup(s, r),
            _ => Err(STALE),
        }
    }

    fn export_backup(&self, s: &Session) -> Result<Value> {
        let token = reference()?;
        let permit = self.gate.arm(self.entered, &token, "@backup");
        let until = Instant::now() + REVIEW;
        let request = json!({"type":"export","name":"backup","text":s.preferences.backup()?});
        if permit.stopped() {
            return Err(STALE);
        }
        let raw = moteshift_platform::guarded_export(&request.to_string(), move || {
            !permit.stopped() && Instant::now() < until
        })?;
        let reply: Value = serde_json::from_str(&raw).map_err(|_| "请核对导出文件")?;
        if reply["cancelled"] == true {
            return Ok(json!({"cancelled":true}));
        }
        if reply["ok"] != true {
            return Err("没有确认保存成功，请核对目标文件");
        }
        Ok(json!({"ok":true}))
    }

    fn apply_backup(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        self.apply_with_readback(s, r, Session::snapshot)
    }
    fn apply_with_readback(
        &mut self,
        s: &mut Session,
        r: &Value,
        read: impl FnOnce(&mut Session) -> Result<Value>,
    ) -> Result<Value> {
        let review = self
            .backups
            .review
            .take_if(|v| {
                v.content.id == r["token"]
                    && v.approved
                        .as_ref()
                        .is_some_and(|p| p["receipt"] == r["proof"]["receipt"])
            })
            .ok_or(STALE)?;
        if !review.matches(s, r)
            || r["confirmed"] != true
            || review.approved.as_ref() != Some(&r["proof"])
        {
            return Err(STALE);
        }
        let groups = groups(&r["proof"]["groups"])?;
        let (revision, expected) = s.store.apply_restore(
            s.revision,
            &review.content.plan,
            &groups,
            review.previous.as_deref(),
            || !review.permit.stopped() && Instant::now() < review.content.until,
        )?;
        // A successful commit must go through the dispatcher's post-write
        // cleanup even if the journal or the snapshot cannot be read back.
        self.retire_defaults();
        s.cancel_correction();
        s.inventory.end();
        s.revision = revision;
        s.preferences = expected.clone();
        let snapshot = read(s);
        self.expire(s);
        if let Ok(data) = snapshot
            && s.revision == revision
            && expected == s.preferences
            && !s.private_context()
            && data["revision"] == revision
            && data["preferences"] == json!(expected)
        {
            return Ok(data);
        }
        Ok(json!({"committed":true,"reload":true,"savedVersion":revision.to_string()}))
    }
}

#[cfg(test)]
mod tests;
