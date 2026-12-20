//! Transactional, per-user storage. Settings restore never rewrites the operation journal.

mod recovery;
use crate::config::{Preferences, Service};
use moteshift_core::agent::{Conversation, Evidence, Intent, Journal, Operation};
pub use recovery::RecognizerPoint;
use rusqlite::{Connection, TransactionBehavior, params};
use std::path::Path;
use std::time::Duration;

/// Avoid echoing raw DB errors (which may include private names or values).
pub type Result<T> = std::result::Result<T, &'static str>;
const BROKEN: &str = "本地数据不可用。保留原文件，停止自动提交。";
const BUSY: &str = "数据已被更新，请重新加载";
const PERSIST: &str = "保存失败，未执行后续操作";

/// Own a lock on one independently opened file. Closing only this
/// descriptor may leave the lock live through a temporary duplicate.
pub struct Exclusive(std::fs::File);
impl Exclusive {
    /// Do not wait for a different owner. Only a successful acquisition
    /// can construct a guard, so a failed attempt never unlocks a peer.
    pub fn acquire(file: std::fs::File) -> std::result::Result<Self, std::fs::TryLockError> {
        file.try_lock()?;
        Ok(Self(file))
    }
    #[cfg(test)]
    pub(crate) fn try_clone(&self) -> std::io::Result<std::fs::File> {
        self.0.try_clone()
    }
}
impl Drop for Exclusive {
    fn drop(&mut self) {
        // Normal shutdown releases the lock before File closes. An OS
        // cleanup failure cannot authorize a replacement owner.
        let _ = self.0.unlock();
    }
}

/// Uses SQLite's write transaction as the single-writer boundary.
pub struct Store {
    pub(crate) db: Connection,
    uncertain: bool,
}

impl Store {
    /// Open an isolated application directory. Never silently replace a broken journal.
    pub fn open(dir: &Path) -> Result<Self> {
        if dir.is_symlink() {
            return Err(BROKEN);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)
                .map_err(|_| BROKEN)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir_all(dir).map_err(|_| BROKEN)?;
        let file = dir.join("state.sqlite3");
        let marker = dir.join("installed");
        if file.is_symlink() || marker.is_symlink() || (!file.exists() && marker.exists()) {
            return Err(BROKEN);
        }
        let fresh = !file.exists();
        let mut db = Connection::open(&file).map_err(|_| BROKEN)?;
        db.busy_timeout(Duration::from_millis(200))
            .map_err(|_| BROKEN)?;
        db.execute_batch(
            "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON;
                          PRAGMA synchronous=FULL; PRAGMA secure_delete=ON;",
        )
        .map_err(|_| BROKEN)?;
        if fresh {
            let txn = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| PERSIST)?;
            txn.execute_batch("
                CREATE TABLE config(id INTEGER PRIMARY KEY CHECK(id=1),revision INTEGER NOT NULL,
                    data TEXT NOT NULL,previous TEXT);
                CREATE TABLE journal(id INTEGER PRIMARY KEY CHECK(id=1),high_water INTEGER NOT NULL);
                CREATE TABLE pending(serial INTEGER PRIMARY KEY,device INTEGER NOT NULL,host INTEGER NOT NULL,
                    session INTEGER NOT NULL,queued INTEGER NOT NULL CHECK (queued IN (0,1)));
                CREATE TABLE history(id INTEGER PRIMARY KEY AUTOINCREMENT,stamp INTEGER NOT NULL,
                    expires INTEGER NOT NULL,body TEXT NOT NULL);
                INSERT INTO journal VALUES(1,0);
                PRAGMA user_version=1;
            ").map_err(|_|PERSIST)?;
            let initial = serde_json::to_string(&Preferences::default()).map_err(|_| PERSIST)?;
            txn.execute("INSERT INTO config VALUES(1,1,?1,NULL)", [initial])
                .map_err(|_| PERSIST)?;
            txn.commit().map_err(|_| PERSIST)?;
            std::fs::write(&marker, b"1\n").map_err(|_| PERSIST)?;
        }
        let version: u32 = db
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .map_err(|_| BROKEN)?;
        let integrity: String = db
            .pragma_query_value(None, "quick_check", |r| r.get(0))
            .map_err(|_| BROKEN)?;
        if !matches!(version, 1..=3) || integrity != "ok" || !marker.is_file() {
            return Err(BROKEN);
        }
        if version < 3 {
            let txn = db
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .map_err(|_| PERSIST)?;
            if version == 1 {
                txn.execute_batch(crate::tasks::MIGRATE)
                    .map_err(|_| BROKEN)?;
            }
            txn.execute_batch(crate::routines::MIGRATE)
                .map_err(|_| BROKEN)?;
            txn.commit().map_err(|_| PERSIST)?;
        }
        let store = Self {
            db,
            uncertain: false,
        };
        store.settings()?;
        store.journal()?;
        store.verify_links()?;
        Ok(store)
    }

