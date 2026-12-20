use super::*;
use std::{cell::Cell, path::PathBuf};

struct Setup(PathBuf);
impl Drop for Setup {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn setup() -> Result<(Setup, Store, u64)> {
    let temp = Setup(std::env::temp_dir().join(format!("mote-entry-{}", local_ref()?)));
    let mut db = Store::open(&temp.0)?;
    let (revision, mut current) = db.settings()?;
    assert!(!db.remember(revision, "off", false, 10)?);
    current.history_minutes = 5;
    let rev = db.save(revision, &current)?;
    Ok((temp, db, rev))
}
#[test]
fn reject_reused_rows_concurrent_changes_and_partial_deletions() -> Result<()> {
    let (temp, mut db, rev) = setup()?;
    let mut second = Store::open(&temp.0)?;
    for v in ["repeat", "repeat", "other"] {
        assert!(db.remember(rev, v, false, 90)?);
    }
    let original = db.saved_texts(rev, || Ok(100))?;
    let selected = original.iter().map(|r| r.key).collect::<Vec<_>>();
    assert!(selected[1] != selected[2]);
    let attempted = Cell::new(false);
    assert!(
        db.delete_saved(
            rev,
            &selected,
            true,
            || Ok(100),
            || !attempted.replace(true)
        )
        .is_err()
    );
    assert!(attempted.get());
    assert!(second.remember(rev, "new", false, 101)?);
    assert!(
        db.delete_saved(rev, &selected, true, || Ok(102), || true)
            .is_err()
    );
    assert!(
        db.delete_saved(rev, &selected, false, || Ok(102), || true)
            .is_err()
    );
    assert_eq!(db.entries(102)?.len(), 4);
    assert_eq!(
        db.delete_saved(rev, &selected[1..2], false, || Ok(102), || true)?,
        1
    );
    assert!(
        db.delete_saved(rev, &selected[1..2], false, || Ok(102), || true)
            .is_err()
    );
    let check = second.saved_texts(rev, || Ok(102))?;
    assert!(check[0].text == "new" && check[2].key == selected[2]);
    second
        .db
        .execute(
            "UPDATE history SET body='changed' WHERE id=?1",
            [selected[2].id],
        )
        .map_err(|_| BROKEN)?;
    assert!(
        db.delete_saved(rev, &selected[2..], false, || Ok(103), || true)
            .is_err()
    );
    let keys = db
        .saved_texts(rev, || Ok(103))?
        .into_iter()
        .map(|r| r.key)
        .collect::<Vec<_>>();
    assert_eq!(db.delete_saved(rev, &keys, true, || Ok(103), || true)?, 3);
    assert!(second.saved_texts(rev, || Ok(103))?.is_empty());
    Ok(())
}
#[test]
fn original_expiry_survives_a_longer_policy_and_is_pruned_without_reading_text() -> Result<()> {
    let (tmp, mut db, rev) = setup()?;
    assert!(db.remember(rev, "earlier", false, 10)?);
    let mut settings = db.settings()?.1;
    settings.history_minutes = 30;
    let next = db.save(rev, &settings)?;
    assert!(db.saved_texts(rev, || Ok(15)).is_err());
    assert!(db.remember(next, "later", false, 20)?);
    let list = db.saved_texts(next, || Ok(100))?;
    assert_eq!((list[0].expires, list[1].expires), (1820, 310));
    assert_eq!(db.prune_history(|| Ok(309))?, Some(310));
    assert_eq!(db.prune_history(|| Ok(310))?, Some(1820));
    assert!(
        db.delete_saved(next, &[list[1].key], false, || Ok(310), || true)
            .is_err()
    );
    assert_eq!(db.prune_history(|| Ok(1820))?, None);
    let count: i64 = db
        .db
        .query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))
        .map_err(|_| BROKEN)?;
    assert_eq!(count, 0);
    assert!(db.remember(next, "before clock change", false, 1900)?);
    assert_eq!(db.prune_history(|| Ok(1800))?, None);
    drop(db);
    assert!(Store::open(&tmp.0)?.history(1901)?.is_empty());
    Ok(())
}
#[test]
fn row_eviction_and_aborted_saves_are_atomic_and_bounded() -> Result<()> {
    let (_temp, mut db, rev) = setup()?;
    for n in 0..100 {
        assert!(db.remember(rev, &format!("item-{n}"), false, 100)?);
    }
    let old = db.saved_texts(rev, || Ok(100))?;
    let active = Cell::new(true);
    assert!(!db.remember_if(rev, "aborted", false, || Ok(101), || active.replace(false))?);
    assert_eq!(
        db.saved_texts(rev, || Ok(102))?
            .last()
            .map(|v| v.text.as_str()),
        Some("item-0")
    );
    assert!(db.remember(rev, &"z".repeat(MAX_BYTES), false, 102)?);
    for text in ["\0", "\t  ", &"y".repeat(MAX_BYTES + 1)] {
        assert!(!db.remember(rev, text, false, 103)?);
    }
    assert_eq!(db.entries(103)?.len(), MAX_ROWS);
    assert!(
        db.delete_saved(rev, &[old[99].key], false, || Ok(103), || true)
            .is_err()
    );
    let mut settings = db.settings()?.1;
    settings.private_apps.push("synthetic".into());
    let new = db.save(rev, &settings)?;
    assert!(db.saved_texts(new, || Ok(103))?.is_empty());
    assert!(!db.remember(rev, "not renewed", false, 104)?);
    Ok(())
}

#[test]
fn a_stale_timestamp_cannot_erase_a_new_commit_or_include_it_in_an_old_clear() -> Result<()> {
    let (tmp, mut a, rev) = setup()?;
    let mut b = Store::open(&tmp.0)?;
    a.remember(rev, "old", false, 99)?;
    let selection = a
        .saved_texts(rev, || Ok(100))?
        .into_iter()
        .map(|v| v.key)
        .collect::<Vec<_>>();
    b.remember(rev, "later", false, 101)?;
    assert!(a.saved_texts(rev, || Ok(100)).is_err());
    assert!(
        a.delete_saved(rev, &selection, true, || Ok(100), || true)
            .is_err()
    );
    assert!(
        a.delete_saved(rev, &selection, true, || Ok(101), || true)
            .is_err()
    );
    assert!(a.remember(rev, "queued", false, 100).is_err());
    assert_eq!(a.prune_history(|| Ok(101))?, Some(399));
    let data = b.history(101)?;
    assert_eq!(data, vec![(101, "later".into()), (99, "old".into())]);
    Ok(())
}
