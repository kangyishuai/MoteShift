//! A take belongs to a specific editor revision until the user explicitly
//! splits a batch into individual drafts for re-review.
use super::*;
use moteshift_core::draft::{WriteResult, Writer};

const STALE: &str = "这段文字或原草稿已经变化，请重新核对";

impl Media {
    pub fn close_group(&mut self) {
        self.group = None;
        self.book.finish();
    }

    pub(super) fn identify(session: &Session, destination: u64) -> Target {
        // The only writable field is the in-process scratch editor. A view
        // change retires the old context independently of text equality.
        Target {
            machine: 1,
            app: 1,
            window: session.view,
            // A new logical scratch field for each return destination.
            field: destination,
            edit: session.edit,
            selection: session.edit,
            assistant: None,
            workflow: session.revision,
            privacy: session.revision,
        }
    }

    pub(super) fn index(&self, job: &str) -> Result<usize> {
        self.slots.iter().position(|s| s.job == job).ok_or(STALE)
    }

    fn recheck(&self, job: &str, session: &Session) -> Result<usize> {
        let i = self.index(job)?;
        let s = &self.slots[i];
        if s.adopted
            || s.revision != session.revision
            || self.capture.as_deref() == Some(job)
            || self.workers.contains_key(&(s.job.clone(), s.attempt))
        {
            return Err(STALE);
        }
        Ok(i)
    }

    /// Change the segment identity as well as the core ticket. OS events
    /// for a cancelled recording only carry the public request identity.
    pub(super) fn retake(
        &mut self,
        session: &Session,
        job: &str,
        hints: Vec<String>,
    ) -> Result<String> {
        let i = self.recheck(job, session)?;
        if self.slots[i].service.kind != "asr"
            || self.slots[i].service.is_realtime()
            || self.capture.is_some()
            || self.workers.len() >= 4
        {
            return Err(STALE);
        }
        let s = &mut self.slots[i];
        let id = format!("{:016x}", local_ref()?);
        let permit = self.gate.arm(self.entered, &id, &s.service.id);
        if permit.stopped() {
            return Err(STALE);
        }
        let previous = self.book.preview(s.ticket).is_some();
        s.ticket = self.book.rerecord(s.ticket).ok_or(STALE)?;
        s.job = id.clone();
        s.token.stop();
        s.token = permit;
        s.unsealed_remote = (session.preferences.microphone == "remote")
            .then(|| RemoteTake::new(session.inventory.stamp()));
        let wait = s.wait.take();
        s.prior = s
            .sample
            .take()
            .filter(|_| s.started.elapsed() < KEEP)
            .map(|sample| PriorSample {
                wait,
                sample,
                started: s.started,
                hints: std::mem::take(&mut s.hints),
                reason: s.failure,
            });
        s.hints = hints;
        s.attempt = 1;
        s.failure = None;
        s.started = Instant::now();
        s.timing = Default::default();
        s.sample = None;
        s.undo |= previous;
        s.replaced_text = previous;
        s.retaking = true;
        Ok(id)
    }

    pub(super) fn cancel_take(&mut self, job: &str) {
        let Ok(i) = self.index(job) else { return };
        if !self.slots[i].retaking {
            self.remove(job);
            return;
        }
        let s = &mut self.slots[i];
        s.token.stop();
        s.retaking = false;
        s.sample = None;
        s.unsealed_remote = None;
        s.job = format!("{}-restored", job);
        s.attempt = s.attempt.saturating_add(1);
        s.timing = Timing::default();
        let prior = s.prior.take();
        // A failed take can still have an older explicit text undo.
        // Cancelling a new recording must restore the immediate predecessor.
        if std::mem::take(&mut s.replaced_text)
            && let Some(ticket) = self.book.undo_take(s.ticket)
        {
            s.ticket = ticket;
            s.failure = None;
            s.undo = false;
        } else {
            self.book.fail(s.ticket);
            s.failure = Some("已取消重说，保留这一段的位置");
            if let Some(old) = prior
                && old.started.elapsed() < KEEP
            {
                s.sample = Some(old.sample);
                s.wait = old.wait;
                s.started = old.started;
                s.hints = old.hints;
                s.failure = old.reason;
                s.token = self.gate.arm(self.entered, &s.job, &s.service.id);
            }
        }
    }

