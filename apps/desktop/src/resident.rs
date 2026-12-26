//! Optional resident menu. A window worker owns all live state and all device
//! operations. Only a fixed destination and the exit status cross this boundary.
//! No listener, user-supplied command, clipboard or persisted draft is involved.
use crate::{
    desktop,
    idle::{Step, Trial},
    session::native,
};
use moteshift::storage::{Exclusive, Result};
use serde_json::json;
use std::io::{Read, Write};
use std::sync::mpsc::{self, Sender};
use std::time::Duration;
use std::{
    fs::{self, File},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
    time::Instant,
};
use tao::event::{Event, StartCause};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy};

pub const IDLE: i32 = 42;
const FLAG: &str = "light-menu-v1";
const NOT_READY: &str = "轻遥 · 工作区未就绪。请先解锁重试，或用 --single 启动。";
const DEFAULT: &str = "轻遥 · 轻量常驻";

const OCCUPIED: &str = "工作区正被占用，请切回原窗口或从菜单栏、托盘打开轻遥";

fn lock_failure(error: std::fs::TryLockError) -> &'static str {
    match error {
        std::fs::TryLockError::WouldBlock => OCCUPIED,
        std::fs::TryLockError::Error(_) => "无法锁定本机工作区",
    }
}

// Reserve both before reporting any failure. A secondary process must not
// hold a partial lock while a user is deciding what to do in the first one.
pub(super) fn initial_locks(
    dir: &Path,
    primary: bool,
    mode: Option<&str>,
    inform: impl FnOnce(&'static str),
) -> Result<(Option<Exclusive>, Exclusive)> {
    let acquire = || {
        let owner = primary.then(|| guard(dir, "resident.lock")).transpose()?;
        Ok((owner, guard(dir, "session.lock")?))
    };
    acquire().inspect_err(|reason| {
        if primary && matches!(mode, None | Some("--single" | "--light")) {
            inform(if *reason == OCCUPIED {
                "occupied"
            } else {
                "unavailable"
            });
        }
    })
}

pub(super) fn startup_notice(issue: &'static str) {
    // This is a terminal startup path, before the desktop registers its
    // callback. No user text or workspace location goes to the alert.
    if moteshift_platform::listen(|_| {}) {
        let input = json!({"type":"startupNotice","issue":issue});
        let _ = moteshift_platform::guarded(&input.to_string(), || true);
    }
}

pub fn guard(dir: &Path, name: &str) -> Result<Exclusive> {
    if dir.is_symlink() {
        return Err("工作区位置无效");
    }
    let mut make = fs::DirBuilder::new();
    make.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        make.mode(0o700);
    }
    make.create(dir).map_err(|_| "无法打开用户工作区")?;
    let path = dir.join(name);
    if path.is_symlink() {
        return Err("工作区锁文件无效");
    }
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|_| "不能打开工作区锁")?;
    Exclusive::acquire(file).map_err(lock_failure)
}

pub fn enabled(dir: &Path) -> Result<bool> {
    match fs::symlink_metadata(dir.join(FLAG)) {
        Ok(m) if m.is_file() && m.len() == 0 => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        _ => Err("启动模式标记异常，仍可使用单进程模式"),
    }
}

pub fn set(dir: &Path, on: bool) -> Result<()> {
    if enabled(dir)? == on {
        return Ok(());
    }
    let path = dir.join(FLAG);
    if on {
        File::create_new(path).map_err(|_| "无法保存启动模式")?;
    } else {
        fs::remove_file(path).map_err(|_| "无法恢复启动模式")?;
    }
    Ok(())
}

pub fn page(id: &str) -> bool {
    matches!(
        id,
        "home"
            | "compact"
            | "windows"
            | "voice"
            | "cable"
            | "agents"
            | "routines"
            | "players"
            | "pointer"
            | "remote"
            | "settings"
    )
}

enum Notice {
    Prepared(Sender<bool>),
    Choose(String),
    Finished(Option<i32>),
    Safety,
}

struct Binary {
    path: PathBuf,
    digest: ring::digest::Digest,
}

