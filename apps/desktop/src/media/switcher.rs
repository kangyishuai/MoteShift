//! One foreground-only local inventory. Native identifiers never reach the
//! view. A stale label, duplicate title or abandoned list cannot choose a
//! replacement by position, by text, or by falling back to activating an app.
use super::*;
use crate::targets::task::{blocked, display_key as key, hidden};
use moteshift_core::input::WindowPermit;
use std::collections::BTreeSet;

const STALE: &str = "窗口、权限或列表已变化，请重新读取";
const UNAVAILABLE: &str = "请先结束当前收音、返回窗口或控制操作";
const TTL: Duration = Duration::from_secs(30);

fn token() -> Result<String> {
    Ok(format!("{:016x}{:016x}", local_ref()?, local_ref()?))
}

fn clean(v: &Value, limit: usize) -> Option<&str> {
    v.as_str()
        .filter(|s| !s.trim().is_empty() && s.len() <= limit && !s.chars().any(hidden))
}
fn eligible(row: &Value, list: &[String]) -> bool {
    let (Some(app), Some(identity)) = (clean(&row["app"], 360), clean(&row["bundle"], 480)) else {
        return false;
    };
    for name in [app, identity] {
        let lower = name.trim().to_lowercase();
        if blocked(&lower, list)
            || matches!(
                lower.as_str(),
                "moteshift"
                    | "moteshift-desktop"
                    | "io.github.kangyishuai.moteshift"
                    | "consent"
                    | "logonui"
                    | "com.apple.securityagent"
            )
        {
            return false;
        }
    }
    if !row["hidden"].is_boolean() || !row["minimized"].is_boolean() {
        return false;
    }
    match row["exact"].as_bool() {
        Some(true) => clean(&row["title"], 1024).is_some(),
        Some(false) => row["title"] == "" && row["minimized"] == false,
        None => false,
    }
}
struct Candidate {
    native: Value,
    visible: Value,
}
pub(super) struct List {
    id: String,
    revision: u64,
    view: u64,
    permit: Arc<Permit>,
    changed: u64,
    until: Instant,
    items: Vec<Candidate>,
    duplicates: usize,
    native: bool,
    may_interrupt: bool,
}
impl Drop for List {
    fn drop(&mut self) {
        self.permit.stop();
        if self.native {
            let _ = crate::session::native(json!({"type":"switchForget","owner":self.id}));
        }
    }
}
impl List {
    fn new(m: &Media, s: &Session) -> Result<Self> {
        let id = token()?;
        let permit = m.gate.arm(m.entered, &id, "@window-list");
        if permit.stopped() {
            return Err(STALE);
        }
        Ok(Self {
            id,
            permit,
            view: s.view,
            revision: s.revision,
            changed: s.inventory.stamp(),
            until: Instant::now() + TTL,
            items: Vec::new(),
            duplicates: 0,
            native: !s.testing,
            may_interrupt: m.switch_interrupts_work(),
        })
    }
    fn current(&self, s: &Session) -> bool {
        s.view == self.view
            && s.revision == self.revision
            && !s.private_context()
            && !self.permit.stopped()
            && s.inventory.unchanged(self.changed)
            && Instant::now() < self.until
    }
    fn collect(&mut self, raw: &Value, private: &[String]) -> Result<()> {
        let rows = raw["items"]
            .as_array()
            .filter(|v| v.len() < 150)
            .ok_or("窗口清单不完整，请减少窗口后重新读取")?;
        let mut seen = BTreeSet::new();
        let mut collisions = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for row in rows {
            if !ids.insert(clean(&row["id"], 128).ok_or(STALE)?) {
                return Err(STALE);
            }
            let title = key(row);
            if !seen.insert(title.clone()) {
                collisions.insert(title);
            }
        }
        for row in rows {
            if !eligible(row, private) {
                continue;
            }
            if collisions.contains(&key(row)) {
                self.duplicates += 1;
                continue;
            }
            let visible = json!({"id":token()?,"app":row["app"],"title":row["title"],"exact":row["exact"],
                "hidden":row["hidden"],"minimized":row["minimized"]});
            self.items.push(Candidate {
                visible,
                native: row.clone(),
            });
        }
        Ok(())
    }
    fn display(&self) -> Value {
        let rows = self.items.iter().map(|v| &v.visible).collect::<Vec<_>>();
        let remaining = self
            .until
            .saturating_duration_since(Instant::now())
            .as_millis() as u64;
        json!({"token":self.id,"items":rows,"remaining":remaining,"revision":self.revision,
            "duplicates":self.duplicates,"mayInterrupt":self.may_interrupt})
    }
    fn spend(
        self,
        s: &Session,
        r: &Value,
        interrupts: bool,
        run: impl FnOnce(&Value, Arc<Permit>, Instant) -> Result<Value>,
    ) -> Result<Value> {
        let choice = &r["choice"];
        if !self.current(s)
            || r["token"] != self.id
            || r["revision"] != self.revision
            || r["confirmed"] != true
            || r["mayInterrupt"] != self.may_interrupt
            || interrupts && !self.may_interrupt
            || s.store.settings()?.0 != s.revision
        {
            return Err(STALE);
        }
        let item = self
            .items
            .iter()
            .find(|c| c.visible == *choice)
            .ok_or(STALE)?;
        let extra = self.may_interrupt
            || choice["exact"] != true
            || choice["minimized"] == true
            || choice["hidden"] == true;
        if r["reviewed"] != extra {
            return Err("请先核对应用及窗口状态");
        }
        let id = choice["id"].as_str().ok_or(STALE)?.to_owned();
        let mut permit = WindowPermit::offer(vec![id.clone()]).ok_or(STALE)?;
        if !permit.reserve(id) || permit.take(self.current(s)).is_none() {
            return Err(STALE);
        }
        let v = &item.native;
        let request = json!({"type":"switchFocus","owner":self.id,"id":v["id"],"title":v["title"],
            "app":v["app"],"bundle":v["bundle"],"exact":v["exact"],"hidden":v["hidden"],"minimized":v["minimized"],
            "private":private_apps(s)});
        let reply = run(&request, self.permit.clone(), self.until)?;
        if reply["ok"] != true || reply["verified"].as_bool().is_none() {
            return Err("切换结果未确认，请检查实际前台。不会重试");
        }
        Ok(
            json!({"token":self.id,"id":choice["id"],"verified":reply["verified"],"exact":choice["exact"]}),
        )
    }
}
fn private_apps(s: &Session) -> Vec<&str> {
    s.preferences
        .private_apps
        .iter()
        .map(|v| v.trim())
        .collect()
}