    pub(super) fn revise(
        &mut self,
        session: &Session,
        r: &Value,
        job: &str,
        undo: bool,
    ) -> Result<()> {
        let i = self.recheck(job, session)?;
        let s = &mut self.slots[i];
        if r["before"] != json!(self.book.preview(s.ticket)) {
            return Err(STALE);
        }
        let next = format!("{:016x}", local_ref()?);
        if undo {
            s.ticket = self.book.undo_take(s.ticket).ok_or("没有上一版可恢复")?;
            s.undo = false;
        } else {
            let word = r["text"].as_str().ok_or(STALE)?;
            if word.trim().is_empty() || word.len() > 16384 || word.contains('\0') {
                return Err("请填写不超过 16 KiB 的有效文字");
            }
            s.undo |= self.book.preview(s.ticket).is_some();
            s.ticket = self.book.rerecord(s.ticket).ok_or(STALE)?;
            if !self.book.complete(s.ticket, word) {
                return Err(STALE);
            }
        }
        if !s.original.is_empty() {
            let current = self.book.preview(s.ticket).ok_or(STALE)?;
            s.changes = text::changes(&s.original, current);
        }
        s.token.stop();
        s.job = next;
        s.wait = None;
        s.failure = None;
        s.sample = None;
        s.retaking = false;
        Ok(())
    }

    fn group_ids(&self, name: &str) -> Vec<&str> {
        self.slots
            .iter()
            .filter(|s| s.group.as_deref() == Some(name))
            .map(|s| s.job.as_str())
            .collect()
    }

    pub(super) fn group_change(
        &mut self,
        session: &mut Session,
        r: &Value,
        adopt: bool,
    ) -> Result<()> {
        let id = r["group"].as_str().ok_or(STALE)?;
        let ids = self.group_ids(id);
        if self.capture.is_some()
            || r["confirmed"] != true
            || self.group.as_deref() == Some(id)
            || ids.is_empty()
            || r["jobs"] != json!(ids)
        {
            return Err(STALE);
        }
        let first = &self.slots[self.index(ids[0])?];
        let batch = first.ticket.batch();
        for s in self.slots.iter().filter(|s| s.group.as_deref() == Some(id)) {
            if s.ticket.batch() != batch || s.adopted {
                return Err(STALE);
            }
        }
        if !adopt {
            for s in &mut self.slots {
                if s.ticket.batch() == batch {
                    s.group = None;
                }
            }
            return Ok(());
        }
        if self.group.is_some() {
            return Err("请先结束当前批次，再采用之前的内容");
        }
        if r["before"] != session.scratch
            || r["edit"].as_str().and_then(|s| s.parse::<u64>().ok()) != Some(session.edit)
            || session.revision != session.store.settings()?.0
        {
            return Err(STALE);
        }
        let expected = self
            .book
            .ready(batch)
            .ok_or("本批有缺口或原目标已变化。请补齐，或拆分后逐段核对。")?;
        if r["words"] != json!(expected) {
            return Err(STALE);
        }
        let current = Self::identify(session, self.destination_number());
        let result = self
            .book
            .write(batch, Writer::Conditional, |target, words| {
                if target != current {
                    return WriteResult::Refused;
                }
                let mut text = session.scratch.clone();
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&words.join("\n"));
                if session.replace_draft(text, true).is_err() {
                    return WriteResult::Refused;
                }
                WriteResult::Applied
            });
        if result != WriteResult::Applied {
            return Err("原目标或字数限制已变化，请拆分后逐段核对");
        }
        for s in &mut self.slots {
            if s.ticket.batch() == batch {
                s.adopted = true;
            }
        }
        Ok(())
    }

    pub(super) fn draft_state(&self, session: &Session) -> Value {
        json!({"text":session.scratch,"edit":session.edit.to_string(),"undo":true,"state":self.state(),"restoredSelection":session.restored_selection()})
    }
}
