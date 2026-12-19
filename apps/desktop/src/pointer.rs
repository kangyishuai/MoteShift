//! Foreground, window-bound positioning. No persisted targets, click
//! addresses, synthetic mouse-downs or automatic retries.
use crate::session::Session;
use moteshift::storage::{Result, local_ref};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const INVALID: &str = "目标已变化或不支持此动作。请重新核对。";
const UNCERTAIN: &str = "动作结果未确认，请查看原窗口。不会自动重试。";
const OFF: &str = "请先停止其他操作，保持轻遥在前台";
struct Pending {
    job: String,
    action: String,
    until: Instant,
}
struct Proof {
    label: String,
    token: String,
    until: Instant,
}
#[derive(Default)]
pub struct Pointer {
    windows: Vec<Value>,
    target: Option<String>,
    token: String,
    expiry: Option<Instant>,
    pending: Option<Pending>,
    proof: Option<Proof>,
    label: &'static str,
    point: Option<(i64, i64)>,
    positioning: bool,
}
fn nonce() -> Result<String> {
    Ok(format!("{:016x}", local_ref()?))
}
fn foreground(s: &Session) -> bool {
    !s.testing
        && !s.private_context()
        && s.call(json!({"type":"foreground"}))
            .is_ok_and(|v| v["active"] == true)
        && s.store.settings().is_ok_and(|(v, _)| v == s.revision)
}
fn printable(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 300 && !s.chars().any(|c| {
        c.is_control()
            || matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
    })
}
pub(crate) fn eligible(window: &Value, private: &[String]) -> bool {
    let identity = window["bundle"].as_str().unwrap_or("").to_lowercase();
    let app = window["app"].as_str().unwrap_or("").to_lowercase();
    let own = [
        "moteshift",
        "moteshift-desktop",
        "com.apple.securityagent",
        "com.apple.systempreferences",
        "com.openai.codex",
        "com.anthropic.claudefordesktop",
        "com.deepseek.dsh",
        "com.google.antigravity",
        "ai.opencode.desktop",
        "codex",
        "claude",
        "deepseek harness",
        "antigravity",
        "opencode",
        "consent",
        "logonui",
        "应用",
    ];
    let remote = [
        "teamviewer",
        "anydesk",
        "mstsc",
        "microsoft.rdc",
        "windowsapp",
        "远程桌面",
        "uu远程",
        "网易uu",
        "屏幕共享",
        "screensharing",
    ];
    if remote
        .iter()
        .any(|name| identity.contains(name) || app.contains(name))
    {
        return false;
    }
    window["exact"] == true
        && window["hidden"] != true
        && window["id"].as_str().is_some_and(printable)
        && printable(&identity)
        && printable(&app)
        && !own.contains(&identity.as_str())
        && !own.contains(&app.as_str())
        && !private.iter().any(|v| {
            let k = v.trim().to_lowercase();
            k == identity || k == app || k == format!("{app}.exe")
        })
}
fn named_button(label: &str) -> bool {
    let lower = label.to_lowercase();
    !matches!(
        lower.trim(),
        "ok" | "yes" | "确认" | "确定" | "继续" | "continue" | "agree"
    ) && printable(label)
        && ![
            "允许",
            "授权",
            "批准",
            "确认支付",
            "提交",
            "发送",
            "删除",
            "移除",
            "抹掉",
            "购买",
            "付款",
            "同意",
            "安装",
            "运行",
            "allow",
            "approve",
            "authorize",
            "accept",
            "send",
            "submit",
            "purchase",
            "delete",
            "remove",
            "install",
            "pay",
            "execute",
        ]
        .iter()
        .any(|s| lower.contains(s))
}
fn movement(kind: &str, direction: &str, size: Option<u64>) -> Result<(i32, i32)> {
    if kind == "scroll" {
        return match direction {
            "up" => Ok((0, -1)),
            "down" => Ok((0, 1)),
            _ => Err(INVALID),
        };
    }
    if !matches!(kind, "move" | "window") {
        return Err(INVALID);
    }
    let d = size
        .filter(|v| matches!(v, 4 | 16 | 48 | 96))
        .ok_or(INVALID)? as i32;
    match direction {
        "left" => Ok((-d, 0)),
        "right" => Ok((d, 0)),
        "up" => Ok((0, -d)),
        "down" => Ok((0, d)),
        _ => Err(INVALID),
    }
}
impl Pointer {
    pub fn deadline(&self) -> Option<Instant> {
        self.expiry
            .into_iter()
            .chain(self.pending.as_ref().map(|p| p.until))
            .chain(self.proof.as_ref().map(|p| p.until))
            .min()
    }
    pub fn state(&self) -> Value {
        json!({"type":"pointer","windows":if self.target.is_none(){self.windows.clone()}else{vec![]},
            "selected":self.windows.iter().find(|w|w["id"].as_str()==self.target.as_deref()),
            "token":self.token,"busy":self.pending.is_some(),"status":self.label,"point":self.point,
            "windowPosition":self.positioning,
            "proof":self.proof.as_ref().map(|p|json!({"label":p.label,"token":p.token})),
            "active":self.expiry.is_some()})
    }
    pub fn stop(&mut self, s: &Session, label: &'static str) -> Option<Value> {
        if self.expiry.is_none() && self.pending.is_none() {
            return None;
        }
        let unknown = self.pending.is_some();
        let _ = s.call(json!({"type":"pointer","action":"stop"}));
        let _ = s.call(json!({"type":"invalidate"}));
        *self = Self {
            label: if unknown { UNCERTAIN } else { label },
            ..Default::default()
        };
        Some(self.state())
    }
    pub fn expire(&mut self, s: &Session) -> Option<Value> {
        let now = Instant::now();
        if self.expiry.is_some_and(|until| now >= until)
            || self.pending.as_ref().is_some_and(|p| p.until <= now)
        {
            return self.stop(s, "控制时间已到，已停止");
        }
        if self.proof.as_ref().is_some_and(|p| p.until <= now) {
            self.proof = None;
            self.label = "确认超时，请重新核对指针下的按钮";
            return Some(self.state());
        }
        None
    }
    fn authorize(&mut self, r: &Value) -> Result<(&'static str, i32, i32)> {
        if self.pending.is_some()
            || self.expiry.is_none_or(|d| d <= Instant::now())
            || self.token.is_empty()
            || r["token"] != self.token
        {
            return Err(INVALID);
        }
        let proof = self.proof.take();
        match r["action"].as_str() {
            Some("select") if self.target.is_none() && r["confirmed"] == true => {
                let id = r["id"].as_str().ok_or(INVALID)?;
                if !self.windows.iter().any(|w| w["id"] == id) {
                    return Err(INVALID);
                }
                self.target = Some(id.to_string());
                self.expiry = Some(Instant::now() + Duration::from_secs(90));
                Ok(("select", 0, 0))
            }
            _ if self.target.is_none() || r["id"].as_str() != self.target.as_deref() => {
                Err(INVALID)
            }
            Some("probe") => Ok(("probe", 0, 0)),
            Some("press")
                if r["confirmed"] == true
                    && proof.is_some_and(|p| {
                        p.until > Instant::now() && p.token == r["proof"] && p.label == r["label"]
                    }) =>
            {
                Ok(("press", 0, 0))
            }
            Some(op @ ("move" | "window" | "scroll")) => {
                let (x, y) = movement(
                    op,
                    r["direction"].as_str().unwrap_or(""),
                    r["step"].as_u64(),
                )?;
                Ok((
                    match op {
                        "move" => "move",
                        "window" => "window",
                        _ => "scroll",
                    },
                    x,
                    y,
                ))
            }
            _ => Err(INVALID),
        }
    }

