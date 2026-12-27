//! A window worker owns all live state and device operations. Only the
//! fixed destination, approval, lock requests and exit acknowledgement
//! cross the live boundary.
//! No listener, user-supplied command, clipboard or persisted draft is involved.
use crate::{
    desktop,
    idle::{OPENINGS, Step, Trial, workspace::Usage},
    session::native,
};
use moteshift::storage::{Exclusive, Result};
use moteshift_core::residency::Mode;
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

mod probe;

pub const IDLE: i32 = 42;
const FLAG: &str = "light-menu-v1";
const NOT_READY: &str = "轻遥 · 请解锁后重试。用 --single 启动前请先完全退出轻遥。";
fn tooltip(mode: Mode) -> &'static str {
    match mode {
        Mode::Light => "轻遥 · 轻量常驻",
        Mode::Regular => "轻遥 · 普通常驻",
        Mode::Single => "轻遥 · 本机",
    }
}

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

pub(super) fn single_prompt(preview: bool) -> Result<serde_json::Value> {
    // This thread already owns the native callback. The check applies only
    // to displaying this fixed prompt, never to a restart by itself.
    let kind = if preview {
        "startupNoticePreview"
    } else {
        "startupNotice"
    };
    let raw =
        moteshift_platform::guarded(&json!({"type":kind,"issue":"single"}).to_string(), || true)?;
    serde_json::from_str(&raw).map_err(|_| "未确认单进程启动")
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

#[derive(Clone, Copy)]
enum Worker {
    Window(Mode),
    VerifyClose,
    SplitTrial,
    RegularTrial(u8),
    VerifyRegular,
}

impl Worker {
    fn command(self, cmd: &mut Command, destination: &str) {
        match self {
            Self::Window(Mode::Regular) => cmd.args(["--regular-window", destination]),
            Self::Window(_) => cmd.args(["--window", destination]),
            Self::VerifyClose => cmd.args(["--window-test", "--verify-close"]),
            Self::SplitTrial => cmd.arg("--window-test"),
            Self::RegularTrial(_) => cmd.arg("--regular-window-test"),
            Self::VerifyRegular => cmd.args(["--regular-window-test", "--verify-close"]),
        };
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Supervisor {
    Grant,
    NextTestWindow,
    Pause,
    Lost,
}

impl Supervisor {
    fn after_grant(byte: u8, test: bool, repeating: bool) -> Option<Self> {
        match (byte, test, repeating) {
            (b'L', false, false) => Some(Self::Pause),
            (b'N', true, true) => Some(Self::NextTestWindow),
            _ => None,
        }
    }
}

#[derive(Default)]
struct Exit {
    code: Option<i32>,
    usage: Option<Usage>,
    handled: u8,
}

enum Notice {
    Prepared(Sender<bool>, Option<Sender<()>>),
    Choose(String),
    Opened(Usage),
    Closed(Usage, Option<Sender<()>>),
    Finished(Exit),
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
    fn unchanged(&self) -> bool {
        !self.path.is_symlink()
            && fingerprint(&self.path).is_ok_and(|d| d.as_ref() == self.digest.as_ref())
    }

    // Only after a direct user choice, with no approved worker or locks
    // remaining. The new foreground host must pass its own startup checks.
    fn offer_single(&self) {
        if single_prompt(false).is_ok_and(|r| r == json!({"single":true}))
            && self.unchanged()
            && Command::new(&self.path)
                .arg("--single")
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .is_ok()
        {
            std::process::exit(0);
        }
    }

    fn run(&self, destination: &str, role: Worker, proxy: &EventLoopProxy<Notice>) -> Result<Exit> {
        if !page(destination) || !self.unchanged() {
            return Err("程序或入口已变化，请先退出轻遥再重新启动");
        }
        let mut cmd = Command::new(&self.path);
        role.command(&mut cmd, destination);
        let test = !matches!(role, Worker::Window(_));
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
        let (relay, pauses) = mpsc::channel();
        let approval = (|| -> Result<(std::process::ChildStdin, std::process::ChildStdout)> {
            let mut reader = child.stdout.take().ok_or("缺少启动回执")?;
            let mut writer = child.stdin.take().ok_or("缺少启动通道")?;
            let (ready, read) = mpsc::channel();
            std::thread::Builder::new()
                .name("window-ready".into())
                .spawn(move || {
                    let mut byte = [0];
                    if reader.read_exact(&mut byte).is_ok() && byte == *b"R" {
                        let _ = ready.send(reader);
                    }
                })
                .map_err(|_| "无法检查工作区")?;
            let reader = read
                .recv_timeout(Duration::from_secs(25))
                .map_err(|_| "工作区未就绪")?;
            let (tx, rx) = mpsc::channel();
            proxy
                .send_event(Notice::Prepared(tx, (!test).then_some(relay)))
                .map_err(|_| "托盘已停止")?;
            if rx.recv_timeout(Duration::from_secs(8)) != Ok(true) {
                return Err("启动已停止");
            }
            writer.write_all(b"G").map_err(|_| "无法唤起工作区")?;
            Ok((writer, reader))
        })();
        let Ok((mut permit, mut reader)) = approval else {
            // No approval has been granted, so there can be no user work to lose.
            let _ = child.kill();
            let _ = child.wait();
            return Err("工作区未通过启动核对");
        };
        if test {
            return probe::finish(child, permit, reader, role, proxy);
        }
        // Separate from the UI and the process waiter. These requests can
        // only lock the worker. Losing the stream also locks the worker.
        let _ = std::thread::Builder::new()
            .name("window-pause".into())
            .spawn(move || {
                for () in pauses {
                    if permit.write_all(b"L").is_err() {
                        break;
                    }
                }
            });
        let code = child.wait().map_err(|_| "无法读取工作区状态")?.code();
        let mut handled = [0];
        if code == Some(IDLE) && reader.read_exact(&mut handled).is_err() {
            return Err("工作区未确认交还");
        }
        Ok(Exit {
            code,
            usage: None,
            handled: handled[0],
        })
    }
}

/// Send only the number of coordinator locks processed by this worker.
pub fn acknowledge_idle(handled: u8) -> Result<()> {
    let mut output = std::io::stdout().lock();
    output
        .write_all(&[handled])
        .and_then(|_| output.flush())
        .map_err(|_| "不能确认交还工作区")
}

/// No blocking reads on the UI thread. EOF during ownership is a lock
/// request, never permission to quit.
pub fn ready(
    test: bool,
    repeating_test: bool,
    notify: impl Fn(Supervisor) + Send + 'static,
) -> Result<()> {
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
                notify(Supervisor::Lost);
                return;
            }
            notify(Supervisor::Grant);
            while input.read_exact(&mut data).is_ok() {
                let Some(event) = Supervisor::after_grant(data[0], test, repeating_test) else {
                    break;
                };
                notify(event);
            }
            notify(Supervisor::Lost);
        })
        .map(|_| ())
        .map_err(|_| "无法核对启动许可")
}

