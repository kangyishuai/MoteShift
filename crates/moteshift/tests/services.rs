//! Offline endpoint tests. All listeners are on ephemeral loopback ports.
use moteshift::{
    config::{Boundary, Preferences, Service},
    services::{Cancel, Transfer, wav},
};
use std::{
    io::{Read, Write},
    net::TcpListener,
    time::Duration,
};

type Test = Result<(), Box<dyn std::error::Error>>;

fn mock(response: String) -> std::io::Result<(Service, std::thread::JoinHandle<Vec<u8>>)> {
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let mut service = Preferences::default().services.remove(0);
    service.url = format!("http://{}/recognize", listener.local_addr()?);
    service.timeout_secs = 4;
    listener.set_nonblocking(true)?;
    let recording = std::thread::spawn(move || {
        let started = std::time::Instant::now();
        let mut stream = loop {
            if let Ok((client, _)) = listener.accept() {
                break client;
            }
            if started.elapsed() > Duration::from_secs(5) {
                return vec![];
            }
            std::thread::sleep(Duration::from_millis(5));
        };
        // The listener polls for cancellation. Accepted sockets can inherit
        // that mode on Windows. Wait for the complete request on every OS.
        if stream.set_nonblocking(false).is_err()
            || stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .is_err()
            || stream
                .set_write_timeout(Some(Duration::from_secs(2)))
                .is_err()
        {
            return vec![];
        }
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 4096];
        while let Ok(n) = stream.read(&mut chunk) {
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..n]);
            if let Some(header) = bytes.windows(4).position(|s| s == b"\r\n\r\n") {
                let text = String::from_utf8_lossy(&bytes[..header]).to_lowercase();
                let length = text
                    .lines()
                    .find_map(|s| s.strip_prefix("content-length: "))
                    .and_then(|s| s.parse::<usize>().ok())
                    .unwrap_or(0);
                if bytes.len() >= header + 4 + length {
                    break;
                }
            }
            if bytes.len() > 4 * 1024 * 1024 {
                break;
            }
        }
        let _ = stream.write_all(response.as_bytes());
        bytes
    });
    Ok((service, recording))
}

fn http(text: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
        text.len()
    )
}

#[test]
fn partial_last_frame_survives_http_and_result_is_only_text() -> Test {
    for samples in [80, 160, 240, 320, 60480] {
        let (service, rx) = mock(http(
            r#"{"text":"不要推送 Git 0.05","command":"must remain data"}"#,
        ))?;
        let mut pcm = vec![0; samples * 2];
        pcm[0] = 1;
        pcm[samples * 2 - 1] = 121;
        let attempt = Cancel::default();
        let t = Transfer {
            service: &service,
            allowed: Boundary::Local,
            key: None,
            cancel: &attempt,
        };
        let text = t.transcribe(&pcm, &[])?;
        assert_eq!(text, "不要推送 Git 0.05");
        let req = rx.join().map_err(|_| "mock")?;
        let block = wav(&pcm)?;
        let first = req
            .windows(4)
            .position(|v| v == b"RIFF")
            .ok_or("no wave part")?;
        assert_eq!(block.len(), 44 + samples * 2);
        assert_eq!(&req[first..first + block.len()], block.as_slice());
        assert!(!String::from_utf8_lossy(&req).contains("hotwords"));
    }
    Ok(())
}

#[test]
fn untrusted_redirect_never_receives_the_body_or_credential() -> Test {
    for code in [307, 308] {
        let sink = TcpListener::bind(("127.0.0.1", 0))?;
        sink.set_nonblocking(true)?;
        let (service, source) = mock(format!(
            "HTTP/1.1 {code} Redirect\r\nLocation: http://{}/sink\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            sink.local_addr()?
        ))?;
        let attempt = Cancel::default();
        let t = Transfer {
            service: &service,
            allowed: Boundary::Local,
            key: Some("test-only-key"),
            cancel: &attempt,
        };
        assert!(t.transcribe(&[1, 2], &["demo".into()]).is_err());
        let first = source.join().map_err(|_| "mock")?;
        assert!(String::from_utf8_lossy(&first).contains("test-only-key"));
        assert_eq!(
            sink.accept().err().map(|e| e.kind()),
            Some(std::io::ErrorKind::WouldBlock)
        );
    }
    Ok(())
}

#[test]
fn cancelled_or_disallowed_transfer_does_not_open_a_socket() -> Test {
    let sink = TcpListener::bind(("127.0.0.1", 0))?;
    sink.set_nonblocking(true)?;
    let mut service = Preferences::default().services.remove(0);
    service.url = format!("http://{}/", sink.local_addr()?);
    let cancel = Cancel::default();
    cancel.stop();
    let t = Transfer {
        service: &service,
        allowed: Boundary::Local,
        key: None,
        cancel: &cancel,
    };
    assert!(t.transcribe(&[1, 2], &[]).is_err());
    service.boundary = Boundary::Cloud;
    let other = Cancel::default();
    let t = Transfer {
        service: &service,
        allowed: Boundary::Local,
        key: None,
        cancel: &other,
    };
    assert!(t.transcribe(&[1, 2], &[]).is_err());
    assert_eq!(
        sink.accept().err().map(|e| e.kind()),
        Some(std::io::ErrorKind::WouldBlock)
    );
    Ok(())
}

#[test]
fn provider_content_cannot_invoke_tools() -> Test {
    let (mut service, server) = mock(http(
        r#"{"choices":[{"message":{"content":"<script>text</script>"}}]}"#,
    ))?;
    service.kind = "llm".into();
    service.model = "synthetic".into();
    let cancel = Cancel::default();
    let t = Transfer {
        service: &service,
        allowed: Boundary::Local,
        key: None,
        cancel: &cancel,
    };
    assert_eq!(t.rewrite("original", "correct")?, "<script>text</script>");
    let bytes = server.join().map_err(|_| "mock")?;
    let input = String::from_utf8_lossy(&bytes);
    assert!(!input.contains("\"tools\""));
    assert!(input.contains("original"));
    Ok(())
}