    fn finish(&mut self, r: &Value) -> Result<()> {
        let req = self.pending.take().ok_or(INVALID)?;
        self.token = nonce()?;
        if Instant::now() >= req.until || r["ok"] != true {
            self.label = if req.action == "probe" {
                "位置被遮挡或没有可核对的按钮"
            } else {
                UNCERTAIN
            };
            return Ok(());
        }
        self.positioning = req.action == "window";
        self.point = r["x"].as_i64().zip(r["y"].as_i64());
        self.label = match req.action.as_str() {
            "select" => "仅操作已选择的窗口",
            "probe" => {
                if let Some(label) = r["label"].as_str().filter(|t| named_button(t)) {
                    self.proof = Some(Proof {
                        label: label.into(),
                        until: Instant::now() + Duration::from_secs(8),
                        token: nonce()?,
                    });
                    "请核对按钮名称。再次按确认才会点击。"
                } else {
                    "未确认安全的具名按钮，请回原窗口处理"
                }
            }
            "move" | "window" if r["verified"] == true => "已核对实际位置",
            "move" | "window" => UNCERTAIN,
            "scroll" => "已请求目标控件滚动",
            _ => "已请求目标控件点击，请核对实际效果",
        };
        Ok(())
    }

    pub fn native(&mut self, s: &Session, msg: &Value) -> Option<Value> {
        if msg["type"] != "pointer" || self.pending.as_ref().is_none_or(|p| msg["job"] != p.job) {
            return None;
        }
        if !foreground(s) || self.finish(msg).is_err() {
            return self.stop(s, UNCERTAIN);
        }
        Some(self.state())
    }

