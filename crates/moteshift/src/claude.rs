//! Opt-in, read-only Claude Code agent-view observation. Fixed arguments,
//! no prompt, no session resume, no hook installation and no write receipt.
mod status;
use crate::{
    codex::Gate,
    storage::{Result, Store},
    tasks::Task,
};
pub use status::Status;
use std::{
    path::PathBuf,
    process::{ChildStdout, Command, Stdio},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const MISSING: &str = "请登记完整的 Claude Code 会话 UUID，不能使用名称或短编号";
const INVALID: &str = "无法确认 Claude Code 的列表格式、进程或版本，请在原助手中核对";
const CHANGED: &str = "程序、登记或授权已变化，请重新核对";
const PATH_ERROR: &str =
    "请用 MOTESHIFT_CLAUDE_BINARY 指定受信任的原生 Claude Code 可执行文件绝对路径";
const MAX_BYTES: usize = 512 * 1024;

fn valid_reference(t: &Task) -> Result<String> {
    if t.entry.provider != "claude" || t.entry.instance != "local" {
        return Err(MISSING);
    }
    status::exact(&t.entry.reference)
}

/// Parse a bounded, caller-provided active-session list and return only an
/// advisory observation for the uniquely matching local registration. The
/// caller owns consent and freshness. This function performs no I/O.
pub fn interpret(data: &[u8], task: &Task) -> Result<Status> {
    status::match_one(data, &valid_reference(task)?)
}

/// Honor named private hosts as well as common application and binary names.
pub fn allowed(private: &[String]) -> bool {
    !private.iter().any(|raw| {
        let name = raw.trim().to_lowercase();
        let file = name.rsplit(['\\', '/']).next().unwrap_or_default();
        let id = file
            .strip_suffix(".exe")
            .or_else(|| file.strip_suffix(".app"))
            .unwrap_or(file);
        matches!(
            id,
            "claude" | "claude code" | "com.anthropic.claudefordesktop" | "com.anthropic.claude"
        )
    })
}

/// Whether this local registration can identify one full Claude Code session.
/// No configuration files or executables are touched.
pub fn supported(t: &Task) -> bool {
    valid_reference(t).is_ok()
}

use crate::local_cli::{Owner, Program};
impl Program {
    fn configured() -> Result<Self> {
        let path = std::env::var_os("MOTESHIFT_CLAUDE_BINARY")
            .map(PathBuf::from)
            .ok_or(PATH_ERROR)?;
        Self::open(path)
    }

    fn open(path: PathBuf) -> Result<Self> {
        let name = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        Self::open_named(path, name, PATH_ERROR)
    }
    fn command(&self) -> Result<Command> {
        let mut c = self.base();
        c.args(["agents", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .current_dir(self.resolved.parent().ok_or(PATH_ERROR)?);
        if let Some(v) = std::env::var_os("CLAUDE_CONFIG_DIR") {
            c.env("CLAUDE_CONFIG_DIR", v);
        }
        c.env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
            .env("CLAUDE_CODE_SIMPLE", "1")
            .env("DISABLE_AUTOUPDATER", "1")
            .env("NO_COLOR", "1");
        Ok(c)
    }
}

/// A preview holds the identity of one explicitly configured program and a
/// registered local session. Dropping it does not start a process.
pub struct Query {
    target: Task,
    config: u64,
    program: Program,
}

impl Query {
    /// Bind the requested CLI and exact session before showing the user the
    /// read scope. Only file metadata and the program header are read at this stage.
    pub fn prepare(task: &Task, config: u64) -> Result<Self> {
        valid_reference(task)?;
        Ok(Self {
            target: task.clone(),
            config,
            program: Program::configured()?,
        })
    }
    /// Render the effective program in the local confirmation only.
    pub fn program(&self) -> Result<&str> {
        self.program.resolved.to_str().ok_or(PATH_ERROR)
    }
    fn check(&self, db: &Store, gate: &Gate) -> Result<()> {
        let (rev, prefs) = db.settings()?;
        if !gate.valid()
            || rev != self.config
            || !allowed(&prefs.private_apps)
            || prefs.private_apps.iter().any(|name| {
                self.program
                    .resolved
                    .to_string_lossy()
                    .eq_ignore_ascii_case(name.trim())
            })
        {
            return Err(CHANGED);
        }
        let t = db.task(&self.target.id, self.target.revision)?;
        if valid_reference(&t)? != valid_reference(&self.target)?
            || t.entry.title != self.target.entry.title
            || t.entry.project != self.target.entry.project
            || t.entry.state != self.target.entry.state
            || Program::open(self.program.requested.clone())? != self.program
            || !gate.valid()
        {
            return Err(CHANGED);
        }
        Ok(())
    }
    /// Perform one confirmed listing on a worker. No identifier, workspace
    /// label, transcript or prompt is passed to the child or written to disk.
    /// The platform must supply a nonblocking single-reader function.
    pub fn run(
        self,
        db: &Store,
        gate: &Gate,
        read: fn(&mut ChildStdout, &mut [u8]) -> std::io::Result<usize>,
    ) -> Result<Status> {
        let command = self.program.command()?;
        self.check(db, gate)?;
        let stdout = collect(command, gate, Duration::from_secs(8), read)?;
        let result = interpret(&stdout, &self.target)?;
        self.check(db, gate)?;
        Ok(result)
    }
}

fn collect(
    mut command: Command,
    gate: &Gate,
    budget: Duration,
    read: fn(&mut ChildStdout, &mut [u8]) -> std::io::Result<usize>,
) -> Result<Zeroizing<Vec<u8>>> {
    let end = gate.deadline().min(Instant::now() + budget);
    if !gate.valid() || Instant::now() >= end {
        return Err(CHANGED);
    }
    let mut child = Owner(command.spawn().map_err(|_| INVALID)?);
    let mut output = child.0.stdout.take().ok_or(INVALID)?;
    let mut chunk = Zeroizing::new([0u8; 8192]);
    let mut data = Zeroizing::new(Vec::new());
    let mut eof = false;
    loop {
        if !gate.valid() {
            return Err(CHANGED);
        }
        if Instant::now() >= end {
            return Err("状态查询超时，未再次请求");
        }
        if !eof {
            match read(&mut output, &mut chunk[..]) {
                Ok(0) => eof = true,
                Ok(n) if n <= chunk.len() && data.len() + n <= MAX_BYTES => {
                    data.extend_from_slice(&chunk[..n]);
                    continue;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                _ => return Err(INVALID),
            }
        }
        if let Some(code) = child.0.try_wait().map_err(|_| INVALID)? {
            if !code.success() {
                return Err(INVALID);
            }
            if eof {
                if !gate.valid() || Instant::now() >= end {
                    return Err(CHANGED);
                }
                return Ok(data);
            }
        }
        std::thread::sleep(Duration::from_millis(12));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_cli::local_path;
    use crate::{storage::local_ref, tasks::Entry};
    use moteshift_platform::read_pipe;
    use std::{fs, path::Path};
    struct Sandbox(PathBuf);
    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn gate() -> Gate {
        Gate::until(Instant::now() + Duration::from_secs(15))
    }
    #[test]
    fn only_the_fixed_arguments_can_run_and_a_failed_process_cannot_return_status()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let root = Sandbox(std::env::temp_dir().join(format!("mote status {}", local_ref()?)));
        fs::create_dir(&root.0)?;
        let exe = root.0.join(if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        });
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/support/agent_listing.rs");
        assert!(
            Command::new("rustc")
                .args(["--edition", "2024", "--crate-name", "mote_test_guest"])
                .arg(src)
                .arg("-o")
                .arg(&exe)
                .status()?
                .success()
        );
        let case = root.0.join("case");
        let observed = root.0.join("observed");
        let mut db = Store::open(&root.0.join("store"))?;
        let id = db.bind_task(
            Entry {
                provider: "claude".into(),
                instance: "local".into(),
                title: "never pass task content".into(),
                project: "synthetic".into(),
                state: "question".into(),
                reference: "12345678-1234-4234-8234-123456789012".into(),
            },
            1,
        )?;
        let task = db.task(&id, 1)?;
        let plan = || -> Result<Query> {
            Ok(Query {
                target: task.clone(),
                config: db.settings()?.0,
                program: Program::open(exe.clone())?,
            })
        };
        fs::write(&case, "read")?;
        let stop = gate();
        stop.cancel();
        assert!(plan()?.run(&db, &stop, read_pipe).is_err() && !observed.exists());
        let preview = plan()?;
        assert_eq!(
            preview.program()?,
            fs::canonicalize(&exe)?.to_str().ok_or("path")?
        );
        assert_eq!(
            preview.program.command()?.get_args().collect::<Vec<_>>(),
            ["agents", "--json"]
        );
        let reply = serde_json::to_value(preview.run(&db, &gate(), read_pipe)?)?;
        assert_eq!(
            reply,
            serde_json::json!({"host":"interactive","state":"input"})
        );
        for mode in ["failure", "over"] {
            fs::write(&case, mode)?;
            assert!(plan()?.run(&db, &gate(), read_pipe).is_err());
        }
        fs::write(&case, "hang")?;
        fs::remove_file(&observed)?;
        let g = gate();
        let job = g.clone();
        let marker = observed.clone();
        let abort = std::thread::spawn(move || {
            let until = Instant::now() + Duration::from_secs(4);
            while Instant::now() < until && !marker.exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
            job.cancel();
            marker.exists()
        });
        let started = Instant::now();
        assert_eq!(plan()?.run(&db, &g, read_pipe).err(), Some(CHANGED));
        assert!(
            abort.join().map_err(|_| "cancel worker")?
                && started.elapsed() < Duration::from_secs(7)
        );
        assert_eq!(
            collect(
                plan()?.program.command()?,
                &gate(),
                Duration::from_millis(125),
                read_pipe
            )
            .err(),
            Some("状态查询超时，未再次请求")
        );
        fs::remove_file(&observed)?;
        fs::write(&case, "inherited")?;
        let due = Instant::now();
        assert_eq!(
            collect(
                plan()?.program.command()?,
                &gate(),
                Duration::from_millis(900),
                read_pipe
            )
            .err(),
            Some("状态查询超时，未再次请求")
        );
        assert!(due.elapsed() < Duration::from_secs(3));
        assert!(root.0.join("held").exists());
        // The writer still exists. No reader remains, and a new request
        // cannot reuse even a complete JSON prefix from the timed-out one.
        fs::write(&case, "read")?;
        assert!(plan()?.run(&db, &gate(), read_pipe).is_ok());
        let until = Instant::now() + Duration::from_secs(6);
        while !root.0.join("closed").exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(root.0.join("closed").exists());
        fs::remove_file(&observed)?;
        let swapped = plan()?;
        let initial = Program::open(exe.clone())?;
        fs::rename(&exe, root.0.join("old"))?;
        fs::copy(root.0.join("old"), &exe)?;
        assert!(initial != Program::open(exe.clone())?);
        assert!(swapped.run(&db, &gate(), read_pipe).is_err() && !observed.exists());
        let stale = plan()?;
        db.mark_task(&id, 1, "idle", 4)?;
        assert!(stale.run(&db, &gate(), read_pipe).is_err() && !observed.exists());
        let (rev, mut config) = db.settings()?;
        config.private_apps.push("Claude.app".into());
        let config = db.save(rev, &config)?;
        let denied = Query {
            target: db.task(&id, 2)?,
            config,
            program: Program::open(exe)?,
        };
        assert!(denied.run(&db, &gate(), read_pipe).is_err() && !observed.exists());
        Ok(())
    }

    #[test]
    fn no_implicit_path_or_shell_shim() -> std::result::Result<(), Box<dyn std::error::Error>> {
        assert!(Program::open("claude".into()).is_err());
        assert!(!local_path(Path::new("//sample/claude")));
        let parent = Sandbox(std::env::temp_dir().join(format!("mote-native-{}", local_ref()?)));
        fs::create_dir(&parent.0)?;
        for name in ["claude", "claude.exe", "claude.cmd", "claude.bat"] {
            let file = parent.0.join(name);
            fs::write(&file, b"#!/example")?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                fs::set_permissions(&file, fs::Permissions::from_mode(0o700))?;
            }
            assert!(Program::open(file).is_err());
        }
        Ok(())
    }
}
