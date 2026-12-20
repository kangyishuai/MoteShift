//! Local approval, one foreground snapshot, and an optional single mark.
//! None of the remote strings are arguments to a task or window action.
mod entries;
use super::*;
use entries::{Catalog, Plan, Registration};
use moteshift::link::roster as wire;
use moteshift_core::agent::MarkPermit;
use std::sync::mpsc::{self, SyncSender};

const PICK: Duration = Duration::from_secs(90);
const REVIEW: Duration = Duration::from_secs(45);
const OFFER: Duration = Duration::from_secs(120);
const READ: Duration = Duration::from_secs(70);
const DISPLAY: Duration = Duration::from_secs(60);
const ENDED: &str = "待办查看已结束。没有切换控制目标";
pub(super) const UNCERTAIN: &str = "标注回执未知，请到另一台电脑核对，不会重试";

pub enum Notice {
    Fetch(Instant, SyncSender<wire::Summary>),
    Mark(Instant, usize, SyncSender<()>),
    Viewed(wire::View),
    End(Result<()>),
}

struct Bridge {
    gate: Switch,
    post: Notify,
}

impl Bridge {
    fn ask<T>(
        &self,
        until: Instant,
        build: impl FnOnce(Instant, SyncSender<T>) -> Notice,
    ) -> Result<T> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.gate.check()?;
        let limit = until
            .min(self.gate.expires())
            .min(Instant::now() + Duration::from_secs(3));
        transmit(Event::Roster(build(limit, tx)), &self.gate, &self.post);
        let reply = rx
            .recv_timeout(limit.saturating_duration_since(Instant::now()))
            .map_err(|_| CHANGED)?;
        self.gate.check()?;
        Ok(reply)
    }
}

impl wire::Publisher for Bridge {
    fn release(&mut self) -> Result<wire::Summary> {
        self.ask(self.gate.expires(), Notice::Fetch)
    }
    fn mark(&mut self, slot: usize, until: Instant) -> Result<()> {
        self.ask(until, |t, tx| Notice::Mark(t, slot, tx))
    }
}

fn publish(
    listener: Listener,
    remote: Ipv4Addr,
    pair: Pair,
    gate: Switch,
    post: Notify,
) -> Result<()> {
    let mut owner = Bridge {
        gate: gate.clone(),
        post,
    };
    loop {
        gate.check()?;
        if let Some(incoming) = listener.poll(&gate, Some(remote))? {
            drop(listener);
            return wire::publish(incoming, &pair, &gate, &mut owner);
        }
        std::thread::sleep(Duration::from_millis(60));
    }
}

struct Route {
    local: Ipv4Addr,
    remote: Ipv4Addr,
    name: String,
    fingerprint: String,
}
impl Route {
    fn view(&self) -> Value {
        json!({"local":self.local,"remote":self.remote,"name":self.name,"fingerprint":self.fingerprint})
    }
    fn matches(&self, pair: &Pair) -> bool {
        pair.peer().name() == self.name
            && pair
                .peer()
                .fingerprint()
                .is_ok_and(|v| v == self.fingerprint)
    }
}

enum Phase {
    Picking(Catalog),
    Review {
        approval: Value,
        plan: Option<Plan>,
    },
    Offering(Plan),
    Shared(Plan),
    Reading,
    Viewing {
        summary: wire::Summary,
        choice: wire::Choice,
        approval: Option<Value>,
    },
    Marking,
    Noted(Registration, wire::Row),
    Done,
}

pub(super) struct Roster {
    id: String,
    view: u64,
    route: Route,
    until: Instant,
    phase: Phase,
}

