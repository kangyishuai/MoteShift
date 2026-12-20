//! ACP 1 client subset for one existing local profile and one explicitly
//! chosen directory. Deliberately no session creation or prompt requests.
use super::{INVALID, Result};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    time::{SystemTime, UNIX_EPOCH},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

pub(super) const NO_MATCH: &str = "指定目录中没有找到该编号的可恢复主会话。请回原宿主核对。";
const LIMIT: &str = "会话列表过大、缺页或重复，未能确认唯一记录";

/// Evidence only that the profile listed this exact ID and workspace.
/// The optional time is the profile's report, not a live execution status.
#[derive(Debug, Eq, PartialEq, Clone, Copy, Serialize)]
pub struct Record {
    updated: Option<i64>,
}

fn update(value: &Value) -> Result<Option<i64>> {
    if value.is_null() {
        return Ok(None);
    }
    let raw = value.as_str().filter(|v| v.len() <= 64).ok_or(INVALID)?;
    let t = OffsetDateTime::parse(raw, &Rfc3339)
        .map_err(|_| INVALID)?
        .unix_timestamp();
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| INVALID)?
        .as_secs();
    if t <= 0 || t as u64 > now + 30 {
        return Err(INVALID);
    }
    Ok(Some(t))
}

fn matches_host(data: &Value) -> bool {
    data["protocolVersion"] == 1
        && data["agentInfo"]["name"] == "deepseek-harness-acp"
        && data["agentCapabilities"]["sessionCapabilities"]["list"].is_object()
        && (data.get("authMethods").is_none()
            || data["authMethods"].as_array().is_some_and(Vec::is_empty))
}
fn request(method: &str, params: Value) -> Result<Value> {
    let id = format!("{:016x}", crate::storage::local_ref()?);
    Ok(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
}
fn response<'a>(req: &Value, reply: &'a Value) -> Result<&'a Value> {
    if reply["jsonrpc"] != "2.0"
        || reply["id"] != req["id"]
        || reply.get("method").is_some()
        || reply.get("error").is_some()
        || !reply["result"].is_object()
    {
        return Err(INVALID);
    }
    Ok(&reply["result"])
}

