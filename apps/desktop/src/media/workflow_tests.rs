use super::tests::fixture;
use super::*;

#[test]
fn browsing_and_default_changes_do_not_process_the_draft() -> Result<()> {
    fixture(|m, s| {
        s.monitored = true;
        s.replace_draft("私有备注".into(), false)?;
        let prefs = s.preferences.clone();
        let edit = s.edit;
        let revision = s.revision;
        let mut ask = json!({"type":"workflow_preview","workflow":"W02","revision":revision});
        for id in moteshift::workflow::IDS {
            ask["workflow"] = json!(id);
            let data = s.handle(&ask)?;
            assert_eq!(data["id"], id);
            assert!(!data.to_string().contains("私有备注"));
        }
        assert_eq!(s.store.settings()?, (revision, prefs.clone()));
        s.sensitive = true;
        assert!(s.handle(&ask).is_err());
        s.sensitive = false;
        let valid = json!({"workflow":"W05","confirmed":true,"revision":revision,"previous":prefs.workflow});
        for (field, value) in [
            ("revision", json!(99)),
            ("previous", json!("W11")),
            ("workflow", json!("W12")),
            ("workflow", json!("W13")),
            ("confirmed", json!(false)),
        ] {
            let mut invalid = valid.clone();
            invalid[field] = value;
            assert!(m.save_workflow(s, &invalid).is_err());
        }
        m.group = Some("batch".into());
        assert!(m.save_workflow(s, &valid).is_err());
        m.group = None;
        m.append(s, selected(s, "asr")?, vec![], String::new())?;
        m.slots[0].sample = Some(Arc::new(vec![1u8; 100]));
        assert!(m.save_workflow(s, &valid).is_err());
        assert!(m.slots[0].sample.is_some());
        m.slots.clear();
        let result = m.save_workflow(s, &valid)?;
        assert_eq!(result["preferences"]["workflow"], "W05");
        assert_eq!(s.scratch, "私有备注");
        assert_eq!(s.edit, edit);
        assert!(m.save_workflow(s, &valid).is_err());
        assert!(s.handle(&ask).is_err());
        assert!(m.workers.is_empty() && m.capture.is_none());
        Ok(())
    })
}
#[test]
fn a_temporary_model_choice_binds_the_exact_request_until_consumed_once() -> Result<()> {
    fixture(|m, s| {
        let mut p = s.preferences.clone();
        let mut service = p.services[0].clone();
        service.id = "tidy".into();
        service.kind = "llm".into();
        service.model = "example".into();
        service.url = "http://127.0.0.1:4099/rewrite".into();
        p.selected.insert("llm".into(), service.id.clone());
        p.services.push(service);
        s.store.save(s.revision, &p)?;
        s.snapshot()?;
        s.replace_draft("只用这段".into(), false)?;
        let span = json!({"start":0,"end":4,"selected":false,"text":s.scratch,"edit":s.edit.to_string(),"revision":s.revision});
        let ask = json!({"type":"rewrite_preview","workflow":"W08","span":span});
        let review = |m: &mut Media, s: &mut Session| -> Result<Value> {
            let v = m
                .handle(s, &ask, |_| panic!("no transport"))?
                .ok_or("preview")?;
            assert_eq!(v["workflow"], "W08");
            assert!(v["prompt"].as_str().is_some_and(|v| v.contains("英语")));
            Ok(
                json!({"workflow":v["workflow"],"token":v["token"],"confirmed":true,"revision":s.revision,
                "instruction":v["prompt"],"service":v["service"],"span":span}),
            )
        };
        for field in ["workflow", "instruction", "service"] {
            let yes = review(m, s)?;
            let mut wrong = yes.clone();
            wrong[field] = json!("W07");
            assert!(m.consume_rewrite(s, &wrong).is_err());
            assert!(m.consume_rewrite(s, &yes).is_err());
        }
        let old = review(m, s)?;
        let next = review(m, s)?;
        assert!(m.consume_rewrite(s, &old).is_err());
        let (_, _, slice, instruction) = m.consume_rewrite(s, &next)?;
        assert_eq!(slice, "只用这段");
        assert!(instruction.contains("英语"));
        assert!(m.consume_rewrite(s, &next).is_err());
        assert_eq!(s.preferences.workflow, "W01");
        assert!(m.workers.is_empty() && m.capture.is_none());
        Ok(())
    })
}

#[test]
fn selected_terms_use_original_quoted_and_path_context_even_across_dom_crlf() -> Result<()> {
    fixture(|_, s| {
        let mut p = s.preferences.clone();
        p.dictionaries
            .get_mut(&p.dictionary)
            .ok_or("dictionary")?
            .push(moteshift::config::Term {
                source: "rust".into(),
                replacement: "Rust".into(),
            });
        p.workflow = "W05".into();
        s.store.save(s.revision, &p)?;
        s.snapshot()?;
        let text = "🌳 保留前文\r\nsrc/rust/main.rs `rust` rustfmt 'rust' 普通 rust 尾文";
        s.replace_draft(text.into(), false)?;
        let original_edit = s.edit;
        for (n, (offset, _)) in text.match_indices("rust").enumerate() {
            let start = text[..offset].replace("\r\n", "\n").encode_utf16().count();
            let span = json!({"selected":true,"start":start,"end":start+4,"text":"rust",
                "edit":s.edit.to_string(),"revision":s.revision});
            let result = s.handle(&json!({"type":"correct","span":span}))?;
            assert_eq!(result["original"], "rust");
            assert_eq!(result["text"], if n == 4 { "Rust" } else { "rust" });
            assert!(
                !result.to_string().contains("保留前文") && !result.to_string().contains("尾文")
            );
            assert_eq!(s.edit, original_edit);
            assert_eq!(s.scratch, text);
            if n == 4 {
                let kinds = text::changes("rust", "Rust")
                    .iter()
                    .map(|d| d.kind)
                    .collect::<Vec<_>>();
                s.handle(
                    &json!({"type":"correct_apply","token":result["token"],"span":span,
                    "confirmed":true,"proposed":"Rust","reviewed":kinds}),
                )?;
            }
        }
        assert_eq!(s.scratch, text.replace("普通 rust", "普通 Rust"));
        Ok(())
    })
}
