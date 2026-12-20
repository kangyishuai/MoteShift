//! Only the count and a short, non-authoritative scope fingerprint are exposed.
//! Never return a request ID, command, resource, message or approval value.
use super::*;
use serde_json::Value;

const DENIED: &str = "无法核对这条会话的待审批数量，请回 OpenCode 查看";
const MAX_BYTES: u64 = 128 * 1024;

/// An instantaneous read of the selected session, not a statement about
/// execution, completion or an earlier operation's receipt.
#[derive(Serialize)]
pub struct Permissions {
    count: usize,
    fingerprint: String,
    #[serde(skip)]
    scope: String,
}
impl Permissions {
    /// The short display fingerprint never authorizes reuse. Match the
    /// service, reference, settings and any full binding established since
    /// this read, even when the task revision did not change.
    pub fn current(&self, db: &Store, task: &Task, service: &Service, revision: u64) -> bool {
        let (Ok(url), Ok(reference), Ok((rev, prefs)), Ok(pin)) = (
            origin(service),
            session_id(task),
            db.settings(),
            db.task_scope(task),
        ) else {
            return false;
        };
        rev == revision
            && allowed(&prefs.private_apps)
            && prefs.services.contains(service)
            && self
                .scope
                .starts_with(&Instance::binding(service, reference, &url))
            && pin.is_none_or(|s| s == self.scope)
    }
}

fn strings(value: &Value) -> bool {
    value
        .as_array()
        .is_some_and(|a| a.iter().all(Value::is_string))
}
fn source(v: &Value) -> bool {
    v.as_object().is_some_and(|m| m.len() == 3)
        && v["type"] == "tool"
        && v["id"].is_string()
        && v["messageID"].is_string()
}
fn extract(bytes: &[u8], reference: &str, scope: &str) -> Result<Permissions> {
    if bytes.len() > MAX_BYTES as usize {
        return Err(DENIED);
    }
    let envelope = crate::response::parse(bytes).ok_or(DENIED)?;
    if !envelope.as_object().is_some_and(|m| m.len() == 1) {
        return Err(DENIED);
    }
    let rows = envelope["data"]
        .as_array()
        .filter(|rows| rows.len() <= 64)
        .ok_or(DENIED)?;
    let mut seen = BTreeSet::new();
    for item in rows {
        let id = item["id"].as_str().ok_or(DENIED)?;
        if item["sessionID"] != reference
            || !id.starts_with("per")
            || id.len() <= 3
            || !token(id, false)
            || !seen.insert(id)
        {
            return Err(CHANGED);
        }
        let fields = item.as_object().ok_or(DENIED)?;
        if !fields.keys().all(|k| {
            matches!(
                k.as_str(),
                "id" | "sessionID"
                    | "action"
                    | "resources"
                    | "save"
                    | "metadata"
                    | "source"
                    | "message"
            )
        }) || !item["action"]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
            || !strings(&item["resources"])
            || item.get("save").is_some_and(|s| !strings(s))
            || item.get("metadata").is_some_and(|s| !s.is_object())
            || item.get("source").is_some_and(|s| !source(s))
            || item.get("message").is_some_and(|s| !s.is_string())
        {
            return Err(DENIED);
        }
    }
    let fingerprint = format!(
        "{}-{}",
        scope.get(..8).ok_or(CHANGED)?,
        scope.get(32..40).ok_or(CHANGED)?
    );
    Ok(Permissions {
        count: seen.len(),
        scope: scope.to_string(),
        fingerprint,
    })
}

/// Count pending permissions of a registered local session on one connection.
/// Explicit, independently confirmed read. No list of sessions, history,
/// polling, reply, queue mutation or retry on an incomplete response.
pub fn read_permissions(
    db: &Store,
    task: &Task,
    service: &Service,
    revision: u64,
    password: Option<&str>,
    gate: &Gate,
) -> Result<Permissions> {
    checked_session(
        db,
        task,
        service,
        revision,
        password,
        gate,
        |client, scope| {
            let bytes = client.read(
                &format!("/api/session/{}/permission", client.reference),
                password,
                gate,
                MAX_BYTES,
            )?;
            extract(&bytes, &client.reference, scope)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn incomplete_ambiguous_and_cross_session_responses_do_not_turn_into_empty_success()
    -> Result<()> {
        let scope = "a".repeat(64);
        let read = |v: &Value| extract(v.to_string().as_bytes(), "ses_1", &scope);
        let one = json!({"id":"per_1","sessionID":"ses_1","action":"synthetic","resources":[]});
        assert_eq!(read(&json!({"data":[]}))?.count, 0);
        let mut rows = Vec::new();
        for n in 0..65 {
            let mut row = one.clone();
            row["id"] = json!(format!("per_{n}"));
            rows.push(row);
            if n == 63 {
                assert_eq!(read(&json!({"data":rows}))?.count, 64);
            }
        }
        for bad in [
            json!({}),
            json!({"data":null}),
            json!({"data":{},"next":"hidden"}),
            json!({"data":[],"cursor":"more"}),
            json!({"data":[one,one]}),
            json!({"data":rows}),
        ] {
            assert!(read(&bad).is_err());
        }
        for (field, value) in [
            ("sessionID", json!("ses_2")),
            ("id", json!("frm_1")),
            ("id", json!("per_bad/path")),
            ("action", json!(" ")),
            ("resources", json!([1])),
            ("save", json!([{}])),
            ("metadata", json!(null)),
            ("source", json!({"type":"test"})),
            (
                "source",
                json!({"type":"tool","id":"t","messageID":"m","sessionID":"ses_2"}),
            ),
            ("message", json!(true)),
            ("global", json!(true)),
        ] {
            let mut row = one.clone();
            row[field] = value;
            assert!(read(&json!({"data":[row]})).is_err());
        }
        for raw in [br#"{"data":[],"d\u0061ta":[]}"#.as_slice(),br#"{"data":[{"sessionID":"other","sessionID":"ses_1","id":"per_1","action":"test","resources":[]}]}"#]{
            assert!(extract(raw,"ses_1",&scope).is_err());
        }
        let over = vec![b' '; MAX_BYTES as usize + 1];
        assert!(extract(&over, "ses_1", &scope).is_err());
        Ok(())
    }
}
