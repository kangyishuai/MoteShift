//! OpenCode V2, explicitly registered loopback instance only. Never list
//! sessions, read messages, spawn a process, create a session or wake a task.
use crate::{
    codex::Gate,
    config::{Boundary, Service},
    storage::{Result, Store},
    tasks::{Task, digest},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::{collections::BTreeSet, path::Path, time::Duration};
use ureq::unversioned::{
    resolver::DefaultResolver,
    transport::{ConnectionDetails, Connector, DefaultConnector},
};
use zeroize::Zeroizing;
mod permissions;
pub use permissions::{Permissions, read_permissions};
mod forms;
pub use forms::{Forms, read_forms};
mod change;
pub use change::Change;

const INVALID: &str = "请核对本机 OpenCode V2 的地址、会话编号和协议版本";
const CHANGED: &str = "服务实例、工作目录或会话已变化，请回 OpenCode 核对";
const CANCEL: &str = "本次检查已取消或失效";
const LIMIT: u64 = 2 * 1024 * 1024;

/// Known OpenCode application labels and native IDs in the private list
/// disable all local OpenCode lookups. An address alone is not an identity.
pub fn allowed(private: &[String]) -> bool {
    !private.iter().any(|item| {
        let name = item.trim().trim_end_matches(['\\', '/']).to_lowercase();
        let file = name.rsplit(['\\', '/']).next().unwrap_or_default();
        let key = file
            .strip_suffix(".app")
            .or_else(|| file.strip_suffix(".exe"))
            .unwrap_or(file);
        matches!(
            key,
            "opencode"
                | "open code"
                | "opencode desktop"
                | "opencode-cli"
                | "ai.opencode.desktop"
                | "com.opencode.desktop"
        )
    })
}

/// A dedicated credential namespace. Never send a model API key as a
/// server password even if a different saved entry uses the same address.
pub fn password_slot(service: &Service) -> String {
    digest(&format!("opencode-v2\0{}\0{}", service.id, service.url))
}

/// A configured OpenCode host is a distinct credential scope. No other
/// service role or URL path can supply an endpoint.
pub fn origin(service: &Service) -> Result<String> {
    if service.kind != "agent" || service.model != "opencode-v2" || service.mapping.is_some() {
        return Err(INVALID);
    }
    let url = service.transfer_url(Boundary::Local)?;
    if url.scheme() != "http"
        || !matches!(url.host_str(), Some("127.0.0.1" | "[::1]"))
        || url.path() != "/"
        || !url.port().is_some_and(|p| p >= 1024)
    {
        return Err(INVALID);
    }
    Ok(url.origin().ascii_serialization())
}

/// Only the exact already-registered local session ID, never a title or path.
pub fn session_id(task: &Task) -> Result<&str> {
    let raw = task.entry.reference.as_str();
    if task.entry.instance != "local"
        || task.entry.provider != "opencode"
        || !raw.strip_prefix("ses_").is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
    {
        return Err(INVALID);
    }
    Ok(raw)
}

#[derive(Deserialize)]
struct Location {
    directory: String,
}
#[derive(Deserialize)]
struct Details {
    id: String,
    #[serde(rename = "projectID")]
    project: String,
    location: Location,
    model: Option<Model>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    data: Details,
}
#[derive(Clone, Debug, Deserialize, Serialize, Eq, Ord, PartialEq, PartialOrd)]
struct Model {
    #[serde(rename = "providerID")]
    provider: String,
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    variant: Option<String>,
}

fn token(s: &str, model: bool) -> bool {
    !s.is_empty()
        && s.len() <= 160
        && s.as_bytes()[0].is_ascii_alphanumeric()
        && !s.contains("..")
        && !s.contains("//")
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'-' | b'_' | b'.' | b'+')
                || model && matches!(b, b':' | b'/')
        })
}
impl Model {
    fn valid(&self) -> bool {
        token(&self.provider, false)
            && token(&self.id, true)
            && self.variant.as_ref().is_none_or(|v| token(v, false))
    }
}
#[derive(Deserialize)]
struct Variant {
    id: String,
}
#[derive(Deserialize)]
struct Choice {
    id: String,
    #[serde(rename = "providerID")]
    provider: String,
    #[serde(rename = "type")]
    kind: Option<String>,
    status: String,
    enabled: bool,
    variants: Vec<Variant>,
}
#[derive(Deserialize)]
struct List {
    location: Location,
    data: Vec<Choice>,
}

/// Only whitelisted labels and counts are serializable. Project identity
/// and directory never become browser state or application telemetry.
#[derive(Serialize)]
pub struct Catalog {
    #[serde(skip)]
    lease: std::time::Instant,
    #[serde(skip)]
    auth: PasswordWitness,
    #[serde(skip)]
    link: Instance,
    #[serde(skip)]
    scope: String,
    fingerprint: String,
    selected: Option<Model>,
    choices: Vec<Model>,
    omitted: usize,
}

