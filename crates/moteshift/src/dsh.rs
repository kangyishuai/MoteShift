//! One-shot ACP metadata check for an explicitly selected, already configured
//! local DeepSeek Harness profile. No messages, matching by title or resume.
mod list;
mod transport;
use crate::{
    codex::Gate,
    local_cli::{Program, local_path},
    response,
    storage::{Result, Store},
    tasks::Task,
};
pub use list::Record;
use serde_json::{Value, json};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{ChildStdout, Command, Stdio},
};
const PATH_ERROR: &str = "请指定受信任的 Node、DeepSeek Harness 安装目录和已有 ACP 配置目录";
const BAD_DIR: &str = "请填写已有的本机工作目录绝对路径";
const CHANGED: &str = "任务、程序、配置或许可已变化，请重新核对";
const INVALID: &str = "未收到完整的 ACP 会话列表，请回原宿主核对";
const PROFILE: &str = "需要已初始化的本机 ACP 配置。轻遥不负责安装或初始化";

/// Private application names, bundle identifiers and common executable names.
pub fn allowed(private: &[String]) -> bool {
    !private.iter().any(|name| {
        let lower = name.trim().to_lowercase();
        let leaf = lower.rsplit(['\\', '/']).next().unwrap_or("");
        let id = leaf
            .strip_suffix(".exe")
            .or_else(|| leaf.strip_suffix(".app"))
            .unwrap_or(leaf);
        matches!(
            id,
            "deepseek harness"
                | "dsh"
                | "com.deepseek.dsh"
                | "deepseek-harness"
                | "node"
                | "nodejs"
        )
    })
}

