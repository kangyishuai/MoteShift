//! Local virtual-input route. Only one approved remote microphone, no
//! computer microphone fallback, no recognizer, audio files or WebView audio.
mod network;
mod output;
use crate::session::Session;
use base64::{Engine, engine::general_purpose::STANDARD};
use moteshift::storage::{Result, local_ref};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const PACKET: usize = 240;
const MAX_PACKETS: usize = 65000 / 15;
const BAD: &str = "声音转接中止。请核对设备、音频包和权限。";
const OFF: &str = "请回到轻遥前台并结束其他操作";
const IDLE: &str = "已停止。交给其他应用的声音无法召回。";

// Age starts at the local enqueue, not when the first sample is taken.
fn fresh_frame(born: Instant, now: Instant) -> bool {
    now.checked_duration_since(born)
        .is_some_and(|age| age < Duration::from_millis(160))
}

struct Frame([i16; PACKET]);
impl Frame {
    fn from_text(s: &str) -> Result<Self> {
        if s.len() != PACKET * 2 * 4 / 3 {
            return Err(BAD);
        }
        let mut raw = [0u8; PACKET * 2];
        if STANDARD.decode_slice(s, &mut raw).map_err(|_| BAD)? != raw.len() {
            return Err(BAD);
        }
        let mut words = [0i16; PACKET];
        for (v, bytes) in words.iter_mut().zip(raw.as_chunks::<2>().0.iter()) {
            *v = i16::from_le_bytes([bytes[0], bytes[1]]);
        }
        raw.fill(0);
        Ok(Self(words))
    }
}
impl Drop for Frame {
    fn drop(&mut self) {
        self.0.fill(0);
    }
}

struct State {
    start: Instant,
    latest: AtomicU64,
    heartbeat: AtomicU64,
    ui_until: AtomicU64,
    queue: crossbeam_queue::ArrayQueue<(Instant, Frame)>,
    gate: std::sync::OnceLock<moteshift::link::Switch>,
    count: AtomicUsize,
    consumed: AtomicUsize,
    stopped: AtomicBool,
    tail: AtomicBool,
    finished: AtomicBool,
    drained: AtomicBool,
}
#[derive(Clone)]
struct Pipe(Arc<State>);
impl Pipe {
    fn new() -> Self {
        Self(Arc::new(State {
            start: Instant::now(),
            latest: AtomicU64::new(0),
            heartbeat: AtomicU64::new(0),
            ui_until: AtomicU64::new(u64::MAX),
            queue: crossbeam_queue::ArrayQueue::new(8),
            gate: std::sync::OnceLock::new(),
            count: AtomicUsize::new(0),
            consumed: AtomicUsize::new(0),
            stopped: AtomicBool::new(false),
            tail: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            drained: AtomicBool::new(false),
        }))
    }
    fn cancel(&self) {
        self.0.stopped.store(true, Ordering::Release);
        if let Some(signal) = self.0.gate.get() {
            signal.stop();
        }
    }
    fn alive(&self) -> bool {
        !self.0.stopped.load(Ordering::Acquire)
    }
    fn permitted(&self) -> bool {
        self.permitted_at(Instant::now())
    }
    fn permitted_at(&self, now: Instant) -> bool {
        self.alive()
            && now.checked_duration_since(self.0.start).is_some_and(|age| {
                age.as_millis() < u128::from(self.0.ui_until.load(Ordering::Acquire))
            })
    }
    fn renew_at(&self, now: u64) -> bool {
        if !self.alive()
            || self
                .0
                .ui_until
                .try_update(Ordering::AcqRel, Ordering::Acquire, |until| {
                    (until > now).then_some(now + 300)
                })
                .is_err()
        {
            self.cancel();
            return false;
        }
        self.alive()
    }
    fn renew(&self) -> bool {
        self.renew_at(self.0.start.elapsed().as_millis() as u64)
    }
    fn present(&self) -> bool {
        let elapsed = self.0.start.elapsed().as_millis() as u64;
        let last = self.0.latest.load(Ordering::Acquire);
        self.fresh(elapsed, last)
    }
    fn fresh(&self, elapsed: u64, last: u64) -> bool {
        let pulse = self.0.heartbeat.load(Ordering::Acquire);
        let ticking = if pulse == 0 {
            elapsed < 2000
        } else {
            elapsed.saturating_sub(pulse) < 300
        };
        let empty = self.0.consumed.load(Ordering::Acquire) == self.0.count.load(Ordering::Acquire);
        let closing =
            self.0.tail.load(Ordering::Acquire) || self.0.finished.load(Ordering::Acquire);
        let max_wait = if closing && empty { 16500 } else { 300 };
        self.alive()
            && elapsed < self.0.ui_until.load(Ordering::Acquire)
            && ticking
            && elapsed < 260000
            && (last == 0 || elapsed.saturating_sub(last) < max_wait)
    }
    fn waiting_ack(&self) -> bool {
        self.permitted()
            && self.0.finished.load(Ordering::Acquire)
            && self.0.count.load(Ordering::Acquire) == self.0.consumed.load(Ordering::Acquire)
            && self.0.queue.is_empty()
            && (self.0.start.elapsed().as_millis() as u64)
                .saturating_sub(self.0.heartbeat.load(Ordering::Acquire))
                < 1300
    }
    fn push(&self, seq: usize, frame: Frame) -> Result<()> {
        if !self.present()
            || self.0.tail.load(Ordering::Acquire)
            || self.0.finished.load(Ordering::Acquire)
            || seq >= MAX_PACKETS
            || self
                .0
                .count
                .compare_exchange(seq, seq + 1, Ordering::AcqRel, Ordering::Acquire)
                .is_err()
            || self.0.queue.push((Instant::now(), frame)).is_err()
        {
            self.cancel();
            return Err(BAD);
        }
        self.0.latest.store(
            (self.0.start.elapsed().as_millis() as u64).max(1),
            Ordering::Release,
        );
        Ok(())
    }
    fn finish(&self, packets: usize) -> Result<()> {
        if !self.present()
            || packets == 0
            || packets != self.0.count.load(Ordering::Acquire)
            || self.0.finished.swap(true, Ordering::AcqRel)
        {
            self.cancel();
            return Err(BAD);
        }
        Ok(())
    }
    fn completed(&self) -> bool {
        self.alive() && self.0.drained.load(Ordering::Acquire)
    }
}

