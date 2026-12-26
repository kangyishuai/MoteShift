//! A paired identity does not grant a microphone. Every network voice
//! session is initiated locally on both sides, with a separate one-shot grant.
use super::*;
use moteshift::{
    config::Boundary,
    link::{
        self, Pair, Switch,
        sound::{self, Piece, Sink, Source},
    },
};
use std::{net::Ipv4Addr, sync::atomic::AtomicU8};
const WAITING: u8 = 0;
const READY: u8 = 1;
const ACK: u8 = 2;
const FAILED: u8 = 3;
const STOPPED: &str = "传音未完成。请在两端核对，已交付的声音无法召回。";

pub(super) struct Offer {
    pair: Pair,
    addresses: Vec<Ipv4Addr>,
    sending: bool,
    config: u64,
    inventory: Option<u64>,
    epoch: u64,
    plan: Option<Plan>,
}
/// The content direction and the one end allowed to listen are separate.
/// No fallback if the peer chose a different path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Path {
    Send,
    Receive,
    Offer,
    Collect,
}
impl Path {
    fn choose(sending: bool, initiator: &Value) -> Result<Self> {
        match (sending, initiator.as_str()) {
            (true, Some("sender")) => Ok(Self::Send),
            (false, Some("sender")) => Ok(Self::Receive),
            (true, Some("receiver")) => Ok(Self::Offer),
            (false, Some("receiver")) => Ok(Self::Collect),
            _ => Err("请核对由哪台电脑发起连接"),
        }
    }
    fn sending(self) -> bool {
        matches!(self, Self::Send | Self::Offer)
    }
    fn label(self) -> &'static str {
        match self {
            Self::Send => "本机主动发送",
            Self::Receive => "本机等待接收",
            Self::Offer => "本机等待对方接收",
            Self::Collect => "本机主动接收",
        }
    }
    fn status(self) -> &'static str {
        match self {
            Self::Send => "正在主动连接对方。请等待设备核验。",
            Self::Receive => "等待对方发送，最多 45 秒。只接收这一段。",
            Self::Offer => "等待对方主动接收，最多 45 秒。先不要按语音键。",
            Self::Collect => "正在主动接收。本机不开放接收端口。",
        }
    }
}

// Keep listener ownership explicit so a failed bind can never become a send.
enum Connection {
    Send,
    Receive(sound::SoundListener),
    Offer(Box<sound::Offer>),
    Collect,
}
impl Connection {
    fn open(plan: &Plan, pair: &Pair, signal: &Switch) -> Result<Self> {
        signal.check()?;
        let (ip, peer) = (plan.local, plan.other);
        Ok(match plan.path {
            Path::Send => Self::Send,
            Path::Receive => Self::Receive(sound::SoundListener::bind(ip, peer, signal)?),
            Path::Offer => Self::Offer(Box::new(sound::Offer::bind(ip, peer, pair, signal)?)),
            Path::Collect => Self::Collect,
        })
    }
    fn transfer(self, plan: &Plan, pair: &Pair, worker: &mut Worker) -> Result<u32> {
        worker.check()?;
        let gate = worker.grant.clone();
        let (ip, peer) = (plan.local, plan.other);
        match self {
            Self::Send => sound::send(ip, peer, pair, &gate, worker),
            Self::Receive(listener) => listener.receive(pair, worker),
            Self::Offer(offer) => offer.send(worker),
            Self::Collect => sound::request(ip, peer, pair, &gate, worker),
        }
    }
}

struct Plan {
    local: Ipv4Addr,
    other: Ipv4Addr,
    grant: String,
    output: Option<String>,
    expires: Instant,
    path: Path,
    epoch: u64,
    proof: Value,
}