fn fingerprint(path: &Path) -> Result<ring::digest::Digest> {
    use std::io::Read;
    let mut f = File::open(path).map_err(|_| "工作区程序不可用")?;
    if !f
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() < 512 * 1024 * 1024)
    {
        return Err("程序文件异常");
    }
    let mut digest = ring::digest::Context::new(&ring::digest::SHA256);
    let mut buf = [0; 32768];
    loop {
        let count = f.read(&mut buf).map_err(|_| "无法读取程序")?;
        if count == 0 {
            break;
        }
        digest.update(&buf[..count]);
    }
    Ok(digest.finish())
}
impl Binary {
    fn current() -> Result<Self> {
        let path = std::env::current_exe()
            .and_then(fs::canonicalize)
            .map_err(|_| "找不到轻遥程序")?;
        let digest = fingerprint(&path)?;
        Ok(Self { path, digest })
    }
    fn run(
        &self,
        destination: &str,
        test: bool,
        proxy: &EventLoopProxy<Notice>,
    ) -> Result<Option<i32>> {
        if !page(destination)
            || self.path.is_symlink()
            || fingerprint(&self.path)?.as_ref() != self.digest.as_ref()
        {
            return Err("程序或入口已变化，请先退出轻遥再重新启动");
        }
        let mut cmd = Command::new(&self.path);
        if test {
            cmd.arg("--window-test");
            if std::env::args().nth(1).as_deref() == Some("--resident-test") {
                cmd.arg("--verify-close");
            }
        } else {
            cmd.args(["--window", destination]);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if test {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .spawn()
            .map_err(|_| "工作区启动失败")?;
        let approval = (|| -> Result<std::process::ChildStdin> {
            let mut reader = child.stdout.take().ok_or("缺少启动回执")?;
            let mut writer = child.stdin.take().ok_or("缺少启动通道")?;
            let (ready, read) = mpsc::channel();
            std::thread::Builder::new()
                .name("window-ready".into())
                .spawn(move || {
                    let mut byte = [0];
                    let _ = ready.send(reader.read_exact(&mut byte).is_ok() && byte == *b"R");
                })
                .map_err(|_| "无法检查工作区")?;
            if read.recv_timeout(Duration::from_secs(25)) != Ok(true) {
                return Err("工作区未就绪");
            }
            let (tx, rx) = mpsc::channel();
            proxy
                .send_event(Notice::Prepared(tx))
                .map_err(|_| "托盘已停止")?;
            if rx.recv_timeout(Duration::from_secs(8)) != Ok(true) {
                return Err("启动已停止");
            }
            writer.write_all(b"G").map_err(|_| "无法唤起工作区")?;
            Ok(writer)
        })();
        let Ok(permit) = approval else {
            // No approval has been granted, so there can be no user work to lose.
            let _ = child.kill();
            let _ = child.wait();
            return Err("工作区未通过启动核对");
        };
        let result = child.wait().map_err(|_| "无法读取工作区状态")?;
        drop(permit);
        Ok(result.code())
    }
}

/// Tell the coordinator our listeners are ready. No blocking reads on the UI
/// thread. EOF during ownership is a lock request, never permission to quit.
pub fn ready(notify: impl Fn(bool) + Send + 'static) -> Result<()> {
    std::thread::Builder::new()
        .name("window-owner".into())
        .spawn(move || {
            let mut input = std::io::stdin().lock();
            let mut data = [0];
            if std::io::stdout()
                .write_all(b"R")
                .and_then(|_| std::io::stdout().flush())
                .is_err()
                || input.read_exact(&mut data).is_err()
                || data != *b"G"
            {
                notify(false);
                return;
            }
            notify(true);
            let _ = input.read_exact(&mut data);
            notify(false);
        })
        .map(|_| ())
        .map_err(|_| "无法核对启动许可")
}

fn spawn(
    binary: Arc<Binary>,
    selection: String,
    test: bool,
    proxy: Arc<EventLoopProxy<Notice>>,
) -> Result<()> {
    std::thread::Builder::new()
        .name("window-exit".into())
        .spawn(move || {
            let status = binary.run(&selection, test, &proxy).unwrap_or(None);
            let _ = proxy.send_event(Notice::Finished(status));
        })
        .map_err(|_| "无法启动工作区")?;
    Ok(())
}

#[derive(Default)]
struct Policy {
    active: bool,
    granted: bool,
    cancelled: bool,
    locked: bool,
}
impl Policy {
    fn start(&mut self, destination: &str) -> bool {
        if self.active || self.locked || !page(destination) {
            return false;
        }
        self.active = true;
        self.cancelled = false;
        self.granted = false;
        true
    }
    fn interrupt(&mut self) {
        self.locked = true;
        if self.active && !self.granted {
            self.cancelled = true;
        }
    }
    fn grant(&mut self) -> bool {
        if !self.active || self.locked || self.cancelled || self.granted {
            return false;
        }
        self.granted = true;
        true
    }
    fn finish(&mut self, result: Option<i32>) -> bool {
        if !self.active {
            return false;
        }
        self.active = false;
        let granted = std::mem::take(&mut self.granted);
        if !granted {
            self.locked = true;
            return false;
        }
        match result {
            Some(IDLE) => false,
            Some(0) => true,
            _ => {
                self.locked = true;
                false
            }
        }
    }
}

/// Hidden test paths never create a tray item or register power notifications.
/// An exited worker must return IDLE to enable another launch. A clean quit
/// ends both processes. A crash requires a local unlock, never auto-relaunch.
pub fn run(lock: Option<Exclusive>, mode: Option<&str>) -> Result<()> {
    let mut trial = if mode == Some("--split-cycle-test") {
        Some(Trial::new(std::env::args().skip(2))?)
    } else {
        None
    };
    let testing = trial.is_some() || mode == Some("--resident-test");
    let deadline = trial.as_ref().map_or_else(
        || Instant::now() + std::time::Duration::from_secs(60),
        Trial::deadline,
    );
    let binary = Arc::new(Binary::current()?);
    let event_loop = EventLoopBuilder::<Notice>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let mut event_loop = event_loop;
    #[cfg(target_os = "macos")]
    {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
        event_loop.set_activate_ignoring_other_apps(false);
    }
    let proxy = Arc::new(event_loop.create_proxy());
    let power = proxy.clone();
    moteshift_platform::listen(move |event| {
        if event.len() < 100
            && serde_json::from_str::<serde_json::Value>(&event)
                .is_ok_and(|v| v["type"] == "powerPause")
        {
            let _ = power.send_event(Notice::Safety);
        }
    });
    #[cfg(windows)]
    crate::raw_input::configure(&event_loop, testing)?;
    let mut guard = lock;
    let mut policy = Policy::default();
    let mut tray = None;
    let mut outcome = 1;
    let mut monitored = false;
    let tray_only = matches!(mode, Some("--light-tray" | "--tray"));
    event_loop.run(move |event, _, flow| {
        *flow = if testing {
            ControlFlow::WaitUntil(trial.as_ref().and_then(Trial::next).unwrap_or(deadline))
        } else {
            ControlFlow::Wait
        };
        if matches!(event, Event::LoopDestroyed) {
            if !testing {
                let _ = native(json!({"type":"watchPower","on":false}));
            }
            tray.take();
            guard.take();
            if testing {
                std::process::exit(outcome);
            }
            return;
        }
        if testing && Instant::now() >= deadline {
            *flow = ControlFlow::ExitWithCode(1);
            return;
        }
        let mut open = None;
        if let Some(t) = trial.as_mut() {
            match t.advance(Instant::now()) {
                Ok(Step::Open) => open = Some("home".to_owned()),
                Ok(Step::Wait) => {
                    if let Some(tick) = t.next() {
                        *flow = ControlFlow::WaitUntil(tick);
                    }
                }
                Ok(Step::Done) => {
                    outcome = 0;
                    *flow = ControlFlow::Exit;
                    return;
                }
                Err(_) => {
                    *flow = ControlFlow::ExitWithCode(1);
                    return;
                }
            }
        }
        match event {
            Event::NewEvents(StartCause::Init) => {
                if !testing {
                    let channel = proxy.clone();
                    tray = desktop::install_menu(move |id| {
                        let _ = channel.send_event(Notice::Choose(id));
                    })
                    .ok();
                    if tray.is_none() {
                        *flow = ControlFlow::ExitWithCode(1);
                        return;
                    }
                    monitored = native(json!({"type":"watchPower","on":true}))
                        .is_ok_and(|r| r["ok"] == true);
                }
                if let Some(t) = &trial
                    && t.sample("baseline").is_err()
                {
                    *flow = ControlFlow::ExitWithCode(1);
                    return;
                }
                if testing || !tray_only || !monitored {
                    open = Some("home".into());
                }
            }
            Event::UserEvent(Notice::Prepared(reply)) => {
                let allow = policy.grant()
                    && tray
                        .as_ref()
                        .is_none_or(|icon| icon.set_visible(false).is_ok());
                if !allow {
                    policy.interrupt();
                }
                let _ = reply.send(allow);
            }
            Event::UserEvent(Notice::Finished(code)) => {
                if !policy.active {
                    return;
                }
                if policy.finish(code) {
                    *flow = if testing {
                        ControlFlow::ExitWithCode(1)
                    } else {
                        ControlFlow::Exit
                    };
                    return;
                }
                if testing {
                    if code != Some(IDLE) {
                        *flow = ControlFlow::ExitWithCode(1);
                        return;
                    }
                    if let Some(t) = trial.as_mut() {
                        if t.close(Instant::now()).is_err() {
                            *flow = ControlFlow::ExitWithCode(1);
                            return;
                        }
                        if let Some(tick) = t.next() {
                            *flow = ControlFlow::WaitUntil(tick);
                        }
                    } else {
                        println!("MoteShift resident self-test: isolated worker closed cleanly");
                        outcome = 0;
                        *flow = ControlFlow::Exit;
                        return;
                    }
                } else if let Some(icon) = &tray {
                    if !monitored {
                        monitored = native(json!({"type":"watchPower","on":true}))
                            .is_ok_and(|r| r["ok"] == true);
                    }
                    if !monitored {
                        policy.locked = true;
                    }
                    let _ = icon.set_tooltip(Some(if policy.locked { NOT_READY } else { DEFAULT }));
                    if icon.set_visible(true).is_err() {
                        *flow = ControlFlow::ExitWithCode(1);
                        return;
                    }
                }
            }
            Event::UserEvent(Notice::Safety) => {
                policy.interrupt();
                if let Some(icon) = &tray {
                    let _ = icon.set_tooltip(Some("轻遥 · 会话已锁定"));
                }
            }
            Event::UserEvent(Notice::Choose(id)) if !policy.granted && !testing => {
                match id.as_str() {
                    "quit" => {
                        *flow = ControlFlow::Exit;
                        return;
                    }
                    "lock" | "emergency" => policy.interrupt(),
                    "unlock" => policy.locked = false,
                    name if page(name) => open = Some(id),
                    _ => return,
                }
                if let Some(icon) = &tray {
                    let _ = icon.set_tooltip(Some(if policy.locked {
                        "轻遥 · 请从托盘解除口袋锁"
                    } else {
                        DEFAULT
                    }));
                }
            }
            _ => {}
        }
        if let Some(destination) = open
            && policy.start(&destination)
            && spawn(binary.clone(), destination, testing, proxy.clone()).is_err()
        {
            let _ = proxy.send_event(Notice::Finished(None));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_duplicate_worker_no_relaunch_on_crash_or_lock() {
        let mut p = Policy::default();
        assert!(!p.start("voice_start"));
        assert!(p.start("voice"));
        assert!(!p.start("agents"));
        assert!(p.grant());
        assert!(!p.grant());
        assert!(!p.finish(None));
        assert!(!p.start("home"));
        p.locked = false;
        assert!(p.start("home"));
        p.interrupt();
        assert!(!p.grant());
        assert!(!p.finish(Some(IDLE)));
        assert!(!p.start("home"));
        p.locked = false;
        assert!(p.start("compact") && p.grant() && p.finish(Some(0)));
    }
    #[test]
    fn failed_start_keeps_the_owner_and_releases_only_its_own_locks_before_notice() -> Result<()> {
        let dir =
            std::env::temp_dir().join(format!("mote-start-{}", moteshift::storage::local_ref()?));
        for held in ["resident.lock", "session.lock"] {
            let owner = guard(&dir, held)?;
            for mode in [None, Some("--single"), Some("--light")] {
                let mut notices = Vec::new();
                let result = initial_locks(&dir, true, mode, |issue| {
                    notices.push(issue);
                    // The original lock still holds. Any other lock the
                    // second process acquired must already be released.
                    let other = if held == "resident.lock" {
                        "session.lock"
                    } else {
                        "resident.lock"
                    };
                    assert!(guard(&dir, other).is_ok());
                    assert!(guard(&dir, held).is_err());
                });
                assert_eq!(result.err(), Some(OCCUPIED));
                assert_eq!(notices, ["occupied"]);
            }
            for mode in [
                "--status-hook",
                "--native-test",
                "--self-test",
                "--resident-test",
                "--cycle-test",
                "--split-cycle-test",
                "--window-test",
                "--window",
                "--tray",
                "--light-tray",
                "--other",
            ] {
                assert!(
                    initial_locks(&dir, true, Some(mode), |_| panic!("not interactive")).is_err()
                );
            }
            if held == "session.lock" {
                assert!(initial_locks(&dir, false, None, |_| panic!("background worker")).is_err());
            }
            drop(owner);
            let both = initial_locks(&dir, true, None, |_| panic!("success"))?;
            assert!(
                both.0.is_some()
                    && guard(&dir, "resident.lock").is_err()
                    && guard(&dir, "session.lock").is_err()
            );
            drop(both);
        }
        fs::remove_dir_all(dir).map_err(|_| "fixture")
    }

    #[test]
    fn other_process_cannot_open_the_workspace_under_either_owner() -> Result<()> {
        const CHILD: &str = "MOTESHIFT_TEST_LOCK_NONCE";
        let folder = |id: u64| std::env::temp_dir().join(format!("mote-claim-{id}"));
        if let Ok(nonce) = std::env::var(CHILD) {
            let dir = folder(nonce.parse().map_err(|_| "fixture nonce")?);
            if !dir.is_dir() || dir.is_symlink() {
                return Err("fixture directory");
            }
            let mut notice = None;
            let result = initial_locks(&dir, true, None, |issue| notice = Some(issue));
            assert_eq!(result.err(), Some(OCCUPIED));
            assert_eq!(notice, Some("occupied"));
            std::process::exit(43);
        }
        let nonce = moteshift::storage::local_ref()?;
        let dir = folder(nonce);
        fs::create_dir(&dir).map_err(|_| "fixture")?;
        for name in ["resident.lock", "session.lock"] {
            let owner = guard(&dir, name)?;
            let test = std::env::current_exe().map_err(|_| "fixture binary")?;
            let output = Command::new(test)
                .args([
                    "--exact",
                    "resident::tests::other_process_cannot_open_the_workspace_under_either_owner",
                ])
                .env(CHILD, nonce.to_string())
                .output()
                .map_err(|_| "child process")?;
            assert_eq!(output.status.code(), Some(43));
            assert_eq!(guard(&dir, name).err(), Some(OCCUPIED));
            drop(owner);
        }
        drop(initial_locks(&dir, true, None, |_| {
            panic!("unclaimed workspace")
        })?);
        fs::remove_dir_all(dir).map_err(|_| "fixture")
    }

    #[test]
    fn inaccessible_workspace_does_not_claim_another_copy_is_running() -> Result<()> {
        let file =
            std::env::temp_dir().join(format!("mote-denied-{}", moteshift::storage::local_ref()?));
        fs::write(&file, b"unchanged").map_err(|_| "fixture")?;
        assert_ne!(
            lock_failure(std::fs::TryLockError::Error(
                std::io::ErrorKind::PermissionDenied.into()
            )),
            OCCUPIED
        );
        let mut notice = None;
        let result = initial_locks(&file, true, None, |issue| notice = Some(issue));
        assert!(result.is_err());
        assert_ne!(result.err(), Some(OCCUPIED));
        assert_eq!(notice, Some("unavailable"));
        assert_eq!(fs::read(&file).map_err(|_| "fixture")?, b"unchanged");
        fs::remove_file(file).map_err(|_| "fixture")
    }

    #[test]
    fn mode_is_local_and_invalid_markers_are_preserved() -> Result<()> {
        let dir =
            std::env::temp_dir().join(format!("mote-shell-{}", moteshift::storage::local_ref()?));
        let f = guard(&dir, "resident.lock")?;
        assert!(guard(&dir, "resident.lock").is_err());
        assert!(!enabled(&dir)?);
        set(&dir, true)?;
        assert!(enabled(&dir)?);
        set(&dir, false)?;
        fs::write(dir.join(FLAG), b"unrelated").map_err(|_| "fixture")?;
        assert!(set(&dir, false).is_err());
        assert_eq!(
            fs::read(dir.join(FLAG)).map_err(|_| "fixture")?,
            b"unrelated"
        );
        drop(f);
        drop(guard(&dir, "resident.lock")?);
        fs::remove_dir_all(dir).map_err(|_| "fixture")
    }
}
