//! Explicit selection, short foreground control and version-bound replies.
//! A missing capability never falls back to a global multimedia key.
use crate::session::Session;
use moteshift::storage::{Result, local_ref};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
const UNAVAILABLE: &str = "播放器或权限已变化，请重新检查";
const CHANGED: &str = "播放器已变化，请刷新。不会切到其他播放器。";
const ALLOWED: [&str; 7] = [
    "mixer", "play", "pause", "backward", "forward", "lower", "raise",
];

struct Pending {
    job: String,
    target: Option<String>,
    operation: String,
    until: Instant,
}
struct Target {
    id: String,
    name: String,
    ambiguous: bool,
}

#[derive(Default)]
pub struct Players {
    items: Vec<Target>,
    selected: Option<String>,
    facts: Value,
    token: String,
    pending: Option<Pending>,
    until: Option<Instant>,
    status: &'static str,
}

fn valid(s: &Session) -> bool {
    !s.private_context()
        && !s.testing
        && s.store.settings().is_ok_and(|(v, _)| v == s.revision)
        && s.call(json!({"type":"foreground"}))
            .is_ok_and(|v| v["active"] == true)
}
fn fresh() -> Result<String> {
    Ok(format!("{:016x}", local_ref()?))
}
fn limited(v: &Value) -> Result<String> {
    v.as_str()
        .filter(|s| {
            !s.is_empty()
                && s.len() < 512
                && !s
                    .chars()
                    .any(|c| c.is_control() || matches!(c, '\u{202a}'..='\u{202e}'))
        })
        .map(str::to_string)
        .ok_or(CHANGED)
}
impl Players {
    pub fn state(&self) -> Value {
        let items = self
            .items
            .iter()
            .map(|t| json!({"id":t.id,"name":t.name,"ambiguous":t.ambiguous}))
            .collect::<Vec<_>>();
        json!({"type":"players","items":items,"selected":self.selected,"facts":self.facts,"token":self.token,
            "status":self.status,"busy":self.pending.is_some(),"active":self.until.is_some()})
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.until
            .into_iter()
            .chain(self.pending.as_ref().map(|p| p.until))
            .min()
    }
    pub fn stop(&mut self, s: &Session, reason: &'static str) -> Option<Value> {
        let wait = self.pending.take().is_some();
        if self.until.take().is_none() && !wait {
            return None;
        }
        let _ = s.call(json!({"type":"playerStop"}));
        self.items.clear();
        self.selected = None;
        self.facts = Value::Null;
        self.token.clear();
        self.status = reason;
        Some(self.state())
    }
    pub fn expire(&mut self, s: &Session) -> Option<Value> {
        if self.deadline().is_some_and(|d| d <= Instant::now()) {
            self.stop(
                s,
                "播放器授权或等待已到期，请刷新。已发出的请求请在播放器核对。",
            )
        } else {
            None
        }
    }
    fn precheck(&self, r: &Value) -> Result<Option<String>> {
        if self.pending.is_some() {
            return Err("正在等待播放器，请稍候");
        }
        let op = r["action"].as_str().ok_or(UNAVAILABLE)?;
        if op == "list" && r["confirmed"] == true {
            return Ok(None);
        }
        let id = r["id"].as_str().ok_or(UNAVAILABLE)?;
        if r["token"] != self.token
            || self.token.is_empty()
            || self.until.is_none_or(|d| Instant::now() >= d)
            || !self.items.iter().any(|t| t.id == id && !t.ambiguous)
        {
            return Err(CHANGED);
        }
        if op == "mixer" && r["confirmed"] != true {
            return Err(UNAVAILABLE);
        }
        if op == "inspect" {
            if r["confirmed"] != true {
                return Err(UNAVAILABLE);
            }
        } else if !ALLOWED.contains(&op)
            || self.selected.as_deref() != Some(id)
            || !self.facts["allowed"]
                .as_array()
                .is_some_and(|a| a.iter().any(|v| v == op))
        {
            return Err("未核对或播放器不支持此操作");
        }
        Ok(Some(id.to_string()))
    }

    pub fn handle(&mut self, s: &Session, r: &Value, busy: bool) -> Result<Option<Value>> {
        let cmd = r["type"].as_str().unwrap_or("");
        if cmd == "player_stop" {
            self.stop(s, "已停止控制。已发出的请求请在播放器核对。");
            return Ok(Some(self.state()));
        }
        if cmd != "player_command" {
            return Ok(None);
        }
        if !valid(s) || busy {
            return Err("请在未锁定的轻遥前台单独操作播放器");
        }
        self.expire(s);
        let target = self.precheck(r)?;
        let op = r["action"].as_str().ok_or(UNAVAILABLE)?.to_string();
        if target.is_none() {
            self.stop(s, "开始刷新");
        }
        let job = fresh()?;
        let requested = if target.is_none() {
            "playerList"
        } else {
            "playerCommand"
        };
        let command = json!({"type":requested,"job":job,"action":op,"id":target});
        self.token.clear();
        self.pending = Some(Pending {
            job,
            target,
            until: Instant::now() + Duration::from_secs(if op == "inspect" { 35 } else { 12 }),
            operation: op,
        });
        self.status = "正在核对本机播放器";
        if s.call(command).is_err() {
            self.stop(s, UNAVAILABLE);
            return Err(UNAVAILABLE);
        }
        Ok(Some(self.state()))
    }

