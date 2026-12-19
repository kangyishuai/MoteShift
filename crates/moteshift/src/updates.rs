//! User-initiated stable release metadata and local byte comparison only.
//! No installer, package download, signature assertion or system mutation.
use crate::{services::Cancel, storage::Result};
use ring::digest::{Context, SHA256};
use same_file::Handle;
use semver::Version;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Read,
    path::Path,
    time::{Duration, Instant, SystemTime},
};

const ENDPOINT: &str = "https://api.github.com/repos/kangyishuai/MoteShift/releases/latest";
const PROJECT: &str = "https://github.com/kangyishuai/MoteShift/releases";
const INVALID: &str = "无法核对公开版本和安装包信息，请稍后重试";
const STOP: &str = "本次核对已取消";
const BAD_FILE: &str = "请用原始文件名，选择对应本机平台的普通安装包";
const LIMIT: u64 = 524_288;
const MAX_PACKAGE: u64 = 2 * 1024 * 1024 * 1024;

/// Only these two platform labels are part of the public packaging contract.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Platform {
    /// Apple Silicon with a DMG or PKG.
    Mac,
    /// x86-64 Windows with an MSIX, MSI or EXE.
    Windows,
}
impl Platform {
    fn accepts(self, name: &str, version: &str) -> bool {
        let (arch, exts): (&str, &[&str]) = match self {
            Self::Mac => ("macos-arm64", &["dmg", "pkg"]),
            Self::Windows => ("windows-x64", &["msix", "msi", "exe"]),
        };
        exts.iter()
            .any(|ext| name == format!("MoteShift-{version}-{arch}.{ext}"))
    }
}

#[derive(Deserialize)]
struct Publication {
    tag_name: String,
    html_url: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<ReleaseAsset>,
}
#[derive(Deserialize)]
struct ReleaseAsset {
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
    browser_download_url: String,
}

fn stable(raw: &str) -> Result<Version> {
    let version = Version::parse(raw).map_err(|_| INVALID)?;
    if !version.pre.is_empty()
        || !version.build.is_empty()
        || version == Version::new(0, 0, 0)
        || raw != version.to_string()
    {
        return Err(INVALID);
    }
    Ok(version)
}

fn hex256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Sanitized facts for a manual comparison. Nothing returned is a program,
/// a destination to navigate to, or authorization to install.
#[derive(Serialize, Debug)]
pub struct Latest {
    version: String,
    relation: &'static str,
    name: String,
    bytes: u64,
    sha256: String,
}

fn parse(body: &[u8], platform: Platform, current: &str) -> Result<Latest> {
    if body.len() > LIMIT as usize {
        return Err(INVALID);
    }
    let Publication {
        tag_name,
        html_url,
        draft,
        prerelease,
        assets,
    } = serde_json::from_slice(body).map_err(|_| INVALID)?;
    if draft || prerelease || html_url != format!("{PROJECT}/tag/{tag_name}") || assets.len() > 100
    {
        return Err(INVALID);
    }
    let number = tag_name.strip_prefix('v').ok_or(INVALID)?;
    let remote = stable(number)?;
    let current = Version::parse(current).map_err(|_| INVALID)?;
    let relation = if current == Version::new(0, 0, 0) {
        "development"
    } else if remote > current {
        "newer"
    } else if remote == current {
        "same"
    } else {
        "older"
    };
    let mut chosen = None;
    for target in [Platform::Mac, Platform::Windows] {
        let mut entries = assets.iter().filter(|a| target.accepts(&a.name, number));
        let asset = entries.next().ok_or(INVALID)?;
        let digest = asset
            .digest
            .as_deref()
            .and_then(|s| s.strip_prefix("sha256:"))
            .filter(|s| hex256(s))
            .ok_or(INVALID)?;
        if entries.next().is_some()
            || asset.state != "uploaded"
            || !(1..=MAX_PACKAGE).contains(&asset.size)
            || asset.browser_download_url != format!("{PROJECT}/download/{tag_name}/{}", asset.name)
        {
            return Err(INVALID);
        }
        if target == platform {
            chosen = Some(Latest {
                version: number.into(),
                relation,
                name: asset.name.clone(),
                bytes: asset.size,
                sha256: digest.into(),
            });
        }
    }
    chosen.ok_or(INVALID)
}

