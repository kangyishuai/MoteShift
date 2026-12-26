//! MoteShift desktop host. A closed settings window releases its WebView.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(any(target_os = "macos", target_os = "windows", test))]
mod actions;
#[cfg(any(target_os = "macos", windows, test))]
mod audio_inventory;
#[cfg(any(target_os = "macos", windows, test))]
mod build_info;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod cable;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod compact;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod desktop;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod idle;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
mod inbox;
#[cfg(any(target_os = "macos", windows, test))]
mod inventory;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod keys;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod media;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod peer;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod players;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod pointer;
#[cfg(windows)]
mod raw_input;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod resident;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
mod selection;
#[cfg(any(target_os = "macos", target_os = "windows", test))]
mod session;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod targets;
#[cfg(any(target_os = "macos", target_os = "windows"))]
mod windows;

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn main() {
    if let Err(e) = desktop::launch() {
        eprintln!("MoteShift: {e}");
        std::process::exit(1);
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn main() {
    eprintln!("MoteShift requires macOS or Windows.");
    std::process::exit(2);
}
