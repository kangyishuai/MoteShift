//! Foreground, window-bound positioning. No persisted targets, click
//! addresses, synthetic mouse-downs or automatic retries.
use crate::session::Session;
use moteshift::storage::{Result, local_ref};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

const ACTION_TIMEOUT: Duration = Duration::from_secs(4);
const CONTROL: Duration = Duration::from_secs(90);
const INVALID: &str = "目标已变化或不支持此动作。请重新核对。";
const UNCERTAIN: &str = "动作结果未确认，请查看原窗口。不会自动重试。";
const OFF: &str = "请先停止其他操作，保持轻遥在前台";
struct Pending {
    job: String,
    action: String,
    chosen: Option<String>,
    until: Instant,
}
struct Proof {
    label: String,
    token: String,
    until: Instant,
}
#[derive(Default)]
pub struct Pointer {
    revision: Option<u64>,
    observation: std::cell::Cell<u64>,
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
    s.len() <= 300 && !s.trim().is_empty() && !s.chars().any(moteshift::text::labels::hidden)
}
pub(crate) fn eligible(window: &Value, private: &[String]) -> bool {
    use moteshift::text::labels::comparison;
    let bundle = window["bundle"].as_str().unwrap_or("");
    let label = window["app"].as_str().unwrap_or("");
    if !printable(bundle) || !printable(label) {
        return false;
    }
    let identity = comparison(bundle);
    let app = comparison(label);
    let own = [
        "moteshift",
        "moteshift-desktop",
        "com.apple.securityagent",
        "com.apple.systempreferences",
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
        && !own.contains(&identity.as_str())
        && !own.contains(&app.as_str())
        && !crate::targets::task::assistant_alias(&app)
        && !crate::targets::task::assistant_alias(&identity)
        && !crate::targets::task::blocked(&app, private)
        && !crate::targets::task::blocked(&identity, private)
}
fn named_button(label: &str) -> bool {
    if !printable(label) {
        return false;
    }
    let mut lower = moteshift::text::labels::comparison(label);
    lower.retain(|c| !c.is_whitespace());
    !matches!(
        lower.trim(),
        "ok" | "yes" | "确认" | "确定" | "继续" | "continue" | "agree"
    ) && ![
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
        self.observation
            .set(self.observation.get().saturating_add(1));
        json!({"type":"pointer","observation":self.observation.get().to_string(),"windows":if self.target.is_none()&&self.pending.is_none(){self.windows.clone()}else{vec![]},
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
            observation: self.observation.clone(),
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
                if !self
                    .windows
                    .iter()
                    .any(|w| w["id"] == id && r["choice"] == *w)
                {
                    return Err(INVALID);
                }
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
        let now = Instant::now();
        if now >= req.until || self.expiry.is_none_or(|d| now >= d) {
            return Err(INVALID);
        }
        if req.action == "select" {
            if r["ok"] != true || self.target.is_some() {
                return Err(INVALID);
            }
            let id = req.chosen.ok_or(INVALID)?;
            if !self.windows.iter().any(|w| w["id"] == id) {
                return Err(INVALID);
            }
            self.target = Some(id);
            // Count from dispatch so slow replies cannot extend native control.
            self.expiry = Some(req.until + (CONTROL - ACTION_TIMEOUT));
        }
        if r["ok"] != true {
            // A probe may miss without losing its original window. No
            // other refusal can grant a new turn or restore a click proof.
            if req.action != "probe" || r["ok"] != false || r["targetValid"] != true {
                return Err(UNCERTAIN);
            }
            self.proof = None;
            self.token = nonce()?;
            self.label = "位置被遮挡或没有可核对的按钮";
            return Ok(());
        }
        self.token = nonce()?;
        self.positioning = req.action == "window";
        self.point = r["x"].as_i64().zip(r["y"].as_i64());
        self.label = match req.action.as_str() {
            "select" => "仅操作已选择的窗口",
            "probe" => {
                self.proof = None;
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
        if self.revision != Some(s.revision) || !foreground(s) || self.finish(msg).is_err() {
            return self.stop(s, UNCERTAIN);
        }
        Some(self.state())
    }

    fn install(
        &mut self,
        list: &Value,
        private: &[String],
        revision: u64,
        live: impl FnOnce() -> bool,
    ) -> Result<()> {
        let windows = crate::targets::checked_rows(list)?
            .into_iter()
            .filter(|(v, unique)| {
                *unique
                    && eligible(v, private)
                    && v["title"]
                        .as_str()
                        .is_some_and(|s| !s.trim().is_empty() && s.len() <= 1024)
            })
            .map(|(v, _)| v.clone())
            .collect();
        let token = nonce()?;
        if !live() {
            return Err(OFF);
        }
        self.windows = windows;
        self.token = token;
        self.revision = Some(revision);
        self.expiry = Some(Instant::now() + Duration::from_secs(30));
        self.label = if self.windows.is_empty() {
            "没有能准确核对的普通窗口。请检查权限、重名或私密清单。"
        } else {
            "请在 30 秒内选择一个窗口"
        };
        Ok(())
    }

    pub fn handle(
        &mut self,
        s: &Session,
        r: &Value,
        busy: bool,
        live: impl Fn() -> bool,
    ) -> Result<Option<Value>> {
        let kind = r["type"].as_str().unwrap_or("");
        if !kind.starts_with("pointer_") {
            return Ok(None);
        }
        if kind == "pointer_stop" {
            self.stop(s, "已停止指针控制");
            return Ok(Some(self.state()));
        }
        if busy || !live() || r["revision"] != s.revision || !foreground(s) {
            self.stop(s, OFF);
            return Err(OFF);
        }
        self.expire(s);
        if kind == "pointer_list" && r["confirmed"] == true {
            self.stop(s, "重新选择窗口");
            let private = s
                .preferences
                .private_apps
                .iter()
                .map(|v| v.trim())
                .collect::<Vec<_>>();
            let generation = s.inventory.stamp();
            let result = s
                .call(json!({"type":"windows","private":private}))
                .and_then(|list| {
                    self.install(&list, &s.preferences.private_apps, s.revision, || {
                        foreground(s) && s.inventory.unchanged(generation) && live()
                    })
                });
            if let Err(e) = result {
                let _ = s.call(json!({"type":"invalidate"}));
                return Err(e);
            }
            return Ok(Some(self.state()));
        }
        if kind != "pointer_action" || self.revision != Some(s.revision) {
            return Err(INVALID);
        }
        let (action, dx, dy) = self.authorize(r)?;
        let job = nonce()?;
        let chosen = if action == "select" {
            Some(r["id"].as_str().ok_or(INVALID)?.to_owned())
        } else {
            None
        };
        let id = chosen
            .as_ref()
            .or(self.target.as_ref())
            .ok_or(INVALID)?
            .clone();
        let window = self.windows.iter().find(|w| w["id"] == id).ok_or(INVALID)?;
        let private = s
            .preferences
            .private_apps
            .iter()
            .map(|v| v.trim())
            .collect::<Vec<_>>();
        let request = json!({"type":"pointer","id":id,"action":action,"dx":dx,"dy":dy,"job":job,
            "app":window["app"],"title":window["title"],"bundle":window["bundle"],"private":private});
        self.pending = Some(Pending {
            chosen,
            job: job.clone(),
            action: action.to_string(),
            until: Instant::now() + ACTION_TIMEOUT,
        });
        self.token.clear();
        self.label = "正在核对位置";
        let answer = s.call(request);
        if !live() || !foreground(s) {
            self.stop(s, OFF);
            return Err(OFF);
        }
        let receipt = match answer {
            Ok(value) if value["async"] == true => Ok(()),
            Ok(value) => self.finish(&value),
            Err(_) if action == "select" => Err(INVALID),
            Err(_) => Err(UNCERTAIN),
        };
        if let Err(e) = receipt {
            self.stop(s, UNCERTAIN);
            return Err(e);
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
        for name in ["Ｃｏｄｅｘ", "ＭｏｔｅＳｈｉｆｔ", "ＭＳＴＳＣ", "ＵＵ远程"]
        {
            let mut other = window.clone();
            other["app"] = json!(name);
            assert!(!eligible(&other, &[]));
        }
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
    fn ambiguous_or_disguised_buttons_never_issue_a_click_proof() -> Result<()> {
        let mut p = ready();
        for label in [
            "发\u{ad}送",
            "允许\u{1d173}",
            "下一\u{1bca0}页",
            "ＯＫ",
            "ＳＥＮＤ",
            "Ａｐｐｒｏｖｅ",
            "确  定",
            "ｄｅｌｅｔｅ",
            "s\u{3000}ubmit",
        ] {
            assert!(!named_button(label));
            p.pending = Some(Pending {
                job: "synthetic".into(),
                action: "probe".into(),
                chosen: None,
                until: Instant::now() + Duration::from_secs(2),
            });
            p.finish(&json!({"ok":true, "label":label}))?;
            assert!(p.proof.is_none());
        }
        Ok(())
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
                chosen: None,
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
    fn only_an_explicit_probe_miss_on_a_verified_window_allows_another_turn() {
        for action in ["probe", "move", "window", "scroll", "press"] {
            for current in [true, false] {
                let mut p = ready();
                p.token.clear();
                p.pending = Some(Pending {
                    job: "j".into(),
                    action: action.into(),
                    chosen: None,
                    until: Instant::now() + ACTION_TIMEOUT,
                });
                let allowed = action == "probe" && current;
                assert_eq!(
                    p.finish(&json!({"ok":false,"targetValid":current})).is_ok(),
                    allowed
                );
                assert_eq!(!p.token.is_empty(), allowed);
                assert!(p.proof.is_none());
            }
        }
    }
    #[test]
    fn require_a_timely_positive_selection_before_any_control() {
        for reason in [
            "accepted",
            "rejected",
            "timeout",
            "expired",
            "unmatched",
            "unknown",
        ] {
            let window = json!({"app":"Editor","title":"Note","bundle":"example","id":"one","exact":true,"hidden":false});
            let mut p = Pointer::default();
            assert!(
                p.install(&json!({"items":[window]}), &[], 1, || true)
                    .is_ok()
            );
            let pick = json!({"action":"select","choice":window,"confirmed":true,"token":p.token,"id":"one"});
            let mut stale = pick.clone();
            stale["choice"]["title"] = json!("replaced");
            assert!(p.authorize(&stale).is_err());
            assert!(p.authorize(&pick).is_ok());
            assert!(p.target.is_none());
            assert!(
                p.authorize(&json!({"id":"one","action":"probe","token":p.token}))
                    .is_err()
            );
            let now = Instant::now();
            let until = if reason == "timeout" {
                now
            } else {
                now + ACTION_TIMEOUT
            };
            if reason == "expired" {
                p.expiry = Some(now);
            }
            p.pending = Some(Pending {
                job: "choose".into(),
                action: "select".into(),
                chosen: Some(
                    if reason == "unmatched" {
                        "other"
                    } else {
                        "one"
                    }
                    .into(),
                ),
                until,
            });
            p.token.clear();
            let status = p.state();
            assert!(status["selected"].is_null() && status["windows"] == json!([]));
            let result = if reason == "unknown" {
                json!({})
            } else {
                json!({"ok":reason!="rejected"})
            };
            let accepted = reason == "accepted";
            assert_eq!(p.finish(&result).is_ok(), accepted);
            assert_eq!(p.target.is_some(), accepted);
            if accepted {
                assert_eq!(p.expiry, Some(now + CONTROL));
            }
            assert_eq!(
                p.authorize(&json!({"id":"one","action":"probe","token":p.token}))
                    .is_ok(),
                accepted
            );
            assert_eq!(
                p.authorize(
                    &json!({"id":"one","action":"move","direction":"up","step":4,"token":p.token})
                )
                .is_ok(),
                accepted
            );
            assert!(p.finish(&result).is_err());
        }
    }
    #[test]
    fn reject_expired_list_results_and_omit_ambiguous_or_private_rows() -> Result<()> {
        let make = |id: &str, title: &str| json!({"app":"Editor","title":title,"bundle":"example","id":id,"exact":true,"hidden":false});
        let items =
            json!({"items":[make("0","README"),make("1","ＲＥＡＤＭＥ"),make("2","other")]});
        let twins = json!({"items":[make("a","Café"),make("b","Café"),make("c","Cafe\u{301}")]});
        let mut ids = Pointer::default();
        ids.install(&twins, &[], 1, || true)?;
        assert!(ids.windows.is_empty());
        let mut p = Pointer::default();
        assert!(p.install(&items, &[], 1, || false).is_err());
        assert!(p.token.is_empty() && p.windows.is_empty() && p.deadline().is_none());
        let mut routines = crate::actions::Actions::default();
        let barrier = routines.control.clone();
        let entered = barrier.current();
        assert!(routines.leave_for_input().is_none());
        p.install(&items, &[], 1, || entered == barrier.current())?;
        assert_eq!(p.windows, vec![make("2", "other")]);
        routines.stop(true);
        assert!(
            Pointer::default()
                .install(&items, &[], 1, || entered == barrier.current())
                .is_err()
        );
        p = Pointer::default();
        p.install(&items, &[r"C:\tools\Editor.exe".into()], 1, || true)?;
        assert!(p.windows.is_empty());
        let repeated = json!({"items":[make("x","A"),make("x","B")]});
        assert!(p.install(&repeated, &[], 1, || true).is_err());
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
