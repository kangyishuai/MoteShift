//! Selective, read-only comparison of portable configuration. No machine
//! binding, endpoint or ignored input is exposed by a comparison page.
use super::{MAX_CONFIG, Preferences, portable};
use crate::storage::Result;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

const BAD: &str = "备份含未知或不支持的字段";
const STALE: &str = "恢复内容已变化，请重新预览";
const PAGE: usize = 6;
const GROUPS: [(&str, &[&str]); 6] = [
    (
        "appearance",
        &["theme", "language", "scale", "reduce_motion"],
    ),
    ("gestures", &["hold_ms", "double_ms"]),
    ("bindings", &["bindings"]),
    ("dictionary", &["dictionary", "dictionaries"]),
    ("prompts", &["prompts"]),
    ("workflow", &["workflow", "custom_prompt"]),
];

fn mutable_field(k: &str) -> bool {
    GROUPS.iter().any(|(_, fields)| fields.contains(&k))
}

pub(super) fn export(prefs: &Preferences) -> Result<String> {
    let mut value = serde_json::to_value(prefs).map_err(|_| BAD)?;
    value
        .as_object_mut()
        .ok_or(BAD)?
        .retain(|k, _| k == "schema" || mutable_field(k));
    value["bindings"]
        .as_object_mut()
        .ok_or(BAD)?
        .retain(|k, v| v.as_str().is_some_and(|a| portable(k, a)));
    serde_json::to_string(&value).map_err(|_| "无法生成备份")
}

fn import(current: &Preferences, input: &str) -> Result<(Preferences, usize, usize)> {
    if input.len() > MAX_CONFIG {
        return Err("备份过大");
    }
    let raw = crate::response::parse(input.as_bytes()).ok_or("无效备份或含重复字段")?;
    if raw.get("schema").and_then(Value::as_u64) != Some(1) {
        return Err("备份版本不支持");
    }
    // Reject unknown shapes even in ignored fields. Missing portable fields
    // from an older file keep their local values, including whole collections.
    let _: Preferences = serde_json::from_value(raw.clone()).map_err(|_| BAD)?;
    let mut merged = serde_json::to_value(current).map_err(|_| BAD)?;
    let mut ignored = 0;
    for (key, value) in raw.as_object().ok_or(BAD)? {
        if mutable_field(key) {
            merged[key] = value.clone();
        } else if key != "schema" {
            ignored += 1;
        }
    }
    let mut incoming: Preferences = serde_json::from_value(merged).map_err(|_| BAD)?;
    let mut skipped = 0;
    if raw.get("bindings").is_some() {
        incoming.bindings.retain(|k, v| {
            let allowed =
                portable(k, v) && current.bindings.get(k).is_none_or(|old| portable(k, old));
            skipped += usize::from(!allowed);
            allowed
        });
        for (key, action) in &current.bindings {
            // An explicit unsupported assignment is skipped. An absent
            // portable key in a replacement map is a reviewable removal.
            if !portable(key, action)
                || raw["bindings"].get(key).is_some() && !incoming.bindings.contains_key(key)
            {
                incoming.bindings.insert(key.clone(), action.clone());
            }
        }
    }
    incoming.validate_contents()?;
    Ok((incoming, ignored, skipped))
}

pub(super) fn restore(current: &Preferences, input: &str) -> Result<Preferences> {
    let incoming = import(current, input)?.0;
    incoming.validate()?;
    Ok(incoming)
}

#[derive(Serialize)]
struct Row {
    field: &'static str,
    key: String,
    position: usize,
    before: Value,
    after: Value,
}
impl Row {
    fn matches(&self, needle: &str) -> bool {
        fn contains(v: &Value, q: &str) -> bool {
            match v {
                Value::Object(o) => o.values().any(|item| contains(item, q)),
                Value::String(s) => s.to_lowercase().contains(q),
                Value::Null => false,
                _ => v.to_string().contains(q),
            }
        }
        needle.is_empty()
            || self.key.to_lowercase().contains(needle)
            || contains(&self.before, needle)
            || contains(&self.after, needle)
    }
}
struct Group {
    id: &'static str,
    rows: Vec<Row>,
}
impl Group {
    fn compare(
        &mut self,
        field: &'static str,
        key: &str,
        position: usize,
        before: &Value,
        after: &Value,
    ) {
        if before != after {
            self.rows.push(Row {
                field,
                key: key.into(),
                position,
                before: before.clone(),
                after: after.clone(),
            });
        }
    }
    fn list(&mut self, field: &'static str, key: &str, a: &Value, b: &Value) {
        let len = |v: &Value| v.as_array().map_or(0, Vec::len);
        for i in 0..len(a).max(len(b)) {
            self.compare(field, key, i + 1, &a[i], &b[i]);
        }
    }
    fn inspect(&mut self, key: &'static str, a: &Value, b: &Value) -> Result<()> {
        if a == b {
            return Ok(());
        }
        match key {
            "bindings" | "dictionaries" => {
                let names = a
                    .as_object()
                    .ok_or(BAD)?
                    .keys()
                    .chain(b.as_object().ok_or(BAD)?.keys())
                    .collect::<BTreeSet<_>>();
                for name in names {
                    let (left, right) = (&a[name], &b[name]);
                    if key == "bindings" {
                        self.compare("binding", name, 0, left, right);
                    } else {
                        if left.is_null() || right.is_null() {
                            self.compare(
                                "project",
                                name,
                                0,
                                &json!(left.as_array().map(Vec::len)),
                                &json!(right.as_array().map(Vec::len)),
                            );
                        }
                        self.list("term", name, left, right);
                    }
                }
            }
            "prompts" => self.list("prompt", "", a, b),
            _ => self.compare(key, "", 0, a, b),
        }
        Ok(())
    }
    fn summary(&self) -> Value {
        let added = self.rows.iter().filter(|v| v.before.is_null()).count();
        let removed = self.rows.iter().filter(|v| v.after.is_null()).count();
        json!({"id":self.id,"total":self.rows.len(),"added":added,"removed":removed,
            "changed":self.rows.len()-added-removed})
    }
}

