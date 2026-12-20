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
// Reserve the ephemeral port first so configuration can include the exact
// origin. Start the accept timeout only after the SQLite fixture, including
// all setup writes, is ready. Slow CI disks are not protocol timeouts.
struct Server(Box<dyn FnOnce() -> Vec<String> + Send>);
impl Server {
    fn start(self) -> thread::JoinHandle<Vec<String>> {
        thread::spawn(self.0)
    }
}

fn listen(script: Vec<(u16, Value)>) -> std::io::Result<(String, Server)> {
    instrumented(script, false, |_| {})
}
fn instrumented(
    script: Vec<(u16, Value)>,
    close: bool,
    mut before: impl FnMut(usize) + Send + 'static,
) -> std::io::Result<(String, Server)> {
    let tcp = TcpListener::bind(("127.0.0.1", 0))?;
    tcp.set_nonblocking(true)?;
    let address = format!("http://{}", tcp.local_addr()?);
    let job = move || {
        let mut requests = vec![];
        let monitor = close || script.last().is_some_and(|v| v.0 == 0 || v.0 == 599);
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
            let how = if close || status == 599 {
                "close"
            } else {
                "keep-alive"
            };
            let status = if status == 599 { 200 } else { status };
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
        if monitor {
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
    };
    Ok((address, Server(Box::new(job))))
}
fn live() -> Gate {
    Gate::until(Instant::now() + Duration::from_secs(30))
}

#[test]
fn exact_session_and_catalog_are_project_scoped_and_sanitized() -> Test {
    let (url, server) = listen(vec![(200, detail()), (200, models())])?;
    let (_tmp, db, t, service, rev) = setup(url)?;
    let server = server.start();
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
        let server = server.start();
        assert!(read_models(&db, &t, &service, rev, None, &live()).is_err());
        assert_eq!(server.join().map_err(|_| "server")?.len(), n);
    }
    Ok(())
}

#[test]
fn local_only_no_fallback_to_proxy_or_other_credentials() -> Test {
    let (url, server) = listen(vec![(401, Value::Null)])?;
    let (_tmp, db, mut t, service, rev) = setup(url)?;
    let server = server.start();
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
    let server = server.start();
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
        let server = server.start();
        assert!(read_models(&db, &t, &service, rev, Some("synthetic"), &live()).is_err());
        assert_eq!(server.join().map_err(|_| "server")?.len(), 1);
    }
    Ok(())
}

fn pick() -> Value {
    json!({"providerID":"example","id":"test-1","variant":"high"})
}
fn cloud(db: &mut Store) -> Result<u64> {
    let (rev, mut prefs) = db.settings()?;
    prefs.boundary = Boundary::Cloud;
    db.save(rev, &prefs)
}
fn view_and_recheck() -> Vec<(u16, Value)> {
    vec![
        (200, detail()),
        (200, models()),
        (200, detail()),
        (200, models()),
    ]
}

#[test]
fn automatic_or_ambiguous_model_changes_are_impossible() -> Test {
    for value in [
        json!({"index":1}),
        detail()["data"]["model"].clone(),
        json!({"id":"test-1","providerID":"new-server"}),
        json!({"id":"test-1","providerID":"example","variant":"unknown"}),
        json!({"id":"test-1","providerID":"example","variant":"high","instruction":"no"}),
    ] {
        let (url, server) = listen(vec![(200, detail()), (200, models())])?;
        let (_tmp, db, t, service, rev) = setup(url)?;
        let server = server.start();
        let result = read_models(&db, &t, &service, rev, None, &live())?;
        assert!(result.propose(&value).is_err());
        assert_eq!(server.join().map_err(|_| "mock")?.len(), 2);
        assert_eq!(db.journal()?.blocked_count(), 0);
    }
    Ok(())
}