impl Roster {
    pub(super) fn deadline(&self) -> Instant {
        self.until
    }
    pub(super) fn marking(&self) -> bool {
        matches!(self.phase, Phase::Marking)
    }
    fn owns(&self, s: &Session) -> bool {
        self.view == s.view && self.until > Instant::now() && s.monitored && !s.private_context()
    }
    pub(super) fn state(&self) -> Value {
        let (mode, body) = match &self.phase {
            Phase::Picking(_) | Phase::Review { .. } => ("review", Value::Null),
            Phase::Offering(p) => ("offer", json!(p.summary)),
            Phase::Shared(p) => ("shared", json!(p.summary)),
            Phase::Reading => ("reading", Value::Null),
            Phase::Viewing { summary, .. } => ("view", json!(summary)),
            Phase::Marking => ("marking", Value::Null),
            Phase::Noted(_, row) => ("noted", json!(row)),
            Phase::Done => return Value::Null,
        };
        json!({"id":self.id,"mode":mode,"body":body,"remaining":self.until.saturating_duration_since(Instant::now()).as_millis() as u64})
    }
    fn approve(&mut self, plan: Option<Plan>) -> Result<Value> {
        let approval = json!({"id":self.id,"grant":token()?,"route":self.route.view(),
            "mode":if plan.is_some(){"offer"}else{"read"},"summary":plan.as_ref().map(|p|&p.summary)});
        self.until = self.until.min(Instant::now() + REVIEW);
        self.phase = Phase::Review {
            approval: approval.clone(),
            plan,
        };
        Ok(approval)
    }
    fn review(&mut self, s: &Session, r: &Value) -> Result<Value> {
        let Phase::Picking(catalog) = std::mem::replace(&mut self.phase, Phase::Done) else {
            return Err(CHANGED);
        };
        let plan = catalog.choose(r)?;
        plan.verify(s)?;
        self.approve(Some(plan))
    }
    fn mark_preview(&mut self, r: &Value) -> Result<Value> {
        let Phase::Viewing {
            summary, approval, ..
        } = &mut self.phase
        else {
            return Err(CHANGED);
        };
        let n = slot(r)?;
        let row = summary.rows.get(n).ok_or(CHANGED)?;
        if !summary.mark || approval.is_some() || r["row"] != json!(row) {
            return Err(CHANGED);
        }
        let preview =
            json!({"id":self.id,"grant":token()?,"route":self.route.view(),"slot":n,"row":row});
        *approval = Some(preview.clone());
        Ok(preview)
    }
    fn mark(&mut self, r: &Value, permit: &mut MarkPermit) -> Result<()> {
        confirm(r)?;
        let Phase::Viewing {
            choice,
            approval: Some(approval),
            ..
        } = std::mem::replace(&mut self.phase, Phase::Done)
        else {
            return Err(CHANGED);
        };
        if r["approval"] != approval {
            return Err(CHANGED);
        }
        if !permit.request(slot(&approval)?, |n| choice.select(n).is_ok()) {
            return Err(CHANGED);
        }
        self.phase = Phase::Marking;
        Ok(())
    }
    fn consume_review(&mut self, s: &Session, r: &Value) -> Result<Option<Plan>> {
        confirm(r)?;
        let Phase::Review { approval, plan } = std::mem::replace(&mut self.phase, Phase::Done)
        else {
            return Err(CHANGED);
        };
        if r["id"] != self.id || r["approval"] != approval {
            return Err(CHANGED);
        }
        if let Some(p) = &plan {
            p.verify(s)?;
        }
        if !self.owns(s) {
            return Err(CHANGED);
        }
        Ok(plan)
    }
    fn launch(
        &mut self,
        peer: &mut Peer,
        s: &Session,
        r: &Value,
        pair: Pair,
        post: Notify,
    ) -> Result<()> {
        let plan = self.consume_review(s, r)?;
        let (ip, remote) = (self.route.local, self.route.remote);
        link::validate_route(ip, remote)?;
        if !self.owns(s) || !self.route.matches(&pair) || !peer.current(s) {
            return Err(CHANGED);
        }
        peer.gate()?;
        let span = if plan.is_some() { OFFER } else { READ };
        let gate = peer.begin(s, ip, Some(remote), span, true);
        gate.check()?;
        self.until = gate.expires();
        let listener = if plan.is_some() {
            Some(Listener::secured(ip, &gate)?)
        } else {
            None
        };
        std::thread::Builder::new()
            .name("mote-task-view".into())
            .spawn(move || {
                let result = if let Some(listener) = listener {
                    publish(listener, remote, pair, gate.clone(), post.clone())
                } else {
                    wire::read(ip, remote, &pair, &gate, |view| {
                        transmit(Event::Roster(Notice::Viewed(view)), &gate, &post)
                    })
                };
                transmit(Event::Roster(Notice::End(result)), &gate, &post);
            })
            .map_err(|_| "无法开始临时待办查看")?;
        if let Some(plan) = plan {
            self.phase = Phase::Offering(plan);
            peer.status = "已开启一次待办分享。请保持前台，最多等待两分钟";
        } else {
            self.phase = Phase::Reading;
            peer.status = "正在核对对方的待办许可";
        }
        Ok(())
    }
}

