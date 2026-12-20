use super::*;
use moteshift::storage::Store;

fn target() -> Value {
    json!({"name":"合成设备","print":"AB".repeat(32),"local":"192.0.2.10","remote":"192.0.2.20"})
}
fn fixture(
    run: impl FnOnce(&mut Peer, &mut Session, &mut Destination) -> Result<()>,
) -> Result<()> {
    let dir = std::env::temp_dir().join(format!("mote-outgoing-{}", token()?));
    let mut s = Session::new(Store::open(&dir)?, true)?;
    let mut prefs = s.preferences.clone();
    prefs.boundary = Boundary::Lan;
    s.store.save(s.revision, &prefs)?;
    s.snapshot()?;
    s.replace_draft("同词🌱同词\r\n中间\r保留".into(), false)?;
    let mut p = Peer::default();
    p.begin(&s, Ipv4Addr::LOCALHOST, None, WINDOW, false);
    p.control = "choice-one".into();
    p.scope = Scope::Text;
    let mut d = Destination {
        peer: target(),
        until: Instant::now() + TTL,
        grants: Grants {
            text: true,
            pages: true,
        },
    };
    let result = run(&mut p, &mut s, &mut d);
    drop(p);
    drop(s);
    std::fs::remove_dir_all(&dir).map_err(|_| "cleanup")?;
    result
}
fn request(p: &Peer, s: &Session) -> Value {
    json!({"type":"peer_preview","review":true,"control":p.control,"editorView":s.view.to_string(),
        "inventory":s.inventory.stamp().to_string(),"target":target(),"textOnly":p.scope==Scope::Text,
        "revision":s.revision,"span":{"edit":s.edit.to_string(),"revision":s.revision,"selected":true,"text":"同词","start":4,"end":6}})
}
fn review(p: &mut Peer, s: &Session, d: &Destination, mut r: Value) -> Result<Value> {
    let result = p.show_transfer(s, &r, d, || true)?;
    assert!(
        result["remaining"]
            .as_u64()
            .is_some_and(|n| n > 0 && n <= 45000)
    );
    r["type"] = json!("peer_confirm");
    r["token"] = result["token"].clone();
    r["turn"] = result["turn"].clone();
    r["proof"] = result["proof"].clone();
    r["reviewed"] = result["text"].clone();
    r["confirmed"] = json!(true);
    r["checkedPrevious"] = json!(false);
    Ok(r)
}
#[test]
fn duplicate_words_and_line_endings_leave_neighbors_out_of_the_only_command() -> Result<()> {
    fixture(|p, s, d| {
        let r = review(p, s, d, request(p, s))?;
        assert!(!r.to_string().contains("中间"));
        assert_eq!(r["proof"]["bytes"], 6);
        assert_eq!(r["proof"]["span"]["start"], 4);
        let (turn, cmd) = p.redeem_transfer(s, &r, d, || true)?;
        assert_eq!(
            cmd,
            Command::Draft {
                text: "同词".into()
            }
        );
        assert!(p.redeem_transfer(s, &r, d, || true).is_err());
        assert!(p.finish_transfer(turn, Ok(Receipt::Stored)));
        assert_eq!(p.transfer_status()["phase"], "inbox");
        let mut r = request(p, s);
        r["span"]["start"] = json!(4);
        r["span"]["end"] = json!(10);
        r["span"]["text"] = json!("同词\n中间\n");
        let r = review(p, s, d, r)?;
        let (turn, cmd) = p.redeem_transfer(s, &r, d, || true)?;
        assert_eq!(
            cmd,
            Command::Draft {
                text: "同词\r\n中间\r".into()
            }
        );
        assert!(p.finish_transfer(turn, Err(link::DECLINED)));
        assert_eq!(p.transfer_status()["phase"], "refused");
        assert_eq!(s.scratch, "同词🌱同词\r\n中间\r保留");
        Ok(())
    })
}
#[test]
fn stale_focus_config_same_content_device_or_permission_never_convert_a_preview_into_a_send()
-> Result<()> {
    for fault in 0..21 {
        fixture(|p, s, d| {
            let mut r = review(p, s, d, request(p, s))?;
            let original = r.clone();
            match fault {
                0 => {
                    r["span"]["start"] = json!(0);
                    r["span"]["end"] = json!(2);
                }
                1 => r["span"]["selected"] = json!(false),
                2 => r["control"] = json!("another"),
                3 => r["reviewed"] = json!("变更"),
                4 => r["editorView"] = json!("0"),
                5 => r["textOnly"] = json!(false),
                6 => r["confirmed"] = json!(false),
                7 => p.scope = Scope::Reviewed,
                8 => d.grants.text = false,
                9 => {
                    s.inventory.changes.announce();
                }
                10 => p.pending.as_mut().ok_or(CHANGED)?.expires = Instant::now(),
                11 => {
                    let txt = s.scratch.clone();
                    s.replace_draft("X".into(), false)?;
                    s.replace_draft(txt, false)?;
                }
                12 => {
                    s.store.save(s.revision, &s.preferences)?;
                }
                13 => p
                    .cancel
                    .incoming(&json!({"type":"peer_decline","token":r["token"]})),
                14 => {
                    d.peer["print"] = json!("11".repeat(32));
                    r["target"] = d.peer.clone();
                }
                15 => {
                    let g = Switch::window(TTL);
                    p.cancel.bind(p.entered, &g, false);
                    p.gate = Some(g);
                }
                16 => r["proof"]["bytes"] = json!(1),
                17 => s.locked = true,
                18 => s.sensitive = true,
                19 => p.cancel.incoming(&json!({"type":"draft"})),
                _ => {}
            }
            let signal = p.cancel.clone();
            assert!(
                p.redeem_transfer(s, &r, d, || {
                    if fault == 20 {
                        signal.revoke();
                    }
                    true
                })
                .is_err(),
                "{fault}"
            );
            assert!(p.redeem_transfer(s, &original, d, || true).is_err());
            assert!(p.transfer_status().is_null());
            Ok(())
        })?;
    }
    Ok(())
}
#[test]
fn whole_and_selection_are_distinct_even_when_they_hold_the_same_text() -> Result<()> {
    fixture(|p, s, d| {
        s.replace_draft("同词".into(), false)?;
        let mut body = request(p, s);
        body["span"]["start"] = json!(0);
        body["span"]["end"] = json!(2);
        let mut r = review(p, s, d, body.clone())?;
        r["span"]["selected"] = json!(false);
        assert!(p.redeem_transfer(s, &r, d, || true).is_err());
        body["span"]["selected"] = json!(false);
        let valid = review(p, s, d, body)?;
        assert!(p.redeem_transfer(s, &valid, d, || true).is_ok());
        Ok(())
    })
}