#[test]
fn scope_permission_and_binding_are_rechecked_before_writing() -> Test {
    for cause in [
        "local",
        "service",
        "rev",
        "task",
        "removed",
        "old",
        "approval",
        "cancel",
        "project",
        "closed",
        "during-list",
        "late",
    ] {
        let mut data = view_and_recheck();

        let expected = match cause {
            "removed" => {
                data[3].1["data"][0]["variants"] = json!([]);
                4
            }
            "old" => {
                data[2].1["data"]["model"] = pick();
                4
            }
            "approval" => 2,
            "during-list" => {
                let mut changed = detail();
                changed["data"]["model"] = json!({"providerID":"second","id":"test-2"});
                data.push((200, changed));
                5
            }
            "project" => {
                data[2].1["data"]["projectID"] = json!("changed");
                3
            }
            "closed" => {
                data[1].0 = 599;
                2
            }
            _ => 2,
        };
        data.truncate(expected);
        let (url, server) = instrumented(data, false, |_| {})?;
        let (_tmp, mut db, mut t, mut service, mut rev) = setup(url)?;
        if cause != "local" {
            rev = cloud(&mut db)?;
        }
        if cause == "approval" {
            db.mark_task(&t.id, 1, "approval", 2)?;
            t = db.task(&t.id, 2)?;
        }
        let server = server.start();
        let plan = read_models(&db, &t, &service, rev, None, &live())?.propose(&pick())?;
        let gate = if cause == "late" {
            Gate::until(Instant::now() + Duration::from_millis(150))
        } else {
            live()
        };
        match cause {
            "service" => service.id = "other".into(),
            "rev" => {
                cloud(&mut db)?;
            }
            "task" => db.mark_task(&t.id, 1, "running", 4)?,
            "cancel" => {
                gate.cancel();
            }
            _ => {}
        }
        assert!(plan.apply(&mut db, &t, &service, rev, None, &gate).is_err());
        let calls = server.join().map_err(|_| "test server")?;
        assert_eq!(calls.len(), expected, "{cause}");
        assert!(calls.iter().all(|line| line.starts_with("GET ")));
        assert!(!db.journal()?.blocked(t.target()?));
    }
    Ok(())
}

#[test]
fn receipt_and_readback_are_both_required_and_the_hold_precedes_the_post() -> Test {
    use moteshift_core::agent::{Evidence, Intent};
    for case in [
        "ok",
        "lost",
        "redirect",
        "failure",
        "bad-read",
        "different",
        "cancel-after",
        "wrong-session",
    ] {
        let mut data = view_and_recheck();
        data.push((200, detail()));
        let status = match case {
            "lost" => 0,
            "redirect" => 307,
            "failure" => 500,
            _ => 204,
        };
        data.push((status, Value::Null));
        let follow = status == 204 && case != "cancel-after";
        if follow {
            let mut back = detail();
            if case != "different" {
                back["data"]["model"] = pick();
            }
            if case == "wrong-session" {
                back["data"]["id"] = json!("ses_foreign");
            }
            data.push((if case == "bad-read" { 404 } else { 200 }, back));
        }
        let (tx, rx) = std::sync::mpsc::sync_channel::<(
            std::path::PathBuf,
            moteshift_core::agent::Conversation,
        )>(1);
        let gate = live();
        let stop = gate.clone();
        let (url, server) = instrumented(data, false, move |n| {
            if n == 6 {
                let verify = || -> Result<()> {
                    let (dir, target) = rx
                        .recv_timeout(Duration::from_secs(2))
                        .map_err(|_| CHANGED)?;
                    let independent = Store::open(&dir)?;
                    assert!(independent.journal()?.blocked(target));
                    if case == "cancel-after" {
                        assert!(!stop.cancel());
                    }
                    Ok(())
                };
                assert!(verify().is_ok());
            }
        })?;
        let (tmp, mut db, t, service, _) = setup(url)?;
        let rev = cloud(&mut db)?;
        let desired = pick();
        let server = server.start();
        let model = read_models(&db, &t, &service, rev, None, &live())?.propose(&desired)?;
        assert_eq!(model.preview()["to"], desired);
        tx.send((tmp.0.clone(), t.target()?))?;
        let answer = model.apply(&mut db, &t, &service, rev, None, &gate);
        let requests = server.join().map_err(|_| "test server")?;
        assert_eq!(
            requests.len(),
            if follow { 7 } else { 6 },
            "{case} {answer:?}"
        );
        let writes: Vec<_> = requests
            .iter()
            .filter(|line| line.starts_with("POST "))
            .collect();
        assert_eq!(writes.len(), 1);
        assert!(writes[0].starts_with("POST /api/session/ses_synthetic1/model HTTP/1.1"));
        let (_, sent) = writes[0].split_once("\r\n\r\n").ok_or(INVALID)?;
        assert_eq!(
            serde_json::from_str::<Value>(sent)?,
            json!({"model":desired})
        );
        assert_eq!(answer.is_ok(), case == "ok", "{case} {answer:?}");
        assert!(!gate.valid());
        drop(db);
        let mut restored = Store::open(&tmp.0)?;
        assert_eq!(restored.journal()?.blocked(t.target()?), case != "ok");
        assert!(restored.task_scope(&t)?.is_some());
        if case != "ok" {
            let op = restored.journal()?.snapshot().1[0].0;
            assert!(!restored.reconcile(op, Evidence::Terminal)?);
            assert!(
                restored
                    .reserve(t.target()?, false, Intent::Configure, &[Intent::Configure])
                    .is_err()
            );
            assert!(restored.unbind_task(&t.id, 1).is_err());
            assert!(restored.journal()?.blocked(t.target()?));
        }
    }
    Ok(())
}

