//! Typed IPC boundary. All WebView requests are untrusted local input.
use moteshift::config::Preferences;
use moteshift::storage::{Result, Store};
use moteshift::text;
use moteshift_core::agent::Evidence;
use moteshift_core::residency::Mode;
use serde_json::{Value, json};

pub fn native(request: Value) -> Result<Value> {
    let raw = moteshift_platform::call(&request.to_string())?;
    let value: Value = serde_json::from_str(&raw).map_err(|_| "本机适配器响应异常")?;
    if value.get("error").is_some() {
        return Err("系统未完成操作，请重新核对目标和权限");
    }
    Ok(value)
}

fn value<'a>(request: &'a Value, key: &str, limit: usize) -> Result<&'a str> {
    request
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| s.len() <= limit && !s.contains('\0'))
        .ok_or("输入格式不正确")
}

#[derive(Default)]
enum Unlock {
    #[default]
    Idle,
    Holding(std::time::Instant),
    Released(std::time::Instant),
    Left(std::time::Instant),
}
impl Unlock {
    fn edge(&mut self, event: &str, now: std::time::Instant) -> &'static str {
        let stage = std::mem::take(self);
        match (stage, event) {
            (Self::Idle, "down") => {
                *self = Self::Holding(now);
                "holding"
            }
            (Self::Holding(at), "up")
                if (1200..=6000).contains(&now.saturating_duration_since(at).as_millis()) =>
            {
                *self = Self::Released(now);
                "released"
            }
            (Self::Released(at), "left")
                if now.saturating_duration_since(at).as_millis() < 3500 =>
            {
                *self = Self::Left(at);
                "confirming"
            }
            (Self::Left(at), "finish") if now.saturating_duration_since(at).as_millis() < 3500 => {
                "open"
            }
            _ => "idle",
        }
    }
}

// Presence, permissions and service health are distinct observations. A
// successful local configuration check never sends a request or reads a key.
fn service_status(p: &Preferences) -> &'static str {
    let Some(id) = p.selected.get("asr") else {
        return "missing";
    };
    let Some(endpoint) = p.services.iter().find(|s| &s.id == id && s.kind == "asr") else {
        return "missing";
    };
    if endpoint.transfer_url(p.boundary).is_err() {
        "blocked"
    } else {
        "configured"
    }
}

fn inventory_probe(testing: bool) -> Result<Value> {
    if testing {
        return Ok(
            json!({"count":0,"matched":false,"read":false,"isolation":false,
          "inventory_complete":true,"os":"测试环境","synthetic":true}),
        );
    }
    native(json!({"type":"device"}))
}

fn device_status(mut status: Value) -> Result<Value> {
    if !status.is_object() {
        return Err("设备状态未知");
    }
    let identity = match status["count"].as_u64() {
        Some(n) if n > 1 => "multiple",
        _ if status["inventory_complete"] == false => "uncertain",
        Some(0) if status["matched"] == false => "absent",
        Some(1) if status["matched"] == true => "single",
        _ => "uncertain",
    };
    status["identity"] = json!(identity);
    status["matched"] = json!(identity == "single");
    Ok(status)
}

struct Undo {
    text: String,
    selection: Option<(usize, usize)>,
}
struct Correction {
    token: String,
    scope: crate::selection::Scope,
    until: std::time::Instant,
}
pub(crate) fn blocked(value: &str, private: &[String]) -> bool {
    use moteshift::text::labels::comparison;
    if private.is_empty() {
        return false;
    }
    let value = comparison(value);
    private.iter().any(|s| {
        let normalized = comparison(s);
        let lower = normalized.trim_end_matches(['\\', '/']);
        let basename = lower.rsplit(['\\', '/']).next().unwrap_or_default();
        let stem = basename
            .strip_suffix(".exe")
            .or_else(|| basename.strip_suffix(".app"))
            .unwrap_or(basename);
        stem == value || basename == value || lower == value
    })
}

// Enabled only by the first ordinary save in a standalone hidden
// self-test. No request, user settings or device information is retained.
#[cfg(any(target_os = "macos", windows))]
#[derive(Default)]
pub(crate) struct SaveMarks {
    pub dispatch: Option<std::time::Instant>,
    pub media: Option<std::time::Instant>,
    pub stopped: Option<std::time::Instant>,
    pub writing: Option<std::time::Instant>,
    pub written: Option<std::time::Instant>,
    pub snapshot: Option<std::time::Instant>,
}

