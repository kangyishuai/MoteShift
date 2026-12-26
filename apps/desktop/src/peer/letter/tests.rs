use super::*;
use crate::media::Media;

fn source() -> Value {
    json!({"name":"另一台电脑","print":"A1".repeat(32),"remote":"192.0.2.21","local":"192.0.2.22"})
}
fn fixture(run: impl FnOnce(&mut Peer, &mut Session, &mut Media) -> Result<()>) -> Result<()> {
    let root = std::env::temp_dir().join(format!("mote-letter-{}", token()?));
    let mut s = Session::new(moteshift::storage::Store::open(&root)?, true)?;
    let mut p = s.preferences.clone();
    p.boundary = Boundary::Lan;
    s.store.save(s.revision, &p)?;
    s.snapshot()?;
    s.replace_draft("本机原文".into(), false)?;
    let mut peer = Peer::default();
    peer.begin(
        &s,
        Ipv4Addr::LOCALHOST,
        None,
        Duration::from_secs(150),
        false,
    );
    peer.receiver = Some(Grants {
        text: true,
        pages: false,
    });
    peer.received = Some(Parcel {
        token: token()?,
        text: "来自另一端 🪶".into(),
    });
    let outcome = run(&mut peer, &mut s, &mut Media::default());
    drop(peer);
    drop(s);
    std::fs::remove_dir_all(root).map_err(|_| "fixture")?;
    outcome
}
fn base(p: &Peer, s: &Session, take: bool) -> Result<Value> {
    let item = p.received.as_ref().ok_or(STALE)?;
    Ok(
        json!({"type":"peer_letter_review","review":true,"take":take,"editorView":s.view.to_string(),
        "revision":s.revision,"edit":s.edit.to_string(),"inventory":s.inventory.stamp().to_string(),
        "before":if take{s.scratch.as_str()}else{""},"expected":item.text,"token":item.token,"source":source()}),
    )
}
fn prepare(p: &mut Peer, s: &Session, take: bool) -> Result<Value> {
    let mut r = base(p, s, take)?;
    let answer = p.plan_letter(s, &r, source(), || true)?;
    assert_eq!(answer["token"], r["token"]);
    assert_eq!(answer["take"], take);
    if take {
        assert_eq!(
            answer["after"].as_str(),
            Some(merge(&s.scratch, r["expected"].as_str().ok_or(STALE)?)?.as_str())
        );
    } else {
        assert!(answer["after"].is_null());
    }
    r["type"] = json!(if take { "peer_adopt" } else { "peer_discard" });
    r["approval"] = answer["approval"].clone();
    r["confirmed"] = json!(true);
    r["turn"] = json!("1");
    Ok(r)
}
fn apply(p: &mut Peer, s: &mut Session, m: &mut Media, r: &Value) -> Result<Value> {
    let permit = m.reserve_draft(s, r)?.ok_or(STALE)?;
    m.append_letter(
        s,
        r,
        permit,
        || true,
        |session| p.settle_letter(session, r, source(), |_| true),
    )
}
fn query(r: &Value) -> Value {
    json!({"type":"draft_check","turn":r["turn"],"operation":"peer_adopt","revision":r["revision"],"edit":r["edit"],"editorView":r["editorView"]})
}