fn query(url: &str, platform: Platform, current: &str, cancel: &Cancel) -> Result<Latest> {
    let config = ureq::Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .http_status_as_error(false)
        .timeout_global(Some(Duration::from_secs(12)))
        .timeout_connect(Some(Duration::from_secs(5)))
        .user_agent("MoteShift-Updates")
        .build();
    let agent = ureq::Agent::new_with_config(config);
    if cancel.stopped() {
        return Err(STOP);
    }
    let mut reply = agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2026-03-10")
        .call()
        .map_err(|_| "版本查询未完成，请检查网络后手动重试")?;
    if cancel.stopped() {
        return Err(STOP);
    }
    match reply.status().as_u16() {
        200 => {}
        404 => return Err("没有找到公开稳定版，或仓库暂不可用。保留当前版本。"),
        403 | 429 => return Err("暂时无法读取版本信息，请稍后手动重试"),
        300..=399 => return Err("发布地址要求跳转，已停止"),
        _ => return Err(INVALID),
    }
    let body = reply
        .body_mut()
        .with_config()
        .limit(LIMIT)
        .read_to_vec()
        .map_err(|_| INVALID)?;
    if cancel.stopped() {
        return Err(STOP);
    }
    parse(&body, platform, current)
}

/// Fetch one bounded public metadata document, only after manual approval.
/// No cookies, tokens, current version, private data, redirects or downloads.
pub fn latest(platform: Platform, cancel: &Cancel) -> Result<Latest> {
    query(ENDPOINT, platform, env!("CARGO_PKG_VERSION"), cancel)
}

/// User-supplied release information, retained only for one local selection.
#[derive(Clone, Debug, Serialize)]
pub struct Expected {
    version: String,
    sha256: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    asset: Option<(String, u64)>,
}
impl Latest {
    /// Preserve the selected platform's exact asset and byte count for a later
    /// local check. Do not accept a substituted name from the browser.
    pub fn expectation(&self) -> Expected {
        Expected {
            version: self.version.clone(),
            sha256: self.sha256.clone(),
            asset: Some((self.name.clone(), self.bytes)),
        }
    }
}

fn file_facts(meta: &fs::Metadata) -> Result<(u64, SystemTime)> {
    if !meta.is_file() || !(1..=MAX_PACKAGE).contains(&meta.len()) {
        return Err(BAD_FILE);
    }
    #[cfg(windows)]
    if !resident(meta) {
        return Err(BAD_FILE);
    }
    Ok((meta.len(), meta.modified().map_err(|_| BAD_FILE)?))
}

#[cfg(windows)]
fn resident(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const REPARSE_OFFLINE_RECALL: u32 = 0x400 | 0x1000 | 0x40000 | 0x400000;
    meta.file_attributes() & REPARSE_OFFLINE_RECALL == 0
}

fn open_package(path: &Path) -> Result<(Handle, (u64, SystemTime))> {
    #[cfg(windows)]
    {
        // Walk from the volume down. Do not follow a parent junction or
        // request hydration of a remote placeholder.
        let root = path.parent().ok_or(BAD_FILE)?;
        let components = root
            .ancestors()
            .take_while(|p| p.has_root())
            .collect::<Vec<_>>();
        for parent in components.into_iter().rev() {
            let m = fs::symlink_metadata(parent).map_err(|_| BAD_FILE)?;
            if !m.is_dir() || !resident(&m) {
                return Err(BAD_FILE);
            }
        }
    }
    let before = file_facts(&fs::symlink_metadata(path).map_err(|_| BAD_FILE)?)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 1;
        const OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options
            .share_mode(FILE_SHARE_READ)
            .custom_flags(OPEN_REPARSE_POINT);
    }
    let file = options.open(path).map_err(|_| BAD_FILE)?;
    if file_facts(&file.metadata().map_err(|_| BAD_FILE)?)? != before {
        return Err(BAD_FILE);
    }
    Ok((Handle::from_file(file).map_err(|_| BAD_FILE)?, before))
}

fn still_same(path: &Path, file: &Handle, stamp: (u64, SystemTime)) -> Result<()> {
    let (after, current) = open_package(path)?;
    if &after != file
        || current != stamp
        || file_facts(&file.as_file().metadata().map_err(|_| BAD_FILE)?)? != stamp
    {
        return Err(BAD_FILE);
    }
    Ok(())
}