impl Plan {
    fn take(slot: &mut Option<Self>, r: &Value, epoch: u64, now: Instant) -> Result<Self> {
        let approved = slot
            .take_if(|p| r["grant"] == p.grant && r["token"] == p.proof["token"])
            .ok_or(OFF)?;
        if r["confirmed"] != true
            || r["proof"] != approved.proof
            || approved.epoch != epoch
            || now >= approved.expires
        {
            return Err("本次声音转接许可已失效，请重新核对");
        }
        Ok(approved)
    }
}

pub(super) struct Remote {
    epoch: u64,
    state: Arc<AtomicU8>,
    path: Path,
    inventory: Option<u64>,
    started: bool,
    grant: Switch,
}
impl Drop for Remote {
    fn drop(&mut self) {
        self.grant.stop();
    }
}
struct Worker {
    pipe: Pipe,
    state: Arc<AtomicU8>,
    grant: Switch,
    tail: bool,
}
impl Worker {
    fn pulse(&self) {
        self.pipe.0.heartbeat.store(
            (self.pipe.0.start.elapsed().as_millis() as u64).max(1),
            Ordering::Release,
        );
    }
    fn check(&self) -> Result<()> {
        self.grant.check()?;
        if !self.pipe.permitted() {
            return Err(STOPPED);
        }
        Ok(())
    }
    fn finish(&self, delivered: Result<u32>) {
        if delivered
            .is_ok_and(|n| n != 0 && n as usize == self.pipe.0.count.load(Ordering::Acquire))
            && self.check().is_ok()
        {
            self.state.store(ACK, Ordering::Release);
        } else {
            self.pipe.cancel();
            self.state.store(FAILED, Ordering::Release);
        }
    }
}

