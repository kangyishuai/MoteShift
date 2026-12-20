use super::*;

fn change(p: &Preferences, source: &str, edit: Value) -> Result<Preferences> {
    prepare(p, source, &edit)?.map_err(|_| INVALID)?.apply(p)
}
fn book() -> Result<Preferences> {
    change(
        &Preferences::default(),
        "默认",
        json!({"kind":"append","lines":"轻摇 => 轻遥\r\ngit => Git\r\nGit => 二次替换\r\nMoteShift"}),
    )
}
#[test]
fn editing_the_same_word_in_another_project_never_changes_the_selected_list() -> Result<()> {
    let p = book()?;
    let sample = "轻摇 git `git` /tmp/git/main.rs";
    let copy = change(&p, "默认", json!({"kind":"copy","name":"另一个项目"}))?;
    assert_eq!(copy.dictionary, "默认");
    let edited = change(
        &copy,
        "另一个项目",
        json!({"kind":"update","index":0,
        "previous":{"source":"轻摇","replacement":"轻遥"},"term":{"source":"轻摇","replacement":"轻摇设备"}}),
    )?;
    assert_eq!(edited.dictionaries["默认"], p.dictionaries["默认"]);
    assert_eq!(
        test_phrase(&edited, "默认", sample)?["text"],
        "轻遥 Git `git` /tmp/git/main.rs"
    );
    assert_eq!(
        test_phrase(&edited, "另一个项目", sample)?["text"],
        "轻摇设备 Git `git` /tmp/git/main.rs"
    );
    let selected = change(&edited, "另一个项目", json!({"kind":"select"}))?;
    assert_eq!(selected.dictionary, "另一个项目");
    assert!(change(&selected, &selected.dictionary, json!({"kind":"delete"})).is_err());
    let renamed = change(
        &selected,
        &selected.dictionary,
        json!({"kind":"rename","name":"工作"}),
    )?;
    assert_eq!(renamed.dictionary, "工作");
    assert!(!renamed.dictionaries.contains_key("另一个项目"));
    let removed = change(&renamed, "默认", json!({"kind":"delete"}))?;
    assert_eq!(removed.dictionaries.len(), 1);
    let blank = change(&removed, "工作", json!({"kind":"new","name":"新的"}))?;
    assert!(blank.dictionaries["新的"].is_empty() && blank.dictionary == "工作");
    assert_eq!(blank.services, p.services);
    Ok(())
}
#[test]
fn a_stale_position_is_not_authority_to_edit_a_different_entry() -> Result<()> {
    let p = book()?;
    let old = p.dictionaries["默认"][3].clone();
    let edit = json!({"kind":"remove","index":3,"previous":old});
    let plan = prepare(&p, "默认", &edit)?.map_err(|_| INVALID)?;
    let next = change(&p, "默认", json!({"kind":"first","index":3,"previous":old}))?;
    assert_eq!(next.dictionaries["默认"][0], old);
    assert!(plan.apply(&next).is_err() && change(&next, "默认", edit).is_err());
    let after = plan.apply(&p)?;
    assert_eq!(after.dictionaries["默认"], next.dictionaries["默认"][1..]);
    Ok(())
}
#[test]
fn extension_is_atomic_with_a_precise_line_and_no_silent_overwrite() -> Result<()> {
    let p = book()?;
    for (lines, at) in [
        ("新项目\n\n轻摇 => 新的", 3),
        ("One\nTwo =>\nThree", 2),
        ("A\nA", 2),
        ("A\n=> 意外", 2),
        ("以\u{202e}后", 1),
        ("A\nx\ty", 2),
    ] {
        let result = prepare(&p, "默认", &json!({"kind":"append","lines":lines}))?;
        assert!(result.is_err_and(|v| v["issue"]["line"] == at));
    }
    assert_eq!(p, book()?);
    assert!(change(&p, "默认", json!({"kind":"copy","name":"默认"})).is_err());
    assert!(change(&p, "默认", json!({"kind":"copy","name":"\u{2066}例"})).is_err());
    assert!(change(&p, "默认", json!({"kind":"delete","other":true})).is_err());
    assert!(test_phrase(&p, "默认", "").is_err());
    Ok(())
}
#[test]
fn literal_arrows_spacing_caps_and_technical_names_survive_round_trip() -> Result<()> {
    let p = book()?;
    let term = Term {
        source: "f=>g".into(),
        replacement: " f => g ".into(),
    };
    let p = change(&p, "默认", json!({"kind":"add","term":term}))?;
    assert_eq!(p.dictionaries["默认"].last(), Some(&term));
    let text = test_phrase(&p, "默认", "f=>g")?;
    assert_eq!(text["text"], " f => g ");
    let lines = (0..496).map(|n| format!("hotword{n}")).collect::<Vec<_>>();
    let full = change(
        &p,
        "默认",
        json!({"kind":"append","lines":lines[..495].join("\n")}),
    )?;
    assert_eq!(full.dictionaries["默认"].len(), 500);
    let extra = prepare(
        &p,
        "默认",
        &json!({"kind":"append","lines":lines.join("\n")}),
    )?;
    assert!(extra.is_err_and(|v| v["issue"]["line"] == 496));
    assert!(
        change(
            &p,
            "默认",
            json!({"kind":"add","term":{"source":"词".repeat(41),"replacement":""}})
        )
        .is_err()
    );
    let restored = p.restore(&p.backup()?)?;
    assert_eq!(restored.dictionaries, p.dictionaries);
    Ok(())
}

#[test]
fn backups_reject_duplicate_project_names_and_keep_unusual_literals() -> Result<()> {
    let p = book()?;
    for key in [r#""Talk""#, r#""\u0054alk""#] {
        let source = format!(
            r#"{{"schema":1,"dictionary":"Talk","dictionaries":{{"Talk":[{{"source":"one","replacement":"two"}}],{key}:[]}}}}"#
        );
        assert!(p.restore(&source).is_err());
    }
    let mut special = change(&p, "默认", json!({"kind":"copy","name":"__proto__"}))?;
    special.dictionary = "__proto__".into();
    let restored = p.restore(&special.backup()?)?;
    assert_eq!(restored.dictionary, "__proto__");
    assert_eq!(restored.dictionaries, special.dictionaries);
    Ok(())
}
