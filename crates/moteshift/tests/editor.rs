//! Interoperability with the actual local editor receiver and a fake UI.
//! No IDE, clipboard, user workspace, external service or listener is reused.
use moteshift::services::{
    Cancel,
    editor::{self, Outcome},
};
use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};
type Test = Result<(), Box<dyn std::error::Error>>;

struct Fixture(Child);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn rust_sender_and_editor_receiver_agree_on_the_single_preview_boundary() -> Test {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for (mode, expected) in [
        ("stage", "inserted-once-and-undone"),
        ("cancel", "discarded"),
    ] {
        let mut fixture = Fixture(
            Command::new("node")
                .current_dir(&root)
                .env_remove("NODE_OPTIONS")
                .env_remove("NODE_PATH")
                .args(["tests/vscode/bridge.js", mode])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()?,
        );
        let pipe = fixture.0.stdout.take().ok_or("missing fixture output")?;
        let (tx, rx) = mpsc::sync_channel(2);
        let reader = std::thread::spawn(move || {
            for value in BufReader::new(pipe).lines().take(2).map_while(Result::ok) {
                if tx.send(value).is_err() {
                    break;
                }
            }
        });
        let code = rx.recv_timeout(Duration::from_secs(12))?;
        let permit = Cancel::default();
        let editor =
            editor::ticket(&code)?.connect(&permit, Instant::now() + Duration::from_secs(8))?;
        let location = editor.location().clone();
        assert_eq!(location.name, "本地说明.txt");
        assert_eq!(
            (location.version, location.line, location.column),
            (6, 1, 5)
        );
        if mode == "cancel" {
            permit.stop();
        }
        let outcome = editor.stage(&location, "不要改 Git 0.05\r\n第二行🌱");
        assert_eq!(
            outcome,
            if mode == "cancel" {
                Outcome::NotSent
            } else {
                Outcome::Staged
            }
        );
        assert_eq!(rx.recv_timeout(Duration::from_secs(12))?, expected);
        reader.join().map_err(|_| "report thread")?;
        let deadline = Instant::now() + Duration::from_secs(4);
        loop {
            if let Some(status) = fixture.0.try_wait()? {
                assert!(status.success());
                break;
            }
            if Instant::now() >= deadline {
                return Err("editor did not stop".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    Ok(())
}
