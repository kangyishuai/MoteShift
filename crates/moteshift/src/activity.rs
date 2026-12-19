//! Opt-in, machine-local activity hints. This mailbox has no access to the
//! submission journal, task database, credentials, network or assistant APIs.
//! A hint is never evidence that an operation succeeded or may be repeated.
use crate::{
    storage::{Exclusive, Result, local_ref},
    tasks::{Task, digest, thread_id},
};
use rusqlite::{Connection, OpenFlags, params};
use serde::{Deserialize, Serialize};
use std::{
    cell::Cell,
    collections::BTreeMap,
    fs::{self, File, OpenOptions, TryLockError},
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use zeroize::Zeroizing;

const FILE: &str = "activity-v1.sqlite3";
const GUARD: &str = "activity-v1.lock";
const OFF: &str = "状态接收未开启或已到期";
const FAIL: &str = "无法核对本机状态接收区";
const PERIOD: Duration = Duration::from_secs(3600);
const LIMIT: u64 = 256 * 1024;
const OWNER: i64 = 0x4d534831;
const KINDS: [&str; 7] = [
    "started",
    "working",
    "question",
    "permission",
    "stopped",
    "problem",
    "closed",
];

#[derive(Deserialize)]
struct HostEvent {
    session_id: String,
    hook_event_name: String,
    notification_type: Option<String>,
    agent_id: Option<String>,
    agent_type: Option<String>,
    parent_tool_use_id: Option<String>,
    // Never mix an adapter record and fields from an untrusted host event.
    v: Option<serde::de::IgnoredAny>,
    reference: Option<serde::de::IgnoredAny>,
    event: Option<serde::de::IgnoredAny>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Note {
    v: u8,
    reference: String,
    event: String,
}

fn key(provider: &str, reference: &str) -> Result<String> {
    if !matches!(
        provider,
        "codex" | "claude" | "dsh" | "opencode" | "antigravity"
    ) || reference.is_empty()
        || reference.len() > 144
        || !reference
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
    {
        return Err(OFF);
    }
    let reference = if provider == "codex" {
        thread_id(reference)?
    } else {
        reference.to_string()
    };
    Ok(digest(&format!(
        "activity-v1\0{provider}\0local\0{reference}"
    )))
}

fn decode(provider: &str, bytes: &[u8]) -> Result<(String, i64)> {
    if bytes.is_empty() || bytes.len() > LIMIT as usize {
        return Err(OFF);
    }
    // The portable record has exactly three fields. Standard command hooks
    // can include prompts and tool input. Skip all unrecognized JSON values.
    let (reference, mark) = if let Ok(note) = serde_json::from_slice::<Note>(bytes) {
        if note.v != 1 {
            return Err(OFF);
        }
        let index = KINDS.iter().position(|&s| s == note.event).ok_or(OFF)?;
        (note.reference, index as i64)
    } else {
        if !matches!(provider, "codex" | "claude" | "dsh") {
            return Err(OFF);
        }
        let event: HostEvent = serde_json::from_slice(bytes).map_err(|_| OFF)?;
        if event.agent_id.is_some()
            || event.agent_type.is_some()
            || event.parent_tool_use_id.is_some()
            || event.v.is_some()
            || event.reference.is_some()
            || event.event.is_some()
        {
            return Err(OFF);
        }
        let mark = match event.hook_event_name.as_str() {
            "SessionStart" => 0,
            "UserPromptSubmit" => 1,
            "Elicitation" if provider == "claude" => 2,
            "Notification" if provider == "claude" => match event.notification_type.as_deref() {
                Some("permission_prompt") => 3,
                Some("elicitation_dialog" | "idle_prompt") => 2,
                _ => return Err(OFF),
            },
            "PermissionRequest" => 3,
            "Stop" => 4,
            "Interrupt" if provider == "codex" => 4,
            "StopFailure" if provider == "claude" => 5,
            "SessionEnd" => 6,
            _ => return Err(OFF),
        };
        (event.session_id, mark)
    };
    Ok((key(provider, &reference)?, mark))
}

fn clock() -> Result<u64> {
    let t = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| OFF)?;
    u64::try_from(t.as_micros()).map_err(|_| OFF)
}

fn database(dir: &Path, allow_create: bool) -> Result<Connection> {
    let file = dir.canonicalize().map_err(|_| OFF)?.join(FILE);
    if dir.is_symlink()
        || !dir.is_dir()
        || file.is_symlink()
        || (file.exists() && !file.is_file())
        || (!file.exists() && !allow_create)
    {
        return Err(OFF);
    }
    let fresh = !file.exists();
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE
        | OpenFlags::SQLITE_OPEN_NO_MUTEX
        | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    if fresh {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let db = Connection::open_with_flags(file, flags).map_err(|_| FAIL)?;
    // The UI must never queue behind a helper while a lock or stop is pending.
    db.busy_timeout(if allow_create {
        Duration::ZERO
    } else {
        Duration::from_millis(75)
    })
    .map_err(|_| FAIL)?;
    db.execute_batch("PRAGMA trusted_schema=OFF;PRAGMA secure_delete=ON;")
        .map_err(|_| FAIL)?;
    if fresh {
        db.execute_batch(
            "BEGIN IMMEDIATE;
             PRAGMA application_id=0x4d534831;
             CREATE TABLE signal(
              route TEXT PRIMARY KEY, generation TEXT NOT NULL, after_us INTEGER NOT NULL,
              until_us INTEGER NOT NULL, seen INTEGER, kind INTEGER CHECK(kind BETWEEN 0 AND 6)
             ) STRICT;
             COMMIT;",
        )
        .map_err(|_| FAIL)?;
    }
    let owner: i64 = db
        .pragma_query_value(None, "application_id", |r| r.get(0))
        .map_err(|_| FAIL)?;
    let unexpected: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name NOT LIKE 'sqlite_%'
          AND NOT (name='signal' AND type='table')",
            [],
            |r| r.get(0),
        )
        .map_err(|_| FAIL)?;
    if owner != OWNER || unexpected != 0 {
        return Err(FAIL);
    }
    Ok(db)
}

fn guard_path(dir: &Path, generation: &str) -> Result<PathBuf> {
    if generation.len() != 32 || !generation.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(OFF);
    }
    Ok(dir.join(format!("activity-{generation}.lock")))
}
fn held(path: &Path) -> bool {
    if path.is_symlink() || !path.is_file() {
        return false;
    }
    let Ok(guard) = OpenOptions::new().read(true).write(true).open(path) else {
        return false;
    };
    // Readers must not mistake a concurrent reader of an abandoned lock for
    // the live workspace. Only the owner requests an exclusive lock.
    match guard.try_lock_shared() {
        Ok(()) => {
            // The shared probe is finished even if another descriptor
            // temporarily keeps the underlying open file alive.
            let _ = guard.unlock();
            false
        }
        Err(TryLockError::WouldBlock) => true,
        Err(_) => false,
    }
}

