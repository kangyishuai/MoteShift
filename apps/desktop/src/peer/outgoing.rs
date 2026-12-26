//! Bind the precise local editor range to the selected computer. The
//! only cross-machine command here is the existing text draft command.
use super::*;
use crate::selection::Scope as TextRange;
use moteshift_core::draft::outbox::Outcome;

const TTL: Duration = Duration::from_secs(45);
const NEEDS_CHECK: &str = "上次传送结果未知。请先在对方电脑核对收件区。";
const TOO_LONG: &str = "每次最多传送 16 KiB。可在语音草稿中选中需要的文字。";

pub(super) struct Pending {
    pub(super) token: String,
    pub(super) turn: u64,
    pub(super) text: String,
    pub(super) proof: Value,
    pub(super) generation: Switch,
    pub(super) expires: Instant,
}

struct Destination {
    peer: Value,
    grants: Grants,
    until: Instant,
}

impl Interlock {
    fn outbound<T>(
        &self,
        epoch: u64,
        gate: &Switch,
        action: impl FnOnce(&mut Live) -> Result<T>,
    ) -> Result<T> {
        let mut live = self.0.lock().map_err(|_| CHANGED)?;
        if live.epoch != epoch
            || epoch == u64::MAX
            || live.roster
            || !live.route.as_ref().is_some_and(|v| v.same(gate))
        {
            return Err(CHANGED);
        }
        gate.check()?;
        action(&mut live)
    }
    pub(super) fn drop_outgoing(&self, token: &str) {
        let mut live = self.0.lock().unwrap_or_else(|e| e.into_inner());
        live.outgoing.take_if(|id| id == token);
    }
}

impl Peer {
    pub(super) fn transfer_status(&self) -> Value {
        self.outbox.last().map_or(Value::Null, |(turn, outcome)| {
            let phase = match outcome {
                Outcome::Sending => "waiting",
                Outcome::Refused => "refused",
                Outcome::Stored => "inbox",
                Outcome::Unknown => "unknown",
                Outcome::NotStarted => "notStarted",
            };
            json!({"turn":turn.to_string(),"phase":phase,"here":self.same_receiving_route&&self.gate().is_ok()})
        })
    }

    fn destination(&self) -> Result<Destination> {
        if matches!(self.pickup, pickup::State::Choosing) {
            if self.scope != Scope::Text || self.selected.is_some() || self.channel.is_some() {
                return Err(CHANGED);
            }
            let mut peer = self.contact()?;
            peer["pickup"] = json!(true);
            return Ok(Destination {
                peer,
                grants: pickup::TEXT,
                until: self.gate()?.expires(),
            });
        }
        let target = self.selected.as_ref().ok_or(CHANGED)?;
        Ok(Destination {
            peer: self.contact()?,
            grants: target.grants(),
            until: target.expires().min(self.gate()?.expires()),
        })
    }

    fn exact_request(&self, s: &Session, r: &Value, d: &Destination) -> Result<(String, Value)> {
        if self.sending
            || self.control.is_empty()
            || self.receiver.is_some()
            || self.roster.is_some()
            || self.shared.is_some()
            || !self.scope.grants(d.grants).text
            || d.until <= Instant::now()
            || s.private_context()
            || self.config != s.revision
            || r["revision"] != s.revision
            || s.store.settings()?.0 != s.revision
            || !s.draft_origin(r)
            || s.preferences.boundary < Boundary::Lan
            || r["control"] != self.control
            || r["target"] != d.peer
            || matches!(self.pickup, pickup::State::Choosing) != (d.peer["pickup"] == true)
            || r["textOnly"] != (self.scope == Scope::Text)
            || !s.inventory.unchanged(s.inventory.stamp())
            || r["inventory"].as_str().and_then(|v| v.parse().ok()) != Some(s.inventory.stamp())
        {
            return Err(CHANGED);
        }
        let span = TextRange::local(s, &r["span"])?;
        let text = span.fragment(s)?;
        if text.len() > 16384 {
            return Err(TOO_LONG);
        }
        if text
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
        {
            return Err("文字包含不支持的控制字符");
        }
        let proof = json!({"target":d.peer,"control":self.control,"textOnly":self.scope==Scope::Text,
            "span":span.summary(),"editorView":r["editorView"],"bytes":text.len(),
            "previous":self.transfer_status()});
        Ok((text.to_owned(), proof))
    }

