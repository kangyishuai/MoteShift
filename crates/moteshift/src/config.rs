//! Validated preferences, portable imports and endpoint boundaries.
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use url::{Host, Url};

/// Maximum input size before any JSON parsing.
pub const MAX_CONFIG: usize = 256 * 1024;

/// Editable, portable preferences. Permissions and credentials live outside this document.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Preferences {
    /// Schema version, independent of the application.
    pub schema: u32,
    /// System, light or dark.
    pub theme: String,
    /// UI locale.
    pub language: String,
    /// UI scale in percent.
    pub scale: u16,
    /// Long-press threshold.
    pub hold_ms: u16,
    /// Maximum interval between two taps.
    pub double_ms: u16,
    /// Automatic expiry of local draft history. Zero disables retention.
    pub history_minutes: u16,
    /// Workflow template W01 through W12.
    pub workflow: String,
    /// Processing boundary, ordered from device to internet.
    pub boundary: Boundary,
    /// Selected microphone. No automatic fallback.
    pub microphone: String,
    /// Declared service destinations. IDs are local aliases.
    pub services: Vec<Service>,
    /// Selected service ID per stage.
    pub selected: BTreeMap<String, String>,
    /// Named workspace dictionaries. Replacements never cascade.
    pub dictionaries: BTreeMap<String, Vec<Term>>,
    /// Active dictionary.
    pub dictionary: String,
    /// Hand-written draft templates, not shell commands.
    pub prompts: Vec<Prompt>,
    /// Editable prompt for W12, never executed as code.
    pub custom_prompt: String,
    /// Declarative keyboard choices. Unknown positions are preserved, never executed.
    pub bindings: BTreeMap<String, String>,
    /// Applications in which capture, export and history are disabled.
    pub private_apps: Vec<String>,
    /// Disallow motion beyond the system preference.
    pub reduce_motion: bool,
}

/// One user-controlled deterministic correction or hotword.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Term {
    /// Spellings to recognize.
    pub source: String,
    /// Empty means a hotword without a rewrite.
    pub replacement: String,
}

/// A user-authored prompt inserted into an editable draft.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prompt {
    /// Title shown in the panel.
    pub name: String,
    /// Plain text. Variable interpolation is explicit.
    pub text: String,
}

/// Highest authorized destination. Payloads require all parties to allow that boundary.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Boundary {
    /// A numeric loopback endpoint only.
    Local,
    /// A private literal address with authenticated transport.
    Lan,
    /// An explicitly configured internet endpoint.
    Cloud,
}

/// A service configuration. No key or token belongs in the URL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// Local identifier.
    pub id: String,
    /// Human-readable label.
    pub name: String,
    /// One protocol role.
    pub kind: String,
    /// Full URL including the API path.
    pub url: String,
    /// Downstream routing declared by the user, including proxies.
    pub boundary: Boundary,
    /// Optional provider-specific model.
    pub model: String,
    /// Limit one request.
    pub timeout_secs: u16,
    /// Optional declarative adapter. An old configuration retains the original contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mapping: Option<Fields>,
}

/// A constrained, portable description of the payload shape. No templates,
/// expression evaluation, custom code or extra headers are accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fields {
    /// Multipart file parameter, used only for speech services.
    pub file: String,
    /// Optional ISO language hint, empty to let the provider decide.
    pub language: String,
    /// One of hotwords, prompt or off.
    pub hints: String,
    /// Request a JSON response explicitly when supported.
    pub request_json: bool,
    /// Path to the output string using a small subset of JSON Pointer.
    pub result: String,
}
impl Fields {
    /// Defaults for the two supported response types.
    pub fn standard(kind: &str) -> Self {
        Self {
            file: "file".into(),
            language: String::new(),
            hints: "hotwords".into(),
            request_json: true,
            result: if kind == "llm" {
                "/choices/0/message/content".into()
            } else {
                "/text".into()
            },
        }
    }
    /// Reject embedded header characters, ambiguous parameters, selectors,
    /// code and unknown modes before any transport can be opened.
    pub fn check(&self, kind: &str) -> Result<(), &'static str> {
        let simple = |field: &str| {
            !field.is_empty()
                && field.len() <= 64
                && field
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
        };
        let parts = self
            .result
            .strip_prefix('/')
            .ok_or("返回字段请使用 /text 或 /data/0/text 格式")?;
        if self.result.len() > 256 || parts.split('/').count() > 10 || !parts.split('/').all(simple)
        {
            return Err("返回位置仅支持属性名和不超过 10 层的数组下标");
        }
        if !simple(&self.file)
            || !self.file.starts_with(|c: char| c.is_ascii_alphabetic())
            || matches!(
                self.file.as_str(),
                "model" | "language" | "response_format" | "hotwords" | "prompt" | "stream"
            )
            || !matches!(self.hints.as_str(), "off" | "prompt" | "hotwords")
            || self.language.len() > 20
            || !self
                .language
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            return Err("上传字段、热词字段或语言不受支持");
        }
        match kind {
            "asr" => Ok(()),
            "llm"
                if self.file == "file"
                    && self.language.is_empty()
                    && self.hints == "hotwords"
                    && self.request_json =>
            {
                Ok(())
            }
            _ => Err("这类服务不支持指定的字段映射"),
        }
    }
}

