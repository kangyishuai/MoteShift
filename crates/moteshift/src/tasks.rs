//! Local assistant bookmarks. No implicit discovery of private sessions.
use crate::storage::{Result, Store, local_ref};
use moteshift_core::agent::{Conversation, Evidence, Intent, Operation};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

/// User-supplied identity and label. Names and project labels are never routing keys.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// One of the supported providers.
    pub provider: String,
    /// Verified host scope, never a URL to navigate automatically.
    pub instance: String,
    /// User-approved opaque task identifier.
    pub reference: String,
    /// Label visible in the task panel.
    pub title: String,
    /// Workspace display label.
    pub project: String,
    /// User-maintained status or an explicit event.
    pub state: String,
}

/// Local metadata. No conversation content, approval payload or API secret.
#[derive(Clone, Debug, Serialize)]
pub struct Task {
    /// Stable local token. Never represented as a floating point number in JS.
    pub id: String,
    /// Stored binding and presentation.
    #[serde(flatten)]
    pub entry: Entry,
    /// Creation or last state transition timestamp (seconds).
    pub since: u64,
    /// Absolute ordering token for stale update rejection.
    pub revision: u64,
}

impl Task {
    /// Obtain a durable conversation reference. A UI title never enters the operation ledger.
    pub fn target(&self) -> Result<Conversation> {
        let route = digest(&format!(
            "{}\0{}\0{}",
            self.entry.provider, self.entry.instance, self.entry.reference
        ));
        let session =
            u64::from_str_radix(&route[..16], 16).map_err(|_| "任务标识无效")? & i64::MAX as u64;
        if session == 0 {
            return Err(FAILED);
        }
        let host = match self.entry.provider.as_str() {
            "codex" => 1,
            "claude" => 2,
            "opencode" => 3,
            "dsh" => 4,
            "antigravity" => 5,
            _ => return Err("未知助手"),
        };
        Ok(Conversation {
            device: 1,
            host,
            session,
        })
    }
}

