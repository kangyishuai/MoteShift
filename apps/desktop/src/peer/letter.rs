//! Local review of one already received text. Nothing in this module
//! opens a connection, sends a packet, or writes to a different application.
use super::*;

const AGE: Duration = Duration::from_secs(45);
const STALE: &str = "来稿、接收许可或本机草稿已经变化，请重新核对";
const LONG: &str = "追加后超过 64 KiB，请先处理本机草稿。来稿仍在收件区。";

pub(super) struct Choice {
    token: String,
    item: String,
    take: bool,
    view: u64,
    edit: u64,
    config: u64,
    source: Value,
    stamp: u64,
    generation: Switch,
    until: Instant,
}
impl Choice {
    pub(super) fn deadline(&self) -> Instant {
        self.until
    }
}

impl Interlock {
    fn reserve_letter(&self, epoch: u64, gate: &Switch, token: &str) -> Result<()> {
        let mut live = self.0.lock().map_err(|_| STALE)?;
        if live.roster
            || epoch != live.epoch
            || epoch == u64::MAX
            || !live.route.as_ref().is_some_and(|v| v.same(gate))
        {
            return Err(STALE);
        }
        gate.check()?;
        live.letter = Some(token.to_owned());
        Ok(())
    }
    pub(super) fn dismiss_letter(&self, token: &str) {
        let mut live = self.0.lock().unwrap_or_else(|e| e.into_inner());
        live.letter.take_if(|v| v == token);
    }
    fn consume_letter<T>(
        &self,
        epoch: u64,
        choice: &Choice,
        write: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        // Serialize the one in-memory mutation with stop/drop. No database,
        // platform calls, socket I/O or reply serialization within this lock.
        let mut live = self.0.lock().map_err(|_| STALE)?;
        if live.letter.take_if(|v| *v == choice.token).is_none()
            || live.roster
            || live.epoch != epoch
            || live.epoch == u64::MAX
            || !live
                .route
                .as_ref()
                .is_some_and(|v| v.same(&choice.generation))
            || choice.until <= Instant::now()
        {
            return Err(STALE);
        }
        choice.generation.check()?;
        write()
    }
}

fn merge(local: &str, incoming: &str) -> Result<String> {
    if incoming.trim().is_empty() || incoming.len() > 16384 || incoming.contains('\0') {
        return Err(STALE);
    }
    if local.len() + usize::from(!local.is_empty()) + incoming.len() > 65536 {
        return Err(LONG);
    }
    Ok(if local.is_empty() {
        incoming.to_owned()
    } else {
        format!("{local}\n{incoming}")
    })
}

