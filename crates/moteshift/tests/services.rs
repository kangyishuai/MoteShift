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
    timed_mock(response, Duration::ZERO, Duration::ZERO)
}

fn timed_mock(
    response: String,
    wait_headers: Duration,
    wait_body: Duration,
) -> std::io::Result<(Service, std::thread::JoinHandle<Vec<u8>>)> {
    let (headers, body) = response.split_once("\r\n\r\n").unwrap_or((&response, ""));
    binary_mock(
        headers.to_string(),
        body.as_bytes().to_vec(),
        wait_headers,
        wait_body,
        None,
    )
}

fn binary_mock(
    headers: String,
    body: Vec<u8>,
    wait_headers: Duration,
    wait_body: Duration,
    cancel_at_response: Option<Cancel>,
) -> std::io::Result<(Service, std::thread::JoinHandle<Vec<u8>>)> {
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
        if let Some(stop) = cancel_at_response {
            stop.stop();
        }
        std::thread::sleep(wait_headers);
        let _ = stream.write_all(format!("{headers}\r\n\r\n").as_bytes());
        std::thread::sleep(wait_body);
        let _ = stream.write_all(&body);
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

#[test]
fn mapped_form_and_nested_response_are_bounded_and_do_not_execute() -> Test {
    use moteshift::{config::Fields, services::extract_result};
    let (mut service, observed) = mock(http(
        r#"{"data":[{"words":"保持 0.05"}],"sample_rate":16000}"#,
    ))?;
    let mut fields = Fields {
        file: "audio_file".into(),
        language: "zh".into(),
        hints: "prompt".into(),
        request_json: false,
        result: "/data/0/words".into(),
    };
    service.mapping = Some(fields.clone());
    let cancel = Cancel::default();
    let response = Transfer {
        service: &service,
        allowed: Boundary::Local,
        cancel: &cancel,
        key: None,
    }
    .transcribe(&[1, 0, 2, 0], &["Git".into()])?;
    assert_eq!(response, "保持 0.05");
    let request = observed.join().map_err(|_| "mock")?;
    let body = String::from_utf8_lossy(&request);
    assert!(
        body.contains("name=\"audio_file\"")
            && body.contains("name=\"prompt\"")
            && body.contains("name=\"language\"")
    );
    assert!(!body.contains("response_format") && !body.contains("name=\"hotwords\""));
    for bad in [
        r#"{"text":"unrelated"}"#,
        r#"{"data":[{"words":"ok","error":"bad"}]}"#,
        r#"{"data":[{"words":"ok","sample_rate":48000}]}"#,
        r#"{"data":[{"words":"ok","words":"different"}]}"#,
        r#"{"data":[{"words":"ok","w\u006frds":"different"}]}"#,
        r#"{"error":"invalid","error":null,"data":[{"words":"ok"}]}"#,
        r#"{"data":[{"words":true}]}"#,
        r#"{"data":[{"words":" "}]} "#,
        r#"{"data":[{"words":"x"}],"channels":2}"#,
        r#"{"data":[{"words":"x"}],"sample_rate":8000}"#,
        r#"{"data":[{"words":"x"}],"error":"failed"}"#,
    ] {
        assert!(extract_result(&service, bad.as_bytes()).is_err());
    }
    for key in ["x\r\nX-A: 1", "model", "a/b", "../cmd", ""] {
        fields.file = key.into();
        assert!(fields.check("asr").is_err());
    }
    fields.file = "speech".into();
    for path in ["$.text", "/a//b", "/../text", "/run()", "/d/*", ""] {
        fields.result = path.into();
        assert!(fields.check("asr").is_err());
    }
    Ok(())
}

#[test]
fn bad_keys_quota_and_silent_probe_do_not_disclose_provider_content() -> Test {
    for (status, needle) in [
        (401, "未授权"),
        (403, "未授权"),
        (429, "额度"),
        (502, "未成功"),
    ] {
        let (service, rx) = mock(format!(
            "HTTP/1.1 {status} Error\r\nContent-Length: 11\r\nConnection: close\r\n\r\nsecret-data"
        ))?;
        let attempt = Cancel::default();
        let t = Transfer {
            service: &service,
            allowed: Boundary::Local,
            key: Some("fake"),
            cancel: &attempt,
        };
        let error = t.test_format().err().ok_or("no error")?;
        assert!(error.contains(needle) && !error.contains("secret-data"));
        let bytes = rx.join().map_err(|_| "mock")?;
        let first = bytes
            .windows(4)
            .position(|s| s == b"RIFF")
            .ok_or("no wave")?;
        let expected = wav(&[0; 16000])?;
        assert_eq!(
            bytes.get(first..first + expected.len()),
            Some(expected.as_slice())
        );
        assert!(!String::from_utf8_lossy(&bytes).contains("hotwords"));
    }
    let (mut service, rx) = mock(http(r#"{"text":""}"#))?;
    let cancel = Cancel::default();
    Transfer {
        service: &service,
        allowed: Boundary::Local,
        key: None,
        cancel: &cancel,
    }
    .test_format()?;
    rx.join().map_err(|_| "mock")?;
    assert!(moteshift::services::extract_result(&service, br#"{"text":""}"#).is_err());
    service.kind = "llm".into();
    assert!(
        Transfer {
            service: &service,
            allowed: Boundary::Local,
            key: None,
            cancel: &cancel
        }
        .test_format()
        .is_err()
    );
    let (mut service, rx) = mock(http(
        r#"{"choices":[{"message":{"content":"untrusted content"}}]}"#,
    ))?;
    service.kind = "llm".into();
    service.model = "example".into();
    Transfer {
        service: &service,
        allowed: Boundary::Local,
        key: None,
        cancel: &cancel,
    }
    .test_format()?;
    let b = rx.join().map_err(|_| "mock")?;
    let req = String::from_utf8_lossy(&b);
    assert!(
        req.contains("Reply OK.") && req.contains(r#""content":"OK""#) && !req.contains("tools")
    );
    Ok(())
}

#[test]
fn endpoint_and_hints_are_unambiguous_and_nonportable() -> Test {
    use moteshift::{config::Fields, services::check_terms};
    let mut p = Preferences::default();
    let service = p.services.first_mut().ok_or("example")?;
    let fields = Fields::standard("asr");
    let mut terms = (0..100).map(|i| format!("{i:081}")).collect::<Vec<_>>();
    assert!(check_terms(&fields, &terms).is_err());
    terms.pop();
    assert!(check_terms(&fields, &terms).is_ok());
    for bad in ["one,two", "", "two\r\nfour"] {
        assert!(check_terms(&fields, &[bad.into()]).is_err());
    }
    for address in [
        "http://127.1/test",
        "http://127.0.0.1/team-a/../team-b",
        "http://127.0.0.1/team-a/%2e%2e/team-b",
        "http://127.0.0.1/team-a//team-b",
        "http://127.0.0.1/test%2ffile",
        "http://127.0.0.1:80/test",
    ] {
        service.url = address.into();
        assert!(service.transfer_url(Boundary::Cloud).is_err());
    }
    service.url = "http://127.0.0.1/ok".into();
    service.mapping = Some(Fields {
        file: "pcm_upload".into(),
        ..fields
    });
    p.validate()?;
    assert!(!p.backup()?.contains("pcm_upload"));
    let v = serde_json::to_string(&p)?;
    assert_eq!(serde_json::from_str::<Preferences>(&v)?, p);
    let legacy = serde_json::to_string(&Preferences::default())?;
    assert!(!legacy.contains("mapping"));
    assert_eq!(
        serde_json::from_str::<Preferences>(&legacy)?,
        Preferences::default()
    );
    Ok(())
}

#[test]
fn response_delay_and_reported_processing_are_not_interchangeable() -> Test {
    for (headers, server, tail, reported) in [
        ("Server-Timing: model;dur=40\r\n", 70, 0, Some(40)),
        ("Server-Timing: model;dur=3\r\n", 10, 95, Some(3)),
        (
            "Server-Timing: model;dur=1\r\nServer-Timing: model;dur=2\r\n",
            20,
            0,
            None,
        ),
        ("Server-Timing: model;dur=40;dur=2\r\n", 70, 0, None),
        ("", 20, 0, None),
    ] {
        let answer = http(r#"{"text":"synthetic only"}"#).replacen(
            "Content-Type:",
            &format!("{headers}Content-Type:"),
            1,
        );
        let (service, rx) = timed_mock(
            answer,
            Duration::from_millis(server),
            Duration::from_millis(tail),
        )?;
        let cancel = Cancel::default();
        let t = Transfer {
            service: &service,
            allowed: Boundary::Local,
            key: None,
            cancel: &cancel,
        };
        let (_, sample) = t.transcribe_timed(&[0; 320], &[])?;
        assert!(!rx.join().map_err(|_| "mock")?.is_empty());
        assert!(sample.connect_ms.is_some_and(|n| n <= sample.response_ms));
        assert!(sample.response_ms + 3 >= server);
        assert!(sample.total_ms >= sample.response_ms && sample.total_ms + 3 >= server + tail);
        assert_eq!(sample.model_ms, reported);
    }
    Ok(())
}

#[test]
fn speech_posts_only_the_approved_plain_text_and_validates_the_wav_response() -> Test {
    let pcm = wav(&[4; 8000])?;
    let text = "只读选区\n别改 Git 0.05 🌲";
    for (status, content_type, good) in [
        (200, "audio/wav", true),
        (200, "audio/x-wav; charset=binary", true),
        (206, "audio/wav", false),
        (307, "audio/wav", false),
        (401, "audio/wav", false),
        (200, "application/json", false),
        (200, "audio/wav\r\nContent-Type: text/plain", false),
    ] {
        let (mut service, server) = binary_mock(
            format!(
                "HTTP/1.1 {status} Reply\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close",
                pcm.len()
            ),
            pcm.clone(),
            Duration::ZERO,
            Duration::ZERO,
            None,
        )?;
        service.kind = "tts".into();
        service.model = "sample-synth".into();
        let cancel = Cancel::default();
        let result = Transfer {
            service: &service,
            allowed: Boundary::Local,
            key: None,
            cancel: &cancel,
        }
        .synthesize(text, "sample");
        assert_eq!(result.is_ok(), good);
        if let Ok((clip, _)) = result {
            assert_eq!((clip.duration_ms(), clip.samples().len()), (250, 4000));
        }
        let sent = String::from_utf8(server.join().map_err(|_| "fixture")?)?;
        let (head, body) = sent.split_once("\r\n\r\n").ok_or("missing body")?;
        assert!(
            head.starts_with("POST /recognize ") && !head.to_lowercase().contains("authorization:")
        );
        let raw: serde_json::Value = serde_json::from_str(body)?;
        assert_eq!(
            raw,
            serde_json::json!({"model":"sample-synth","voice":"sample","response_format":"wav","input":text})
        );
    }
    Ok(())
}

#[test]
fn speech_will_not_use_a_different_service_or_restore_a_late_response() -> Test {
    use moteshift::services::check_speech;
    let mut old = Preferences::default().services.remove(0);
    old.model = "tts-model".into();
    assert!(check_speech(&old, "ok", "voice").is_err());
    old.kind = "tts".into();
    for (text, voice) in [
        ("ok", ""),
        ("", "voice"),
        ("ok", "bad/voice"),
        ("ok", "bad\nvalue"),
        ("a\u{202e}b", "voice"),
    ] {
        assert!(check_speech(&old, text, voice).is_err());
    }
    assert!(check_speech(&old, &"a".repeat(4097), "one").is_err());
    let stop = Cancel::default();
    let pcm = wav(&[3; 800])?;
    let (mut service, server) = binary_mock(
        format!(
            "HTTP/1.1 200 OK\r\nContent-Type: audio/wav\r\nContent-Length: {}\r\nConnection: close",
            pcm.len()
        ),
        pcm,
        Duration::ZERO,
        Duration::ZERO,
        Some(stop.clone()),
    )?;
    service.kind = "tts".into();
    service.model = "local".into();
    let value = Transfer {
        service: &service,
        key: None,
        allowed: Boundary::Local,
        cancel: &stop,
    }
    .synthesize("test", "one");
    assert!(!server.join().map_err(|_| "server")?.is_empty());
    assert!(stop.stopped() && value.is_err());
    Ok(())
}
