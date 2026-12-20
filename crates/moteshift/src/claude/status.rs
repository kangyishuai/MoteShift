//! Parse one active-session listing. Only the two enums leave this module.
//! The path, PID, short ID, session names and other entries are not returned.
use super::{INVALID, MAX_BYTES, MISSING};
use crate::storage::Result;
use serde::Serialize;
use serde_json::Value;

#[derive(Serialize, Clone, Copy, Debug, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
enum Host {
    Interactive,
    Background,
}

#[derive(Serialize, Clone, Copy, Debug, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
enum State {
    Busy,
    Working,
    Approval,
    Input,
    Sandbox,
    Waiting,
    Blocked,
    Idle,
    Done,
    Failed,
    Stopped,
    Unknown,
}

/// Advisory state, never proof of a delivery, authorization or a running turn.
#[derive(Serialize, Clone, Copy, Debug, Eq, PartialEq)]
pub struct Status {
    host: Host,
    state: State,
}

pub(super) fn exact(raw: &str) -> Result<String> {
    if raw.len() != 36 {
        return Err(MISSING);
    }
    crate::tasks::thread_id(raw).map_err(|_| MISSING)
}

fn observation(row: &Value) -> Result<Status> {
    let host = match row["kind"].as_str() {
        Some("interactive") => Host::Interactive,
        Some("background") => Host::Background,
        _ => return Err(INVALID),
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| INVALID)?
        .as_millis();
    let directory = row["cwd"].as_str().ok_or(INVALID)?;
    let bytes = directory.as_bytes();
    let absolute = directory.starts_with('/')
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'));
    if !absolute
        || directory.len() > 8192
        || directory.chars().any(char::is_control)
        || !row["error"].is_null()
        || !row["startedAt"]
            .as_u64()
            .is_some_and(|t| t >= 1_000_000_000_000 && u128::from(t) <= now + 30_000)
    {
        return Err(INVALID);
    }
    let actual = |key: &str| -> Result<Option<&str>> {
        match row.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() && s.len() <= 256 => Ok(Some(s)),
            _ => Err(INVALID),
        }
    };
    let state = actual("state")?;
    let status = actual("status")?;
    let waiting = actual("waitingFor")?;
    let process = match row.get("pid") {
        Some(Value::Null) | None => false,
        Some(pid)
            if pid
                .as_u64()
                .is_some_and(|v| (1..=u32::MAX as u64).contains(&v)) =>
        {
            true
        }
        _ => return Err(INVALID),
    };
    if process != status.is_some()
        || waiting.is_some() && status != Some("waiting")
        || host == Host::Interactive && (!process || state.is_some())
        || host == Host::Background && (state.is_none() || actual("id")?.is_none())
    {
        return Err(INVALID);
    }
    let state = match (state, status) {
        (None | Some("blocked"), Some("waiting")) => match waiting {
            Some("permission prompt") => State::Approval,
            Some("input needed") => State::Input,
            Some("sandbox request") => State::Sandbox,
            _ => State::Waiting,
        },
        (Some("blocked"), None | Some("idle")) => State::Blocked,
        (Some("working"), None | Some("idle")) => State::Working,
        (None | Some("working"), Some("busy")) => State::Busy,
        (None, Some("idle")) => State::Idle,
        (Some("done"), None | Some("idle")) => State::Done,
        (Some("failed"), None | Some("idle")) => State::Failed,
        (Some("stopped"), None | Some("idle")) => State::Stopped,
        _ => State::Unknown,
    };
    Ok(Status { host, state })
}