/// This slot is checked before a native packet can enter the UI queue.
#[derive(Default, Clone)]
pub struct Feed(Arc<Mutex<Option<(String, Pipe)>>>, Arc<AtomicU64>);
impl Feed {
    pub fn revoke(&self) {
        self.1.fetch_add(1, Ordering::AcqRel);
        if let Ok(lock) = self.0.lock()
            && let Some((_, pipe)) = lock.as_ref()
        {
            pipe.cancel();
        }
    }
    fn set(&self, next: Option<(String, Pipe)>) -> Result<()> {
        let mut live = self.0.lock().map_err(|_| BAD)?;
        if let Some((_, old)) = live.take() {
            old.cancel();
        }
        *live = next;
        Ok(())
    }
    pub fn route(&self, raw: &str) -> bool {
        if !raw.contains("\"feedAbort\"")
            && !raw.contains("\"pcm\"")
            && !raw.contains("\"feedTail\"")
            && !raw.contains("\"audioPart\"")
            && !raw.contains("\"feedFinish\"")
            && !raw.contains("\"cancelled\"")
        {
            return false;
        }
        let Ok(event) = serde_json::from_str::<Value>(raw) else {
            return true;
        };
        let kind = event["type"].as_str().unwrap_or("");
        let packet = matches!(kind, "audioPart" | "feedFinish" | "feedTail" | "feedAbort");
        if !packet && kind != "capture" && kind != "pcm" {
            return false;
        }
        let Ok(lock) = self.0.lock() else {
            return packet;
        };
        let Some((job, pipe)) = lock.as_ref() else {
            return packet;
        };
        if event["job"] != *job {
            return packet;
        }
        if matches!(kind, "feedAbort" | "pcm") {
            pipe.cancel();
            return true;
        }
        if event["phase"] == "cancelled" {
            pipe.cancel();
            return false;
        }
        if !packet {
            return false;
        }
        let result = (|| -> Result<()> {
            let seq = event["sequence"]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or(BAD)?;
            if kind == "feedTail" {
                if !pipe.present()
                    || seq == 0
                    || pipe.0.count.load(Ordering::Acquire) != seq
                    || pipe.0.tail.swap(true, Ordering::AcqRel)
                {
                    return Err(BAD);
                }
                return Ok(());
            }
            if kind == "feedFinish" {
                return pipe.finish(seq);
            }
            let data = Frame::from_text(event["data"].as_str().ok_or(BAD)?)?;
            pipe.push(seq, data)
        })();
        if result.is_err() {
            pipe.cancel();
        }
        true
    }
}

