use super::*;
use crate::{
    config::{Boundary, Prompt, Term},
    storage::{Store, local_ref},
};
use moteshift_core::agent::{Conversation, Intent};
use std::{cell::Cell, path::PathBuf};

#[test]
fn all_sixty_three_nonempty_choices_preserve_local_scope_and_exact_fields() -> Result<()> {
    let mut home = Preferences {
        history_minutes: 20,
        private_apps: vec!["private-local".into()],
        microphone: "computer".into(),
        ..Default::default()
    };
    home.bindings
        .insert("app-local:ok:tap".into(), "windows".into());
    home.bindings.insert("global:left".into(), "lock".into());
    let mut incoming = Preferences {
        theme: "dark".into(),
        language: "en".into(),
        scale: 130,
        reduce_motion: true,
        hold_ms: 650,
        double_ms: 320,
        workflow: "W12".into(),
        custom_prompt: "keep English".into(),
        dictionary: "__proto__".into(),
        prompts: vec![
            Prompt {
                name: "first".into(),
                text: "same name".into(),
            },
            Prompt {
                name: "first".into(),
                text: "second".into(),
            },
        ],
        private_apps: vec!["private-foreign".into()],
        boundary: Boundary::Cloud,
        ..Default::default()
    };
    incoming
        .bindings
        .insert("app-private:ok:tap".into(), "lock".into());
    incoming
        .bindings
        .insert("global:x".into(), "external-script".into());
    incoming
        .bindings
        .insert("windows:left:double".into(), "voice".into());
    incoming.services[0].url = "http://127.0.0.1:9999/private-route".into();
    incoming.dictionaries.clear();
    incoming.dictionaries.insert(
        "__proto__".into(),
        (0..500)
            .map(|n| Term {
                source: format!("item-{n}"),
                replacement: format!("value-{n}"),
            })
            .collect(),
    );
    let plan = RestorePlan::read(&home, &json!(incoming).to_string())?;
    let summary = plan.summary();
    assert_eq!(summary["groups"].as_array().map(Vec::len), Some(6));
    assert_eq!(summary["ignored"], 6);
    assert_eq!(summary["skipped"], 2);
    let mut found = 0;
    for g in summary["groups"].as_array().ok_or(STALE)? {
        let id = g["id"].as_str().ok_or(STALE)?;
        let count = g["total"].as_u64().ok_or(STALE)? as usize;
        assert!(plan.page(id, usize::MAX).is_err());
        for page in 0..count.div_ceil(PAGE) {
            let value = plan.page(id, page)?;
            let rows = value["rows"].as_array().ok_or(STALE)?;
            assert!(rows.len() <= PAGE);
            let text = value.to_string();
            for private in [
                "private-local",
                "private-foreign",
                "private-route",
                "external-script",
                "app-local",
                "app-private",
            ] {
                assert!(!text.contains(private) && !summary.to_string().contains(private));
            }
            for r in rows
                .iter()
                .filter(|r| r["field"] == "term" && r["key"] == "__proto__")
            {
                assert_eq!(r["after"]["source"], format!("item-{found}"));
                assert_eq!(r["position"], found + 1);
                found += 1;
            }
        }
        assert!(plan.page(id, count.div_ceil(PAGE)).is_err());
    }
    assert_eq!(found, 500);
    let last = plan.filtered_page("dictionary", 0, "VALUE-499")?;
    assert_eq!(last["total"], 1);
    assert_eq!(last["rows"][0]["position"], 500);
    assert_eq!(
        plan.filtered_page("dictionary", 0, "private-local")?["total"],
        0
    );
    assert!(plan.filtered_page("dictionary", 1, "value-499").is_err());
    assert!(
        plan.filtered_page("dictionary", 0, &"x".repeat(481))
            .is_err()
    );
    assert!(plan.filtered_page("dictionary", 0, "x\n").is_err());
    for bits in 1..64 {
        let chosen = GROUPS
            .iter()
            .enumerate()
            .filter(|(i, _)| bits & (1 << i) != 0)
            .map(|(_, g)| g.0.to_owned())
            .collect::<Vec<_>>();
        let result = plan.selected(&home, &chosen)?;
        let mut expected = home.clone();
        if bits & 1 != 0 {
            expected.theme = "dark".into();
            expected.language = "en".into();
            expected.scale = 130;
            expected.reduce_motion = true;
        }
        if bits & 2 != 0 {
            expected.hold_ms = 650;
            expected.double_ms = 320;
        }
        if bits & 4 != 0 {
            expected.bindings.remove("global:left");
            expected
                .bindings
                .insert("windows:left:double".into(), "voice".into());
        }
        if bits & 8 != 0 {
            expected.dictionary.clone_from(&incoming.dictionary);
            expected.dictionaries.clone_from(&incoming.dictionaries);
        }
        if bits & 16 != 0 {
            expected.prompts.clone_from(&incoming.prompts);
        }
        if bits & 32 != 0 {
            expected.workflow.clone_from(&incoming.workflow);
            expected.custom_prompt.clone_from(&incoming.custom_prompt);
        }
        assert_eq!(result, expected, "{bits}");
    }
    for bad in [
        vec![],
        vec!["appearance".into(), "appearance".into()],
        vec!["workflow".into(), "prompts".into()],
        vec!["private_apps".into()],
    ] {
        assert!(plan.selected(&home, &bad).is_err());
    }
    assert!(plan.page("services", 0).is_err());
    assert!(plan.selected(&incoming, &["appearance".into()]).is_err());
    Ok(())
}

