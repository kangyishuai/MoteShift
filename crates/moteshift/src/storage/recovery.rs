//! Optional local reference to an exact batch recognizer. It does not
//! grant permission to send audio and never contains a credential.
use super::*;
use rusqlite::OptionalExtension;

/// A reference including its local generation. Absence of the row means
/// "never set". Forgetting keeps only a fresh random generation, so even an
/// old request made before the first write cannot repopulate a cleared slot.
#[derive(Clone, PartialEq)]
pub struct RecognizerPoint {
    /// Local optimistic concurrency token. Not an authorization.
    pub stamp: String,
    /// Resolved from the current configuration, never copied to the table.
    /// A cleared slot or a service no longer matching the evidence gives None.
    pub service: Option<Service>,
}

fn signature(v: &Service) -> Result<String> {
    let text = serde_json::to_string(v).map_err(|_| PERSIST)?;
    Ok(crate::tasks::digest(&text))
}

fn exists(db: &Connection) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='recognizer_point')",
        [],
        |row| row.get(0),
    )
    .map_err(|_| BROKEN)
}

fn load(db: &Connection, prefs: &Preferences) -> Result<Option<RecognizerPoint>> {
    if !exists(db)? {
        return Ok(None);
    }
    let row: Option<(u64, Option<String>)> = db
        .query_row(
            "SELECT stamp, signature FROM recognizer_point WHERE id=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| BROKEN)?;
    let Some((stamp, saved)) = row else {
        return Ok(None);
    };
    if stamp == 0 {
        return Err(BROKEN);
    }
    let mut result = RecognizerPoint {
        stamp: format!("{stamp:016x}"),
        service: None,
    };
    if let Some(digest) = saved {
        if digest.len() != 64 || !digest.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(BROKEN);
        }
        for item in prefs
            .services
            .iter()
            .filter(|v| v.kind == "asr" && !v.is_realtime())
        {
            if signature(item)? == digest {
                result.service = Some(item.clone());
                break;
            }
        }
    }
    Ok(Some(result))
}

fn forget(db: &Connection, stamp: u64) -> Result<()> {
    if db
        .execute(
            "UPDATE recognizer_point SET signature=NULL, stamp=?1 WHERE id=1",
            [stamp],
        )
        .map_err(|_| PERSIST)?
        != 1
    {
        return Err(BUSY);
    }
    Ok(())
}

// Run under the same transaction as configuration replacement. No imported
// file or undo can recreate a deleted reference or widen the active policy.
pub(super) fn reconcile(
    db: &Connection,
    active: &Preferences,
    next: &Preferences,
    expected: Option<&str>,
) -> Result<()> {
    let point = match load(db, active) {
        Ok(v) => v,
        // A damaged optional table must not make privacy settings read-only.
        // Its independent read and restore paths still fail closed.
        Err(_) if expected.is_none() => return Ok(()),
        Err(e) => return Err(e),
    };
    let resolved = point.as_ref().and_then(|v| v.service.as_ref());
    if let Some(stamp) = expected {
        let service = resolved
            .filter(|_| point.as_ref().is_some_and(|v| v.stamp == stamp))
            .ok_or(BUSY)?;
        service.transfer_url(active.boundary)?;
        let mut approved = active.clone();
        if approved
            .selected
            .insert("asr".into(), service.id.clone())
            .as_ref()
            == Some(&service.id)
            || approved != *next
        {
            return Err(BUSY);
        }
    }
    if resolved
        .is_some_and(|v| !next.services.contains(v) || active.private_apps != next.private_apps)
    {
        forget(db, local_ref()?)?;
    }
    Ok(())
}

impl Store {
    /// Read the configured reference and the revision together. No service,
    /// credential or audio interface is contacted.
    pub fn recognizer_point(&self, revision: u64) -> Result<Option<RecognizerPoint>> {
        let tx = self.db.unchecked_transaction().map_err(|_| BUSY)?;
        let (rev, prefs) = Self::load_current(&tx)?;
        if revision != rev {
            return Err(BUSY);
        }
        let point = load(&tx, &prefs)?;
        tx.commit().map_err(|_| BUSY)?;
        Ok(point)
    }

    /// Write one explicit reference or retire its evidence. The caller checks
    /// the adopted result and view. Neither operation changes active settings.
    pub fn remember_recognizer(
        &mut self,
        revision: u64,
        previous: Option<&str>,
        service: Option<&Service>,
    ) -> Result<RecognizerPoint> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| BUSY)?;
        let (rev, prefs) = Self::load_current(&tx)?;
        let before = load(&tx, &prefs)?;
        if rev != revision || before.as_ref().map(|v| v.stamp.as_str()) != previous {
            return Err(BUSY);
        }
        let stamp = local_ref()?;
        if let Some(v) = service {
            if v.kind != "asr" || v.is_realtime() || !prefs.services.contains(v) {
                return Err(BUSY);
            }
            v.transfer_url(prefs.boundary)?;
            let digest = signature(v)?;
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS recognizer_point(
                id INTEGER PRIMARY KEY CHECK(id=1),stamp INTEGER NOT NULL CHECK(stamp>0),
                signature TEXT CHECK(signature IS NULL OR length(signature)=64));",
            )
            .map_err(|_| PERSIST)?;
            tx.execute(
                "INSERT INTO recognizer_point VALUES(1,?1,?2)
                ON CONFLICT(id) DO UPDATE SET stamp=excluded.stamp,signature=excluded.signature",
                params![stamp, digest],
            )
            .map_err(|_| PERSIST)?;
        } else {
            if before.and_then(|v| v.service).is_none() {
                return Err(BUSY);
            }
            forget(&tx, stamp)?;
        }
        let saved = RecognizerPoint {
            stamp: format!("{stamp:016x}"),
            service: service.cloned(),
        };
        if load(&tx, &prefs)?.as_ref() != Some(&saved) {
            return Err(PERSIST);
        }
        tx.commit().map_err(|_| PERSIST)?;
        Ok(saved)
    }

    /// Switch only the selected batch recognizer under its current policy.
    pub fn select_remembered(
        &mut self,
        revision: u64,
        next: &Preferences,
        stamp: &str,
    ) -> Result<u64> {
        self.save_configuration(revision, next, Some(stamp), None, || true)
    }
}
#[cfg(test)]
mod tests;