pub(super) fn match_one(data: &[u8], reference: &str) -> Result<Status> {
    let wanted = exact(reference)?;
    if data.is_empty() || data.len() > MAX_BYTES {
        return Err(INVALID);
    }
    let value = crate::response::value(data).ok_or(INVALID)?;
    let rows = value
        .as_array()
        .filter(|rows| rows.len() <= 256)
        .ok_or(INVALID)?;
    let mut found = None;
    for row in rows {
        if !row.is_object() {
            return Err(INVALID);
        }
        let id = match row.get("sessionId") {
            Some(Value::String(v)) => exact(v).map_err(|_| INVALID)?,
            None | Some(Value::Null) => continue,
            _ => return Err(INVALID),
        };
        if id != wanted {
            continue;
        }
        if found.is_some() {
            return Err("同一编号对应多个会话，无法判断，请在 Claude Code 核对");
        }
        found = Some(observation(row)?);
    }
    found.ok_or("列表里没有唯一匹配的完整会话编号。可能未运行或未提供编号，请回原助手核对")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    const ID: &str = "abcdefab-1111-4111-8111-111111111111";
    const OTHER: &str = "22222222-2222-4222-8222-222222222222";
    fn live() -> Value {
        json!({"sessionId":ID,"cwd":"/synthetic/secret-folder","startedAt":1760000000000_u64,
          "kind":"interactive","pid":4102,"name":"not for display","status":"waiting","waitingFor":"input needed"})
    }
    fn background(state: &str) -> Value {
        json!({"sessionId":ID,"cwd":"/synthetic/other","startedAt":1760000000000_u64,
        "kind":"background","id":"s7","state":state})
    }
    fn read(target: Value) -> Result<Status> {
        let mut other = live();
        other["sessionId"] = json!(OTHER);
        match_one(json!([other,target,{"name":ID}]).to_string().as_bytes(), ID)
    }
    #[test]
    fn display_is_small_and_never_carries_the_list() -> Result<()> {
        let mut item = live();
        for (why, state) in [
            ("permission prompt", State::Approval),
            ("input needed", State::Input),
            ("sandbox request", State::Sandbox),
            ("worker request", State::Waiting),
            ("dialog open", State::Waiting),
            ("unrecognized reason", State::Waiting),
        ] {
            item["waitingFor"] = json!(why);
            let status = read(item.clone())?;
            assert_eq!(status.state, state);
            assert_eq!(status.host, Host::Interactive);
            let out = serde_json::to_value(status).map_err(|_| INVALID)?;
            assert_eq!(out.as_object().ok_or(INVALID)?.len(), 2);
            for label in [
                why,
                ID,
                OTHER,
                "synthetic",
                "not for display",
                "secret-folder",
                "4102",
            ] {
                assert!(!out.to_string().contains(label));
            }
        }
        item["waitingFor"] = Value::Null;
        for (kind, state) in [
            ("idle", State::Idle),
            ("busy", State::Busy),
            ("other", State::Unknown),
        ] {
            item["status"] = json!(kind);
            assert_eq!(read(item.clone())?.state, state);
        }
        for (kind, state) in [
            ("working", State::Working),
            ("blocked", State::Blocked),
            ("done", State::Done),
            ("failed", State::Failed),
            ("stopped", State::Stopped),
            ("other", State::Unknown),
        ] {
            assert_eq!(
                read(background(kind))?,
                Status {
                    host: Host::Background,
                    state
                }
            );
        }
        let mut item = background("working");
        item["pid"] = json!(123);
        item["status"] = json!("idle");
        assert_eq!(read(item.clone())?.state, State::Working);
        item["status"] = json!("waiting");
        item["waitingFor"] = json!("permission prompt");
        assert_eq!(read(item.clone())?.state, State::Unknown);
        item["state"] = json!("blocked");
        assert_eq!(read(item)?.state, State::Approval);
        Ok(())
    }
    #[test]
    fn reject_wrong_missing_duplicated_short_or_malformed_identity() {
        for reference in [
            "s7",
            "not for display",
            "abcdefab",
            "codex://threads/abcdefab-1111-4111-8111-111111111111",
            OTHER,
        ] {
            assert!(match_one(json!([live()]).to_string().as_bytes(), reference).is_err());
        }
        let mut collision = background("blocked");
        collision["sessionId"] = json!(ID.to_uppercase());
        for rows in [
            json!([live(), collision]),
            json!([live(), live()]),
            json!([{"name":ID}]),
            json!([]),
            json!({"sessionId":ID}),
            json!([null, live()]),
            json!([{"id":ID}]),
        ] {
            assert!(match_one(rows.to_string().as_bytes(), ID).is_err());
        }
        for (key, value) in [
            ("error", json!("untrusted diagnostic")),
            ("error", json!({"code":1})),
            ("cwd", json!("relative/path")),
            ("startedAt", json!(9_007_199_254_740_991_u64)),
        ] {
            let mut row = live();
            row[key] = value;
            assert!(read(row).is_err());
        }
        let mut windows = live();
        windows["cwd"] = json!(r"C:\test\synthetic");
        assert!(read(windows).is_ok());
        for key in ["sessionId", "kind", "pid", "cwd", "startedAt"] {
            let mut row = live();
            row[key] = Value::Null;
            assert!(read(row).is_err());
        }
        let mut row = live();
        row["status"] = json!("busy");
        assert!(read(row).is_err());
        let duplicate = format!(
            "[{}]",
            live()
                .to_string()
                .replacen('{', "{\"status\":\"waiting\",", 1)
        );
        for bad in [duplicate.as_bytes(), b"bad\n[]", b"[]\n[]", &[0xff]] {
            assert!(match_one(bad, ID).is_err());
        }
        assert!(match_one(&vec![b' '; MAX_BYTES + 1], ID).is_err());
        let mut too_many = vec![json!({"id":"other"}); 256];
        too_many.push(live());
        assert!(match_one(json!(too_many).to_string().as_bytes(), ID).is_err());
    }
}