    /// Read and revalidate the active settings plus their optimistic concurrency token.
    pub fn settings(&self) -> Result<(u64, Preferences)> {
        Self::load_current(&self.db)
    }

    fn load_current(db: &Connection) -> Result<(u64, Preferences)> {
        let (revision, s): (u64, String) = db
            .query_row("SELECT revision,data FROM config WHERE id=1 AND revision>0 AND length(CAST(data AS BLOB)) BETWEEN 2 AND 262144", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(|_| BROKEN)?;
        // Stored documents must be complete. Defaults are for explicit imports only.
        let raw = crate::response::parse(s.as_bytes()).ok_or(BROKEN)?;
        let required = serde_json::to_value(Preferences::default()).map_err(|_| BROKEN)?;
        if !required
            .as_object()
            .ok_or(BROKEN)?
            .keys()
            .all(|key| raw.get(key).is_some())
        {
            return Err(BROKEN);
        }
        let mut state: Preferences = serde_json::from_value(raw).map_err(|_| BROKEN)?;
        if state.services.iter().any(Service::is_realtime) {
            return Err(BROKEN);
        }
        // Old v3 clients never see a WebSocket profile as an HTTP service.
        // Both parts are committed in the same transaction. Check the
        // revision again rather than combining two different snapshots.
        if Self::has_realtime_table(db)? {
            let extra:Option<String>=db.query_row(
                "SELECT r.data FROM config c LEFT JOIN live_profiles r ON r.id=1 WHERE c.id=1 AND c.revision=?1 AND (r.id IS NULL OR length(CAST(r.data AS BLOB)) BETWEEN 2 AND 262144)",
                [revision],|row|row.get(0)).map_err(|_|BROKEN)?;
            if let Some(encoded) = extra {
                let profiles: Vec<Service> = serde_json::from_str(&encoded).map_err(|_| BROKEN)?;
                if !profiles.iter().all(Service::is_realtime) {
                    return Err(BROKEN);
                }
                state.services.extend(profiles);
            }
        }
        state.validate()?;
        Ok((revision, state))
    }

    fn has_realtime_table(db: &Connection) -> Result<bool> {
        db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='live_profiles')",[],|row|row.get(0)).map_err(|_|BROKEN)
    }

    /// Keep exactly one portable backup. A stale editor must reload instead of overwriting.
    pub fn save(&mut self, revision: u64, next: &Preferences) -> Result<u64> {
        self.save_configuration(revision, next, None, None, || true)
    }

