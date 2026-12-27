//! The foreground RC003 counter and the optional keyboard shortcut are
//! independent. A practice event can never reach the application action router.
use crate::session::Session;
use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use moteshift::storage::{Result, local_ref};
use moteshift_core::input::{Opening, Origin, opening};
use moteshift_core::practice::{Completion, Practice};
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

mod observation;
pub(crate) use observation::ObservationGate;
use observation::{ObservationEvent, completion, observation_event, stop_matches};

// Only fixed states from the native adapter can select a user-facing
// reason. A partial reply must never admit a trial or expose device text.
fn practice_ready(reply: Result<Value>) -> Result<()> {
    const FAILED: &str = "未确认本次验键，已停止观察";
    let value = reply.map_err(|_| FAILED)?;
    if value == json!({"ok":true}) {
        return Ok(());
    }
    if value["ok"] != false || value.as_object().is_none_or(|fields| fields.len() != 2) {
        return Err(FAILED);
    }
    Err(match value["reason"].as_str() {
        Some("occupied") => "轻遥内已有组件登记键盘输入。未替换原登记，可继续练习窗口按键。",
        Some("unknown") => "无法核实程序内的键盘登记。请退出轻遥后重新检查。",
        Some("front") => "当前窗口还不能开始观察。请回到轻遥并确认上一轮已停止。",
        Some("identity") => "无法核实遥控器的键盘和蓝牙设备组。请核对连接后再试。",
        Some("watch") => "设备变化通知不可用。请退出轻遥后重新检查。",
        Some("window") => "未能创建前台验键窗口。请退出轻遥后重新检查。",
        Some("registration") => "未能确认本轮的键盘登记。只保留窗口练习。",
        Some("timer") => "验键计时器不可用，未开始观察。",
        _ => FAILED,
    })
}

struct Counter {
    run: u64,
    id: u64,
    since: Instant,
    practice: Practice,
    double_ms: u16,
    device: u64,
}

struct Finished {
    counts: Counter,
    expires: Instant,
    config: u64,
    view: u64,
}
impl Finished {
    fn current(&self, s: &Session) -> bool {
        self.expires > Instant::now()
            && !s.private_context()
            && self.view == s.view
            && self.config == s.revision
            && s.inventory.unchanged(self.counts.device)
    }
}
/// A browser request cannot supply the contents, release result or source.
pub(crate) struct KeyReport {
    data: Value,
    until: Instant,
    device: u64,
}
impl KeyReport {
    pub(crate) fn into_parts(self) -> (Value, Instant, u64) {
        (self.data, self.until, self.device)
    }
}

struct Chord {
    open: HotKey,
    panic: HotKey,
    letter: String,
}

pub struct KeyEvent {
    epoch: u64,
    code: u32,
    down: bool,
    when: Instant,
    stamp: Option<String>,
}

impl KeyEvent {
    pub fn is_emergency(&self) -> bool {
        self.down
            && self.code == HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::F8).id()
    }
}

// Only sampled on the two edges of an opt-in foreground shortcut. No
// background watcher. Neither the native path nor instance leaves Rust.
#[derive(PartialEq, Eq)]
enum Source {
    Missing,
    Private,
    Known {
        label: String,
        id: String,
        instance: String,
    },
}
impl Source {
    fn read(s: &Session, stamp: Option<&str>) -> Self {
        if s.private_context() || s.testing {
            return Self::Missing;
        }
        s.call(json!({"type":"keyContext"}))
            .map_or(Self::Missing, |record| {
                Self::from_record(&record, &s.preferences.private_apps).at_edge(stamp)
            })
    }
    fn from_record(info: &Value, private: &[String]) -> Self {
        let name = info["name"].as_str().unwrap_or("");
        let identity = info["identity"].as_str().unwrap_or("");
        let instance = info["instance"].as_str().unwrap_or("");
        if private.iter().any(|entry| {
            let entry = entry.trim().to_lowercase();
            !entry.is_empty()
                && (entry == identity.to_lowercase()
                    || entry == name.to_lowercase()
                    || entry == format!("{}.exe", name.to_lowercase()))
        }) {
            return Self::Private;
        }
        if name.trim().is_empty()
            || name.len() > 160
            || name.chars().any(|c| {
                c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
            })
            || identity.is_empty()
            || instance.is_empty()
            || instance.len() > 120
        {
            return Self::Missing;
        }
        let hash = ring::digest::digest(&ring::digest::SHA256, identity.as_bytes());
        let id: String = hash.as_ref().iter().map(|n| format!("{n:02x}")).collect();
        Self::Known {
            id,
            label: name.into(),
            instance: instance.into(),
        }
    }

    fn at_edge(self, stamp: Option<&str>) -> Self {
        match &self {
            Self::Known { instance, .. } if Some(instance.as_str()) != stamp => Self::Missing,
            _ => self,
        }
    }
    fn evidence(self) -> Origin<Self> {
        match self {
            Self::Missing => Origin::Unknown,
            Self::Private => Origin::Private,
            Self::Known { .. } => Origin::App(self),
        }
    }
    fn resolve(self, other: Self, restricted: bool) -> Result<Option<Value>> {
        match opening(self.evidence(), other.evidence(), restricted) {
            Opening::Suppress => Err("来源不明，取消唤起"),
            Opening::Private => Ok(Some(json!({"private":true}))),
            Opening::General => Ok(None),
            Opening::Profile(Self::Known { id, label, .. }) => {
                let activation = format!("{:016x}", local_ref()?);
                Ok(Some(json!({"id":id,"name":label,"activation":activation})))
            }
            Opening::Profile(_) => Err("来源无法核对"),
        }
    }
    #[cfg(test)]
    fn pair(self, other: Self) -> Option<Value> {
        self.resolve(other, false).ok().flatten()
    }
}
struct Press {
    at: Instant,
    view: u64,
    revision: u64,
    source: Source,
}

#[derive(Default)]
pub struct Keys {
    observer: Option<Counter>,
    last: Option<Finished>,
    enabled: Option<Chord>,
    system: Option<GlobalHotKeyManager>,
    revision: Arc<AtomicU64>,
    open_code: Arc<AtomicU64>,
    press: Option<Press>,
    release_uncertain: bool,
    shortcut_uncertain: bool,
    context: Option<Value>,
}

