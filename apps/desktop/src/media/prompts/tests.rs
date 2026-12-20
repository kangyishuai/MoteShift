use super::super::tests::fixture;
use super::*;
use moteshift::config::Prompt;

fn setup(m: &mut Media, s: &mut Session) -> Result<Value> {
    let mut next = s.preferences.clone();
    next.prompts = vec![
        Prompt {
            name: "同名".into(),
            text: "请检查 {{selection}} · {{project}}".into(),
        },
        Prompt {
            name: "同名".into(),
            text: "保留目录名称".into(),
        },
    ];
    s.store.save(s.revision, &next)?;
    s.snapshot()?;
    s.replace_draft("👋 编译 编译".into(), false)?;
    m.entered = m.gate.epoch();
    Ok(
        json!({"type":"prompt_preview","kind":"draft","mode":"replace","index":0,"original":s.preferences.prompts[0],
        "span":{"start":6,"end":8,"selected":true,"edit":s.edit.to_string(),"revision":s.revision,"text":"编译"},
        "revision":s.revision,"edit":s.edit.to_string(),"variables":{
          "project":{"from":"dictionary","value":s.preferences.dictionary},
          "selection":{"from":"selection","value":"编译"}}}),
    )
}
fn commit(proof: &Value) -> Value {
    json!({"type":if proof["kind"]=="draft"{"prompt_apply"}else{"prompt_save"},"review":proof["review"],
        "token":proof["token"],"confirmed":true,"revision":proof["revision"],"edit":proof["edit"]})
}
fn for_draft(proof: &Value, input: &Value) -> Value {
    let mut r = commit(proof);
    if let Some(span) = input.get("span") {
        r["span"] = span.clone();
    }
    r
}
#[test]
fn one_replacement_targets_only_the_second_selection_and_undo_restores_it() -> Result<()> {
    fixture(|m, s| {
        let request = setup(m, s)?;
        let proof = m.prompt_request(s, &request)?;
        assert_eq!(proof["review"]["body"], "请检查 编译 · 默认");
        assert_eq!(proof["review"]["previous"], "编译");
        assert!(!proof.to_string().contains("👋"));
        let action = for_draft(&proof, &request);
        let result = m.prompt_request(s, &action)?;
        assert_eq!(result["text"], "👋 编译 请检查 编译 · 默认");
        assert_eq!(result["restoredSelection"]["start"], 6);
        assert_eq!(
            result["restoredSelection"]["end"],
            6 + "请检查 编译 · 默认".encode_utf16().count()
        );
        assert!(m.prompt_request(s, &action).is_err());
        let restored =
            s.handle(&json!({"type":"undo_draft","before":s.scratch,"edit":s.edit.to_string()}))?;
        assert_eq!(restored["draft"], "👋 编译 编译");
        assert_eq!(restored["restoredSelection"]["start"], 6);
        assert_eq!(restored["restoredSelection"]["end"], 8);
        assert!(s.store.entries(1)?.is_empty() && m.workers.is_empty());
        Ok(())
    })
}