impl Service {
    /// Reserved protocol profile. Never infer streaming from a port, a
    /// friendly name, or a provider response.
    pub fn is_realtime(&self) -> bool {
        self.kind == "stream"
    }
    /// Exact numeric loopback WebSocket origin for an explicitly registered
    /// local service. It cannot receive credentials, paths, or query strings.
    pub fn realtime_address(&self) -> Result<std::net::SocketAddr, &'static str> {
        let bad = "请核对本机实时服务。仅接受回环地址和独立端口";
        if !self.is_realtime()
            || self.model != "sherpa-onnx-stream-v1"
            || self.mapping.is_some()
            || self.boundary != Boundary::Local
        {
            return Err(bad);
        }
        let url = self.transfer_url(Boundary::Local)?;
        if url.scheme() != "ws"
            || url.path() != "/"
            || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
        {
            return Err(bad);
        }
        let port = url.port().filter(|n| *n >= 1024).ok_or(bad)?;
        let ip = match url.host() {
            Some(Host::Ipv4(v)) => std::net::IpAddr::V4(v),
            Some(Host::Ipv6(v)) => std::net::IpAddr::V6(v),
            _ => return Err(bad),
        };
        Ok(std::net::SocketAddr::new(ip, port))
    }

    /// Only use an address exactly as reviewed. Old noncanonical settings remain
    /// editable and their old vault slot can still be deleted.
    pub fn transfer_url(&self, policy: Boundary) -> Result<Url, &'static str> {
        let url = self.endpoint(policy)?;
        if (url.as_str() != self.url
            && !(url.path() == "/" && url.as_str() == format!("{}/", self.url)))
            || url.path().contains('%')
            || url.path().contains("//")
        {
            return Err("请使用规范地址，域名用小写，移除默认端口、路径跳转和编码字符");
        }
        Ok(url)
    }

    /// Check the scheme, host and effective data boundary before each request.
    /// Only numeric loopback addresses support unencrypted HTTP. No user info,
    /// query, anchors or trailing routing overrides are allowed.
    pub fn endpoint(&self, policy: Boundary) -> Result<Url, &'static str> {
        if !matches!(
            self.kind.as_str(),
            "asr" | "llm" | "tts" | "agent" | "stream"
        ) || !(1..=120).contains(&self.timeout_secs)
            || !token(&self.id)
            || !label(&self.name, 80)
            || self.model.len() > 128
            || self.model.chars().any(char::is_control)
            || self.url.len() > 1024
            || self.url.contains(['@', '\\'])
            || self.url.chars().any(char::is_whitespace)
        {
            return Err("服务配置包含不支持的字段");
        }
        if let Some(mapping) = &self.mapping {
            mapping.check(&self.kind)?;
        }
        let url = Url::parse(&self.url).map_err(|_| "服务地址格式不正确")?;
        if !url.username().is_empty()
            || url.password().is_some()
            || url.query().is_some()
            || url.fragment().is_some()
            || url.port() == Some(0)
        {
            return Err("服务地址不能含凭据、查询参数或片段");
        }
        let actual = match url.host() {
            Some(Host::Ipv4(ip)) if ip.is_loopback() => Boundary::Local,
            Some(Host::Ipv6(ip)) if ip.is_loopback() => Boundary::Local,
            Some(Host::Ipv4(ip)) if ip.is_private() => Boundary::Lan,
            Some(Host::Ipv6(ip)) if ip.is_unique_local() => Boundary::Lan,
            Some(Host::Domain("localhost")) => return Err("本机服务请使用 127.0.0.1 或 [::1]"),
            Some(Host::Domain(_)) => Boundary::Cloud,
            Some(Host::Ipv4(ip))
                if !ip.is_unspecified()
                    && !ip.is_multicast()
                    && !ip.is_broadcast()
                    && !ip.is_link_local() =>
            {
                Boundary::Cloud
            }
            _ => return Err("不支持此类服务地址"),
        };
        if self.is_realtime() {
            if url.scheme() != "ws"
                || actual != Boundary::Local
                || self.boundary != Boundary::Local
                || self.model != "sherpa-onnx-stream-v1"
                || url.path() != "/"
                || !url.port().is_some_and(|n| n >= 1024)
                || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
            {
                return Err("仅支持本机实时 WebSocket 地址和独立端口");
            }
        } else if url.scheme() != "https" && !(url.scheme() == "http" && actual == Boundary::Local)
        {
            return Err("非本机服务需使用 HTTPS");
        }
        if self.boundary < actual || self.boundary > policy {
            return Err("服务超出当前隐私范围");
        }
        Ok(url)
    }
}

