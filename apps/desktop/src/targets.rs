//! In-memory, foreground-only references to exact local windows.
//! The network adapter sees only aliases and per-offer tickets.
use crate::session::Session;
use moteshift::{
    link::Switch,
    storage::{Result, local_ref},
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(crate) mod task;

const CHANGED: &str = "窗口、草稿或有效期已变化，请重新核对";

fn token() -> Result<String> {
    Ok(format!("{:016x}{:016x}", local_ref()?, local_ref()?))
}
fn foreground(s: &Session) -> bool {
    !s.testing
        && !s.private_context()
        && s.call(json!({"type":"foreground"}))
            .is_ok_and(|v| v["active"] == true)
}
use moteshift::link::WindowChoice;
use moteshift_core::input::WindowPermit;
use std::collections::{BTreeMap, BTreeSet};

pub(super) const WINDOW_TTL: Duration = Duration::from_secs(120);
pub(super) const RECHECK: Duration = Duration::from_millis(280);

fn eligible(record: &Value, private: &[String]) -> bool {
    let title = record["title"].as_str().unwrap_or_default();
    crate::pointer::eligible(record,private)&&!title.trim().is_empty()&&title.len()<=480
        &&!title.chars().any(|c|c.is_control()||matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

type Permit = Box<dyn FnOnce() -> bool>;
fn check(s: &Session, target: &Value, activation: Option<Permit>) -> bool {
    if !foreground(s) || !eligible(target, &s.preferences.private_apps) {
        return false;
    }
    apply_native(s, target, activation)
}

fn apply_native(s: &Session, target: &Value, activation: Option<Permit>) -> bool {
    let blocked: Vec<&str> = s
        .preferences
        .private_apps
        .iter()
        .map(|v| v.trim())
        .collect();
    let request = json!({"type":if activation.is_some(){"peerFocus"}else{"peerPin"},
        "title":target["title"],"id":target["id"],"bundle":target["bundle"],"app":target["app"],"private":blocked});
    if let Some(permit) = activation {
        let result = moteshift_platform::guarded(&request.to_string(), permit);
        return result
            .is_ok_and(|raw| serde_json::from_str::<Value>(&raw).is_ok_and(|v| v["ok"] == true));
    }
    s.call(request).is_ok_and(|v| v["ok"] == true)
}

fn normalized(s: &Value) -> String {
    s.as_str()
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

struct HostHandles(bool);
impl Drop for HostHandles {
    fn drop(&mut self) {
        if self.0 {
            let _ = crate::session::native(json!({"type":"invalidate"}));
        }
    }
}

pub(super) struct Inventory {
    handles: HostHandles,
    stamp: String,
    candidates: BTreeMap<String, Value>,
    pub(super) until: Instant,
}
impl Inventory {
    pub(super) fn query(s: &Session) -> Result<Self> {
        if !foreground(s) {
            return Err(CHANGED);
        }
        let blocked: Vec<&str> = s
            .preferences
            .private_apps
            .iter()
            .map(|v| v.trim())
            .collect();
        let list = s.call(json!({"type":"peerWindows","private":blocked}))?;
        Self::from_rows(&list, &s.preferences.private_apps, true)
    }
    fn from_rows(list: &Value, private: &[String], native: bool) -> Result<Self> {
        Self::filtered(list, native, |row| eligible(row, private))
    }
    fn filtered(list: &Value, native: bool, allowed: impl Fn(&Value) -> bool) -> Result<Self> {
        let handles = HostHandles(native);
        let rows = list["items"]
            .as_array()
            .filter(|v| v.len() < 150)
            .ok_or("窗口过多或清单不完整")?;
        let mut unique = BTreeMap::new();
        for row in rows.iter().filter(|r| allowed(r)) {
            let key = (normalized(&row["app"]), normalized(&row["title"]));
            unique
                .entry(key)
                .and_modify(|slot| *slot = None)
                .or_insert(Some(row));
        }
        let mut candidates = BTreeMap::new();
        let mut ids = BTreeSet::new();
        for row in unique.values().flatten() {
            let id = row["id"].as_str().ok_or(CHANGED)?;
            if !ids.insert(id) {
                return Err(CHANGED);
            }
            candidates.insert(token()?, (*row).clone());
        }
        if candidates.is_empty() {
            return Err("没有能准确核对的普通窗口。请检查窗口权限、窗口标题和私密清单。");
        }
        Ok(Self {
            stamp: token()?,
            until: Instant::now() + Duration::from_secs(90),
            candidates,
            handles,
        })
    }
    pub(super) fn matches(&self, stamp: &Value) -> bool {
        self.stamp == *stamp
    }
    pub(super) fn view(&self) -> Value {
        let mut items: Vec<_> = self
            .candidates
            .iter()
            .map(|(id, row)| json!({"id":id,"app":row["app"],"title":row["title"]}))
            .collect();
        items.sort_by_cached_key(|v| (normalized(&v["app"]), normalized(&v["title"])));
        json!({"list":self.stamp,"items":items})
    }
    fn select(self, r: &Value, check: impl Fn(&Value) -> bool) -> Result<WindowSet> {
        let requested = r["windows"]
            .as_array()
            .filter(|v| (1..=3).contains(&v.len()))
            .ok_or(CHANGED)?;
        if self.until <= Instant::now()
            || r["list"] != self.stamp
            || r["pages"] == true
            || r["text"] == true
        {
            return Err(CHANGED);
        }
        let mut public = Vec::new();
        let mut refs = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for choice in requested {
            let key = choice["id"].as_str().ok_or(CHANGED)?;
            let label = choice["label"].as_str().ok_or(CHANGED)?.to_string();
            let target = self.candidates.get(key).ok_or(CHANGED)?;
            if !seen.insert(key) {
                return Err("一个窗口只可共享一次");
            }
            let ticket = token()?;
            public.push(WindowChoice {
                ticket: ticket.clone(),
                label,
            });
            refs.insert(ticket, target.clone());
        }
        if !WindowChoice::validate(&public) {
            return Err("请填写不重复的短名。只用文字、数字、空格、短横线或括号。");
        }
        if !refs.values().all(check) || self.until <= Instant::now() {
            return Err("窗口已改变、受保护或列表过期，请重新选择");
        }
        Ok(WindowSet {
            _handles: self.handles,
            public,
            permit: WindowPermit::offer(refs.keys().cloned().collect()).ok_or(CHANGED)?,
            refs,
            reserved: None,
        })
    }
    pub(super) fn pin(self, s: &Session, r: &Value) -> Result<WindowSet> {
        self.select(r, |target| check(s, target, None))
    }
}

/// Name and title stay on this machine. Binding authorizes neither copying
/// nor switching; each handoff is reviewed independently.
pub struct Local {
    source: String,
    _handles: HostHandles,
    row: Value,
    until: Instant,
}
impl Inventory {
    pub fn bind(self, s: &Session, r: &Value) -> Result<Local> {
        if !self.matches(&r["list"]) || self.until <= Instant::now() {
            return Err(CHANGED);
        }
        let row = self
            .candidates
            .get(r["id"].as_str().ok_or(CHANGED)?)
            .ok_or(CHANGED)?;
        if r["app"] != row["app"] || r["title"] != row["title"] || !check(s, row, None) {
            return Err(CHANGED);
        }
        Ok(Local {
            source: self.stamp,
            _handles: self.handles,
            row: row.clone(),
            until: Instant::now() + WINDOW_TTL,
        })
    }
}
impl Local {
    pub fn matches_picker(&self, stamp: &Value) -> bool {
        self.source == *stamp
    }
    pub fn summary(&self) -> Value {
        json!({"app":self.row["app"],"title":self.row["title"],
            "remaining":self.until.saturating_duration_since(Instant::now()).as_secs()})
    }
    pub fn label(&self) -> String {
        format!(
            "{} · {}",
            self.row["app"].as_str().unwrap_or("本机窗口"),
            self.row["title"].as_str().unwrap_or("未命名")
        )
    }
    pub fn expires(&self) -> Instant {
        self.until
    }
    pub fn valid(&self, s: &Session) -> bool {
        self.until > Instant::now() && check(s, &self.row, None) && self.until > Instant::now()
    }
    pub fn raise(&self, s: &Session, permit: impl FnOnce() -> bool + 'static) -> bool {
        let until = self.until;
        check(
            s,
            &self.row,
            Some(Box::new(move || until > Instant::now() && permit())),
        )
    }
    #[cfg(test)]
    pub fn example(name: &str) -> Self {
        Self {
            source: format!("picker-{name}"),
            _handles: HostHandles(false),
            row: json!({"app":name,"title":"synthetic"}),
            until: Instant::now() + WINDOW_TTL,
        }
    }
}

pub(super) struct WindowSet {
    _handles: HostHandles,
    pub(super) public: Vec<WindowChoice>,
    refs: BTreeMap<String, Value>,
    permit: WindowPermit<String>,
    reserved: Option<Instant>,
}
impl WindowSet {
    pub(super) fn reserve(&mut self, ticket: String, until: Instant) -> bool {
        if until <= Instant::now() + RECHECK || !self.permit.reserve(ticket) {
            return false;
        }
        self.reserved = Some(until);
        true
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.reserved
    }
    fn dispatch(mut self, gate: &Switch, call: impl FnOnce(&Value) -> bool) -> bool {
        let need = Instant::now() + RECHECK;
        let valid = gate.check().is_ok()
            && gate.expires() > need
            && self.reserved.is_some_and(|t| t > need);
        let Some(ticket) = self.permit.take(valid) else {
            return false;
        };
        let Some(target) = self.refs.remove(&ticket) else {
            return false;
        };
        call(&target)
    }
    pub(super) fn activate(self, s: &Session, gate: &Switch) -> bool {
        let Some(until) = self.deadline() else {
            return false;
        };
        if s.preferences.boundary < moteshift::config::Boundary::Lan {
            return false;
        }
        let control = gate.clone();
        self.dispatch(gate, |target| {
            check(
                s,
                target,
                Some(Box::new(move || {
                    control.check().is_ok() && Instant::now() < until
                })),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn catalog() -> Result<Inventory> {
        let row = |app: &str, reference: &str, hidden: bool| json!({"app":app,"bundle":app,"title":"NotOnWire","id":reference,"exact":true,"hidden":hidden});
        Inventory::from_rows(
            &json!({"items":[row("private","hidden",false),row("demo","n1",false),
          row("other","n2",false),row("ambiguous","x1",false),row("AMBIGUOUS","x2",false),row("app","n3",true),row("mstsc","n4",false)]}),
            &["Private.exe".into()],
            false,
        )
    }
    fn offer(list: &Inventory) -> Value {
        let ids: Vec<_> = list.candidates.keys().collect();
        json!({"list":list.stamp,"windows":[{"id":ids[0],"label":"屏幕 A"},{"id":ids[1],"label":"演示"}]})
    }
    #[test]
    fn only_tickets_and_aliases_leave_the_host() -> Result<()> {
        let list = catalog()?;
        assert_eq!(list.candidates.len(), 2);
        assert!(!list.view().to_string().to_lowercase().contains("ambiguous"));
        let v = offer(&list);
        let id = v["windows"][0]["id"].as_str().ok_or(CHANGED)?;
        let expected = list.candidates.get(id).ok_or(CHANGED)?.clone();
        let mut set = list.select(&v, |_| true)?;
        let wire = json!(&set.public).to_string();
        assert!(!wire.contains("NotOnWire") && !wire.contains("demo") && !wire.contains(id));
        assert!(!set.reserve(id.to_string(), Instant::now() + Duration::from_secs(1)));
        assert!(set.reserve(
            set.public[0].ticket.clone(),
            Instant::now() + Duration::from_secs(1)
        ));
        assert!(!set.reserve(
            set.public[1].ticket.clone(),
            Instant::now() + Duration::from_secs(1)
        ));
        let gate = Switch::window(Duration::from_secs(5));
        assert!(set.dispatch(&gate, |row| *row == expected));
        Ok(())
    }
    #[test]
    fn revoked_expired_refreshed_or_repeated_targets_never_activate() -> Result<()> {
        for fail in [
            "refresh",
            "expired",
            "mixed",
            "duplicate",
            "changed",
            "denied",
            "revoked",
            "late",
        ] {
            let mut list = catalog()?;
            let mut v = offer(&list);
            match fail {
                "refresh" => v["list"] = json!("old"),
                "expired" => list.until = Instant::now(),
                "mixed" => v["pages"] = json!(true),
                "duplicate" => v["windows"][1]["id"] = v["windows"][0]["id"].clone(),
                "changed" => v["windows"][0]["id"] = json!("n1"),
                _ => {}
            }
            let set = list.select(&v, |_| fail != "denied");
            if !matches!(fail, "revoked" | "late") {
                assert!(set.is_err());
                continue;
            }
            let mut set = set?;
            assert!(set.reserve(
                set.public[0].ticket.clone(),
                Instant::now() + Duration::from_secs(1)
            ));
            let gate = Switch::window(Duration::from_secs(5));
            if fail == "revoked" {
                gate.stop();
            } else if let Some(until) = &mut set.reserved {
                *until = Instant::now();
            }
            let mut called = false;
            assert!(!set.dispatch(&gate, |_| {
                called = true;
                true
            }));
            assert!(!called);
        }
        Ok(())
    }
}
