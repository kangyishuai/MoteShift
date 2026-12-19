//! The foreground RC003 counter and the optional keyboard shortcut are
//! independent. A practice event can never reach the application action router.
use crate::session::Session;
use global_hotkey::{
    GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState,
    hotkey::{Code, HotKey, Modifiers},
};
use moteshift::storage::{Result, local_ref};
use moteshift_core::practice::Practice;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

struct Counter {
    run: u64,
    id: u64,
    since: Instant,
    practice: Practice,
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
}

impl KeyEvent {
    pub fn is_emergency(&self) -> bool {
        self.down
            && self.code == HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::F8).id()
    }
}

#[derive(Default)]
pub struct Keys {
    observer: Option<Counter>,
    last: Option<Value>,
    enabled: Option<Chord>,
    system: Option<GlobalHotKeyManager>,
    revision: Arc<AtomicU64>,
    press: Option<Instant>,
    release_uncertain: bool,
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
        GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
            notify(KeyEvent {
                epoch: revision.load(Ordering::Acquire),
                code: e.id(),
                down: e.state() == HotKeyState::Pressed,
                when: Instant::now(),
            });
        }));
    }

    pub fn forget_context(&mut self) {
        self.context = None;
    }
    pub fn profile(&self) -> Value {
        json!({"type":"keyProfile","profile":self.context})
    }

    // Deliberately queried only on user invocation of the opt-in shortcut.
    // An executable path may be needed to distinguish two Windows apps but
    // never enters UI bindings, IPC responses, logs or the portable backup.
    pub fn capture_context(&mut self, s: &Session) {
        self.context = None;
        if s.private_context() || s.testing {
            return;
        }
        let Ok(info) = s.call(json!({"type":"keyContext"})) else {
            return;
        };
        let (Some(name), Some(identity)) = (info["name"].as_str(), info["identity"].as_str())
        else {
            return;
        };
        if name.is_empty()
            || name.len() > 160
            || name.chars().any(char::is_control)
            || identity.is_empty()
        {
            return;
        }
        let list = &s.preferences.private_apps;
        let private = list.iter().any(|v| {
            let id = v.trim().to_lowercase();
            id == identity.to_lowercase()
                || id == name.to_lowercase()
                || id == format!("{}.exe", name.to_lowercase())
        });
        if private {
            self.context = Some(json!({"private":true}));
            return;
        }
        let hash = ring::digest::digest(&ring::digest::SHA256, identity.as_bytes());
        let id: String = hash.as_ref().iter().map(|n| format!("{n:02x}")).collect();
        self.context = Some(json!({"id":id,"name":name}));
    }

    pub fn matches(&self, run: u64) -> bool {
        self.observer.as_ref().is_some_and(|o| o.run == run)
    }
    pub fn in_use(&self) -> bool {
        self.enabled.is_some() || self.release_uncertain || self.observer.is_some()
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.observer
            .as_ref()
            .map(|o| o.since + Duration::from_secs(60))
    }

    pub fn hot(&mut self, event: KeyEvent, session: &Session) -> Option<&'static str> {
        let binding = self.enabled.as_ref()?;
        if self.revision.load(Ordering::Acquire) != event.epoch {
            return None;
        }
        if binding.panic.id() == event.code && event.down {
            self.press = None;
            return Some("emergency");
        }
        if event.when.elapsed() > Duration::from_millis(800)
            || session.locked
            || self.observer.is_some()
            || binding.open.id() != event.code
        {
            self.press = None;
            return None;
        }
        if event.down {
            if self.press.is_none() {
                self.press = Some(event.when);
            }
            None
        } else {
            self.press
                .take()
                .filter(|t| t.elapsed() < Duration::from_secs(3))
                .map(|_| "home")
        }
    }

    fn shortcuts(&mut self, s: &Session, letter: &str) -> Result<()> {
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
                return Err("快捷键未确认释放，请退出轻遥");
            }
            return Err("急停快捷键已占用，未启用本组快捷键");
        }
        self.press = None;
        self.enabled = Some(Chord {
            open,
            panic,
            letter: letter.to_string(),
        });
        self.revision.store(epoch, Ordering::Release);
        Ok(())
    }

    pub fn disable(&mut self) -> Result<()> {
        self.revision.store(0, Ordering::Release);
        self.press = None;
        if let Some(binding) = self.enabled.take()
            && let Some(manager) = self.system.take()
        {
            let open = manager.unregister(binding.open);
            let panic = manager.unregister(binding.panic);
            if open.is_err() || panic.is_err() {
                return Err("未确认释放，请退出轻遥");
            }
        }
        Ok(())
    }

    pub fn stop(&mut self, s: &Session, reason: &str) -> Option<Value> {
        self.press = None;
        let mut current = self.observer.take()?;
        current.practice.stop();
        let ok = s.call(json!({"type":"practiceStop"})).is_ok();
        self.release_uncertain |= !ok;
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
        self.last = Some(result.clone());
        Some(result)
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
        if r["type"] == "practiceEnd"
            || current.since.elapsed() >= Duration::from_secs(60)
            || foreground(s).is_err()
        {
            return self.stop(
                s,
                r["reason"].as_str().unwrap_or("观察结束，请检查前台和设备"),
            );
        }
        if r["type"] != "practiceInput" {
            return None;
        }
        let current = self.observer.as_mut()?;
        let key = r["key"].as_str()?;
        current
            .practice
            .observe(current.id, r["ms"].as_u64()?, key, r["down"].as_bool()?)?;
        Some(Self::snapshot(current, "只读核对中", true, Some(key)))
    }

    fn snapshot(counter: &Counter, label: &str, on: bool, last: Option<&str>) -> Value {
        let rows:Vec<_>=counter.practice.rows().map(|(key,n)|json!({"key":key,"press":n.presses,"pairs":n.pairs,
            "repeats":n.repeated,"orphan":n.orphan,"hold":n.long,"duration":n.duration,"held":n.held()})).collect();
        json!({"type":"practice","active":on,"label":label,"rows":rows,"key":last,"epoch":format!("{:016x}",counter.id)})
    }

    pub fn handle(&mut self, s: &Session, r: &Value, capturing: bool) -> Result<Option<Value>> {
        let kind = r["type"].as_str().unwrap_or("");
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
            if matches!(kind, "lock" | "private" | "rollback" | "import_apply")
                || kind == "save"
                    && r["preferences"]["private_apps"] != json!(s.preferences.private_apps)
            {
                self.forget_context();
                self.last = None;
            }
        }
        let value = match kind {
            "key_profile" => self.profile(),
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
                s.call(json!({"type":"practiceStart","epoch":format!("{id:016x}")}))?;
                let observer = Counter {
                    run,
                    id,
                    since: Instant::now(),
                    practice,
                };
                let data = Self::snapshot(&observer, "60 秒只读核对中", true, None);
                self.last = None;
                self.observer = Some(observer);
                data
            }
            "practice_stop" => {
                if !r["run"].as_u64().is_some_and(|id| self.matches(id)) {
                    return Ok(Some(json!({"uncertain":self.release_uncertain})));
                }
                self.stop(s, "已停止观察").unwrap_or(Value::Null)
            }
            "practice_summary" if !s.private_context() => self.last.clone().unwrap_or(Value::Null),
            _ => return Ok(None),
        };
        Ok(Some(value))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moteshift::storage::Store;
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
            epoch,
            code,
            down,
            when: Instant::now() - Duration::from_millis(delay),
        };
        assert_eq!(keys.hot(event(4, panic.id(), true, 0), &session), None);
        assert_eq!(
            keys.hot(event(5, panic.id(), true, 900), &session),
            Some("emergency")
        );
        assert_eq!(keys.hot(event(5, open.id(), false, 0), &session), None);
        assert_eq!(keys.hot(event(5, open.id(), true, 0), &session), None);
        assert_eq!(
            keys.hot(event(5, open.id(), false, 0), &session),
            Some("home")
        );
        assert_eq!(keys.hot(event(5, open.id(), false, 0), &session), None);
        // Synthetic Session refuses the native close, simulating uncertain release.
        keys.observer = Some(Counter {
            id: 10,
            run: 1,
            since: Instant::now(),
            practice: Practice::new(10, 500).ok_or("test")?,
        });
        keys.handle(&session, &json!({"type":"practice_stop","run":2}), false)?;
        assert!(keys.matches(1));
        let ended = keys
            .handle(&session, &json!({"type":"practice_stop","run":1}), false)?
            .ok_or("no completion")?;
        assert_eq!(ended["uncertain"], true);
        assert!(
            keys.handle(
                &session,
                &json!({"type":"practice_start","run":3,"confirmed":true}),
                false
            )
            .is_err()
        );
        drop(session);
        std::fs::remove_dir_all(tmp).map_err(|_| "cleanup")
    }
}