fn foreground(s: &Session) -> Result<()> {
    if s.testing || s.private_context() || s.call(json!({"type":"foreground"}))?["active"] != true {
        return Err("请在未锁定的轻遥前台操作");
    }
    Ok(())
}

impl Keys {
    pub fn listen(&self, notify: impl Fn(KeyEvent) + Send + Sync + 'static) {
        let revision = self.revision.clone();
        let open = self.open_code.clone();
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            let when = Instant::now();
            let epoch = revision.load(Ordering::Acquire);
            // Before queueing, obtain only an opaque process stamp. Native
            // dispatch refuses non-owner threads. Missing evidence cannot
            // later be replaced with the identity of a different foreground app.
            let stamp = if epoch != 0 && u64::from(e.id()) == open.load(Ordering::Acquire) {
                crate::session::native(json!({"type":"keyStamp"}))
                    .ok()
                    .and_then(|r| {
                        r["instance"]
                            .as_str()
                            .filter(|v| !v.is_empty() && v.len() <= 120)
                            .map(str::to_owned)
                    })
            } else {
                None
            };
            notify(KeyEvent {
                epoch,
                code: e.id(),
                down: e.state() == HotKeyState::Pressed,
                when,
                stamp,
            });
        }));
    }

    pub fn forget_context(&mut self) {
        self.press = None;
        self.context = None;
    }
    pub fn has_context(&self) -> bool {
        self.context.is_some()
    }
    pub fn profile(&self) -> Value {
        json!({"type":"keyProfile","profile":self.context})
    }

    // Comparing both maps also catches deletion of a different app's
    // settings when a stale editor sends an incomplete preference snapshot.
    fn validate_bindings(&self, s: &Session, r: &Value) -> Result<()> {
        let before = &s.preferences.bindings;
        let after = &r["preferences"]["bindings"];
        let next = after.as_object().ok_or("缺少键位设置")?;
        let keys = before.keys().chain(next.keys());
        for key in keys {
            let app = key
                .strip_prefix("preset-v1:")
                .unwrap_or(key)
                .split(':')
                .next()
                .and_then(|id| id.strip_prefix("app-"));
            let Some(app) = app else { continue };
            if before.get(key).map(String::as_str) == next.get(key).and_then(Value::as_str) {
                continue;
            }
            let valid = self.context.as_ref().is_some_and(|c| {
                c["id"] == app
                    && c["activation"]
                        .as_str()
                        .is_some_and(|tag| !tag.is_empty() && r["sourceActivation"] == tag)
            });
            if !valid
                || s.private_context()
                || r["revision"] != s.revision
                || r["preferences"]["private_apps"] != json!(s.preferences.private_apps)
            {
                return Err("来源应用已变更，请从原应用重新唤起后再调整键位");
            }
        }
        Ok(())
    }

    pub fn matches(&self, run: u64) -> bool {
        self.observer.as_ref().is_some_and(|o| o.run == run)
    }
    pub fn in_use(&self) -> bool {
        self.enabled.is_some()
            || self.shortcut_uncertain
            || self.release_uncertain
            || self.observer.is_some()
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.observer
            .as_ref()
            .map(|o| o.since + Duration::from_secs(60))
    }

    pub fn hot(
        &mut self,
        event: KeyEvent,
        session: &Session,
        allow_open: bool,
    ) -> Option<&'static str> {
        let binding = self.enabled.as_ref()?;
        if self.revision.load(Ordering::Acquire) != event.epoch {
            return None;
        }
        if binding.panic.id() == event.code && event.down {
            self.press = None;
            return Some("emergency");
        }
        if !allow_open
            || event.when.elapsed() > Duration::from_millis(800)
            || session.locked
            || self.observer.is_some()
            || binding.open.id() != event.code
        {
            self.press = None;
            return None;
        }
        if event.down {
            if self.press.is_none() {
                self.press = Some(Press {
                    at: event.when,
                    view: session.view,
                    revision: session.revision,
                    source: Source::read(session, event.stamp.as_deref()),
                });
            }
            None
        } else {
            let down = self.press.take()?;
            if event.when < down.at
                || down.at.elapsed() >= Duration::from_secs(3)
                || down.view != session.view
                || down.revision != session.revision
            {
                return None;
            }
            self.context = None;
            let restricted =
                !session.private_context() && !session.preferences.private_apps.is_empty();
            let Ok(profile) = down
                .source
                .resolve(Source::read(session, event.stamp.as_deref()), restricted)
            else {
                return Some("uncertain");
            };
            self.context = profile;
            Some("home")
        }
    }

    fn confirm_shortcuts(&mut self, released: bool) -> Result<()> {
        // Practice and system hotkeys have unrelated registrations. An
        // uncertain hotkey release can only be cleared by actually exiting.
        self.shortcut_uncertain |= !released;
        if self.shortcut_uncertain {
            return Err("快捷键未确认释放，请退出轻遥");
        }
        Ok(())
    }

    fn shortcuts(&mut self, s: &Session, letter: &str) -> Result<()> {
        self.confirm_shortcuts(true)?;
        if letter == "off" {
            return self.disable();
        }
        foreground(s)?;
        if self.enabled.is_some() {
            return Err("请先停用原快捷键");
        }
        let key = match letter {
            "M" => Code::KeyM,
            "J" => Code::KeyJ,
            "K" => Code::KeyK,
            _ => return Err("快捷键不在允许列表"),
        };
        let mods = Modifiers::CONTROL | Modifiers::SHIFT;
        let open = HotKey::new(Some(mods), key);
        let panic = HotKey::new(Some(mods), Code::F8);
        if self.system.is_none() {
            self.system = Some(GlobalHotKeyManager::new().map_err(|_| "无法注册系统快捷键")?);
        }
        let manager = self.system.as_ref().ok_or("快捷键未就绪")?;
        let epoch = local_ref()?;
        manager
            .register(open)
            .map_err(|_| "唤起快捷键不可用，请尝试其他组合")?;
        if manager.register(panic).is_err() {
            if manager.unregister(open).is_err() {
                self.system = None;
                return self.confirm_shortcuts(false);
            }
            return Err("急停快捷键已占用，未启用本组快捷键");
        }
        self.press = None;
        self.enabled = Some(Chord {
            open,
            panic,
            letter: letter.to_string(),
        });
        self.open_code
            .store(u64::from(open.id()), Ordering::Release);
        self.revision.store(epoch, Ordering::Release);
        Ok(())
    }

    pub fn disable(&mut self) -> Result<()> {
        self.revision.store(0, Ordering::Release);
        self.open_code.store(0, Ordering::Release);
        self.press = None;
        let released = self.enabled.take().is_none_or(|binding| {
            self.system.take().is_some_and(|manager| {
                let open = manager.unregister(binding.open);
                let panic = manager.unregister(binding.panic);
                open.is_ok() && panic.is_ok()
            })
        });
        self.confirm_shortcuts(released)
    }

    pub fn purge_counts(&mut self) {
        self.last = None;
    }
    pub fn counts_deadline(&self) -> Option<Instant> {
        self.last.as_ref().map(|v| v.expires)
    }
    pub fn expire_counts(&mut self, s: &Session) {
        if self.last.as_ref().is_some_and(|v| !v.current(s)) {
            self.purge_counts();
        }
    }
    fn readback(&self, s: &Session, r: &Value) -> Option<Value> {
        let last = self.last.as_ref().filter(|l| {
            l.current(s)
                && r["run"] == l.counts.run
                && r["epoch"].as_str() == Some(format!("{:016x}", l.counts.id).as_str())
        })?;
        let mut reply = Self::snapshot(&last.counts, "已停止观察", false, None);
        // Never restart the original deadline on a read or a lost reply.
        let remaining = last
            .expires
            .checked_duration_since(Instant::now())?
            .as_millis();
        if remaining == 0 || !last.current(s) {
            return None;
        }
        reply["remaining"] = json!(remaining);
        reply["reviewable"] = json!(true);
        Some(reply)
    }
    pub fn report(&self, s: &Session, r: &Value) -> Result<KeyReport> {
        let stale = "验键结果已经失效，请重新观察";
        let sample = self.last.as_ref().ok_or(stale)?;
        let counter = &sample.counts;
        if !sample.current(s)
            || self.observer.is_some()
            || self.release_uncertain
            || counter.practice.active()
            || r["run"] != counter.run
            || r["epoch"].as_str() != Some(format!("{:016x}", counter.id).as_str())
            || r["revision"] != sample.config
            || s.store.settings()?.0 != s.revision
        {
            return Err(stale);
        }
        let rows = counter
            .practice
            .rows()
            .map(|(key, n)| {
                json!({
                    "position":key,"pressed":n.presses,"paired":n.pairs,"repeat":n.repeated,
                    "held_long":n.long,"missing_down":n.orphan,"missing_up":n.unmatched()
                })
            })
            .collect::<Vec<_>>();
        let data = json!({"schema":1,"kind":"practice","source":"selected_hid","rows":rows});
        Ok(KeyReport {
            data,
            until: sample.expires,
            device: counter.device,
        })
    }
    /// A refused start never becomes a finished observation. A prior
    /// summary keeps its original deadline only after confirmed cleanup.
    fn start_result(
        &mut self,
        s: &Session,
        observer: Counter,
        ready: Result<()>,
        gate: Option<&ObservationGate>,
        release: impl FnOnce() -> bool,
    ) -> Result<Value> {
        let data = Self::snapshot(&observer, "60 秒只读核对中", true, None);
        // Admission and publication must agree. A discard during native
        // startup releases the observer before the host can reply "active".
        if ready.is_err() || !gate.is_some_and(|g| g.publish(&data)) {
            self.press = None;
            self.release_uncertain |= !release();
            if self.release_uncertain {
                self.purge_counts();
                return Err("未确认停止，请退出轻遥");
            }
            self.expire_counts(s);
            ready?;
            return Err("本次验键被取消，已停止观察");
        }
        self.purge_counts();
        self.observer = Some(observer);
        Ok(data)
    }

    pub fn stop_requested(&mut self, s: &Session, gate: &ObservationGate) -> Option<Value> {
        self.observer.as_ref()?;
        let (run, discard) = gate.pending()?;
        if !self.matches(run) {
            return None;
        }
        self.close(s, "练习已经结束", !discard)
    }
    pub fn stop(&mut self, s: &Session, reason: &str) -> Option<Value> {
        self.close(s, reason, false)
    }
    pub fn end_observation(&mut self, s: &Session, reason: &str) -> Option<Value> {
        self.close(s, reason, true)
    }
    fn close(&mut self, s: &Session, reason: &str, review: bool) -> Option<Value> {
        self.press = None;
        let current = self.observer.take()?;
        let mut request = json!({"type":"practiceStop"});
        if review && !s.private_context() && s.inventory.unchanged(current.device) {
            request["epoch"] = json!(format!("{:016x}", current.id));
        }
        let receipt = s.call(request).unwrap_or(Value::Null);
        let outcome = completion(review, &receipt);
        let message = if review && outcome == Completion::Interrupted {
            "观察条件已变化，已停止。本轮不能导出。"
        } else {
            reason
        };
        Some(self.finish(s, current, message, outcome))
    }
    fn finish(
        &mut self,
        s: &Session,
        mut current: Counter,
        reason: &str,
        outcome: Completion,
    ) -> Value {
        let ok = outcome != Completion::Uncertain;
        self.release_uncertain |= !ok;
        let eligible = current.practice.finish(
            outcome,
            !self.release_uncertain
                && !s.private_context()
                && s.inventory.unchanged(current.device),
        );
        let mut result = Self::snapshot(
            &current,
            if ok {
                reason
            } else {
                "未确认已停止，请退出轻遥"
            },
            false,
            None,
        );
        result["uncertain"] = json!(self.release_uncertain);
        let eligible = eligible && s.inventory.unchanged(current.device);
        result["reviewable"] = json!(eligible);
        if !eligible {
            result["gap"] = Value::Null;
        }
        self.last = eligible.then(|| Finished {
            counts: current,
            view: s.view,
            config: s.revision,
            expires: Instant::now() + Duration::from_secs(90),
        });
        result
    }

    pub fn native(&mut self, s: &Session, r: &Value) -> Option<Value> {
        let current = self.observer.as_ref()?;
        if r["epoch"]
            .as_str()
            .and_then(|v| u64::from_str_radix(v, 16).ok())
            != Some(current.id)
        {
            return None;
        }
        let front = foreground(s).is_ok();
        let event = observation_event(
            r["type"].as_str()?,
            s.inventory.unchanged(current.device),
            front,
            current.since.elapsed(),
        );
        match event {
            ObservationEvent::Lost => return self.stop(s, "前台或设备已变化，已停止观察"),
            ObservationEvent::NativeEnd => {
                return self.end_observation(s, r["reason"].as_str().unwrap_or("观察已停止"));
            }
            ObservationEvent::Timeout => return self.end_observation(s, "一分钟已到，观察已停止"),
            ObservationEvent::Ignore => return None,
            ObservationEvent::Input => {}
        }
        let current = self.observer.as_mut()?;
        let key = r["key"].as_str()?;
        if current
            .practice
            .observe(current.id, r["ms"].as_u64()?, key, r["down"].as_bool()?)
            .is_none()
        {
            return if current.practice.active() {
                None
            } else {
                self.stop(s, "设备事件顺序或时限异常，本次已停止")
            };
        }
        let report = Self::snapshot(current, "只读核对中", true, Some(key));
        if !s.inventory.unchanged(current.device) {
            return self.stop(s, "设备已变化，已停止观察");
        }
        Some(report)
    }

    fn snapshot(counter: &Counter, label: &str, on: bool, last: Option<&str>) -> Value {
        let rows:Vec<_>=counter.practice.rows().map(|(key,n)|json!({"key":key,"press":n.presses,"pairs":n.pairs,
            "repeats":n.repeated,"orphan":n.orphan,"hold":n.long,"duration":n.duration,"held":n.held()})).collect();
        let totals = counter.practice.summary();
        let events = totals.presses + totals.repeats + totals.pairs + totals.missing_down;
        let recent = counter.practice.recent_gap();
        let gap = recent.map(|(key, ms)| json!({"key":key,"ms":ms,"limit":counter.double_ms}));
        let key = recent.map(|(position, _)| position).or(last);
        json!({"type":"practice","active":on,"label":label,"rows":rows,"key":key,"gap":gap,"epoch":format!("{:016x}",counter.id),
           "run":counter.run,"sequence":events*2+u64::from(!on),
           "summary":{"positions":totals.positions,"pressed":totals.presses,"paired":totals.pairs,"repeats":totals.repeats,
           "long":totals.long,"missingUp":totals.missing_up,"missingDown":totals.missing_down}})
    }

    pub fn handle(
        &mut self,
        s: &Session,
        r: &Value,
        capturing: bool,
        gate: Option<&ObservationGate>,
        live: impl Fn() -> bool,
    ) -> Result<Option<Value>> {
        let kind = r["type"].as_str().unwrap_or("");
        if kind == "save" {
            self.validate_bindings(s, r)?;
        }
        if matches!(
            kind,
            "lock"
                | "private"
                | "emergency"
                | "save"
                | "rollback"
                | "import_apply"
                | "voice_start"
                | "voice_retake"
        ) {
            self.stop(s, "上下文已变化，停止观察");
            self.purge_counts();
            if matches!(kind, "lock" | "private" | "rollback" | "import_apply")
                || kind == "save"
                    && r["preferences"]["private_apps"] != json!(s.preferences.private_apps)
            {
                self.forget_context();
            }
        }
        let value = match kind {
            "key_profile" => self.profile(),
            "shortcut_state" if self.shortcut_uncertain => json!({"value":"uncertain"}),
            "shortcut_state" => {
                json!({"value":self.enabled.as_ref().map(|v|v.letter.as_str()).unwrap_or("off")})
            }
            "shortcut_save" => {
                if r["confirmed"] != true {
                    return Err("请明确选择快捷键");
                }
                self.shortcuts(s, r["value"].as_str().ok_or("请选择快捷键")?)?;
                json!({"value":self.enabled.as_ref().map(|v|v.letter.as_str()).unwrap_or("off")})
            }
            "practice_start" => {
                if !live() {
                    return Err("验键已取消");
                }
                if self.release_uncertain {
                    return Err("上次未确认释放，请退出轻遥");
                }
                foreground(s)?;
                if capturing || self.observer.is_some() || r["confirmed"] != true {
                    return Err("请先完成当前操作");
                }
                let run = r["run"]
                    .as_u64()
                    .filter(|id| *id > 0)
                    .ok_or("没有当前练习编号")?;
                let id = local_ref()?;
                let practice = Practice::new(id, u64::from(s.preferences.hold_ms))
                    .ok_or("请先核对长按时限")?;
                let device = s.call(json!({"type":"device"}))?;
                if device["matched"] != true {
                    return Err("未找到唯一的遥控器，请保持一只连接");
                }
                if device["read"] == false {
                    return Err("读键权限未开启，请在设置中检查输入监控");
                }
                let permitted = || foreground(s).is_ok() && s.inventory.current(r) && live();
                if !permitted() {
                    return Err("设备或前台已变化，未开始验键");
                }
                let started = Instant::now();
                let accepted = practice_ready(
                    s.call(json!({"type":"practiceStart","epoch":format!("{id:016x}")})),
                )
                .and_then(|()| {
                    permitted()
                        .then_some(())
                        .ok_or("设备或前台已变化，已停止观察")
                });
                let observer = Counter {
                    run,
                    id,
                    since: started,
                    device: s.inventory.stamp(),
                    double_ms: s.preferences.double_ms,
                    practice,
                };
                self.start_result(s, observer, accepted, gate, || {
                    s.call(json!({"type":"practiceStop"}))
                        .is_ok_and(|v| v["ok"] == true)
                })?
            }
            "practice_forget" => {
                if self.last.as_ref().is_some_and(|l| {
                    r["run"] == l.counts.run
                        && r["epoch"].as_str() == Some(format!("{:016x}", l.counts.id).as_str())
                }) {
                    self.last = None;
                }
                Value::Null
            }
            "practice_stop" => {
                let same = self
                    .observer
                    .as_ref()
                    .is_some_and(|c| stop_matches(r, c.run, &format!("{:016x}", c.id)));
                if r["discard"] == true {
                    if same {
                        self.stop(s, "已停止观察");
                    }
                    if self.last.as_ref().is_some_and(|p| {
                        stop_matches(r, p.counts.run, &format!("{:016x}", p.counts.id))
                    }) {
                        self.purge_counts();
                    }
                    json!({"uncertain":self.release_uncertain})
                } else if same {
                    self.end_observation(s, "已停止观察").unwrap_or(Value::Null)
                } else {
                    self.readback(s, r)
                        .unwrap_or_else(|| json!({"uncertain":self.release_uncertain}))
                }
            }
            "practice_summary" if !s.private_context() => {
                self.readback(s, r).unwrap_or(Value::Null)
            }
            _ => return Ok(None),
        };
        Ok(Some(value))
    }
}

