//! One foreground draft in the reverse connection direction. The host holds
//! the exact reviewed range while waiting. Networking never reads the editor.
use super::*;
use crate::selection::Scope as TextRange;
use moteshift::link::pickup::{DraftOffer, collect_one};
use moteshift_core::draft::outbox::Outcome;
use std::sync::mpsc::{self, SyncSender};

pub(super) const TEXT: Grants = Grants {
    text: true,
    pages: false,
};
const PICK: Duration = Duration::from_secs(120);
const REVOKED: &str = "本次取件已失效，未交出草稿";
pub(super) const CHECK: &str = "收件结果未知，请在另一台电脑核对。不会自动重发。";

pub(super) struct Held {
    turn: u64,
    until: Instant,
    range: TextRange,
    stamp: u64,
    text: String,
    listening: bool,
}
#[derive(Default)]
pub(super) enum State {
    #[default]
    Off,
    Choosing,
    Waiting(Held),
    Released {
        turn: u64,
        until: Instant,
    },
    Collecting(Instant),
    Selected(Instant),
    Inbox,
}
impl State {
    pub(super) fn hold(
        turn: u64,
        until: Instant,
        range: TextRange,
        stamp: u64,
        text: String,
    ) -> Self {
        Self::Waiting(Held {
            turn,
            until,
            range,
            stamp,
            text,
            listening: false,
        })
    }
    pub(super) fn name(&self) -> Option<&'static str> {
        Some(match self {
            Self::Off => return None,
            Self::Choosing => "choose",
            Self::Waiting(h) if !h.listening => "opening",
            Self::Waiting(_) => "waiting",
            Self::Released { .. } => "delivering",
            Self::Collecting(_) => "collecting",
            Self::Selected(_) => "receiving",
            Self::Inbox => "inbox",
        })
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        match self {
            Self::Waiting(Held { until, .. })
            | Self::Released { until, .. }
            | Self::Collecting(until)
            | Self::Selected(until) => Some(*until),
            _ => None,
        }
    }
}

pub enum Notice {
    Opened(u64),
    Provide(u64, SyncSender<String>),
    Sent(u64, Result<Receipt>),
    Collected(Result<Receipt>),
}

impl Peer {
    pub(super) fn review_pickup(&self, r: &Value) -> Result<()> {
        let pair = self.pair.as_ref().ok_or(CHANGED)?;
        if !self.checked
            || self.pair_unconfirmed
            || self.gate.is_some()
            || self.sending
            || self.listing.is_some()
            || self.received.is_some()
            || r["fingerprint"] != pair.peer().fingerprint()?
            || r["name"] != pair.peer().name()
            || r["mine"] != pair.local().fingerprint()?
            || addr(r, "local")? == addr(r, "remote")?
            || [
                "windows",
                "pages",
                "text",
                "discover",
                "textOnly",
                "direction",
            ]
            .iter()
            .any(|k| r.get(*k).is_some())
        {
            return Err(CHANGED);
        }
        Ok(())
    }

    pub(super) fn pickup_start(
        &mut self,
        kind: &str,
        s: &Session,
        r: &Value,
        post: Notify,
    ) -> Result<()> {
        confirm(r)?;
        self.review_pickup(r)?;
        let start = r["pickupStart"].as_str().ok_or(CHANGED)?.to_owned();
        let ip = local(r)?;
        let remote = addr(r, "remote")?;
        link::validate_route(ip, remote)?;
        self.refresh_allowed(s, r)?;
        match kind {
            "peer_offer" => {
                let id = token()?;
                self.begin(s, ip, Some(remote), PICK, false).check()?;
                self.scope = Scope::Text;
                self.control = id;
                self.pickup = State::Choosing;
                self.status = "请核对要交给对方的一份文字。尚未开放取件。";
            }
            "peer_collect" => {
                let pair = self.pair.clone().ok_or(CHANGED)?;
                let gate = self.begin(s, ip, Some(remote), WINDOW, false);
                gate.check()?;
                self.receiver = Some(TEXT);
                self.pickup = State::Collecting(Instant::now() + Duration::from_secs(20));
                self.status = "正在主动核对对方的取件许可，本机不开放接收端口";
                std::thread::Builder::new()
                    .name("mote-pickup".into())
                    .spawn(move || {
                        let result = collect_one(ip, remote, &pair, &gate, |msg| {
                            transmit(Event::Inbound(msg), &gate, &post)
                        });
                        transmit(Event::Pickup(Notice::Collected(result)), &gate, &post);
                    })
                    .map_err(|_| "无法启动本次取件")?;
            }
            _ => return Err(CHANGED),
        }
        self.pickup_start_id = Some(start);
        Ok(())
    }