impl Source for Worker {
    fn ready(&mut self) -> Result<()> {
        self.check()?;
        self.pulse();
        self.state.store(READY, Ordering::Release);
        Ok(())
    }
    fn acknowledged(&mut self, count: u32) -> Result<()> {
        self.check()?;
        self.pipe
            .0
            .consumed
            .store(count as usize, Ordering::Release);
        self.pulse();
        Ok(())
    }
    fn next(&mut self, count: u32) -> Result<Piece> {
        self.check()?;
        if !self.pipe.present() {
            return Err(STOPPED);
        }
        self.pulse();
        let until = Instant::now() + Duration::from_millis(65);
        loop {
            self.check()?;
            if let Some((born, frame)) = self.pipe.0.queue.pop() {
                if !fresh_frame(born, Instant::now()) || self.tail {
                    return Err(STOPPED);
                }
                let mut block = Box::new([0u8; 480]);
                for (out, sample) in block.as_chunks_mut::<2>().0.iter_mut().zip(frame.0.iter()) {
                    *out = sample.to_le_bytes();
                }
                return Ok(Piece::Audio(block));
            }
            let finished = self.pipe.0.finished.load(Ordering::Acquire);
            let tail = self.pipe.0.tail.load(Ordering::Acquire);
            if (finished || tail) && count as usize == self.pipe.0.count.load(Ordering::Acquire) {
                if !self.tail {
                    self.tail = true;
                    return Ok(Piece::Tail);
                }
                if finished {
                    return Ok(Piece::End);
                }
            }
            if Instant::now() >= until {
                return Ok(Piece::Idle);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}
impl Sink for Worker {
    fn ready(&mut self) -> Result<()> {
        self.check()?;
        // A device stream must have called back at least once before it can
        // authorize a sender to ask the user for speech.
        let until = Instant::now() + Duration::from_millis(900);
        while self.pipe.0.heartbeat.load(Ordering::Acquire) == 0 {
            self.check()?;
            if Instant::now() >= until {
                return Err(STOPPED);
            }
            std::thread::sleep(Duration::from_millis(4));
        }
        if !self.pipe.present() {
            return Err(STOPPED);
        }
        self.state.store(READY, Ordering::Release);
        Ok(())
    }
    fn block(&mut self, n: u32, mut bytes: [u8; 480]) -> Result<()> {
        self.check()?;
        let mut samples = [0i16; PACKET];
        for (dst, pair) in samples.iter_mut().zip(bytes.as_chunks::<2>().0.iter()) {
            *dst = i16::from_le_bytes(*pair);
        }
        bytes.fill(0);
        self.pipe.push(n as usize, Frame(samples))
    }
    fn tail(&mut self, n: u32) -> Result<()> {
        self.check()?;
        if !self.pipe.present()
            || n == 0
            || n as usize != self.pipe.0.count.load(Ordering::Acquire)
            || self.pipe.0.tail.swap(true, Ordering::AcqRel)
        {
            return Err(STOPPED);
        }
        Ok(())
    }
    fn drain(&mut self, count: u32) -> Result<()> {
        self.check()?;
        self.pipe.finish(count as usize)?;
        let limit = Instant::now() + Duration::from_millis(850);
        while !self.pipe.completed() {
            self.check()?;
            if Instant::now() >= limit || !self.pipe.present() {
                return Err(STOPPED);
            }
            std::thread::sleep(Duration::from_millis(3));
        }
        self.check()
    }
}

impl Offer {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.plan.as_ref().map(|p| p.expires)
    }
    pub(super) fn grant(&self) -> Option<&str> {
        self.plan.as_ref().map(|p| p.grant.as_str())
    }
    pub(super) fn dismiss(&mut self, grant: Option<&str>) {
        if self.grant() == grant {
            self.plan = None;
        }
    }
    pub(super) fn describe(&self) -> Value {
        json!({"name":self.pair.peer().name(),"sending":self.sending,
            "localName":self.pair.local().name(),"interfaces":self.addresses,"stamp":self.pair.peer().fingerprint().ok()})
    }
}

impl Remote {
    pub(super) fn active(&self) -> bool {
        self.state.load(Ordering::Acquire) == READY
    }
    pub(super) fn transmitting(&self) -> bool {
        self.path.sending()
    }
    pub(super) fn role(&self) -> &'static str {
        self.path.label()
    }
    fn current_device(&self, s: &Session) -> bool {
        match self.inventory {
            Some(stamp) => {
                self.transmitting() && s.inventory.verified() && s.inventory.unchanged(stamp)
            }
            None => !self.transmitting(),
        }
    }
    fn claim_ready(
        &mut self,
        s: &Session,
        feed: &Feed,
        eligible: impl FnOnce() -> bool,
    ) -> Result<Option<Path>> {
        let live = |link: &Self| {
            link.keep() && link.epoch == feed.1.load(Ordering::Acquire) && link.current_device(s)
        };
        if !live(self) {
            self.grant.stop();
            return Err(STOPPED);
        }
        if self.started || !self.active() {
            return Ok(None);
        }
        if !eligible() || !live(self) || !self.active() {
            self.grant.stop();
            return Err(STOPPED);
        }
        self.started = true;
        Ok(Some(self.path))
    }
    pub(super) fn keep(&self) -> bool {
        self.grant.check().is_ok() && self.state.load(Ordering::Acquire) != FAILED
    }
    pub(super) fn completed(&self) -> bool {
        self.state.load(Ordering::Acquire) == ACK
    }
}

impl Cable {
    fn load_remote(&mut self, s: &Session, r: &Value) -> Result<Value> {
        self.stop(s, IDLE);
        let epoch = self.feed.1.load(Ordering::Acquire);
        let sending = r["sending"].as_bool().ok_or(OFF)?;
        let inventory = if sending {
            if !s.inventory.current(r) {
                return Err("请先在「遥控器」核对唯一一只遥控器");
            }
            Some(s.inventory.stamp())
        } else {
            None
        };
        let record = s.call(json!({"type":"vaultGet","slot":Pair::slot()}))?;
        let identity = Pair::from_vault(
            record["value"]
                .as_str()
                .ok_or("请先在双机互联页面完成配对")?,
        )?;
        let addresses = link::interfaces()?;
        if addresses.is_empty() {
            return Err("没有对应的内网地址");
        }
        if !sending {
            for out in output::list()? {
                self.choices.push((token()?, out));
            }
            if self.choices.is_empty() {
                return Err("接收端没有可核对的虚拟设备");
            }
        }
        if epoch != self.feed.1.load(Ordering::Acquire)
            || s.store.settings()?.0 != s.revision
            || sending && !s.inventory.current(r)
            || !front(s)
        {
            return Err(OFF);
        }
        self.network = Some(Offer {
            pair: identity,
            inventory,
            epoch,
            addresses,
            sending,
            config: s.revision,
            plan: None,
        });
        self.armed_until = Some(Instant::now() + Duration::from_secs(90));
        self.nonce = Some(token()?);
        self.status = "仅恢复已核对的身份，尚未开始收音或监听。".into();
        Ok(self.state())
    }