/// Never return a row from an incomplete page sequence. Do not follow a
/// cursor across connections or emit file operations or permission replies.
pub(super) fn lookup(
    reference: &str,
    directory: &str,
    mut exchange: impl FnMut(&Value) -> Result<Value>,
) -> Result<Option<Record>> {
    let init = request(
        "initialize",
        json!({
            "protocolVersion":1,
            "clientInfo":{"name":"moteshift","version":env!("CARGO_PKG_VERSION")},
            "clientCapabilities":{}
        }),
    )?;
    if !matches_host(response(&init, &exchange(&init)?)?) {
        return Err("对方没有明确提供 DeepSeek Harness 的只读列表能力，请核对 ACP 配置");
    }
    let mut cursor = None;
    let mut cursors = BTreeSet::new();
    let mut sessions = BTreeSet::new();
    let mut found = None;
    for _ in 0..4 {
        let mut params = json!({"cwd":directory});
        if let Some(v) = cursor.take() {
            params["cursor"] = Value::String(v);
        }
        let req = request("session/list", params)?;
        let reply = exchange(&req)?;
        let data = response(&req, &reply)?;
        let rows = data["sessions"]
            .as_array()
            .filter(|rows| rows.len() <= 100)
            .ok_or(LIMIT)?;
        for row in rows {
            let id = row["sessionId"]
                .as_str()
                .filter(|v| !v.is_empty() && v.len() <= 144 && !v.chars().any(char::is_control))
                .ok_or(INVALID)?;
            // Never resolve a path supplied by the server or infer identity
            // from the directory alone. The CLI is expected to filter it.
            if row["cwd"] != directory || !row["error"].is_null() {
                return Err(INVALID);
            }
            if !sessions.insert(id.to_owned()) {
                return Err(LIMIT);
            }
            if id == reference {
                found = Some(Record {
                    updated: update(&row["updatedAt"])?,
                });
            }
        }
        match data.get("nextCursor") {
            None | Some(Value::Null) => return Ok(found),
            Some(Value::String(next))
                if !rows.is_empty()
                    && !next.is_empty()
                    && next.len() <= 256
                    && !next.chars().any(char::is_control)
                    && cursors.insert(next.clone()) =>
            {
                cursor = Some(next.clone());
            }
            _ => return Err(LIMIT),
        }
    }
    Err(LIMIT)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn hello() -> Value {
        json!({"protocolVersion":1,"agentInfo":{"name":"deepseek-harness-acp","version":"synthetic"},"authMethods":[],
            "agentCapabilities":{"sessionCapabilities":{"list":{}}}})
    }
    fn answer(req: &Value, result: Value) -> Value {
        json!({"jsonrpc":"2.0","id":req["id"],"result":result})
    }
    fn page() -> Value {
        json!({"sessions":[{"sessionId":"session-1","cwd":"/fixture","title":"not shown","updatedAt":"2025-01-02T03:04:05Z"}]})
    }
    #[test]
    fn only_an_advertised_list_can_lead_to_a_read() {
        for case in 0..8 {
            let mut calls = 0;
            let result = lookup("session-1", "/fixture", |req| {
                calls += 1;
                assert_eq!(req["method"], "initialize");
                let mut a = answer(req, hello());
                match case {
                    0 => a["id"] = json!(123),
                    1 => a["result"]["protocolVersion"] = json!(2),
                    2 => a["result"]["agentInfo"]["name"] = json!("other"),
                    3 => a["result"]["authMethods"] = json!([{"id":"login"}]),
                    4 => {
                        a["result"]["agentCapabilities"]["sessionCapabilities"]["list"] =
                            Value::Null
                    }
                    5 => a["method"] = json!("session/request_permission"),
                    6 => a["jsonrpc"] = json!("v2"),
                    _ => a["error"] = json!({"message":"invalid"}),
                }
                Ok(a)
            });
            assert!(result.is_err() && calls == 1);
        }
    }

    #[test]
    fn accept_a_unique_match_only_after_the_last_page() -> Result<()> {
        let mut seen = BTreeSet::new();
        let mut count = 0;
        let found = lookup("session-1", "/fixture", |request| {
            count += 1;
            assert!(seen.insert(request["id"].clone().to_string()));
            assert!(!request.to_string().contains("session-1"));
            if count == 1 {
                return Ok(answer(request, hello()));
            }
            assert_eq!(request["method"], "session/list");
            assert_eq!(request["params"]["cwd"], "/fixture");
            if count == 2 {
                let mut row = page();
                row["nextCursor"] = json!("two");
                assert!(request["params"].get("cursor").is_none());
                Ok(answer(request, row))
            } else {
                assert_eq!(request["params"]["cursor"], "two");
                Ok(answer(request, json!({"sessions":[]})))
            }
        })?;
        assert_eq!(count, 3);
        assert_eq!(json!(found), json!({"updated":1735787045}));
        Ok(())
    }

    #[test]
    fn no_partial_success_with_wrong_ids_directory_duplicates_or_bad_pagination() {
        for case in 0..13 {
            let mut seq = 0;
            let result = lookup("session-1", "/fixture", |req| {
                seq += 1;
                if seq == 1 {
                    return Ok(answer(req, hello()));
                }
                let mut result = page();
                match case {
                    0 => result["sessions"][0]["cwd"] = json!("/replacement"),
                    1 => result["sessions"][0]["sessionId"] = json!("other"),
                    2 => result["sessions"][0]["updatedAt"] = json!("2025-02-31T10:11:12Z"),
                    3 => result["sessions"][0]["updatedAt"] = json!("2999-01-01T00:00:00Z"),
                    4 => result["nextCursor"] = json!(1),
                    5 => result["nextCursor"] = json!("repeat"),
                    6 => {
                        result["nextCursor"] = json!(format!("p{seq}"));
                        result["sessions"][0]["sessionId"] = json!(format!("session-{}", seq - 1));
                    }
                    7 => {
                        result["nextCursor"] = json!("more");
                        result["sessions"] = json!([]);
                    }
                    8 => result["sessions"] = json!(vec![page()["sessions"][0].clone(); 101]),
                    9 => {
                        if seq == 2 {
                            result["nextCursor"] = json!("two");
                        }
                    }
                    10 => {
                        let mut frame = answer(req, result);
                        frame["id"] = json!("old");
                        return Ok(frame);
                    }
                    11 => {
                        let mut frame = answer(req, result);
                        frame["method"] = json!("fs/read_text_file");
                        return Ok(frame);
                    }
                    _ => result["sessions"][0]["error"] = json!("ambiguous"),
                }
                Ok(answer(req, result))
            });
            if case == 1 {
                assert_eq!(result, Ok(None));
            } else {
                assert!(result.is_err() && seq <= 5, "case {case}");
            }
        }
    }
}