/// Receive at most one bounded event on a local noninteractive command's stdin.
/// No input text is returned or logged. Inactive, stale and unknown routes fail closed.
pub fn ingest(dir: &Path, provider: &str, input: impl Read) -> Result<()> {
    let began = clock()?;
    if dir.is_symlink() || !held(&dir.join(GUARD)) {
        return Err(OFF);
    }
    let mut bytes = Zeroizing::new(Vec::new());
    input
        .take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| OFF)?;
    let (route, kind) = decode(provider, &bytes)?;
    drop(bytes);
    let mut connection = database(dir, false)?;
    let db = connection
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| OFF)?;
    let now = clock()?;
    if now < began || now - began > 2_000_000 {
        return Err(OFF);
    }
    let generation:String=db.query_row(
        "SELECT generation FROM signal WHERE route=? AND after_us<? AND until_us>? AND (seen IS NULL OR seen<?)",
        params![route,began,now,began],|r|r.get(0)).map_err(|_|OFF)?;
    if !held(&guard_path(dir, &generation)?) {
        return Err(OFF);
    }
    let affected = db
        .execute(
            "UPDATE signal SET seen=?,kind=? WHERE route=? AND generation=?
        AND after_us<? AND until_us>? AND (seen IS NULL OR seen<?)",
            params![began, kind, route, generation, began, clock()?, began],
        )
        .map_err(|_| OFF)?;
    if affected != 1 || !held(&guard_path(dir, &generation)?) {
        return Err(OFF);
    }
    db.commit().map_err(|_| OFF)
}