#[test]
fn stopping_an_unknown_transfer_does_not_turn_a_late_receipt_into_a_new_success() -> Result<()> {
    fixture(|p, s, d| {
        let old = review(p, s, d, request(p, s))?;
        let fresh = review(p, s, d, request(p, s))?;
        let stale = json!({"type":"peer_decline","token":old["token"]});
        p.cancel.incoming(&stale);
        p.decline_draft(&stale);
        let (first, _) = p.redeem_transfer(s, &fresh, d, || true)?;
        assert_eq!(p.transfer_status()["phase"], "waiting");
        p.same_receiving_route = true;
        assert_eq!(p.transfer_status()["here"], true);
        p.stop(false);
        p.stop(false);
        assert_eq!(p.transfer_status()["phase"], "unknown");
        assert_eq!(p.transfer_status()["here"], false);
        assert!(!p.finish_transfer(first, Ok(Receipt::Stored)));
        p.begin(s, Ipv4Addr::LOCALHOST, None, WINDOW, false);
        p.control = "another".into();
        p.scope = Scope::Text;
        let mut r = review(p, s, d, request(p, s))?;
        assert_eq!(r["proof"]["previous"]["phase"], "unknown");
        assert!(p.redeem_transfer(s, &r, d, || true).is_err());
        r["checkedPrevious"] = json!(true);
        assert!(p.redeem_transfer(s, &r, d, || true).is_err());
        let mut next = review(p, s, d, request(p, s))?;
        next["checkedPrevious"] = json!(true);
        let (second, _) = p.redeem_transfer(s, &next, d, || true)?;
        assert_ne!(first, second);
        assert!(!p.finish_transfer(first, Ok(Receipt::Stored)));
        assert!(p.finish_transfer(second, Err("late")));
        assert_eq!(p.transfer_status()["phase"], "unknown");
        for name in ["同词", "合成设备", "192.0.2.10"] {
            assert!(!p.transfer_status().to_string().contains(name));
        }
        Ok(())
    })
}
#[test]
fn cap_is_in_bytes_and_applies_to_the_actual_range_only() -> Result<()> {
    fixture(|p, s, d| {
        let part = "🪶".repeat(4096);
        s.replace_draft(format!("x{part}y"), false)?;
        let mut r = request(p, s);
        r["span"]["start"] = json!(1);
        r["span"]["end"] = json!(8193);
        r["span"]["text"] = json!(part);
        let preview = review(p, s, d, r.clone())?;
        assert_eq!(preview["proof"]["bytes"], 16384);
        r["span"]["end"] = json!(8194);
        r["span"]["text"] = json!(format!("{part}y"));
        assert_eq!(p.show_transfer(s, &r, d, || true), Err(TOO_LONG));
        r["span"]["end"] = json!(8192);
        assert!(p.show_transfer(s, &r, d, || true).is_err());
        Ok(())
    })
}