pub struct Session {
    #[cfg(any(target_os = "macos", windows))]
    pub(crate) save_marks: Option<SaveMarks>,
    pub inventory: crate::inventory::Inventory,
    release: Unlock,
    unlock_generation: Option<u64>,
    pub store: Store,
    pub locked: bool,
    pub sensitive: bool,
    pub revision: u64,
    pub preferences: Preferences,
    pub scratch: String,
    pub view: u64,
    pub edit: u64,
    undo: Option<Undo>,
    cleared: u64,
    restored: Option<(usize, usize)>,
    correction: Option<Correction>,
    pub testing: bool,
    pub monitored: bool,
    pub residency: Mode,
    pub light_pref: Option<bool>,
}

impl Session {
    pub fn new(store: Store, testing: bool) -> Result<Self> {
        let (revision, preferences) = store.settings()?;
        Ok(Self {
            #[cfg(any(target_os = "macos", windows))]
            save_marks: None,
            release: Unlock::default(),
            unlock_generation: None,
            store,
            locked: false,
            sensitive: false,
            revision,
            preferences,
            scratch: String::new(),
            view: 1,
            edit: 1,
            undo: None,
            cleared: 1,
            restored: None,
            correction: None,
            testing,
            monitored: false,
            inventory: crate::inventory::Inventory::default(),
            residency: Mode::Single,
            light_pref: Some(false),
        })
    }

    pub fn replace_draft(&mut self, next: String, remember: bool) -> Result<()> {
        if next.len() > 65536 || next.contains('\0') {
            return Err("草稿过长或包含无效字符");
        }
        let revision = self.edit.checked_add(1).ok_or("草稿修订号已耗尽")?;
        let previous = std::mem::replace(&mut self.scratch, next);
        self.correction = None;
        self.restored = None;
        self.undo = (remember && !self.private_context()).then_some(Undo {
            text: previous,
            selection: None,
        });
        self.edit = revision;
        Ok(())
    }

    pub fn replace_reviewed(
        &mut self,
        next: String,
        scope: Option<&crate::selection::Scope>,
        replacement: &str,
    ) -> Result<()> {
        self.replace_draft(next, true)?;
        if let Some(undo) = &mut self.undo {
            undo.selection = scope.and_then(|v| v.selected_range());
            if let Some((start, _)) = undo.selection {
                let units = replacement
                    .replace("\r\n", "\n")
                    .replace('\r', "\n")
                    .encode_utf16()
                    .count();
                self.restored = Some((start, start + units));
            }
        }
        Ok(())
    }
    pub fn restored_selection(&self) -> Value {
        self.restored.map_or(
            Value::Null,
            |(start, end)| json!({"start":start,"end":end,"edit":self.edit.to_string()}),
        )
    }
    #[cfg(any(target_os = "macos", windows))]
    pub(crate) fn draft_snapshot(&self) -> Value {
        if self.private_context() {
            return json!({"protected":true});
        }
        json!({"editorView":self.view.to_string(),"revision":self.revision,"edit":self.edit.to_string(),"draft":self.scratch,
            "undo":self.undo.is_some(),"restoredSelection":self.restored_selection()})
    }
    pub fn cancel_correction(&mut self) {
        self.correction = None;
    }
    pub(crate) fn draft_origin(&self, r: &Value) -> bool {
        r["editorView"]
            .as_str()
            .is_some_and(|v| v == self.view.to_string())
    }
    pub fn clear_draft(&mut self) {
        self.cancel_correction();
        self.undo = None;
        self.restored = None;
        self.scratch.clear();
        self.edit = self.edit.saturating_add(1);
        self.cleared = self.edit;
    }
    /// The host and the WebView can both observe the same focus loss. The
    /// second notification cannot invalidate new typing or advance twice.
    pub(crate) fn wipe_private(&mut self) -> Value {
        if self.cleared != self.edit {
            self.clear_draft();
        }
        json!({"type":"draftWiped","editorView":self.view.to_string(),"edit":self.edit.to_string(),"wipe":self.cleared.to_string()})
    }