    fn plan_remote(&mut self, r: &Value, epoch: u64) -> Result<Value> {
        let offer = self.network.as_mut().ok_or(OFF)?;
        if offer.plan.is_some() || epoch != offer.epoch {
            return Err("请先关闭上一份确认，再重新核对");
        }
        let proof = &r["proof"];
        let path = Path::choose(offer.sending, &proof["initiator"])?;
        let extract = |key: &str| {
            proof[key]
                .as_str()
                .and_then(|v| v.parse::<Ipv4Addr>().ok())
                .ok_or("请填写两端的内网地址")
        };
        let local = extract("local")?;
        let other = extract("remote")?;
        if !offer.addresses.contains(&local) {
            return Err(OFF);
        }
        link::validate_route(local, other)?;
        let (output, label) = if offer.sending {
            (None, None)
        } else {
            let (key, item) = self
                .choices
                .iter()
                .find(|(id, _)| proof["id"] == *id)
                .ok_or(OFF)?;
            (Some(key.clone()), Some(item.label.as_str()))
        };
        let checked = json!({"token":self.nonce,"revision":offer.config,"initiator":proof["initiator"],"local":local,"remote":other,
            "sending":offer.sending,"target":offer.pair.peer().name(),"fingerprint":offer.pair.peer().fingerprint()?,
            "output":label,"id":output,"source":offer.inventory.map(|n|n.to_string())});
        if checked != *proof {
            return Err("地址、方向、设备或配对已变化，请重新核对");
        }
        let grant = token()?;
        let expires = self
            .armed_until
            .ok_or(OFF)?
            .min(Instant::now() + Duration::from_secs(35));
        let remaining = expires
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        if remaining == 0 || self.feed.1.load(Ordering::Acquire) != epoch {
            return Err(OFF);
        }
        offer.plan = Some(Plan {
            local,
            other,
            grant: grant.clone(),
            output,
            expires,
            path,
            epoch,
            proof: checked.clone(),
        });
        Ok(json!({"grant":grant,"remaining":remaining,"proof":checked}))
    }