fn token(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn label(s: &str, n: usize) -> bool {
    !s.trim().is_empty() && s.len() <= n && !s.chars().any(char::is_control)
}
impl Default for Preferences {
    fn default() -> Self {
        Self {
            schema: 1,
            language: "zh".into(),
            theme: "system".into(),
            scale: 100,
            hold_ms: 500,
            double_ms: 250,
            history_minutes: 0,
            workflow: "W01".into(),
            boundary: Boundary::Local,
            microphone: "remote".into(),
            reduce_motion: false,
            services: vec![Service {
                id: "local-asr".into(),
                name: "本机识别".into(),
                kind: "asr".into(),
                url: "http://127.0.0.1:18080/v1/audio/transcriptions".into(),
                boundary: Boundary::Local,
                model: String::new(),
                timeout_secs: 45,
                mapping: None,
            }],
            selected: BTreeMap::from([("asr".into(), "local-asr".into())]),
            dictionaries: BTreeMap::from([("默认".into(), Vec::new())]),
            dictionary: "默认".into(),
            prompts: vec![
                Prompt {
                    name: "检查修改".into(),
                    text: "请检查本次修改，先列出可能影响用户的问题，再说明验证方法。".into(),
                },
                Prompt {
                    name: "梳理进度".into(),
                    text: "请概括当前进度、已验证事项及下一步。".into(),
                },
            ],
            custom_prompt: String::new(),
            bindings: BTreeMap::new(),
            private_apps: Vec::new(),
        }
    }
}

impl Preferences {
    /// Validate both persisted and newly edited data at the same boundary.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema != 1
            || !matches!(self.theme.as_str(), "system" | "light" | "dark")
            || !matches!(self.language.as_str(), "zh" | "en")
            || !(90..=200).contains(&self.scale)
            || !(300..=1500).contains(&self.hold_ms)
            || !(150..=500).contains(&self.double_ms)
            || self.history_minutes > 10080
            || !matches!(self.microphone.as_str(), "remote" | "computer")
            || !(1..=12).any(|x| self.workflow == format!("W{x:02}"))
        {
            return Err("配置版本或选项不支持");
        }
        // Older installations can still add all 24 HTTP services without
        // knowing about these extra machine-local entries.
        let live = self.services.iter().filter(|s| s.is_realtime()).count();
        if live > 8
            || self.services.len() - live > 24
            || self.dictionaries.len() > 32
            || self.prompts.len() > 60
            || self.custom_prompt.len() > 4096
            || self.private_apps.len() > 100
            || self.bindings.len() > 512
        {
            return Err("超出本机配置容量");
        }
        let mut ids = BTreeSet::new();
        for service in &self.services {
            service.endpoint(Boundary::Cloud)?;
            if service.is_realtime() {
                service.realtime_address()?;
            }
            if !ids.insert(&service.id) {
                return Err("服务编号重复");
            }
        }
        for (stage, selected) in &self.selected {
            if !self
                .services
                .iter()
                .any(|s| s.kind == *stage && s.id == *selected && !s.is_realtime())
            {
                return Err("所选服务不存在或类型不对");
            }
        }
        if !self.dictionaries.contains_key(&self.dictionary) {
            return Err("所选词表不存在");
        }
        for (name, terms) in &self.dictionaries {
            let mut seen = BTreeSet::new();
            if !label(name, 90)
                || terms.len() > 500
                || terms.iter().any(|term| {
                    !label(&term.source, 120)
                        || term.replacement.len() > 180
                        || term.replacement.chars().any(char::is_control)
                        || !seen.insert(&term.source)
                })
            {
                return Err("词表含空白、重复或过长的词条");
            }
        }
        for p in &self.prompts {
            if !label(&p.name, 120)
                || p.text.trim().is_empty()
                || p.text.len() > 8192
                || p.text.contains('\0')
            {
                return Err("模板标题或正文无效");
            }
        }
        if self.private_apps.iter().any(|s| !label(s, 180))
            || self
                .bindings
                .iter()
                .any(|(k, v)| !label(k, 180) || !label(v, 240) || reserved(k))
        {
            return Err("无效应用或保留键");
        }
        if serde_json::to_vec(self).map_err(|_| "配置编码失败")?.len() > MAX_CONFIG {
            let mut compatible = self.clone();
            compatible.services.retain(|s| !s.is_realtime());
            if live == 0
                || serde_json::to_vec(&compatible)
                    .map_err(|_| "配置编码失败")?
                    .len()
                    > MAX_CONFIG
            {
                return Err("配置过大");
            }
        }
        Ok(())
    }

    /// Parse a portable backup. Keep machine-bound destinations, privacy,
    /// microphone choice and retention in force. Import cannot enable live actions.
    pub fn restore(&self, input: &str) -> Result<Self, &'static str> {
        if input.len() > MAX_CONFIG {
            return Err("备份过大");
        }
        let raw: serde_json::Value = serde_json::from_str(input).map_err(|_| "无效备份")?;
        if raw.get("schema").and_then(|v| v.as_u64()) != Some(1) {
            return Err("备份版本不支持");
        }
        let mut incoming: Self = serde_json::from_str(input).map_err(|_| "备份含未知或重复字段")?;
        incoming.services.clone_from(&self.services);
        incoming.selected.clone_from(&self.selected);
        incoming.boundary = self.boundary;
        incoming.microphone.clone_from(&self.microphone);
        incoming.history_minutes = self.history_minutes;
        incoming.private_apps.clone_from(&self.private_apps);
        incoming.bindings.retain(|k, v| portable(k, v));
        for (key, action) in &self.bindings {
            if !portable(key, action) {
                incoming.bindings.insert(key.clone(), action.clone());
            }
        }
        incoming.validate()?;
        Ok(incoming)
    }

    /// Export only user-approved portable settings. No secrets, bind addresses or task records.
    pub fn backup(&self) -> Result<String, &'static str> {
        let mut shared = self.clone();
        shared.bindings.retain(|k, v| portable(k, v));
        let mut val = serde_json::to_value(shared).map_err(|_| "无法生成备份")?;
        let obj = val.as_object_mut().ok_or("无效配置")?;
        for key in [
            "services",
            "selected",
            "boundary",
            "microphone",
            "history_minutes",
            "private_apps",
        ] {
            obj.remove(key);
        }
        serde_json::to_string(&val).map_err(|_| "无法生成备份")
    }
}

