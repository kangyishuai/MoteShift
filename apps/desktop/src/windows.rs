//! A delayed OS destruction notification can name an ID already reused by
//! another window. The platform keeps a token on the exact native instance.
use crate::session::native;
use moteshift::storage::{Result, local_ref};
use serde_json::json;
use std::ops::Deref;
use tao::window::Window;

pub struct Owned {
    window: Window,
    address: String,
    token: String,
}

impl Owned {
    pub fn new(window: Window) -> Result<Self> {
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
        let address = handle.to_string();
        let token = format!("{:016x}", local_ref()?);
        if native(json!({"type":"windowLife","op":"begin","owner":address,"token":token}))?["live"]
            != true
        {
            return Err("无法核对窗口实例");
        }
        Ok(Self {
            window,
            address,
            token,
        })
    }
    fn check(&self, token: &str) -> bool {
        native(json!({"type":"windowLife","op":"check","owner":self.address,"token":token}))
            .is_ok_and(|v| v["live"] == true)
    }
    pub fn live(&self) -> bool {
        self.check(&self.token)
    }
    pub fn verify(&self) -> Result<()> {
        let other = if self.token == "0000000000000001" {
            "0000000000000002"
        } else {
            "0000000000000001"
        };
        if !self.live() || self.check(other) {
            return Err("窗口实例未隔离");
        }
        Ok(())
    }
}
impl Deref for Owned {
    type Target = Window;
    fn deref(&self) -> &Window {
        &self.window
    }
}
impl Drop for Owned {
    fn drop(&mut self) {
        let _ =
            native(json!({"type":"windowLife","op":"end","owner":self.address,"token":self.token}));
    }
}