    fn accept(&mut self, msg: &Value) -> Result<()> {
        let req = self.pending.take().ok_or(UNAVAILABLE)?;
        if msg["ok"] != true || req.until <= Instant::now() {
            return Err(if req.operation == "inspect" || req.operation == "list" {
                "目标不可用或未获权限。请检查播放状态与系统权限。"
            } else {
                "未核实操作结果，请在原播放器查看。不会重试。"
            });
        }
        if let Some(id) = req.target {
            if !self.items.iter().any(|v| v.id == id && !v.ambiguous) {
                return Err(CHANGED);
            }
            let raw = &msg["facts"];
            let commands = raw["allowed"].as_array().ok_or(UNAVAILABLE)?;
            if commands.len() > ALLOWED.len()
                || !commands
                    .iter()
                    .all(|a| a.as_str().is_some_and(|v| ALLOWED.contains(&v)))
            {
                return Err(UNAVAILABLE);
            }
            let mut facts = json!({"allowed":commands,"playing":raw["playing"].as_bool()});
            for (key, max) in [
                ("position", 31536000.),
                ("duration", 31536000.),
                ("volume", 100.),
            ] {
                if let Some(n) = raw[key].as_f64().filter(|n| (0.0..=max).contains(n)) {
                    facts[key] = json!(n);
                }
            }
            self.facts = facts;
            self.selected = Some(id);
            self.status = if req.operation == "inspect" {
                "已选择。操作仅限下方播放器。"
            } else {
                "请求已交给播放器，以下为最近一次回读。"
            };
        } else {
            let list = msg["items"]
                .as_array()
                .filter(|a| a.len() <= 32)
                .ok_or(UNAVAILABLE)?;
            let mut targets = Vec::<Target>::new();
            for item in list {
                let id = limited(&item["id"])?;
                let name = limited(&item["name"])?;
                if targets.iter().any(|t| t.id == id) {
                    return Err(CHANGED);
                }
                let mut duplicate = false;
                for t in &mut targets {
                    if t.name.eq_ignore_ascii_case(&name) {
                        duplicate = true;
                        t.ambiguous = true;
                    }
                }
                targets.push(Target {
                    id,
                    name,
                    ambiguous: duplicate,
                });
            }
            self.items = targets;
            self.status = if list.is_empty() {
                "未找到支持的播放器，请先在播放器里开始播放。"
            } else {
                "请选中要控制的播放器"
            };
        }
        self.token = fresh()?;
        self.until = Some(Instant::now() + Duration::from_secs(90));
        Ok(())
    }

    pub fn native(&mut self, s: &Session, msg: &Value) -> Option<Value> {
        if msg["type"] != "player" || self.pending.as_ref().is_none_or(|p| msg["job"] != p.job) {
            return None;
        }
        if let Some(v) = self.expire(s) {
            return Some(v);
        }
        if !valid(s) {
            return self.stop(s, CHANGED);
        }
        if let Err(reason) = self.accept(msg) {
            self.until = Some(Instant::now());
            return self.stop(s, reason);
        }
        Some(self.state())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn request(job: &str, target: Option<&str>) -> Pending {
        Pending {
            job: job.into(),
            target: target.map(str::to_string),
            operation: "inspect".into(),
            until: Instant::now() + Duration::from_secs(5),
        }
    }
    #[test]
    fn duplicated_players_or_unknown_commands_never_obtain_a_grant() -> Result<()> {
        let mut state = Players {
            pending: Some(request("list", None)),
            ..Default::default()
        };
        state.accept(&json!({"ok":true,"items":[{"name":"player","id":"A"},{"name":"player","id":"B"},{"name":"app","id":"C"}]}))?;
        let op = |id: &str, key: &str, token: &str| json!({"id":id,"action":key,"token":token,"confirmed":true});
        let old = state.token.clone();
        assert!(state.precheck(&op("A", "inspect", &old)).is_err());
        assert!(state.precheck(&op("C", "play", &old)).is_err());
        state.pending = Some(request("inspect", Some("C")));
        state.accept(&json!({"ok":true,"facts":{"playing":true,"allowed":["pause","forward"]}}))?;
        assert!(state.precheck(&op("C", "pause", &old)).is_err());
        assert!(state.precheck(&op("C", "pause", &state.token)).is_ok());
        for action in ["raise", "launch", "play", "key", "shutdown"] {
            assert!(state.precheck(&op("C", action, &state.token)).is_err());
        }
        state.until = Some(Instant::now());
        assert!(state.precheck(&op("C", "pause", &state.token)).is_err());
        Ok(())
    }
}