impl Media {
    fn switch_interrupts_work(&self) -> bool {
        !self.workers.is_empty()
            || self.slots.iter().any(|v| v.sample.is_some())
            || self.speech_active()
    }
    pub(super) fn switch_deadline(&self) -> Option<Instant> {
        self.local_windows.as_ref().map(|v| v.until)
    }
    pub(super) fn expire_switch(&mut self, s: &Session) {
        self.local_windows.take_if(|v| !v.current(s));
    }
    pub fn clear_switch(&mut self) {
        self.local_windows = None;
    }
    pub fn drop_switch(&mut self, r: &Value) {
        self.local_windows.take_if(|v| v.id == r["token"]);
    }
    pub fn switch_request(&mut self, s: &Session, r: &Value) -> Result<Value> {
        Self::require_front(s)?;
        if self.capture.is_some()
            || self.editor_busy()
            || self.has_input()
            || self.destination_active()
            || self.launch.is_some()
            || self.battery_busy()
        {
            return Err(UNAVAILABLE);
        }
        if r["revision"] != s.revision || s.store.settings()?.0 != s.revision {
            return Err(STALE);
        }
        match r["type"].as_str() {
            Some("switch_list") if r["read"] == true => {
                self.clear_switch();
                let mut list = List::new(self, s)?;
                let raw = s.call(
                    json!({"type":"switchWindows","owner":list.id,"private":private_apps(s)}),
                )?;
                list.collect(&raw, &s.preferences.private_apps)?;
                Self::require_front(s)?;
                if !list.current(s) || s.store.settings()?.0 != s.revision {
                    return Err(STALE);
                }
                let result = list.display();
                self.local_windows = Some(list);
                Ok(result)
            }
            Some("switch_focus") => {
                let list = self
                    .local_windows
                    .take_if(|v| r["token"] == v.id)
                    .ok_or(STALE)?;
                let inventory = s.inventory.changes.clone();
                let stamp = list.changed;
                list.spend(
                    s,
                    r,
                    self.switch_interrupts_work(),
                    |request, permit, until| {
                        Self::require_front(s)?;
                        let response =
                            moteshift_platform::guarded_switch(&request.to_string(), move || {
                                !permit.stopped()
                                    && inventory.matches(stamp)
                                    && Instant::now() < until
                            })?;
                        serde_json::from_str(&response)
                            .map_err(|_| "切换回执不完整，请检查实际前台")
                    },
                )
            }
            _ => Err(STALE),
        }
    }
}

#[cfg(test)]
mod tests;