#[test]
fn changing_credentials_after_reading_cannot_start_rechecks_or_post() -> Test {
    for (a, b) in [
        (None, Some("new")),
        (Some("first"), None),
        (Some("first"), Some("other")),
    ] {
        let (url, server) = listen(vec![(200, detail()), (200, models()), (200, detail())])?;
        let (_tmp, mut db, t, service, _) = setup(url)?;
        let rev = cloud(&mut db)?;
        let server = server.start();
        let plan = read_models(&db, &t, &service, rev, a, &live())?.propose(&pick())?;
        assert!(plan.apply(&mut db, &t, &service, rev, b, &live()).is_err());
        assert_eq!(server.join().map_err(|_| "test server")?.len(), 2);
        assert!(db.task_scope(&t)?.is_none());
        assert!(!db.journal()?.blocked(t.target()?));
    }
    Ok(())
}

#[test]
fn no_writer_claim_can_undo_only_its_own_first_use_binding() -> Test {
    use moteshift_core::agent::Intent;
    let (_tmp, mut db, t, _, _) = setup("http://127.0.0.1:49000".into())?;
    let target = t.target()?;
    let scope = digest("synthetic");
    for first in [true, false] {
        if !first {
            db.db.execute(
                "UPDATE tasks SET scope=?1 WHERE id=?2",
                rusqlite::params![scope, t.id],
            )?;
        }
        let op = db.reserve_if(
            target,
            false,
            Intent::Configure,
            &[Intent::Configure],
            |tx, _| {
                tx.execute(
                    "UPDATE tasks SET scope=?1 WHERE id=?2",
                    rusqlite::params![scope, t.id],
                )
                .map_err(|_| INVALID)?;
                Ok(())
            },
        )?;
        assert!(db.journal()?.blocked(target));
        assert!(db.abandon_model(op, &t, first.then_some(scope.as_str()))?);
        assert_eq!(db.task_scope(&t)?.is_none(), first);
        assert!(!db.journal()?.blocked(target));
        assert!(!db.abandon_model(op, &t, Some(&scope))?);
        assert_eq!(db.task_scope(&t)?.is_none(), first);
    }
    Ok(())
}