    pub fn cancel_unlock(&mut self) {
        self.unlock_generation = None;
        self.release = Unlock::Idle;
    }
    pub fn tray_unlock(&mut self) -> Result<Value> {
        self.cancel_unlock();
        // Validate the current settings and receipt journal before releasing
        // either the UI mask or the host-side operation guard.
        let next = self.snapshot_for(false);
        self.commit_unlock(next)
    }
    fn commit_unlock(&mut self, next: Result<Value>) -> Result<Value> {
        let snapshot = next?;
        if snapshot["locked"] != false
            || snapshot["revision"] != self.revision
            || self.revision == 0
        {
            return Err("请先核对工作区状态");
        }
        self.locked = false;
        Ok(snapshot)
    }
    pub fn end_view(&mut self) {
        self.inventory.end();
        self.cancel_correction();
        self.cancel_unlock();
        self.view = self.view.saturating_add(1);
        if self.no_retention() {
            self.clear_draft();
        }
        let _ = self.call(json!({"type":"invalidate"}));
    }

    pub fn snapshot(&mut self) -> Result<Value> {
        self.snapshot_for(self.locked)
    }

    // Build the first post-unlock view in full before lifting the host guard.
    // A masked view has no valid configuration or editor revision to save.
    fn snapshot_for(&mut self, masked_view: bool) -> Result<Value> {
        let (revision, prefs) = self.store.settings()?;
        let old = self.no_retention();
        if self.revision != revision {
            self.cancel_correction();
        }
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
        // A locked renderer needs appearance only. Do not give it dictionaries,
        // custom prompts, addresses, private application names or receipts.
        let masked = Preferences {
            scale: self.preferences.scale,
            theme: self.preferences.theme.clone(),
            reduce_motion: self.preferences.reduce_motion,
            ..Preferences::default()
        };
        let prefs = if masked_view {
            &masked
        } else {
            &self.preferences
        };
        let pending = if masked_view { Vec::new() } else { pending };
        let asr = (!masked_view && !self.no_retention()).then(|| service_status(prefs));
        let point = if masked_view || self.no_retention() {
            Value::Null
        } else {
            match self.store.recognizer_point(revision) {
                Ok(Some(v)) => {
                    json!({"stamp":v.stamp,"id":v.service.as_ref().map(|s|&s.id), "allowed":v.service.as_ref().is_some_and(|v|v.transfer_url(prefs.boundary).is_ok())})
                }
                Ok(None) => Value::Null,
                Err(_) => json!({"unavailable":true}),
            }
        };
        Ok(
            json!({"wipe":if masked_view{"0".into()}else{self.cleared.to_string()},"editorView":if masked_view{"0".into()}else{self.view.to_string()},"revision":if masked_view{0}else{self.revision},"preferences":prefs,"asrStatus":asr,"recognizerPoint":point,
            "restoredSelection":if masked_view||self.no_retention(){Value::Null}else{self.restored_selection()},
            "blocked":pending,"edit":if masked_view{"0".into()}else{self.edit.to_string()},"undo":self.undo.is_some()&&!masked_view&&!self.no_retention(),"draft":if masked_view {""}else{&self.scratch},
            "inventory":self.inventory.generation().to_string(),"locked":masked_view,"private":self.no_retention(),"enforced":self.listed(),"platform":std::env::consts::OS,
            "build":if masked_view || self.no_retention() { Value::Null } else { crate::build_info::current() },
            "version":env!("CARGO_PKG_VERSION"),"monitored":self.monitored,"light":self.residency==Mode::Light,"single":self.residency==Mode::Single,"nextLight":self.light_pref,"capture":!self.testing,"readAloud":!self.testing}),
        )
    }

