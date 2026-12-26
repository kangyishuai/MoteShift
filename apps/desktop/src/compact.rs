//! Separate foreground panel. Navigation never approves a task. Optional
//! standby requires a second action here, then a physical remote press.
use crate::{
    media::{Media, Stage},
    session::{Session, native},
};
use moteshift::storage::{Result, local_ref};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use tao::{
    dpi::LogicalSize,
    event::{ElementState, WindowEvent},
    event_loop::EventLoopWindowTarget,
    keyboard::KeyCode,
    window::{Window, WindowBuilder, WindowId},
};

const PAGES: [(&str, &str); 5] = [
    ("windows", "切窗口"),
    ("voice", "语音"),
    ("agents", "助手"),
    ("peer", "双机"),
    ("home", "主页"),
];
const ERROR: &str = "无法打开前台轻面板，请从菜单直接选择功能";

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Stay,
    Arm,
    /// Explicit user dismissal, including Escape or cancel.
    Close,
    /// An external teardown must not request a sound-check status read.
    Interrupted,
    Open(&'static str),
}

#[derive(Default)]
struct Navigation {
    selection: usize,
    since: Option<Instant>,
    held: Option<(KeyCode, Instant)>,
    modified: bool,
    blocked: bool,
}
impl Navigation {
    fn focus(&mut self, focused: bool, now: Instant) {
        self.since = focused.then_some(now);
        self.held = None;
        self.modified = false;
        self.blocked = false;
    }

    fn interrupt_press(&mut self) {
        if self.held.take().is_some() {
            self.blocked = true;
        }
    }
    fn edge(&mut self, key: KeyCode, down: bool, now: Instant) -> Outcome {
        if self.modified || self.since.is_none_or(|at| now < at) {
            self.held = None;
            return Outcome::Stay;
        }
        if down {
            if self.held.is_some() {
                self.held = None;
                self.blocked = true;
            } else if !self.blocked {
                self.held = Some((key, now));
            }
            return Outcome::Stay;
        }
        if self.blocked {
            self.blocked = false;
            return Outcome::Stay;
        }
        let Some((start, at)) = self.held.take() else {
            return Outcome::Stay;
        };
        if key != start || now.saturating_duration_since(at) > Duration::from_secs(2) {
            return Outcome::Stay;
        }
        match key {
            KeyCode::ArrowLeft | KeyCode::ArrowUp => {
                self.selection = (self.selection + PAGES.len() - 1) % PAGES.len()
            }
            KeyCode::ArrowDown | KeyCode::ArrowRight | KeyCode::Tab => {
                self.selection = (self.selection + 1) % PAGES.len()
            }
            KeyCode::Enter | KeyCode::NumpadEnter | KeyCode::Space => {
                return Outcome::Open(PAGES[self.selection].0);
            }
            KeyCode::Escape => return Outcome::Close,
            _ => {}
        }
        Outcome::Stay
    }
}

struct Standby {
    seconds: u64,
    epoch: u64,
    job: Option<String>,
    stage: Option<Stage>,
    pressed: Option<usize>,
}
impl Standby {
    // Each physical control keeps its role even across the final PCM callback.
    fn selected(&self) -> usize {
        match self.stage {
            None => 0,
            Some(Stage::Review) => 2,
            Some(Stage::Ended) => 3,
            _ => 1,
        }
    }
    fn choose(&self, index: usize) -> Outcome {
        if index == 1 {
            return Outcome::Close;
        }
        if index != self.selected() {
            return Outcome::Stay;
        }
        match index {
            0 => Outcome::Arm,
            2 | 3 => Outcome::Open("voice"),
            _ => Outcome::Stay,
        }
    }
    fn release(&mut self) -> Outcome {
        self.pressed
            .take()
            .map_or(Outcome::Stay, |v| self.choose(v))
    }
    fn caption(&self) -> (&'static str, &'static str, &'static str) {
        match self.stage {
            None => (
                "轻遥    ·    等下一句",
                "确认后核对遥控器。请保持这个面板在前台。",
                match self.seconds {
                    900 => "开始等待 15 分钟",
                    3600 => "开始等待 1 小时",
                    _ => "开始等待 25 小时",
                },
            ),
            Some(Stage::Connecting) => ("正在核对遥控器", "请稍等，蓝牙就绪后再开口。", "取消等待"),
            Some(Stage::Ready) => (
                "等待语音键    ·    仅收一段",
                "按住遥控器语音键说话，松开后先留在本机。",
                "取消等待",
            ),
            Some(Stage::Starting) => (
                "已收到语音键    ·    等待声音",
                "准备接收第一帧，松开语音键结束。",
                "取消本段",
            ),
            Some(Stage::Hearing) => (
                "正在听    ·    遥控器麦克风",
                "说完松开，录音只在本机内存中保留。",
                "取消本段",
            ),
            Some(Stage::Review) => (
                "收到一段声音    ·    尚未发送",
                "保留 5 分钟。失焦、关闭和超时会清除本段。",
                "核对识别服务",
            ),
            Some(Stage::Ended) => (
                "等待已结束    ·    没有发送声音",
                "请检查连接、身份与蓝牙权限，再重新开始。",
                "返回语音草稿",
            ),
        }
    }
}