    fn save_configuration(
        &mut self,
        revision: u64,
        next: &Preferences,
        point: Option<&str>,
        reviewed_previous: Option<&str>,
        allowed: impl Fn() -> bool,
    ) -> Result<u64> {
        next.validate()?;
        let (rev, active) = self.settings()?;
        if rev != revision {
            return Err(BUSY);
        }
        let mut compatible = next.clone();
        compatible.services.retain(|v| !v.is_realtime());
        let realtime = next
            .services
            .iter()
            .filter(|s| s.is_realtime())
            .collect::<Vec<_>>();
        let data = serde_json::to_string(&compatible).map_err(|_| PERSIST)?;
        let previous = active.backup()?;
        let txn = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| PERSIST)?;
        let changed = txn
            .execute(
                "UPDATE config SET revision=revision+1,data=?1,previous=?2
                               WHERE id=1 AND revision=?3 AND (?4 IS NULL OR previous=?4)",
                params![data, previous, revision, reviewed_previous],
            )
            .map_err(|_| PERSIST)?;
        if changed != 1 {
            return Err(BUSY);
        }
        recovery::reconcile(&txn, &active, next, point)?;
        if !realtime.is_empty() {
            let profiles = serde_json::to_string(&realtime).map_err(|_| PERSIST)?;
            txn.execute_batch("CREATE TABLE IF NOT EXISTS live_profiles(id INTEGER PRIMARY KEY CHECK(id=1),data TEXT NOT NULL);").map_err(|_|PERSIST)?;
            txn.execute("INSERT INTO live_profiles(id,data) VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET data=excluded.data",[profiles]).map_err(|_|PERSIST)?;
        } else if Self::has_realtime_table(&txn)? {
            txn.execute("DELETE FROM live_profiles", [])
                .map_err(|_| PERSIST)?;
        }
        if next.history_minutes == 0
            || next.history_minutes < active.history_minutes
            || next.private_apps != active.private_apps
        {
            txn.execute("DELETE FROM history", [])
                .map_err(|_| PERSIST)?;
        }
        // The last admission point follows all database waits. The guard
        // only reads local cancellation and time, never calls platform I/O.
        if !allowed() {
            return Err("本次恢复已取消或过期");
        }
        txn.commit().map_err(|_| PERSIST)?;
        Ok(revision + 1)
    }

    /// Read the bounded portable snapshot from this exact configuration
    /// version. A rollback keeps these same bytes through the write check.
    pub fn previous(&self, revision: u64) -> Result<String> {
        let old: Option<String> = self
            .db
            .query_row(
                "SELECT previous FROM config WHERE id=1 AND revision=?1 AND
            (previous IS NULL OR length(CAST(previous AS BLOB)) BETWEEN 2 AND 262144)",
                [revision],
                |r| r.get(0),
            )
            .map_err(|_| "原配置或快照已变化，请重新检查")?;
        old.ok_or("没有可恢复的上一版")
    }

    /// Apply a reviewed subset once. Use the prior snapshot as a second
    /// compare-and-set condition for rollback. The final predicate runs
    /// inside a write transaction and must not block or perform I/O.
    pub fn apply_restore(
        &mut self,
        revision: u64,
        plan: &crate::config::RestorePlan,
        groups: &[String],
        previous: Option<&str>,
        allowed: impl Fn() -> bool,
    ) -> Result<(u64, Preferences)> {
        let (current, active) = self.settings()?;
        if current != revision || !allowed() {
            return Err(BUSY);
        }
        let next = plan.selected(&active, groups)?;
        if let Some(prior) = previous
            && crate::config::RestorePlan::read(&active, prior)?.selected(&active, groups)? != next
        {
            return Err(BUSY);
        }
        let saved = self.save_configuration(revision, &next, None, previous, allowed)?;
        Ok((saved, next))
    }

    /// Restore the prior portable configuration. No task, permission or credential is restored.
    pub fn rollback(&mut self, revision: u64) -> Result<u64> {
        let old = self.previous(revision)?;
        let current = self.settings()?.1;
        self.save_configuration(revision, &current.restore(&old)?, None, Some(&old), || true)
    }

    fn load_pending(db: &Connection) -> Result<Journal> {
        let high: u64 = db
            .query_row("SELECT high_water FROM journal WHERE id=1", [], |r| {
                r.get(0)
            })
            .map_err(|_| BROKEN)?;
        let mut stmt = db
            .prepare("SELECT device,host,session,serial,queued FROM pending LIMIT 65")
            .map_err(|_| BROKEN)?;
        let rows = stmt
            .query_map([], |r| {
                let target = Conversation {
                    device: r.get(0)?,
                    host: r.get(1)?,
                    session: r.get(2)?,
                };
                let op = Operation {
                    target,
                    serial: r.get(3)?,
                };
                let queued: bool = r.get(4)?;
                Ok((
                    op,
                    if queued {
                        Evidence::Queued
                    } else {
                        Evidence::Unknown
                    },
                ))
            })
            .map_err(|_| BROKEN)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| BROKEN)?;
        Journal::restore(high, &rows).ok_or(BROKEN)
    }

    /// Snapshot for display only. All mutations read again under a write transaction.
    pub fn journal(&self) -> Result<Journal> {
        if self.uncertain {
            return Err(BROKEN);
        }
        Self::load_pending(&self.db)
    }

    /// Persist a minimal reservation before sending. Never store the outgoing message.
    pub fn reserve(
        &mut self,
        target: Conversation,
        busy: bool,
        intent: Intent,
        supported: &[Intent],
    ) -> Result<Operation> {
        self.reserve_if(target, busy, intent, supported, |_, _| Ok(()))
    }

    pub(crate) fn reserve_if(
        &mut self,
        target: Conversation,
        busy: bool,
        intent: Intent,
        supported: &[Intent],
        check: impl FnOnce(&Connection, Operation) -> Result<()>,
    ) -> Result<Operation> {
        if self.uncertain {
            return Err(BROKEN);
        }
        let txn = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| PERSIST)?;
        Self::load_current(&txn)?;
        let mut live = Self::load_pending(&txn)?;
        let op = live
            .reserve(target, busy, Some(intent), supported, |_| true)
            .ok_or("会话待核对，或不支持该提交方式")?;
        txn.execute(
            "INSERT INTO pending VALUES(?1,?2,?3,?4,0)",
            params![op.serial, target.device, target.host, target.session],
        )
        .map_err(|_| PERSIST)?;
        check(&txn, op)?;
        txn.execute("UPDATE journal SET high_water=?1 WHERE id=1", [op.serial])
            .map_err(|_| PERSIST)?;
        txn.commit().map_err(|_| PERSIST)?;
        Ok(op)
    }

    /// Failure while recording an acknowledged receipt blocks further mutation.
    /// Re-open only from verified storage after a failed transaction.
    pub fn reconcile(&mut self, op: Operation, evidence: Evidence) -> Result<bool> {
        if self.uncertain {
            return Err(BROKEN);
        }
        // A reservation may already have reached the host. A negative event
        // from an older connection is never enough to undo a possible send.
        if evidence == Evidence::NotReceived || (op.target.device == 1 && op.target.host == 3) {
            // A model switch is settled only by its issuing adapter, never
            // by the generic ledger or a later snapshot of the same model.
            return Ok(false);
        }
        self.observe_link(op, evidence, None, None)
    }

    pub(crate) fn observe_link(
        &mut self,
        op: Operation,
        evidence: Evidence,
        ticket: Option<&crate::tasks::Binding>,
        receipt: Option<&str>,
    ) -> Result<bool> {
        if self.uncertain {
            return Err(BROKEN);
        }
        let result = self.reconcile_tx(op, evidence, ticket, receipt, None);
        if result.is_err() {
            self.uncertain = true;
        }
        result
    }

    /// Only the writer that failed to claim its one-shot gate can provide
    /// this negative evidence. Remove a first-use binding in the same commit.
    pub(crate) fn abandon_model(
        &mut self,
        op: Operation,
        task: &crate::tasks::Task,
        created: Option<&str>,
    ) -> Result<bool> {
        if self.uncertain || task.entry.provider != "opencode" || task.target()? != op.target {
            return Err(BROKEN);
        }
        let result = self.reconcile_tx(
            op,
            Evidence::NotReceived,
            None,
            None,
            created.map(|scope| (task, scope)),
        );
        if result.is_err() {
            self.uncertain = true;
        }
        result
    }

    /// Only immediately after closing a never-claimed local writer.
    /// A reloaded link cannot roll back an earlier host association.
    pub(crate) fn abandon_codex(
        &mut self,
        task: &crate::tasks::Task,
        b: &crate::tasks::Binding,
    ) -> Result<()> {
        if self.uncertain
            || !task.can_queue()
            || task.target()? != b.op.target
            || b.receipt.is_some()
        {
            return Err(BROKEN);
        }
        let result = self.reconcile_tx(
            b.op,
            Evidence::NotReceived,
            Some(b),
            None,
            b.created.then_some((task, b.scope.as_str())),
        );
        match result {
            Ok(true) => Ok(()),
            Ok(false) => Err(BROKEN),
            Err(e) => {
                self.uncertain = true;
                Err(e)
            }
        }
    }

    fn reconcile_tx(
        &mut self,
        op: Operation,
        evidence: Evidence,
        ticket: Option<&crate::tasks::Binding>,
        receipt: Option<&str>,
        created: Option<(&crate::tasks::Task, &str)>,
    ) -> Result<bool> {
        let txn = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| PERSIST)?;
        Self::load_current(&txn)?;
        let mut live = Self::load_pending(&txn)?;
        let count: u64 = txn
            .query_row(
                "SELECT COUNT(*) FROM queue_links WHERE serial=?1",
                [op.serial],
                |r| r.get(0),
            )
            .map_err(|_| BROKEN)?;
        if let Some(key) = ticket {
            let verified = txn
                .execute(
                    "UPDATE queue_links SET receipt=coalesce(?1,receipt)
                WHERE serial=?2 AND ticket=?3 AND scope=?4 AND receipt IS ?5
                AND scope=(SELECT scope FROM tasks WHERE id=queue_links.task)
                AND (SELECT queued FROM pending WHERE serial=?2)=?6",
                    params![
                        receipt,
                        op.serial,
                        key.ticket,
                        key.scope,
                        key.receipt,
                        key.receipt.is_some()
                    ],
                )
                .map_err(|_| BROKEN)?;
            if verified != 1 {
                return Ok(false);
            }
        } else if count != 0 || (op.target.device == 1 && op.target.host == 1) {
            // Codex requires a matching host ticket. No generic settlement.
            return Ok(false);
        }
        if !live.observe(op, evidence, |_| true) {
            return Ok(false);
        }
        if let Some((task, scope)) = created {
            let n = txn
                .execute(
                    "UPDATE tasks SET scope=NULL WHERE id=? AND scope=? AND provider=?
                   AND reference=? AND instance='local'",
                    params![task.id, scope, task.entry.provider, task.entry.reference],
                )
                .map_err(|_| PERSIST)?;
            if n != 1 {
                return Err(BROKEN);
            }
        }
        let sql = if evidence == Evidence::Queued {
            "UPDATE pending SET queued=1 WHERE serial=?1"
        } else {
            "DELETE FROM pending WHERE serial=?1"
        };
        if txn.execute(sql, [op.serial]).map_err(|_| PERSIST)? != 1 {
            return Err(BROKEN);
        }
        txn.commit().map_err(|_| PERSIST)?;
        Ok(true)
    }

    /// Explicitly remove opted-in, local-only history.
    pub fn clear_history(&self) -> Result<()> {
        self.db
            .execute("DELETE FROM history", [])
            .map_err(|_| PERSIST)?;
        Ok(())
    }

    /// Save only a user-approved, non-private entry. Bound both row count and byte length.
    pub fn remember(&mut self, revision: u64, body: &str, private: bool, now: u64) -> Result<bool> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| PERSIST)?;
        let (active, settings) = Self::load_current(&tx)?;
        if active != revision {
            return Ok(false);
        }
        let ttl = u64::from(settings.history_minutes);
        if ttl == 0 || private || body.trim().is_empty() || body.len() > 16384 {
            return Ok(false);
        }
        let expires = now.checked_add(ttl * 60).ok_or(PERSIST)?;
        tx.execute(
            "INSERT INTO history(stamp,expires,body) VALUES(?1,?2,?3)",
            params![now, expires, body],
        )
        .map_err(|_| PERSIST)?;
        tx.execute("DELETE FROM history WHERE expires<=?1 OR id NOT IN (SELECT id FROM history ORDER BY id DESC LIMIT 100)",[now]).map_err(|_|PERSIST)?;
        tx.commit().map_err(|_| PERSIST)?;
        Ok(true)
    }

    /// Expired entries are never returned, including after clock rollback.
    pub fn history(&mut self, now: u64) -> Result<Vec<(u64, String)>> {
        Ok(self
            .entries(now)?
            .into_iter()
            .map(|(_, t, s)| (t, s))
            .collect())
    }

    /// Obtain stable local IDs for user-initiated restore. Never cache pre-expiry bodies in UI.
    pub fn entries(&mut self, now: u64) -> Result<Vec<(u64, u64, String)>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| PERSIST)?;
        let (_, settings) = Self::load_current(&tx)?;
        if settings.history_minutes == 0 {
            return Ok(Vec::new());
        }
        tx.execute("DELETE FROM history WHERE expires<=?1 OR stamp>?1", [now])
            .map_err(|_| PERSIST)?;
        let mut stmt = tx
            .prepare("SELECT id,stamp,body FROM history ORDER BY id DESC LIMIT 100")
            .map_err(|_| BROKEN)?;
        let records = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .map_err(|_| BROKEN)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|_| BROKEN)?;
        drop(stmt);
        tx.commit().map_err(|_| PERSIST)?;
        Ok(records)
    }
}

/// Generate a non-secret random local reference that fits SQLite's signed integer range.
pub fn local_ref() -> Result<u64> {
    let mut bytes = [0u8; 8];
    getrandom::fill(&mut bytes).map_err(|_| "无法建立本机标识")?;
    let id = u64::from_be_bytes(bytes) & 0x7fff_ffff_ffff_ffff;
    if id == 0 {
        return Err("无效本机标识");
    }
    Ok(id)
}
