use super::super::tests::fixture;
use super::*;
use std::cell::Cell;

fn row(i: usize, title: &str) -> Value {
    json!({"app":"Editor","bundle":"org.example.editor","title":title,"exact":true,
        "id":format!("private-native-{i}"),"hidden":false,"minimized":false})
}
fn one(m: &Media, s: &Session, row: &Value) -> Result<List> {
    let mut list = List::new(m, s)?;
    list.collect(&json!({"items":[row]}), &s.preferences.private_apps)?;
    Ok(list)
}
fn confirm(list: &List, i: usize, extra: bool) -> Value {
    json!({"token":list.id,"revision":list.revision,"choice":list.display()["items"][i],
        "type":"switch_focus","confirmed":true,"mayInterrupt":list.may_interrupt,"reviewed":extra})
}

#[test]
fn duplicate_display_names_truncated_lists_and_every_private_identifier_fail_closed() -> Result<()>
{
    fixture(|m, s| {
        for private in [
            "editor",
            " Editor.app ",
            "EDITOR.EXE",
            "C:\\Programs\\Editor.exe",
            "/Applications/Editor.app",
            "org.example.EDITOR",
            "ＯＲＧ.example.editor",
            "/Applications/Ｅｄｉｔｏｒ.app",
        ] {
            let mut l = List::new(m, s)?;
            l.collect(
                &json!({"items":[row(1,"private title")]}),
                &[private.to_owned()],
            )?;
            assert!(l.items.is_empty() && !l.display().to_string().contains("private title"));
        }
        for shadow in [
            "  notes ",
            "ＮＯＴＥＳ",
            "note\u{200b}s",
            "NOTES",
            "notes\u{2067}",
            "no\u{feff}tes",
            "no\u{fe0f}tes",
        ] {
            let mut l = List::new(m, s)?;
            let mut other = row(2, "notes");
            other["app"] = json!("Different");
            other["bundle"] = json!("org.example.other");
            l.collect(&json!({"items":[row(0,"notes"),row(1,shadow),other]}), &[])?;
            assert_eq!(l.items.len(), 1, "{shadow:?}");
            assert_eq!(l.display()["items"][0]["app"], "Different");
            for private in ["org.example", "private-native"] {
                assert!(!l.display().to_string().contains(private));
            }
        }
        let mut l = List::new(m, s)?;
        assert!(
            l.collect(&json!({"items":[row(0,"a"),row(0,"b")]}), &[])
                .is_err()
        );
        let full = (0..150)
            .map(|n| row(n, &format!("window-{n}")))
            .collect::<Vec<_>>();
        assert!(l.collect(&json!({"items":full}), &[]).is_err());
        let mut twins = List::new(m, s)?;
        twins.collect(
            &json!({"items":[row(12,"Café"),row(13,"Café"),row(14,"Cafe\u{301}")]}),
            &[],
        )?;
        assert!(twins.items.is_empty() && twins.duplicates == 3);
        for key in [
            "id",
            "title",
            "bundle",
            "app",
            "exact",
            "hidden",
            "minimized",
        ] {
            let mut bad = row(3, "test");
            bad[key] = Value::Null;
            if let Ok(list) = one(m, s, &bad) {
                assert!(list.items.is_empty());
            }
        }
        Ok(())
    })
}

#[test]
fn an_entry_selects_its_original_handle_after_sorting_and_never_falls_back_on_an_unconfirmed_reply()
-> Result<()> {
    fixture(|m, s| {
        let raw = (0..120)
            .map(|i| row(i, &format!("editor {}", 119 - i)))
            .collect::<Vec<_>>();
        for (index, verified) in [(119, true), (0, false), (54, true)] {
            let mut l = List::new(m, s)?;
            l.collect(&json!({"items":raw}), &[])?;
            let req = confirm(&l, index, false);
            let sent = Cell::new(0);
            let reply = l.spend(s, &req, false, |r, p, _| {
                assert!(!p.stopped());
                sent.set(sent.get() + 1);
                assert_eq!(r["id"], raw[index]["id"]);
                assert_eq!(r["title"], raw[index]["title"]);
                assert_eq!(r["type"], "switchFocus");
                Ok(json!({"ok":true,"verified":verified}))
            })?;
            assert_eq!(sent.get(), 1);
            assert_eq!(reply["verified"], verified);
            assert_eq!(reply["id"], req["choice"]["id"]);
            assert!(!reply.to_string().contains("private-native"));
        }
        for reply in [
            json!({}),
            json!({"ok":false}),
            json!({"ok":true}),
            Value::Null,
        ] {
            let l = one(m, s, &raw[0])?;
            let r = confirm(&l, 0, false);
            let n = Cell::new(0);
            assert!(
                l.spend(s, &r, false, |_, _, _| {
                    n.set(n.get() + 1);
                    Ok(reply)
                })
                .is_err()
            );
            assert_eq!(n.get(), 1);
        }
        Ok(())
    })
}

