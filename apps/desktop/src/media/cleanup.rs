//! A bounded local list, separate from the text editor, persistent history
//! and saved recognizer. Only explicitly reviewed, already adopted entries
//! can be retired together. A separately reviewed item may include a failed
//! sample. No network calls or automatic eviction.
use super::*;
const FULL: &str = "16 个片段位置已用完。请清理已采用片段，或移除不需要的片段。";
const BUSY: &str = "已有四段正在处理，请等其中一段完成";
const STALE: &str = "片段、草稿或当前许可已变化，请重新核对";
const CONCURRENCY: usize = 4;
const WINDOW: Duration = Duration::from_secs(45);

pub(super) struct Review {
    permit: Arc<Permit>,
    token: String,
    before: Value,
    only: Option<String>,
    tickets: Vec<Ticket>,
    until: Instant,
    generation: u64,
}

impl Media {
    fn active_count(&self) -> usize {
        self.workers.len() + usize::from(self.capture.is_some())
    }
    pub(super) fn work_room(&self) -> Result<()> {
        (self.active_count() < CONCURRENCY)
            .then_some(())
            .ok_or(BUSY)
    }
    pub(super) fn new_slot(&self, continuous: bool) -> Result<()> {
        if self.slots.len() >= MAX_SLOTS {
            return Err(FULL);
        }
        if continuous && self.group.is_some() && self.book.open_remaining() == Some(0) {
            return Err("本批已开始过 32 段，包含已移除的片段。请先结束本批。");
        }
        self.work_room()
    }
    pub(super) fn capacity(&self) -> Value {
        json!({"limit":MAX_SLOTS,"remaining":MAX_SLOTS.saturating_sub(self.slots.len()),
            "active":self.active_count(),"concurrency":CONCURRENCY,
            "batchLeft":self.group.as_ref().and_then(|_|self.book.open_remaining())})
    }
    fn list_stamp(&self, s: &Session) -> Value {
        let rows=self.slots.iter().map(|v|
            json!({"job":v.job,"attempt":v.attempt,"group":v.group,"adopted":v.adopted,
                "rememberable":v.verified_recognition(),"ready":self.book.preview(v.ticket).is_some(),"failed":v.failure.is_some()})
        ).collect::<Vec<_>>();
        json!({"rows":rows,"group":self.group,"destination":self.destination_number().to_string(),
            "editorView":s.view.to_string(),"revision":s.revision,"edit":s.edit.to_string()})
    }
    pub(super) fn cleanup_deadline(&self) -> Option<Instant> {
        self.cleanup.as_ref().map(|p| p.until)
    }
    pub(super) fn expire_cleanup(&mut self, s: &Session) {
        if self.cleanup.as_ref().is_some_and(|p| {
            p.until <= Instant::now()
                || p.permit.stopped()
                || !s.inventory.unchanged(p.generation)
                || s.private_context()
                || !s.draft_origin(&p.before)
                || p.before["revision"] != s.revision
                || p.before["edit"].as_str().and_then(|v| v.parse().ok()) != Some(s.edit)
        }) {
            self.retire_cleanup();
        }
    }
    pub(super) fn retire_cleanup(&mut self) {
        if let Some(menu) = self.cleanup.take() {
            menu.permit.stop();
        }
    }
    pub fn drop_cleanup(&mut self, r: &Value) {
        if self.cleanup.as_ref().is_some_and(|p| p.token == r["token"]) {
            self.retire_cleanup();
        }
    }
    fn check_cleanup(&self, s: &Session, r: &Value) -> Result<Vec<String>> {
        if s.private_context()
            || self.capture.is_some()
            || self.launch.is_some()
            || self.mics.is_some()
            || self.has_input()
            || self.editor_busy()
            || self.speech_active()
            || self.preview.is_some()
            || self.entered != self.gate.epoch()
            || s.store.settings()?.0 != s.revision
            || !s.inventory.unchanged(s.inventory.stamp())
            || r["inventory"].as_str().and_then(|v| v.parse().ok()) != Some(s.inventory.stamp())
            || r["list"] != self.list_stamp(s)
        {
            return Err(STALE);
        }
        let only = match &r["only"] {
            Value::Null => None,
            Value::String(job) if !job.is_empty() => Some(job.as_str()),
            _ => return Err(STALE),
        };
        let mut jobs = Vec::new();
        let mut seen = std::collections::BTreeSet::new();
        for slot in &self.slots {
            if !seen.insert(slot.job.as_str()) {
                return Err(STALE);
            }
            if only.map_or(!slot.adopted, |id| slot.job != id) {
                continue;
            }
            let ready = self.book.preview(slot.ticket).is_some();
            if slot.retaking
                || self.workers.contains_key(&(slot.job.clone(), slot.attempt))
                || (!ready && slot.failure.is_none())
                || (slot.adopted
                    && (!ready
                        || slot.sample.is_some()
                        || slot.prior.is_some()
                        || slot.failure.is_some()))
            {
                return Err(STALE);
            }
            jobs.push(slot.job.clone());
        }
        if jobs.is_empty() {
            return Err(if only.is_some() {
                STALE
            } else {
                "还没有已采用的片段"
            });
        }
        Ok(jobs)
    }
    fn review_cleanup(&mut self, s: &Session, r: &Value) -> Result<Value> {
        self.retire_cleanup();
        if r["type"] != "segments_review" || r["review"] != true {
            return Err(STALE);
        }
        let jobs = self.check_cleanup(s, r)?;
        let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let permit = self.gate.arm(self.entered, &token, "@segments");
        if permit.stopped() {
            return Err(STALE);
        }
        let before = self.list_stamp(s);
        let response = json!({"token":token,"only":r["only"],"jobs":jobs,"list":before,"remaining":WINDOW.as_millis() as u64});
        self.cleanup = Some(Review {
            permit,
            token,
            before,
            only: r["only"].as_str().map(str::to_owned),
            tickets: self.slots.iter().map(|v| v.ticket).collect(),
            until: Instant::now() + WINDOW,
            generation: s.inventory.stamp(),
        });
        Ok(response)
    }
    fn apply_cleanup(
        &mut self,
        s: &Session,
        r: &Value,
        front: impl FnOnce() -> bool,
    ) -> Result<Value> {
        let review = self
            .cleanup
            .take_if(|p| p.token == r["token"])
            .ok_or(STALE)?;
        if r["type"] != "segments_apply"
            || r["confirmed"] != true
            || r["only"] != json!(review.only)
            || r["list"] != review.before
            || review.permit.stopped()
            || review.until <= Instant::now()
            || !self.slots.iter().map(|v| v.ticket).eq(review.tickets)
        {
            return Err(STALE);
        }
        let jobs = self.check_cleanup(s, r)?;
        if r["jobs"] != json!(jobs) || !front() {
            return Err(STALE);
        }
        self.gate.clone().commit_local(&review.permit, || {
            if Instant::now() >= review.until || !s.inventory.unchanged(review.generation) {
                return Err(STALE);
            }
            // remove() keeps a gap in shared batches. The last member retires
            // the original batch rather than reassigning any ticket.
            for job in &jobs {
                self.remove(job);
            }
            Ok(())
        })?;
        if self.slots.is_empty() && self.workers.is_empty() {
            self.label = "片段列表已清空，可以继续听写".into();
        }
        Ok(json!({"token":review.token,"removed":jobs,"state":self.state()}))
    }

    pub fn cleanup_request(&mut self, s: &Session, r: &Value) -> Result<Value> {
        Self::require_front(s)?;
        match r["type"].as_str() {
            Some("segments_review") => self.review_cleanup(s, r),
            Some("segments_apply") => self.apply_cleanup(s, r, || Self::require_front(s).is_ok()),
            _ => Err(STALE),
        }
    }
}

#[cfg(test)]
mod tests;
