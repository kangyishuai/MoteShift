use super::super::tests::fixture;
use super::*;

fn enable(m: &mut Media, s: &mut Session) -> Result<()> {
    let mut p = s.preferences.clone();
    p.history_minutes = 5;
    s.store.save(s.revision, &p)?;
    s.snapshot()?;
    s.replace_draft("previous".into(), false)?;
    m.entered = m.gate.epoch();
    Ok(())
}

fn ask(m: &mut Media, s: &mut Session, kind: &str, mut r: Value) -> Result<Value> {
    r["type"] = json!(format!("history_{kind}"));
    r["revision"] = json!(s.revision);
    r["edit"] = json!(s.edit.to_string());
    m.history_request(s, &r)
}
fn open(m: &mut Media, s: &mut Session) -> Result<Value> {
    ask(m, s, "open", json!({}))
}
fn selected(
    m: &mut Media,
    s: &mut Session,
    menu: &Value,
    alias: &Value,
    op: &str,
) -> Result<Value> {
    let mut r = json!({"token":menu["token"],"id":alias});
    if op == "clear" {
        r["count"] = menu["list"]["total"].clone();
    } else {
        r["record"] = ask(m, s, "detail", r.clone())?["record"].clone();
    }
    r["operation"] = json!(op);
    let result = ask(m, s, "review", r)?;
    Ok(json!({"token":menu["token"],"proof":result["proof"],"confirmed":true}))
}
fn add(s: &mut Session, text: &str) -> Result<()> {
    assert!(
        s.store
            .remember(s.revision, text, false, time()?.as_secs())?
    );
    Ok(())
}

#[test]
fn search_is_local_bounded_and_cannot_widen_a_filtered_clear() -> Result<()> {
    fixture(|m, s| {
        assert!(open(m, s).is_err());
        enable(m, s)?;
        add(s, &format!("{} Café PRIVATE-SUFFIX", "✿".repeat(120)))?;
        for n in 0..12 {
            add(s, &format!("row-{n}"))?;
        }
        let menu = open(m, s)?;
        assert_eq!(menu["list"]["total"], 13);
        assert_eq!(menu["list"]["items"].as_array().map(Vec::len), Some(6));
        assert!(!menu.to_string().contains("PRIVATE-SUFFIX"));
        let token = &menu["token"];
        let first = &menu["list"]["items"][0]["id"];
        let page = ask(m, s, "search", json!({"token":token,"query":"","page":2}))?;
        assert!(ask(m, s, "detail", json!({"token":token,"id":first})).is_err());
        assert!(!page.to_string().contains("PRIVATE-SUFFIX"));
        let found = ask(
            m,
            s,
            "search",
            json!({"token":token,"query":"Cafe\u{301}","page":0}),
        )?;
        assert_eq!(found["list"]["matches"], 1);
        assert_eq!(found["list"]["items"][0]["bodyMatch"], true);
        assert!(selected(m, s, &found, &Value::Null, "clear").is_err());
        let req = selected(m, s, &found, &found["list"]["items"][0]["id"], "append")?;
        let text = req["proof"]["data"]["text"].as_str().ok_or(STALE)?;
        assert!(text.ends_with("PRIVATE-SUFFIX"));
        let result = ask(m, s, "apply", req.clone())?;
        assert_eq!(result["draft"], format!("previous\n{text}"));
        assert!(result["undo"] == true && ask(m, s, "apply", req).is_err());
        let original =
            s.handle(&json!({"type":"undo_draft","before":s.scratch,"edit":s.edit.to_string()}))?;
        assert_eq!(original["draft"], "previous");
        assert_eq!(s.store.history(time()?.as_secs())?.len(), 13);
        Ok(())
    })
}