fn slot(v: &Value) -> Result<usize> {
    v["slot"]
        .as_u64()
        .filter(|n| *n < 8)
        .map(|n| n as usize)
        .ok_or(CHANGED)
}

impl Peer {
    fn begin_roster(&mut self, s: &Session, r: &Value) -> Result<Value> {
        if self.deadline().is_some()
            || !self.checked
            || self.received.is_some()
            || self.sending
            || self.roster.is_some()
        {
            return Err("请先停止当前连接");
        }
        confirm(r)?;
        let pair = self.pair.as_ref().ok_or(CHANGED)?;
        let local = local(r)?;
        let remote = addr(r, "remote")?;
        link::validate_route(local, remote)?;
        let route = Route {
            local,
            remote,
            name: pair.peer().name().into(),
            fingerprint: pair.peer().fingerprint()?,
        };
        if r["fingerprint"] != route.fingerprint {
            return Err(CHANGED);
        }
        let mut session = Roster {
            id: token()?,
            view: s.view,
            route,
            until: Instant::now() + PICK,
            phase: Phase::Done,
        };
        let view = match r["mode"].as_str() {
            Some("offer") => {
                let catalog = Catalog::new(s)?;
                let view =
                    json!({"id":session.id,"items":catalog.local(),"route":session.route.view()});
                session.phase = Phase::Picking(catalog);
                view
            }
            Some("read") => session.approve(None)?,
            _ => return Err(CHANGED),
        };
        self.refresh_allowed(s, r)?;
        let gate = self.begin(s, local, Some(remote), PICK, true);
        gate.check()?;
        self.last_roster = Some(session.id.clone());
        self.roster = Some(session);
        self.status = "请在本机核对分享范围，尚未连接";
        Ok(view)
    }

    pub(super) fn roster_action(
        &mut self,
        kind: &str,
        s: &Session,
        r: &Value,
        post: Notify,
    ) -> Result<Value> {
        if !s.monitored {
            return Err("请先启用系统锁定保护");
        }
        if self.roster.as_ref().is_some_and(Roster::marking) {
            return Err(BUSY);
        }
        if kind == "peer_roster_begin" {
            return self.begin_roster(s, r);
        }
        let mut session = self.roster.take_if(|v| v.id == r["id"]).ok_or(CHANGED)?;
        let result = (|| {
            self.gate()?;
            if !session.owns(s) || !self.current(s) {
                return Err(CHANGED);
            }
            match kind {
                "peer_roster_preview" => session.review(s, r).map(Some),
                "peer_roster_start" => {
                    let pair = self.pair.clone().ok_or(CHANGED)?;
                    session.launch(self, s, r, pair, post)?;
                    Ok(None)
                }
                "peer_roster_propose" => session.mark_preview(r).map(Some),
                "peer_roster_mark" => {
                    session.mark(r, &mut self.mark)?;
                    self.status = "正在等待标注回执。请勿重复请求";
                    Ok(None)
                }
                "peer_roster_local" => {
                    confirm(r)?;
                    let Phase::Noted(entry, row) = &session.phase else {
                        return Err(CHANGED);
                    };
                    if r["row"] != json!(row) {
                        return Err(CHANGED);
                    }
                    entry.verify(s)?;
                    if !self.current(s) || !session.owns(s) {
                        return Err(CHANGED);
                    }
                    self.gate()?;
                    self.stop(false);
                    self.status = ENDED;
                    let key = entry.local_key();
                    session.phase = Phase::Done;
                    Ok(Some(key))
                }
                _ => Err(CHANGED),
            }
        })();
        if result.is_err() {
            self.stop(false);
            self.status = CHANGED;
        } else if !matches!(session.phase, Phase::Done) {
            self.roster = Some(session);
        }
        result.map(|v| v.unwrap_or_else(|| self.state()))
    }