    pub fn private_context(&self) -> bool {
        self.locked || self.no_retention()
    }

    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub fn unsaved_content(&self) -> bool {
        !self.scratch.is_empty() || self.undo.is_some()
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    pub fn clean_workspace(&self) -> bool {
        !self.private_context() && self.scratch.is_empty() && self.undo.is_none()
    }
    pub fn no_retention(&self) -> bool {
        self.sensitive || self.listed()
    }

    fn listed(&self) -> bool {
        [
            "moteshift",
            "moteshift-desktop",
            "io.github.kangyishuai.moteshift",
            "轻遥",
        ]
        .iter()
        .any(|name| blocked(name, &self.preferences.private_apps))
    }

    #[cfg(any(target_os = "macos", windows))]
    pub fn watch_lifecycle(&mut self) {
        if self.testing {
            return;
        }
        let flags =
            native(json!({"type":"watchPower","on":true,"inventory":true})).unwrap_or(Value::Null);
        self.monitored = flags["ok"] == true;
        self.inventory.watching = flags["inventory"] == true;
    }

    pub fn call(&self, op: Value) -> Result<Value> {
        if self.private_context()
            && matches!(
                op["type"].as_str(),
                Some("export" | "copy" | "speak" | "voice_start" | "soundcheck_start")
            )
        {
            return Err("隐私模式禁止交付内容");
        }
        if self.testing {
            return match op["type"].as_str() {
                Some("device") => inventory_probe(true),
                Some("windows") => Ok(json!({"items":[]})),
                _ => Err("自测模式不触发系统操作"),
            };
        }
        native(op)
    }

    pub fn handle(&mut self, r: &Value) -> Result<Value> {
        let cmd = value(r, "type", 60)?;
        if self.locked && !matches!(cmd, "snapshot" | "unlock" | "unlock_step" | "emergency") {
            return Err("已锁定，请先在本机解锁");
        }
        match cmd {
            "snapshot" => self.snapshot(),
            "inventory_drop" => {
                self.inventory.drop_token(r);
                Ok(Value::Null)
            }
            "inventory_follow" | "inventory_refresh" => {
                if self.testing
                    || self.private_context()
                    || !self.monitored
                    || r["revision"] != self.revision
                    || self.store.settings()?.0 != self.revision
                    || self.call(json!({"type":"foreground"}))?["active"] != true
                {
                    return Err("请先解锁并回到前台，再重新核对连接");
                }
                let now = std::time::Instant::now();
                if cmd == "inventory_follow" {
                    if r["confirmed"] != true {
                        return Err("请先确认临时核对范围");
                    }
                    self.inventory.start(self.view, self.revision, now)
                } else {
                    let left = self.inventory.spend(self.view, self.revision, r, now)?;
                    let device = self
                        .inventory
                        .observe(|| device_status(inventory_probe(false)?))?;
                    Ok(json!({"device":device,"left":left}))
                }
            }
            "device" => {
                let testing = self.testing;
                self.inventory
                    .observe(|| device_status(inventory_probe(testing)?))
            }
            "launch" => Err("请在助手页重新核对应用"),
            "help" => {
                let key = value(r, "key", 30)?;
                let show_app =
                    cfg!(target_os = "macos") && key == "show_app" && !self.private_context();
                if !show_app
                    && !matches!(
                        key,
                        "pairing" | "read" | "accessibility" | "bluetooth" | "microphone"
                    )
                {
                    return Err("未知系统设置入口");
                }
                if self.testing || self.call(json!({"type":"foreground"}))?["active"] != true {
                    return Err("请在轻遥前台打开系统设置");
                }
                self.call(json!({"type":"help","key":key}))
            }
            "copy" => {
                if self.no_retention() {
                    return Err("隐私模式中不复制");
                }
                let range = crate::selection::Scope::local(self, &r["span"])?;
                self.call(json!({"type":"copy","text":range.fragment(self)?}))
            }
            // A user's explicit confirmation is tied to one edit. The
            // unconditional loss-of-focus wipe below remains independent.
            "private_erase" => {
                if !self.no_retention()
                    || !self.draft_origin(r)
                    || self.scratch.is_empty()
                    || r["confirmed"] != true
                    || r["wipe"]
                        .as_str()
                        .is_none_or(|v| v != self.cleared.to_string())
                    || r["edit"]
                        .as_str()
                        .is_none_or(|v| v != self.edit.to_string())
                    || r["revision"] != self.revision
                    || self.store.settings()?.0 != self.revision
                    || self.edit == u64::MAX
                    || (!self.testing && self.call(json!({"type":"foreground"}))?["active"] != true)
                {
                    return Err("私密草稿已改变，请重新核对");
                }
                Ok(self.wipe_private())
            }
            "private_clear" => {
                if !self.no_retention()
                    || !self.draft_origin(r)
                    || r["wipe"]
                        .as_str()
                        .is_none_or(|v| v != self.cleared.to_string())
                {
                    return Err("上下文已变化");
                }
                Ok(self.wipe_private())
            }
            "draft" => {
                if !self.draft_origin(r)
                    || self.no_retention()
                        && r["wipe"]
                            .as_str()
                            .is_none_or(|v| v != self.cleared.to_string())
                    || r["before"] != self.scratch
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
                self.replace_draft(previous.text, false)?;
                self.restored = previous.selection;
                self.snapshot()
            }
            "unlock" if self.testing => self.tray_unlock(),
            "unlock_step" if self.locked => {
                let edge = r["edge"].as_str().unwrap_or("cancel");
                let stamp = self.inventory.stamp();
                if !self.inventory.unchanged(stamp)
                    || r["inventory"].as_str().and_then(|v| v.parse::<u64>().ok()) != Some(stamp)
                    || self.unlock_generation.is_some_and(|v| v != stamp)
                {
                    self.cancel_unlock();
                    return Err("设备已变化，请从头解锁");
                }
                if !self.testing
                    && !self
                        .call(json!({"type":"foreground"}))
                        .is_ok_and(|d| d["active"] == true)
                {
                    self.cancel_unlock();
                    return Err("请在轻遥前台解锁");
                }
                let phase = self.release.edge(edge, std::time::Instant::now());
                self.unlock_generation = (!matches!(phase, "idle" | "open")).then_some(stamp);
                if phase == "open" {
                    let next = self.snapshot_for(false);
                    if !self.inventory.unchanged(stamp) {
                        self.cancel_unlock();
                        return Err("设备已变化，请从头解锁");
                    }
                    return self.commit_unlock(next);
                }
                if !self.inventory.unchanged(stamp) {
                    self.cancel_unlock();
                    return Err("设备已变化，请从头解锁");
                }
                Ok(json!({"phase":phase}))
            }
            "lock" | "emergency" => {
                if cmd == "lock" {
                    self.locked = true;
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
                }
                self.sensitive = next;
                self.snapshot()
            }
            "dictionary_sample" => {
                if self.private_context()
                    || r["revision"] != self.revision
                    || self.store.settings()?.0 != self.revision
                    || (!self.testing && self.call(json!({"type":"foreground"}))?["active"] != true)
                {
                    return Err("请重新核对项目词表");
                }
                text::dictionary::test_phrase(
                    &self.preferences,
                    value(r, "project", 90)?,
                    value(r, "sample", 16384)?,
                )
            }
            "workflow_preview" => {
                if self.private_context()
                    || r["revision"] != self.revision
                    || self.store.settings()?.0 != self.revision
                    || (!self.testing && self.call(json!({"type":"foreground"}))?["active"] != true)
                {
                    return Err("请回到前台重新核对流程");
                }
                let id = value(r, "workflow", 3)?;
                moteshift::workflow::preview(id, &self.preferences)
            }
            "command_preview" => {
                if self.private_context() {
                    return Err("请先核对草稿和隐私设置");
                }
                let span = crate::selection::Scope::read(self, &r["span"])?;
                Ok(
                    json!({"page":text::page_command(span.fragment(self)?),"edit":self.edit.to_string()}),
                )
            }
            "correct_drop" => {
                self.correction.take_if(|p| r["token"] == p.token);
                Ok(Value::Null)
            }
            "correct" | "correct_apply" => {
                let pending = if cmd == "correct_apply" {
                    Some(
                        self.correction
                            .take_if(|p| r["token"] == p.token)
                            .ok_or("请重新预览纠错结果")?,
                    )
                } else {
                    self.cancel_correction();
                    None
                };
                let scope = crate::selection::Scope::read(self, &r["span"])?;
                if pending.is_some_and(|p| scope != p.scope || std::time::Instant::now() >= p.until)
                {
                    return Err("原选区或确认时间已变化，请重新核对");
                }
                if self.store.settings()?.0 != self.revision {
                    return Err("工作流已变化");
                }
                let original = scope.fragment(self)?;
                let terms = self
                    .preferences
                    .dictionaries
                    .get(&self.preferences.dictionary)
                    .ok_or("请检查当前词表")?;
                let proposed = scope.correct(self, terms)?;
                if cmd == "correct_apply" {
                    if r["confirmed"] != true || r["proposed"] != proposed {
                        return Err("请重新核对变化");
                    }
                    crate::selection::require_review(original, &proposed, &r["reviewed"])?;
                    let next = scope.replace(self, original, &proposed)?;
                    self.replace_reviewed(next, Some(&scope), &proposed)?;
                    return self.snapshot();
                }
                let token = format!("{:016x}", moteshift::storage::local_ref()?);
                let preview = json!({"original":original,"text":proposed,"changes":text::changes(original,&proposed),
                    "span":scope.summary(),"token":token});
                if original != proposed {
                    self.correction = Some(Correction {
                        token,
                        scope,
                        until: std::time::Instant::now() + std::time::Duration::from_secs(120),
                    });
                }
                Ok(preview)
            }
            "save" => {
                let revision = r["revision"].as_u64().ok_or("缺少版本")?;
                if revision != self.revision {
                    return Err("当前页面的设置已变化，请重新核对");
                }
                let next: Preferences =
                    serde_json::from_value(r["preferences"].clone()).map_err(|_| "设置格式错误")?;
                if next.prompts != self.preferences.prompts {
                    return Err("修改提示词库前请逐项预览");
                }
                for item in &next.services {
                    if !self.preferences.services.contains(item) {
                        item.transfer_url(moteshift::config::Boundary::Cloud)?;
                        if item.is_realtime() {
                            item.realtime_address()?;
                        }
                        if item.kind == "agent" && item.model == "opencode-v2" {
                            moteshift::opencode::origin(item)?;
                        }
                    }
                }
                #[cfg(any(target_os = "macos", windows))]
                if let Some(marks) = self.save_marks.as_mut() {
                    marks.writing = Some(std::time::Instant::now());
                }
                let saved = self.store.save(revision, &next);
                #[cfg(any(target_os = "macos", windows))]
                if let Some(marks) = self.save_marks.as_mut() {
                    marks.written = Some(std::time::Instant::now());
                }
                saved?;
                self.undo = None;
                let result = self.snapshot();
                #[cfg(any(target_os = "macos", windows))]
                if let Some(marks) = self.save_marks.as_mut() {
                    marks.snapshot = Some(std::time::Instant::now());
                }
                result
            }
            "diagnostics" => {
                if self.private_context() {
                    return Err("隐私模式禁止交付内容");
                }
                if r.get("export").is_some() {
                    return Err("请先预览并确认本次摘要");
                }
                let status = self.call(json!({"type":"device"}))?;
                let info = json!({"schema":1,"version":env!("CARGO_PKG_VERSION"),"monitored":self.monitored,"light":self.residency==Mode::Light,"nextLight":self.light_pref,
                    "permissions":{"computer_mic":status["microphone"].as_bool(),
                        "bluetooth":status["bluetooth"].as_bool(),"accessibility":status["accessibility"].as_bool()},
                    "os":std::env::consts::OS,"architecture":std::env::consts::ARCH,
                    "read":status["read"].as_bool(),"matched":status["matched"].as_bool(),
                    "pending":self.store.journal()?.blocked_count()});
                Ok(info)
            }
            _ => Err("没有启用此操作"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_check_never_infers_service_or_device_access_from_labels() -> Result<()> {
        let mut p = Preferences::default();
        assert_eq!(service_status(&p), "configured");
        p.services[0].url = "https://example.org/transcribe".into();
        p.services[0].boundary = moteshift::config::Boundary::Cloud;
        assert_eq!(service_status(&p), "blocked");
        p.selected.clear();
        assert_eq!(service_status(&p), "missing");
        assert!(device_status(Value::Null).is_err());
        for (v, expected) in [
            (json!({}), "uncertain"),
            (
                json!({"count":1,"matched":true,"inventory_complete":false}),
                "uncertain",
            ),
            (json!({"count":1,"matched":false}), "uncertain"),
            (json!({"count":0,"matched":true}), "uncertain"),
            (json!({"count":0,"matched":false}), "absent"),
            (json!({"count":2,"matched":true}), "multiple"),
            (json!({"count":1,"matched":true}), "single"),
        ] {
            let status = device_status(v)?;
            assert_eq!(status["identity"], expected);
            assert_eq!(status["matched"], expected == "single");
        }
        Ok(())
    }

    #[test]
    fn short_repeated_or_expired_sequences_cannot_unlock() {
        use std::time::{Duration, Instant};
        let now = Instant::now();
        let t = |n| now + Duration::from_millis(n);
        for sequence in [
            vec![("down", 0), ("up", 1199), ("left", 1400), ("finish", 1500)],
            vec![("down", 0), ("left", 1300), ("finish", 1400)],
            vec![("down", 0), ("up", 1200), ("left", 1400), ("finish", 4700)],
            vec![
                ("down", 0),
                ("up", 1200),
                ("down", 1300),
                ("left", 1400),
                ("finish", 1500),
            ],
            vec![
                ("down", 0),
                ("up", 1200),
                ("cancel", 1300),
                ("left", 1400),
                ("finish", 1500),
            ],
        ] {
            let mut gate = Unlock::default();
            for (event, ms) in sequence {
                assert_ne!(gate.edge(event, t(ms)), "open");
            }
        }
        let mut gate = Unlock::default();
        for (event, ms) in [("down", 0), ("up", 1400), ("left", 1600)] {
            gate.edge(event, t(ms));
        }
        assert_eq!(gate.edge("finish", t(1750)), "open");
        assert_ne!(gate.edge("finish", t(1800)), "open");
    }
    #[test]
    fn pocket_lock_rejects_both_queued_and_split_device_steps() -> Result<()> {
        let dir =
            std::env::temp_dir().join(format!("mote-lock-{}", moteshift::storage::local_ref()?));
        let mut s = Session::new(Store::open(&dir)?, true)?;
        s.handle(&json!({"type":"lock"}))?;
        let step = |generation: &str, edge: &str| json!({"type":"unlock_step","inventory":generation,"edge":edge});
        assert_eq!(s.handle(&step("0", "down"))?["phase"], "holding");
        s.inventory.changes.announce();
        assert!(s.handle(&step("0", "up")).is_err());
        s.inventory.pending();
        assert!(s.handle(&step("0", "down")).is_err());
        assert_eq!(s.handle(&step("1", "down"))?["phase"], "holding");
        s.inventory.changes.announce();
        s.inventory.pending();
        assert!(s.handle(&step("2", "up")).is_err());
        assert!(s.locked);
        assert_eq!(s.snapshot()?["inventory"], "2");
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|_| "fixture")
    }
    #[test]
    fn failed_unlock_keeps_operation_guard_and_mask() -> Result<()> {
        let path =
            std::env::temp_dir().join(format!("mote-gate-{}", moteshift::storage::local_ref()?));
        let mut s = Session::new(Store::open(&path)?, true)?;
        s.replace_draft("local only".into(), false)?;
        s.preferences.custom_prompt = "private marker".into();
        s.revision = s.store.save(s.revision, &s.preferences)?;
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        assert!(!s.clean_workspace());
        s.handle(&json!({"type":"lock"}))?;
        assert!(s.commit_unlock(Err("synthetic storage error")).is_err());
        assert!(s.locked && s.snapshot()?["draft"] == "");
        assert!(!s.snapshot()?.to_string().contains("private marker"));
        assert!(s.handle(&json!({"type":"history"})).is_err());
        assert_eq!(s.tray_unlock()?["draft"], "local only");
        assert!(!s.locked);
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "fixture")
    }
    #[test]
    fn the_first_unlocked_reply_restores_settings_and_receipts_before_edits() -> Result<()> {
        use moteshift_core::agent::{Conversation, Intent};
        let path =
            std::env::temp_dir().join(format!("mote-return-{}", moteshift::storage::local_ref()?));
        let mut s = Session::new(Store::open(&path)?, true)?;
        s.preferences.microphone = "computer".into();
        s.preferences.services[0].name = "test custom service".into();
        s.preferences.custom_prompt = "fixture-only".into();
        s.revision = s.store.save(s.revision, &s.preferences)?;
        s.store.reserve(
            Conversation {
                device: 2,
                host: 2,
                session: 2,
            },
            true,
            Intent::Queue,
            &[Intent::Queue],
        )?;
        s.replace_draft("retained".into(), true)?;
        let mut before = s.snapshot()?;
        assert_eq!(before["build"], crate::build_info::current());
        let hidden = s.handle(&json!({"type":"lock"}))?;
        assert_eq!(hidden["build"], Value::Null);
        assert_eq!(hidden["editorView"], "0");
        assert!(
            hidden["draft"] == ""
                && hidden["blocked"] == json!([])
                && !hidden.to_string().contains("fixture-only")
        );
        let after = s.tray_unlock()?;
        assert_eq!(after["preferences"]["microphone"], "computer");
        let old = before["editorView"]
            .as_str()
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or("view")?;
        before["editorView"] = json!((old + 1).to_string());
        assert_eq!(after, before);
        assert!(s.handle(&json!({"type":"save","preferences":hidden["preferences"],"revision":hidden["revision"]})).is_err());
        assert_eq!(s.snapshot()?, before);
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "fixture")
    }

    #[test]
    fn private_clear_button_is_exact_while_blur_always_clears() -> Result<()> {
        let path = std::env::temp_dir().join(format!(
            "mote-manual-wipe-{}",
            moteshift::storage::local_ref()?
        ));
        let mut s = Session::new(Store::open(&path)?, true)?;
        s.handle(&json!({"type":"private","enabled":true}))?;
        assert!(s.snapshot()?["build"].is_null());
        s.replace_draft("one".into(), false)?;
        let mut clear = json!({"type":"private_erase","confirmed":true,"revision":s.revision,
            "editorView":s.view.to_string(),"wipe":s.cleared.to_string(),"edit":s.edit.to_string()});
        s.replace_draft("two".into(), false)?;
        s.replace_draft("one".into(), false)?;
        assert!(s.handle(&clear).is_err());
        clear["edit"] = json!(s.edit.to_string());
        for (key, value) in [
            ("editorView", json!("0")),
            ("confirmed", json!(false)),
            ("wipe", json!("0")),
            ("revision", json!(s.revision + 1)),
            ("edit", json!(s.edit)),
        ] {
            let mut bad = clear.clone();
            bad[key] = value;
            assert!(s.handle(&bad).is_err());
            assert_eq!(s.scratch, "one");
        }
        let closed = s.handle(&clear)?;
        assert_eq!(closed["type"], "draftWiped");
        assert!(closed.get("draft").is_none() && s.scratch.is_empty());
        assert_eq!(closed["edit"], closed["wipe"]);
        assert!(s.handle(&clear).is_err());
        s.replace_draft("new".into(), false)?;
        assert!(s.handle(&clear).is_err());
        assert_eq!(s.scratch, "new");
        let signal =
            json!({"type":"private_clear","editorView":s.view.to_string(),"wipe":closed["wipe"]});
        s.handle(&signal)?;
        assert!(s.scratch.is_empty());
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "fixture")
    }