pub struct Panel {
    window: crate::windows::Owned,
    epoch: String,
    nav: Navigation,
    standby: Option<Standby>,
    warning: Option<&'static str>,
}

impl Panel {
    fn handle(window: &Window) -> usize {
        #[cfg(target_os = "macos")]
        let handle = {
            use tao::platform::macos::WindowExtMacOS;
            window.ns_window() as usize
        };
        #[cfg(target_os = "windows")]
        let handle = {
            use tao::platform::windows::WindowExtWindows;
            window.hwnd() as usize
        };
        handle
    }
    pub fn open<M: 'static>(
        target: &EventLoopWindowTarget<M>,
        scale: u16,
        visible: bool,
    ) -> Result<Self> {
        let epoch = format!("{:016x}", local_ref()?);
        let factor = f64::from(scale.clamp(90, 200)) / 100.;
        let size = LogicalSize::new(472. * factor, 156. * factor);
        let window = WindowBuilder::new()
            .with_title("轻遥  ·  前台轻面板")
            .with_resizable(false)
            .with_maximizable(false)
            .with_minimizable(false)
            .with_inner_size(size)
            .with_visible(false)
            .with_focused(false)
            .build(target)
            .map_err(|_| ERROR)?;
        let handle = Self::handle(&window);
        let mut panel = Self {
            window: crate::windows::Owned::new(window)?,
            epoch,
            nav: Navigation::default(),
            standby: None,
            warning: None,
        };
        let labels = PAGES.map(|(_, title)| title);
        let result = native(
            json!({"type":"compactBuild","owner":handle.to_string(),"token":panel.epoch,"labels":labels}),
        )?;
        if result["count"].as_u64() != Some(PAGES.len() as u64) {
            return Err(ERROR);
        }
        panel.paint()?;
        if visible {
            panel.window.set_visible(true);
            panel.window.set_focus();
            if panel.front() {
                panel.nav.focus(true, Instant::now());
                panel.paint()?;
            }
        }
        Ok(panel)
    }
    fn front(&self) -> bool {
        let armed = self.standby.as_ref().is_some_and(|w| w.job.is_some());
        native(json!({"type":"compactState","token":self.epoch}))
            .is_ok_and(|r| r["front"] == true && (!armed || r["interrupted"] == false))
    }
    pub fn live(&self) -> bool {
        self.window.live()
    }
    pub fn id(&self) -> WindowId {
        self.window.id()
    }
    pub fn interrupt_press(&mut self) {
        self.nav.interrupt_press();
        if let Some(wait) = self.standby.as_mut() {
            wait.pressed = None;
        }
    }
    pub fn warn(&mut self) {
        self.warning = Some("主窗口未能打开。可再试，或从托盘退出并重启。");
        self.window.set_visible(true);
        self.window.set_focus();
        let _ = self.paint();
    }
    pub fn show(&self) {
        self.window.set_visible(true);
        self.window.set_focus();
    }

    pub fn offer(&mut self, seconds: u64, epoch: u64) -> Result<()> {
        self.nav.selection = 0;
        self.nav.held = None;
        self.standby = Some(Standby {
            seconds,
            epoch,
            job: None,
            stage: None,
            pressed: None,
        });
        self.paint()
    }
    pub fn arm(&mut self, media: &mut Media, session: &Session) -> Result<()> {
        if !native(json!({"type":"compactState","token":self.epoch,"claim":true}))
            .is_ok_and(|r| r["front"] == true && r["interrupted"] == false)
        {
            return Err("请先回到轻面板");
        }
        let Some(wait) = self.standby.as_mut().filter(|v| v.stage.is_none()) else {
            return Err(ERROR);
        };
        match media.standby(session, wait.seconds, wait.epoch) {
            Ok(job) => {
                wait.job = Some(job);
                wait.stage = Some(Stage::Connecting);
            }
            Err(_) => wait.stage = Some(Stage::Ended),
        }
        self.paint()
    }
    pub fn check(&mut self, media: &Media) -> Result<()> {
        let Some(w) = self.standby.as_mut() else {
            return Ok(());
        };
        let Some(job) = w.job.as_deref() else {
            return Ok(());
        };
        let stage = media.standby_state(job);
        if w.stage != Some(stage) {
            w.stage = Some(stage);
            self.paint()?;
        }
        if !self.front() {
            return Err("面板已失焦");
        }
        Ok(())
    }
    pub fn cancel(&mut self, media: &mut Media, session: &Session) {
        if let Some(w) = self.standby.take()
            && let Some(job) = w.job
        {
            media.cancel_standby(session, &job);
        }
    }
    pub fn transfer(&self, window: &Window, media: &Media) -> bool {
        let Some(w) = self.standby.as_ref() else {
            return false;
        };
        let Some(job) = w.job.as_deref() else {
            return false;
        };
        if w.epoch != media.gate.epoch() || media.standby_state(job) != Stage::Review {
            return false;
        }
        native(json!({"type":"compactState","token":self.epoch,"into":Self::handle(window).to_string()}))
            .is_ok_and(|r|r["moved"]==true)
    }
    pub fn standby_panel(&self) -> bool {
        self.standby.is_some()
    }
    fn paint(&self) -> Result<()> {
        let active = self.nav.since.is_some() && self.front();
        let hint = if active {
            self.warning
                .unwrap_or("方向键选择 · 松开 OK 打开 · Esc 收起")
        } else {
            "请先点面板获得焦点，原按键仍可能作用于其他窗口"
        };
        let (title, help, action) = self.standby.as_ref().map(Standby::caption).unwrap_or((
            "轻遥    ·    仅控制本机",
            hint,
            "",
        ));
        let selected = self
            .standby
            .as_ref()
            .map_or(self.nav.selection, Standby::selected);
        let info = native(json!({"type":"compactPaint","token":self.epoch,
            "title":if active{title}else{"轻遥    ·    前台操作已暂停"},
            "hint":if active{self.warning.unwrap_or(help)}else{hint},"action":action,
            "selected":selected,"enabled":active}))?;
        if info["selected"].as_u64() != Some(selected as u64) {
            return Err(ERROR);
        }
        Ok(())
    }
    pub fn event(&mut self, event: &WindowEvent<'_>) -> Outcome {
        let now = Instant::now();
        let mut outcome = Outcome::Stay;
        match event {
            WindowEvent::Focused(focus) => {
                // Win32 may transfer keyboard focus to one of our own buttons.
                // Always discard held keys, but keep the active root clickable.
                if !*focus || self.nav.since.is_none() {
                    self.nav
                        .focus(*focus || (cfg!(windows) && self.front()), now);
                }
            }
            WindowEvent::CloseRequested => return Outcome::Close,
            WindowEvent::Destroyed => return Outcome::Interrupted,
            WindowEvent::ModifiersChanged(mods) => {
                self.nav.modified = !mods.is_empty();
                if self.nav.modified {
                    self.nav.held = None;
                }
                return Outcome::Stay;
            }
            WindowEvent::KeyboardInput {
                event,
                is_synthetic,
                ..
            } => {
                if *is_synthetic {
                    self.nav.held = None;
                    return Outcome::Stay;
                }
                if event.repeat {
                    return Outcome::Stay;
                }
                if !self.front() {
                    self.nav.focus(false, now);
                } else {
                    if event.state == ElementState::Pressed
                        && let Some(w) = self.standby.as_mut()
                    {
                        w.pressed = Some(w.selected());
                    }
                    outcome = self.nav.edge(
                        event.physical_key,
                        event.state == ElementState::Pressed,
                        now,
                    );
                }
            }
            WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => {}
            _ => return Outcome::Stay,
        }
        if let Some(wait) = self.standby.as_mut() {
            self.nav.selection = 0;
            if self.nav.since.is_none() && wait.job.is_some() {
                return Outcome::Interrupted;
            }
            if matches!(outcome, Outcome::Open(_)) {
                return wait.release();
            }
        }
        if outcome == Outcome::Stay && self.paint().is_err() {
            return Outcome::Interrupted;
        }
        outcome
    }
    pub fn click(&self, r: &Value) -> Outcome {
        if r["type"] == "compactPick"
            && r["token"] == self.epoch
            && self.standby.is_some()
            && r["index"] == 1
        {
            return Outcome::Close;
        }
        if r["type"] == "compactPick"
            && r["token"] == self.epoch
            && self.nav.held.is_none()
            && self.nav.since.is_some()
            && !self.nav.modified
            && !self.nav.blocked
            && let Some(i) = r["index"].as_u64().and_then(|v| usize::try_from(v).ok())
            && let Some((key, _)) = PAGES.get(i)
            && self.front()
        {
            if let Some(w) = &self.standby {
                return w.choose(i);
            }
            return Outcome::Open(key);
        }
        Outcome::Stay
    }
    pub fn verify(&mut self) -> Result<()> {
        self.window.verify()?;
        if self.event(&WindowEvent::CloseRequested) != Outcome::Close
            || self.event(&WindowEvent::Destroyed) != Outcome::Interrupted
        {
            return Err("未区分手动关闭与窗口销毁");
        }
        for i in 0..PAGES.len() {
            self.nav.selection = i;
            self.paint()?;
        }
        self.offer(900, 0)?;
        for stage in [
            Stage::Connecting,
            Stage::Ready,
            Stage::Starting,
            Stage::Hearing,
            Stage::Review,
            Stage::Ended,
        ] {
            if let Some(w) = self.standby.as_mut() {
                w.stage = Some(stage);
            }
            self.paint()?;
        }
        if self.front()
            || self.click(&json!({"type":"compactPick","token":"expired","index":0}))
                != Outcome::Stay
        {
            return Err("隐藏轻面板意外激活");
        }
        Ok(())
    }
}
impl Drop for Panel {
    fn drop(&mut self) {
        let _ = native(json!({"type":"compactEnd","token":self.epoch}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancel_survives_last_frame_and_stale_review_cannot_arm() {
        let mut w = Standby {
            seconds: 900,
            epoch: 0,
            job: None,
            stage: None,
            pressed: None,
        };
        assert_eq!(w.choose(0), Outcome::Arm);
        w.stage = Some(Stage::Hearing);
        w.pressed = Some(w.selected());
        w.stage = Some(Stage::Review);
        assert_eq!(w.release(), Outcome::Close);
        assert_eq!(w.choose(1), Outcome::Close);
        assert_eq!(w.choose(0), Outcome::Stay);
        assert_eq!(w.choose(2), Outcome::Open("voice"));
        w.pressed = Some(w.selected());
        w.stage = Some(Stage::Ended);
        assert_eq!(w.release(), Outcome::Stay);
        assert_eq!(w.choose(1), Outcome::Close);
    }
    #[test]
    fn replacement_during_a_press_does_not_complete_an_old_selection() {
        let now = Instant::now();
        let mut nav = Navigation::default();
        nav.focus(true, now);
        assert_eq!(nav.edge(KeyCode::Enter, true, now), Outcome::Stay);
        nav.interrupt_press();
        assert_eq!(nav.edge(KeyCode::Enter, false, now), Outcome::Stay);
        nav.edge(KeyCode::Enter, true, now);
        assert_eq!(
            nav.edge(KeyCode::Enter, false, now),
            Outcome::Open("windows")
        );
    }
    #[test]
    fn foreground_only_release_once_and_disarm_on_focus_loss() {
        use KeyCode::{ArrowLeft, Enter, Escape};
        let start = Instant::now();
        let mut nav = Navigation::default();
        nav.focus(true, start);
        assert_eq!(nav.edge(Enter, false, start), Outcome::Stay);
        nav.edge(Enter, true, start + Duration::from_millis(100));
        assert_eq!(
            nav.edge(Enter, false, start + Duration::from_millis(300)),
            Outcome::Open("windows")
        );
        let now = start + Duration::from_secs(1);
        assert_eq!(nav.edge(Enter, false, now), Outcome::Stay);
        assert_eq!(nav.edge(ArrowLeft, true, now), Outcome::Stay);
        assert_eq!(nav.edge(ArrowLeft, false, now), Outcome::Stay);
        assert_eq!(nav.selection, 4);
        assert_eq!(nav.edge(Enter, true, now), Outcome::Stay);
        assert_eq!(nav.edge(Enter, false, now), Outcome::Open("home"));
        assert_eq!(nav.edge(Enter, false, now), Outcome::Stay);
        nav.edge(Enter, true, now);
        nav.focus(false, now);
        assert_eq!(nav.edge(Enter, false, now), Outcome::Stay);
        nav.focus(true, now);
        let tick = now + Duration::from_secs(1);
        nav.edge(Enter, true, tick);
        assert_eq!(
            nav.edge(Enter, false, tick + Duration::from_secs(3)),
            Outcome::Stay
        );
        nav.edge(Escape, true, tick);
        assert_eq!(nav.edge(Escape, false, tick), Outcome::Close);
    }
}