struct Live {
    job: String,
    target: String,
    pipe: Pipe,
    output: Option<output::Output>,
    remote: Option<network::Remote>,
    until: Instant,
    check: Instant,
    revision: u64,
    phase: String,
    volume: u64,
}
#[derive(Default)]
pub struct Cable {
    observation: std::cell::Cell<u64>,
    pub feed: Feed,
    choices: Vec<(String, output::OutputChoice)>,
    nonce: Option<String>,
    armed_until: Option<Instant>,
    current: Option<Live>,
    network: Option<network::Offer>,
    status: String,
    delivered: usize,
}
fn front(s: &Session) -> bool {
    !s.testing
        && !s.private_context()
        && s.call(json!({"type":"foreground"}))
            .is_ok_and(|v| v["active"] == true)
}
fn token() -> Result<String> {
    Ok(format!("{:016x}", local_ref()?))
}
impl Cable {
    pub fn active(&self) -> bool {
        self.current.is_some()
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.current
            .as_ref()
            .map(|c| c.check.min(c.until))
            .or(self.armed_until)
            .into_iter()
            .chain(self.network.as_ref().and_then(network::Offer::deadline))
            .min()
    }
    pub fn state(&self) -> Value {
        self.observation
            .set(self.observation.get().saturating_add(1));
        let items = self
            .choices
            .iter()
            .filter(|_| self.nonce.is_some())
            .map(|(id, item)| json!({"id":id,"name":item.label}))
            .collect::<Vec<_>>();
        let current = self.current.as_ref();
        let sent = current
            .map(|v| v.pipe.0.consumed.load(Ordering::Acquire))
            .unwrap_or(self.delivered);
        json!({"type":"cable","observation":self.observation.get().to_string(),
            "role":current.and_then(|v|v.remote.as_ref()).map(network::Remote::role),"items":items,"token":self.nonce,"network":self.network.as_ref().map(network::Offer::describe),"grant":self.network.as_ref().and_then(network::Offer::grant),"status":self.status,"active":self.active(),
            "job":current.map(|v|&v.job),"target":current.map(|v|&v.target),"phase":current.map(|v|&v.phase),
            "level":current.map(|v|v.volume),"ms":sent*15})
    }
    pub fn stop(&mut self, s: &Session, reason: &str) -> Option<Value> {
        let active = self.active() || self.armed_until.is_some();
        self.feed.revoke();
        let _ = self.feed.set(None);
        self.choices.clear();
        self.network = None;
        self.nonce = None;
        self.armed_until = None;
        if let Some(live) = self.current.take() {
            self.delivered = live.pipe.0.consumed.load(Ordering::Acquire);
            if live.remote.as_ref().is_none_or(|r| r.transmitting()) {
                let _ = s.call(json!({"type":"voice_cancel","job":live.job}));
            }
            drop(live);
        }
        if !active {
            return None;
        }
        self.status = reason.into();
        Some(self.state())
    }
    pub fn tick(&mut self, s: &Session) -> Option<Value> {
        if self.deadline().is_none_or(|t| Instant::now() < t) {
            return None;
        }
        let Some(current) = &mut self.current else {
            return self.stop(s, "设备列表已过期，请重新核对");
        };
        if current.revision != s.revision
            || !s.store.settings().is_ok_and(|(v, _)| v == s.revision)
            || !front(s)
            || current.until <= Instant::now()
            || current.output.as_ref().is_some_and(|v| !v.present())
            || !current.pipe.alive()
        {
            return self.stop(s, BAD);
        }
        if !current.pipe.renew() {
            return self.stop(s, BAD);
        }
        if let Some(remote) = current.remote.as_ref() {
            if (remote.active() || !remote.transmitting())
                && !remote.completed()
                && !current.pipe.present()
                && !(remote.transmitting() && current.pipe.waiting_ack())
            {
                return self.stop(s, BAD);
            }
            current.check = Instant::now() + Duration::from_millis(60);
            return self.check_remote(s);
        }
        if current.pipe.completed() {
            return self.stop(s, "声音已交给所选虚拟设备。请在接收软件确认效果。");
        }
        if !current.pipe.present() {
            return self.stop(s, "超过 300 毫秒未收到同段声音，已停止");
        }
        current.check = Instant::now() + Duration::from_millis(120);
        None
    }
    pub fn native(&mut self, s: &Session, msg: &Value) -> Option<Value> {
        let current = self.current.as_mut()?;
        if msg["job"] != current.job || msg["type"] != "capture" {
            return None;
        }
        if msg["phase"] == "cancelled" || !front(s) {
            return self.stop(s, BAD);
        }
        current.phase = msg["phase"].as_str().unwrap_or("unknown").to_string();
        current.volume = msg["level"].as_f64().unwrap_or(0.).clamp(0., 100.) as u64;
        self.status = msg["label"].as_str().unwrap_or("正在转接").to_string();
        Some(self.state())
    }