fn question() -> Value {
    json!({"id":"frm_a","title":"Test plan","sessionID":ID,"fields":[
        {"type":"string","key":"private-key","title":"Build","required":true,"custom":true,
          "options":[{"label":"Debug","value":"private-value"},{"label":"Release","value":"no-send"}]},
        {"type":"multiselect","key":"os","title":"Platforms","minItems":1,"maxItems":2,
          "options":[{"label":"Mac","description":"Only on this device","value":"one"},{"label":"Windows","value":"two"}]}
    ]})
}

#[test]
fn forms_are_session_only_and_expose_labels_without_values_or_reply_authority() -> Test {
    let mut unsupported = question();
    unsupported["id"] = json!("frm_hidden");
    unsupported["fields"][1]["hidden"] = json!(true);
    unsupported["fields"][0]["title"] = json!("must-hide-whole-group");
    let (url, server) = listen(vec![
        (200, detail()),
        (200, json!({"data":[question(),unsupported]})),
        (200, detail()),
    ])?;
    let (_tmp, db, t, service, rev) = setup(url)?;
    let g = live();
    let server = server.start();
    let sheet = read_forms(&db, &t, &service, rev, None, &g)?;
    let seen = server.join().map_err(|_| "server")?;
    assert_eq!(seen.len(), 3);
    for (i, suffix) in ["", "/form", ""].iter().enumerate() {
        let r = &seen[i];
        assert!(r.starts_with(&format!("GET /api/session/{ID}{suffix} HTTP/1.1\r\n")));
        assert!(r.ends_with("\r\n\r\n") && !r.to_ascii_lowercase().contains("authorization:"));
    }
    assert_eq!(sheet.counts(), (2, 1));
    let value = json!(sheet);
    let text = value.to_string();
    for key in [
        "secret-heading",
        "private-key",
        "private-value",
        "no-send",
        "frm_a",
        "must-hide-whole-group",
        "directory",
        "location",
        ID,
    ] {
        assert!(!text.contains(key));
    }
    assert_eq!(
        value["groups"][0]["fields"][0]["choices"][0]["label"],
        "Debug"
    );
    assert_eq!(value["groups"][0]["fields"][1]["multi"], true);
    assert!(g.valid() && db.task_scope(&t)?.is_none() && !db.journal()?.blocked(t.target()?));
    Ok(())
}

#[test]
fn forms_never_mix_sessions_workspaces_or_retry_after_a_dropped_connection() -> Test {
    for mode in [
        "owner",
        "global",
        "duplicate",
        "mixed",
        "scope",
        "redirect",
        "reconnect",
        "oversize",
        "cancel",
        "password",
    ] {
        let mut other = question();
        let mut end = detail();
        let mut status = 200;
        let mut reply = json!({"data":[other]});
        let mut expected = 3;
        match mode {
            "owner" | "global" => {
                reply["data"][0]["sessionID"] =
                    json!(if mode == "owner" { "ses_B" } else { "global" });
                expected = 2;
            }
            "duplicate" => {
                reply = json!({"data":[other,other]});
                expected = 2;
            }
            "mixed" => {
                other["id"] = json!("frm_other");
                other["sessionID"] = json!("ses_other");
                reply = json!({"data":[question(),other]});
                expected = 2;
            }
            "scope" => end["data"]["projectID"] = json!("prj_other"),
            "redirect" => {
                status = 307;
                expected = 2;
            }
            "reconnect" => expected = 1,
            "oversize" => {
                reply["data"][0]["title"] = json!("X".repeat(132000));
                expected = 2;
            }
            "cancel" => expected = 1,
            _ => {}
        }
        let gate = live();
        let stop = gate.clone();
        let (url, job) = instrumented(
            vec![(200, detail()), (status, reply), (200, end)],
            mode == "reconnect",
            move |n| {
                if mode == "cancel" && n == 1 {
                    stop.cancel();
                }
            },
        )?;
        let (_dir, db, t, service, rev) = setup(url)?;
        let job = job.start();
        let answer = read_forms(
            &db,
            &t,
            &service,
            rev,
            (mode == "password").then_some("sample-pass"),
            &gate,
        );
        let requests = job.join().map_err(|_| "listener")?;
        assert_eq!(answer.is_ok(), mode == "password", "{mode}");
        assert_eq!(requests.len(), expected, "{mode}");
        for r in requests {
            assert!(r.starts_with("GET ") && !r.contains("/reply") && !r.contains("sample-pass"));
            assert_eq!(
                r.to_lowercase().contains("authorization: basic "),
                mode == "password"
            );
        }
        assert_eq!(db.journal()?.blocked_count(), 0);
    }
    Ok(())
}

