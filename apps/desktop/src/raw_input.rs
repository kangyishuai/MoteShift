//! Windows Raw Input ownership is process-wide. The desktop and the
//! lightweight host use window events, not Tao's device stream.
use crate::session::native;
use moteshift::storage::Result;
use serde_json::json;
use tao::event_loop::{DeviceEventFilter, EventLoop};

fn available() -> Result<bool> {
    native(json!({"type":"practiceSlot"}))?["available"]
        .as_bool()
        .ok_or("未确认当前程序的键盘登记状态")
}

/// Call once after installing the UI thread's native callback, before
/// creating a tray, web content or a practice observer.
pub(crate) fn configure<T: 'static>(events: &EventLoop<T>, testing: bool) -> Result<()> {
    let before = if testing { Some(available()?) } else { None };
    // Always means filter out device events, including while focused.
    // Do not repeat this at focus changes or when a trial starts.
    events.set_device_event_filter(DeviceEventFilter::Always);
    if let Some(free) = before {
        verify_idle()?;
        eprintln!("Raw Input self-test: keyboard slot before filter free={free}, after=true");
    }
    Ok(())
}

/// Check the process registration table only, never enumerate hardware.
pub(crate) fn verify_idle() -> Result<()> {
    if !available()? {
        return Err("当前程序的键盘登记仍被占用");
    }
    Ok(())
}