    #[test]
    fn both_orders_of_private_focus_loss_retire_only_the_old_text() -> Result<()> {
        let path =
            std::env::temp_dir().join(format!("mote-wipe-{}", moteshift::storage::local_ref()?));
        let mut s = Session::new(Store::open(&path)?, true)?;
        s.handle(&json!({"type":"private","enabled":true}))?;
        for native_first in [true, false] {
            s.replace_draft("旧私密草稿".into(), false)?;
            let before = s.edit;
            let command = json!({"type":"private_clear","editorView":s.view.to_string(),"wipe":s.cleared.to_string()});
            if native_first {
                s.wipe_private();
                assert!(s.handle(&command).is_err());
            } else {
                s.handle(&command)?;
                s.wipe_private();
            }
            assert!(s.scratch.is_empty());
            assert_eq!(s.edit, before + 1);
            let mut fresh = json!({"type":"draft","text":"新输入","editorView":s.view.to_string(),"edit":s.edit.to_string(),"before":"","wipe":command["wipe"]});
            assert!(s.handle(&fresh).is_err());
            fresh["wipe"] = json!(s.cleared.to_string());
            s.handle(&fresh)?;
            assert!(s.handle(&command).is_err());
            assert_eq!(s.scratch, "新输入");
        }
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "cleanup")
    }

    #[test]
    fn private_or_locked_cannot_access_output_or_hidden_history() -> Result<()> {
        let dir =
            std::env::temp_dir().join(format!("mote-bridge-{}", moteshift::storage::local_ref()?));
        let mut app = Session::new(Store::open(&dir)?, true)?;
        app.handle(&json!({"type":"draft","editorView":app.view.to_string(),"text":"secret test phrase","edit":"1","before":""}))?;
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
    #[test]
    fn local_review_is_single_use_even_for_two_identical_phrases() -> Result<()> {
        let path =
            std::env::temp_dir().join(format!("ms-proof-{}", moteshift::storage::local_ref()?));
        let mut s = Session::new(Store::open(&path)?, true)?;
        let mut prefs = s.preferences.clone();
        prefs
            .dictionaries
            .get_mut(&prefs.dictionary)
            .ok_or("terms")?
            .push(moteshift::config::Term {
                source: "别发布".into(),
                replacement: "发布".into(),
            });
        s.store.save(s.revision, &prefs)?;
        s.snapshot()?;
        s.replace_draft("别发布 别发布".into(), false)?;
        let first = json!({"text":"别发布","selected":true,"start":0,"end":3,"edit":s.edit.to_string(),"revision":s.revision});
        for case in 0..5 {
            let proof = s.handle(&json!({"type":"correct","span":first}))?;
            let good = json!({"type":"correct_apply","span":first,"token":proof["token"],"proposed":"发布","confirmed":true,"reviewed":["negative"]});
            let mut req = good.clone();
            match case {
                0 => {
                    req["span"]["start"] = json!(4);
                    req["span"]["end"] = json!(7);
                }
                1 => s.correction.as_mut().ok_or("review")?.until = std::time::Instant::now(),
                2 => {
                    s.handle(&json!({"type":"correct_drop","token":proof["token"]}))?;
                }
                3 => {
                    s.handle(&json!({"type":"correct","span":first}))?;
                }
                _ => s.cancel_correction(),
            }
            assert!(s.handle(&req).is_err() && s.handle(&good).is_err());
            assert_eq!(s.scratch, "别发布 别发布");
        }
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "cleanup")
    }
}