impl Peer {
    pub(super) fn contact(&self) -> Result<Value> {
        let peer = self.pair.as_ref().ok_or(STALE)?.peer();
        Ok(
            json!({"name":peer.name(),"print":peer.fingerprint()?,"local":self.local.ok_or(STALE)?,
            "remote":self.remote.ok_or(STALE)?}),
        )
    }
    pub(super) fn forget_letter(&mut self) {
        if let Some(v) = self.letter.take() {
            self.cancel.dismiss_letter(&v.token);
        }
    }
    pub fn drop_letter(&mut self, r: &Value) {
        if self
            .letter
            .as_ref()
            .is_some_and(|v| v.token == r["approval"])
        {
            self.forget_letter();
        }
    }
    fn original<'a>(&'a self, s: &Session, r: &Value, source: &Value) -> Result<&'a Parcel> {
        let item = self.received.as_ref().ok_or(STALE)?;
        if !self.receiver.is_some_and(|v| v.text)
            || self.roster.is_some()
            || self.shared.is_some()
            || self.sending
            || s.private_context()
            || s.preferences.boundary < Boundary::Lan
            || !s.draft_origin(r)
            || s.revision != self.config
            || r["revision"] != self.config
            || s.store.settings()?.0 != s.revision
            || self.entered != self.cancel.epoch()
            || !s.inventory.unchanged(s.inventory.stamp())
            || r["inventory"].as_str().and_then(|v| v.parse().ok()) != Some(s.inventory.stamp())
            || r["edit"].as_str().and_then(|v| v.parse().ok()) != Some(s.edit)
            || r["source"] != *source
            || r["token"] != item.token
            || r["expected"] != item.text
        {
            return Err(STALE);
        }
        self.gate()?;
        Ok(item)
    }

    fn plan_letter(
        &mut self,
        s: &Session,
        r: &Value,
        source: Value,
        active: impl Fn() -> bool,
    ) -> Result<Value> {
        if r["type"] != "peer_letter_review" || r["review"] != true || !active() {
            return Err(STALE);
        }
        self.forget_letter();
        let item = self.original(s, r, &source)?;
        let take = r["take"].as_bool().ok_or(STALE)?;
        let after = if take {
            if r["before"] != s.scratch {
                return Err(STALE);
            }
            Some(merge(&s.scratch, &item.text)?)
        } else {
            None
        };
        let generation = self.gate()?.clone();
        let until = generation.expires().min(Instant::now() + AGE);
        let choice = Choice {
            token: token()?,
            item: item.token.clone(),
            take,
            view: s.view,
            edit: s.edit,
            config: s.revision,
            source,
            stamp: s.inventory.stamp(),
            generation,
            until,
        };
        let proof = json!({"approval":choice.token,"source":choice.source,"token":item.token,
            "text":item.text,"take":take,"after":after,"edit":r["edit"],
            "remaining":until.saturating_duration_since(Instant::now()).as_millis() as u64});
        if !active() || Instant::now() >= until {
            return Err(STALE);
        }
        self.cancel
            .reserve_letter(self.entered, &choice.generation, &choice.token)?;
        self.letter = Some(choice);
        Ok(proof)
    }

    fn settle_letter(
        &mut self,
        s: &mut Session,
        r: &Value,
        source: Value,
        active: impl Fn(&Session) -> bool,
    ) -> Result<Value> {
        let choice = self
            .letter
            .take_if(|p| p.token == r["approval"])
            .ok_or(STALE)?;
        let decision = (|| {
            let item = self.original(s, r, &source)?;
            let take = match r["type"].as_str() {
                Some("peer_adopt") => true,
                Some("peer_discard") => false,
                _ => return Err(STALE),
            };
            if choice.view != s.view
                || choice.edit != s.edit
                || choice.config != s.revision
                || choice.source != source
                || choice.take != take
                || r["take"] != take
                || item.token != choice.item
                || r["confirmed"] != true
                || !self.gate()?.same(&choice.generation)
                || !s.inventory.unchanged(choice.stamp)
            {
                return Err(STALE);
            }
            let after = if take {
                if r["before"] != s.scratch {
                    return Err(STALE);
                }
                Some(merge(&s.scratch, &item.text)?)
            } else {
                None
            };
            if s.store.settings()?.0 != s.revision || !active(s) {
                return Err(STALE);
            }
            self.cancel.consume_letter(self.entered, &choice, || {
                if !s.inventory.unchanged(choice.stamp) {
                    return Err(STALE);
                }
                if let Some(text) = after {
                    s.replace_draft(text, true)?;
                }
                self.received = None;
                self.status = if take {
                    "上次来稿已处理。撤回只改本机草稿，不恢复收件区。"
                } else {
                    "已丢弃来稿"
                };
                Ok(())
            })
        })();
        self.cancel.dismiss_letter(&choice.token);
        decision?;
        if matches!(self.pickup, pickup::State::Inbox) {
            let status = self.status;
            self.stop(false);
            self.status = status;
        }
        Ok(
            json!({"approval":choice.token,"token":choice.item,"take":choice.take,"peer":self.state()}),
        )
    }
    /// A normal "stop and discard this item" cannot discard a later
    /// arrival. Emergency, lock and focus loss always revoke the full route.
    fn stop_item(
        &mut self,
        s: &Session,
        r: &Value,
        source: &Value,
        front: impl FnOnce() -> bool,
    ) -> Result<Value> {
        let item = self.received.as_ref().ok_or(STALE)?;
        if r["type"] != "peer_stop_letter"
            || r["confirmed"] != true
            || r["token"] != item.token
            || r["expected"] != item.text
            || r["source"] != *source
            || !s.draft_origin(r)
            || r["revision"] != s.revision
            || self.config != s.revision
            || s.private_context()
            || !self.receiver.is_some_and(|g| g.text)
            || self.entered != self.cancel.epoch()
            || self.gate().is_err()
            || !front()
        {
            return Err(STALE);
        }
        self.stop(false);
        Ok(json!({"token":r["token"],"stopped":true,"peer":self.state()}))
    }
    pub fn stop_letter(&mut self, s: &Session, r: &Value) -> Result<Value> {
        if s.testing {
            return Err(STALE);
        }
        self.stop_item(s, r, &self.contact()?, || active(s))
    }

    pub fn letter_request(
        &mut self,
        s: &mut Session,
        r: &Value,
        live: impl Fn() -> bool,
    ) -> Result<Value> {
        if s.testing || !live() {
            return Err(STALE);
        }
        let source = self.contact()?;
        if r["type"] == "peer_letter_review" {
            return self.plan_letter(s, r, source, || live() && active(s));
        }
        self.settle_letter(s, r, source, |s| live() && active(s))
    }
}

#[cfg(test)]
mod tests;