    pub(super) fn roster_notice(&mut self, s: &Session, gate: &Switch, notice: Notice) {
        let Some(session) = &mut self.roster else {
            return;
        };
        if !session.owns(s) || gate.check().is_err() {
            self.stop(false);
            return;
        }
        let result = session.handle(s, gate, notice);
        match result {
            Ok(status) => {
                if let Phase::Viewing { summary, .. } = &session.phase {
                    self.mark = MarkPermit::view(summary.rows.len(), summary.mark);
                } else if matches!(session.phase, Phase::Done) {
                    if !self.mark.acknowledge() {
                        self.stop(false);
                        return;
                    }
                    self.stop(false);
                }
                self.status = status;
            }
            Err(status) => {
                self.stop(false);
                self.status = status;
            }
        }
    }
}

impl Roster {
    fn handle(&mut self, s: &Session, gate: &Switch, notice: Notice) -> Result<&'static str> {
        match notice {
            Notice::Fetch(limit, reply) => {
                let Phase::Offering(plan) = std::mem::replace(&mut self.phase, Phase::Done) else {
                    return Err(CHANGED);
                };
                plan.verify(s)?;
                gate.check()?;
                if Instant::now() >= limit.min(self.until) {
                    return Err(CHANGED);
                }
                reply.try_send(plan.summary.clone()).map_err(|_| CHANGED)?;
                self.until = self.until.min(Instant::now() + DISPLAY);
                self.phase = Phase::Shared(plan);
                Ok("已放行一次摘要。对方是否已看到，请在对方屏幕核对")
            }
            Notice::Mark(limit, n, reply) => {
                let Phase::Shared(plan) = std::mem::replace(&mut self.phase, Phase::Done) else {
                    return Err(CHANGED);
                };
                let (entry, row) = plan.pick(n, s)?;
                gate.check()?;
                if Instant::now() >= limit.min(self.until) {
                    return Err(CHANGED);
                }
                self.phase = Phase::Noted(entry, row);
                self.until = gate.expires().min(Instant::now() + REVIEW);
                // The hint is already local. A failed acknowledgement must
                // neither remove it nor authorize a replacement.
                let _ = reply.try_send(());
                Ok("收到一项标注。请你在本机决定是否查看")
            }
            Notice::Viewed(view) => {
                if !matches!(self.phase, Phase::Reading) || view.until <= Instant::now() {
                    return Err(CHANGED);
                }
                view.summary.validate()?;
                self.until = self.until.min(view.until);
                self.phase = Phase::Viewing {
                    summary: view.summary,
                    choice: view.choice,
                    approval: None,
                };
                Ok("已收到临时摘要。当前仍控制本机")
            }
            Notice::End(outcome) => match self.phase {
                Phase::Noted(..) => Ok("收到一项标注。没有打开助手"),
                Phase::Marking if outcome.is_ok() => {
                    self.phase = Phase::Done;
                    Ok("对方轻遥已收到标注。是否查看由对方决定")
                }
                Phase::Marking => Err(UNCERTAIN),
                Phase::Reading => Err("没有收到摘要，请核对双方版本、地址、配对和许可"),
                Phase::Offering(_) => Err("未分享摘要。请核对身份、授权和本机任务"),
                _ => Err(ENDED),
            },
        }
    }
}

#[cfg(test)]
mod tests;
