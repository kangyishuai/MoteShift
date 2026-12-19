//! Only ephemeral loopback. Capture requests so absence of a prompt, a
//! session listing or a credential retry is observable.
use super::*;
use crate::{config::Preferences, storage::local_ref, tasks::Entry};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
    time::Instant,
};
type Test = std::result::Result<(), Box<dyn std::error::Error>>;

const ID: &str = "ses_synthetic1";
fn detail() -> Value {
    json!({"data":{"id":ID,"projectID":"prj_sandbox","title":"secret-heading",
        "model":{"id":"test-1","providerID":"example","variant":"low"},
        "location":{"directory":std::env::temp_dir()},"metadata":{"ignored":"secret-heading"}}})
}
fn models() -> Value {
    json!({"location":{"directory":std::env::temp_dir()},"data":[
        {"id":"test-1","providerID":"example","status":"active","enabled":true,"variants":[{"id":"low"},{"id":"high"}],
         "headers":{"sensitive":"secret-heading"},"settings":{"ignored":"secret-heading"}},
        {"id":"test-2","providerID":"second","status":"active","enabled":true,"variants":[]},
        {"id":"off","providerID":"old","status":"deprecated","enabled":true,"variants":[]},
        {"id":"skip","providerID":"other","status":"active","enabled":false,"variants":[]},
        {"id":"image","providerID":"other","type":"image","status":"active","enabled":true,"variants":[]}
    ]})
}
struct Temp(std::path::PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn setup(address: String) -> Result<(Temp, Store, Task, Service, u64)> {
    let temp = Temp(std::env::temp_dir().join(format!("mote-model-{}", local_ref()?)));
    let mut db = Store::open(&temp.0)?;
    let service = Service {
        id: "mock-only".into(),
        name: "sample".into(),
        kind: "agent".into(),
        model: "opencode-v2".into(),
        url: address,
        boundary: Boundary::Local,
        mapping: None,
        timeout_secs: 2,
    };
    let (rev, mut p) = db.settings()?;
    p.services.push(service.clone());
    let revision = db.save(rev, &p)?;
    let id = db.bind_task(
        Entry {
            provider: "opencode".into(),
            reference: ID.into(),
            instance: "local".into(),
            title: "secret-heading".into(),
            project: "test".into(),
            state: "unknown".into(),
        },
        1,
    )?;
    let task = db.task(&id, 1)?;
    Ok((temp, db, task, service, revision))
}
fn listen(script: Vec<(u16, Value)>) -> std::io::Result<(String, thread::JoinHandle<Vec<String>>)> {
    instrumented(script, false, |_| {})
}
fn instrumented(
    script: Vec<(u16, Value)>,
    close: bool,
    mut before: impl FnMut(usize) + Send + 'static,
) -> std::io::Result<(String, thread::JoinHandle<Vec<String>>)> {
    let tcp = TcpListener::bind(("127.0.0.1", 0))?;
    tcp.set_nonblocking(true)?;
    let address = format!("http://{}", tcp.local_addr()?);
    let job = thread::spawn(move || {
        let mut requests = vec![];
        let now = Instant::now();
        let mut connection = loop {
            if let Ok((c, _)) = tcp.accept() {
                break c;
            }
            if now.elapsed() > Duration::from_secs(4) {
                return requests;
            }
            thread::sleep(Duration::from_millis(2));
        };
        if connection.set_nonblocking(false).is_err()
            || connection
                .set_read_timeout(Some(Duration::from_secs(2)))
                .is_err()
            || connection
                .set_write_timeout(Some(Duration::from_secs(2)))
                .is_err()
        {
            return requests;
        }
        for (status, reply) in script {
            let mut incoming = vec![];
            let mut chunk = [0; 2048];
            while let Ok(n) = connection.read(&mut chunk) {
                if n == 0 || incoming.len() > 64 * 1024 {
                    break;
                }
                incoming.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&incoming);
                if let Some((headers, body)) = text.split_once("\r\n\r\n") {
                    let size = headers
                        .lines()
                        .find_map(|line| {
                            line.to_ascii_lowercase()
                                .strip_prefix("content-length: ")
                                .and_then(|n| n.parse::<usize>().ok())
                        })
                        .unwrap_or_default();
                    if body.len() >= size {
                        break;
                    }
                }
            }
            if incoming.is_empty() {
                break;
            }
            requests.push(String::from_utf8_lossy(&incoming).into_owned());
            before(requests.len());
            let how = if close { "close" } else { "keep-alive" };
            if status > 0 {
                let body = if status == 204 {
                    String::new()
                } else {
                    reply.to_string()
                };
                let _ = write!(
                    connection,
                    "HTTP/1.1 {status} response\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: {how}\r\nLocation: /not-allowed\r\n\r\n{body}",
                    body.len()
                );
            }
        }
        if close {
            drop(connection);
            let start = Instant::now();
            while start.elapsed() < Duration::from_millis(400) {
                if tcp.accept().is_ok() {
                    requests.push("unexpected reconnect".into());
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
        requests
    });
    Ok((address, job))
}
fn live() -> Gate {
    Gate::until(Instant::now() + Duration::from_secs(30))
}

#[test]
fn exact_session_and_catalog_are_project_scoped_and_sanitized() -> Test {
    let (url, server) = listen(vec![(200, detail()), (200, models())])?;
    let (_tmp, db, t, service, rev) = setup(url)?;
    let result = read_models(&db, &t, &service, rev, None, &live())?;
    let seen = server.join().map_err(|_| "test server")?;
    assert_eq!(seen.len(), 2);
    assert!(seen[0].starts_with("GET /api/session/ses_synthetic1 HTTP/1.1"));
    assert!(seen[1].starts_with("GET /api/model HTTP/1.1"));
    for raw in seen {
        assert!(!raw.to_lowercase().contains("authorization:") && raw.ends_with("\r\n\r\n"));
    }
    let safe = serde_json::to_string(&result)?;
    for forbidden in [
        ID,
        "prj_sandbox",
        "secret-heading",
        "location",
        "directory",
        "headers",
        "settings",
        "title",
    ] {
        assert!(!safe.contains(forbidden));
    }
    assert_eq!(result.choices.len(), 4);
    assert_eq!(result.omitted, 3);
    assert!(
        result
            .selected
            .as_ref()
            .is_some_and(|m| m.variant.as_deref() == Some("low"))
    );
    assert!(db.task_scope(&t)?.is_none() && !db.journal()?.blocked(t.target()?));
    Ok(())
}

#[test]
fn a_switched_location_wrong_session_or_duplicate_choice_never_passes() -> Test {
    for case in [
        "identity",
        "project",
        "model",
        "duplicate",
        "location",
        "unknown-path",
    ] {
        let mut a = detail();
        let mut b = models();
        match case {
            "identity" => a["data"]["id"] = json!("ses_other"),
            "project" => a["data"]["projectID"] = json!("private-path/branch"),
            "model" => a["data"]["model"]["id"] = json!("bad\ncontrol"),
            "duplicate" => b["data"][1] = b["data"][0].clone(),
            "location" => b["location"]["directory"] = json!(std::env::temp_dir().join("not-same")),
            _ => a["data"]["location"]["directory"] = json!("../not-absolute"),
        }
        let mut script = vec![(200, a)];
        if matches!(case, "duplicate" | "location") {
            script.push((200, b));
        }
        let n = script.len();
        let (url, server) = listen(script)?;
        let (_tmp, db, t, service, rev) = setup(url)?;
        assert!(read_models(&db, &t, &service, rev, None, &live()).is_err());
        assert_eq!(server.join().map_err(|_| "server")?.len(), n);
    }
    Ok(())
}

#[test]
fn local_only_no_fallback_to_proxy_or_other_credentials() -> Test {
    let (url, server) = listen(vec![(401, Value::Null)])?;
    let (_tmp, db, mut t, service, rev) = setup(url)?;
    assert!(read_models(&db, &t, &service, rev, Some("synthetic-phrase"), &live()).is_err());
    let rows = server.join().map_err(|_| "server")?;
    assert_eq!(rows.len(), 1);
    assert!(rows[0].contains(&STANDARD.encode("opencode:synthetic-phrase")));
    assert!(!rows[0].contains("synthetic-phrase"));
    let mut blocked = Preferences::default().services.remove(0);
    assert!(origin(&blocked).is_err());
    blocked = service.clone();
    for url in [
        "http://localhost:4000",
        "https://127.0.0.1:4000",
        "http://127.0.0.1:80",
        "http://192.168.1.2:8080",
        "http://127.0.0.1:8080/api",
        "http://127.0.0.1:8080/?host=local",
        "http://127.0.0.2:9000",
    ] {
        blocked.url = url.into();
        assert!(origin(&blocked).is_err());
    }
    assert!(Instance::from_task(&service, &t, Some(&"f".repeat(64))).is_err());
    for id in [
        "title",
        "ses_",
        "ses_../other",
        "ses_extra?turn=x",
        "ses_a/b",
    ] {
        t.entry.reference = id.into();
        assert!(session_id(&t).is_err());
    }
    Ok(())
}

#[test]
fn cancellation_and_changed_config_send_no_requests() -> Test {
    let host = TcpListener::bind(("127.0.0.1", 0))?;
    host.set_nonblocking(true)?;
    let (_tmp, db, t, service, rev) = setup(format!("http://{}", host.local_addr()?))?;
    let gate = live();
    gate.cancel();
    assert!(read_models(&db, &t, &service, rev, None, &gate).is_err());
    assert!(read_models(&db, &t, &service, rev + 1, None, &live()).is_err());
    assert!(read_models(&db, &t, &service, rev, Some("bad\npassword"), &live()).is_err());
    assert!(host.accept().is_err());
    Ok(())
}

#[test]
fn a_disconnected_server_never_gets_a_second_connection() -> Test {
    let (url, server) = instrumented(vec![(200, detail())], true, |_| {})?;
    let (_tmp, db, t, service, rev) = setup(url)?;
    assert!(read_models(&db, &t, &service, rev, Some("synthetic"), &live()).is_err());
    assert_eq!(server.join().map_err(|_| "server")?.len(), 1);
    Ok(())
}

#[test]
fn changing_the_task_or_settings_between_reads_cuts_the_sequence_short() -> Test {
    for settings in [true, false] {
        let (tx, rx) = std::sync::mpsc::sync_channel::<(std::path::PathBuf, String)>(1);
        let (url, server) =
            instrumented(vec![(200, detail()), (200, models())], false, move |i| {
                if i != 1 {
                    return;
                }
                let change = || -> Result<()> {
                    let (dir, id) = rx
                        .recv_timeout(Duration::from_secs(2))
                        .map_err(|_| INVALID)?;
                    let mut db = Store::open(&dir)?;
                    if settings {
                        let (rev, p) = db.settings()?;
                        db.save(rev, &p)?;
                    } else {
                        db.mark_task(&id, 1, "offline", 2)?;
                    }
                    Ok(())
                };
                assert!(change().is_ok());
            })?;
        let (tmp, db, t, service, rev) = setup(url)?;
        tx.send((tmp.0.clone(), t.id.clone()))?;
        assert!(read_models(&db, &t, &service, rev, Some("synthetic"), &live()).is_err());
        assert_eq!(server.join().map_err(|_| "server")?.len(), 1);
    }
    Ok(())
}