fn reserved(key: &str) -> bool {
    key.split(':')
        .any(|token| token.eq_ignore_ascii_case("emergency"))
}

fn portable(key: &str, action: &str) -> bool {
    if reserved(key) {
        return false;
    }
    // Only named built-ins are portable. A local app identity never
    // becomes an inherited shortcut on another installation.
    if let Some(scope) = key.strip_prefix("preset-v1:") {
        return matches!(
            scope,
            "global" | "mac" | "windows" | "layer-browse" | "layer-voice" | "layer-agents"
        ) && matches!(
            action,
            "browse"
                | "voice"
                | "agents"
                | "browser"
                | "editor"
                | "document"
                | "player"
                | "presentation"
        );
    }
    let parts = key.split(':').collect::<Vec<_>>();
    matches!(
        parts.as_slice(),
        [
            "global" | "mac" | "windows" | "layer-browse" | "layer-voice" | "layer-agents",
            _
        ] | [
            "global" | "mac" | "windows" | "layer-browse" | "layer-voice" | "layer-agents",
            _,
            "tap" | "double" | "hold"
        ]
    ) && token(parts[1])
        && matches!(
            action,
            "off"
                | "home"
                | "voice"
                | "agents"
                | "windows"
                | "practice"
                | "back"
                | "lock"
                | "next"
                | "previous"
                | "confirm"
                | "cable"
                | "pointer"
                | "players"
                | "routines"
                | "remote"
                | "nextLayer"
                | "baseLayer"
                | "peer"
                | "settings"
        )
}