    pub fn handle(&mut self, s: &Session, r: &Value, busy: bool) -> Result<Option<Value>> {
        let kind = r["type"].as_str().unwrap_or("");
        if !kind.starts_with("pointer_") {
            return Ok(None);
        }
        if kind == "pointer_stop" {
            self.stop(s, "已停止指针控制");
            return Ok(Some(self.state()));
        }
        if busy || !foreground(s) {
            self.stop(s, OFF);
            return Err(OFF);
        }
        self.expire(s);
        if kind == "pointer_list" && r["confirmed"] == true {
            self.stop(s, "重新选择窗口");
            let list = s.call(json!({"type":"windows"}))?;
            let items = list["items"].as_array().ok_or(INVALID)?;
            self.windows = items
                .iter()
                .filter(|t| eligible(t, &s.preferences.private_apps))
                .cloned()
                .collect();
            self.token = nonce()?;
            self.expiry = Some(Instant::now() + Duration::from_secs(30));
            self.label = if self.windows.is_empty() {
                "没有能准确核对的普通窗口。请检查窗口权限。"
            } else {
                "请在 30 秒内选择一个窗口"
            };
            return Ok(Some(self.state()));
        }
        if kind != "pointer_action" {
            return Err(INVALID);
        }
        let (action, dx, dy) = self.authorize(r)?;
        let job = nonce()?;
        self.pending = Some(Pending {
            job: job.clone(),
            action: action.to_string(),
            until: Instant::now() + Duration::from_secs(4),
        });
        self.token.clear();
        self.label = "正在核对位置";
        let answer = s.call(
            json!({"type":"pointer","id":self.target,"action":action,"dx":dx,"dy":dy,"job":job}),
        );
        match answer {
            Ok(value) if value["async"] == true => {}
            Ok(value) => self.finish(&value)?,
            Err(_) if action != "select" => self.finish(&json!({"ok":false}))?,
            Err(_) => {
                self.stop(s, INVALID);
                return Err(INVALID);
            }
        }
        Ok(Some(self.state()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ready() -> Pointer {
        Pointer {
            target: Some("window1".into()),
            token: "turn".into(),
            expiry: Some(Instant::now() + Duration::from_secs(5)),
            ..Default::default()
        }
    }
    #[test]
    fn rejects_unknown_targets_private_names_and_high_impact_labels() {
        let window = json!({"id":"x","exact":true,"hidden":false,"bundle":"demo","app":"Demo"});
        assert!(eligible(&window, &[]));
        assert!(!eligible(&window, &["demo.exe".to_string()]));
        let mut hidden = window;
        hidden["hidden"] = json!(true);
        assert!(!eligible(&hidden, &[]));
        for label in [
            "",
            "发送",
            "允许一次",
            "永久删除",
            "APPROVE",
            "sample\u{202e}name",
        ] {
            assert!(!named_button(label));
        }
        assert!(named_button("下一页"));
        assert!(movement("scroll", "left", None).is_err());
        assert!(movement("window", "jump", Some(4)).is_err());
        assert!(movement("move", "left", Some(1024)).is_err());
        assert_eq!(movement("move", "left", Some(4)), Ok((-4, 0)));
    }
    #[test]
    fn every_probe_and_every_click_is_consumed_and_bound_to_the_exact_target() -> Result<()> {
        let mut p = ready();
        let mut press = json!({"action":"press","id":"window1","label":"下一页","token":"turn","confirmed":true});
        assert!(p.authorize(&press).is_err());
        for fault in ["mismatch", "timeout", "success"] {
            p.pending = Some(Pending {
                job: "x".into(),
                action: "probe".into(),
                until: Instant::now() + Duration::from_secs(1),
            });
            p.finish(&json!({"ok":true,"label":"下一页","x":18,"y":3}))?;
            press["token"] = json!(p.token);
            let evidence = p.proof.as_mut().ok_or("no proof")?;
            press["proof"] = json!(evidence.token);
            if fault == "timeout" {
                evidence.until = Instant::now();
            }
            if fault == "mismatch" {
                press["id"] = json!("window2");
            }
            assert_eq!(p.authorize(&press).is_ok(), fault == "success");
            press["id"] = json!("window1");
            assert!(p.authorize(&press).is_err());
        }
        Ok(())
    }
    #[test]
    fn a_selected_record_has_no_writable_command_after_its_local_limit() {
        let mut p = ready();
        p.expiry = Some(Instant::now());
        let request =
            json!({"action":"move","direction":"up","step":4,"id":"window1","token":"turn"});
        assert!(p.authorize(&request).is_err());
    }
}
