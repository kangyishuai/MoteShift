//! A separate, native foreground panel. It can only navigate to a page.
//! Its controls do not subscribe to global input, type or confirm actions.
use crate::session::native;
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
    Close,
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

pub struct Panel {
    window: Window,
    epoch: String,
    nav: Navigation,
    warning: Option<&'static str>,
}

impl Panel {
    pub fn open<M: 'static>(
        target: &EventLoopWindowTarget<M>,
        scale: u16,
        visible: bool,
    ) -> Result<Self> {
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
        let epoch = format!("{:016x}", local_ref()?);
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
        let mut panel = Self {
            window,
            epoch,
            nav: Navigation::default(),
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
        native(json!({"type":"compactState","token":self.epoch})).is_ok_and(|r| r["front"] == true)
    }
    pub fn id(&self) -> WindowId {
        self.window.id()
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

    fn paint(&self) -> Result<()> {
        let active = self.nav.since.is_some() && self.front();
        let hint = if active {
            self.warning
                .unwrap_or("方向键选择 · 松开 OK 打开 · Esc 收起")
        } else {
            "请先点面板获得焦点，原按键仍可能作用于其他窗口"
        };
        let info = native(json!({"type":"compactPaint","token":self.epoch,
            "title":if active{"轻遥    ·    仅控制本机"}else{"轻遥    ·    前台操作已暂停"},
            "hint":hint,"selected":self.nav.selection,"enabled":active}))?;
        if info["selected"].as_u64() != Some(self.nav.selection as u64) {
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
            WindowEvent::CloseRequested | WindowEvent::Destroyed => return Outcome::Close,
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
        if outcome == Outcome::Stay && self.paint().is_err() {
            return Outcome::Close;
        }
        outcome
    }
    pub fn click(&self, r: &Value) -> Outcome {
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
            return Outcome::Open(key);
        }
        Outcome::Stay
    }
    pub fn verify(&mut self) -> Result<()> {
        for i in 0..PAGES.len() {
            self.nav.selection = i;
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
