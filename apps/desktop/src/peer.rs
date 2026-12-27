//! Own the current connection generation on the foreground UI thread.
//! No network listener, discovery, key generation or vault access at boot.
mod letter;
mod outgoing;
mod pairing;
mod pickup;
mod record;
use outgoing::Pending;
mod roster;
use crate::session::Session;
use crate::targets as windows;
use moteshift::{
    config::Boundary,
    link::{
        self, Acknowledgement, Announcement, Candidate, Channel, Command, Direction, Grants,
        Identity, Incoming, Listener, Pair, Receipt, Receiver, Selection, Switch,
    },
    storage::{Result, local_ref},
};
use moteshift_core::peer::{Action, Confirmation};
use serde_json::{Value, json};
use std::{
    net::Ipv4Addr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use windows::{Inventory, WindowSet};

const CHANGED: &str = "目标或许可已变化，请重新核对";
const DISABLED: &str = "请先允许局域网处理，并保持轻遥在前台";
const BUSY: &str = "前一个动作还在等待回执";
const WINDOW: Duration = Duration::from_secs(900);

pub enum Event {
    Roster(roster::Notice),
    Pickup(pickup::Notice),
    Listening,
    Candidates(Vec<Ipv4Addr>),
    Offer(Ipv4Addr, Candidate),
    Error(&'static str),
    Closed(&'static str),
    Inbound(Incoming),
    Reserved,
    Outbound(Option<u64>, Result<Acknowledgement>),
}

pub struct Envelope(Switch, Event);
type Notify = Arc<dyn Fn(Envelope) + Send + Sync + 'static>;

type Review = moteshift_core::peer::Review<Value>;

// Preparation and redemption must recognize exactly the same commands.
fn reviewed_action(kind: &str) -> Option<Action> {
    Some(match kind {
        "peer_invite" => Action::Invite,
        "peer_pair" => Action::Pair,
        "peer_exchange" => Action::Exchange,
        "peer_trust" => Action::Trust,
        "peer_forget" => Action::Forget,
        "peer_receive" => Action::Receive,
        "peer_select" => Action::Select,
        "peer_offer" => Action::Offer,
        "peer_collect" => Action::Collect,
        "peer_page" => Action::Page,
        "peer_focus" => Action::Focus,
        _ => return None,
    })
}

// An expired token is never allowed to evict its successor.
fn take_page<T>(slot: &mut Option<(String, T)>, r: &Value) -> Result<T> {
    slot.take_if(|(token, _)| r["token"] == *token)
        .map(|(_, value)| value)
        .ok_or(CHANGED)
}

struct Parcel {
    token: String,
    text: String,
}

#[derive(Default)]
struct Live {
    epoch: u64,
    route: Option<Switch>,
    letter: Option<String>,
    outgoing: Option<String>,
    roster: bool,
    holding: bool,
}
/// Allows the platform ingress to invalidate an enrolled route before
/// slower UI events, discovery, review or transport receipts are dispatched.
#[derive(Clone, Default)]
pub struct Interlock(Arc<Mutex<Live>>);
impl Interlock {
    pub fn epoch(&self) -> u64 {
        self.0.lock().map_or(u64::MAX, |s| s.epoch)
    }
    pub fn revoke(&self) {
        let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
        s.epoch = s.epoch.saturating_add(1);
        s.letter = None;
        s.outgoing = None;
        if let Some(v) = s.route.take() {
            v.stop();
        }
    }
    pub fn revoke_roster(&self) {
        let mut s = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if s.roster || s.route.is_none() {
            s.epoch = s.epoch.saturating_add(1);
            if let Some(v) = s.route.take() {
                v.stop();
            }
        }
    }
    fn bind(&self, epoch: u64, gate: &Switch, roster: bool) {
        if let Ok(mut s) = self.0.lock()
            && s.epoch == epoch
            && epoch != u64::MAX
        {
            s.letter = None;
            s.outgoing = None;
            s.roster = roster;
            s.holding = false;
            s.route = Some(gate.clone());
        } else {
            gate.stop();
        }
    }
    pub fn editor_changed(&self) {
        let mut live = self.0.lock().unwrap_or_else(|p| p.into_inner());
        live.letter = None;
        live.outgoing = None;
        if live.holding
            && let Some(gate) = live.route.take()
        {
            gate.stop();
        }
    }
    pub fn incoming(&self, r: &Value) {
        if r["type"] == "peer_letter_drop"
            && let Some(id) = r["approval"].as_str()
        {
            self.dismiss_letter(id);
        }
        if matches!(
            r["type"].as_str(),
            Some(
                "draft"
                    | "save"
                    | "correct_apply"
                    | "voice_adopt"
                    | "voice_group_adopt"
                    | "undo_draft"
                    | "clear_draft"
                    | "rollback"
                    | "import_apply"
            )
        ) {
            self.editor_changed();
        }
        if r["type"] == "peer_decline"
            && let Some(token) = r["token"].as_str()
        {
            self.drop_outgoing(token);
        }
        if matches!(
            r["type"].as_str(),
            Some(
                "save"
                    | "rollback"
                    | "import_apply"
                    | "task_add"
                    | "task_remove"
                    | "task_mark"
                    | "task_confirm"
                    | "voice_start"
                    | "voice_retake"
            )
        ) {
            self.revoke_roster();
        }
        if matches!(
            r["type"].as_str(),
            Some("peer_stop" | "lock" | "private" | "emergency")
        ) {
            self.revoke();
        }
    }
}

// A selection narrows (and never broadens) the peer's advertised grants.
// The choice lasts for one local switch generation and is never persisted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Scope {
    #[default]
    Off,
    Text,
    Reviewed,
}
impl Scope {
    fn choose(r: &Value) -> Result<Self> {
        match r["textOnly"].as_bool() {
            Some(true) => Ok(Self::Text),
            Some(false) => Ok(Self::Reviewed),
            None => Err(CHANGED),
        }
    }
    fn grants(self, offered: Grants) -> Grants {
        Grants {
            text: self != Self::Off && offered.text,
            pages: self == Self::Reviewed && offered.pages,
        }
    }
    fn allows(self, cmd: &Command) -> bool {
        match cmd {
            Command::Select {} | Command::Draft { .. } => self != Self::Off,
            Command::Focus { .. } | Command::Page { .. } => self == Self::Reviewed,
        }
    }
}

#[derive(Default)]
pub struct Peer {
    observation: std::cell::Cell<u64>,
    letter: Option<letter::Choice>,
    pub cancel: Interlock,
    pub entered: u64,
    local: Option<Ipv4Addr>,
    remote: Option<Ipv4Addr>,
    checked: bool,
    pair_unconfirmed: bool,
    pair: Option<Pair>,
    record: Option<record::Record>,
    gate: Option<Switch>,
    config: u64,
    invitation: Option<Identity>,
    pair_start: Option<String>,
    // Local correlation only, never included in network messages or the vault.
    connection_start: Option<String>,
    pair_mode: Option<&'static str>,
    candidate: Option<Candidate>,
    nearby: Vec<Ipv4Addr>,
    receiver: Option<Grants>,
    listing: Option<Inventory>,
    shared: Option<WindowSet>,
    channel: Option<Channel>,
    selected: Option<Selection>,
    scope: Scope,
    control: String,
    pending: Option<Pending>,
    pickup: pickup::State,
    pickup_start_id: Option<String>,
    outbox: moteshift_core::draft::outbox::Outbox,
    same_receiving_route: bool,
    review: Option<Review>,
    received: Option<Parcel>,
    roster: Option<roster::Roster>,
    mark: moteshift_core::agent::MarkPermit,
    // Only the random, local generation survives cleanup. Delayed empty state
    // must not cover a later share while leaving its listener active.
    last_roster: Option<String>,
    page: Option<(String, Incoming)>,
    sending: bool,
    status: &'static str,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.stop(false);
    }
}

fn token() -> Result<String> {
    Ok(format!("{:016x}{:016x}", local_ref()?, local_ref()?))
}
fn addr(r: &Value, key: &str) -> Result<Ipv4Addr> {
    r[key]
        .as_str()
        .and_then(|s| s.parse().ok())
        .filter(|ip| link::private(*ip))
        .ok_or("请填写有效的内网 IPv4 地址")
}
fn local(r: &Value) -> Result<Ipv4Addr> {
    let ip = addr(r, "local")?;
    if !link::interfaces()?.contains(&ip) {
        return Err("网卡已变化，请重新选择");
    }
    Ok(ip)
}
fn confirm(r: &Value) -> Result<()> {
    if r["confirmed"] != true {
        return Err("请先核对本次操作");
    }
    Ok(())
}
fn active(s: &Session) -> bool {
    !s.testing
        && !s.private_context()
        && s.preferences.boundary >= Boundary::Lan
        && s.call(json!({"type":"foreground"}))
            .is_ok_and(|v| v["active"] == true)
}
fn transmit(event: Event, gate: &Switch, post: &Notify) {
    if gate.check().is_ok() {
        post(Envelope(gate.clone(), event));
    }
}
fn invitation(
    listener: Listener,
    ip: Ipv4Addr,
    card: link::Card,
    source: pairing::Invitation,
    gate: Switch,
    post: Notify,
) {
    let announce = if source.discover() && gate.check().is_ok() {
        match Announcement::start(ip, &gate) {
            Ok(v) => Some(v),
            Err(e) => {
                transmit(Event::Error(e), &gate, &post);
                None
            }
        }
    } else {
        None
    };
    while gate.check().is_ok() {
        if let Some(a) = &announce {
            let found = a.candidates();
            if !found.is_empty() {
                transmit(Event::Candidates(found), &gate, &post);
            }
        }
        let next = match source {
            pairing::Invitation::From(peer) => listener.poll_from(&gate, peer),
            pairing::Invitation::Open { .. } => listener.poll(&gate, None),
        };
        match next {
            Ok(Some(raw)) => match link::answer(raw, &card, &gate) {
                Ok((from, other)) => {
                    transmit(Event::Offer(from, other), &gate, &post);
                    break;
                }
                Err(e) if matches!(source, pairing::Invitation::From(_)) => {
                    transmit(Event::Closed(e), &gate, &post);
                    break;
                }
                Err(_) => {}
            },
            Err(e) => {
                transmit(Event::Closed(e), &gate, &post);
                break;
            }
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(75));
    }
}

fn receive(
    listener: Listener,
    remote: Ipv4Addr,
    pair: Pair,
    mut target: Receiver,
    gate: Switch,
    post: Notify,
) {
    while gate.check().is_ok() {
        match listener.poll(&gate, Some(remote)) {
            Ok(Some(raw)) => {
                let outcome = link::receive(raw, &pair, &gate, &mut target, |request| {
                    transmit(Event::Inbound(request), &gate, &post)
                });
                if outcome == Ok(Receipt::Reserved) {
                    // The reply was handed to the transport. Only now may the
                    // foreground controller consume the short reservation.
                    transmit(Event::Reserved, &gate, &post);
                    break;
                }
                if target.spent() {
                    transmit(
                        Event::Closed("本次切窗已结束，未确认执行。请重新选择。"),
                        &gate,
                        &post,
                    );
                    break;
                }
                if outcome.is_err() {
                    transmit(
                        Event::Error("未完成双向核验或没有收到完整回执"),
                        &gate,
                        &post,
                    );
                }
            }
            Err(e) => {
                transmit(Event::Closed(e), &gate, &post);
                break;
            }
            _ => {}
        }
        std::thread::sleep(Duration::from_millis(45));
    }
}

impl Peer {
    pub fn stop(&mut self, forget: bool) {
        self.forget_letter();
        self.stop_pickup();
        self.pickup_start_id = None;
        self.outbox.stop();
        self.same_receiving_route = false;
        if let Some(s) = self.gate.take() {
            s.stop();
        }
        self.roster = None;
        self.mark.retire();
        self.status = if self.mark.unconfirmed() {
            roster::UNCERTAIN
        } else if self.sending {
            "已停止后续动作。已交付的内容可能送达，请在另一端核对。"
        } else {
            "已停止双机操作"
        };
        self.review = None;
        self.channel = None;
        self.selected = None;
        self.scope = Scope::Off;
        self.sending = false;
        self.receiver = None;
        self.listing = None;
        self.shared = None;
        self.invitation = None;
        self.pair_start = None;
        self.connection_start = None;
        self.pair_mode = None;
        self.candidate = None;
        self.nearby.clear();
        self.clear_outbound();
        self.control.clear();
        self.page = None;
        self.received = None;
        if forget {
            self.record = None;
            self.pair = None;
            self.checked = false;
            self.remote = None;
            self.local = None;
        }
    }

    // A lost receipt is kept in memory. A close must not create what
    // looks like a fresh, unchecked first transfer on the next opening.
    pub fn can_retire(&self) -> bool {
        use moteshift_core::draft::outbox::Outcome;
        self.deadline().is_none()
            && !self.sending
            && !self.pair_unconfirmed
            && !self.mark.unconfirmed()
            && !matches!(
                self.outbox.last(),
                Some((_, Outcome::Sending | Outcome::Unknown))
            )
    }

    pub fn deadline(&self) -> Option<Instant> {
        [
            self.gate.as_ref().map(Switch::expires),
            self.roster.as_ref().map(roster::Roster::deadline),
            self.listing.as_ref().map(|v| v.until),
            self.shared.as_ref().and_then(WindowSet::deadline),
            self.selected.as_ref().map(Selection::expires),
            self.pending.as_ref().map(|p| p.expires),
            self.pickup.deadline(),
            self.letter.as_ref().map(letter::Choice::deadline),
            self.review.as_ref().map(|v| v.deadline),
        ]
        .into_iter()
        .flatten()
        .min()
    }
    pub fn expire(&mut self) -> bool {
        if self
            .pickup
            .deadline()
            .is_some_and(|t| t <= Instant::now() || self.gate().is_err())
        {
            let note = match self.pickup {
                pickup::State::Released { .. } => pickup::CHECK,
                pickup::State::Collecting(_) | pickup::State::Selected(_) => {
                    "取件已结束，未核实来稿。请到发送端核对。"
                }
                _ => "等待已停止，未交出文字",
            };
            self.stop(false);
            self.status = note;
            return true;
        }
        if self
            .letter
            .as_ref()
            .is_some_and(|c| c.deadline() <= Instant::now())
        {
            self.forget_letter();
        }
        if self
            .roster
            .as_ref()
            .is_some_and(|r| r.deadline() <= Instant::now() || self.gate().is_err())
        {
            let marking = self.roster.as_ref().is_some_and(roster::Roster::marking);
            self.stop(false);
            if !marking {
                self.status = "待办分享已过期，请重新确认";
            }
            return true;
        }
        if self
            .listing
            .as_ref()
            .is_some_and(|v| v.until <= Instant::now())
            || self
                .shared
                .as_ref()
                .and_then(WindowSet::deadline)
                .is_some_and(|t| t <= Instant::now())
        {
            self.stop(false);
            self.status = "一次切窗已过期，请重新选择";
            return true;
        }
        if Review::expire(&mut self.review, Instant::now()) {
            self.status = "确认已过期，请重新选择";
            return true;
        }
        if self.gate.as_ref().is_some_and(|g| g.check().is_err())
            || self
                .selected
                .as_ref()
                .is_some_and(|s| s.expires() <= Instant::now())
        {
            self.stop(false);
            self.status = "授权时间已到，双机控制已停止。已交付的内容请在另一端核对。";
            return true;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.expires <= Instant::now())
        {
            self.clear_outbound();
            self.status = "草稿确认过期，请重新核对";
            return true;
        }
        false
    }

    pub fn state(&self) -> Value {
        self.observation
            .set(self.observation.get().saturating_add(1));
        let offer = self.candidate.as_ref().map(Candidate::card);
        let mine = self.invitation.as_ref().map(Identity::public);
        let this = mine
            .as_ref()
            .or_else(|| self.pair.as_ref().map(Pair::local));
        let other = offer.or_else(|| self.pair.as_ref().map(Pair::peer));
        let describe = |c: &link::Card| json!({"name":c.name(),"print":c.fingerprint().ok()});
        let seconds = |until: Instant| until.saturating_duration_since(Instant::now()).as_secs();
        json!({"type":"peer","observation":self.observation.get().to_string(),"checked":self.checked,"paired":self.pair.is_some(),
            "local":self.local,"remote":self.remote,"offering":self.invitation.is_some(),
            "recordId":self.record_id(),"recordForm":self.record.as_ref().filter(|_|self.pair.is_some()).map(|r|&r.form),
            "pairUnconfirmed":self.pair_unconfirmed,"pairStart":self.pair_start,"pairMode":self.pair_mode,
            "mine":this.map(describe),"other":other.map(describe),"nearby":self.nearby,
            "connectionStart":self.connection_start,
            "candidate":offer.is_some(),"incoming":self.received.as_ref().filter(|_|self.gate().is_ok()).map(|p|json!({"token":p.token,"text":p.text})),
            "listing":self.listing.is_some(),"choices":self.selected.as_ref().filter(|_|self.scope==Scope::Reviewed).map(Selection::choices),"sharing":self.shared.as_ref().map(|v|&v.public),
            "pickup":self.pickup.name(),"pickupStart":self.pickup_start_id,
            "transfer":self.transfer_status(),"previewing":self.pending.is_some(),"reviewing":self.review.is_some(),"receiving":self.receiver,"selected":self.selected.as_ref().map(|choice|self.scope.grants(choice.grants())),
            "endedRoster":if self.roster.is_none(){self.last_roster.as_ref()}else{None},
            "roster":self.roster.as_ref().filter(|_|self.gate().is_ok()).map(roster::Roster::state),
            "textOnly":self.scope==Scope::Text,
            "control":self.control,"sending":self.sending,"status":self.status,
            "remaining":self.pickup.deadline().map(seconds).or_else(||self.roster.as_ref().map(|v|seconds(v.deadline()))).or_else(||self.selected.as_ref().map(|s|seconds(s.expires()))).or_else(||self.gate.as_ref().map(|g|seconds(g.expires())))})
    }

    fn gate(&self) -> Result<&Switch> {
        let sw = self.gate.as_ref().ok_or(CHANGED)?;
        sw.check()?;
        Ok(sw)
    }

    fn send(&mut self, op: Command, post: Notify) -> Result<()> {
        self.dispatch(op, post, None)
    }

    fn dispatch(&mut self, op: Command, post: Notify, turn: Option<u64>) -> Result<()> {
        if matches!(&op, Command::Draft { .. }) != turn.is_some() {
            return Err(CHANGED);
        }
        if !self.scope.allows(&op) {
            return Err(CHANGED);
        }
        if self.sending {
            return Err(BUSY);
        }
        let gate = self.gate()?.clone();
        let action =
            self.channel
                .as_ref()
                .ok_or(CHANGED)?
                .prepare(&gate, self.selected.as_ref(), op)?;
        self.control.clear();
        self.clear_outbound();
        std::thread::Builder::new()
            .name("mote-peer-send".into())
            .spawn(move || {
                let received = action.send();
                transmit(Event::Outbound(turn, received), &gate, &post);
            })
            .map_err(|_| "无法发送请求")?;
        self.sending = true;
        self.status = "正在核验身份，等待对方回执";
        Ok(())
    }

    fn begin(
        &mut self,
        s: &Session,
        ip: Ipv4Addr,
        remote: Option<Ipv4Addr>,
        span: Duration,
        roster: bool,
    ) -> Switch {
        self.stop(false);
        self.mark = Default::default();
        self.config = s.revision;
        self.local = Some(ip);
        self.remote = remote;
        let gate = Switch::window(span);
        self.cancel.bind(self.entered, &gate, roster);
        self.gate = Some(gate.clone());
        gate
    }

    fn begin_connection(
        &mut self,
        s: &Session,
        request: &Value,
        local: Ipv4Addr,
        remote: Ipv4Addr,
        span: Duration,
    ) -> Result<Switch> {
        let start = request["connectionStart"].as_str().ok_or(CHANGED)?;
        let gate = self.begin(s, local, Some(remote), span, false);
        gate.check()?;
        self.connection_start = Some(start.to_owned());
        Ok(gate)
    }

    fn current(&self, s: &Session) -> bool {
        self.config == s.revision
            && s.store.settings().is_ok_and(|(v, _)| v == self.config)
            && active(s)
    }

    // A full inbox may decline a second draft without discarding the first.
    // Loss of foreground or of this lease must instead retire both immediately.
    fn finish_inbound(&mut self, focused: bool, forget: bool) {
        if !focused || self.gate().is_err() {
            self.stop(forget);
        }
    }

    pub fn event(&mut self, s: &Session, Envelope(gate, event): Envelope) -> Option<Value> {
        if !self.gate.as_ref().is_some_and(|g| g.same(&gate)) {
            return None;
        }
        if self.expire() || !self.current(s) {
            self.stop(s.private_context());
            return Some(self.state());
        }
        match event {
            Event::Roster(notice) => self.roster_notice(s, &gate, notice),
            Event::Pickup(notice) => self.pickup_notice(s, notice),
            Event::Listening => {
                if self.invitation.is_none() || self.candidate.is_some() || !self.sending {
                    return None;
                }
                self.sending = false;
                self.status = if self.remote.is_some() {
                    "只等待指定的电脑。请在另一端选择「主动配对」。"
                } else {
                    "等待对方连接。请在两分钟内完成配对。"
                };
            }
            Event::Candidates(list) => {
                if self.invitation.is_none() || self.candidate.is_some() || self.remote.is_some() {
                    return None;
                }
                let n = self.nearby.len();
                for ip in list {
                    if self.nearby.len() < 12 && !self.nearby.contains(&ip) {
                        self.nearby.push(ip);
                    }
                }
                if self.nearby.len() == n {
                    return None;
                }
            }
            Event::Offer(ip, card) => {
                if !self.expects_offer(ip) {
                    return None;
                }
                self.sending = false;
                self.remote = Some(ip);
                self.candidate = Some(card);
                self.status = "请当面对照两台电脑的指纹";
            }
            Event::Inbound(request) => {
                self.receiver?;
                if request.direction().is_some() {
                    let id = token().ok()?;
                    self.page = Some((id.clone(), request));
                    return Some(json!({"type":"peerStep","token":id}));
                }
                let until = Instant::now() + request.remaining();
                let next_id = token().ok();
                let mut focused = true;
                request.apply_if(
                    &gate,
                    || {
                        focused = active(s);
                        focused
                    },
                    |c| match c {
                        Command::Focus { ticket } => self
                            .shared
                            .as_mut()
                            .is_some_and(|list| list.reserve(ticket, until)),
                        Command::Select {} if let pickup::State::Collecting(until)=self.pickup && Instant::now()<until => {
                            self.pickup = pickup::State::Selected(until);
                            self.status = "已核对对方，正在收取这一份草稿";
                            true
                        }
                        Command::Select {} if matches!(self.pickup, pickup::State::Off) => {
                            self.status = "对方已连接，可在允许范围内操作";
                            true
                        }
                        Command::Draft { text }
                            if self.received.is_none()
                                && self.receiver.is_some_and(|g| g.text)
                                && (matches!(self.pickup,pickup::State::Off) ||
                                    matches!(self.pickup,pickup::State::Selected(until) if Instant::now()<until)) =>
                        {
                            let Some(id) = next_id else {
                                return false;
                            };
                            self.received = Some(Parcel { token: id, text });
                            if matches!(self.pickup, pickup::State::Selected(_)) {
                                self.pickup = pickup::State::Inbox;
                            }
                            self.status = "收到一份文字，尚未写入草稿";
                            true
                        }
                        _ => false,
                    },
                );
                self.finish_inbound(focused, s.private_context());
            }
            Event::Reserved => {
                let set = self.shared.take()?;
                let ok = set.activate(s, &gate);
                self.stop(false);
                self.status = if ok {
                    "已向系统请求切换指定窗口。一次授权已结束。"
                } else {
                    "窗口或授权已改变，未确认切换。请回到本机核对。"
                };
            }
            Event::Outbound(turn, result) => {
                if !self.sending {
                    return None;
                }
                if let Some(turn) = turn {
                    if !self
                        .finish_transfer(turn, result.as_ref().map(|v| v.receipt).map_err(|e| *e))
                    {
                        return None;
                    }
                } else if matches!(
                    self.outbox.last(),
                    Some((_, moteshift_core::draft::outbox::Outcome::Sending))
                ) {
                    return None;
                }
                self.sending = false;
                match result {
                    Ok(ack) => {
                        if self.scope == Scope::Off
                            || (self.scope == Scope::Text && !ack.selected.grants().text)
                        {
                            self.stop(false);
                            self.status = "本次仅传草稿，对方没有开放文字接收，已断开。";
                            return Some(self.state());
                        }
                        let Ok(next) = token() else {
                            self.stop(false);
                            return Some(self.state());
                        };
                        self.selected = Some(ack.selected);
                        self.control = next;
                        self.status = match ack.receipt {
                            Receipt::Ready => "已确认这台电脑，可以开始操作",
                            Receipt::Stored => "文字已放进对方的轻遥收件区",
                            Receipt::Moved => "对方已接收翻页请求",
                            Receipt::Reserved => {
                                self.stop(false);
                                "对方已受理一次切窗请求。请在对方屏幕核对，控制已回本机。"
                            }
                            Receipt::Refused => "对方拒绝了请求",
                        };
                    }
                    Err(e) => {
                        self.stop(false);
                        self.status = e;
                    }
                }
            }
            Event::Error(e) => {
                if self.shared.is_some() {
                    self.stop(false);
                }
                self.status = e;
            }
            Event::Closed(e) => {
                self.stop(false);
                self.status = e;
            }
        }
        Some(self.state())
    }

    fn load(&mut self, s: &Session) -> Result<()> {
        if self.gate.is_some() {
            return Err("请先停止当前连接");
        }
        self.refresh_record(
            || s.call(json!({"type":"vaultGet","slot":Pair::slot()})),
            || {
                !s.private_context()
                    && s.store.settings().is_ok_and(|(rev, _)| rev == s.revision)
                    && s.call(json!({"type":"foreground"}))
                        .is_ok_and(|v| v["active"] == true)
            },
        )
    }

    fn refresh_record(
        &mut self,
        read: impl FnOnce() -> Result<Value>,
        eligible: impl FnOnce() -> bool,
    ) -> Result<()> {
        let previous = self.record.take();
        let route = (self.local.take(), self.remote.take());
        self.pair = None;
        self.review = None;
        self.checked = false;
        self.status = "尚未确认本机已有的配对，请重新检查";
        let result = read().and_then(|item| self.restore_pair(item));
        // Decoding can fail after a real value was returned. Even the
        // damaged-record removal path needs the same foreground recheck.
        if !eligible() || self.entered != self.cancel.epoch() {
            self.stop(true);
            return Err(CHANGED);
        }
        result?;
        if let (Some(old), Some(new)) = (previous, self.record.as_mut())
            && old.same_as(new)
        {
            new.form = old.form;
            (self.local, self.remote) = route;
        }
        Ok(())
    }

    fn set_pair(&mut self, s: &Session, r: &Value, deadline: Instant) -> Result<()> {
        confirm(r)?;
        let fingerprint = r["fingerprint"].as_str().ok_or(CHANGED)?;
        self.trust_proof(r)?;
        if !self.current(s) || self.pair.is_some() || !self.checked {
            return Err(CHANGED);
        }
        let gate = self.gate()?.clone();
        let card = self.candidate.take().ok_or(CHANGED)?;
        let approved = card.approve(self.invitation.as_ref().ok_or(CHANGED)?, &gate, fingerprint);
        let saved = approved.and_then(|pair| pair.seal_for_vault().map(|data| (pair, data)));
        // Stop advertising before any credential manager prompt. A failed
        // confirmation cannot leave an invitation open for a second try.
        let allowed = self.current(s)
            && self
                .cancel
                .commit_pairing(self.entered, &gate, deadline, Instant::now);
        self.stop(false);
        if !allowed {
            return Err(CHANGED);
        }
        let (agreed, saved) = saved?;
        self.change_record(
            record::Change::Save(&saved),
            deadline,
            |request| s.call(request),
            || s.store.settings().is_ok_and(|(rev, _)| rev == s.revision) && active(s),
        )?;
        self.pair = Some(agreed);
        self.status = "本机已保存配对，对方也需确认。接收权限默认关闭。";
        Ok(())
    }

    fn refresh_allowed(&self, s: &Session, r: &Value) -> Result<()> {
        if r["revision"].as_u64() != Some(s.revision)
            || s.store.settings()?.0 != s.revision
            || !active(s)
        {
            return Err(DISABLED);
        }
        Ok(())
    }

    fn page_direction(&self, r: &Value) -> Result<Direction> {
        let selected = self.selected.as_ref().ok_or(CHANGED)?;
        self.gate()?;
        self.checked_direction(
            r,
            selected.grants(),
            selected.expires(),
            &self.pair.as_ref().ok_or(CHANGED)?.peer().fingerprint()?,
        )
    }

    fn checked_direction(
        &self,
        r: &Value,
        grants: Grants,
        expires: Instant,
        fingerprint: &str,
    ) -> Result<Direction> {
        if !self.scope.grants(grants).pages
            || self.sending
            || self.pending.is_some()
            || self.control.is_empty()
            || r["control"] != self.control
            || Instant::now() >= expires
            || fingerprint.is_empty()
            || r["fingerprint"] != fingerprint
        {
            return Err(CHANGED);
        }
        serde_json::from_value::<Direction>(r["direction"].clone()).map_err(|_| CHANGED)
    }

    // A late list dismissal must not retire the current text receiver.
    fn dismiss_window_review(&mut self, list: &Value) {
        self.review.take_if(|review| {
            review.action == Action::Receive
                && list.is_string()
                && review.parameters["list"] == *list
                && review.parameters["windows"].is_array()
        });
    }

    fn take_draft(&mut self, r: &Value) -> Option<Pending> {
        self.pending.take_if(|p| p.token == r["token"])
    }

    fn authorize(&mut self, action: &str, r: &Value, revision: u64) -> Result<Value> {
        let kind = reviewed_action(action).ok_or(CHANGED)?;
        let proof = Confirmation {
            action: kind,
            token: r["grant"].as_str().ok_or(CHANGED)?,
            entered: self.entered,
            current: self.cancel.epoch(),
            now: Instant::now(),
            revision,
            confirmed: r["confirmed"] == true,
        };
        let (marker, mut restored) = Review::consume(&mut self.review, proof).ok_or(CHANGED)?;
        // A consumed token correlates the UI with a local event only.
        match kind {
            Action::Invite | Action::Pair | Action::Exchange => {
                restored["pairStart"] = json!(marker)
            }
            Action::Receive | Action::Select => restored["connectionStart"] = json!(marker),
            Action::Offer | Action::Collect => restored["pickupStart"] = json!(marker),
            Action::Page | Action::Focus | Action::Trust | Action::Forget => {}
        }
        restored["confirmed"] = json!(true);
        restored["revision"] = json!(revision);
        Ok(restored)
    }

    pub fn handle(
        &mut self,
        s: &mut Session,
        r: &Value,
        post: Notify,
        recording: bool,
    ) -> Result<Option<Value>> {
        let before = self.gate.is_some();
        let ans = self.process(s, r, post, recording);
        // An early refusal (busy, revoked, private) can precede authorize.
        // Consume that exact review, never another sheet or its connection.
        if ans.is_err()
            && r["type"].as_str().and_then(reviewed_action).is_some()
            && let Some(id) = r["grant"].as_str()
        {
            Review::dismiss(&mut self.review, id);
        }
        if ans.is_err() && !before && self.gate.is_some() {
            self.stop(false);
            self.status = "连接未开启，请检查所选地址和端口后重试";
        }
        ans
    }

    fn process(
        &mut self,
        s: &mut Session,
        r: &Value,
        post: Notify,
        recording: bool,
    ) -> Result<Option<Value>> {
        let kind = r["type"].as_str().unwrap_or("");
        if matches!(kind, "peer_record" | "peer_prepare")
            && (!self.idle_for_record() || self.review.is_some())
        {
            return Err(BUSY);
        }
        // A delayed removal must not enter the generic cleanup path and
        // cancel a newer connection or list. Only an idle pair can be removed.
        if (kind == "peer_forget" || (kind == "peer_review" && r["action"] == "peer_forget"))
            && !self.idle_for_removal()
        {
            return Err("请先处理来稿并停止当前双机操作");
        }
        if self.roster.is_some()
            && !kind.starts_with("peer_roster_")
            && !matches!(
                kind,
                "peer_state"
                    | "peer_stop"
                    | "snapshot"
                    | "device"
                    | "key_profile"
                    | "shortcut_state"
                    | "apps"
                    | "voice_state"
                    | "task_list"
                    | "task_hints"
                    | "task_abort"
                    | "task_watch_end"
                    | "task_watch_stop"
                    | "task_watch_cancel"
            )
        {
            if kind.starts_with("peer_") {
                return Err("请先结束待办查看");
            }
            self.stop(false);
        }
        if (self.shared.is_some() || self.listing.is_some())
            && !matches!(
                kind,
                "peer_state"
                    | "peer_stop"
                    | "peer_review"
                    | "peer_receive"
                    | "peer_cancel_review"
                    | "peer_windows"
                    | "peer_release_windows"
                    | "snapshot"
                    | "device"
                    | "key_profile"
                    | "shortcut_state"
                    | "voice_state"
            )
        {
            self.stop(false);
            self.status = "本机操作已变化，已取消切窗许可";
        }
        if self.received.is_some()
            && matches!(
                kind,
                "save"
                    | "rollback"
                    | "import_apply"
                    | "task_probe"
                    | "task_confirm"
                    | "voice_start"
                    | "voice_retake"
            )
        {
            let revoke = kind == "save"
                && (r["preferences"]["boundary"] == "local"
                    || r["preferences"]["private_apps"] != json!(s.preferences.private_apps));
            if !revoke {
                return Err("有未处理的来稿。请在双机互联中采用或丢弃后再操作。");
            }
        }
        if matches!(
            kind,
            "lock"
                | "emergency"
                | "private"
                | "save"
                | "rollback"
                | "import_apply"
                | "task_probe"
                | "task_confirm"
                | "voice_start"
                | "voice_retake"
        ) {
            self.stop(matches!(kind, "lock" | "private"));
        }
        if matches!(
            kind,
            "draft" | "correct_apply" | "voice_adopt" | "undo_draft" | "voice_group_adopt"
        ) {
            self.clear_outbound();
        }
        if !kind.starts_with("peer_") {
            return Ok(None);
        }
        self.expire();
        if !matches!(
            kind,
            "peer_state"
                | "peer_stop"
                | "peer_release_windows"
                | "peer_cancel_review"
                | "peer_decline"
        ) && self.entered != self.cancel.epoch()
        {
            return Err(CHANGED);
        }
        if kind == "peer_stop" {
            self.stop(false);
            return Ok(Some(self.state()));
        }
        if s.private_context() {
            self.stop(true);
            return Err(DISABLED);
        }
        if kind == "peer_state" {
            if self.roster.is_some() && (!self.current(s) || !s.monitored)
                || (self.received.is_some() || self.pickup.name().is_some()) && !self.current(s)
            {
                self.stop(false);
            }
            return Ok(Some(self.state()));
        }
        if s.testing {
            return Err("自测模式不会打开局域网或系统凭据");
        }
        if kind == "peer_record" {
            // An explicit local inspection never enumerates interfaces or
            // needs permission to process anything on the LAN.
            confirm(r)?;
            if r["revision"] != s.revision
                || recording
                || s.call(json!({"type":"foreground"}))?["active"] != true
            {
                return Err(CHANGED);
            }
            self.load(s)?;
            let mut record = self.state();
            record["interfaces"] = json!([]);
            return Ok(Some(record));
        }
        if kind.starts_with("peer_roster_") {
            self.refresh_allowed(s, r)?;
            if recording {
                return Err(BUSY);
            }
            return self.roster_action(kind, s, r, post).map(Some);
        }
        if kind == "peer_review" {
            let action = r["action"].as_str().ok_or(CHANGED)?;
            self.review = None;
            let reviewed = reviewed_action(action).ok_or(CHANGED)?;
            if !r["params"].is_object() || self.sending || r["params"].to_string().len() > 1200 {
                return Err(CHANGED);
            }
            if action != "peer_forget" {
                self.refresh_allowed(s, r)?;
            } else if r["params"] != json!({"record":self.removal_review()?})
                || s.call(json!({"type":"foreground"}))?["active"] != true
            {
                return Err(CHANGED);
            }
            let mut deadline = Instant::now() + Duration::from_secs(45);
            if action == "peer_page" {
                self.page_direction(&r["params"])?;
                deadline = deadline
                    .min(self.selected.as_ref().ok_or(CHANGED)?.expires())
                    .min(self.gate()?.expires());
            }
            if action == "peer_select" {
                Scope::choose(&r["params"])?;
            }
            match action {
                "peer_offer" | "peer_collect" => self.review_pickup(&r["params"])?,
                "peer_pair" | "peer_invite" => {
                    self.offer_plan(action, &r["params"])?;
                }
                "peer_exchange" | "peer_trust" => {
                    if action == "peer_exchange" {
                        self.exchange_target(&r["params"])?;
                    } else {
                        self.trust_proof(&r["params"])?;
                    }
                    deadline = deadline.min(self.gate()?.expires());
                }
                _ => {}
            }
            let grant = token()?;
            // A new unrelated sheet supersedes the old window inventory.
            // Its later timeout must not evict this new review.
            if reviewed != Action::Receive || !r["params"]["windows"].is_array() {
                self.listing = None;
            }
            self.review = Some(Review {
                epoch: self.entered,
                token: grant.clone(),
                action: reviewed,
                parameters: r["params"].clone(),
                revision: s.revision,
                deadline,
            });
            return Ok(Some(json!({"grant":grant})));
        }
        if kind == "peer_release_windows" {
            if !self.listing.as_ref().is_some_and(|v| v.matches(&r["list"])) {
                return Ok(Some(self.state()));
            }
            self.listing = None;
            self.dismiss_window_review(&r["list"]);
            return Ok(Some(self.state()));
        }
        if kind == "peer_cancel_review" {
            if r["grant"]
                .as_str()
                .is_some_and(|id| Review::dismiss(&mut self.review, id))
            {
                self.listing = None;
            }
            return Ok(Some(self.state()));
        }
        let deadline = self.review.as_ref().map(|v| v.deadline);
        let verified;
        let r = if reviewed_action(kind).is_some() {
            verified = self.authorize(kind, r, s.revision)?;
            &verified
        } else {
            r
        };
        if kind == "peer_forget" {
            confirm(r)?;
            self.change_record(
                record::Change::Remove(&r["record"]),
                deadline.ok_or(CHANGED)?,
                |request| s.call(request),
                || {
                    s.store.settings().is_ok_and(|(rev, _)| rev == s.revision)
                        && s.call(json!({"type":"foreground"}))
                            .is_ok_and(|v| v["active"] == true)
                },
            )?;
            self.status = "本机身份和信任关系已删除。下次须重新配对。";
            return Ok(Some(self.state()));
        }
        if kind == "peer_decline" {
            self.decline_draft(r);
            return Ok(Some(self.state()));
        }
        self.refresh_allowed(s, r)?;
        if recording {
            return Err("请先停止收音，然后再操作双机");
        }
        if self.sending && kind != "peer_accept_page" {
            return Err(BUSY);
        }
        match kind {
            "peer_windows" => {
                confirm(r)?;
                if self.gate.is_some()
                    || self.pair.is_none()
                    || !self.checked
                    || self.review.is_some()
                {
                    return Err(CHANGED);
                }
                self.listing = None;
                let list = Inventory::query(s)?;
                let result = list.view();
                self.listing = Some(list);
                return Ok(Some(result));
            }
            "peer_focus" => {
                confirm(r)?;
                let selected = self.selected.as_ref().ok_or(CHANGED)?;
                let ticket = r["ticket"].as_str().ok_or(CHANGED)?;
                if self.scope != Scope::Reviewed
                    || r["control"] != self.control
                    || !selected
                        .choices()
                        .iter()
                        .any(|w| w.ticket == ticket && w.label == r["label"])
                {
                    return Err(CHANGED);
                }
                self.send(
                    Command::Focus {
                        ticket: ticket.into(),
                    },
                    post,
                )?;
            }
            "peer_prepare" => {
                self.load(s)?;
                let mut state = self.state();
                state["interfaces"] = json!(link::interfaces()?);
                return Ok(Some(state));
            }
            "peer_invite" | "peer_pair" => self.start_pairing(kind, s, r, post)?,
            "peer_offer" | "peer_collect" => self.pickup_start(kind, s, r, post)?,
            "peer_exchange" => self.exchange_open(s, r, post)?,
            "peer_trust" => self.set_pair(s, r, deadline.ok_or(CHANGED)?)?,
            "peer_receive" | "peer_select" => {
                confirm(r)?;
                let pair = self.pair.clone().ok_or("请先配对")?;
                if r["fingerprint"] != pair.peer().fingerprint()? || self.gate.is_some() {
                    return Err(CHANGED);
                }
                let ip = local(r)?;
                let remote = addr(r, "remote")?;
                link::validate_route(ip, remote)?;
                if kind == "peer_receive" {
                    let grants = Grants {
                        text: r["text"] == true,
                        pages: r["pages"] == true,
                    };
                    let offer = if r.get("windows").is_some() {
                        let list = self.listing.take().ok_or(CHANGED)?;
                        Some(list.pin(s, r)?)
                    } else {
                        None
                    };
                    let (rx, span) = if let Some(set) = &offer {
                        (Receiver::windows(set.public.clone())?, windows::WINDOW_TTL)
                    } else {
                        (Receiver::new(grants)?, WINDOW)
                    };
                    self.refresh_allowed(s, r)?;
                    let gate = self.begin_connection(s, r, ip, remote, span)?;
                    let listener = Listener::secured(ip, &gate)?;
                    std::thread::Builder::new()
                        .name("mote-receive".into())
                        .spawn(move || receive(listener, remote, pair, rx, gate, post))
                        .map_err(|_| "无法开启接收")?;
                    self.receiver = Some(grants);
                    self.shared = offer;
                    self.status = "等待这台电脑。失焦、锁定或手动停止都会关闭接收。";
                } else {
                    let scope = Scope::choose(r)?;
                    let channel = Channel::new(pair, ip, remote)?;
                    let channel = if scope == Scope::Text {
                        channel.only_drafts()
                    } else {
                        channel
                    };
                    self.begin_connection(s, r, ip, remote, WINDOW)?;
                    self.scope = scope;
                    self.channel = Some(channel);
                    self.send(Command::Select {}, post)?;
                }
            }
            "peer_preview" | "peer_confirm" => return self.transfer(s, r, post).map(Some),
            "peer_page" => {
                confirm(r)?;
                let direction = self.page_direction(r)?;
                self.send(Command::Page { direction }, post)?;
            }
            "peer_accept_page" => {
                let request = take_page(&mut self.page, r)?;
                if !self.receiver.is_some_and(|g| g.pages) {
                    return Err(CHANGED);
                }
                let direction = request.direction().ok_or(CHANGED)?;
                let remaining = request.remaining().as_millis() as u64;
                let mut focused = true;
                let accepted = request.apply_if(
                    self.gate()?,
                    || {
                        focused = active(s);
                        focused
                    },
                    |op| matches!(op, Command::Page { .. }),
                );
                self.finish_inbound(focused, s.private_context());
                if !accepted || self.gate().is_err() {
                    return Err(CHANGED);
                }
                return Ok(Some(json!({"direction":direction,"remaining":remaining})));
            }
            _ => return Err("不支持该跨机操作"),
        }
        Ok(Some(self.state()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn proof() -> Review {
        Review {
            epoch: 0,
            action: Action::Receive,
            parameters: json!({"text":true,"pages":false}),
            revision: 4,
            deadline: Instant::now() + Duration::from_secs(2),
            token: "once".into(),
        }
    }
    #[test]
    fn repeated_close_keeps_an_unknown_receipt_until_a_checked_handoff() -> Result<()> {
        use moteshift_core::draft::outbox::Outcome;
        let mut p = Peer::default();
        assert!(p.can_retire());
        let turn = p.outbox.preview().ok_or("review")?;
        assert!(p.outbox.submit(turn, false));
        assert!(!p.can_retire());
        for _ in 0..2 {
            p.stop(true);
            assert!(p.deadline().is_none() && !p.can_retire());
            assert!(!p.outbox.settle(turn, Outcome::Stored));
        }
        let unchecked = p.outbox.preview().ok_or("unchecked")?;
        assert!(!p.outbox.submit(unchecked, false) && !p.can_retire());
        let checked = p.outbox.preview().ok_or("checked")?;
        assert!(p.outbox.submit(checked, true));
        assert!(p.outbox.settle(checked, Outcome::Stored));
        assert!(p.can_retire());
        p.pair_unconfirmed = true;
        p.stop(true);
        assert!(!p.can_retire());
        Ok(())
    }

    #[test]
    fn lost_focus_clears_an_older_inbox_but_a_full_inbox_can_keep_it() {
        for (focused, stopped) in [(false, false), (true, true), (true, false)] {
            let gate = Switch::window(Duration::from_secs(4));
            let mut peer = Peer::default();
            peer.gate = Some(gate.clone());
            peer.receiver = Some(Grants {
                text: true,
                pages: false,
            });
            peer.received = Some(Parcel {
                text: "first".into(),
                token: "prior".into(),
            });
            if stopped {
                gate.stop();
            }
            peer.finish_inbound(focused, false);
            let retained = focused && !stopped;
            let state = peer.state();
            assert_eq!(gate.check().is_ok(), retained);
            assert_eq!(peer.received.is_some(), retained);
            assert_eq!(state["incoming"].is_object(), retained);
            assert_eq!(state["receiving"].is_object(), retained);
            if retained {
                assert_eq!(state["incoming"]["text"], "first");
            } else {
                assert!(state["incoming"].is_null() && !state.to_string().contains("prior"));
            }
        }
    }

    #[test]
    fn an_ingress_stop_retires_the_route_even_before_the_ui_sees_the_click() {
        let gate = Interlock::default();
        let old = gate.epoch();
        let live = Switch::window(Duration::from_secs(3));
        gate.bind(old, &live, false);
        gate.incoming(&json!({"type":"peer_stop"}));
        assert!(live.check().is_err());
        let from_queue = Switch::window(Duration::from_secs(3));
        gate.bind(old, &from_queue, false);
        assert!(from_queue.check().is_err());
        let next = Switch::window(Duration::from_secs(3));
        gate.bind(gate.epoch(), &next, false);
        assert!(next.check().is_ok());
        gate.incoming(&json!({"type":"lock"}));
        assert!(next.check().is_err());
    }

    #[test]
    fn only_text_never_inherits_the_peers_control_grants() -> Result<()> {
        assert!(Scope::choose(&json!({})).is_err());
        assert!(Scope::choose(&json!({"textOnly":"no"})).is_err());
        for offered in [
            Grants::default(),
            Grants {
                text: true,
                pages: false,
            },
            Grants {
                text: false,
                pages: true,
            },
            Grants {
                text: true,
                pages: true,
            },
        ] {
            assert_eq!(Scope::Off.grants(offered), Grants::default());
            assert_eq!(
                Scope::Text.grants(offered),
                Grants {
                    text: offered.text,
                    pages: false
                }
            );
            assert_eq!(Scope::Reviewed.grants(offered), offered);
        }
        let mut peer = Peer::default();
        peer.scope = Scope::choose(&json!({"textOnly":true}))?;
        assert!(peer.scope.allows(&Command::Draft {
            text: "sample".into()
        }));
        assert!(peer.state()["textOnly"] == true);
        for op in [
            Command::Focus {
                ticket: "test".into(),
            },
            Command::Page {
                direction: Direction::Previous,
            },
            Command::Page {
                direction: Direction::Next,
            },
        ] {
            assert!(!peer.scope.allows(&op));
            assert!(peer.send(op, Arc::new(|_| panic!("unapproved"))).is_err());
        }
        peer.stop(false);
        assert_eq!(peer.scope, Scope::Off);
        assert!(!peer.scope.allows(&Command::Draft { text: "old".into() }));
        Ok(())
    }
    #[test]
    fn an_arrow_alone_is_never_a_reviewed_page_change() -> Result<()> {
        let mut p = Peer::default();
        let r =
            json!({"type":"peer_page","direction":"previous","control":"fresh","confirmed":true});
        assert!(p.authorize("peer_page", &r, 4).is_err());
        p.review = Some(Review {
            action: Action::Page,
            parameters: json!({"control":"orig","direction":"next","fingerprint":"exact"}),
            ..proof()
        });
        assert!(p.authorize("peer_page", &r, 4).is_err());
        assert!(
            p.authorize("peer_page", &json!({"grant":"old","confirmed":true}), 4)
                .is_err()
        );
        let mut attempt = r.clone();
        attempt["grant"] = json!("once");
        let actual = p.authorize("peer_page", &attempt, 4)?;
        assert_eq!(actual["direction"], "next");
        assert_eq!(actual["control"], "orig");
        assert_eq!(actual["fingerprint"], "exact");
        assert!(p.authorize("peer_page", &attempt, 4).is_err());
        assert!(p.page_direction(&actual).is_err());
        Ok(())
    }

    fn pending(token: &str) -> Pending {
        Pending {
            token: token.into(),
            text: "draft".into(),
            proof: json!({}),
            turn: 1,
            generation: Switch::window(Duration::from_secs(10)),
            expires: Instant::now() + Duration::from_secs(10),
        }
    }
    #[test]
    fn old_confirm_or_decline_cannot_take_the_next_page_or_draft() -> Result<()> {
        let mut p = Peer::default();
        p.pending = Some(pending("new"));
        let mut page = Some(("new".to_owned(), Direction::Next));
        for token in ["old", "bad", ""] {
            let stale = json!({"token":token});
            assert!(p.take_draft(&stale).is_none());
            assert!(take_page(&mut page, &stale).is_err());
        }
        let fresh = json!({"token":"new"});
        assert_eq!(take_page(&mut page, &fresh)?, Direction::Next);
        assert_eq!(p.take_draft(&fresh).ok_or(CHANGED)?.text, "draft");
        assert!(p.take_draft(&fresh).is_none() && take_page(&mut page, &fresh).is_err());
        Ok(())
    }
    #[test]
    fn one_page_requires_a_current_sender_receiver_and_direction() -> Result<()> {
        let mut p = Peer::default();
        p.scope = Scope::Reviewed;
        p.control = "live".into();
        let grants = Grants {
            text: true,
            pages: true,
        };
        let until = Instant::now() + Duration::from_secs(15);
        let r = json!({"direction":"next","control":"live","fingerprint":"matched"});
        let check = |peer: &Peer| peer.checked_direction(&r, grants, until, "matched");
        assert_eq!(check(&p)?, Direction::Next);
        assert!(
            p.checked_direction(&r, grants, Instant::now(), "matched")
                .is_err()
        );
        assert!(p.checked_direction(&r, grants, until, "other").is_err());
        assert!(
            p.checked_direction(
                &r,
                Grants {
                    text: true,
                    pages: false
                },
                until,
                "matched"
            )
            .is_err()
        );
        let mut altered = r.clone();
        altered["direction"] = json!("key");
        assert!(
            p.checked_direction(&altered, grants, until, "matched")
                .is_err()
        );
        p.sending = true;
        assert!(check(&p).is_err());
        p.sending = false;
        p.pending = Some(pending("draft"));
        assert!(check(&p).is_err());
        p.pending = None;
        p.scope = Scope::Text;
        assert!(check(&p).is_err());
        p.scope = Scope::Reviewed;
        p.control = "fresh".into();
        assert!(check(&p).is_err());
        Ok(())
    }

    #[test]
    fn an_unhandled_focus_loss_already_invalidates_a_review() {
        let mut p = Peer::default();
        p.review = Some(proof());
        p.cancel.revoke();
        // A fresh browser request after regaining focus cannot validate an old sheet.
        p.entered = p.cancel.epoch();
        let answer = json!({"grant":"once","confirmed":true});
        assert!(p.authorize("peer_receive", &answer, 4).is_err());
    }

    #[test]
    fn connection_marker_comes_from_the_consumed_review_and_stops_with_it() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mote-connection-{}", token()?));
        let session = Session::new(moteshift::storage::Store::open(&dir)?, true)?;
        let local = Ipv4Addr::LOCALHOST;
        let remote = Ipv4Addr::new(127, 0, 0, 2);
        for action in ["peer_receive", "peer_select"] {
            let mut p = Peer::default();
            p.review = Some(Review {
                action: reviewed_action(action).ok_or(CHANGED)?,
                parameters: json!({"connectionStart":"not-the-issued-id"}),
                ..proof()
            });
            let request = json!({"grant":"once","confirmed":true,"connectionStart":"replacement"});
            let restored = p.authorize(action, &request, 4)?;
            assert_eq!(restored["connectionStart"], "once");
            assert!(p.authorize(action, &request, 4).is_err());
            assert!(p.state()["connectionStart"].is_null());
            assert!(
                p.begin_connection(&session, &json!({}), local, remote, WINDOW)
                    .is_err()
            );
            assert!(p.gate.is_none());
            let gate = p.begin_connection(&session, &restored, local, remote, WINDOW)?;
            assert_eq!(p.state()["connectionStart"], "once");
            p.stop(false);
            assert!(gate.check().is_err());
            assert!(p.state()["connectionStart"].is_null());
            p.cancel.revoke();
            assert!(
                p.begin_connection(&session, &restored, local, remote, WINDOW)
                    .is_err()
            );
            assert!(p.state()["connectionStart"].is_null());
        }
        drop(session);
        std::fs::remove_dir_all(dir).map_err(|_| "fixture")
    }

    #[test]
    fn every_confirmed_peer_operation_uses_its_exact_command() -> Result<()> {
        let commands = [
            "peer_invite",
            "peer_pair",
            "peer_exchange",
            "peer_trust",
            "peer_forget",
            "peer_receive",
            "peer_select",
            "peer_offer",
            "peer_collect",
            "peer_page",
            "peer_focus",
        ];
        let answer = json!({"grant":"once","confirmed":true,"text":false,"pages":true});
        for original in commands {
            for dispatch in commands {
                let mut peer = Peer::default();
                let action = reviewed_action(original).ok_or(CHANGED)?;
                peer.review = Some(Review { action, ..proof() });
                peer.cancel.incoming(&json!({"type":dispatch}));
                peer.entered = peer.cancel.epoch();
                let received = peer.authorize(dispatch, &answer, 4);
                assert_eq!(
                    received.is_ok(),
                    original == dispatch,
                    "{original} -> {dispatch}"
                );
                if let Ok(frozen) = received {
                    assert_eq!(frozen["text"], true);
                    assert_eq!(frozen["pages"], false);
                }
                assert!(peer.review.is_none());
                assert!(peer.authorize(original, &answer, 4).is_err());
            }
        }
        for kind in [
            "peer_state",
            "peer_stop",
            "peer_review",
            "peer_preview",
            "peer_unknown",
            "",
        ] {
            assert!(reviewed_action(kind).is_none());
        }
        Ok(())
    }

    #[test]
    fn required_grant_can_only_redeem_the_reviewed_operation() -> Result<()> {
        let mut p = Peer::default();
        p.review = Some(proof());
        let r = json!({"grant":"once","confirmed":true,"pages":true});
        let check = p.authorize("peer_receive", &r, 4)?;
        assert_eq!(check["text"], true);
        assert_eq!(check["pages"], false);
        assert!(p.authorize("peer_receive", &r, 4).is_err());
        p.review = Some(proof());
        assert!(p.authorize("peer_forget", &r, 4).is_err());
        p.review = Some(proof());
        assert!(p.authorize("peer_receive", &r, 5).is_err());
        p.review = Some(proof());
        p.stop(false);
        assert!(p.authorize("peer_receive", &r, 4).is_err());
        p.review = Some(Review {
            deadline: Instant::now(),
            ..proof()
        });
        assert!(p.expire());
        assert!(p.authorize("peer_receive", &r, 4).is_err());
        Ok(())
    }

    #[test]
    fn list_dismissal_only_retires_the_corresponding_window_review() {
        let mut p = Peer::default();
        for (parameters, removed) in [
            (json!({"text":true,"pages":false}), false),
            (json!({"list":"old","text":true}), false),
            (json!({"list":"new","windows":[{"label":"one"}]}), false),
            (json!({"list":"old","windows":[{"label":"one"}]}), true),
        ] {
            p.review = Some(Review {
                parameters,
                ..proof()
            });
            p.dismiss_window_review(&json!("old"));
            assert_eq!(p.review.is_none(), removed);
        }
    }

    #[test]
    fn early_rejection_retires_only_a_matching_review_and_never_the_connection() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mote-review-{}", token()?));
        let mut session = Session::new(moteshift::storage::Store::open(&dir)?, true)?;
        let mut peer = Peer::default();
        let gate = peer.begin(&session, Ipv4Addr::LOCALHOST, None, WINDOW, false);
        peer.review = Some(Review {
            action: Action::Page,
            ..proof()
        });
        for grant in ["earlier", "once"] {
            let request = json!({"type":"peer_forget","grant":grant,"confirmed":true});
            peer.cancel.incoming(&request);
            peer.entered = peer.cancel.epoch();
            assert!(
                peer.handle(&mut session, &request, Arc::new(|_| {}), false)
                    .is_err()
            );
            assert!(gate.check().is_ok());
            assert_eq!(peer.review.is_some(), grant == "earlier");
        }
        assert!(
            peer.authorize("peer_page", &json!({"grant":"once","confirmed":true}), 4)
                .is_err()
        );
        drop(peer);
        drop(session);
        std::fs::remove_dir_all(dir).map_err(|_| "cleanup")
    }

    #[test]
    fn self_test_cannot_open_a_listener_or_read_the_vault() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mote-test-link-{}", local_ref()?));
        let mut s = Session::new(moteshift::storage::Store::open(&dir)?, true)?;
        let mut p = Peer::default();
        for command in [
            "peer_prepare",
            "peer_record",
            "peer_roster_begin",
            "peer_roster_preview",
            "peer_roster_start",
            "peer_roster_propose",
            "peer_roster_mark",
            "peer_roster_local",
            "peer_windows",
            "peer_focus",
            "peer_review",
            "peer_pair",
            "peer_offer",
            "peer_collect",
            "peer_invite",
            "peer_exchange",
            "peer_forget",
            "peer_receive",
            "peer_trust",
            "peer_select",
            "peer_page",
            "peer_confirm",
        ] {
            assert!(
                p.handle(
                    &mut s,
                    &json!({"type":command,"confirmed":true}),
                    Arc::new(|_| panic!("illegal effect")),
                    false
                )
                .is_err()
            );
            assert!(p.deadline().is_none());
        }
        p.received = Some(Parcel {
            text: "synthetic".into(),
            token: token()?,
        });
        for action in ["voice_start", "rollback", "task_probe"] {
            assert!(
                p.handle(&mut s, &json!({"type":action}), Arc::new(|_| {}), false)
                    .is_err()
            );
            assert!(p.received.is_some());
        }
        p.handle(&mut s, &json!({"type":"lock"}), Arc::new(|_| {}), false)?;
        assert!(p.received.is_none());
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|_| "fixture")
    }
}
