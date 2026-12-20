use super::*;
use crate::config::Boundary;
use std::path::PathBuf;

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn setup() -> Result<(Temp, Store, u64, Preferences)> {
    let tmp = Temp(std::env::temp_dir().join(format!("mote-route-{}", local_ref()?)));
    let mut store = Store::open(&tmp.0)?;
    let (revision, mut prefs) = store.settings()?;
    assert!(store.recognizer_point(revision)?.is_none() && !exists(&store.db)?);
    let mut next = prefs.services[0].clone();
    next.id = "second-voice".into();
    next.url = "https://speech.example.invalid/v1/listen".into();
    next.name = "synthetic-secondary".into();
    next.boundary = Boundary::Cloud;
    prefs.services.push(next);
    prefs.boundary = Boundary::Cloud;
    let rev = store.save(revision, &prefs)?;
    Ok((tmp, store, rev, prefs))
}
fn target(p: &Preferences) -> Preferences {
    let mut next = p.clone();
    next.selected
        .insert("asr".to_owned(), p.services[1].id.clone());
    next
}
#[test]
fn a_restart_can_only_restore_the_selected_service_without_a_submission_or_credential() -> Result<()>
{
    let (tmp, mut db, rev, p) = setup()?;
    let backup = p.backup()?;
    let point = db.remember_recognizer(rev, None, Some(&p.services[1]))?;
    assert_eq!(db.settings()?, (rev, p.clone()));
    assert!(!backup.contains(&point.stamp));
    let row: (i32, i64, String) = db
        .db
        .query_row("SELECT * FROM recognizer_point", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .map_err(|_| BROKEN)?;
    assert_eq!(row.0, 1);
    assert_eq!(format!("{:016x}", row.1), point.stamp);
    assert!(row.2.len() == 64 && row.2.bytes().all(|v| v.is_ascii_hexdigit()));
    drop(db);
    let mut again = Store::open(&tmp.0)?;
    let restored = again.recognizer_point(rev)?.ok_or(BROKEN)?;
    assert_eq!(restored.service.as_ref(), Some(&p.services[1]));
    assert_eq!(restored.stamp, point.stamp);
    let next = target(&p);
    let journal = again.journal()?;
    let updated = again.select_remembered(rev, &next, &point.stamp)?;
    assert_eq!(again.settings()?, (rev + 1, next.clone()));
    assert_eq!(again.journal()?, journal);
    assert!(
        again
            .select_remembered(updated, &next, &point.stamp)
            .is_err()
    );
    assert!(again.entries(200)?.is_empty());
    Ok(())
}

#[test]
fn a_replaced_or_removed_point_is_never_inherited_by_an_old_review() -> Result<()> {
    let (tmp, mut a, rev, p) = setup()?;
    let mut b = Store::open(&tmp.0)?;
    let first = a.remember_recognizer(rev, None, Some(&p.services[1]))?;
    assert!(
        b.remember_recognizer(rev, None, Some(&p.services[0]))
            .is_err()
    );
    let empty = b.remember_recognizer(rev, Some(&first.stamp), None)?;
    assert!(empty.service.is_none());
    assert!(
        a.recognizer_point(rev)?
            .is_some_and(|v| v.service.is_none())
    );
    assert!(
        a.remember_recognizer(rev, None, Some(&p.services[1]))
            .is_err()
    );
    let cleared: Option<String> =
        a.db.query_row("SELECT signature FROM recognizer_point", [], |r| r.get(0))
            .map_err(|_| BROKEN)?;
    assert!(cleared.is_none());
    let second = b.remember_recognizer(rev, Some(&empty.stamp), Some(&p.services[1]))?;
    assert_ne!(first.stamp, second.stamp);
    assert!(a.select_remembered(rev, &target(&p), &first.stamp).is_err());
    assert!(
        a.remember_recognizer(rev, Some(&first.stamp), None)
            .is_err()
    );
    assert_eq!(a.settings()?, (rev, p));
    assert!(a.recognizer_point(rev)? == Some(second));
    Ok(())
}

#[test]
fn unauthorized_changes_and_a_narrower_boundary_fail_without_partial_configuration_writes()
-> Result<()> {
    let (_tmp, mut db, rev, p) = setup()?;
    let point = db.remember_recognizer(rev, None, Some(&p.services[1]))?;
    for key in [
        "appearance",
        "microphone",
        "private",
        "remove",
        "url",
        "terms",
        "name",
        "dictionary",
    ] {
        let mut next = target(&p);
        match key {
            "appearance" => next.scale = 150,
            "microphone" => next.microphone = "computer".into(),
            "private" => next.private_apps.push("Sample".into()),
            "remove" => {
                next.services.remove(0);
            }
            "url" => next.services[1].url = "https://another.example.invalid/".into(),
            "terms" => next.services[1].model = "new".into(),
            "name" => next.services[1].name = "new".into(),
            "dictionary" => next.workflow = "W04".into(),
            _ => return Err(BROKEN),
        }
        assert!(db.select_remembered(rev, &next, &point.stamp).is_err());
        assert_eq!(db.settings()?, (rev, p.clone()));
    }
    let mut narrow = p.clone();
    narrow.boundary = Boundary::Local;
    let newer = db.save(rev, &narrow)?;
    assert!(
        db.select_remembered(newer, &target(&narrow), &point.stamp)
            .is_err()
    );
    assert!(
        db.select_remembered(newer, &target(&p), &point.stamp)
            .is_err()
    );
    assert!(db.recognizer_point(rev).is_err());
    assert_eq!(db.settings()?, (newer, narrow));
    db.remember_recognizer(newer, Some(&point.stamp), None)?;
    Ok(())
}

#[test]
fn service_or_privacy_changes_retire_the_record_even_if_the_same_profile_later_returns()
-> Result<()> {
    for item in ["url", "name", "model", "timeout", "remove", "privacy"] {
        let (_tmp, mut db, rev, orig) = setup()?;
        db.remember_recognizer(rev, None, Some(&orig.services[1]))?;
        let mut next = orig.clone();
        match item {
            "url" => next.services[1].url = "https://alternate.example.invalid/".into(),
            "name" => next.services[1].name = "another".into(),
            "model" => next.services[1].model = "other".into(),
            "timeout" => next.services[1].timeout_secs = 20,
            "remove" => {
                next.services.pop();
            }
            "privacy" => next.private_apps.push("Other".into()),
            _ => return Err(BROKEN),
        }
        let v = db.save(rev, &next)?;
        assert!(db.recognizer_point(v)?.is_some_and(|v| v.service.is_none()));
        let v = db.save(v, &orig)?;
        assert!(db.recognizer_point(v)?.is_some_and(|v| v.service.is_none()));
    }
    Ok(())
}

#[test]
fn an_unreadable_optional_record_does_not_block_manual_or_privacy_changes() -> Result<()> {
    let (_tmp, mut db, rev, p) = setup()?;
    db.db
        .execute_batch("CREATE TABLE recognizer_point(id INTEGER PRIMARY KEY);")
        .map_err(|_| BROKEN)?;
    assert!(db.recognizer_point(rev).is_err());
    let manual = target(&p);
    let newer = db.save(rev, &manual)?;
    let mut private = manual.clone();
    private.private_apps.push("Example".into());
    let latest = db.save(newer, &private)?;
    assert_eq!(db.settings()?, (latest, private));
    assert!(
        db.select_remembered(latest, &p, "0000000000000001")
            .is_err()
    );
    assert!(
        db.remember_recognizer(latest, None, Some(&p.services[0]))
            .is_err()
    );
    Ok(())
}