impl Expected {
    /// Only stable version numbers without a leading v and hexadecimal SHA-256.
    pub fn new(version: &str, digest: &str) -> Result<Self> {
        let sha256 = digest.to_ascii_lowercase();
        if !hex256(&sha256) || stable(version).is_err() {
            return Err("请输入稳定版号和来自可信来源的 64 位 SHA-256");
        }
        Ok(Self {
            version: version.into(),
            sha256,
            asset: None,
        })
    }

    /// Only expose a canonical basename, never its private directory.
    pub fn name<'a>(&self, path: &'a Path, platform: Platform) -> Result<&'a str> {
        if !path.is_absolute() {
            return Err(BAD_FILE);
        }
        #[cfg(windows)]
        if !matches!(path.components().next(),Some(std::path::Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
        {
            return Err(BAD_FILE);
        }
        path.file_name()
            .and_then(|n| n.to_str())
            .filter(|n| platform.accepts(n, &self.version))
            .filter(|n| self.asset.as_ref().is_none_or(|(name, _)| *n == name))
            .ok_or(BAD_FILE)
    }

    /// Pin a read-only handle immediately after explicit native selection.
    /// Capture file identity, length and modification time without reading data.
    pub fn select(&self, path: &Path, platform: Platform) -> Result<Selection> {
        let name = self.name(path, platform)?.to_string();
        let (file, before) = open_package(path)?;
        if self
            .asset
            .as_ref()
            .is_some_and(|(_, size)| *size != before.0)
        {
            return Err(BAD_FILE);
        }
        Ok(Selection {
            expected: self.clone(),
            path: path.to_path_buf(),
            name,
            file,
            before,
        })
    }

    #[cfg(test)]
    fn compare(
        &self,
        path: &Path,
        platform: Platform,
        cancel: &Cancel,
        deadline: Instant,
    ) -> Result<u64> {
        self.select(path, platform)?.compare(cancel, deadline)
    }
}

/// Host-only, non-serializable file selection with no ambient write permission.
pub struct Selection {
    expected: Expected,
    path: std::path::PathBuf,
    name: String,
    file: Handle,
    before: (u64, SystemTime),
}
impl Selection {
    /// Already-validated basename. Never display the path.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The immutable comparison chosen by the user.
    pub fn expected(&self) -> &Expected {
        &self.expected
    }

