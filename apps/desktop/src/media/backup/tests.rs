use super::super::tests::fixture;
use super::*;

fn file(m: &mut Media, s: &mut Session) -> Result<Value> {
    m.entered = m.gate.epoch();
    let selected = m.backups.selected(
        s,
        r#"{"schema":1,"theme":"dark","workflow":"W03","custom_prompt":"synthetic"}"#,
    )?;
    m.backup_request(s,&json!({"type":"restore_preview","source":"file","selection":selected["selection"],"revision":s.revision}))
}
fn request(m: &mut Media, s: &mut Session, review: &Value) -> Result<Value> {
    let proof=m.backup_request(s,&json!({"type":"restore_review","token":review["token"],"revision":s.revision,"source":"file","groups":["appearance"]}))?;
    Ok(
        json!({"type":"restore_apply","confirmed":true,"token":review["token"],"source":"file","revision":s.revision,"proof":proof}),
    )
}

#[test]
fn exact_choice_writes_once_and_a_different_subset_requires_new_approval() -> Result<()> {
    fixture(|m, s| {
        let initial = s.revision;
        s.replace_draft("local text".into(), true)?;
        let v = file(m, s)?;
        assert!(!v.to_string().contains("synthetic"));
        let row=m.backup_request(s,&json!({"type":"restore_page","source":"file","group":"workflow","page":0,"revision":initial,"token":v["token"]}))?;
        assert!(row.to_string().contains("synthetic"));
        let preview = request(m, s, &v)?;
        let confirmed = request(m, s, &v)?;
        assert!(m.backup_request(s, &preview).is_err());
        let next = m.backup_request(s, &confirmed)?;
        assert_eq!(next["revision"], initial + 1);
        assert_eq!(next["preferences"]["theme"], "dark");
        assert_eq!(next["preferences"]["workflow"], "W01");
        assert_eq!(next["preferences"]["custom_prompt"], "");
        assert_eq!(s.scratch, "local text");
        m.entered = m.gate.epoch();
        assert!(m.backup_request(s, &confirmed).is_err());
        let back = m.backup_request(
            s,
            &json!({"type":"restore_preview","source":"previous","revision":s.revision}),
        )?;
        assert_eq!(back["summary"]["groups"].as_array().map(Vec::len), Some(1));
        let proof=m.backup_request(s,&json!({"type":"restore_review","source":"previous","token":back["token"],"revision":s.revision,"groups":["appearance"]}))?;
        let restore = json!({"type":"restore_apply","source":"previous","token":back["token"],"revision":s.revision,"confirmed":true,"proof":proof});
        let restored = m.backup_request(s, &restore)?;
        assert_eq!(restored["preferences"]["theme"], "system");
        assert_eq!(s.revision, initial + 2);
        assert_eq!(s.scratch, "local text");
        assert!(s.store.previous(s.revision)?.contains("dark"));
        Ok(())
    })
}

#[test]
fn bad_or_revoked_previews_cannot_change_preferences_or_displace_a_new_review() -> Result<()> {
    for reason in [
        "old-view",
        "stale",
        "changed",
        "replaced",
        "expired",
        "revoked",
        "cancel",
        "private",
        "lock",
        "extra",
        "unticked",
        "altered",
        "wrong-mode",
        "unknown",
        "busy",
        "no-proof",
        "old-picker",
        "deadline",
        "inactive",
    ] {
        fixture(|m, s| {
            let baseline = s.store.settings()?;
            let first = file(m, s)?;
            let older = request(m, s, &first)?;
            let view = file(m, s)?;
            let mut r = request(m, s, &view)?;
            let old = json!({"type":"restore_drop","token":first["token"]});
            m.gate.incoming(&old);
            m.drop_restore(&old);
            assert!(m.backup_request(s, &older).is_err());
            let mut expect = baseline.clone();
            let cancel = json!({"type":"restore_drop","token":r["token"]});
            match reason {
                "old-view" => s.end_view(),
                "stale" => r["revision"] = json!(s.revision + 1),
                "changed" => {
                    let mut newer = baseline.1.clone();
                    newer.scale = 120;
                    expect = (s.store.save(s.revision, &newer)?, newer);
                }
                "replaced" => {
                    file(m, s)?;
                }
                "expired" => m.backups.review.as_mut().ok_or(STALE)?.content.until = Instant::now(),
                "revoked" => m.gate.revoke(),
                "cancel" => m.gate.incoming(&cancel),
                "private" => s.sensitive = true,
                "lock" => s.locked = true,
                "extra" => r["preferences"] = json!(s.preferences),
                "unticked" => r["confirmed"] = json!(false),
                "altered" => r["proof"]["groups"] = json!(["workflow"]),
                "wrong-mode" => r["source"] = json!("previous"),
                "unknown" => r["proof"]["summary"]["ignored"] = json!(15),
                "busy" => {
                    m.append(s, selected(s, "asr")?, vec![], String::new())?;
                }
                "no-proof" => r["proof"] = Value::Null,
                "old-picker" | "deadline" => {
                    let sample = s.preferences.backup()?;
                    let picked = m.backups.selected(s, &sample)?;
                    if reason == "deadline" {
                        m.backups.selection.as_mut().ok_or(STALE)?.until = Instant::now();
                    } else {
                        m.backups.selected(s, &sample)?;
                    }
                    assert!(m.backup_request(s,&json!({"type":"restore_preview","source":"file","selection":picked["selection"],"revision":s.revision})).is_err());
                    m.drop_restore(&cancel);
                }
                "inactive" => {
                    m.backups.review.as_mut().ok_or(STALE)?.permit.stop();
                }
                _ => return Err(STALE),
            }
            assert!(m.backup_request(s, &r).is_err(), "{reason}");
            assert_eq!(s.store.settings()?, expect, "{reason}");
            if reason == "busy" {
                assert_eq!(m.slots.len(), 1);
                assert!(!m.slots[0].token.stopped());
            }
            Ok(())
        })?;
    }
    Ok(())
}
#[test]
fn legacy_calls_and_path_or_text_injection_cannot_open_files_or_write_in_testing() -> Result<()> {
    fixture(|m, s| {
        let current = s.store.settings()?;
        let rev = s.revision;
        for kind in ["backup", "rollback", "import_preview", "import_apply"] {
            assert!(s.handle(&json!({"type":kind,"confirmed":true})).is_err());
        }
        for kind in [
            "backup_export",
            "restore_choose",
            "restore_preview",
            "restore_apply",
            "restore_review",
            "restore_page",
        ] {
            let r = json!({"type":kind,"source":"file","choose":true,"confirmed":true,"revision":rev,"path":"synthetic"});
            assert!(m.backup_request(s, &r).is_err());
        }
        assert_eq!(s.store.settings()?, current);
        Ok(())
    })
}

#[test]
fn failed_readback_after_commit_reports_a_write_and_still_retires_the_review() -> Result<()> {
    fixture(|m, s| {
        let preview = file(m, s)?;
        let request = request(m, s, &preview)?;
        let original = s.revision;
        let epoch = m.gate.epoch();
        let data = m.apply_with_readback(s, &request, |_| Err("synthetic read error"))?;
        assert_eq!(data["committed"], true);
        assert_eq!(data["reload"], true);
        assert!(m.gate.epoch() > epoch && m.backups.deadline().is_none());
        assert_eq!(s.store.settings()?.0, original + 1);
        assert_eq!(s.preferences.theme, "dark");
        assert!(m.backup_request(s, &request).is_err());
        assert_eq!(s.store.settings()?.0, original + 1);
        Ok(())
    })
}