// Compare the two explicit credential choices in memory only. Do not
// retain the password, a reusable digest, or any credential in the journal.
struct PasswordWitness(Option<(ring::hmac::Key, ring::hmac::Tag)>);
impl PasswordWitness {
    fn capture(password: Option<&str>) -> Result<Self> {
        let Some(value) = password else {
            return Ok(Self(None));
        };
        let key =
            ring::hmac::Key::generate(ring::hmac::HMAC_SHA256, &ring::rand::SystemRandom::new())
                .map_err(|_| INVALID)?;
        let tag = ring::hmac::sign(&key, value.as_bytes());
        Ok(Self(Some((key, tag))))
    }
    fn matches(&self, password: Option<&str>) -> bool {
        match (&self.0, password) {
            (None, None) => true,
            (Some((key, tag)), Some(value)) => {
                ring::hmac::verify(key, value.as_bytes(), tag.as_ref()).is_ok()
            }
            _ => false,
        }
    }
}

// A short-lived, private HTTP pool with a single permitted connection.
// If the server exits, no second request (or password) reaches its successor.
#[derive(Debug, Default)]
struct OneConnection {
    used: AtomicBool,
    inner: DefaultConnector,
}
impl Connector for OneConnection {
    type Out = <DefaultConnector as Connector>::Out;
    fn connect(
        &self,
        info: &ConnectionDetails<'_>,
        input: Option<()>,
    ) -> std::result::Result<Option<Self::Out>, ureq::Error> {
        if self.used.swap(true, Ordering::AcqRel) {
            return Err(ureq::Error::Io(std::io::Error::other("reconnect denied")));
        }
        self.inner.connect(info, input)
    }
}

#[derive(Clone)]
struct Instance {
    origin: String,
    prefix: String,
    reference: String,
    agent: ureq::Agent,
}
impl Instance {
    fn binding(service: &Service, reference: &str, origin: &str) -> String {
        digest(&format!(
            "opencode-v2\0{}\0{origin}\0{reference}",
            service.id
        ))[..32]
            .to_string()
    }
    fn from_task(service: &Service, t: &Task, pin: Option<&str>) -> Result<Self> {
        let reference = session_id(t)?.to_string();
        let origin = origin(service)?;
        let prefix = Self::binding(service, &reference, &origin);
        if pin.is_some_and(|v| !v.starts_with(&prefix) || v.len() != 64) {
            return Err(CHANGED);
        }
        let budget = Duration::from_secs(u64::from(service.timeout_secs.min(8)));
        let config = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .max_idle_connections_per_host(1)
            .max_idle_connections(1)
            .max_idle_age(Duration::from_secs(65))
            .timeout_global(Some(budget))
            .timeout_connect(Some(budget.min(Duration::from_secs(3))))
            .http_status_as_error(false)
            .user_agent("MoteShift-OpenCode")
            .build();
        let agent =
            ureq::Agent::with_parts(config, OneConnection::default(), DefaultResolver::default());
        Ok(Self {
            origin,
            prefix,
            reference,
            agent,
        })
    }
    fn get<T: serde::de::DeserializeOwned>(
        &self,
        suffix: &str,
        password: Option<&str>,
        gate: &Gate,
    ) -> Result<T> {
        let bytes = self.read(suffix, password, gate, LIMIT)?;
        serde_json::from_slice(&bytes).map_err(|_| INVALID)
    }
    fn read(
        &self,
        suffix: &str,
        password: Option<&str>,
        gate: &Gate,
        limit: u64,
    ) -> Result<Zeroizing<Vec<u8>>> {
        let url = format!("{}{suffix}", self.origin);
        let mut request = self.agent.get(&url).header("Accept", "application/json");
        let auth = header(password)?;
        if let Some(value) = &auth {
            request = request.header("Authorization", value.as_str());
        }
        if !gate.can_read() {
            return Err(CANCEL);
        }
        let mut response = request
            .call()
            .map_err(|_| "无法连接指定的本机服务，请核对 OpenCode V2 是否已运行")?;
        if !gate.can_read() {
            return Err(CANCEL);
        }
        match response.status().as_u16() {
            200 => {}
            401 | 403 => return Err("本机服务拒绝读取，请核对该地址的独立密码"),
            300..=399 => return Err("本机服务要求跳转，已停止"),
            _ => return Err(INVALID),
        }
        let bytes = Zeroizing::new(
            response
                .body_mut()
                .with_config()
                .limit(limit)
                .read_to_vec()
                .map_err(|_| INVALID)?,
        );
        if !gate.can_read() {
            return Err(CANCEL);
        }
        Ok(bytes)
    }
    fn session(
        &self,
        pin: Option<&str>,
        password: Option<&str>,
        gate: &Gate,
    ) -> Result<(String, Details)> {
        let v: Item = self.get(&format!("/api/session/{}", self.reference), password, gate)?;
        let info = v.data;
        let path = &info.location.directory;
        if info.id != self.reference
            || !token(&info.project, false)
            || path.len() > 4096
            || path.chars().any(char::is_control)
            || !Path::new(path).is_absolute()
            || info.model.as_ref().is_some_and(|v| !v.valid())
        {
            return Err(CHANGED);
        }
        let scope = format!(
            "{}{}",
            self.prefix,
            &digest(&format!("{}\0{path}", info.project))[..32]
        );
        if pin.is_some_and(|v| v != scope) {
            return Err(CHANGED);
        }
        Ok((scope, info))
    }
    fn catalog(
        &self,
        pin: Option<&str>,
        password: Option<&str>,
        gate: &Gate,
        recheck: impl FnOnce() -> Result<()>,
    ) -> Result<Catalog> {
        let (scope, info) = self.session(pin, password, gate)?;
        recheck()?;
        let list: List = self.get("/api/model", password, gate)?;
        if list.location.directory != info.location.directory || list.data.len() > 4096 {
            return Err(CHANGED);
        }
        let mut unique = BTreeSet::new();
        let mut choices = Vec::new();
        let mut omitted = 0;
        for item in list.data {
            if !item.enabled
                || item.status != "active"
                || item.kind.as_ref().is_some_and(|k| k != "chat")
            {
                omitted += 1;
                continue;
            }
            let model = Model {
                provider: item.provider,
                id: item.id,
                variant: None,
            };
            if !model.valid() || item.variants.len() > 64 {
                omitted += 1;
                continue;
            }
            if !unique.insert(model.clone()) {
                return Err(INVALID);
            }
            choices.push(model.clone());
            for v in item.variants {
                let branch = Model {
                    variant: Some(v.id),
                    ..model.clone()
                };
                if !branch.valid() {
                    omitted += 1;
                    continue;
                }
                if !unique.insert(branch.clone()) {
                    return Err(INVALID);
                }
                choices.push(branch);
            }
            if choices.len() > 1024 {
                return Err("可选项过多，请在 OpenCode 中选择");
            }
        }
        let fingerprint = format!("{}-{}", &scope[..8], &scope[32..40]);
        Ok(Catalog {
            auth: PasswordWitness::capture(password)?,
            link: self.clone(),
            lease: std::time::Instant::now() + Duration::from_secs(60),
            scope,
            fingerprint,
            selected: info.model,
            choices,
            omitted,
        })
    }
}