// No SQLite calls or filesystem traversal on the urgent native signal path.
struct Receiver {
    id: String,
    approval: String,
    file: Mutex<Option<Exclusive>>,
    stopped: std::sync::Once,
}
impl Receiver {
    fn live(&self) -> bool {
        self.file.lock().is_ok_and(|f| f.is_some())
    }
    fn stop(&self) {
        // Concurrent stops must return only after the same release finishes.
        // Do not hold the receiver map or the file slot mutex during unlock.
        self.stopped.call_once(|| {
            let guard = self.file.lock().unwrap_or_else(|e| e.into_inner()).take();
            drop(guard);
        });
    }
}
#[derive(Default)]
struct Handles {
    epoch: u64,
    receivers: Vec<Weak<Receiver>>,
}

/// A handle safe to use from system notifications, before queued UI work.
/// The epoch invalidates outstanding enrollment dialogs as well as future
/// arms that were already queued when the stop arrived.
#[derive(Clone, Default)]
pub struct Shutoff(Arc<Mutex<Handles>>);
impl Shutoff {
    /// Capture the current epoch when preparing an enrollment confirmation.
    pub fn epoch(&self) -> u64 {
        self.0.lock().map_or(u64::MAX, |s| s.epoch)
    }
    fn add(&self, epoch: u64, receiver: &Arc<Receiver>) -> Result<()> {
        let mut s = self.0.lock().map_err(|_| OFF)?;
        s.receivers.retain(|r| r.strong_count() > 0);
        if epoch == u64::MAX || s.epoch != epoch || s.receivers.len() >= 16 {
            return Err(OFF);
        }
        s.receivers.push(Arc::downgrade(receiver));
        Ok(())
    }
    fn retire(&self, matches: impl Fn(&Receiver) -> bool) {
        let receivers = {
            let mut s = self.0.lock().unwrap_or_else(|e| e.into_inner());
            s.epoch = s.epoch.saturating_add(1);
            s.receivers
                .iter()
                .filter_map(Weak::upgrade)
                .filter(|r| matches(r))
                .collect::<Vec<_>>()
        };
        for receiver in receivers {
            receiver.stop();
        }
    }
    /// Revoke every active receiver and all unused prompts.
    pub fn revoke(&self) {
        self.retire(|_| true);
    }
    /// Stop immediately, even if the normal UI queue is saturated.
    pub fn incoming(&self, r: &serde_json::Value) {
        match r["type"].as_str() {
            Some(
                "lock" | "emergency" | "private" | "save" | "rollback" | "import_apply"
                | "task_watch_end",
            ) => self.revoke(),
            Some("task_watch_stop" | "task_mark" | "task_remove") => {
                self.retire(|v| v.id == r["id"])
            }
            Some("task_watch_cancel") => self.retire(|v| v.approval == r["token"]),
            _ => {}
        }
    }
}

struct Lease {
    path: PathBuf,
    receiver: Arc<Receiver>,
    generation: String,
    route: String,
    revision: u64,
    expires: Instant,
    started_us: u64,
    until_us: u64,
}
impl Drop for Lease {
    fn drop(&mut self) {
        self.receiver.stop();
        let _ = fs::remove_file(&self.path);
    }
}

/// The UI may use this as a navigation hint only. It has no operation ID.
#[derive(Debug, Serialize)]
pub struct Hint {
    /// A bounded event label. None until the first matched event.
    pub kind: Option<&'static str>,
    /// Time since the hook process started, not the age of a host turn.
    pub age: Option<u64>,
    /// Remaining local opt-in period, in seconds.
    pub remaining: u64,
}