    fn launch_remote(&mut self, s: &Session, offer: Offer, plan: Plan) -> Result<Value> {
        let epoch = plan.epoch;
        if offer.config != s.revision
            || epoch != self.feed.1.load(Ordering::Acquire)
            || plan.path.sending() != offer.sending
            || plan.expires <= Instant::now()
            || !front(s)
        {
            return Err(OFF);
        }
        let job = token()?;
        // Give a receiver the sender's full budget *after* its bounded
        // 45 s accept window. Setup always precedes the physical press.
        let budget = Duration::from_secs(if offer.sending { 205 } else { 255 });
        let until = Instant::now() + budget;
        let signal = Switch::window(budget);
        let pipe = Pipe::new();
        pipe.0.gate.set(signal.clone()).map_err(|_| OFF)?;
        self.feed.set(Some((job.clone(), pipe.clone())))?;
        let state = Arc::new(AtomicU8::new(WAITING));
        let mut worker = Worker {
            pipe: pipe.clone(),
            state: state.clone(),
            grant: signal.clone(),
            tail: false,
        };
        let mut output = None;
        let mut target = offer.pair.peer().name().to_string();
        let sending = offer.sending;
        if !sending {
            let (_, item) = self
                .choices
                .iter()
                .find(|(id, _)| Some(id) == plan.output.as_ref())
                .ok_or(OFF)?;
            if plan.proof["output"] != item.label {
                return Err(OFF);
            }
            let out = output::Output::open(item, &pipe)?;
            if !out.present() {
                return Err(BAD);
            }
            target = format!("{target} → {}", item.label);
            output = Some(out);
        }
        let ready = || {
            s.store.settings().is_ok_and(|(rev, _)| rev == offer.config)
                && front(s)
                && pipe.alive()
                && Instant::now() < plan.expires
                && epoch == self.feed.1.load(Ordering::Acquire)
                && offer
                    .inventory
                    .is_none_or(|v| s.inventory.verified() && s.inventory.unchanged(v))
        };
        if !ready() {
            return Err(OFF);
        }
        link::validate_route(plan.local, plan.other)?;
        let connection = Connection::open(&plan, &offer.pair, &signal)?;
        if !ready() {
            return Err(OFF);
        }
        if !pipe.renew() {
            return Err(STOPPED);
        }
        let path = plan.path;
        let inventory = offer.inventory;
        std::thread::Builder::new()
            .name("mote-sound".into())
            .spawn(move || {
                let result = connection.transfer(&plan, &offer.pair, &mut worker);
                worker.finish(result);
            })
            .map_err(|_| STOPPED)?;
        self.choices.clear();
        self.nonce = None;
        self.armed_until = None;
        self.current = Some(Live {
            job,
            target,
            pipe,
            output,
            until,
            check: Instant::now() + Duration::from_millis(60),
            revision: s.revision,
            phase: "connecting".to_string(),
            volume: 0,
            remote: Some(Remote {
                epoch,
                state,
                path,
                inventory,
                started: false,
                grant: signal,
            }),
        });
        self.status = path.status().into();
        Ok(self.state())
    }

    pub(super) fn network_request(
        &mut self,
        s: &Session,
        kind: &str,
        r: &Value,
        epoch: u64,
    ) -> Result<Value> {
        if s.preferences.boundary < Boundary::Lan {
            return Err("请先允许局域网处理");
        }
        if kind == "cable_network" {
            return self.load_remote(s, r);
        }
        if self.nonce.is_none()
            || r["token"] != json!(self.nonce)
            || self.armed_until.is_none_or(|t| Instant::now() >= t)
        {
            return Err("请重新核对两端身份和权限");
        }
        let offer = self.network.as_mut().ok_or(OFF)?;
        if offer.epoch != epoch
            || offer.config != s.revision
            || offer.sending
                && (!s.inventory.current(r) || offer.inventory != Some(s.inventory.stamp()))
        {
            return Err("设备或许可已变化，请重新选择传音方向");
        }
        if kind == "cable_plan" {
            return self.plan_remote(r, epoch);
        }
        if kind != "cable_link" {
            return Err(OFF);
        }
        // No cleanup or stop of another grant on a delayed start.
        let plan = Plan::take(&mut offer.plan, r, epoch, Instant::now())?;
        let offer = self.network.take().ok_or(OFF)?;
        let outcome = self.launch_remote(s, offer, plan);
        if outcome.is_err() {
            self.stop(s, STOPPED);
        }
        outcome
    }