#[test]
fn stale_or_revoked_actions_cannot_copy_edit_or_delete_the_newer_entry() -> Result<()> {
    for event in [
        "earlier",
        "edited",
        "added",
        "remove",
        "changed",
        "modified",
        "consent",
        "kind",
        "stale",
        "locked",
        "private",
        "revoke",
        "expiry",
        "clock",
        "config",
        "view",
        "search",
        "disclosed",
        "superseded",
        "cancel",
    ] {
        fixture(|m, s| {
            enable(m, s)?;
            add(s, "one")?;
            let old = open(m, s)?;
            let r = selected(m, s, &old, &old["list"]["items"][0]["id"], "remove")?;
            let menu = open(m, s)?;
            let id = &menu["list"]["items"][0]["id"];
            assert!(ask(m, s, "apply", r).is_err());
            let mut request = selected(m, s, &menu, id, "remove")?;
            let mut expected = 1;
            match event {
                "earlier" => {
                    m.gate
                        .incoming(&json!({"type":"history_drop","token":old["token"]}));
                    expected = 0;
                }
                "edited" => s.replace_draft("edited".into(), false)?,
                "added" => {
                    add(s, "two")?;
                    expected = 2;
                }
                "remove" => {
                    s.store.delete_saved(
                        s.revision,
                        &[m.history.as_ref().ok_or(STALE)?.entries[0].key],
                        false,
                        seconds,
                        || true,
                    )?;
                    expected = 0;
                }
                "changed" => request["proof"]["data"]["text"] = json!("other"),
                "modified" => request["proof"]["data"]["id"] = json!("other"),
                "consent" => request["confirmed"] = json!(false),
                "kind" => request["proof"]["operation"] = json!("append"),
                "stale" => request["token"] = old["token"].clone(),
                "locked" => s.locked = true,
                "private" => s.sensitive = true,
                "revoke" => m.gate.revoke(),
                "expiry" => m.history.as_mut().ok_or(STALE)?.until = Instant::now(),
                "clock" => m.history.as_mut().ok_or(STALE)?.started = time()?.as_secs() + 60,
                "config" => {
                    s.store.save(s.revision, &s.preferences)?;
                }
                "view" => s.end_view(),
                "search" => {
                    ask(
                        m,
                        s,
                        "search",
                        json!({"token":menu["token"],"query":"one","page":0}),
                    )?;
                }
                "disclosed" => {
                    let copy = selected(m, s, &menu, id, "copy")?;
                    assert!(ask(m, s, "apply", copy).is_err());
                }
                "superseded" => {
                    selected(m, s, &menu, id, "append")?;
                }
                "cancel" => m
                    .gate
                    .incoming(&json!({"type":"history_drop","token":menu["token"]})),
                _ => return Err(STALE),
            }
            assert_eq!(
                ask(m, s, "apply", request.clone()).is_ok(),
                event == "earlier",
                "{event}"
            );
            assert!(ask(m, s, "apply", request).is_err());
            assert_eq!(
                s.store.entries(time()?.as_secs())?.len(),
                expected,
                "{event}"
            );
            assert!(!s.scratch.contains("one"));
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn clearing_a_snapshot_rechecks_every_entry_and_never_removes_a_late_save() -> Result<()> {
    fixture(|m, s| {
        enable(m, s)?;
        add(s, "one")?;
        add(s, "two")?;
        let first = open(m, s)?;
        let r = selected(m, s, &first, &Value::Null, "clear")?;
        add(s, "later")?;
        assert!(ask(m, s, "apply", r).is_err());
        let fresh = open(m, s)?;
        let r = selected(m, s, &fresh, &Value::Null, "clear")?;
        assert_eq!(r["proof"]["data"]["count"], 3);
        assert_eq!(ask(m, s, "apply", r.clone())?["operation"], "clear");
        assert!(ask(m, s, "apply", r).is_err());
        assert!(s.store.history(time()?.as_secs())?.is_empty());
        assert!(m.history_deadline().is_none());
        Ok(())
    })
}
#[test]
fn sweeping_uses_absolute_record_expiry_and_keeps_the_original_draft() -> Result<()> {
    fixture(|m, s| {
        enable(m, s)?;
        let now = time()?.as_secs();
        s.store.remember(s.revision, "expired", false, now - 400)?;
        m.sweep_history(s);
        assert!(m.history_deadline().is_none());
        s.store.remember(s.revision, "near", false, now - 250)?;
        m.sweep_history(s);
        assert!(
            m.history_deadline()
                .is_some_and(|v| v <= Instant::now() + Duration::from_secs(51))
        );
        let menu = open(m, s)?;
        assert_eq!(menu["list"]["total"], 1);
        assert!(menu["remaining"].as_u64().is_some_and(|v| v <= 50000));
        let mut req = selected(m, s, &menu, &menu["list"]["items"][0]["id"], "append")?;
        m.history.as_mut().ok_or(STALE)?.expires = now;
        m.expire(s);
        req["edit"] = json!(s.edit.to_string());
        assert!(ask(m, s, "apply", req).is_err());
        assert_eq!(s.scratch, "previous");
        Ok(())
    })
}

#[test]
fn pending_edits_revoke_history_before_the_next_dispatch() {
    for event in [
        "draft",
        "undo_draft",
        "voice_adopt",
        "voice_group_adopt",
        "peer_adopt",
        "correct_apply",
        "ime_begin",
        "ime_adopt",
        "editor_begin",
    ] {
        let outcome = fixture(|m, s| {
            enable(m, s)?;
            add(s, "saved")?;
            let list = open(m, s)?;
            let r = selected(m, s, &list, &list["list"]["items"][0]["id"], "append")?;
            m.gate.incoming(&json!({"type":event}));
            assert!(ask(m, s, "apply", r).is_err());
            assert_eq!(s.scratch, "previous");
            let edited=s.handle(&json!({"type":"draft","editorView":s.view.to_string(),"edit":s.edit.to_string(),"before":"previous","text":"current"}))?;
            assert_eq!(edited["edit"], s.edit.to_string());
            assert_eq!(s.scratch, "current");
            Ok(())
        });
        assert!(outcome.is_ok(), "{event}");
    }
}

#[test]
fn application_aliases_block_recall_even_before_the_list_is_loaded() -> Result<()> {
    for own in [
        "MoteShift.exe",
        r"C:\Tools\moteshift-desktop.exe",
        "/Applications/轻遥.app/",
        " io.github.kangyishuai.moteshift ",
        "MoteShift.app",
    ] {
        fixture(|m, s| {
            enable(m, s)?;
            let mut prefs = s.preferences.clone();
            prefs.private_apps.push(own.into());
            s.store.save(s.revision, &prefs)?;
            s.snapshot()?;
            assert!(s.private_context(), "{own}");
            assert!(open(m, s).is_err());
            assert!(ask(m, s, "save_review", json!({"span":{}})).is_err());
            Ok(())
        })?;
    }
    Ok(())
}
#[test]
fn save_proof_is_for_this_span_and_cannot_be_transferred_to_another_operation() -> Result<()> {
    fixture(|m, s| {
        enable(m, s)?;
        s.replace_draft("z".repeat(16385), false)?;
        for n in [16385, 16384] {
            let span = json!({"start":0,"end":n,"selected":n==16384,"revision":s.revision,"edit":s.edit.to_string(),"text":"z".repeat(n)});
            let result = ask(m, s, "save_review", json!({"span":span}));
            if n == 16385 {
                assert!(result.is_err());
                continue;
            }
            let preview = result?;
            let mut r = json!({"token":preview["token"],"proof":preview["proof"],"confirmed":true});
            r["proof"]["operation"] = json!("clear");
            assert!(ask(m, s, "apply", r).is_err());
        }
        assert!(s.store.entries(seconds()?)?.is_empty());
        Ok(())
    })
}

#[test]
fn an_open_page_rechecks_policy_and_row_metadata_without_exposing_the_new_value() -> Result<()> {
    for cause in ["expiry", "future", "policy", "new_row", "same"] {
        fixture(|m, s| {
            enable(m, s)?;
            add(s, "synthetic")?;
            let menu = open(m, s)?;
            let pending = m.history.as_mut().ok_or(STALE)?;
            pending.recheck = Instant::now();
            match cause {
                "expiry" => pending.expires = seconds()?,
                "future" => pending.started = seconds()? + 2,
                "policy" => {
                    let mut p = s.preferences.clone();
                    p.history_minutes = 0;
                    s.store.save(s.revision, &p)?;
                }
                "new_row" => add(s, "later")?,
                _ => {}
            }
            let note = m.check_history(s);
            if cause == "same" {
                let event = note.ok_or(STALE)?;
                assert_eq!(event["type"], "historyChecked");
                assert_eq!(event["token"], menu["token"]);
                assert!(!event.to_string().contains("synthetic"));
                assert!(m.history.is_some());
                let mut r =
                    json!({"token":menu["token"],"edit":s.edit.to_string(),"revision":s.revision});
                assert!(m.validate_history(s, &r).is_ok());
                r["token"] = json!("other");
                assert!(m.validate_history(s, &r).is_err());
            } else {
                let event = note.ok_or(STALE)?;
                assert_eq!(event["token"], menu["token"]);
                assert_eq!(event["type"], "historyEnded");
                assert!(m.history.is_none());
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn append_counts_the_extra_line_break_and_all_utf8_bytes() -> Result<()> {
    fixture(|m, s| {
        enable(m, s)?;
        add(s, "尾")?;
        for width in [65533, 65532] {
            s.replace_draft("a".repeat(width), false)?;
            let menu = open(m, s)?;
            let ready = selected(m, s, &menu, &menu["list"]["items"][0]["id"], "append");
            if width == 65533 {
                assert!(ready.is_err() && s.scratch.len() == width);
            } else {
                let done = ask(m, s, "apply", ready?)?;
                assert_eq!(done["draft"].as_str().map(str::len), Some(65536));
            }
        }
        Ok(())
    })
}