#[test]
fn sparse_files_leave_absent_fields_alone_and_malformed_documents_never_reset_settings()
-> Result<()> {
    let mut active = Preferences {
        workflow: "W09".into(),
        scale: 120,
        hold_ms: 1000,
        custom_prompt: "unchanged".into(),
        ..Default::default()
    };
    active
        .bindings
        .insert("global:right".into(), "confirm".into());
    let plan = RestorePlan::read(&active, r#"{"schema":1,"theme":"light"}"#)?;
    assert_eq!(
        plan.summary()["groups"],
        json!([{"id":"appearance","added":0,"removed":0,"changed":1,"total":1}])
    );
    let mut expected = active.clone();
    expected.theme = "light".into();
    assert_eq!(plan.selected(&active, &["appearance".into()])?, expected);
    assert_eq!(active.restore(r#"{"schema":1}"#)?, active);
    assert_eq!(
        RestorePlan::read(&active, &active.backup()?)?.summary()["groups"],
        json!([])
    );
    for s in [
        r#"{"schema":1,"theme":"light","theme":"dark"}"#,
        r#"{"schema":2,"theme":"dark"}"#,
        r#"{"schema":1,"private_apps":true}"#,
        r#"{"schema":1,"dictionary":"missing"}"#,
        r#"{"schema":1,"scale":0}"#,
        r#"{"schema":1,"commands":["run"]}"#,
        r#"{"schema":1,"prompts":[{"name":"title","text":"a","text":"b"}]}"#,
        "null",
        "invalid",
    ] {
        assert!(RestorePlan::read(&active, s).is_err());
    }
    assert!(RestorePlan::read(&active, &" ".repeat(MAX_CONFIG + 1)).is_err());
    Ok(())
}

#[test]
fn combined_size_is_checked_after_group_selection() -> Result<()> {
    let home = Preferences {
        prompts: (0..30)
            .map(|n| Prompt {
                name: format!("p{n}"),
                text: "a".repeat(8100),
            })
            .collect(),
        ..Default::default()
    };
    let mut input = Preferences::default();
    input.dictionaries.insert(
        "other".into(),
        (0..500)
            .map(|n| Term {
                source: format!("x{n}"),
                replacement: "b".repeat(160),
            })
            .collect(),
    );
    home.validate()?;
    input.validate()?;
    let plan = RestorePlan::read(&home, &input.backup()?)?;
    assert!(plan.selected(&home, &["dictionary".into()]).is_err());
    assert_eq!(
        plan.selected(&home, &["dictionary".into(), "prompts".into()])?,
        input
    );
    Ok(())
}

struct Temp(PathBuf);
impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
#[test]
fn preview_is_read_only_and_rollback_cannot_overwrite_a_different_snapshot() -> Result<()> {
    let tmp = Temp(std::env::temp_dir().join(format!("mote-plan-{}", local_ref()?)));
    let mut a = Store::open(&tmp.0)?;
    let mut b = Store::open(&tmp.0)?;
    let (first, mut active) = a.settings()?;
    assert!(a.previous(first).is_err());
    active.theme = "dark".into();
    active.history_minutes = 5;
    let rev = a.save(first, &active)?;
    let task = Conversation {
        device: 1,
        host: 2,
        session: 3,
    };
    a.reserve(task, false, Intent::Start, &[Intent::Start])?;
    assert!(a.remember(rev, "retained", false, 100)?);
    let previous = a.previous(rev)?;
    let plan = RestorePlan::read(&active, &previous)?;
    let groups = vec!["appearance".into()];
    let q = Cell::new(false);
    assert!(
        a.apply_restore(rev, &plan, &groups, Some(&previous), || !q.replace(true))
            .is_err()
    );
    assert!(q.get());
    assert_eq!(b.settings()?, (rev, active.clone()));
    assert_eq!(b.previous(rev)?, previous);
    let other = r#"{"schema":1,"theme":"light"}"#;
    b.db.execute("UPDATE config SET previous=?1", [other])
        .map_err(|_| STALE)?;
    assert!(
        a.apply_restore(rev, &plan, &groups, Some(&previous), || true)
            .is_err()
    );
    assert!(
        a.apply_restore(rev, &plan, &groups, Some(other), || true)
            .is_err()
    );
    assert_eq!(b.settings()?, (rev, active.clone()));
    b.db.execute("UPDATE config SET previous=?1", [&previous])
        .map_err(|_| STALE)?;
    let (saved, next) = a.apply_restore(rev, &plan, &groups, Some(&previous), || true)?;
    assert!(
        a.apply_restore(rev, &plan, &groups, Some(&previous), || true)
            .is_err()
    );
    drop(a);
    let reopened = Store::open(&tmp.0)?;
    assert_eq!(reopened.settings()?, (saved, next.clone()));
    assert_eq!(reopened.previous(saved)?, active.backup()?);
    assert_eq!(next.theme, "system");
    assert_eq!(next.history_minutes, 5);
    assert!(b.journal()?.blocked(task));
    assert_eq!(b.entries(110)?.len(), 1);
    Ok(())
}

#[test]
fn explicitly_skipped_bindings_preserve_local_overrides_but_absent_portable_keys_are_removed()
-> Result<()> {
    let mut prefs = Preferences::default();
    prefs
        .bindings
        .insert("global:left:tap".into(), "off".into());
    prefs
        .bindings
        .insert("global:right:tap".into(), "voice".into());
    prefs
        .bindings
        .insert("app-preserved:tap".into(), "lock".into());
    let source = r#"{"schema":1,"bindings":{"global:left:tap":"future-action","app-preserved:tap":"voice"}}"#;
    let plan = RestorePlan::read(&prefs, source)?;
    assert_eq!(plan.summary()["skipped"], 2);
    let rows = plan.page("bindings", 0)?;
    assert_eq!(rows["total"], 1);
    assert_eq!(rows["rows"][0]["key"], "global:right:tap");
    assert!(rows["rows"][0]["after"].is_null());
    let selected = plan.selected(&prefs, &["bindings".into()])?;
    assert_eq!(selected.bindings["global:left:tap"], "off");
    assert_eq!(selected.bindings["app-preserved:tap"], "lock");
    assert!(!selected.bindings.contains_key("global:right:tap"));
    Ok(())
}
#[test]
fn a_valid_large_file_still_allows_an_appearance_only_restore() -> Result<()> {
    let mut home = Preferences::default();
    for i in 0..24 {
        let mut service = home.services[0].clone();
        service.id = format!("service-{i}");
        service.name = "S".repeat(80);
        if i > 0 {
            home.services.push(service);
        }
    }
    home.validate()?;
    let mut incoming = Preferences {
        theme: "light".into(),
        prompts: (0..31)
            .map(|n| Prompt {
                name: format!("sample-{n}"),
                text: "a".repeat(8100),
            })
            .collect(),
        ..Default::default()
    };
    let extra = MAX_CONFIG - serde_json::to_vec(&incoming).map_err(|_| BAD)?.len() - 500;
    incoming.prompts.push(Prompt {
        name: "more".into(),
        text: "a".repeat(extra.min(8192)),
    });
    incoming.validate()?;
    let data = incoming.backup()?;
    assert!(home.restore(&data).is_err());
    let plan = RestorePlan::read(&home, &data)?;
    assert!(plan.selected(&home, &["prompts".into()]).is_err());
    let next = plan.selected(&home, &["appearance".into()])?;
    assert_eq!(next.theme, "light");
    assert_eq!(next.prompts, home.prompts);
    Ok(())
}