fn text(p: &Path) -> Result<&str> {
    p.to_str().ok_or(PATH_ERROR)
}
// Expose ordinary drive paths over ACP, never a Windows verbatim or UNC prefix.
fn display(p: &Path) -> Result<&str> {
    let s = text(p)?;
    #[cfg(windows)]
    let s = s.strip_prefix(r"\\?\").unwrap_or(s);
    Ok(s)
}

// Windows canonicalization may produce a verbatim path that is not
// portable as a Node argument. The ordinary spelling must resolve to
// exactly the same object before using it for the CLI, cwd or DSH_HOME.
fn command_path(path: &Path) -> Result<PathBuf> {
    let name = display(path)?;
    #[cfg(windows)]
    let name = name.replace('/', "\\");
    let child = PathBuf::from(name);
    if !local_path(&child) || !fs::canonicalize(&child).is_ok_and(|p| p == path) {
        return Err(CHANGED);
    }
    Ok(child)
}
fn directory(input: &Path, reason: &'static str) -> Result<PathBuf> {
    if !local_path(input) {
        return Err(reason);
    }
    let canonical = fs::canonicalize(input).map_err(|_| reason)?;
    if !local_path(&canonical) || !canonical.is_dir() {
        return Err(reason);
    }
    Ok(canonical)
}
fn config(name: &str) -> Result<PathBuf> {
    std::env::var_os(name).map(PathBuf::from).ok_or(PATH_ERROR)
}

#[derive(PartialEq, Eq)]
struct FileIdentity {
    path: PathBuf,
    object: same_file::Handle,
    modified: std::time::SystemTime,
    length: u64,
}
impl FileIdentity {
    fn inspect<T>(
        root: &Path,
        child: &str,
        read: impl FnOnce(&fs::File) -> Result<T>,
    ) -> Result<(Self, T)> {
        let path = child
            .split('/')
            .fold(root.to_path_buf(), |base, part| base.join(part));
        if path.is_symlink()
            || !path.is_file()
            || fs::canonicalize(&path).ok().as_ref() != Some(&path)
        {
            return Err(PATH_ERROR);
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
        }
        let file = options.open(&path).map_err(|_| PATH_ERROR)?;
        let meta = file.metadata().map_err(|_| PATH_ERROR)?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > 32 * 1024 * 1024 {
            return Err(PATH_ERROR);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o002 != 0 {
                return Err(PATH_ERROR);
            }
        }
        // Parse only the handle whose type, size and file identity are
        // checked. In particular do not reopen a manifest by pathname.
        let observed = read(&file)?;
        let after = file.metadata().map_err(|_| PATH_ERROR)?;
        let modified = meta.modified().map_err(|_| PATH_ERROR)?;
        if modified != after.modified().map_err(|_| PATH_ERROR)? || meta.len() != after.len() {
            return Err(CHANGED);
        }
        Ok((
            Self {
                path,
                object: same_file::Handle::from_file(file).map_err(|_| PATH_ERROR)?,
                modified,
                length: meta.len(),
            },
            observed,
        ))
    }
    fn manifest(file: &fs::File) -> Result<Value> {
        let mut data = zeroize::Zeroizing::new(Vec::new());
        file.take(262145)
            .read_to_end(&mut data)
            .map_err(|_| PATH_ERROR)?;
        if data.len() > 262144 {
            return Err(PATH_ERROR);
        }
        response::parse(&data).ok_or(PATH_ERROR)
    }
}

#[derive(PartialEq, Eq)]
struct Installation {
    node: Program,
    package: FileIdentity,
    entry: FileIdentity,
    home: PathBuf,
    profile: FileIdentity,
    workspace: PathBuf,
    folder: same_file::Handle,
}

impl Installation {
    fn check(node: PathBuf, root: &Path, home: &Path, folder: &Path) -> Result<Self> {
        let node = Program::open_named(
            node,
            if cfg!(windows) { "node.exe" } else { "node" },
            "请核对指定的本机 Node 程序路径与文件",
        )?;
        let root = directory(root, "未找到指定安装目录")?;
        let home = directory(home, PROFILE)?;
        let workspace = directory(folder, BAD_DIR)?;
        if display(&workspace)?.len() > 1024 {
            return Err(BAD_DIR);
        }
        let folder = same_file::Handle::from_path(&workspace).map_err(|_| BAD_DIR)?;
        let (package, manifest) =
            FileIdentity::inspect(&root, "package.json", FileIdentity::manifest)
                .map_err(|_| "无法核对安装包清单或文件权限")?;
        if manifest["name"] != "@deepseek-ai/dsh" || manifest["bin"]["dsh"] != "lib/bin.js" {
            return Err(PATH_ERROR);
        }
        let (entry, ()) = FileIdentity::inspect(&root, "lib/bin.js", |_| Ok(()))
            .map_err(|_| "无法核对命令行入口或文件权限")?;
        let (profile, manifest) =
            FileIdentity::inspect(&home, "profiles/acp/package.json", FileIdentity::manifest)
                .map_err(|_| PROFILE)?;
        if !manifest["dsh"]["profile"]["bundles"]
            .as_array()
            .is_some_and(|a| {
                a.len() <= 128
                    && a.iter()
                        .filter(|v| v.as_str() == Some("@deepseek-ai/dsh-acp-app"))
                        .count()
                        == 1
                    && a.iter().all(|item| {
                        item.as_str().is_some_and(|v| {
                            !v.trim().is_empty()
                                && v == v.trim()
                                && v.len() <= 256
                                && !v.chars().any(char::is_control)
                        })
                    })
            })
        {
            return Err(PROFILE);
        }
        Ok(Self {
            node,
            package,
            entry,
            home,
            profile,
            workspace,
            folder,
        })
    }
    fn permits(&self, private: &[String]) -> bool {
        allowed(private)
            && [
                &self.node.requested,
                &self.node.resolved,
                &self.entry.path,
                &self.workspace,
                &self.home,
            ]
            .iter()
            .all(|path| {
                display(path).is_ok_and(|s| {
                    let key = s.replace('\\', "/").to_lowercase();
                    !private
                        .iter()
                        .any(|v| v.trim().replace('\\', "/").to_lowercase() == key)
                })
            })
    }
    fn validate(&self) -> Result<()> {
        let root = self.package.path.parent().ok_or(PATH_ERROR)?;
        if &Self::check(
            self.node.requested.clone(),
            root,
            &self.home,
            &self.workspace,
        )? != self
        {
            return Err(CHANGED);
        }
        Ok(())
    }
    fn command(&self) -> Result<Command> {
        let mut child = self.node.base();
        child
            .arg(command_path(&self.entry.path)?)
            .args(["--profile", "acp"])
            .current_dir(command_path(&self.workspace)?)
            .env("DSH_HOME", command_path(&self.home)?)
            .env("NO_COLOR", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        Ok(child)
    }
}
/// A transient proposal to launch exactly one trusted server and list the
/// approved folder. It cannot submit a message or address a running session.
pub struct Query {
    task: Task,
    config: u64,
    selected: Installation,
}
impl Query {
    /// Check user-configured paths without starting the profile or initializing a directory.
    pub fn prepare(task: &Task, config_id: u64, folder: &str, private: &[String]) -> Result<Self> {
        if task.entry.provider != "dsh"
            || task.entry.instance != "local"
            || task.entry.reference.is_empty()
        {
            return Err(CHANGED);
        }
        let selected = Installation::check(
            config("MOTESHIFT_DSH_NODE")?,
            &config("MOTESHIFT_DSH_PACKAGE")?,
            &config("MOTESHIFT_DSH_HOME")?,
            Path::new(folder),
        )?;
        if !selected.permits(private) {
            return Err(CHANGED);
        }
        Ok(Self {
            task: task.clone(),
            config: config_id,
            selected,
        })
    }
    /// The four canonical local paths appear only in the foreground confirmation.
    pub fn summary(&self) -> Result<Value> {
        Ok(
            json!({"node":display(&self.selected.node.resolved)?,"entry":display(&self.selected.entry.path)?,
             "home":display(&self.selected.home)?,"cwd":display(&self.selected.workspace)?}),
        )
    }
    fn current(&self, db: &Store, gate: &Gate) -> Result<()> {
        let (revision, prefs) = db.settings()?;
        if revision != self.config || !gate.valid() || !self.selected.permits(&prefs.private_apps) {
            return Err(CHANGED);
        }
        let same = db.task(&self.task.id, self.task.revision)?;
        if same.entry.provider != "dsh"
            || same.entry.instance != "local"
            || same.entry.reference != self.task.entry.reference
            || same.entry.title != self.task.entry.title
            || same.entry.project != self.task.entry.project
            || same.entry.state != self.task.entry.state
        {
            return Err(CHANGED);
        }
        self.selected.validate()?;
        if !gate.valid() {
            return Err(CHANGED);
        }
        Ok(())
    }
    /// Run this exact proposal once on a worker, using a dedicated nonblocking
    /// stdout reader. Only a complete, terminated profile may yield evidence.
    pub fn run(
        self,
        db: &Store,
        gate: &Gate,
        read: fn(&mut ChildStdout, &mut [u8]) -> std::io::Result<usize>,
    ) -> Result<Record> {
        self.current(db, gate)?;
        let dir = display(&self.selected.workspace)?;
        let mut host = transport::Host::start(self.selected.command()?, read, gate)?;
        let result = list::lookup(&self.task.entry.reference, dir, |request| {
            self.current(db, gate)?;
            host.exchange(request)
        })?;
        host.finish()?;
        self.current(db, gate)?;
        result.ok_or(list::NO_MATCH)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{storage::local_ref, tasks::Entry};
    use moteshift_core::agent::Intent;
    use moteshift_platform::read_pipe;
    use std::time::{Duration, Instant};

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    #[test]
    fn a_replaced_manifest_does_not_replace_the_open_reader()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let temp = Temp(std::env::temp_dir().join(format!("mote-manifest-{}", local_ref()?)));
        fs::create_dir(&temp.0)?;
        let root = fs::canonicalize(&temp.0)?;
        let file = root.join("manifest.json");
        fs::write(&file, r#"{"version":"original"}"#)?;
        let (_, read) = FileIdentity::inspect(&root, "manifest.json", |handle| {
            fs::rename(&file, root.join("old")).map_err(|_| "rename")?;
            fs::write(&file, r#"{"version":"replacement"}"#).map_err(|_| "replace")?;
            FileIdentity::manifest(handle)
        })?;
        assert_eq!(read["version"], "original");
        Ok(())
    }
    fn gate() -> Gate {
        Gate::until(Instant::now() + Duration::from_secs(20))
    }
    #[test]
    fn synthetic_server_never_receives_a_session_or_prompt()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let temp = Temp(std::env::temp_dir().join(format!("mote-dsh-{}", local_ref()?)));
        let root = temp.0.join("synthetic-cli");
        let home = temp.0.join("fixture-home");
        let workspace = temp.0.join("test project");
        let calls = workspace.join("calls");
        let profile = home.join("profiles/acp/package.json");
        fs::create_dir_all(root.join("lib"))?;
        fs::create_dir_all(&home)?;
        fs::create_dir_all(&workspace)?;
        fs::write(workspace.join("synthetic-only"), "ready")?;
        fs::write(
            root.join("lib/bin.js"),
            include_str!("../tests/support/session_list.js"),
        )?;
        fs::write(
            root.join("package.json"),
            r#"{"name":"@deepseek-ai/dsh","bin":{"dsh":"lib/bin.js"}}"#,
        )?;
        let node = Command::new("node")
            .args(["-p", "process.execPath"])
            .output()?;
        assert!(node.status.success());
        let node = PathBuf::from(String::from_utf8(node.stdout)?.trim());
        let install = || Installation::check(node.clone(), &root, &home, &workspace);
        assert!(install().is_err() && !profile.exists() && !home.join("profiles").exists());
        fs::create_dir_all(home.join("profiles/acp"))?;
        for bundles in [
            json!([]),
            json!([null]),
            json!([""]),
            json!(["  "]),
            json!([false]),
            json!(["valid", ""]),
            json!(["@deepseek-ai/dsh-web-app"]),
            json!(["@deepseek-ai/dsh-acp-app", null]),
            json!(["@deepseek-ai/dsh-acp-app", "@deepseek-ai/dsh-acp-app"]),
        ] {
            fs::write(
                &profile,
                json!({"dsh":{"profile":{"bundles":bundles}}}).to_string(),
            )?;
            assert!(install().is_err() && !calls.exists());
        }
        fs::write(
            &profile,
            r#"{"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-acp-app"]}}}"#,
        )?;
        let mut db = Store::open(&temp.0.join("state"))?;
        let id = db.bind_task(
            Entry {
                provider: "dsh".into(),
                instance: "local".into(),
                state: "running".into(),
                title: "never-send".into(),
                project: "fixture".into(),
                reference: "private-thread-6".into(),
            },
            1,
        )?;
        let task = db.task(&id, 1)?;
        db.reserve(task.target()?, true, Intent::Queue, &[Intent::Queue])?;
        let prepare = || -> Result<Query> {
            Ok(Query {
                selected: install()?,
                task: task.clone(),
                config: db.settings()?.0,
            })
        };
        let p = prepare()?;
        assert!(p.selected.permits(&[]));
        for path in [
            &p.selected.entry.path,
            &p.selected.node.resolved,
            &p.selected.home,
            &p.selected.workspace,
        ] {
            assert!(!p.selected.permits(&[display(path)?.to_owned()]));
        }
        assert!(!p.summary()?.to_string().contains("private-thread-6"));
        let stopped = gate();
        stopped.cancel();
        assert!(p.run(&db, &stopped, read_pipe).is_err() && !calls.exists());
        for case in [
            "read",
            "conflict",
            "offer",
            "bad-exit",
            "extra",
            "hang",
            "missing",
            "missing-error",
            "missing-extra",
        ] {
            fs::write(workspace.join("case"), case)?;
            let signal = gate();
            let canceller = if case == "hang" {
                let path = calls.clone();
                let stop = signal.clone();
                Some(std::thread::spawn(move || {
                    let deadline = Instant::now() + Duration::from_secs(5);
                    while !path.exists() && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(15));
                    }
                    stop.cancel();
                }))
            } else {
                None
            };
            let result = prepare()?.run(&db, &signal, read_pipe);
            if let Some(job) = canceller {
                job.join().map_err(|_| "canceller")?;
                assert_eq!(result.err(), Some(CHANGED));
            }
            assert_eq!(
                result.is_ok(),
                case == "read",
                "case {case}, stage {:?}, methods {}",
                result.err(),
                fs::read_to_string(&calls).map_or(0, |v| v.lines().count())
            );
            if case.starts_with("missing") {
                assert_eq!(result.err() == Some(list::NO_MATCH), case == "missing");
            }
            if let Ok(value) = result {
                assert_eq!(json!(value), json!({"updated":1735787045}));
            }
            let observed = fs::read_to_string(&calls)?;
            let expected = if matches!(case, "offer" | "hang") {
                "initialize\n"
            } else {
                "initialize\nsession/list\nsession/list\n"
            };
            assert_eq!(observed, expected);
            assert!(db.journal()?.blocked(task.target()?));
            fs::remove_file(&calls)?;
        }
        let altered = prepare()?;
        fs::write(
            &profile,
            r#"{"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-acp-app","another"]}}}"#,
        )?;
        assert!(altered.run(&db, &gate(), read_pipe).is_err() && !calls.exists());
        let altered = prepare()?;
        fs::write(root.join("lib/bin.js"), "throw Error('changed')")?;
        assert!(altered.run(&db, &gate(), read_pipe).is_err() && !calls.exists());
        Ok(())
    }
}