#[test]
fn unrelated_drop_is_inert_and_every_mismatch_consumes_only_the_original_list() -> Result<()> {
    for event in [
        "older",
        "owner",
        "private",
        "view",
        "deadline",
        "credentials",
        "drop",
        "refresh",
        "lock",
        "new-work",
        "stale-revision",
        "changed",
        "inventory",
        "title",
        "id",
        "label",
        "minimize",
        "fallback",
        "unknown",
        "read-again",
        "source",
        "other-data",
        "confirmation",
    ] {
        fixture(|m, s| {
            let mut list = one(m, s, &row(1, "window"))?;
            let mut r = confirm(&list, 0, false);
            let old = json!({"type":"switch_drop","token":"prior"});
            let cancelled = json!({"type":"switch_drop","token":r["token"]});
            m.gate.incoming(&old);
            let mut work = false;
            match event {
                "older" => {}
                "owner" => r["token"] = json!("another"),
                "private" => s.sensitive = true,
                "view" => s.end_view(),
                "deadline" => list.until = Instant::now(),
                "credentials" => m.gate.revoke(),
                "drop" => m.gate.incoming(&cancelled),
                "refresh" => m.gate.incoming(&json!({"type":"switch_list"})),
                "lock" => s.locked = true,
                "new-work" => work = true,
                "stale-revision" => r["revision"] = json!(3),
                "changed" => {
                    s.store.save(s.revision, &s.preferences)?;
                }
                "inventory" => {
                    s.inventory.changes.announce();
                }
                "title" => r["choice"]["title"] = json!("replacement"),
                "id" => r["choice"]["id"] = json!("private-native-1"),
                "label" => r["choice"]["app"] = json!("different"),
                "minimize" => r["choice"]["minimized"] = json!(true),
                "fallback" => r["choice"]["exact"] = json!(false),
                "unknown" => r["choice"]["another"] = json!(true),
                "read-again" => m.gate.remote_change(),
                "source" => r["choice"]["hidden"] = json!(true),
                "other-data" => r["mayInterrupt"] = json!(true),
                "confirmation" => r["confirmed"] = json!(false),
                _ => return Err(STALE),
            }
            let permit = list.permit.clone();
            let sent = Cell::new(0);
            let receipt = list.spend(s, &r, work, |_, _, _| {
                sent.set(sent.get() + 1);
                Ok(json!({"ok":true,"verified":true}))
            });
            assert_eq!(receipt.is_ok(), event == "older", "{event}");
            assert_eq!(sent.get(), usize::from(event == "older"));
            assert!(permit.stopped());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn restore_unhide_app_only_and_interrupting_audio_require_explicit_review() -> Result<()> {
    fixture(|m, s| {
        for reason in ["app", "hidden", "minimized", "interrupt"] {
            let mut record = row(1, "window");
            let interrupt = reason == "interrupt";
            match reason {
                "app" => {
                    record["exact"] = json!(false);
                    record["title"] = json!("");
                }
                "hidden" => record["hidden"] = json!(true),
                "minimized" => record["minimized"] = json!(true),
                _ => {}
            }
            for approved in [false, true] {
                let mut list = one(m, s, &record)?;
                list.may_interrupt = interrupt;
                let r = confirm(&list, 0, approved);
                let cancel = json!({"type":"switch_drop","token":r["token"]});
                let attempts = Cell::new(0);
                let reply = list.spend(s, &r, interrupt, |_, guard, _| {
                    attempts.set(attempts.get() + 1);
                    m.gate.incoming(&cancel);
                    assert!(guard.stopped());
                    Err("synthetic refusal")
                });
                assert!(reply.is_err());
                assert_eq!(attempts.get(), usize::from(approved));
            }
        }
        let old = one(m, s, &row(1, "window"))?;
        let current = one(m, s, &row(2, "window"))?;
        let r = confirm(&old, 0, false);
        m.local_windows = Some(current);
        m.drop_switch(&json!({"token":old.id}));
        assert!(m.local_windows.as_ref().is_some_and(|l| l.current(s)));
        let live = m.local_windows.take().ok_or(STALE)?;
        assert!(
            live.spend(s, &r, false, |_, _, _| Err("must not reach"))
                .is_err()
        );
        for cmd in ["windows", "focus", "leave_windows"] {
            assert!(s.handle(&json!({"type":cmd,"id":"old"})).is_err());
        }
        assert!(
            m.switch_request(
                s,
                &json!({"type":"switch_list","read":true,"revision":s.revision})
            )
            .is_err()
        );
        Ok(())
    })
}