#[test]
fn copied_sources_and_targets_are_revalidated_before_a_draft_change() -> Result<()> {
    for change in [
        "field",
        "source",
        "project",
        "span",
        "emoji",
        "missing",
        "extra",
        "wrong-name",
        "wrong-index",
        "private",
        "size",
        "late",
        "view",
        "superseded",
        "cancel",
        "revoked",
        "pending-draft",
        "tamper",
        "route",
        "receipt",
        "wrong-type",
        "manual",
        "late-drop",
    ] {
        fixture(|m, s| {
            let mut r = setup(m, s)?;
            let initial = s.scratch.clone();
            let old = m.prompt_request(s, &r)?;
            match change {
                "field" => r["variables"]["selection"]["value"] = json!("代码"),
                "source" => r["variables"]["project"]["from"] = json!("draft"),
                "project" => r["variables"]["project"]["value"] = json!("错项目"),
                "span" => r["span"]["end"] = json!(7),
                "emoji" => r["span"]["start"] = json!(1),
                "missing" => r["variables"]["selection"] = Value::Null,
                "extra" => r["variables"]["text"] = json!({"from":"draft","value":s.scratch}),
                "wrong-name" => r["original"]["text"] = json!("another"),
                "wrong-index" => r["index"] = json!(1),
                "private" => s.sensitive = true,
                "size" => {
                    r["variables"]["project"] = json!({"from":"manual","value":"y".repeat(16384)});
                }
                "manual" => {
                    r["mode"] = json!("append");
                    r["variables"]["project"] = json!({"from":"manual","value":"{{selection}}"});
                }
                _ => {}
            }
            let response = m.prompt_request(s, &r);
            if matches!(
                change,
                "field"
                    | "source"
                    | "project"
                    | "span"
                    | "emoji"
                    | "missing"
                    | "extra"
                    | "wrong-name"
                    | "wrong-index"
                    | "private"
                    | "size"
            ) {
                assert!(response.is_err(), "{change}");
            } else {
                let fresh = response?;
                let mut apply = for_draft(&fresh, &r);
                match change {
                    "late" => m.prompt.as_mut().ok_or(STALE)?.until = Instant::now(),
                    "view" => s.end_view(),
                    "superseded" => {
                        m.prompt_request(s, &r)?;
                    }
                    "cancel" => m
                        .gate
                        .incoming(&json!({"type":"prompt_drop","token":apply["token"]})),
                    "revoked" => m.gate.revoke(),
                    "pending-draft" => m.gate.incoming(&json!({"type":"draft"})),
                    "tamper" => apply["review"]["body"] = json!("replacement"),
                    "route" => apply["review"]["span"]["start"] = json!(3),
                    "receipt" => apply["confirmed"] = json!(false),
                    "wrong-type" => apply["type"] = json!("prompt_save"),
                    "late-drop" | "manual" => {
                        let earlier = json!({"type":"prompt_drop","token":old["token"]});
                        m.gate.incoming(&earlier);
                        m.drop_prompt(&earlier);
                        let result = m.prompt_request(s, &apply)?;
                        if change == "manual" {
                            assert_eq!(result["text"], "👋 编译 编译\n请检查 编译 · {{selection}}");
                        }
                        assert!(m.workers.is_empty());
                        return Ok(());
                    }
                    _ => return Err(STALE),
                }
                assert!(m.prompt_request(s, &apply).is_err(), "{change}");
            }
            assert_eq!(s.scratch, initial);
            assert!(m.workers.is_empty());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn a_library_change_cannot_use_plain_save_or_replace_a_busy_or_revised_workspace() -> Result<()> {
    for mode in [
        "commit",
        "revoked",
        "stale",
        "busy",
        "tamper",
        "wrong-action",
        "private",
        "injected",
    ] {
        fixture(|m, s| {
            setup(m, s)?;
            let before = s.preferences.clone();
            let mut bypass = before.clone();
            bypass.prompts.clear();
            assert!(
                s.handle(&json!({"type":"save","revision":s.revision,"preferences":bypass}))
                    .is_err()
            );
            assert!(
                s.handle(&json!({"type":"expand","index":1,"variables":{}}))
                    .is_err()
            );
            let request = json!({"type":"prompt_preview","kind":"library","revision":s.revision,"edit":s.edit.to_string(),
                "change":{"kind":"workflow","index":1,"original":before.prompts[1]}});
            let proof = m.prompt_request(s, &request)?;
            let mut r = commit(&proof);
            let rev = s.revision;
            match mode {
                "commit" => {
                    let response = m.prompt_request(s, &r)?;
                    assert_eq!(response["revision"], rev + 1);
                    assert_eq!(s.preferences.custom_prompt, "保留目录名称");
                    assert_eq!(s.preferences.workflow, before.workflow);
                    assert_eq!(s.preferences.prompts, before.prompts);
                    m.entered = m.gate.epoch();
                    assert!(m.prompt_request(s, &r).is_err());
                    assert_eq!(s.store.previous(s.revision)?, before.backup()?);
                    return Ok(());
                }
                "revoked" => m.gate.revoke(),
                "stale" => {
                    s.store.save(s.revision, &before)?;
                }
                "busy" => {
                    m.append(s, selected(s, "asr")?, vec![], String::new())?;
                }
                "tamper" => r["review"]["workflow"]["after"] = json!("different"),
                "wrong-action" => r["type"] = json!("prompt_apply"),
                "private" => s.sensitive = true,
                "injected" => r["preferences"] = json!(bypass),
                _ => return Err(STALE),
            }
            assert!(m.prompt_request(s, &r).is_err());
            if mode == "busy" {
                assert!(!m.slots[0].token.stopped());
            }
            assert_eq!(s.store.settings()?.1, before);
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn whole_draft_and_selected_text_are_distinct_and_the_receipt_cannot_be_rewritten() -> Result<()> {
    fixture(|m, s| {
        let mut r = setup(m, s)?;
        r["index"] = json!(1);
        r["original"] = json!(s.preferences.prompts[1]);
        r["variables"] = json!({});
        r["mode"] = json!("replace_all");
        assert!(m.prompt_request(s, &r).is_err());
        r["span"] = json!({"start":0,"end":8,"selected":false,"text":s.scratch,
            "revision":s.revision,"edit":s.edit.to_string()});
        r["mode"] = json!("replace");
        assert!(m.prompt_request(s, &r).is_err());
        r["mode"] = json!("replace_all");
        let review = m.prompt_request(s, &r)?;
        let mut forged = for_draft(&review, &r);
        forged["review"]["mode"] = json!("replace");
        assert!(m.prompt_request(s, &forged).is_err());
        assert_eq!(s.scratch, "👋 编译 编译");
        let fresh = m.prompt_request(s, &r)?;
        let response = m.prompt_request(s, &for_draft(&fresh, &r))?;
        assert_eq!(response["text"], "保留目录名称");
        let restored =
            s.handle(&json!({"type":"undo_draft","before":s.scratch,"edit":s.edit.to_string()}))?;
        assert_eq!(restored["draft"], "👋 编译 编译");
        Ok(())
    })
}

#[test]
fn mixing_an_old_page_with_a_new_storage_revision_cannot_roll_back_templates() -> Result<()> {
    use moteshift::storage::Store;
    let path = std::env::temp_dir().join(format!("mote-template-{}", local_ref()?));
    let mut page = Session::new(Store::open(&path)?, true)?;
    let mut writer = Store::open(&path)?;
    let old = page.preferences.clone();
    let mut new = old.clone();
    new.prompts[0].text = "updated".into();
    new.custom_prompt = "only current".into();
    let later = writer.save(page.revision, &new)?;
    for revision in [page.revision, later] {
        assert!(
            page.handle(&json!({"type":"save","revision":revision,"preferences":old}))
                .is_err()
        );
    }
    assert_eq!(writer.settings()?, (later, new));
    drop(page);
    drop(writer);
    std::fs::remove_dir_all(path).map_err(|_| "cleanup")
}

#[test]
fn moving_between_identical_spans_invalidates_source_and_replacement_without_any_typing()
-> Result<()> {
    for mode in ["append", "replace"] {
        fixture(|m, s| {
            let mut r = setup(m, s)?;
            r["mode"] = json!(mode);
            let original = s.scratch.clone();
            let proof = m.prompt_request(s, &r)?;
            let mut stale = for_draft(&proof, &r);
            stale["span"]["start"] = json!(3);
            stale["span"]["end"] = json!(5);
            assert!(m.prompt_request(s, &stale).is_err());
            assert!(m.prompt_request(s, &for_draft(&proof, &r)).is_err());
            let fresh = m.prompt_request(s, &r)?;
            assert!(m.prompt_request(s, &commit(&fresh)).is_err());
            assert_eq!(s.scratch, original);
            Ok(())
        })?;
    }
    Ok(())
}