    pub(super) fn check_remote(&mut self, s: &Session) -> Option<Value> {
        let current = self.current.as_mut()?;
        let link = current.remote.as_mut()?;
        if !link.keep()
            || !current.pipe.permitted()
            || !link.current_device(s)
            || link.epoch != self.feed.1.load(Ordering::Acquire)
        {
            return self.stop(s, STOPPED);
        }
        if link.completed() {
            return self.stop(s, "本次转接已收到虚拟设备播放回执。请在接收软件核对。");
        }
        let ready = link.claim_ready(s, &self.feed, || {
            s.revision == current.revision
                && s.store.settings().is_ok_and(|(v, _)| v == current.revision)
                && front(s)
                && current.pipe.present()
                && current.pipe.permitted()
        });
        let Ok(start) = ready else {
            return self.stop(s, STOPPED);
        };
        if let Some(path) = start {
            if path.sending() {
                if !link.current_device(s) || !current.pipe.permitted() || !link.active()
                    || !link.keep() || link.epoch!=self.feed.1.load(Ordering::Acquire)
                    || s.call(json!({"type":"voice_start","source":"remote","job":current.job,"feed":true})).is_err()
                {
                    return self.stop(s,STOPPED);
                }
                self.status = "设备已核对，正在准备本机遥控器。".into();
            } else {
                self.status = "已连接。正在等待对方按下语音键。".into();
            }
            return Some(self.state());
        }
        if !link.transmitting() && current.pipe.0.count.load(Ordering::Acquire) > 0 {
            current.phase = "incoming".into();
            self.status = "正在交给本机所选虚拟通道".into();
            return Some(self.state());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn plan(now: Instant) -> Plan {
        Plan {
            local: Ipv4Addr::new(10, 1, 2, 3),
            other: Ipv4Addr::new(10, 1, 2, 4),
            grant: "current".into(),
            output: Some("virtual".into()),
            expires: now + Duration::from_secs(35),
            path: Path::Collect,
            epoch: 4,
            proof: json!({"token":"inventory","revision":3,"local":"10.1.2.3","remote":"10.1.2.4",
                "initiator":"receiver","sending":false,"fingerprint":"synthetic","target":"same","output":"virtual","id":"virtual","source":null}),
        }
    }
    fn echo(p: &Plan) -> Value {
        json!({"token":"inventory","grant":p.grant,"confirmed":true,"proof":p.proof})
    }
    #[test]
    fn delayed_start_cannot_take_a_later_plan() -> Result<()> {
        for key in ["grant", "token"] {
            let now = Instant::now();
            let current = plan(now);
            let original = echo(&current);
            let mut stale = original.clone();
            stale[key] = json!("old");
            let mut slot = Some(current);
            assert!(Plan::take(&mut slot, &stale, 4, now).is_err());
            assert!(slot.is_some());
            assert_eq!(
                Plan::take(&mut slot, &original, 4, now)?.path,
                Path::Collect
            );
            assert!(Plan::take(&mut slot, &original, 4, now).is_err());
        }
        Ok(())
    }

    #[test]
    fn all_displayed_fields_epoch_expiry_and_consent_bind_the_voice_handoff() -> Result<()> {
        let now = Instant::now();
        let original = echo(&plan(now));
        for key in original["proof"].as_object().ok_or(OFF)?.keys() {
            let mut altered = original.clone();
            altered["proof"][key] = json!("different");
            let mut slot = Some(plan(now));
            assert!(Plan::take(&mut slot, &altered, 4, now).is_err());
            assert!(slot.is_none());
            assert!(Plan::take(&mut slot, &original, 4, now).is_err());
        }
        for (epoch, age, confirmed) in [(5, 0, true), (4, 35, true), (4, 0, false)] {
            let mut altered = original.clone();
            altered["confirmed"] = json!(confirmed);
            let mut slot = Some(plan(now));
            assert!(
                Plan::take(&mut slot, &altered, epoch, now + Duration::from_secs(age)).is_err()
            );
            assert!(slot.is_none());
        }
        Ok(())
    }
    #[test]
    fn connection_role_never_reverses_which_side_may_capture() -> Result<()> {
        for (sending, first, expected) in [
            (true, "sender", Path::Send),
            (false, "sender", Path::Receive),
            (true, "receiver", Path::Offer),
            (false, "receiver", Path::Collect),
        ] {
            let path = Path::choose(sending, &json!(first))?;
            assert_eq!(path, expected);
            assert_eq!(path.sending(), sending);
            assert_ne!(path.label(), path.status());
            for invalid in [json!(""), json!("auto"), json!(null), json!(false)] {
                assert!(Path::choose(sending, &invalid).is_err());
            }
        }
        Ok(())
    }

    #[test]
    fn ready_is_single_use_and_cannot_arrive_after_a_stop_or_change() -> Result<()> {
        let root = std::env::temp_dir().join(format!("mote-cable-once-{}", token()?));
        let mut s = Session::new(moteshift::storage::Store::open(&root)?, true)?;
        for path in [Path::Offer, Path::Collect, Path::Send, Path::Receive] {
            for condition in ["ok", "lost", "stop", "gate", "epoch", "late-stop", "device"] {
                let feed = Feed::default();
                s.inventory
                    .observe(|| Ok(json!({"identity":"single","inventory_complete":true})))?;
                let mut link = Remote {
                    path,
                    epoch: 0,
                    state: Arc::new(AtomicU8::new(WAITING)),
                    inventory: path.sending().then(|| s.inventory.stamp()),
                    started: false,
                    grant: Switch::window(Duration::from_secs(4)),
                };
                assert_eq!(link.claim_ready(&s, &feed, || panic!("waiting"))?, None);
                match condition {
                    "stop" => link.grant.stop(),
                    "gate" => link.grant = Switch::window(Duration::ZERO),
                    "epoch" => feed.revoke(),
                    "device" => {
                        s.inventory.changes.announce();
                        s.inventory.pending();
                        if !path.sending() {
                            feed.revoke();
                        }
                    }
                    _ => {}
                }
                link.state.store(READY, Ordering::Release);
                let result = link.claim_ready(&s, &feed, || {
                    if condition == "late-stop" {
                        feed.revoke();
                    }
                    condition != "lost"
                });
                if condition == "ok" {
                    assert_eq!(result?, Some(path));
                    assert!(link.started);
                    assert_eq!(link.claim_ready(&s, &feed, || panic!("duplicate"))?, None);
                } else {
                    assert!(result.is_err() && !link.started);
                    assert!(link.claim_ready(&s, &feed, || true).is_err());
                }
            }
        }
        drop(s);
        std::fs::remove_dir_all(root).map_err(|_| "cleanup")
    }

    #[test]
    fn a_changed_or_unverified_remote_cannot_be_armed_after_a_wait() -> Result<()> {
        let root = std::env::temp_dir().join(format!("mote-cable-{}", token()?));
        let mut s = Session::new(moteshift::storage::Store::open(&root)?, true)?;
        let remote = |path, inventory| Remote {
            epoch: 1,
            state: Arc::new(AtomicU8::new(WAITING)),
            path,
            inventory,
            started: false,
            grant: Switch::window(Duration::from_secs(10)),
        };
        let original = s.inventory.stamp();
        let tx = remote(Path::Offer, Some(original));
        assert!(!tx.current_device(&s));
        let observe = || Ok(json!({"identity":"single","inventory_complete":true}));
        s.inventory.observe(observe)?;
        assert!(tx.current_device(&s));
        assert!(!remote(Path::Offer, None).current_device(&s));
        assert!(!remote(Path::Collect, Some(original)).current_device(&s));
        s.inventory.changes.announce();
        assert!(!tx.current_device(&s));
        s.inventory.pending();
        s.inventory.observe(observe)?;
        assert!(!tx.current_device(&s));
        assert!(remote(Path::Collect, None).current_device(&s));
        drop(s);
        std::fs::remove_dir_all(root).map_err(|_| "cleanup")
    }
}