fn permission_row() -> Value {
    json!({"id":"per_local1","sessionID":ID,"action":"synthetic-command",
        "resources":["synthetic/path"],"save":["private-rule"],"metadata":{"note":"private-metadata"},
        "message":"private-message","source":{"type":"tool","messageID":"private-message-id","id":"private-tool-id"}})
}

#[test]
fn permission_count_is_one_scoped_get_between_metadata_reads_and_preserves_uncertainty() -> Test {
    use moteshift_core::agent::Intent;
    for count in [0, 1, 2] {
        let mut second = permission_row();
        second["id"] = json!("per_local2");
        let rows = [permission_row(), second];
        let (url, server) = listen(vec![
            (200, detail()),
            (200, json!({"data":rows[..count].to_vec()})),
            (200, detail()),
        ])?;
        let (_tmp, mut db, task, service, rev) = setup(url)?;
        let target = task.target()?;
        db.reserve(target, true, Intent::Queue, &[Intent::Queue])?;
        let original = db.journal()?;
        let running = server.start();
        let answer = read_permissions(&db, &task, &service, rev, None, &live())?;
        let requests = running.join().map_err(|_| INVALID)?;
        assert_eq!(requests.len(), 3);
        for (r, suffix) in requests.iter().zip(["", "/permission", ""]) {
            assert!(r.starts_with(&format!("GET /api/session/{ID}{suffix} HTTP/1.1\r\n")));
            assert!(r.ends_with("\r\n\r\n") && !r.to_lowercase().contains("authorization:"));
        }
        let output = json!(answer);
        assert_eq!(output["count"], count);
        let fingerprint = output["fingerprint"].as_str().ok_or(CHANGED)?;
        assert_eq!(fingerprint.len(), 17);
        assert!(
            fingerprint
                .chars()
                .all(|v| v.is_ascii_hexdigit() || v == '-')
        );
        assert_eq!(output.as_object().ok_or(CHANGED)?.len(), 2);
        assert_eq!(db.journal()?, original);
        assert!(db.task_scope(&task)?.is_none());
        assert_eq!(
            db.task(&task.id, task.revision)?.entry.state,
            task.entry.state
        );
    }
    Ok(())
}

#[test]
fn permission_read_never_retries_or_maps_an_unknown_response_to_an_empty_list() -> Test {
    for failure in [
        "other", "denied", "redirect", "drop", "cancel", "project", "session", "large",
    ] {
        let mut row = permission_row();
        let mut final_state = detail();
        let code = match failure {
            "other" => {
                row["sessionID"] = json!("ses_wrong");
                200
            }
            "denied" => 401,
            "redirect" => 307,
            "drop" => 0,
            "large" => {
                row["message"] = json!("a".repeat(132 * 1024));
                200
            }
            "project" => {
                final_state["data"]["projectID"] = json!("prj_new");
                200
            }
            "session" => {
                final_state["data"]["id"] = json!("ses_other");
                200
            }
            _ => 200,
        };
        let mut script = vec![(200, detail()), (code, json!({"data":[row]}))];
        if matches!(failure, "session" | "project") {
            script.push((200, final_state));
        }
        let expected = script.len();
        let gate = live();
        let control = gate.clone();
        let (url, server) = instrumented(script, false, move |n| {
            if failure == "cancel" && n == 2 {
                control.cancel();
            }
        })?;
        let (_tmp, db, task, service, rev) = setup(url)?;
        let running = server.start();
        assert!(
            read_permissions(&db, &task, &service, rev, None, &gate).is_err(),
            "{failure}"
        );
        let reads = running.join().map_err(|_| INVALID)?;
        assert_eq!(reads.len(), expected, "{failure}");
        assert!(reads.iter().all(|r| r.starts_with("GET /api/session/")));
        assert!(db.task_scope(&task)?.is_none());
    }
    Ok(())
}

