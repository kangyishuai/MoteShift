//! Identify just the latest stored turn. It may already have changed by
//! the time it is displayed and never confers an interruption capability.
use super::*;

const MISSING: &str = "最近一轮缺少可核对的信息，请打开原会话查看";

/// A minimal read-only observation. No raw host response or execution token.
#[derive(Debug, serde::Serialize)]
pub struct Turn {
    id: String,
    start: i64,
    end: Option<i64>,
    state: &'static str,
    fingerprint: String,
}

fn parse(reply: &Value, task: &Task, scope: &str) -> Result<Turn> {
    check_owner(reply, task).map_err(|_| MISSING)?;
    let rows = reply["data"].as_array().ok_or(MISSING)?;
    let [row] = rows.as_slice() else {
        return Err(MISSING);
    };
    check_owner(row, task).map_err(|_| MISSING)?;
    if !reply
        .get("nextCursor")
        .is_some_and(|v| v.is_null() || nonempty(v).is_ok())
        || row["itemsView"] != "notLoaded"
        || row
            .get("items")
            .is_some_and(|v| !v.as_array().is_some_and(Vec::is_empty))
    {
        return Err(MISSING);
    }
    let id = nonempty(&row["id"])?;
    if thread_id(id).as_deref() != Ok(id) {
        return Err(MISSING);
    }
    // Seconds, through 9999-12-31. Do not reinterpret milliseconds.
    let seconds = |v: &Value| {
        v.as_i64()
            .filter(|s| (1..=253_402_300_799).contains(s))
            .ok_or(MISSING)
    };
    let start = seconds(&row["startedAt"])?;
    let end = match row.get("completedAt") {
        Some(Value::Null) => None,
        Some(v) => Some(seconds(v)?),
        None => return Err(MISSING),
    };
    let state = match (row["status"].as_str(), end) {
        (Some("inProgress"), None) => "running",
        (Some("completed"), Some(e)) if e >= start => "completed",
        (Some("failed"), Some(e)) if e >= start => "failed",
        (Some("interrupted"), Some(e)) if e >= start => "interrupted",
        _ => return Err(MISSING),
    };
    Ok(Turn {
        id: id.to_owned(),
        start,
        end,
        state,
        fingerprint: scope.get(..12).ok_or(MISSING)?.into(),
    })
}

fn latest(link: &mut impl Rpc, task: &Task, pinned: Option<&str>, gate: &Gate) -> Result<Turn> {
    gate.check()?;
    let (scope, _) = metadata(link, task, pinned)?;
    gate.check()?;
    let value=link.request(3,"thread/turns/list",json!({
        "threadId":task.entry.reference,"limit":1,"sortDirection":"desc","cursor":null,"itemsView":"notLoaded"
    }))?;
    gate.check()?;
    parse(&value, task, &scope)
}

/// With explicit permission, read a single observation from the local proxy.
/// A change of task, settings or binding invalidates it. No booking, interrupt,
/// resume, or interpretation of this observation as a receipt.
pub fn read_turn(store: &Store, task: &Task, config: u64, gate: &Gate) -> Result<Turn> {
    let original = store.task_scope(task)?;
    let check = || {
        if store.settings()?.0 != config || store.task_scope(task)? != original {
            return Err(MISSING);
        }
        gate.check()
    };
    check()?;
    let result = latest(&mut Proxy::connect(gate)?, task, original.as_deref(), gate)?;
    check()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::Entry;
    const THREAD: &str = "11111111-1111-4111-8111-111111111111";
    const TURN: &str = "22222222-2222-7222-8222-222222222222";

    struct Host {
        gate: Gate,
        cancel: bool,
        calls: Vec<String>,
    }
    impl Rpc for Host {
        fn ready(&mut self) -> Result<()> {
            Ok(())
        }
        fn request(&mut self, id: u32, method: &str, p: Value) -> Result<Value> {
            self.calls.push(method.to_owned());
            match (id, method) {
                (1, "initialize") => Ok(
                    json!({"userAgent":"moteshift/0.179.0","platformFamily":std::env::consts::FAMILY,"platformOs":std::env::consts::OS,"codexHome":std::env::temp_dir()}),
                ),
                (2, "thread/read") => {
                    assert_eq!(p, json!({"threadId":THREAD,"includeTurns":false}));
                    if self.cancel {
                        self.gate.cancel();
                    }
                    Ok(json!({"thread":{"id":THREAD,"preview":"private-preview"}}))
                }
                (3, "thread/turns/list") => {
                    assert_eq!(
                        p,
                        json!({"threadId":THREAD,"limit":1,"itemsView":"notLoaded","cursor":null,"sortDirection":"desc"})
                    );
                    Ok(row())
                }
                _ => panic!("unexpected request"),
            }
        }
    }
    fn task() -> Task {
        Task {
            id: "0000000000000001".into(),
            revision: 1,
            since: 1,
            entry: Entry {
                instance: "local".into(),
                provider: "codex".into(),
                state: "running".into(),
                title: "example".into(),
                project: "".into(),
                reference: THREAD.into(),
            },
        }
    }
    fn row() -> Value {
        json!({"data":[{"id":TURN,"clientTurnId":"private-tag","itemsView":"notLoaded","items":[],"status":"inProgress","startedAt":100,"completedAt":null,"error":{"message":"private-body"}}],"nextCursor":"opaque"})
    }

    #[test]
    fn observation_requests_no_items_and_never_controls() -> Result<()> {
        for mode in ["unbound", "cancel", "wrong host"] {
            let gate = Gate::until(Instant::now() + Duration::from_secs(30));
            let mut host = Host {
                gate: gate.clone(),
                cancel: mode == "cancel",
                calls: vec![],
            };
            let r = latest(
                &mut host,
                &task(),
                (mode == "wrong host").then_some("another"),
                &gate,
            );
            match mode {
                "unbound" => {
                    assert_eq!(
                        host.calls,
                        ["initialize", "thread/read", "thread/turns/list"]
                    );
                    let filtered = json!(r?);
                    assert!(!filtered.to_string().contains("private") && gate.valid());
                    assert_eq!(filtered["id"], TURN);
                    assert_eq!(filtered["state"], "running");
                }
                "cancel" => assert!(r.is_err() && host.calls == ["initialize", "thread/read"]),
                _ => assert!(r.is_err() && host.calls == ["initialize"]),
            }
        }
        Ok(())
    }

    #[test]
    fn only_unambiguous_bounded_metadata_reaches_the_view() -> Result<()> {
        let scope = digest("example");
        for state in ["completed", "failed", "interrupted"] {
            let mut v = row();
            v["data"][0]["status"] = json!(state);
            v["data"][0]["completedAt"] = json!(105);
            assert_eq!(parse(&v, &task(), &scope)?.state, state);
        }
        for (field, bad) in [
            ("threadId", json!("another")),
            (
                "id",
                json!("codex://threads/11111111-1111-4111-8111-111111111111"),
            ),
            ("startedAt", json!(1_750_000_000_000u64)),
            ("completedAt", json!(200)),
            ("status", json!("completed")),
            ("itemsView", json!("summary")),
            ("items", json!([{"type":"message"}])),
            ("id", json!("")),
        ] {
            let mut v = row();
            v["data"][0][field] = bad;
            assert!(parse(&v, &task(), &scope).is_err());
        }
        for v in [
            json!({"data":[],"nextCursor":null}),
            json!({"data":[row()["data"][0],row()["data"][0]],"nextCursor":null}),
        ] {
            assert!(parse(&v, &task(), &scope).is_err());
        }
        Ok(())
    }
}