#[cfg(test)]
fn sample_counter(s: &Session) -> Result<Counter> {
    let mut practice = Practice::new(81, 500).ok_or("sample")?;
    for (t, key, down) in [
        (10, "ok", true),
        (20, "ok", true),
        (620, "ok", false),
        (650, "up", false),
        (810, "left", true),
    ] {
        practice.observe(81, t, key, down).ok_or("counter")?;
    }
    Ok(Counter {
        run: 42,
        id: 81,
        since: Instant::now(),
        device: s.inventory.stamp(),
        double_ms: s.preferences.double_ms,
        practice,
    })
}
#[cfg(test)]
pub(crate) fn sample_report(s: &Session) -> Result<KeyReport> {
    let mut keys = Keys::default();
    keys.finish(
        s,
        sample_counter(s)?,
        "sensitive title",
        Completion::Verified,
    );
    keys.report(
        s,
        &json!({"revision":s.revision,"run":42,"epoch":"0000000000000051"}),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use moteshift::storage::Store;
    #[test]
    fn uncertain_hotkeys_are_neither_a_fresh_start_nor_an_idle_workspace() {
        let mut keys = Keys::default();
        assert!(!keys.in_use() && keys.disable().is_ok());
        assert!(keys.confirm_shortcuts(false).is_err());
        for _ in 0..2 {
            keys.purge_counts();
            assert!(!keys.release_uncertain);
            assert!(keys.in_use() && keys.disable().is_err());
            assert!(keys.confirm_shortcuts(true).is_err());
        }
        assert!(keys.in_use());
    }
    #[test]
    fn only_an_explicit_start_admits_practice_and_failure_text_is_fixed() {
        assert_eq!(practice_ready(Ok(json!({"ok":true}))), Ok(()));
        for (reason, kind) in [
            ("occupied", "未替换"),
            ("unknown", "无法核实"),
            ("front", "窗口"),
            ("identity", "设备组"),
            ("watch", "设备变化通知"),
            ("window", "创建"),
            ("registration", "本轮"),
            ("timer", "计时器"),
        ] {
            assert!(
                practice_ready(Ok(json!({"ok":false,"reason":reason})))
                    .is_err_and(|s| s.contains(kind))
            );
        }
        for reply in [
            Err("private"),
            Ok(json!({"ok":true,"reason":"occupied"})),
            Ok(json!({"ok":"true"})),
            Ok(json!({"ok":false,"reason":"private"})),
            Ok(json!({"ok":false,"reason":"occupied","details":"private"})),
        ] {
            assert_eq!(practice_ready(reply), Err("未确认本次验键，已停止观察"));
        }
    }

    #[test]
    fn a_refusal_never_hides_a_failed_release() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mote-slot-{}", local_ref()?));
        let s = Session::new(Store::open(&dir)?, true)?;
        for released in [true, false] {
            let mut keys = Keys::default();
            let why = practice_ready(Ok(json!({"ok":false,"reason":"occupied"})));
            let result = keys.start_result(&s, sample_counter(&s)?, why, None, || released);
            assert_eq!(
                result,
                Err(if released {
                    why.err().ok_or("fixture")?
                } else {
                    "未确认停止，请退出轻遥"
                })
            );
            assert_eq!(keys.release_uncertain, !released);
            assert!(keys.observer.is_none() && keys.last.is_none());
        }
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|_| "fixture")
    }

    #[test]
    fn native_success_followed_by_discard_must_release_before_reply() -> Result<()> {
        let path = std::env::temp_dir().join(format!("mote-cancel-start-{}", local_ref()?));
        let s = Session::new(Store::open(&path)?, true)?;
        for released in [true, false] {
            let mut keys = Keys::default();
            let gate = ObservationGate::default();
            let start =
                json!({"type":"practice_start","run":42,"confirmed":true,"inventory":"1","seq":1});
            gate.incoming(&start, true);
            assert!(gate.admit(&start, true));
            let ready = gate.live(42);
            assert!(gate.incoming(
                &json!({"type":"practice_stop","run":42,"discard":true}),
                false
            ));
            let mut calls = 0;
            let result = keys.start_result(
                &s,
                sample_counter(&s)?,
                ready.then_some(()).ok_or("fixture"),
                Some(&gate),
                || {
                    calls += 1;
                    released
                },
            );
            assert!(result.is_err());
            assert_eq!(calls, 1);
            assert_eq!(keys.release_uncertain, !released);
            assert!(keys.observer.is_none() && keys.last.is_none());
        }
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "fixture")
    }

    #[test]
    fn delayed_interruption_cannot_be_promoted_to_expiry() -> Result<()> {
        let path = std::env::temp_dir().join(format!("mote-stops-{}", local_ref()?));
        let s = Session::new(Store::open(&path)?, true)?;
        let done = json!({"ok":true,"reviewable":true});
        for (requested, receipt, expected) in [
            (true, done.clone(), Completion::Verified),
            (false, done, Completion::Interrupted),
            (
                true,
                json!({"ok":true,"reviewable":false}),
                Completion::Interrupted,
            ),
            (true, json!({"ok":true}), Completion::Interrupted),
            (
                true,
                json!({"ok":true,"reviewable":"true"}),
                Completion::Interrupted,
            ),
            (
                true,
                json!({"ok":false,"reviewable":true}),
                Completion::Uncertain,
            ),
            (true, Value::Null, Completion::Uncertain),
        ] {
            let mut keys = Keys::default();
            let mut c = sample_counter(&s)?;
            c.since = Instant::now() - Duration::from_millis(60010);
            let result = completion(requested, &receipt);
            assert_eq!(result, expected);
            let reply = keys.finish(&s, c, "test", result);
            assert_eq!(reply["reviewable"], expected == Completion::Verified);
            assert_eq!(reply["uncertain"], expected == Completion::Uncertain);
            assert_eq!(keys.last.is_some(), expected == Completion::Verified);
        }
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "fixture")
    }
    #[test]
    fn same_run_different_epoch_cannot_stop_or_forget_a_sample() -> Result<()> {
        let path = std::env::temp_dir().join(format!("mote-epoch-{}", local_ref()?));
        let s = Session::new(Store::open(&path)?, true)?;
        let mut keys = Keys {
            observer: Some(sample_counter(&s)?),
            ..Keys::default()
        };
        for discard in [true, false] {
            let old = json!({"type":"practice_stop","run":42,"epoch":"0000000000000050","discard":discard});
            keys.handle(&s, &old, false, None, || true)?;
            assert!(keys.matches(42));
        }
        s.inventory.changes.announce();
        let edge = json!({"type":"practiceInput","epoch":"0000000000000051","key":"left","down":false,"ms":840});
        let result = keys.native(&s, &edge).ok_or("missing stop")?;
        assert_eq!(result["active"], false);
        assert_eq!(result["reviewable"], false);
        assert_eq!(result["summary"]["paired"], 1);
        assert!(keys.last.is_none() && !keys.matches(42));
        drop(keys);
        let mut s = s;
        s.inventory.pending();
        let mut keys = Keys::default();
        keys.finish(&s, sample_counter(&s)?, "done", Completion::Verified);
        for discard in [true, false] {
            let old = json!({"type":"practice_stop","run":42,"epoch":"0000000000000050","discard":discard});
            let reply = keys
                .handle(&s, &old, false, None, || true)?
                .ok_or("reply")?;
            assert!(reply.get("rows").is_none() && keys.last.is_some());
        }
        keys.handle(
            &s,
            &json!({"type":"practice_stop","run":42,"epoch":"0000000000000051","discard":true}),
            false,
            None,
            || true,
        )?;
        assert!(keys.last.is_none());
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "fixture")
    }

    #[test]
    fn short_press_gap_stays_in_the_current_observation_only() -> Result<()> {
        let path = std::env::temp_dir().join(format!("mote-key-gap-{}", local_ref()?));
        let s = Session::new(Store::open(&path)?, true)?;
        let make = || -> Result<Counter> {
            let mut c = sample_counter(&s)?;
            c.practice = Practice::new(c.id, 500).ok_or("test")?;
            c.double_ms = 235;
            for (ms, down) in [(20, true), (70, false), (305, true)] {
                c.practice.observe(c.id, ms, "ok", down).ok_or("input")?;
            }
            assert!(Keys::snapshot(&c, "test", true, Some("ok"))["gap"].is_null());
            c.practice
                .observe(c.id, 385, "ok", false)
                .ok_or("release")?;
            Ok(c)
        };
        let mut keys = Keys::default();
        let counter = make()?;
        let expected = json!({"key":"ok","ms":235,"limit":235});
        assert_eq!(
            Keys::snapshot(&counter, "test", true, Some("ok"))["gap"],
            expected
        );
        let end = keys.finish(&s, counter, "done", Completion::Verified);
        assert_eq!(end["gap"], expected);
        assert_eq!(end["key"], "ok");
        let req = json!({"type":"practice_summary","revision":s.revision,"run":42,"epoch":"0000000000000051"});
        let copy = keys
            .handle(&s, &req, false, None, || true)?
            .ok_or("snapshot")?;
        assert_eq!(copy["gap"], expected);
        assert!(
            copy["remaining"]
                .as_u64()
                .is_some_and(|ms| (1..=90000).contains(&ms))
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        keys.last.as_mut().ok_or("missing result")?.expires = deadline;
        let mut late = req.clone();
        late["type"] = json!("practice_stop");
        for query in [&req, &late] {
            let response = keys
                .handle(&s, query, false, None, || true)?
                .ok_or("no result")?;
            assert!(
                response["remaining"]
                    .as_u64()
                    .is_some_and(|ms| (1..=5000).contains(&ms))
            );
            assert_eq!(keys.counts_deadline(), Some(deadline));
        }
        let (data, _, _) = keys.report(&s, &req)?.into_parts();
        assert!(
            !data.to_string().contains("235")
                && !data.to_string().contains("gap")
                && !data.to_string().contains("remaining")
        );
        keys.last.as_mut().ok_or("missing result")?.expires = Instant::now();
        for query in [&req, &late] {
            let reply = keys
                .handle(&s, query, false, None, || true)?
                .ok_or("no reply")?;
            assert!(reply.get("remaining").is_none() && reply.get("rows").is_none());
        }
        assert!(keys.finish(&s, make()?, "interrupted", Completion::Interrupted)["gap"].is_null());
        assert!(keys.last.is_none());
        let replaced = make()?;
        s.inventory.changes.announce();
        assert!(keys.finish(&s, replaced, "stale", Completion::Verified)["gap"].is_null());
        assert!(keys.finish(&s, make()?, "uncertain", Completion::Uncertain)["gap"].is_null());
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "fixture")
    }
    #[test]
    fn source_requires_both_edges_and_privacy_overrides_identity() {
        let app =
            |path: &str, stamp: &str| json!({"name":"Editor","identity":path,"instance":stamp});
        let a = app("synthetic-a", "process-1");
        let b = app("synthetic-b", "process-1");
        let restart = app("synthetic-a", "process-2");
        let read = |v: &Value| Source::from_record(v, &[]);
        assert!(
            read(&a)
                .at_edge(Some("other-process"))
                .pair(read(&a))
                .is_none()
        );
        assert!(read(&a).at_edge(None).pair(read(&a)).is_none());
        assert!(read(&a).at_edge(Some("process-1")).pair(read(&a)).is_some());
        let current = read(&a).pair(read(&a)).unwrap_or_default();
        assert_eq!(current["name"], "Editor");
        assert_eq!(current["id"].as_str().map(str::len), Some(64));
        assert!(
            !current.to_string().contains("synthetic-a")
                && !current.to_string().contains("process-1")
        );
        let next = read(&restart).pair(read(&restart)).unwrap_or_default();
        assert_eq!(current["id"], next["id"]);
        assert_ne!(current["activation"], next["activation"]);
        for other in [b, restart, app("synthetic-a", ""), Value::Null] {
            assert!(read(&a).pair(read(&other)).is_none() && read(&other).pair(read(&a)).is_none());
        }
        for name in ["editor", "Editor.exe", "SYNTHETIC-A"] {
            let protected = || Source::from_record(&a, &[name.into()]);
            let private = Some(json!({"private":true}));
            assert_eq!(protected().pair(read(&a)), private);
            assert_eq!(Source::Missing.pair(protected()), private);
        }
    }

    #[test]
    fn starting_another_practice_replaces_only_a_confirmed_previous_result() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mote-practice-{}", local_ref()?));
        let mut s = Session::new(Store::open(&dir)?, true)?;
        let mut keys = Keys::default();
        let another = |s: &Session| -> Result<Counter> {
            let mut trial = sample_counter(s)?;
            trial.run = 43;
            trial.id = 82;
            trial.practice = Practice::new(82, 500).ok_or("fixture")?;
            Ok(trial)
        };
        let request = json!({"revision":s.revision,"run":42,"epoch":"0000000000000051"});
        keys.finish(&s, sample_counter(&s)?, "sample", Completion::Verified);
        let deadline = keys.counts_deadline();
        assert!(
            keys.start_result(&s, another(&s)?, Err("fixture"), None, || true)
                .is_err()
        );
        assert!(keys.observer.is_none() && !keys.release_uncertain);
        assert_eq!(keys.counts_deadline(), deadline);
        assert!(keys.report(&s, &request).is_ok());
        let stopped = json!({"type":"practice_stop","run":43,"discard":true});
        keys.handle(&s, &stopped, false, None, || true)?;
        assert_eq!(keys.counts_deadline(), deadline);
        assert!(keys.report(&s, &request).is_ok());
        s.end_view();
        assert!(
            keys.start_result(&s, another(&s)?, Err("fixture"), None, || true)
                .is_err()
        );
        assert!(keys.last.is_none());

        keys.finish(&s, sample_counter(&s)?, "sample", Completion::Verified);
        keys.last.as_mut().ok_or("fixture")?.expires = Instant::now();
        assert!(
            keys.start_result(&s, another(&s)?, Err("fixture"), None, || true)
                .is_err()
        );
        assert!(keys.last.is_none());

        keys.finish(&s, sample_counter(&s)?, "sample", Completion::Verified);
        let gate = ObservationGate::default();
        let start =
            json!({"type":"practice_start","run":43,"confirmed":true,"inventory":"1","seq":1});
        gate.incoming(&start, true);
        assert!(gate.admit(&start, true));
        let next = keys.start_result(&s, another(&s)?, Ok(()), Some(&gate), || {
            panic!("unexpected release")
        })?;
        assert!(keys.last.is_none() && keys.matches(43));
        assert_eq!(next["summary"]["paired"], 0);
        assert!(keys.report(&s, &request).is_err());
        let current = keys.observer.take().ok_or("practice")?;
        keys.finish(&s, current, "sample", Completion::Verified);
        assert!(
            keys.start_result(&s, another(&s)?, Err("fixture"), None, || false)
                .is_err()
        );
        assert!(keys.last.is_none() && keys.release_uncertain && keys.observer.is_none());
        drop(s);
        std::fs::remove_dir_all(&dir).map_err(|_| "cleanup")
    }

    #[test]
    fn reviewed_counts_require_exact_context_and_release() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mote-counts-{}", local_ref()?));
        let mut s = Session::new(Store::open(&dir)?, true)?;
        let mut keys = Keys::default();
        s.replace_draft("synthetic private text".into(), false)?;
        let mut routines = crate::actions::Actions::default();
        let barrier = routines.control.clone();
        let entered = barrier.current();
        assert!(routines.leave_for_input().is_none());
        let start = json!({"type":"practice_start","run":1,"confirmed":true});
        // An idle cleanup lets this request reach the synthetic foreground
        // check. An explicit stop must block the same request earlier.
        assert_eq!(
            keys.handle(&s, &start, false, None, || entered == barrier.current()),
            Err("请在未锁定的轻遥前台操作")
        );
        routines.stop(true);
        assert_eq!(
            keys.handle(&s, &start, false, None, || entered == barrier.current()),
            Err("验键已取消")
        );
        let req = json!({"revision":s.revision,"run":42,"epoch":"0000000000000051",
          "rows":[{"key":"power","press":9000}],"window":"private keyboard","path":"hidden"});
        assert_eq!(
            keys.handle(
                &s,
                &json!({"type":"practice_start","run":1,"confirmed":true}),
                false,
                None,
                || false
            )
            .err(),
            Some("验键已取消")
        );
        let current = sample_counter(&s)?;
        let start = Keys::snapshot(&current, "input device", true, Some("left"));
        assert!(keys.report(&s, &req).is_err());
        let end = keys.finish(&s, current, "machine-private-name", Completion::Verified);
        assert_eq!(end["summary"]["missingDown"], 1);
        assert_eq!(end["summary"]["missingUp"], 1);
        assert_eq!(end["summary"]["paired"], 1);
        assert_eq!(end["summary"]["positions"], 1);
        assert_eq!(end["summary"]["repeats"], 1);
        assert_eq!(end["summary"]["long"], 1);
        assert!(end["sequence"].as_u64() > start["sequence"].as_u64());
        for k in ["revision", "epoch", "run"] {
            let mut wrong = req.clone();
            wrong[k] = Value::Null;
            assert!(keys.report(&s, &wrong).is_err());
        }
        let (data, _, _) = keys.report(&s, &req)?.into_parts();
        assert_eq!(data["rows"].as_array().map(Vec::len), Some(12));
        for row in data["rows"].as_array().ok_or("rows")? {
            assert_eq!(row.as_object().map(serde_json::Map::len), Some(7));
        }
        for name in [
            "hidden",
            "private",
            "window",
            "power",
            "0000000000000051",
            "9000",
            "duration",
            "gap",
            "limit",
            "keyboard",
            "epoch",
            "run",
            "label",
        ] {
            assert!(!data.to_string().contains(name), "{name}");
        }
        keys.last.as_mut().ok_or("result")?.expires = Instant::now();
        keys.expire_counts(&s);
        assert!(keys.report(&s, &req).is_err());
        keys.finish(&s, sample_counter(&s)?, "stopped", Completion::Verified);
        s.inventory.changes.announce();
        assert!(keys.report(&s, &req).is_err());
        s.inventory.pending();
        keys.expire_counts(&s);
        keys.finish(&s, sample_counter(&s)?, "stopped", Completion::Verified);
        s.end_view();
        assert!(keys.report(&s, &req).is_err());
        keys.finish(&s, sample_counter(&s)?, "stopped", Completion::Verified);
        s.sensitive = true;
        assert!(keys.report(&s, &req).is_err());
        s.sensitive = false;
        let bad = keys.finish(
            &s,
            sample_counter(&s)?,
            "unconfirmed",
            Completion::Uncertain,
        );
        assert!(bad["reviewable"] == false && keys.report(&s, &req).is_err());
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|_| "cleanup")
    }
    #[test]
    fn only_current_app_mappings_may_be_changed_or_removed() -> Result<()> {
        let tmp = std::env::temp_dir().join(format!("mote-keymap-{}", local_ref()?));
        let mut session = Session::new(Store::open(&tmp)?, true)?;
        let mut keys = Keys {
            context: Some(json!({"id":"test","activation":"current","name":"Editor"})),
            ..Default::default()
        };
        session
            .preferences
            .bindings
            .insert("app-other:ok:hold".into(), "off".into());
        let mut req = json!({"type":"save","preferences":session.preferences,"revision":session.revision,"sourceActivation":"current"});
        req["preferences"]["bindings"]["preset-v1:app-test"] = json!("editor");
        req["preferences"]["bindings"]["app-test:left:tap"] = json!("home");
        keys.validate_bindings(&session, &req)?;
        let mut wrong = req.clone();
        wrong["sourceActivation"] = json!("previous");
        assert!(keys.validate_bindings(&session, &wrong).is_err());
        wrong = req.clone();
        wrong["preferences"]["bindings"]["app-other:ok:hold"] = json!("voice");
        assert!(keys.validate_bindings(&session, &wrong).is_err());
        wrong["preferences"]["bindings"]
            .as_object_mut()
            .ok_or("map")?
            .remove("app-other:ok:hold");
        assert!(keys.validate_bindings(&session, &wrong).is_err());
        keys.forget_context();
        assert!(keys.validate_bindings(&session, &req).is_err());
        req["preferences"] = json!(session.preferences);
        req["preferences"]["bindings"]["preset-v1:global"] = json!("document");
        keys.validate_bindings(&session, &req)?;
        drop(session);
        std::fs::remove_dir_all(tmp).map_err(|_| "cleanup")
    }

    #[test]
    fn delayed_current_emergency_is_kept_old_emergency_and_unmatched_release_are_not() -> Result<()>
    {
        let tmp = std::env::temp_dir().join(format!("mote-shortcut-test-{}", local_ref()?));
        let session = Session::new(Store::open(&tmp)?, true)?;
        let open = HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::KeyM);
        let panic = HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::F8);
        let mut keys = Keys {
            enabled: Some(Chord {
                open,
                panic,
                letter: "M".into(),
            }),
            ..Default::default()
        };
        keys.revision.store(5, Ordering::Release);
        let event = |epoch, code, down, delay| KeyEvent {
            stamp: None,
            epoch,
            code,
            down,
            when: Instant::now() - Duration::from_millis(delay),
        };
        assert_eq!(
            keys.hot(event(4, panic.id(), true, 0), &session, true),
            None
        );
        assert_eq!(
            keys.hot(event(5, panic.id(), true, 900), &session, true),
            Some("emergency")
        );
        assert_eq!(
            keys.hot(event(5, open.id(), false, 0), &session, true),
            None
        );
        assert_eq!(keys.hot(event(5, open.id(), true, 0), &session, true), None);
        assert_eq!(
            keys.hot(event(5, open.id(), false, 0), &session, true),
            Some("home")
        );
        assert_eq!(
            keys.hot(event(5, open.id(), false, 0), &session, true),
            None
        );
        let mut session = session;
        session.preferences.private_apps.push("synthetic".into());
        assert_eq!(
            keys.hot(event(5, open.id(), true, 210), &session, true),
            None
        );
        assert_eq!(
            keys.hot(event(5, open.id(), false, 200), &session, true),
            Some("uncertain")
        );
        assert_eq!(keys.hot(event(5, open.id(), true, 0), &session, true), None);
        assert_eq!(
            keys.hot(event(5, open.id(), false, 0), &session, false),
            None
        );
        // Synthetic Session refuses the native close, simulating uncertain release.
        keys.observer = Some(Counter {
            id: 10,
            run: 1,
            since: Instant::now(),
            practice: Practice::new(10, 500).ok_or("test")?,
            double_ms: session.preferences.double_ms,
            device: session.inventory.stamp(),
        });
        keys.handle(
            &session,
            &json!({"type":"practice_stop","run":2}),
            false,
            None,
            || true,
        )?;
        assert!(keys.matches(1));
        let ended = keys
            .handle(
                &session,
                &json!({"type":"practice_stop","run":1,"epoch":"000000000000000a"}),
                false,
                None,
                || true,
            )?
            .ok_or("no completion")?;
        assert_eq!(ended["uncertain"], true);
        assert!(
            keys.handle(
                &session,
                &json!({"type":"practice_start","run":3,"confirmed":true}),
                false,
                None,
                || true
            )
            .is_err()
        );
        drop(session);
        std::fs::remove_dir_all(tmp).map_err(|_| "cleanup")
    }
}