    pub(super) fn hold_for_pickup(
        &mut self,
        s: &Session,
        post: Notify,
        turn: u64,
        cmd: Command,
        range: TextRange,
        until: Instant,
    ) -> Result<()> {
        if !matches!(self.pickup, State::Choosing)
            || until <= Instant::now()
            || self.scope != Scope::Text
            || self.outbox.last() != Some((turn, Outcome::Sending))
        {
            return Err(CHANGED);
        }
        let Command::Draft { text } = cmd else {
            return Err(CHANGED);
        };
        let gate = self.gate()?.clone();
        let ip = self.local.ok_or(CHANGED)?;
        let remote = self.remote.ok_or(CHANGED)?;
        let pair = self.pair.clone().ok_or(CHANGED)?;
        self.pickup = State::hold(turn, until, range, s.inventory.stamp(), text);
        self.control.clear();
        self.sending = true;
        self.status = "正在准备这一份草稿，请等待本机就绪";
        std::thread::Builder::new()
            .name("mote-offer".into())
            .spawn(move || {
                let tell = |note| transmit(Event::Pickup(note), &gate, &post);
                let outcome = DraftOffer::bind(ip, remote, pair, &gate, until).and_then(|offer| {
                    tell(Notice::Opened(turn));
                    offer.send(|| {
                        let (tx, rx) = mpsc::sync_channel(1);
                        tell(Notice::Provide(turn, tx));
                        let left = until
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_millis(1250));
                        rx.recv_timeout(left).map_err(|_| REVOKED)
                    })
                });
                tell(Notice::Sent(turn, outcome));
            })
            .map_err(|_| "无法准备这份草稿")?;
        Ok(())
    }

    pub(super) fn stop_pickup(&mut self) {
        if let State::Waiting(held) = std::mem::take(&mut self.pickup) {
            self.outbox.settle(held.turn, Outcome::NotStarted);
            self.sending = false;
        }
    }

    pub(super) fn provide(
        &mut self,
        s: &Session,
        turn: u64,
        tx: SyncSender<String>,
        foreground: impl FnOnce() -> bool,
    ) -> Result<()> {
        if !matches!(&self.pickup,State::Waiting(h) if h.turn==turn) {
            return Err(CHANGED);
        }
        // A refused foreground check consumes this request just as surely
        // as a successful transfer. A later focus gain cannot revive it.
        let result = self.release_once(s, turn, tx, foreground);
        if result.is_err() {
            self.stop(false);
            self.status = REVOKED;
        }
        result
    }

    fn release_once(
        &mut self,
        s: &Session,
        turn: u64,
        tx: SyncSender<String>,
        foreground: impl FnOnce() -> bool,
    ) -> Result<()> {
        let State::Waiting(h) = &self.pickup else {
            return Err(CHANGED);
        };
        let gate = self.gate()?.clone();
        if h.turn != turn
            || !h.listening
            || self.outbox.last() != Some((turn, Outcome::Sending))
            || h.until <= Instant::now()
            || h.range.fragment(s)? != h.text
            || s.private_context()
            || s.preferences.boundary < Boundary::Lan
            || self.config != s.revision
            || s.store.settings()?.0 != self.config
            || !foreground()
        {
            return Err(REVOKED);
        }
        let live = self.cancel.0.lock().map_err(|_| REVOKED)?;
        if !live.holding
            || !live.route.as_ref().is_some_and(|v| v.same(&gate))
            || gate.check().is_err()
            || h.until <= Instant::now()
            || !s.inventory.unchanged(h.stamp)
        {
            return Err(REVOKED);
        }
        // The channel is local and never blocks. Keep the state transition
        // indivisible with respect to stop and editor ingress.
        let until = h.until;
        let State::Waiting(h) = &mut self.pickup else {
            return Err(REVOKED);
        };
        tx.try_send(std::mem::take(&mut h.text))
            .map_err(|_| REVOKED)?;
        self.pickup = State::Released { turn, until };
        self.status = "正在等对方收件确认，已经交出的内容无法收回";
        Ok(())
    }

    fn offer_result(&mut self, turn: u64, result: Result<Receipt>) {
        let note = match &self.pickup {
            State::Waiting(held) if held.turn == turn => {
                self.outbox.settle(turn, Outcome::NotStarted);
                match result {
                    Err(_) => "取件连接未完成，没有交出文字",
                    _ => "未交出文字，取件连接已结束",
                }
            }
            State::Released { turn: id, .. } if *id == turn => {
                if !self.finish_transfer(turn, result) {
                    return;
                }
                match result {
                    Ok(Receipt::Stored) => "这一份文字已放进对方收件区，取件已结束",
                    Ok(Receipt::Refused) | Err(link::DECLINED) => "对方拒绝了这份文字，取件已结束",
                    _ => CHECK,
                }
            }
            _ => return,
        };
        self.stop(false);
        self.status = note;
    }

    fn collected(&mut self, result: Result<Receipt>) {
        match self.pickup {
            State::Inbox if self.received.is_some() && self.gate().is_ok() => {
                self.status = if result == Ok(Receipt::Stored) {
                    "已收取这一份文字，尚未放入本机草稿"
                } else {
                    "已收到文字，但未确认对方收到回执。请勿重复收取。"
                };
            }
            State::Collecting(_) | State::Selected(_) | State::Inbox => {
                self.stop(false);
                self.status = result.err().unwrap_or("未核实收件结果，请在两端核对");
            }
            _ => {}
        }
    }
    pub(super) fn pickup_notice(&mut self, s: &Session, n: Notice) {
        match n {
            Notice::Opened(turn) => {
                if let State::Waiting(h) = &mut self.pickup
                    && h.turn == turn
                {
                    h.listening = true;
                    self.status = "正在等待。请在对方电脑上点「主动收取」。";
                }
            }
            Notice::Provide(turn, tx) => {
                let _ = self.provide(s, turn, tx, || active(s));
            }
            Notice::Sent(turn, result) => self.offer_result(turn, result),
            Notice::Collected(result) => self.collected(result),
        }
    }
}
