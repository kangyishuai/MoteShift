//! Typed IPC boundary. All WebView requests are untrusted local input.
use moteshift::config::Preferences;
use moteshift::storage::{Result, Store};
use moteshift::text;
use moteshift_core::agent::Evidence;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn native(request: Value) -> Result<Value> {
    let raw = moteshift_platform::call(&request.to_string())?;
    let value: Value = serde_json::from_str(&raw).map_err(|_| "本机适配器响应异常")?;
    if value.get("error").is_some() {
        return Err("系统未完成操作，请重新核对目标和权限");
    }
    Ok(value)
}

fn now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|t| t.as_secs())
        .map_err(|_| "本机时钟不可用")
}

fn value<'a>(request: &'a Value, key: &str, limit: usize) -> Result<&'a str> {
    request
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| s.len() <= limit && !s.contains('\0'))
        .ok_or("输入格式不正确")
}

pub struct Session {
    pub store: Store,
    pub locked: bool,
    pub sensitive: bool,
    pub revision: u64,
    pub preferences: Preferences,
    pub scratch: String,
    pub view: u64,
    pub edit: u64,
    undo: Option<String>,
    import: Option<(u64, Preferences)>,
    pub testing: bool,
}

impl Session {
    pub fn new(store: Store, testing: bool) -> Result<Self> {
        let (revision, preferences) = store.settings()?;
        Ok(Self {
            store,
            locked: false,
            sensitive: false,
            revision,
            preferences,
            scratch: String::new(),
            view: 1,
            edit: 1,
            undo: None,
            import: None,
            testing,
        })
    }

    pub fn replace_draft(&mut self, next: String, remember: bool) -> Result<()> {
        if next.len() > 65536 || next.contains('\0') {
            return Err("草稿过长或包含无效字符");
        }
        let revision = self.edit.checked_add(1).ok_or("草稿修订号已耗尽")?;
        let previous = std::mem::replace(&mut self.scratch, next);
        self.undo = (remember && !self.private_context()).then_some(previous);
        self.edit = revision;
        Ok(())
    }

    pub fn clear_draft(&mut self) {
        self.undo = None;
        self.scratch.clear();
        self.edit = self.edit.saturating_add(1);
    }

    pub fn end_view(&mut self) {
        self.view = self.view.saturating_add(1);
        self.import = None;
        if self.no_retention() {
            self.clear_draft();
        }
        let _ = self.call(json!({"type":"invalidate"}));
    }

    pub fn snapshot(&mut self) -> Result<Value> {
        let (revision, prefs) = self.store.settings()?;
        let old = self.no_retention();
        self.revision = revision;
        self.preferences = prefs;
        if old != self.no_retention() {
            self.clear_draft();
        }
        let pending = self
            .store
            .journal()?
            .snapshot()
            .1
            .into_iter()
            .map(|(op, state)| json!({"id":op.serial.to_string(),"queued":state==Evidence::Queued}))
            .collect::<Vec<_>>();
        Ok(
            json!({"revision":self.revision,"preferences":self.preferences,
            "blocked":pending,"edit":self.edit.to_string(),"undo":self.undo.is_some()&&!self.private_context(),"draft":if self.locked {""}else{&self.scratch},
            "locked":self.locked,"private":self.no_retention(),"enforced":self.listed(),"platform":std::env::consts::OS,
            "version":env!("CARGO_PKG_VERSION"),"capture":!self.testing,"readAloud":!self.testing}),
        )
    }

    pub fn private_context(&self) -> bool {
        self.locked || self.no_retention()
    }

    pub fn no_retention(&self) -> bool {
        self.sensitive || self.listed()
    }

    fn listed(&self) -> bool {
        self.preferences.private_apps.iter().any(|s| {
            matches!(
                s.to_lowercase().as_str(),
                "moteshift" | "moteshift-desktop" | "io.github.kangyishuai.moteshift" | "轻遥"
            )
        })
    }

    pub fn call(&self, op: Value) -> Result<Value> {
        if self.private_context()
            && matches!(
                op["type"].as_str(),
                Some("export" | "copy" | "speak" | "voice_start")
            )
        {
            return Err("隐私模式禁止交付内容");
        }
        if self.testing {
            return match op["type"].as_str() {
                Some("device") => Ok(
                    json!({"count":0,"matched":false,"read":false,"isolation":false,
                    "os":"测试环境","synthetic":true}),
                ),
                Some("windows") => Ok(json!({"items":[]})),
                Some("apps") => Ok(json!({"installed":{}})),
                _ => Err("自测模式不触发系统操作"),
            };
        }
        native(op)
    }