    pub(super) fn clear_outbound(&mut self) {
        if let Some(v) = self.pending.take() {
            self.cancel.drop_outgoing(&v.token);
            self.outbox.decline(v.turn);
        }
    }
    pub(crate) fn decline_draft(&mut self, r: &Value) {
        if self.pending.as_ref().is_some_and(|p| p.token == r["token"]) {
            self.clear_outbound();
        }
    }
    fn show_transfer(
        &mut self,
        s: &Session,
        r: &Value,
        d: &Destination,
        active: impl Fn() -> bool,
    ) -> Result<Value> {
        if r["type"] != "peer_preview" || r["review"] != true || !active() {
            return Err(CHANGED);
        }
        let generation = self.gate()?.clone();
        let began = Instant::now();
        let (text, proof) = self.exact_request(s, r, d)?;
        let expires = d.until.min(began + TTL);
        let token = token()?;
        if !active() || expires <= Instant::now() {
            return Err(CHANGED);
        }
        self.clear_outbound();
        let turn = self.cancel.outbound(self.entered, &generation, |live| {
            let turn = self.outbox.preview().ok_or(BUSY)?;
            live.outgoing = Some(token.clone());
            Ok(turn)
        })?;
        let result = json!({"token":token,"turn":turn.to_string(),"text":text,"proof":proof,
            "remaining":expires.saturating_duration_since(Instant::now()).as_millis() as u64});
        self.pending = Some(Pending {
            token,
            turn,
            text,
            proof,
            generation,
            expires,
        });
        Ok(result)
    }
    fn redeem_transfer(
        &mut self,
        s: &Session,
        r: &Value,
        d: &Destination,
        active: impl Fn() -> bool,
    ) -> Result<(u64, Command)> {
        let held = self.take_draft(r).ok_or(CHANGED)?;
        let result = (|| {
            if r["type"] != "peer_confirm"
                || r["confirmed"] != true
                || r["proof"] != held.proof
                || r["turn"].as_str().and_then(|v| v.parse().ok()) != Some(held.turn)
                || held.expires <= Instant::now()
                || !self.gate()?.same(&held.generation)
            {
                return Err(CHANGED);
            }
            let (text, proof) = self.exact_request(s, r, d)?;
            if proof != held.proof || text != held.text || r["reviewed"] != held.text || !active() {
                return Err(CHANGED);
            }
            self.cancel
                .outbound(self.entered, &held.generation, |live| {
                    if live.outgoing.take_if(|v| v == &held.token).is_none()
                        || held.expires <= Instant::now()
                        || !s.inventory.unchanged(s.inventory.stamp())
                    {
                        return Err(CHANGED);
                    }
                    if !self.outbox.submit(held.turn, r["checkedPrevious"] == true) {
                        return Err(NEEDS_CHECK);
                    }
                    live.holding = matches!(self.pickup, pickup::State::Choosing);
                    Ok((held.turn, Command::Draft { text }))
                })
        })();
        self.cancel.drop_outgoing(&held.token);
        self.outbox.decline(held.turn);
        result
    }
    pub(super) fn transfer(&mut self, s: &Session, r: &Value, post: Notify) -> Result<Value> {
        let d = self.destination()?;
        if r["type"] == "peer_preview" {
            return self.show_transfer(s, r, &d, || active(s));
        }
        let pickup = if matches!(self.pickup, pickup::State::Choosing) {
            let held = self
                .pending
                .as_ref()
                .filter(|v| r["token"] == v.token)
                .ok_or(CHANGED)?;
            Some((TextRange::local(s, &r["span"])?, held.expires))
        } else {
            None
        };
        let (turn, cmd) = self.redeem_transfer(s, r, &d, || active(s))?;
        self.same_receiving_route = true;
        let start = if let Some((range, until)) = pickup {
            self.hold_for_pickup(s, post, turn, cmd, range, until)
        } else {
            self.dispatch(cmd, post, Some(turn))
        };
        if let Err(e) = start {
            self.outbox.settle(turn, Outcome::NotStarted);
            self.stop(false);
            self.status = "未启动这次传送，请重新核对连接";
            return Err(e);
        }
        Ok(self.state())
    }
    pub(super) fn finish_transfer(&mut self, id: u64, receipt: Result<Receipt>) -> bool {
        let next = match receipt {
            Ok(Receipt::Stored) => Outcome::Stored,
            Ok(Receipt::Refused) | Err(link::DECLINED) => Outcome::Refused,
            _ => Outcome::Unknown,
        };
        self.outbox.settle(id, next)
    }
}

#[cfg(test)]
mod tests;
