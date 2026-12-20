//! Explicit, local-only retention. The application never edits a saved
//! entry in place. Re-read the live rows before trusting a previous choice.
use super::*;
use ring::digest::{SHA256, digest};

const STALE: &str = "历史记录或保留设置已变化，请重新查看";
const MAX_ROWS: usize = 100;
const MAX_BYTES: usize = 16384;

/// Process-local identity of the original saved value. It is not sent
/// across IPC or persisted as another copy of the record.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct HistoryKey {
    id: u64,
    stamp: u64,
    expires: u64,
    digest: [u8; 32],
}
/// One currently eligible record. Times are Unix seconds.
pub struct SavedText {
    /// Opaque comparison value, not a screen index.
    pub key: HistoryKey,
    /// Original time of the explicit save.
    pub saved: u64,
    /// Absolute expiry fixed when the record was written.
    pub expires: u64,
    /// The exact original fragment, including leading whitespace.
    pub text: String,
}

fn read(db: &Connection, revision: u64, now: u64) -> Result<Vec<SavedText>> {
    let (rev, p) = Store::load_current(db)?;
    if rev != revision {
        return Err(STALE);
    }
    if p.history_minutes == 0 {
        return Ok(vec![]);
    }
    let mut stmt = db
        .prepare(
            "SELECT id,stamp,expires,CASE WHEN length(CAST(body AS BLOB)) BETWEEN 1 AND 16384
         THEN body END FROM history WHERE stamp<=?1 AND expires>?1 ORDER BY id DESC LIMIT 101",
        )
        .map_err(|_| BROKEN)?;
    let mut list = Vec::new();
    let mut rows = stmt.query([now]).map_err(|_| BROKEN)?;
    while let Some(row) = rows.next().map_err(|_| BROKEN)? {
        let id: u64 = row.get(0).map_err(|_| BROKEN)?;
        let saved: u64 = row.get(1).map_err(|_| BROKEN)?;
        let expires: u64 = row.get(2).map_err(|_| BROKEN)?;
        let text: String = row.get(3).map_err(|_| BROKEN)?;
        if list.len() == MAX_ROWS
            || id == 0
            || text.trim().is_empty()
            || text.contains('\0')
            || expires.saturating_sub(saved) > u64::from(p.history_minutes) * 60
        {
            return Err(BROKEN);
        }
        let key = HistoryKey {
            id,
            stamp: saved,
            expires,
            digest: digest(&SHA256, text.as_bytes())
                .as_ref()
                .try_into()
                .map_err(|_| BROKEN)?,
        };
        list.push(SavedText {
            key,
            saved,
            expires,
            text,
        });
    }
    Ok(list)
}