#[test]
fn pickup_preserves_a_stored_copy_after_reply_loss_until_a_review_or_stop() -> Result<()> {
    for take in [false, true] {
        fixture(|p, s, m| {
            p.pickup = pickup::State::Inbox;
            p.pickup_notice(s, pickup::Notice::Collected(Err("lost")));
            assert_eq!(p.state()["pickup"], "inbox");
            assert!(p.status.contains("未确认"));
            assert!(p.received.is_some());
            let command = prepare(p, s, take)?;
            let result = if take {
                apply(p, s, m, &command)?["letter"].take()
            } else {
                p.settle_letter(s, &command, source(), |_| true)?
            };
            assert!(result["peer"].is_object() && result["peer"]["incoming"].is_null());
            assert!(p.gate.is_none() && p.receiver.is_none() && p.pickup.name().is_none());
            assert_eq!(
                s.scratch,
                if take {
                    "本机原文\n来自另一端 🪶"
                } else {
                    "本机原文"
                }
            );
            assert!(apply(p, s, m, &command).is_err());
            p.pickup_notice(s, pickup::Notice::Collected(Ok(Receipt::Stored)));
            assert!(p.gate.is_none() && p.received.is_none());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn one_local_append_and_undo_survive_reply_loss_without_a_network_action() -> Result<()> {
    fixture(|p, s, m| {
        let r = prepare(p, s, true)?;
        let before = s.edit;
        let previous = p.state();
        let changed = apply(p, s, m, &r)?;
        assert_eq!(changed["draft"], "本机原文\n来自另一端 🪶");
        assert!(changed["undo"] == true && changed["letter"]["peer"]["incoming"].is_null());
        assert_eq!(s.edit, before + 1);
        assert!(apply(p, s, m, &r).is_err());
        let mut duplicate = r.clone();
        duplicate["turn"] = json!("2");
        duplicate["before"] = json!(s.scratch);
        duplicate["edit"] = json!(s.edit.to_string());
        assert!(apply(p, s, m, &duplicate).is_err());
        let checked = m.draft_check(s, &query(&r), || true)?;
        assert_eq!(checked["draftReceipt"], changed["draftReceipt"]);
        assert_eq!(checked["draftReceipt"]["operation"], "peer_adopt");
        assert_eq!(checked["draft"], s.scratch);
        assert_ne!(
            changed["letter"]["peer"]["observation"],
            previous["observation"]
        );
        assert!(s.store.journal()?.snapshot().1.is_empty() && p.selected.is_none() && !p.sending);
        let undo = json!({"type":"undo_draft","turn":"3","editorView":s.view.to_string(),"before":s.scratch,
            "edit":s.edit.to_string(),"revision":s.revision,"confirmed":true});
        let permit = m.reserve_draft(s, &undo)?.ok_or(STALE)?;
        m.draft_action(s, &undo, permit, || true, |_| panic!("worker"))?;
        assert_eq!(s.scratch, "本机原文");
        assert!(m.draft_check(s, &query(&r), || true)?["draftReceipt"].is_null());
        assert!(p.received.is_none());
        Ok(())
    })
}

#[test]
fn after_stop_stale_connection_edited_back_and_replacement_never_retarget_a_letter() -> Result<()> {
    for take in [true, false] {
        for fault in 0..18 {
            fixture(|p, s, m| {
                let mut r = prepare(p, s, take)?;
                let original = r.clone();
                match fault {
                    0 => r["source"]["print"] = json!("02".repeat(32)),
                    1 => r["expected"] = json!("别的内容"),
                    2 => r["confirmed"] = json!(false),
                    3 => r["take"] = json!(!take),
                    4 => r["type"] = json!(if take { "peer_discard" } else { "peer_adopt" }),
                    5 => {
                        s.replace_draft("中间版本".into(), false)?;
                        s.replace_draft("本机原文".into(), false)?;
                    }
                    6 => p
                        .cancel
                        .incoming(&json!({"type":"peer_letter_drop","approval":r["approval"]})),
                    7 => p.gate.as_ref().ok_or(STALE)?.stop(),
                    8 => s.end_view(),
                    9 => s.sensitive = true,
                    10 => s.locked = true,
                    11 => p.letter.as_mut().ok_or(STALE)?.until = Instant::now(),
                    12 => p.received.as_mut().ok_or(STALE)?.token = token()?,
                    13 => {
                        p.receiver = Some(Grants {
                            text: false,
                            pages: true,
                        })
                    }
                    14 => {
                        s.store.save(s.revision, &s.preferences)?;
                    }
                    15 => {
                        s.inventory.changes.announce();
                    }
                    16 => {
                        let other = Switch::window(AGE);
                        p.cancel.bind(p.entered, &other, false);
                        p.gate = Some(other);
                    }
                    _ => {}
                }
                let text = s.scratch.clone();
                let edit = s.edit;
                let gate = p.cancel.clone();
                assert!(
                    p.settle_letter(s, &r, source(), |_| {
                        if fault == 17 {
                            gate.incoming(&json!({"type":"peer_stop"}));
                        }
                        true
                    })
                    .is_err(),
                    "{take} {fault}"
                );
                assert!(p.settle_letter(s, &original, source(), |_| true).is_err());
                assert_eq!(s.scratch, text);
                assert_eq!(s.edit, edit);
                assert!(p.received.is_some());
                if !s.private_context() && s.view == 1 && s.revision == s.store.settings()?.0 {
                    assert!(
                        m.draft_check(s, &query(&original), || true)?["draftReceipt"].is_null()
                    );
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn another_choice_survives_old_cancel_and_discard_does_not_change_existing_undo() -> Result<()> {
    fixture(|p, s, _| {
        s.replace_draft("本机已修改".into(), true)?;
        let original = s.draft_snapshot();
        let old = prepare(p, s, true)?;
        let discard = prepare(p, s, false)?;
        let drop = json!({"type":"peer_letter_drop","approval":old["approval"]});
        p.cancel.incoming(&drop);
        p.drop_letter(&drop);
        assert!(p.settle_letter(s, &old, source(), |_| true).is_err());
        let result = p.settle_letter(s, &discard, source(), |_| true)?;
        assert_eq!(result["take"], false);
        assert_eq!(s.draft_snapshot(), original);
        assert!(p.received.is_none());
        assert!(p.settle_letter(s, &discard, source(), |_| true).is_err());
        Ok(())
    })
}
#[test]
fn invalid_or_oversized_input_leaves_the_only_copy_for_manual_review() -> Result<()> {
    assert!(merge("", "").is_err() && merge("", "a\0b").is_err());
    assert_eq!(merge("", "a")?, "a");
    assert_eq!(merge(&"甲".repeat(21844), "abc")?.len(), 65536);
    assert_eq!(merge(&"甲".repeat(21844), "abcd"), Err(LONG));
    assert!(merge("", &"x".repeat(16385)).is_err());
    fixture(|p, s, _| {
        s.replace_draft("中".repeat(21845), true)?;
        let old = s.draft_snapshot();
        assert!(prepare(p, s, true).is_err());
        assert!(p.received.is_some());
        assert_eq!(s.draft_snapshot(), old);
        assert!(prepare(p, s, false).is_ok());
        Ok(())
    })
}

#[test]
fn stop_confirmed_for_a_cannot_clear_an_identically_worded_b() -> Result<()> {
    fixture(|p, s, m| {
        let mut stop = base(p, s, false)?;
        stop["type"] = json!("peer_stop_letter");
        stop["confirmed"] = json!(true);
        let a = prepare(p, s, true)?;
        let _lost = apply(p, s, m, &a)?;
        let before = s.draft_snapshot();
        p.received = Some(Parcel {
            token: token()?,
            text: "来自另一端 🪶".into(),
        });
        assert!(p.stop_item(s, &stop, &source(), || true).is_err());
        assert!(p.received.is_some() && p.gate().is_ok());
        stop["token"] = json!(p.received.as_ref().ok_or(STALE)?.token);
        assert!(p.stop_item(s, &stop, &source(), || false).is_err());
        assert_eq!(p.stop_item(s, &stop, &source(), || true)?["stopped"], true);
        assert!(p.received.is_none() && p.gate().is_err());
        assert_eq!(before, s.draft_snapshot());
        Ok(())
    })
}