    /// Compare the original selected file once. A match cannot authenticate
    /// the publisher. An outstanding OS read may take time to return.
    pub fn compare(self, cancel: &Cancel, deadline: Instant) -> Result<u64> {
        let live = || !cancel.stopped() && Instant::now() < deadline;
        if !live() {
            return Err(STOP);
        }
        let Self {
            path,
            expected,
            mut file,
            before,
            ..
        } = self;
        still_same(&path, &file, before)?;
        let mut hash = Context::new(&SHA256);
        let mut buffer = vec![0; 64 * 1024];
        let mut total = 0u64;
        loop {
            if !live() {
                return Err(STOP);
            }
            let n = file
                .as_file_mut()
                .read(&mut buffer)
                .map_err(|_| "无法读完安装包")?;
            if n == 0 {
                break;
            }
            total += n as u64;
            if total > before.0 {
                return Err(BAD_FILE);
            }
            hash.update(&buffer[..n]);
        }
        if !live() {
            return Err(STOP);
        }
        if total != before.0 {
            return Err(BAD_FILE);
        }
        still_same(&path, &file, before)?;
        if !live() {
            return Err(STOP);
        }
        let digest: String = hash
            .finish()
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if digest != expected.sha256 {
            return Err("文件摘要不相符。请勿打开此文件，保留当前版本。");
        }
        Ok(total)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::local_ref;
    use serde_json::{Value, json};
    use std::{io::Write, net::TcpListener, time::Instant};

    fn release() -> Value {
        let body = |target: &str| {
            let name = format!("MoteShift-1.2.3-{target}");
            json!({"name":name,"state":"uploaded","size":42,"digest":format!("sha256:{}","f".repeat(64)),
                "browser_download_url":format!("{PROJECT}/download/v1.2.3/{name}")})
        };
        json!({"tag_name":"v1.2.3","html_url":format!("{PROJECT}/tag/v1.2.3"),
            "draft":false,"prerelease":false,"body":"untrusted-markdown",
            "assets":[body("macos-arm64.dmg"),body("windows-x64.msix")]})
    }

    #[test]
    fn no_downgrade_advice_preview_or_untrusted_metadata() -> Result<()> {
        let raw = release().to_string();
        for (current, expected) in [
            ("1.2.3", "same"),
            ("1.3.0", "older"),
            ("1.2.3-rc.1", "newer"),
            ("1.2.2", "newer"),
            ("0.0.0", "development"),
        ] {
            let r = parse(raw.as_bytes(), Platform::Windows, current)?;
            assert!(r.name.ends_with(".msix"));
            assert_eq!(r.relation, expected);
            let sanitized = serde_json::to_string(&r).map_err(|_| INVALID)?;
            assert!(!sanitized.contains("untrusted-markdown") && !sanitized.contains("https:"));
        }
        for v in [
            "0.0.0",
            "1",
            "1.02.3",
            "1.2.3-rc.1",
            "1.2.3+build",
            "../1.2.3",
            "v1.2.3",
        ] {
            assert!(stable(v).is_err());
        }
        for (k, v) in [
            ("draft", json!(true)),
            ("prerelease", json!(true)),
            ("html_url", json!("https://example.org")),
            ("tag_name", json!("v1.2.3/redirect")),
            ("assets", json!([])),
        ] {
            let mut data = release();
            data[k] = v;
            assert!(parse(data.to_string().as_bytes(), Platform::Mac, "0.0.0").is_err());
        }
        let mut v = release();
        let duplicate = v["assets"][0].clone();
        v["assets"].as_array_mut().ok_or(INVALID)?.push(duplicate);
        assert!(parse(v.to_string().as_bytes(), Platform::Mac, "0.0.0").is_err());
        let repeated = raw.replacen('{', r#"{"tag_name":"v1.2.3","#, 1);
        assert!(parse(repeated.as_bytes(), Platform::Mac, "0.0.0").is_err());
        Ok(())
    }

    #[test]
    fn both_platforms_and_exact_assets_are_required() {
        for (k, v) in [
            ("size", json!(0)),
            ("size", json!(MAX_PACKAGE + 1)),
            ("digest", Value::Null),
            ("digest", json!("sha256:xyz")),
            ("state", json!("pending")),
            ("browser_download_url", json!("https://example.org/package")),
            ("name", json!("MoteShift-1.2.4-windows-x64.msix")),
            ("name", json!("MoteShift-1.2.3-windows-x64.zip")),
        ] {
            let mut data = release();
            data["assets"][1][k] = v;
            assert!(parse(data.to_string().as_bytes(), Platform::Mac, "0.0.0").is_err());
        }
        assert!(parse(&vec![b' '; LIMIT as usize + 1], Platform::Mac, "0.0.0").is_err());
    }

    #[test]
    fn only_regular_local_bytes_are_compared_and_never_modified() -> Result<()> {
        let root = std::env::temp_dir().join(format!("moteshift-review-{}", local_ref()?));
        fs::create_dir(&root).map_err(|_| BAD_FILE)?;
        let bytes = b"synthetic bytes only";
        let hex: String = ring::digest::digest(&SHA256, bytes)
            .as_ref()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        let expected = Expected::new("1.2.3", &hex.to_ascii_uppercase())?;
        let path = root.join("MoteShift-1.2.3-macos-arm64.dmg");
        let ok = Cancel::default();
        let until = Instant::now() + Duration::from_secs(10);
        fs::write(&path, bytes).map_err(|_| BAD_FILE)?;
        assert_eq!(
            expected.compare(&path, Platform::Mac, &ok, until)?,
            bytes.len() as u64
        );
        assert!(
            expected
                .compare(&path, Platform::Windows, &ok, until)
                .is_err()
        );
        assert!(
            Expected::new("2.0.0", &hex)?
                .compare(&path, Platform::Mac, &ok, until)
                .is_err()
        );
        assert!(Expected::new("1.2.3", "invalid").is_err());
        assert!(Expected::new("1.2.3-rc.1", &hex).is_err());
        #[cfg(unix)]
        {
            let alias = root.join("MoteShift-1.2.3-macos-arm64.pkg");
            std::os::unix::fs::symlink(&path, &alias).map_err(|_| BAD_FILE)?;
            assert!(expected.compare(&alias, Platform::Mac, &ok, until).is_err());
        }
        assert!(
            expected
                .compare(&path, Platform::Mac, &ok, Instant::now())
                .is_err()
        );
        let mut spec =
            parse(release().to_string().as_bytes(), Platform::Mac, "0.0.0")?.expectation();
        spec.sha256 = hex.clone();
        assert!(spec.compare(&path, Platform::Mac, &ok, until).is_err());
        let alternate = root.join("MoteShift-1.2.3-macos-arm64.pkg");
        assert!(spec.name(&alternate, Platform::Mac).is_err());
        #[cfg(unix)]
        {
            let picked = expected.select(&path, Platform::Mac)?;
            let (old, facts) = open_package(&path)?;
            let replacement = root.join("replacement");
            fs::write(&replacement, bytes).map_err(|_| BAD_FILE)?;
            fs::File::options()
                .write(true)
                .open(&replacement)
                .and_then(|f| f.set_modified(facts.1))
                .map_err(|_| BAD_FILE)?;
            fs::rename(&replacement, &path).map_err(|_| BAD_FILE)?;
            assert!(still_same(&path, &old, facts).is_err());
            assert!(picked.compare(&ok, until).is_err());
        }
        let stopped = Cancel::default();
        stopped.stop();
        assert_eq!(
            expected.compare(&path, Platform::Mac, &stopped, until),
            Err(STOP)
        );
        assert_eq!(fs::read(&path).map_err(|_| BAD_FILE)?, bytes);
        fs::write(&path, b"changed bytes").map_err(|_| BAD_FILE)?;
        assert!(expected.compare(&path, Platform::Mac, &ok, until).is_err());
        fs::remove_dir_all(&root).map_err(|_| BAD_FILE)
    }

    #[test]
    fn read_only_query_does_not_follow_a_redirect_or_send_credentials()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        for code in [200, 302, 404, 403, 429, 500] {
            let host = TcpListener::bind(("127.0.0.1", 0))?;
            let url = format!("http://{}/latest", host.local_addr()?);
            host.set_nonblocking(true)?;
            let location = TcpListener::bind(("127.0.0.1", 0))?;
            let target = location.local_addr()?;
            location.set_nonblocking(true)?;
            let worker = std::thread::spawn(move || -> std::io::Result<String> {
                let start = Instant::now();
                let mut socket = loop {
                    if let Ok((client, _)) = host.accept() {
                        break client;
                    }
                    if start.elapsed() > Duration::from_secs(3) {
                        return Err(std::io::ErrorKind::TimedOut.into());
                    }
                    std::thread::sleep(Duration::from_millis(2));
                };
                socket.set_nonblocking(false)?;
                socket.set_read_timeout(Some(Duration::from_secs(2)))?;
                let mut body = Vec::new();
                let mut buf = [0u8; 1024];
                while body.len() < 8192 && !body.windows(4).any(|b| b == b"\r\n\r\n") {
                    let n = socket.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    body.extend_from_slice(&buf[..n]);
                }
                let data = release().to_string();
                write!(
                    socket,
                    "HTTP/1.1 {code} Response\r\nConnection: close\r\nLocation: http://{target}/untrusted\r\nContent-Length: {}\r\n\r\n{data}",
                    data.len()
                )?;
                Ok(String::from_utf8_lossy(&body).to_ascii_lowercase())
            });
            let answer = query(&url, Platform::Mac, "0.0.0", &Cancel::default());
            let request = worker.join().map_err(|_| "test server")??;
            assert!(request.starts_with("get /latest http/1.1") && request.ends_with("\r\n\r\n"));
            assert!(request.contains("x-github-api-version: 2026-03-10"));
            assert!(
                !request.contains("authorization:")
                    && !request.contains("cookie:")
                    && !request.contains("0.0.0")
            );
            assert_eq!(answer.is_ok(), code == 200);
            assert!(location.accept().is_err());
        }
        let host = TcpListener::bind(("127.0.0.1", 0))?;
        let url = format!("http://{}/latest", host.local_addr()?);
        host.set_nonblocking(true)?;
        let cancel = Cancel::default();
        cancel.stop();
        assert!(query(&url, Platform::Mac, "0.0.0", &cancel).is_err());
        assert!(host.accept().is_err());
        drop(host);
        assert!(query(&url, Platform::Mac, "0.0.0", &Cancel::default()).is_err());
        Ok(())
    }
}