/// Accept only canonical UUID strings for an existing Codex thread. No names or paths.
pub fn thread_id(raw: &str) -> Result<String> {
    let s = raw.strip_prefix("codex://threads/").unwrap_or(raw);
    if s.len() != 36
        || !s.bytes().enumerate().all(|(i, c)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
        || s.bytes().all(|c| c == b'-' || c == b'0')
    {
        return Err("请使用 Codex 会话 UUID 或它的本机链接");
    }
    Ok(s.to_ascii_lowercase())
}

fn valid_status(value: &str) -> bool {
    matches!(
        value,
        "question" | "approval" | "running" | "idle" | "offline" | "unknown"
    )
}

impl Entry {
    fn normalize(&mut self) -> Result<()> {
        if !matches!(
            self.provider.as_str(),
            "codex" | "claude" | "opencode" | "dsh" | "antigravity"
        ) || self.instance != "local"
            || !valid_status(&self.state)
        {
            return Err("助手、状态或本机实例未知");
        }
        let label = |s: &str| s.len() <= 192 && !s.chars().any(char::is_control);
        if self.title.trim().is_empty() || !label(&self.title) || !label(&self.project) {
            return Err("请输入有效的显示名称和项目");
        }
        if self.provider == "codex" {
            self.reference = thread_id(self.reference.trim())?;
        } else if self.reference.is_empty()
            || self.reference.len() > 144
            || !self
                .reference
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
        {
            return Err("只允许任务编号，请勿粘贴路径、网址或消息内容");
        }
        Ok(())
    }
}

const FAILED: &str = "无法访问本机待办，请重新核对";

fn parse(row: &rusqlite::Row<'_>) -> rusqlite::Result<Task> {
    Ok(Task {
        id: row.get(0)?,
        entry: Entry {
            provider: row.get(1)?,
            instance: row.get(2)?,
            reference: row.get(3)?,
            title: row.get(4)?,
            project: row.get(5)?,
            state: row.get(6)?,
        },
        since: row.get(7)?,
        revision: row.get(8)?,
    })
}

pub(crate) fn digest(value: &str) -> String {
    use ring::digest::{SHA256, digest};
    digest(&SHA256, value.as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

pub(crate) const MIGRATE:&str="CREATE TABLE tasks(
            id TEXT PRIMARY KEY,provider TEXT NOT NULL, instance TEXT NOT NULL, reference TEXT NOT NULL,
            title TEXT NOT NULL,project TEXT NOT NULL,state TEXT NOT NULL,since INTEGER NOT NULL,
            revision INTEGER NOT NULL, scope TEXT, UNIQUE(provider,instance,reference));
        CREATE TABLE queue_links(serial INTEGER PRIMARY KEY REFERENCES pending(serial) ON DELETE CASCADE,
            task TEXT NOT NULL REFERENCES tasks(id) ON DELETE RESTRICT,
            ticket TEXT UNIQUE NOT NULL, scope TEXT NOT NULL, receipt TEXT);
        PRAGMA user_version=2;";

/// A durable receipt binding. The ticket is random and contains no message or user id.
pub(crate) struct Binding {
    pub op: Operation,
    pub ticket: String,
    pub scope: String,
    pub receipt: Option<String>,
    // Only the original transaction knows it inserted a first-use pin.
    pub created: bool,
}

impl Store {
    pub(crate) fn verify_links(&self) -> Result<()> {
        let tasks = self.tasks()?;
        let links: u64 = self
            .db
            .query_row("SELECT count(*) FROM queue_links", [], |r| r.get(0))
            .map_err(|_| FAILED)?;
        let mut total = 0;
        for (op, state) in self.journal()?.snapshot().1 {
            if op.target.device == 1 && op.target.host == 1 {
                let task = tasks
                    .iter()
                    .find(|task| task.target().ok() == Some(op.target))
                    .ok_or(FAILED)?;
                let binding = self.binding(task)?;
                let hex = |s: &str, len: usize| {
                    s.len() == len
                        && s.bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                };
                let valid = binding
                    .ticket
                    .strip_prefix("mote-")
                    .and_then(|s| s.split_once('-'))
                    .is_some_and(|(a, b)| hex(a, 16) && hex(b, 16));
                if op != binding.op
                    || !valid
                    || !hex(&binding.scope, 64)
                    || (state == Evidence::Queued) != binding.receipt.is_some()
                    || binding.receipt.as_ref().is_some_and(|s| !hex(s, 64))
                {
                    return Err(FAILED);
                }
                total += 1;
            }
        }
        if total != links {
            return Err(FAILED);
        }
        Ok(())
    }

    /// Wait states are ordered by the time the task entered the state. All other
    /// entries follow. Unknown or offline never implies successful completion.
    pub fn tasks(&self) -> Result<Vec<Task>> {
        let mut q=self.db.prepare("SELECT id,provider,instance,reference,title,project,state,since,revision
            FROM tasks ORDER BY CASE WHEN state IN ('question','approval') THEN 0 ELSE 1 END,since,id LIMIT 201")
            .map_err(|_|FAILED)?;
        let mut rows = q
            .query_map([], parse)
            .map_err(|_| FAILED)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| FAILED)?;
        if rows.len() > 200 {
            return Err("已达到待办数量限制");
        }
        for t in &mut rows {
            t.entry.normalize()?;
            t.target()?;
        }
        Ok(rows)
    }

    /// Bind the supplied session exactly once. Never create a remote conversation.
    pub fn bind_task(&self, mut entry: Entry, now: u64) -> Result<String> {
        entry.normalize()?;
        let token = format!("{:016x}", local_ref()?);
        let n = self
            .db
            .execute(
                "INSERT INTO tasks SELECT ?1,?2,?3,?4,?5,?6,?7,?8,1,NULL
            WHERE (SELECT count(*) FROM tasks)<200",
                params![
                    token,
                    entry.provider,
                    entry.instance,
                    entry.reference,
                    entry.title,
                    entry.project,
                    entry.state,
                    now
                ],
            )
            .map_err(|_| "任务已经登记，或本机存储不可用")?;
        if n != 1 {
            return Err("任务列表已满");
        }
        Ok(token)
    }

    /// Fetch a single task on user request, checking its current revision.
    pub fn task(&self, id: &str, revision: u64) -> Result<Task> {
        let mut t = self
            .db
            .query_row(
                "SELECT id,provider,instance,reference,title,project,state,since,revision
                FROM tasks WHERE id=?1 AND revision=?2",
                params![id, revision],
                parse,
            )
            .optional()
            .map_err(|_| FAILED)?
            .ok_or("任务已更新，请重新核对")?;
        t.entry.normalize()?;
        t.target()?;
        Ok(t)
    }

    /// Update just the local status. Cannot acknowledge an unknown operation.
    pub fn mark_task(&self, id: &str, revision: u64, status: &str, now: u64) -> Result<()> {
        if !valid_status(status) {
            return Err("状态无效");
        }
        let n=self.db.execute("UPDATE tasks SET state=?3,revision=revision+1,since=CASE WHEN state=?3 THEN since ELSE ?4 END
            WHERE id=?1 AND revision=?2",params![id,revision,status,now]).map_err(|_|FAILED)?;
        if n != 1 {
            return Err("该任务已变化");
        }
        Ok(())
    }

    /// Deleting a bookmark cannot reset its journal. Reject removal while pending.
    pub fn unbind_task(&mut self, id: &str, revision: u64) -> Result<()> {
        let task = self.task(id, revision)?;
        let target = task.target()?;
        let n = self
            .db
            .execute(
                "DELETE FROM tasks WHERE id=?1 AND revision=?2 AND NOT EXISTS
            (SELECT 1 FROM pending WHERE device=?3 AND host=?4 AND session=?5)",
                params![id, revision, target.device, target.host, target.session],
            )
            .map_err(|_| FAILED)?;
        if n != 1 {
            return Err("存在未决操作或目标已更新，请先核对");
        }
        Ok(())
    }

    /// Bound references cannot be assumed to belong to a default desktop URI handler.
    pub fn bound_tasks(&self) -> Result<std::collections::BTreeSet<String>> {
        let mut query = self
            .db
            .prepare("SELECT id FROM tasks WHERE scope IS NOT NULL LIMIT 201")
            .map_err(|_| FAILED)?;
        let ids = query
            .query_map([], |r| r.get(0))
            .map_err(|_| FAILED)?
            .collect::<rusqlite::Result<std::collections::BTreeSet<String>>>()
            .map_err(|_| FAILED)?;
        if ids.len() > 200 {
            return Err(FAILED);
        }
        Ok(ids)
    }

    /// Retrieve a previous, successfully persisted binding, if any. Never
    /// infer a scope or remember a new one from an unsolicited notification.
    pub fn task_scope(&self, task: &Task) -> Result<Option<String>> {
        let scope:Option<String>=self.db.query_row(
            "SELECT scope FROM tasks WHERE id=? AND revision=? AND instance=? AND provider=? AND reference=?",
            params![task.id,task.revision,task.entry.instance,task.entry.provider,task.entry.reference],
            |row|row.get(0)
        ).map_err(|_|FAILED)?;
        if scope.as_ref().is_some_and(|s| {
            s.len() != 64
                || !s
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        }) {
            return Err(FAILED);
        }
        Ok(scope)
    }

    pub(crate) fn binding(&self, task: &Task) -> Result<Binding> {
        let target = task.target()?;
        self.db.query_row("SELECT q.serial,q.ticket,q.scope,q.receipt FROM queue_links q JOIN pending p ON p.serial=q.serial JOIN tasks t ON t.id=q.task AND q.scope=t.scope
            WHERE q.task=?1 AND p.device=?2 AND p.host=?3 AND p.session=?4",params![task.id,target.device,target.host,target.session],|row|{
            Ok(Binding{op:Operation{target,serial:row.get(0)?},ticket:row.get(1)?,scope:row.get(2)?,receipt:row.get(3)?,created:false})
        }).map_err(|_|"找不到原操作的回执编号")
    }

    /// The binding and reservation are committed or rolled back together.
    pub(crate) fn reserve_queue(
        &mut self,
        task: &Task,
        config: u64,
        scope: String,
    ) -> Result<Binding> {
        self.verify_links()?;
        if !task.can_queue() {
            return Err("该任务当前只允许定位");
        }
        let ticket = format!("mote-{:016x}-{:016x}", local_ref()?, local_ref()?);
        // A queue intent is accepted only when the adapter verified a busy thread.
        let mut created = false;
        let op=self.reserve_if(task.target()?,true,Intent::Queue,&[Intent::Queue],|db,op|{
            let name:String=db.query_row("SELECT reference FROM tasks WHERE id=?1 AND revision=?2 AND provider='codex'
                AND instance='local' AND state='running' AND (SELECT revision FROM config WHERE id=1)=?3",
                params![task.id,task.revision,config],|r|r.get(0)).map_err(|_|FAILED)?;
            if name!=task.entry.reference{return Err(FAILED);}
            created=db.execute("UPDATE tasks SET scope=?1 WHERE id=?2 AND scope IS NULL",
                params![scope,task.id]).map_err(|_|FAILED)?==1;
            if !created && !db.query_row("SELECT scope=?1 FROM tasks WHERE id=?2",params![scope,task.id],|r|r.get::<_,bool>(0)).map_err(|_|FAILED)? {
                return Err("宿主实例已变化，仅允许定位");
            }
            db.execute("INSERT INTO queue_links VALUES(?1,?2,?3,?4,NULL)",params![op.serial,task.id,ticket,scope]).map_err(|_|FAILED)?;
            Ok(())
        })?;
        Ok(Binding {
            op,
            ticket,
            scope,
            receipt: None,
            created,
        })
    }

    pub(crate) fn accept(
        &mut self,
        b: &Binding,
        status: Evidence,
        receipt: Option<&str>,
    ) -> Result<()> {
        if !self.observe_link(b.op, status, Some(b), receipt)? {
            return Err("原操作待核对，请勿重复发送");
        }
        Ok(())
    }
}

impl Task {
    /// Only a manually labelled running task can request an additional host check.
    pub fn can_queue(&self) -> bool {
        self.entry.provider == "codex"
            && self.entry.instance == "local"
            && self.entry.state == "running"
    }
}