    pub fn handle(&mut self, r: &Value) -> Result<Value> {
        let cmd = value(r, "type", 60)?;
        if self.locked && !matches!(cmd, "snapshot" | "unlock" | "emergency" | "device") {
            return Err("已锁定，请先在本机解锁");
        }
        match cmd {
            "snapshot" => self.snapshot(),
            "leave_windows" => self.call(json!({"type":"invalidate"})),
            "device" | "windows" | "apps" => self.call(json!({"type":cmd})),
            "focus" => self.call(json!({"type":"focus","id":value(r,"id",128)?})),
            "launch" => {
                let app = value(r, "app", 30)?;
                if !matches!(app, "codex" | "claude" | "opencode" | "dsh" | "antigravity") {
                    return Err("应用不在允许列表中");
                }
                self.call(json!({"type":"launch","app":app}))
            }
            "help" => self.call(json!({"type":"help","key":value(r,"key",30)?})),
            "copy" => {
                if self.no_retention() {
                    return Err("隐私模式中不复制");
                }
                self.call(json!({"type":"copy","text":value(r,"text",65536)?}))
            }
            "private_clear" => {
                if !self.no_retention() {
                    return Err("上下文已变化");
                }
                self.clear_draft();
                Ok(json!({"edit":self.edit.to_string()}))
            }
            "draft" => {
                if r["before"] != self.scratch
                    || r["edit"].as_str().and_then(|v| v.parse::<u64>().ok()) != Some(self.edit)
                {
                    return Err("当前草稿已改变，已保留最新版本");
                }
                self.replace_draft(value(r, "text", 65536)?.to_owned(), false)?;
                Ok(json!({"edit":self.edit.to_string(),"undo":false}))
            }
            "undo_draft" => {
                if self.private_context()
                    || r["edit"].as_str().and_then(|s| s.parse::<u64>().ok()) != Some(self.edit)
                    || r["before"] != self.scratch
                {
                    return Err("草稿已变化，为保留新内容未撤回");
                }
                let previous = self.undo.take().ok_or("没有可撤回的文字")?;
                self.replace_draft(previous, false)?;
                self.snapshot()
            }
            "lock" | "emergency" | "unlock" => {
                if cmd == "lock" {
                    self.locked = true;
                }
                if cmd == "unlock" {
                    self.locked = false;
                }
                if self.no_retention() {
                    self.clear_draft();
                }
                self.end_view();
                self.snapshot()
            }
            "private" => {
                let next = r["enabled"].as_bool().ok_or("缺少隐私模式选项")?;
                if !next && self.listed() {
                    return Err("轻遥在私密清单中。请先在隐私设置中核对这项限制");
                }
                if next != self.sensitive {
                    self.clear_draft();
                    self.import = None;
                }
                self.sensitive = next;
                self.snapshot()
            }
            "command_preview" => {
                if self.private_context()
                    || r["text"] != self.scratch
                    || r["edit"].as_str().and_then(|s| s.parse::<u64>().ok()) != Some(self.edit)
                    || self.scratch.trim().is_empty()
                {
                    return Err("请先核对草稿和隐私设置");
                }
                Ok(json!({"page":text::page_command(&self.scratch),"edit":self.edit.to_string()}))
            }
            "correct" => {
                let original = value(r, "text", 16384)?;
                let terms = self
                    .preferences
                    .dictionaries
                    .get(&self.preferences.dictionary)
                    .ok_or("请检查当前词表")?;
                let proposed = text::replace(original, terms)?;
                Ok(json!({"text":proposed,"risks":text::risks(original,&proposed)}))
            }
            "expand" => {
                let index = r["index"].as_u64().ok_or("模板不存在")? as usize;
                let prompt = self.preferences.prompts.get(index).ok_or("模板已移除")?;
                let supplied =
                    serde_json::from_value(r["variables"].clone()).map_err(|_| "变量格式错误")?;
                Ok(json!({"text":text::template(&prompt.text,&supplied)?}))
            }
            "save" => {
                let revision = r["revision"].as_u64().ok_or("缺少版本")?;
                let next: Preferences =
                    serde_json::from_value(r["preferences"].clone()).map_err(|_| "设置格式错误")?;
                self.store.save(revision, &next)?;
                self.undo = None;
                self.import = None;
                self.snapshot()
            }
            "history" => {
                if self.no_retention() {
                    return Err("隐私模式中历史记录已停用");
                }
                let rows = self.store.entries(now()?)?;
                Ok(json!(
                    rows.into_iter()
                        .map(|(id, t, body)| (id, t, body.chars().take(80).collect::<String>()))
                        .collect::<Vec<_>>()
                ))
            }
            "restore_history" => {
                if self.no_retention() {
                    return Err("当前不允许调取历史");
                }
                let id = r["id"].as_u64().ok_or("记录编号错误")?;
                let text = self
                    .store
                    .entries(now()?)?
                    .into_iter()
                    .find(|(key, _, _)| *key == id)
                    .ok_or("记录过期或已删除")?
                    .2;
                Ok(json!({"text":text}))
            }
            "remember" => {
                let rev = r["revision"].as_u64().ok_or("请检查设置版本")?;
                if self.private_context()
                    || r["text"] != self.scratch
                    || !self
                        .store
                        .remember(rev, value(r, "text", 16384)?, false, now()?)?
                {
                    return Err("历史保留已关闭，或配置已变化");
                }
                Ok(json!({"ok":true}))
            }
            "clear_history" => {
                self.store.clear_history()?;
                Ok(Value::Null)
            }
            "backup" => {
                if self.no_retention() {
                    return Err("隐私模式中不导出");
                }
                self.call(
                    json!({"type":"export","name":"backup","text":self.preferences.backup()?}),
                )
            }
            "import_preview" => {
                self.import = None;
                let data = self.call(json!({"type":"import"}))?;
                if data["cancelled"] == true {
                    return Ok(data);
                }
                let incoming = self.preferences.restore(value(&data, "text", 262144)?)?;
                let summary = json!({"terms":incoming.dictionaries.len(),"prompts":incoming.prompts.len(),
                    "bindings":incoming.bindings.len(),"theme":incoming.theme});
                self.import = Some((self.revision, incoming));
                Ok(summary)
            }
            "import_apply" => {
                let (rev, next) = self.import.take().ok_or("请重新预览备份")?;
                self.store.save(rev, &next)?;
                self.snapshot()
            }
            "rollback" => {
                self.store.rollback(self.revision)?;
                self.import = None;
                self.snapshot()
            }
            "diagnostics" => {
                let status = self.call(json!({"type":"device"}))?;
                let info = json!({"schema":1,"version":env!("CARGO_PKG_VERSION"),"capture":!self.testing,"readAloud":!self.testing,
                    "os":std::env::consts::OS,"architecture":std::env::consts::ARCH,
                    "read":status["read"].as_bool(),"matched":status["matched"].as_bool(),
                    "pending":self.store.journal()?.blocked_count()});
                if r["export"] == true {
                    self.call(json!({"type":"export","name":"report","text":info.to_string()}))
                } else {
                    Ok(info)
                }
            }
            _ => Err("没有启用此操作"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_or_locked_cannot_access_output_or_hidden_history() -> Result<()> {
        let dir =
            std::env::temp_dir().join(format!("mote-bridge-{}", moteshift::storage::local_ref()?));
        let mut app = Session::new(Store::open(&dir)?, true)?;
        app.handle(&json!({"type":"draft","text":"secret test phrase","edit":"1","before":""}))?;
        let report = app.handle(&json!({"type":"diagnostics"}))?;
        assert!(!report.to_string().contains("secret test phrase"));
        app.handle(&json!({"type":"private","enabled":true}))?;
        assert!(app.scratch.is_empty());
        assert_eq!(
            app.handle(&json!({"type":"diagnostics","export":true})),
            Err("隐私模式禁止交付内容")
        );
        for cmd in ["history", "backup", "copy", "remember", "execute"] {
            assert!(app.handle(&json!({"type":cmd,"text":"xyz"})).is_err());
        }
        app.handle(&json!({"type":"lock"}))?;
        assert!(app.handle(&json!({"type":"windows"})).is_err());
        assert!(
            app.handle(&json!({"type":"private","enabled":false}))
                .is_err()
        );
        drop(app);
        std::fs::remove_dir_all(dir).map_err(|_| "cleanup")
    }
}