fn header(password: Option<&str>) -> Result<Option<Zeroizing<String>>> {
    let Some(secret) = password else {
        return Ok(None);
    };
    if secret.is_empty() || secret.len() > 2048 || !secret.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("服务密码格式不支持");
    }
    let raw = Zeroizing::new(format!("opencode:{secret}"));
    let mut result = Zeroizing::new("Basic ".to_string());
    STANDARD.encode_string(raw.as_bytes(), &mut result);
    Ok(Some(result))
}

/// Read one session and the default workspace's chat model catalog. A
/// mismatched location stops here, with no attempt to move the session.
pub fn read_models(
    db: &Store,
    task: &Task,
    service: &Service,
    revision: u64,
    password: Option<&str>,
    gate: &Gate,
) -> Result<Catalog> {
    if !gate.valid() {
        return Err(CANCEL);
    }
    let (rev, config) = db.settings()?;
    if rev != revision || !allowed(&config.private_apps) || !config.services.contains(service) {
        return Err(CHANGED);
    }
    let pin = db.task_scope(task)?;
    let client = Instance::from_task(service, task, pin.as_deref())?;
    let catalog = client.catalog(pin.as_deref(), password, gate, || {
        if !gate.valid() || db.settings()?.0 != rev || db.task_scope(task)? != pin {
            return Err(CHANGED);
        }
        Ok(())
    })?;
    if !gate.valid()
        || db.settings()?.0 != rev
        || db.task_scope(task)? != pin
        || catalog.scope.len() != 64
    {
        return Err(CHANGED);
    }
    Ok(catalog)
}

// The selected endpoint does not itself identify its workspace. Read the
// exact session before and after, without switching connections or settings.
fn checked_session<T>(
    db: &Store,
    task: &Task,
    service: &Service,
    revision: u64,
    password: Option<&str>,
    gate: &Gate,
    query: impl FnOnce(&Instance, &str) -> Result<T>,
) -> Result<T> {
    let pin = db.task_scope(task)?;
    let check = || {
        if !gate.valid() {
            return Err(CANCEL);
        }
        let (rev, config) = db.settings()?;
        if rev != revision
            || !allowed(&config.private_apps)
            || !config.services.contains(service)
            || db.task_scope(task)? != pin
        {
            return Err(CHANGED);
        }
        Ok(())
    };
    check()?;
    let client = Instance::from_task(service, task, pin.as_deref())?;
    let (scope, _) = client.session(pin.as_deref(), password, gate)?;
    check()?;
    let result = query(&client, &scope)?;
    check()?;
    client.session(Some(&scope), password, gate)?;
    check()?;
    Ok(result)
}

#[cfg(test)]
mod tests;