/// Immutable before/after pair for a selected file or the previous local
/// snapshot. Never interpret a template, action or path as a command.
pub struct RestorePlan {
    original: Preferences,
    incoming: Preferences,
    groups: Vec<Group>,
    ignored: usize,
    skipped: usize,
}

impl RestorePlan {
    /// Validate the entire input, join with local restrictions and compute
    /// differences in stable field and list order. No storage changes.
    pub fn read(current: &Preferences, input: &str) -> Result<Self> {
        let (incoming, ignored, skipped) = import(current, input)?;
        let before = serde_json::to_value(current).map_err(|_| BAD)?;
        let after = serde_json::to_value(&incoming).map_err(|_| BAD)?;
        let mut groups = Vec::new();
        for (id, fields) in GROUPS {
            let mut group = Group {
                id,
                rows: Vec::new(),
            };
            for field in fields {
                group.inspect(field, &before[*field], &after[*field])?;
            }
            if !group.rows.is_empty() {
                groups.push(group);
            }
        }
        Ok(Self {
            original: current.clone(),
            incoming,
            groups,
            ignored,
            skipped,
        })
    }
    /// Aggregate row counts only. Project and prompt text stay on detail pages.
    pub fn summary(&self) -> Value {
        json!({"groups":self.groups.iter().map(Group::summary).collect::<Vec<_>>(),
            "ignored":self.ignored,"skipped":self.skipped,"size":PAGE})
    }
    /// Bounded pages prevent large backup files from crossing IPC as one
    /// command. Only changed values are returned. Page numbers start at zero.
    pub fn page(&self, id: &str, page: usize) -> Result<Value> {
        self.filtered_page(id, page, "")
    }
    /// Locally match the project, binding name, or either side of the
    /// changed rows. A filter never narrows the group that is restored.
    pub fn filtered_page(&self, id: &str, page: usize, query: &str) -> Result<Value> {
        if query.len() > 480 || query.chars().any(char::is_control) {
            return Err("请缩短筛选词并移除控制符");
        }
        let group = self.groups.iter().find(|g| g.id == id).ok_or(STALE)?;
        let needle = query.trim().to_lowercase();
        let start = page.checked_mul(PAGE).ok_or(STALE)?;
        let mut count = 0;
        let mut rows = Vec::with_capacity(PAGE);
        for row in group.rows.iter().filter(|row| row.matches(&needle)) {
            if count >= start && rows.len() < PAGE {
                rows.push(row);
            }
            count += 1;
        }
        if rows.is_empty() && page != 0 {
            return Err(STALE);
        }
        Ok(json!({"id":id,"page":page,"rows":rows,"total":count,"query":query}))
    }
    /// Recreate a previously reviewed subset from the held snapshot only.
    /// Require the same source state and canonical, nonempty selection. A
    /// partial merge can exceed the limit even when both inputs are valid.
    pub fn selected(&self, current: &Preferences, choose: &[String]) -> Result<Preferences> {
        if self.original != *current
            || choose.is_empty()
            || choose.len() > self.groups.len()
            || !self
                .groups
                .iter()
                .map(|g| g.id)
                .filter(|id| choose.iter().any(|k| k == id))
                .eq(choose.iter().map(String::as_str))
        {
            return Err(STALE);
        }
        let mut merged = serde_json::to_value(current).map_err(|_| BAD)?;
        let new = serde_json::to_value(&self.incoming).map_err(|_| BAD)?;
        for (id, fields) in GROUPS {
            if choose.iter().any(|v| v == id) {
                for field in fields {
                    merged[*field] = new[*field].clone();
                }
            }
        }
        let next: Preferences = serde_json::from_value(merged).map_err(|_| BAD)?;
        next.validate()?;
        Ok(next)
    }
}

#[cfg(test)]
mod tests;