fn spawn(
    binary: Arc<Binary>,
    selection: String,
    role: Worker,
    proxy: Arc<EventLoopProxy<Notice>>,
) -> Result<()> {
    std::thread::Builder::new()
        .name("window-exit".into())
        .spawn(move || {
            let exit = binary.run(&selection, role, &proxy).unwrap_or_default();
            let _ = proxy.send_event(Notice::Finished(exit));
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
    relay: Option<Sender<()>>,
    pauses: u8,
}
impl Policy {
    fn may_offer_single(&self, first_foreground: bool) -> bool {
        first_foreground && !self.locked && !self.granted && !self.cancelled
    }
    fn start(&mut self, destination: &str) -> bool {
        if self.active || self.locked || !page(destination) {
            return false;
        }
        self.active = true;
        self.pauses = 0;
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
    // A pause belongs to this worker only. A missing acknowledgement,
    // count overflow or another pause during handover keeps the menu locked.
    fn pause(&mut self) {
        self.interrupt();
        if self.granted && self.pauses < u8::MAX {
            self.pauses = if self.relay.as_ref().is_some_and(|tx| tx.send(()).is_ok()) {
                self.pauses + 1
            } else {
                u8::MAX
            };
        }
    }
    fn grant(&mut self, handoff: impl FnOnce() -> bool) -> bool {
        if !self.active || self.locked || self.cancelled || self.granted || !handoff() {
            return false;
        }
        self.granted = true;
        true
    }
    fn finish(&mut self, result: Option<i32>, handled: u8) -> bool {
        if !self.active {
            return false;
        }
        self.active = false;
        self.relay.take();
        let granted = std::mem::take(&mut self.granted);
        if !granted {
            self.locked = true;
            return false;
        }
        match result {
            Some(IDLE) => {
                if self.pauses != 0 && self.pauses != u8::MAX && handled == self.pauses {
                    self.locked = false;
                } else if handled != 0 || self.pauses != 0 {
                    self.locked = true;
                }
                false
            }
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
pub fn run(lock: Option<Exclusive>, mode: Option<&str>, profile: Mode) -> Result<()> {
    let mut trial = if matches!(mode, Some("--cycle-test" | "--split-cycle-test")) {
        Some(Trial::new(std::env::args().skip(2))?)
    } else {
        None
    };
    let mut warm_test = mode == Some("--cycle-test");
    if warm_test && let Some(t) = &mut trial {
        t.include_workspace();
    }
    let mut next_window: Option<Sender<()>> = None;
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
    let mut first_foreground = mode.is_none() && profile == Mode::Regular;
    let mut offer_single = false;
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
            if offer_single {
                binary.offer_single();
            }
            return;
        }
        if testing && Instant::now() >= deadline {
            *flow = ControlFlow::ExitWithCode(1);
            return;
        }
        let mut open = None;
        // An idle checkpoint is valid only after the workspace has actually
        // exited. In particular, wait for the 31st worker acknowledgement too.
        if let Some(t) = trial.as_mut() {
            if warm_test && policy.active && t.closed_count() >= OPENINGS {
                *flow = ControlFlow::WaitUntil(deadline);
            } else {
                match t.advance(Instant::now()) {
                    Ok(Step::Open) if warm_test && t.closed_count() < OPENINGS => {
                        let ok = policy.granted
                            && next_window.take().is_some_and(|tx| tx.send(()).is_ok());
                        *flow = if ok {
                            ControlFlow::WaitUntil(deadline)
                        } else {
                            ControlFlow::ExitWithCode(1)
                        };
                        if !ok {
                            return;
                        }
                    }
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
        }
        match event {
            Event::NewEvents(StartCause::Init) => {
                if !testing {
                    let channel = proxy.clone();
                    tray = desktop::install_menu(move |id| {
                        let _ = channel.send_event(Notice::Choose(id));
                    })
                    .ok();
                    monitored = tray.is_some()
                        && native(json!({"type":"watchPower","on":true}))
                            .is_ok_and(|r| r["ok"] == true);
                    if tray.is_none() || (!monitored && first_foreground) {
                        offer_single = policy.may_offer_single(first_foreground);
                        *flow = ControlFlow::ExitWithCode(1);
                        return;
                    }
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
            #[cfg(target_os = "macos")]
            Event::Reopen { .. } if !testing && !policy.active => {
                open = Some("home".into());
            }
            Event::UserEvent(Notice::Prepared(reply, relay)) => {
                // Failures before permission remain recoverable, but a
                // power or user interruption must still block recovery.
                let allow = policy.grant(|| {
                    tray.as_ref()
                        .is_none_or(|icon| icon.set_visible(false).is_ok())
                });
                if reply.send(allow).is_err() && allow {
                    policy.granted = false;
                } else if allow {
                    policy.relay = relay;
                }
            }
            Event::UserEvent(Notice::Opened(sample)) if warm_test => {
                if !policy.granted
                    || next_window.is_some()
                    || trial
                        .as_mut()
                        .is_some_and(|t| t.observe(sample).and_then(|_| t.sample("open")).is_err())
                {
                    *flow = ControlFlow::ExitWithCode(1);
                    return;
                }
            }
            Event::UserEvent(Notice::Closed(sample, next)) if warm_test => {
                if !policy.granted || next_window.is_some() {
                    *flow = ControlFlow::ExitWithCode(1);
                    return;
                }
                if let Some(t) = &mut trial {
                    if t.observe(sample)
                        .and_then(|_| t.close(Instant::now()))
                        .is_err()
                    {
                        *flow = ControlFlow::ExitWithCode(1);
                        return;
                    }
                    next_window = next;
                    if t.closed_count() < OPENINGS {
                        *flow = ControlFlow::WaitUntil(t.next().unwrap_or(deadline));
                    }
                } else if let Some(tx) = next
                    && tx.send(()).is_err()
                {
                    *flow = ControlFlow::ExitWithCode(1);
                }
            }
            Event::UserEvent(Notice::Finished(Exit {
                code,
                usage,
                handled,
            })) => {
                if !policy.active {
                    return;
                }
                if policy.may_offer_single(first_foreground) {
                    offer_single = true;
                    *flow = ControlFlow::ExitWithCode(1);
                    return;
                }
                first_foreground = false;
                if policy.finish(code, handled) {
                    *flow = if testing {
                        ControlFlow::ExitWithCode(1)
                    } else {
                        ControlFlow::Exit
                    };
                    return;
                }
                if testing {
                    if code != Some(IDLE) || usage.is_some() != warm_test || next_window.is_some() {
                        *flow = ControlFlow::ExitWithCode(1);
                        return;
                    }
                    if let Some(t) = trial.as_mut() {
                        let recorded = match usage {
                            Some(last) => t.exited(last),
                            None => t.close(Instant::now()),
                        };
                        if recorded.is_err() {
                            *flow = ControlFlow::ExitWithCode(1);
                            return;
                        }
                        if let Some(tick) = t.next() {
                            *flow = ControlFlow::WaitUntil(tick);
                        }
                    } else if !warm_test {
                        warm_test = true;
                        open = Some("home".to_owned());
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
                    let _ = icon.set_tooltip(Some(if policy.locked {
                        NOT_READY
                    } else {
                        tooltip(profile)
                    }));
                    if icon.set_visible(true).is_err() {
                        *flow = ControlFlow::ExitWithCode(1);
                        return;
                    }
                }
            }
            Event::UserEvent(Notice::Safety) => {
                policy.pause();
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
                        tooltip(profile)
                    }));
                }
            }
            _ => {}
        }
        if let Some(destination) = open
            && policy.start(&destination)
        {
            let role = match (testing, warm_test, &trial) {
                (false, _, _) => Worker::Window(profile),
                (true, false, None) => Worker::VerifyClose,
                (true, false, Some(_)) => Worker::SplitTrial,
                (true, true, None) => Worker::VerifyRegular,
                (true, true, Some(t)) => {
                    Worker::RegularTrial(if t.closed_count() == 0 { OPENINGS } else { 1 })
                }
            };
            if spawn(binary.clone(), destination, role, proxy.clone()).is_err() {
                let _ = proxy.send_event(Notice::Finished(Exit::default()));
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn post_approval_live_pipe_only_locks_and_synthetic_pipe_only_reopens() {
        for (test, repeating, allowed) in [
            (false, false, vec![(b'L', Supervisor::Pause)]),
            (false, true, vec![]),
            (true, false, vec![]),
            (true, true, vec![(b'N', Supervisor::NextTestWindow)]),
        ] {
            let accepted = (0..=u8::MAX)
                .filter_map(|byte| {
                    Supervisor::after_grant(byte, test, repeating).map(|event| (byte, event))
                })
                .collect::<Vec<_>>();
            assert_eq!(accepted, allowed);
        }
    }
    #[test]
    fn a_failed_tray_handoff_is_not_an_approval_or_a_session_lock() {
        let mut p = Policy::default();
        assert!(p.start("home"));
        assert!(!p.grant(|| false));
        assert!(!p.granted && !p.locked && p.may_offer_single(true));
        p.pause();
        assert!(!p.may_offer_single(true));
        assert!(!p.grant(|| panic!("already interrupted")));
        assert!(!p.finish(None, 0) && p.locked);
    }

    #[test]
    fn recovery_is_only_an_option_before_first_foreground_approval() {
        let mut p = Policy::default();
        assert!(p.may_offer_single(true) && !p.may_offer_single(false));
        assert!(p.start("home") && p.may_offer_single(true));
        p.interrupt();
        assert!(!p.may_offer_single(true));
        p.locked = false;
        assert!(!p.may_offer_single(true));
        let mut active = Policy::default();
        assert!(active.start("home") && active.grant(|| true) && !active.may_offer_single(true));
    }

    #[test]
    fn an_unlocked_worker_cannot_clear_a_later_pause() -> Result<()> {
        for (pauses, handled, allow) in [
            (1, 1, true),
            (2, 2, true),
            (2, 1, false),
            (1, 0, false),
            (1, 2, false),
            (255, 255, false),
        ] {
            let (relay, rx) = mpsc::channel();
            let mut p = Policy::default();
            assert!(p.start("home") && p.grant(|| true));
            p.relay = Some(relay);
            for _ in 0..pauses {
                p.pause();
                rx.try_recv().map_err(|_| "missing pause")?;
                assert!(p.locked && !p.start("home"));
            }
            assert!(!p.finish(Some(IDLE), handled));
            assert_eq!(p.start("home"), allow);
        }
        let mut p = Policy::default();
        assert!(p.start("home") && p.grant(|| true));
        p.pause();
        assert!(!p.finish(Some(IDLE), 1) && !p.start("home"));
        Ok(())
    }
    #[test]
    fn no_duplicate_worker_no_relaunch_on_crash_or_lock() {
        let mut p = Policy::default();
        assert!(!p.start("voice_start"));
        assert!(p.start("voice"));
        assert!(!p.start("agents"));
        assert!(p.grant(|| true));
        assert!(!p.grant(|| true));
        assert!(!p.finish(None, 0));
        assert!(!p.start("home"));
        p.locked = false;
        assert!(p.start("home"));
        p.interrupt();
        assert!(!p.grant(|| true));
        assert!(!p.finish(Some(IDLE), 0));
        assert!(!p.start("home"));
        p.locked = false;
        assert!(p.start("compact") && p.grant(|| true) && p.finish(Some(0), 0));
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
                "--single-cycle-test",
                "--regular-window-test",
                "--regular-window",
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
