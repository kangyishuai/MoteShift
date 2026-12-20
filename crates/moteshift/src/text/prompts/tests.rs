use super::*;

#[test]
fn every_field_order_and_repeat_expands_exactly_once() -> Result<()> {
    let fields_in_order = ["text", "selection", "project"];
    for mut code in 0..3_u32.pow(6) {
        let mut source = String::new();
        let mut expected = String::new();
        let mut values = BTreeMap::new();
        let mut distinct = Vec::new();
        for turn in 0..6 {
            let i = (code % 3) as usize;
            code /= 3;
            let field = fields_in_order[i];
            let value = [r"C:\Workspace\notes", "🪶 {{project}}", "$1 & <b>demo</b>"][i];
            source.push_str(&format!(" +{turn} {{{{ {field} }}}}"));
            expected.push_str(&format!(" +{turn} {value}"));
            values.insert(field.to_owned(), value.to_owned());
            if !distinct.contains(&field) {
                distinct.push(field);
            }
        }
        assert_eq!(fields(&source)?, distinct);
        assert_eq!(render(&source, &values)?, expected);
        values.remove(distinct[0]);
        assert!(render(&source, &values).is_err());
    }
    Ok(())
}
#[test]
fn incomplete_and_oversize_requests_are_rejected_without_truncating() -> Result<()> {
    for bad in [
        "",
        "{{name}}",
        "{{ text",
        "bad }}",
        "}}{{text}}",
        "{{{{text}}}}",
        "{{ command }}",
        "x\0",
        "{{ }}",
    ] {
        assert!(fields(bad).is_err());
    }
    let body = "a".repeat(8192);
    let vars = BTreeMap::from([("text".to_owned(), body.clone())]);
    assert_eq!(render("{{text}}{{text}}", &vars)?.len(), 16384);
    assert!(render("{{text}}{{text}}!", &vars).is_err());
    assert!(render("literal", &vars).is_err());
    assert!(
        render(
            "{{text}}",
            &BTreeMap::from([("text".to_owned(), "  ".into())])
        )
        .is_err()
    );
    assert!(fields(&("X".to_owned() + &body)).is_err());
    let demo = sample("请检查 {{project}} 的 {{selection}}")?;
    assert!(demo["values"].get("text").is_none());
    assert_eq!(demo["fields"], json!(["project", "selection"]));
    Ok(())
}
#[test]
fn same_titles_are_never_interchangeable_and_detached_workflows_do_not_follow_edits() -> Result<()>
{
    let mut p = Preferences {
        prompts: vec![
            Prompt {
                name: "same".into(),
                text: "literal".into(),
            },
            Prompt {
                name: "same".into(),
                text: "{{text}}".into(),
            },
            Prompt {
                name: "old".into(),
                text: "{{unsupported}}".into(),
            },
        ],
        ..Default::default()
    };
    let old = p.clone();
    for (index, operation) in [(1, "workflow"), (0, "first"), (5, "remove")] {
        let original = p.prompts.get(index).unwrap_or(&p.prompts[0]).clone();
        assert!(
            plan(
                &p,
                &json!({"kind":operation,"index":index,"original":original})
            )
            .is_err()
        );
    }
    let req = json!({"kind":"workflow","index":0,"original":p.prompts[0]});
    let frozen = plan(&p, &req)?;
    p = frozen.apply(&p)?;
    assert_eq!(p.workflow, old.workflow);
    assert_eq!(p.custom_prompt, "literal");
    assert_eq!(
        frozen.proof()["workflow"]["instruction"],
        json!(super::super::instruction("W12", "literal"))
    );
    assert!(frozen.apply(&p).is_err());
    let new = Prompt {
        name: "updated".into(),
        text: "changed".into(),
    };
    let edit = json!({"kind":"update","index":0,"original":p.prompts[0],"item":new});
    let planned = plan(&p, &edit)?;
    let mut other = p.clone();
    other.prompts.swap(0, 1);
    assert!(planned.apply(&other).is_err() && plan(&other, &edit).is_err());
    p = planned.apply(&p)?;
    assert_eq!(p.custom_prompt, "literal");
    p = plan(
        &p,
        &json!({"kind":"remove","index":2,"original":p.prompts[2]}),
    )?
    .apply(&p)?;
    assert_eq!(p.prompts.len(), 2);
    let dup = json!({"kind":"duplicate","index":1,"original":p.prompts[1],"item":new});
    p = plan(&p, &dup)?.apply(&p)?;
    assert_eq!(p.prompts[2], new);
    let prior = p.prompts[1].clone();
    p = plan(&p, &json!({"kind":"first","index":1,"original":prior}))?.apply(&p)?;
    assert_eq!(p.prompts[0], prior);
    assert_eq!(p.services, old.services);
    assert_eq!(p.private_apps, old.private_apps);
    Ok(())
}
#[test]
fn built_in_requirements_can_be_copied_without_the_common_wrapper() -> Result<()> {
    for id in ["W03", "W04", "W06", "W07", "W08", "W09", "W10", "W11"] {
        let p = Preferences::default();
        let detail = crate::workflow::preview(id, &p)?;
        let required = detail["requirement"].as_str().ok_or(STALE)?;
        assert_eq!(
            super::super::instruction("W12", required),
            super::super::instruction(id, "")
        );
        let mut p = p;
        p.prompts = vec![
            Prompt {
                name: "example".into(),
                text: required.into()
            };
            60
        ];
        let new = json!({"kind":"create","item":p.prompts[0]});
        assert!(plan(&p, &new).is_err());
        p.prompts.pop();
        assert_eq!(plan(&p, &new)?.apply(&p)?.prompts.len(), 60);
    }
    Ok(())
}

#[test]
fn dense_fields_can_show_a_short_example_without_weakening_the_real_limit() -> Result<()> {
    let source = "{{text}}".repeat(1024);
    let sample = sample(&source)?;
    assert_eq!(sample["short"], true);
    assert_eq!(sample["body"], "T".repeat(1024));
    let variables = BTreeMap::from([("text".into(), "y".repeat(17))]);
    assert!(render(&source, &variables).is_err());
    Ok(())
}