// A queued operation must not mistake a later commit from another
// writer for a clock rollback. Only housekeeping handles a real rollback.
fn live_time(db: &Connection, clock: impl FnOnce() -> Result<u64>) -> Result<u64> {
    let now = clock()?;
    let future: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM history WHERE stamp>?1)",
            [now],
            |r| r.get(0),
        )
        .map_err(|_| BROKEN)?;
    if future {
        return Err("本机时间或记录已变化，请核对后重新查看");
    }
    db.execute("DELETE FROM history WHERE expires<=?1", [now])
        .map_err(|_| PERSIST)?;
    Ok(now)
}
impl Store {
    /// Read the wall clock after obtaining the write lock. Delete expired
    /// and rollback-invalidated rows using only time metadata.
    pub fn prune_history(&self, clock: impl FnOnce() -> Result<u64>) -> Result<Option<u64>> {
        let tx = rusqlite::Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate)
            .map_err(|_| PERSIST)?;
        let now = clock()?;
        tx.execute("DELETE FROM history WHERE expires<=?1 OR stamp>?1", [now])
            .map_err(|_| PERSIST)?;
        let next = tx
            .query_row("SELECT MIN(expires) FROM history", [], |r| r.get(0))
            .map_err(|_| BROKEN)?;
        tx.commit().map_err(|_| PERSIST)?;
        Ok(next)
    }
    /// Revalidate an open foreground history preview using metadata only.
    /// Other application data and history text are not read by this poll.
    pub fn history_current(&self, revision: u64, keys: Option<&[HistoryKey]>) -> Result<bool> {
        let current: u64 = self
            .db
            .query_row("SELECT revision FROM config WHERE id=1", [], |row| {
                row.get(0)
            })
            .map_err(|_| BROKEN)?;
        if current != revision {
            return Ok(false);
        }
        let Some(keys) = keys else {
            return Ok(true);
        };
        let mut stmt = self
            .db
            .prepare("SELECT id,stamp,expires FROM history ORDER BY id DESC LIMIT 101")
            .map_err(|_| BROKEN)?;
        let mut rows = stmt.query([]).map_err(|_| BROKEN)?;
        for key in keys {
            let Some(row) = rows.next().map_err(|_| BROKEN)? else {
                return Ok(false);
            };
            if row.get::<_, u64>(0).map_err(|_| BROKEN)? != key.id
                || row.get::<_, u64>(1).map_err(|_| BROKEN)? != key.stamp
                || row.get::<_, u64>(2).map_err(|_| BROKEN)? != key.expires
            {
                return Ok(false);
            }
        }
        Ok(rows.next().map_err(|_| BROKEN)?.is_none())
    }

    /// Save one user-approved, non-private fragment. The predicate is
    /// checked again just before local commit and must not perform I/O.
    pub fn remember_if(
        &mut self,
        revision: u64,
        body: &str,
        private: bool,
        clock: impl FnOnce() -> Result<u64>,
        allowed: impl Fn() -> bool,
    ) -> Result<bool> {
        if private
            || body.trim().is_empty()
            || body.len() > MAX_BYTES
            || body.contains('\0')
            || !allowed()
        {
            return Ok(false);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| PERSIST)?;
        let (active, settings) = Self::load_current(&tx)?;
        let ttl = u64::from(settings.history_minutes);
        if active != revision || ttl == 0 {
            return Ok(false);
        }
        let now = live_time(&tx, clock)?;
        let expires = now.checked_add(ttl * 60).ok_or(PERSIST)?;
        tx.execute(
            "INSERT INTO history(stamp,expires,body) VALUES(?1,?2,?3)",
            params![now, expires, body],
        )
        .map_err(|_| PERSIST)?;
        tx.execute("DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY id DESC LIMIT 100)",[]).map_err(|_|PERSIST)?;
        if !allowed() {
            return Ok(false);
        }
        tx.commit().map_err(|_| PERSIST)?;
        Ok(true)
    }

    /// Save only the explicitly authorized text under the current policy.
    pub fn remember(&mut self, revision: u64, body: &str, private: bool, now: u64) -> Result<bool> {
        self.remember_if(revision, body, private, || Ok(now), || true)
    }
    /// Return only current entries at the caller's configuration revision.
    pub fn saved_texts(
        &mut self,
        revision: u64,
        clock: impl FnOnce() -> Result<u64>,
    ) -> Result<Vec<SavedText>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| PERSIST)?;
        let now = live_time(&tx, clock)?;
        let items = read(&tx, revision, now)?;
        tx.commit().map_err(|_| PERSIST)?;
        Ok(items)
    }
    /// Delete only an exact reviewed selection. A whole-list confirmation
    /// cannot delete a newly added item. No implicit partial success.
    pub fn delete_saved(
        &mut self,
        revision: u64,
        selection: &[HistoryKey],
        all: bool,
        clock: impl FnOnce() -> Result<u64>,
        allowed: impl Fn() -> bool,
    ) -> Result<usize> {
        if selection.is_empty()
            || selection.len() > MAX_ROWS
            || !all && selection.len() != 1
            || !allowed()
        {
            return Err(STALE);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| PERSIST)?;
        let now = live_time(&tx, clock)?;
        let items = read(&tx, revision, now)?;
        if all && !items.iter().map(|v| v.key).eq(selection.iter().copied())
            || !all && !items.iter().any(|v| v.key == selection[0])
        {
            return Err(STALE);
        }
        for key in selection {
            if tx
                .execute(
                    "DELETE FROM history WHERE id=?1 AND stamp=?2 AND expires=?3",
                    params![key.id, key.stamp, key.expires],
                )
                .map_err(|_| PERSIST)?
                != 1
            {
                return Err(STALE);
            }
        }
        if !allowed() {
            return Err(STALE);
        }
        tx.commit().map_err(|_| PERSIST)?;
        Ok(selection.len())
    }
    /// Current history in reverse insertion order.
    pub fn history(&mut self, now: u64) -> Result<Vec<(u64, String)>> {
        Ok(self
            .entries(now)?
            .into_iter()
            .map(|(_, t, s)| (t, s))
            .collect())
    }
    /// Compatibility for local storage clients. Interactive actions use
    /// the full identity and re-read the record at commit.
    pub fn entries(&mut self, now: u64) -> Result<Vec<(u64, u64, String)>> {
        let revision = self.settings()?.0;
        Ok(self
            .saved_texts(revision, || Ok(now))?
            .into_iter()
            .map(|v| (v.key.id, v.saved, v.text))
            .collect())
    }
}

#[cfg(test)]
mod tests;