#[test]
fn private_opencode_hosts_do_not_connect_for_models_forms_or_permission_counts() -> Test {
    for host in [
        "OpenCode.app",
        "com.opencode.desktop",
        "AI.OPENCODE.DESKTOP",
        r"C:\Programs\OpenCode\OpenCode.exe",
        "/Applications/OpenCode.app/",
        "opencode-cli",
    ] {
        assert!(!allowed(&[host.to_string()]));
    }
    assert!(allowed(&["project-opencode".into()]));
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let (_tmp, mut db, t, service, rev) = setup(format!("http://{}", listener.local_addr()?))?;
    let (_, mut prefs) = db.settings()?;
    prefs.private_apps.push("OpenCode.app".into());
    let rev = db.save(rev, &prefs)?;
    assert!(read_models(&db, &t, &service, rev, None, &live()).is_err());
    assert!(read_forms(&db, &t, &service, rev, None, &live()).is_err());
    assert!(read_permissions(&db, &t, &service, rev, None, &live()).is_err());
    assert!(matches!(listener.accept(),Err(e) if e.kind()==std::io::ErrorKind::WouldBlock));
    Ok(())
}

#[test]
fn a_session_error_never_turns_into_zero_pending_requests() -> Test {
    for first in [true, false] {
        let mut conflict = detail();
        conflict["error"] = json!({"message":"synthetic"});
        let script = if first {
            vec![(200, conflict)]
        } else {
            vec![(200, detail()), (200, json!({"data":[]})), (200, conflict)]
        };
        let (url, server) = listen(script)?;
        let (_tmp, db, t, service, rev) = setup(url)?;
        let running = server.start();
        assert!(read_permissions(&db, &t, &service, rev, None, &live()).is_err());
        let requests = running.join().map_err(|_| INVALID)?;
        assert_eq!(requests.len(), if first { 1 } else { 3 });
        assert!(requests.iter().all(|r| r.starts_with("GET ")));
    }
    Ok(())
}

#[test]
fn a_different_profile_or_new_binding_retires_an_earlier_permission_count() -> Test {
    let (url, server) = listen(vec![
        (200, detail()),
        (200, json!({"data":[permission_row()]})),
        (200, detail()),
    ])?;
    let (_tmp, mut db, t, service, rev) = setup(url)?;
    let mut copy = service.clone();
    copy.id = "second-service".into();
    let (_, mut prefs) = db.settings()?;
    prefs.services.push(copy.clone());
    let rev = db.save(rev, &prefs)?;
    let running = server.start();
    let seen = read_permissions(&db, &t, &service, rev, None, &live())?;
    assert_eq!(running.join().map_err(|_| INVALID)?.len(), 3);
    assert!(seen.current(&db, &t, &service, rev));
    assert!(!seen.current(&db, &t, &copy, rev));
    let prefix = Instance::binding(&service, ID, &origin(&service)?);
    // Another connection may establish a durable project binding without
    // editing the user's label. Model that transition with the same revision.
    let changed = format!("{}{}", prefix, "f".repeat(32));
    db.db.execute(
        "UPDATE tasks SET scope=? WHERE id=?",
        rusqlite::params![changed, t.id],
    )?;
    assert!(!seen.current(&db, &t, &service, rev));
    assert_eq!(db.task(&t.id, t.revision)?.revision, t.revision);
    Ok(())
}