/// Explicit, bounded watch list for the current user's unlocked workspace.
pub struct Watch {
    directory: PathBuf,
    db: Connection,
    grants: BTreeMap<String, Lease>,
    retired: Vec<String>,
    retry: Option<Instant>,
    high_water: Cell<u64>,
    _owner: Exclusive,
}
impl Watch {
    /// Only called after explicit local opt-in and acquisition of the app's
    /// single-instance guard. Retire any entries left from an earlier boot.
    pub fn open(dir: &Path) -> Result<Self> {
        let lock = dir.join(GUARD);
        if dir.is_symlink()
            || !dir.is_dir()
            || lock.is_symlink()
            || (lock.exists() && !lock.is_file())
        {
            return Err(FAIL);
        }
        let owner = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(lock)
            .map_err(|_| FAIL)?;
        let owner = Exclusive::acquire(owner).map_err(|_| FAIL)?;
        let db = database(dir, true)?;
        let old = db
            .prepare("SELECT generation FROM signal LIMIT 16")
            .and_then(|mut q| {
                q.query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(|_| FAIL)?;
        db.execute("DELETE FROM signal", []).map_err(|_| FAIL)?;
        for generation in old {
            if let Ok(path) = guard_path(dir, &generation)
                && !path.is_symlink()
                && path.is_file()
            {
                let _ = fs::remove_file(path);
            }
        }
        Ok(Self {
            directory: dir.into(),
            db,
            grants: BTreeMap::new(),
            retired: Vec::new(),
            retry: None,
            high_water: Cell::new(clock()?),
            _owner: owner,
        })
    }
    fn trusted_time(&self) -> Result<u64> {
        let now = clock()?;
        if now < self.high_water.get() {
            return Err(OFF);
        }
        self.high_water.set(now);
        Ok(now)
    }
    fn cleanup(&mut self) {
        if !self.retired.is_empty() {
            let sql = "DELETE FROM signal WHERE generation IN (SELECT value FROM json_each(?))";
            if let Ok(values) = serde_json::to_string(&self.retired)
                && self.db.execute(sql, [values]).is_ok()
            {
                self.retired.clear();
                self.retry = None;
            } else {
                self.retry = Some(Instant::now() + Duration::from_secs(1));
            }
        }
    }
    #[cfg(test)]
    fn start(&mut self, task: &Task) -> Result<()> {
        self.enroll(task, &Shutoff::default(), 0, "fixture")
    }

    /// Enroll an exact local task with its single-use confirmation and the
    /// epoch checked by the UI. A concurrent stop always retires its handle.
    pub fn enroll(
        &mut self,
        task: &Task,
        gate: &Shutoff,
        epoch: u64,
        approval: &str,
    ) -> Result<()> {
        self.cleanup();
        if !self.retired.is_empty() || approval.is_empty() || epoch != gate.epoch() {
            return Err(OFF);
        }
        if task.entry.instance != "local"
            || self.grants.len() >= 16
            || self.grants.contains_key(&task.id)
        {
            return Err("请先关闭原来的状态接收，最多开启 16 个任务");
        }
        let route = key(&task.entry.provider, &task.entry.reference)?;
        let generation = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let path = guard_path(&self.directory, &generation)?;
        let now = self.trusted_time()?;
        let until = now.checked_add(PERIOD.as_micros() as u64).ok_or(FAIL)?;
        let file = File::create_new(&path).map_err(|_| FAIL)?;
        let file = match Exclusive::acquire(file) {
            Ok(lock) => lock,
            Err(_) => {
                let _ = fs::remove_file(&path);
                return Err(FAIL);
            }
        };
        let lease = Lease {
            receiver: Arc::new(Receiver {
                id: task.id.clone(),
                approval: approval.into(),
                file: Mutex::new(Some(file)),
                stopped: std::sync::Once::new(),
            }),
            path,
            route,
            generation,
            revision: task.revision,
            expires: Instant::now() + PERIOD,
            started_us: now,
            until_us: until,
        };
        gate.add(epoch, &lease.receiver)?;
        self.db
            .execute(
                "INSERT INTO signal(route,generation,after_us,until_us)VALUES(?,?,?,?)",
                params![lease.route, lease.generation, now, until],
            )
            .map_err(|_| FAIL)?;
        let enabled = lease.receiver.live();
        self.grants.insert(task.id.clone(), lease);
        if !enabled {
            self.stop(&task.id);
            return Err(OFF);
        }
        Ok(())
    }
    /// A stop invalidates the lock even if the database is busy.
    pub fn stop(&mut self, id: &str) {
        if let Some(g) = self.grants.remove(id) {
            self.retired.push(g.generation.clone());
            drop(g);
            self.cleanup();
        }
    }
    /// Release all file locks together, then try a single bounded cleanup.
    /// Keep this object alive while deadline() reports a pending cleanup.
    pub fn stop_all(&mut self) {
        if self.grants.is_empty() {
            return;
        }
        let leases = std::mem::take(&mut self.grants);
        self.retired
            .extend(leases.values().map(|g| g.generation.clone()));
        drop(leases);
        self.cleanup();
    }
    /// Next expiry or retry. None once the mailbox is inactive and clean.
    pub fn deadline(&self) -> Option<Instant> {
        self.grants
            .values()
            .map(|g| g.expires)
            .chain(self.retry)
            .min()
    }
    /// Eliminate expired leases without waking or querying any assistant.
    pub fn expire(&mut self) -> bool {
        if self.retry.is_some_and(|t| t <= Instant::now()) {
            self.cleanup();
        }
        let now = self.trusted_time().ok();
        let stale: Vec<_> = self
            .grants
            .iter()
            .filter(|(_, l)| {
                !l.receiver.live()
                    || l.expires <= Instant::now()
                    || !now.is_some_and(|n| (l.started_us..l.until_us).contains(&n))
            })
            .map(|(id, _)| id.clone())
            .collect();
        if stale.is_empty() {
            return false;
        }
        for id in &stale {
            if let Some(g) = self.grants.remove(id) {
                self.retired.push(g.generation.clone());
            }
        }
        self.cleanup();
        true
    }
    /// Enrollment stays visible and can always be stopped, even if a read fails.
    pub fn subscribed(&self, t: &Task) -> bool {
        self.grants.get(&t.id).is_some_and(|l| {
            l.receiver.live()
                && l.revision == t.revision
                && t.entry.instance == "local"
                && key(&t.entry.provider, &t.entry.reference).is_ok_and(|k| l.route == k)
        })
    }

    /// Show a status only for the unchanged original binding.
    pub fn hint(&self, t: &Task) -> Option<Hint> {
        let lease = self.grants.get(&t.id)?;
        if !self.subscribed(t) {
            return None;
        }
        let remaining = lease
            .expires
            .checked_duration_since(Instant::now())?
            .as_secs();
        let now = self.trusted_time().ok()?;
        let (seen,code):(Option<u64>,Option<usize>)=self.db.query_row(
            "SELECT seen,kind FROM signal WHERE route=? AND generation=? AND after_us<=? AND until_us>?",
            params![lease.route,lease.generation,now,now],|r|Ok((r.get(0)?,r.get(1)?))).ok()?;
        let age = seen
            .and_then(|at| now.checked_sub(at))
            .map(|n| n / 1_000_000);
        let kind = age.and(code).and_then(|n| KINDS.get(n).copied());
        let remaining = remaining.min(lease.until_us.checked_sub(now)? / 1_000_000);
        Some(Hint {
            remaining,
            kind,
            age,
        })
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        self.grants.clear();
        let _ = self.db.execute("DELETE FROM signal", []);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::Entry;
    use serde_json::json;

    const ID: &str = "11111111-1111-4111-8111-111111111112";
    const NOTE: &[u8] = br#"{"v":1,"reference":"sample-local","event":"working"}"#;

    fn fixture(check: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        let dir = std::env::temp_dir().join(format!("moteshift-hints-{}", local_ref()?));
        fs::create_dir(&dir).map_err(|_| FAIL)?;
        let result = check(&dir);
        fs::remove_dir_all(dir).map_err(|_| FAIL)?;
        result
    }

    fn task(provider: &str, reference: &str) -> Task {
        Task {
            id: format!("local-{provider}-{reference}"),
            entry: Entry {
                provider: provider.into(),
                reference: reference.into(),
                instance: "local".into(),
                title: "same name".into(),
                project: "synthetic".into(),
                state: "unknown".into(),
            },
            since: 1,
            revision: 1,
        }
    }

    fn advance() -> Result<()> {
        let prev = clock()?;
        for _ in 0..100 {
            if clock()? > prev {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        Err(FAIL)
    }

    #[test]
    fn only_exact_local_subscriptions_receive_updates() -> Result<()> {
        fixture(|dir| {
            assert!(ingest(dir, "claude", NOTE).is_err());
            assert!(!dir.join(FILE).exists());
            let mut w = Watch::open(dir)?;
            assert!(Watch::open(dir).is_err());
            let mut tasks = Vec::new();
            for p in ["codex", "claude", "dsh", "opencode", "antigravity"] {
                let t = task(p, ID);
                assert!(w.hint(&t).is_none());
                w.start(&t)?;
                assert!(w.start(&t).is_err());
                tasks.push(t);
            }
            assert!(ingest(dir, "claude", NOTE).is_err());
            for (i, t) in tasks.iter().enumerate() {
                advance()?;
                let update = json!({"v":1,"reference":ID,"event":KINDS[i]});
                ingest(dir, &t.entry.provider, update.to_string().as_bytes())?;
                for (j, other) in tasks.iter().enumerate() {
                    let h = w.hint(other).ok_or(FAIL)?;
                    assert_eq!(h.kind, (j <= i).then_some(KINDS[j]));
                    assert!(h.remaining <= 3600);
                }
                let mut stale = t.clone();
                stale.revision += 1;
                assert!(w.hint(&stale).is_none());
                stale = t.clone();
                stale.entry.instance = "foreign".into();
                assert!(w.hint(&stale).is_none());
                stale = t.clone();
                stale.entry.reference = "other".into();
                assert!(w.hint(&stale).is_none());
                assert_eq!(t.entry.state, "unknown");
            }
            assert!(w.start(&task("codex", "title")).is_err());
            assert!(w.start(&task("other", ID)).is_err());
            Ok(())
        })
    }

    #[test]
    fn no_payload_is_written_and_host_events_are_advisory_only() -> Result<()> {
        fixture(|dir| {
            let mut w = Watch::open(dir)?;
            for (p, hook, expected) in [
                ("codex", "Interrupt", "stopped"),
                ("claude", "Elicitation", "question"),
                ("dsh", "PermissionRequest", "permission"),
            ] {
                let t = task(p, ID);
                w.start(&t)?;
                advance()?;
                let payload = json!({"session_id":ID,"hook_event_name":hook,"prompt":"synthetic-secret",
                    "tool_input":{"key":"synthetic-secret"},"cwd":"synthetic-secret","transcript_path":"synthetic-secret"});
                ingest(dir, p, payload.to_string().as_bytes())?;
                let info = w.hint(&t).ok_or(OFF)?;
                assert_eq!(info.kind, Some(expected));
                assert!(info.age.is_some());
                let raw = fs::read(dir.join(FILE)).map_err(|_| FAIL)?;
                for sentinel in [ID, "synthetic-secret", "same name", "transcript_path"] {
                    assert!(
                        !raw.windows(sentinel.len())
                            .any(|s| s == sentinel.as_bytes())
                    );
                }
                assert!(!dir.join("state.sqlite3").exists());
                assert_eq!(t.entry.state, "unknown");
                w.stop(&t.id);
                assert!(w.hint(&t).is_none() && w.deadline().is_none());
                assert!(ingest(dir, p, payload.to_string().as_bytes()).is_err());
            }
            Ok(())
        })
    }

    #[test]
    fn unknown_ambiguous_child_and_oversize_messages_fail_closed() {
        let invalid = [
            r#"{}"#,
            r#"{"v":2,"reference":"abc","event":"working"}"#,
            r#"{"v":1,"reference":"abc","event":"working","extra":0}"#,
            r#"{"v":1,"reference":"abc","event":"working","event":"permission"}"#,
            r#"{"v":1,"reference":"abc","event":"approved"}"#,
            r#"{"v":1,"reference":"../a","event":"stopped"}"#,
            r#"{"v":1,"reference":"a","event":"working","session_id":"b","hook_event_name":"Stop"}"#,
            r#"{"session_id":"a","hook_event_name":"Notification","notification_type":"unknown"}"#,
            r#"{"session_id":"a","hook_event_name":"Stop","agent_id":"sub"}"#,
            r#"{"session_id":"a","hook_event_name":"Stop","parent_tool_use_id":"sub"}"#,
            r#"{"session_id":"a","hook_event_name":"SessionStart","agent_type":"child"}"#,
            r#"{"session_id":"a","hook_event_name":"Approve"}"#,
        ];
        for raw in invalid {
            assert!(decode("claude", raw.as_bytes()).is_err());
        }
        let mut big = NOTE.to_vec();
        big.resize(LIMIT as usize + 1, b' ');
        assert!(decode("claude", &big).is_err());
        let host=br#"{"session_id":"a","hook_event_name":"Notification","notification_type":"permission_prompt"}"#;
        assert!(decode("claude", host).is_ok_and(|(_, kind)| kind == 3));
        assert!(decode("opencode", host).is_err() && decode("antigravity", host).is_err());
    }

    #[test]
    fn status_messages_never_settle_a_real_queue_reservation() -> Result<()> {
        use crate::storage::Store;
        fixture(|dir| {
            let mut store = Store::open(dir)?;
            let config = store.settings()?.0;
            let mut data = task("codex", ID).entry;
            data.state = "running".into();
            let id = store.bind_task(data, 1)?;
            let bound = store.task(&id, 1)?;
            let op = store
                .reserve_queue(&bound, config, digest("synthetic scope"))?
                .op;
            let mut w = Watch::open(dir)?;
            w.start(&bound)?;
            for kind in KINDS {
                advance()?;
                let note = json!({"v":1,"reference":ID,"event":kind}).to_string();
                ingest(dir, "codex", note.as_bytes())?;
                assert_eq!(w.hint(&bound).ok_or(FAIL)?.kind, Some(kind));
                assert_eq!(store.binding(&bound)?.op, op);
                assert!(store.journal()?.blocked(op.target));
                assert_eq!(store.task(&id, 1)?.entry.state, "running");
            }
            drop(w);
            drop(store);
            let again = Store::open(dir)?;
            assert_eq!(again.binding(&bound)?.op, op);
            assert!(again.journal()?.blocked(op.target));
            Ok(())
        })
    }

    #[test]
    fn stopping_revokes_the_channel_even_with_a_second_handle() -> Result<()> {
        fixture(|dir| {
            let t = task("claude", "sample-local");
            let mut w = Watch::open(dir)?;
            w.start(&t)?;
            advance()?;
            let lease = w.grants.get(&t.id).ok_or(FAIL)?;
            // A second descriptor shares the same underlying open file.
            let other = lease
                .receiver
                .file
                .lock()
                .map_err(|_| FAIL)?
                .as_ref()
                .ok_or(FAIL)?
                .try_clone()
                .map_err(|_| FAIL)?;
            let path = lease.path.clone();
            assert!(held(&path));
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|threads| {
                for _ in 0..2 {
                    threads.spawn(|| {
                        start.wait();
                        lease.receiver.stop();
                        assert!(!held(&path));
                    });
                }
            });
            assert!(
                !held(&path),
                "inactive receiver still appears to be accepting events"
            );
            assert!(ingest(dir, "claude", NOTE).is_err());
            drop(other);
            Ok(())
        })
    }

    #[test]
    fn closing_workspace_revokes_ownership_even_with_a_second_handle() -> Result<()> {
        fixture(|dir| {
            let w = Watch::open(dir)?;
            let other = w._owner.try_clone().map_err(|_| FAIL)?;
            assert!(held(&dir.join(GUARD)));
            drop(w);
            assert!(
                !held(&dir.join(GUARD)),
                "closed workspace still reports a live owner"
            );
            let new = Watch::open(dir)?;
            drop(other);
            assert!(held(&dir.join(GUARD)));
            drop(new);
            Ok(())
        })
    }

    #[test]
    fn expired_interrupted_and_abandoned_entries_cannot_reopen() -> Result<()> {
        fixture(|dir| {
            let t = task("claude", "sample-local");
            let mut w = Watch::open(dir)?;
            w.start(&t)?;
            advance()?;
            ingest(dir, "claude", NOTE)?;
            w.grants.get_mut(&t.id).ok_or(FAIL)?.expires = Instant::now();
            assert!(w.expire() && w.deadline().is_none());
            assert!(ingest(dir, "claude", NOTE).is_err());
            w.start(&t)?;
            let old = w.grants.get_mut(&t.id).ok_or(FAIL)?;
            let path = old.path.clone();
            old.receiver.stop();
            let other = File::open(&path).map_err(|_| FAIL)?;
            other.try_lock_shared().map_err(|_| FAIL)?;
            assert!(!held(&path));
            assert!(ingest(dir, "claude", NOTE).is_err());
            drop(other);
            drop(w);
            assert!(!path.exists() && !held(&dir.join(GUARD)));
            let mut w = Watch::open(dir)?;
            assert!(w.hint(&t).is_none());
            w.start(&t)?;
            assert!(w.hint(&t).is_some_and(|h| h.kind.is_none()));
            Ok(())
        })
    }

    #[test]
    fn delayed_stdin_never_crosses_a_subscription_change() -> Result<()> {
        struct Delayed<F> {
            before: Option<F>,
            bytes: &'static [u8],
        }
        impl<F: FnOnce()> Read for Delayed<F> {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                if let Some(f) = self.before.take() {
                    f();
                }
                self.bytes.read(out)
            }
        }
        fixture(|dir| {
            let mut w = Watch::open(dir)?;
            let t = task("claude", "sample-local");
            w.start(&t)?;
            advance()?;
            let input = Delayed {
                before: Some(|| {
                    w.stop(&t.id);
                    assert!(w.start(&t).is_ok());
                }),
                bytes: NOTE,
            };
            assert!(ingest(dir, "claude", input).is_err());
            assert!(w.hint(&t).is_some_and(|h| h.kind.is_none()));
            Ok(())
        })
    }

    #[test]
    fn immediate_stop_rejects_stale_attempts_without_waiting_for_sql() -> Result<()> {
        fixture(|dir| {
            let mut w = Watch::open(dir)?;
            let gate = Shutoff::default();
            let a = task("claude", "sample-local");
            let b = task("dsh", "sample-local");
            let old = gate.epoch();
            w.enroll(&a, &gate, old, "A")?;
            w.enroll(&b, &gate, old, "B")?;
            advance()?;
            ingest(dir, "claude", NOTE)?;
            let busy = database(dir, false)?;
            busy.execute_batch("BEGIN IMMEDIATE").map_err(|_| FAIL)?;
            gate.incoming(&json!({"type":"task_watch_stop","id":a.id}));
            assert!(!w.subscribed(&a) && w.subscribed(&b));
            assert!(w.expire() && w.retry.is_some());
            busy.execute_batch("ROLLBACK").map_err(|_| FAIL)?;
            assert!(ingest(dir, "claude", NOTE).is_err());
            ingest(dir, "dsh", NOTE)?;
            assert!(w.enroll(&a, &gate, old, "A").is_err());
            w.enroll(&a, &gate, gate.epoch(), "next A")?;
            assert!(w.retired.is_empty() && w.retry.is_none());
            assert!(w.hint(&a).is_some_and(|h| h.kind.is_none()));
            gate.incoming(&json!({"type":"task_watch_cancel","token":"A"}));
            assert!(w.subscribed(&a));
            gate.incoming(&json!({"type":"task_watch_cancel","token":"next A"}));
            assert!(!w.subscribed(&a) && w.subscribed(&b));
            advance()?;
            assert!(ingest(dir, "claude", NOTE).is_err());
            gate.revoke();
            assert!(ingest(dir, "dsh", NOTE).is_err());
            assert!(w.expire() && w.deadline().is_none());
            let left: i64 = busy
                .query_row("SELECT count(*) FROM signal", [], |row| row.get(0))
                .map_err(|_| FAIL)?;
            assert_eq!(left, 0);
            Ok(())
        })
    }

    #[test]
    fn clearing_every_receiver_still_retries_when_the_writer_is_busy() -> Result<()> {
        fixture(|dir| {
            let mut w = Watch::open(dir)?;
            let t = task("claude", "sample-local");
            w.start(&t)?;
            advance()?;
            ingest(dir, "claude", NOTE)?;
            let busy = database(dir, false)?;
            busy.execute_batch("BEGIN IMMEDIATE").map_err(|_| FAIL)?;
            w.stop_all();
            assert!(!w.subscribed(&t) && w.deadline().is_some());
            busy.execute_batch("ROLLBACK").map_err(|_| FAIL)?;
            assert!(ingest(dir, "claude", NOTE).is_err());
            w.retry = Some(Instant::now());
            w.expire();
            assert!(w.deadline().is_none());
            let left: i64 = busy
                .query_row("SELECT count(*) FROM signal", [], |r| r.get(0))
                .map_err(|_| FAIL)?;
            assert_eq!(left, 0);
            Ok(())
        })
    }

    #[test]
    fn clock_rollback_retires_a_grant_instead_of_refreshing_old_events() -> Result<()> {
        fixture(|dir| {
            let mut w = Watch::open(dir)?;
            let t = task("claude", "sample-local");
            w.start(&t)?;
            advance()?;
            ingest(dir, "claude", NOTE)?;
            assert!(w.hint(&t).is_some_and(|h| h.kind.is_some()));
            w.high_water.set(clock()? + 100_000_000);
            assert!(w.hint(&t).is_none());
            assert!(w.expire() && w.deadline().is_none());
            assert!(ingest(dir, "claude", NOTE).is_err());
            Ok(())
        })
    }

    #[test]
    fn unrelated_databases_and_overflow_are_not_accepted() -> Result<()> {
        fixture(|dir| {
            let db = Connection::open(dir.join(FILE)).map_err(|_| FAIL)?;
            db.execute_batch("CREATE TABLE signal(note TEXT);INSERT INTO signal VALUES('keep');")
                .map_err(|_| FAIL)?;
            assert!(Watch::open(dir).is_err());
            let text: String = db
                .query_row("SELECT note FROM signal", [], |r| r.get(0))
                .map_err(|_| FAIL)?;
            assert_eq!(text, "keep");
            Ok(())
        })?;
        fixture(|dir| {
            let mut w = Watch::open(dir)?;
            for n in 0..16 {
                w.start(&task("opencode", &format!("id-{n}")))?;
            }
            assert!(w.start(&task("claude", "extra")).is_err());
            Ok(())
        })
    }
}
