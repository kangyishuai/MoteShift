//! Local registrations are retained here only until approval or revocation.
//! The only wire type is Summary, constructed field by field from short aliases.
use super::*;
use moteshift::tasks::Task;
use moteshift_core::agent::Evidence;
use std::{
    collections::BTreeSet,
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) struct Registration {
    task: Task,
    pending: Option<(u64, Evidence)>,
}

impl Registration {
    fn kind(&self) -> &str {
        if self.pending.is_some() {
            "review"
        } else {
            &self.task.entry.state
        }
    }
    fn matches(&self, other: &Self) -> bool {
        let (a, b) = (&self.task, &other.task);
        a.id == b.id
            && a.revision == b.revision
            && a.since == b.since
            && self.pending == other.pending
            && a.entry.provider == b.entry.provider
            && a.entry.reference == b.entry.reference
            && a.entry.instance == b.entry.instance
            && a.entry.state == b.entry.state
            && a.entry.project == b.entry.project
            && a.entry.title == b.entry.title
    }
    fn row(&self, entry: &Value, now: u64) -> Result<wire::Row> {
        let minutes = if matches!(self.kind(), "question" | "approval") && self.task.since > 0 {
            now.checked_sub(self.task.since)
                .map(|seconds| (seconds / 60).min(43200) as u16)
        } else {
            None
        };
        Ok(wire::Row {
            provider: self.task.entry.provider.clone(),
            state: self.kind().to_string(),
            minutes,
            label: entry["label"].as_str().ok_or(CHANGED)?.into(),
            project: entry["project"].as_str().ok_or(CHANGED)?.into(),
        })
    }
    pub(super) fn local_key(&self) -> Value {
        let task = &self.task;
        json!({"id":task.id,"revision":task.revision,
            "pending":self.pending.map(|(serial,e)|json!({"id":serial.to_string(),"queued":e==Evidence::Queued}))})
    }
    pub(super) fn verify(&self, s: &Session) -> Result<()> {
        if list(s)?.iter().any(|t| self.matches(t)) {
            Ok(())
        } else {
            Err(CHANGED)
        }
    }
}

fn list(s: &Session) -> Result<Vec<Registration>> {
    let pending = s.store.journal()?.snapshot().1;
    s.store
        .tasks()?
        .into_iter()
        .map(|task| {
            let target = task.target()?;
            let mut related = pending.iter().filter(|(op, _)| op.target == target);
            let record = related.next().map(|(op, e)| (op.serial, *e));
            if related.next().is_some() {
                return Err(CHANGED);
            }
            Ok(Registration {
                task,
                pending: record,
            })
        })
        .collect()
}

pub(super) struct Catalog(Vec<(String, Registration)>);
impl Catalog {
    pub(super) fn new(s: &Session) -> Result<Self> {
        let mut items = Vec::new();
        for entry in list(s)? {
            items.push((token()?, entry));
        }
        Ok(Self(items))
    }
    // This list belongs only to the choosing WebView. It is never serialized
    // into the transport or the general peer state.
    pub(super) fn local(&self) -> Vec<Value> {
        self.0
            .iter()
            .map(|(key, r)| {
                let t = &r.task.entry;
                json!({"key":key,"title":t.title,"project":t.project,"provider":t.provider,
                "reference":t.reference,"state":r.kind()})
            })
            .collect()
    }
    pub(super) fn choose(mut self, r: &Value) -> Result<Plan> {
        let selected = r["items"].as_array().ok_or(CHANGED)?;
        if !(1..=8).contains(&selected.len()) {
            return Err("请选择 1 至 8 个本机任务");
        }
        let mut rows = Vec::new();
        let mut bindings = Vec::new();
        let mut used = BTreeSet::new();
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| CHANGED)?
            .as_secs();
        for item in selected {
            let key = item["key"].as_str().ok_or(CHANGED)?;
            if !used.insert(key) {
                return Err(CHANGED);
            }
            let pos = self.0.iter().position(|(k, _)| k == key).ok_or(CHANGED)?;
            let (_, entry) = self.0.swap_remove(pos);
            rows.push(entry.row(item, now)?);
            bindings.push(entry);
        }
        let summary = wire::Summary {
            rows,
            mark: r["mark"].as_bool().ok_or(CHANGED)?,
        };
        summary.validate()?;
        Ok(Plan { summary, bindings })
    }
}

pub(super) struct Plan {
    pub(super) summary: wire::Summary,
    bindings: Vec<Registration>,
}
impl Plan {
    pub(super) fn verify(&self, s: &Session) -> Result<()> {
        let current = list(s)?;
        if !self
            .bindings
            .iter()
            .all(|b| current.iter().any(|v| b.matches(v)))
        {
            return Err(CHANGED);
        }
        self.summary.validate()
    }
    pub(super) fn pick(mut self, slot: usize, s: &Session) -> Result<(Registration, wire::Row)> {
        if !self.summary.mark || slot >= self.bindings.len() || slot >= self.summary.rows.len() {
            return Err(CHANGED);
        }
        self.verify(s)?;
        Ok((
            self.bindings.swap_remove(slot),
            self.summary.rows.swap_remove(slot),
        ))
    }
}
