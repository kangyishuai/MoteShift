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
    plan: Option<Plan>,
}
struct Plan {
    local: Ipv4Addr,
    other: Ipv4Addr,
    grant: String,
    output: Option<String>,
    expires: Instant,
}

pub(super) struct Remote {
    epoch: u64,
    state: Arc<AtomicU8>,
    sending: bool,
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
                if born.elapsed() >= Duration::from_millis(160) || self.tail {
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
        self.sending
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
        let sending = r["sending"].as_bool().ok_or(OFF)?;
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
        self.network = Some(Offer {
            pair: identity,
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

    fn plan_remote(&mut self, r: &Value) -> Result<Value> {
        let offer = self.network.as_mut().ok_or(OFF)?;
        offer.plan = None;
        let extract = |key: &str| {
            r[key]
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
        let grant = token()?;
        let (output, label) = if offer.sending {
            (None, None)
        } else {
            let (key, item) = self
                .choices
                .iter()
                .find(|(id, _)| r["id"] == *id)
                .ok_or(OFF)?;
            (Some(key.clone()), Some(item.label.as_str()))
        };
        offer.plan = Some(Plan {
            local,
            other,
            output,
            grant: grant.clone(),
            expires: Instant::now() + Duration::from_secs(35),
        });
        Ok(
            json!({"grant":grant,"local":local,"remote":other,"sending":offer.sending,"target":offer.pair.peer().name(),
            "output":label,"fingerprint":offer.pair.peer().fingerprint()?}),
        )
    }

    fn launch_remote(&mut self, s: &Session, r: &Value, epoch: u64) -> Result<Value> {
        let mut offer = self.network.take().ok_or(OFF)?;
        let plan = offer.plan.take().ok_or(OFF)?;
        if r["grant"] != plan.grant || offer.config != s.revision || plan.expires <= Instant::now()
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
        let listener = if sending {
            None
        } else {
            let (_, item) = self
                .choices
                .iter()
                .find(|(id, _)| Some(id) == plan.output.as_ref())
                .ok_or(OFF)?;
            let out = output::Output::open(item, &pipe)?;
            if !out.present() {
                return Err(BAD);
            }
            target = format!("{target} → {}", item.label);
            output = Some(out);
            Some(sound::SoundListener::bind(plan.local, plan.other, &signal)?)
        };
        if !pipe.alive()
            || !front(s)
            || epoch != self.feed.1.load(Ordering::Acquire)
            || plan.expires <= Instant::now()
            || s.store.settings()?.0 != offer.config
        {
            return Err(OFF);
        }
        if !pipe.renew() {
            return Err(STOPPED);
        }
        let worker_gate = signal.clone();
        std::thread::Builder::new()
            .name("mote-sound".into())
            .spawn(move || {
                let result = if let Some(listener) = listener {
                    listener.receive(&offer.pair, &mut worker)
                } else {
                    sound::send(
                        plan.local,
                        plan.other,
                        &offer.pair,
                        &worker_gate,
                        &mut worker,
                    )
                };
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
                sending,
                started: false,
                grant: signal,
            }),
        });
        self.status = if sending {
            "正在核对接收设备。请等候提示。"
        } else {
            "只接收已配对电脑的一段声音。等待连接，最多 45 秒。"
        }
        .into();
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
        if kind == "cable_plan" {
            return self.plan_remote(r);
        }
        let outcome = self.launch_remote(s, r, epoch);
        if outcome.is_err() {
            self.stop(s, STOPPED);
        }
        outcome
    }

    pub(super) fn check_remote(&mut self, s: &Session) -> Option<Value> {
        let current = self.current.as_mut()?;
        let link = current.remote.as_mut()?;
        if !link.keep() || !current.pipe.permitted() {
            return self.stop(s, STOPPED);
        }
        if link.completed() {
            return self.stop(s, "本次转接已收到虚拟设备播放回执。请在接收软件核对。");
        }
        if link.active() && !link.started {
            if !front(s)
                || !current.pipe.present()
                || !s
                    .store
                    .settings()
                    .is_ok_and(|(rev, _)| rev == current.revision)
                || s.revision != current.revision
                || link.epoch != self.feed.1.load(Ordering::Acquire)
                || !link.keep()
                || !current.pipe.permitted()
            {
                return self.stop(s, STOPPED);
            }
            link.started = true;
            if link.transmitting() {
                if !current.pipe.permitted()||!link.active()||!link.keep()||link.epoch!=self.feed.1.load(Ordering::Acquire)
                     || s.call(
                    json!({"type":"voice_start","source":"remote","job":current.job,"feed":true}),
                )
                .is_err()
                {
                    return self.stop(s, STOPPED);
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
