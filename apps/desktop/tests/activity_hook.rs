//! The real binary receives synthetic events through pipes in an empty home.
//! No helper configuration, assistant, native window or device is involved.
#![cfg(any(target_os = "macos", target_os = "windows"))]

use moteshift::{
    activity::Watch,
    storage::{Result, local_ref},
    tasks::{Entry, Task},
};
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const FAILED: &str = "synthetic event subprocess failed";

fn invoke(home: &Path, args: &[&str], bytes: &[u8], hold: bool) -> Result<()> {
    let mut child = Command::new(env!("CARGO_BIN_EXE_moteshift-desktop"))
        .arg("--status-hook")
        .args(args)
        .current_dir(home)
        .env("HOME", home)
        .env("LOCALAPPDATA", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| FAILED)?;
    let mut pipe = child.stdin.take().ok_or(FAILED)?;
    if let Err(e) = pipe.write_all(bytes)
        && e.kind() != std::io::ErrorKind::BrokenPipe
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(FAILED);
    }
    if !hold {
        drop(pipe);
    }
    let deadline = Instant::now() + Duration::from_secs(6);
    while child.try_wait().map_err(|_| FAILED)?.is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("command did not close");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output().map_err(|_| FAILED)?;
    assert!(out.status.success() && out.stderr.is_empty() && out.stdout.is_empty());
    Ok(())
}

#[test]
fn hook_is_silent_bounded_and_does_not_open_the_app_or_journal() -> Result<()> {
    let home = std::env::temp_dir().join(format!("moteshift-cli-{}", local_ref()?));
    fs::create_dir(&home).map_err(|_| FAILED)?;
    #[cfg(target_os = "macos")]
    let dir = home.join("Library/Application Support/MoteShift");
    #[cfg(target_os = "windows")]
    let dir = home.join("MoteShift");
    let body = br#"{"session_id":"fake-1","hook_event_name":"Stop","prompt":"synthetic-only"}"#;
    invoke(&home, &["claude"], body, false)?;
    assert!(!dir.exists());
    fs::create_dir_all(&dir).map_err(|_| FAILED)?;
    let mut w = Watch::open(&dir)?;
    let t = Task {
        id: "example".into(),
        since: 1,
        revision: 1,
        entry: Entry {
            provider: "claude".into(),
            reference: "fake-1".into(),
            project: "test".into(),
            instance: "local".into(),
            title: "no user data".into(),
            state: "unknown".into(),
        },
    };
    w.enroll(&t, &moteshift::activity::Shutoff::default(), 0, "fixture")?;
    for args in [&[][..], &["other"], &["dsh"], &["claude", "extra"]] {
        invoke(&home, args, body, false)?;
        assert!(w.hint(&t).is_some_and(|h| h.kind.is_none()));
    }
    invoke(&home, &["claude"], body, true)?;
    assert!(w.hint(&t).is_some_and(|h| h.kind.is_none()));
    invoke(&home, &["claude"], body, false)?;
    assert_eq!(w.hint(&t).ok_or(FAILED)?.kind, Some("stopped"));
    drop(w);
    invoke(&home, &["claude"], body, false)?;
    assert!(!dir.join("state.sqlite3").exists() && !dir.join("resident.lock").exists());
    fs::remove_dir_all(&home).map_err(|_| FAILED)
}