    pub fn handle(&mut self, s: &Session, r: &Value, busy: bool) -> Result<Option<Value>> {
        let generation = self.feed.1.load(Ordering::Acquire);
        let kind = r["type"].as_str().unwrap_or("");
        if kind == "cable_state" {
            if s.private_context() || !front(s) {
                return Err(OFF);
            }
            return Ok(Some(self.state()));
        }
        if kind == "cable_dismiss" {
            if let Some(offer) = &mut self.network {
                offer.dismiss(r["grant"].as_str());
            }
            return Ok(Some(self.state()));
        }
        if kind == "cable_stop" {
            self.stop(s, IDLE);
            return Ok(Some(self.state()));
        }
        if !matches!(
            kind,
            "cable_list" | "cable_start" | "cable_network" | "cable_plan" | "cable_link"
        ) {
            return Ok(None);
        }
        if busy
            || self.active()
            || r["confirmed"] != true
            || r["revision"] != s.revision
            || s.store.settings()?.0 != s.revision
            || !front(s)
        {
            return Err(OFF);
        }
        if matches!(kind, "cable_network" | "cable_plan" | "cable_link") {
            return self.network_request(s, kind, r, generation).map(Some);
        }
        if kind == "cable_list" {
            self.stop(s, IDLE);
            self.choices.clear();
            for item in output::list()? {
                self.choices.push((token()?, item));
            }
            self.nonce = Some(token()?);
            self.armed_until = Some(Instant::now() + Duration::from_secs(60));
            self.status = if self.choices.is_empty() {
                "没有找到可核对的虚拟输入设备。不会使用扬声器。"
            } else {
                "请核对接收软件已选择同一条虚拟音频通道。"
            }
            .into();
            return Ok(Some(self.state()));
        }
        if self.network.is_some()
            || self.armed_until.is_none_or(|t| Instant::now() >= t)
            || self.nonce.is_none()
            || r["token"] != json!(self.nonce)
        {
            return Err("设备列表已变化");
        }
        self.nonce = None;
        let choices = std::mem::take(&mut self.choices);
        let expires = self.armed_until.take().ok_or(OFF)?;
        self.status = "本机通道未开启，请重新检查虚拟设备。".into();
        let (_, choice) = choices.iter().find(|(id, _)| r["id"] == *id).ok_or(BAD)?;
        let job = token()?;
        let pipe = Pipe::new();
        self.feed.set(Some((job.clone(), pipe.clone())))?;
        let result = output::Output::open(choice, &pipe);
        let Ok(output) = result else {
            self.feed.set(None)?;
            return Err(BAD);
        };
        if !front(s)
            || !output.present()
            || !pipe.present()
            || generation != self.feed.1.load(Ordering::Acquire)
            || expires <= Instant::now()
        {
            self.feed.set(None)?;
            return Err(BAD);
        }
        if !pipe.renew() {
            self.feed.set(None)?;
            return Err(BAD);
        }
        self.current = Some(Live {
            job: job.clone(),
            target: choice.label.clone(),
            pipe,
            output: Some(output),
            remote: None,
            until: Instant::now() + Duration::from_secs(190),
            check: Instant::now() + Duration::from_millis(120),
            revision: s.revision,
            phase: "connecting".into(),
            volume: 0,
        });
        self.status = "准备连接遥控器。请等待提示再按下语音键。".into();
        if !s.store.settings().is_ok_and(|(v, _)| v == s.revision)
            || !front(s)
            || !s.inventory.current(r)
            || self.feed.1.load(Ordering::Acquire) != generation
            || s.call(json!({"type":"voice_start","source":"remote","job":job,"feed":true}))
                .is_err()
        {
            self.stop(s, BAD);
            return Err(BAD);
        }
        Ok(Some(self.state()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn packet(job: &str, n: usize) -> String {
        json!({"type":"audioPart","job":job,"sequence":n,"data":STANDARD.encode([7u8;480])})
            .to_string()
    }
    #[test]
    fn native_audio_never_reaches_view_and_old_jobs_cannot_supply_new_frames() -> Result<()> {
        let feed = Feed::default();
        let a = Pipe::new();
        let b = Pipe::new();
        feed.set(Some(("old".into(), a.clone())))?;
        assert!(feed.route(&packet("old", 0)));
        assert!(feed.route(&packet("new", 0)));
        assert_eq!(a.0.count.load(Ordering::Acquire), 1);
        feed.set(Some(("new".into(), b.clone())))?;
        assert!(!a.alive());
        assert!(feed.route(&packet("old", 1)));
        assert_eq!(b.0.count.load(Ordering::Acquire), 0);
        assert!(feed.route(&packet("new", 0)));
        assert!(feed.route(&packet("new", 0)));
        assert!(!b.alive());
        Ok(())
    }
    #[test]
    fn a_native_abort_is_immediate_even_when_disconnect_cleanup_is_delayed() -> Result<()> {
        let feed = Feed::default();
        let pipe = Pipe::new();
        feed.set(Some(("old".into(), pipe.clone())))?;
        for i in 0..8 {
            assert!(feed.route(&packet("old", i)));
        }
        assert!(feed.route(r#"{"type":"feedAbort","job":"old"}"#));
        assert!(!pipe.alive());
        let fresh = Pipe::new();
        feed.set(Some(("new".into(), fresh.clone())))?;
        assert!(feed.route(r#"{"type":"pcm","job":"new","data":"unwanted"}"#));
        assert!(!fresh.alive());
        assert!(!feed.route(r#"{"type":"pcm","job":"asr","data":"synthetic"}"#));
        Ok(())
    }

    #[test]
    fn gatt_cleanup_does_not_extend_the_lifetime_of_pending_audio() -> Result<()> {
        let pipe = Pipe::new();
        pipe.push(0, Frame([4; PACKET]))?;
        pipe.0.tail.store(true, Ordering::Release);
        pipe.0.heartbeat.store(4950, Ordering::Release);
        assert!(!pipe.fresh(5000, 10));
        pipe.0.consumed.store(1, Ordering::Release);
        assert!(pipe.fresh(5000, 10));
        assert!(!pipe.fresh(5500, 10));
        Ok(())
    }
    #[test]
    fn healthy_audio_and_network_do_not_renew_a_lost_foreground_grant() {
        let p = Pipe::new();
        assert!(p.renew_at(1));
        p.0.heartbeat.store(300, Ordering::Release);
        assert!(p.fresh(300, 299));
        assert!(!p.fresh(301, 300));
        assert!(!p.renew_at(301));
        assert!(!p.renew_at(302));
        assert!(!p.alive());
    }
    #[test]
    fn full_buffer_bad_size_or_wrong_tail_fails_closed() -> Result<()> {
        let pipe = Pipe::new();
        for i in 0..8 {
            pipe.push(i, Frame([1; PACKET]))?;
        }
        assert!(pipe.push(8, Frame([0; PACKET])).is_err());
        assert!(!pipe.alive());
        let pipe = Pipe::new();
        pipe.push(0, Frame([1; PACKET]))?;
        assert!(pipe.finish(2).is_err());
        assert!(Frame::from_text("bad").is_err());
        Ok(())
    }
}
