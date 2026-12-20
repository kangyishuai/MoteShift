use super::*;
use moteshift::{storage::Store, tasks::Entry};
use moteshift_core::agent::{Evidence, Intent};

fn entry(reference: &str, state: &str) -> Entry {
    Entry {
        provider: "claude".into(),
        instance: "local".into(),
        title: "本机私有标题".into(),
        reference: reference.into(),
        state: state.into(),
        project: "本机私有项目".into(),
    }
}

fn fixture(run: impl FnOnce(&mut Session) -> Result<()>) -> Result<()> {
    let dir = std::env::temp_dir().join(format!("mote-roster-{}", token()?));
    let mut s = Session::new(Store::open(&dir)?, true)?;
    s.monitored = true;
    s.scratch = "本机私有草稿".into();
    for (reference, state) in [
        ("first-same-end", "question"),
        ("second-same-end", "approval"),
        ("third-same-end", "running"),
    ] {
        s.store.bind_task(entry(reference, state), 1)?;
    }
    let result = run(&mut s);
    assert_eq!(s.scratch, "本机私有草稿");
    drop(s);
    std::fs::remove_dir_all(&dir).map_err(|_| "fixture")?;
    result
}
fn scope(s: &Session, phase: Phase) -> Result<Roster> {
    Ok(Roster {
        id: token()?,
        view: s.view,
        phase,
        until: Instant::now() + PICK,
        route: Route {
            local: Ipv4Addr::LOCALHOST,
            remote: Ipv4Addr::LOCALHOST,
            name: "Test".into(),
            fingerprint: "test".into(),
        },
    })
}
fn choose(s: &Session, mark: bool) -> Result<Plan> {
    let catalog = Catalog::new(s)?;
    let records = catalog.local();
    let items: Vec<_> = ["second-same-end", "first-same-end"]
        .iter()
        .enumerate()
        .map(|(i, key)| {
            let row = records
                .iter()
                .find(|v| v["reference"] == *key)
                .ok_or(CHANGED)?;
            Ok(json!({"key":row["key"],"label":format!("演示 {}",i+1),"project":"样例"}))
        })
        .collect::<Result<_>>()?;
    catalog.choose(&json!({"items":items,"mark":mark}))
}

#[test]
fn only_reviewed_aliases_cross_the_boundary_and_a_mark_keeps_the_exact_original() -> Result<()> {
    fixture(|s| {
        let initial = s.store.journal()?;
        let plan = choose(s, true)?;
        let wanted = plan.summary.clone();
        let mut r = scope(s, Phase::Offering(plan))?;
        let gate = Switch::window(PICK);
        let (reply, rx) = mpsc::sync_channel(1);
        r.handle(s, &gate, Notice::Fetch(gate.expires(), reply))?;
        let wire = rx.try_recv().map_err(|_| CHANGED)?;
        assert!(wire == wanted);
        let json = serde_json::to_value(wire).map_err(|_| CHANGED)?;
        let keys = json["rows"][0].as_object().ok_or(CHANGED)?;
        assert_eq!(keys.len(), 5);
        for k in ["label", "project", "provider", "state", "minutes"] {
            assert!(keys.contains_key(k));
        }
        assert_eq!(json["rows"][0]["state"], "approval");
        let task = s
            .store
            .tasks()?
            .into_iter()
            .find(|t| t.entry.state == "running")
            .ok_or(CHANGED)?;
        s.store.mark_task(&task.id, 1, "approval", 1)?;
        for view in [json, r.state()] {
            let text = view.to_string();
            for forbidden in [
                "本机私有",
                "same-end",
                "receipt",
                "pending",
                "reference",
                "revision",
                "since",
            ] {
                assert!(!text.contains(forbidden));
            }
        }
        let (reply, rx) = mpsc::sync_channel(1);
        r.handle(s, &gate, Notice::Mark(gate.expires(), 0, reply))?;
        rx.try_recv().map_err(|_| CHANGED)?;
        r.handle(s, &gate, Notice::End(Err(CHANGED)))?;
        if let Phase::Noted(reg, row) = &r.phase {
            assert_eq!(&row.label, "演示 1");
            let key = reg.local_key();
            assert_eq!(
                s.store
                    .task(key["id"].as_str().ok_or(CHANGED)?, 1)?
                    .entry
                    .reference,
                "second-same-end"
            );
        } else {
            return Err(CHANGED);
        }
        let (reply, rx) = mpsc::sync_channel(1);
        assert!(
            r.handle(s, &gate, Notice::Mark(gate.expires(), 1, reply))
                .is_err()
        );
        assert!(rx.try_recv().is_err());
        assert_eq!(s.store.journal()?, initial);
        Ok(())
    })
}

#[test]
fn late_conflicting_receipt_replacement_or_registration_change_prevents_release_and_mark()
-> Result<()> {
    for action in ["remark", "replace", "freeze", "receipt", "next"] {
        for shared in [false, true] {
            fixture(|s| {
                let t = s
                    .store
                    .tasks()?
                    .into_iter()
                    .find(|t| t.entry.reference == "first-same-end")
                    .ok_or(CHANGED)?;
                let target = t.target()?;
                let reserve = |s: &mut Session| {
                    s.store
                        .reserve(target, true, Intent::Queue, &[Intent::Queue])
                };
                let before = if matches!(action, "receipt" | "next") {
                    Some(reserve(s)?)
                } else {
                    None
                };
                let plan = choose(s, true)?;
                if before.is_some() {
                    assert_eq!(plan.summary.rows[1].state, "review");
                    assert!(plan.summary.rows[1].minutes.is_none());
                }
                let mut r = scope(
                    s,
                    if shared {
                        Phase::Shared(plan)
                    } else {
                        Phase::Offering(plan)
                    },
                )?;
                match action {
                    "remark" => s.store.mark_task(&t.id, 1, "question", 123)?,
                    "replace" => {
                        s.store.unbind_task(&t.id, 1)?;
                        s.store.bind_task(entry("first-same-end", "question"), 1)?;
                    }
                    "freeze" => {
                        reserve(s)?;
                    }
                    "receipt" => {
                        s.store
                            .reconcile(before.ok_or(CHANGED)?, Evidence::Queued)?;
                    }
                    "next" => {
                        s.store
                            .reconcile(before.ok_or(CHANGED)?, Evidence::Terminal)?;
                        reserve(s)?;
                    }
                    _ => return Err(CHANGED),
                }
                let snapshot = s.store.journal()?;
                let gate = Switch::window(PICK);
                let (reply, _) = mpsc::sync_channel(1);
                let (ack, observed) = mpsc::sync_channel(1);
                let n = if shared {
                    Notice::Mark(gate.expires(), 1, ack)
                } else {
                    Notice::Fetch(gate.expires(), reply)
                };
                assert!(r.handle(s, &gate, n).is_err() && observed.try_recv().is_err());
                assert_eq!(snapshot, s.store.journal()?);
                Ok(())
            })?;
        }
    }
    Ok(())
}

#[test]
fn approval_is_local_single_use_with_exact_echo_and_wrong_picker_is_rejected() -> Result<()> {
    fixture(|s| {
        let first = Catalog::new(s)?;
        let code = first.local()[0]["key"].clone();
        let old = json!({"items":[{"key":code,"label":"项目","project":""}],"mark":true});
        assert!(Catalog::new(s)?.choose(&old).is_err());
        let mut duplicate = old.clone();
        duplicate["items"] = json!([old["items"][0], old["items"][0]]);
        assert!(first.choose(&duplicate).is_err());
        let p = choose(s, false)?;
        let mut r = scope(s, Phase::Done)?;
        let approval = r.approve(Some(p))?;
        assert_eq!(approval["summary"]["mark"], false);
        assert!(!approval.to_string().contains("本机私有"));
        assert_eq!(approval["route"]["fingerprint"], "test");
        assert!(!r.state().to_string().contains("样例"));
        let valid = json!({"id":r.id,"approval":approval,"confirmed":true});
        assert!(r.consume_review(s, &valid)?.is_some());
        assert!(r.consume_review(s, &valid).is_err());
        for change in ["route", "mark", "item", "grant", "late", "id", "unchecked"] {
            let mut trial = scope(s, Phase::Done)?;
            let frozen = trial.approve(Some(choose(s, false)?))?;
            let mut ask = json!({"id":trial.id,"approval":frozen,"confirmed":true});
            match change {
                "route" => ask["approval"]["route"]["name"] = json!("替换"),
                "mark" => ask["approval"]["summary"]["mark"] = json!(true),
                "item" => ask["approval"]["summary"]["rows"][0]["label"] = json!("其他"),
                "grant" => ask["approval"]["grant"] = approval["grant"].clone(),
                "late" => trial.until = Instant::now(),
                "id" => ask["id"] = approval["id"].clone(),
                "unchecked" => ask["confirmed"] = json!(false),
                _ => return Err(CHANGED),
            }
            assert!(trial.consume_review(s, &ask).is_err());
        }
        let mut gate = Peer::default();
        gate.roster = Some(r);
        assert!(
            gate.roster_action(
                "peer_roster_mark",
                s,
                &json!({"id":"wrong"}),
                Arc::new(|_| {})
            )
            .is_err()
        );
        assert!(gate.roster.is_some());
        gate.stop(false);
        assert!(gate.roster.is_none() && gate.state()["roster"].is_null());
        Ok(())
    })
}

#[test]
fn cancellation_or_expired_handoff_has_no_effect() -> Result<()> {
    fixture(|s| {
        for event in [
            "deadline",
            "device",
            "off",
            "no-permission",
            "wrong-position",
            "stale-window",
            "locked",
            "no-monitor",
        ] {
            for mark in [false, true] {
                if !mark && matches!(event, "no-permission" | "wrong-position") {
                    continue;
                }
                let plan = choose(s, event != "no-permission")?;
                let g = Switch::window(PICK);
                let mut p = Peer::default();
                let mut owner = scope(
                    s,
                    if mark {
                        Phase::Shared(plan)
                    } else {
                        Phase::Offering(plan)
                    },
                )?;
                p.gate = Some(g.clone());
                let limit = if event == "deadline" {
                    Instant::now()
                } else {
                    g.expires()
                };
                match event {
                    "device" => {
                        p.cancel.bind(p.cancel.epoch(), &g, true);
                        p.cancel.revoke();
                    }
                    "off" => g.stop(),
                    "stale-window" => owner.view += 1,
                    "locked" => s.locked = true,
                    "no-monitor" => s.monitored = false,
                    _ => {}
                }
                p.roster = Some(owner);
                let (reply, seen) = mpsc::sync_channel(1);
                let (ack, noted) = mpsc::sync_channel(1);
                let op = if mark {
                    Notice::Mark(limit, if event == "wrong-position" { 7 } else { 1 }, ack)
                } else {
                    Notice::Fetch(limit, reply)
                };
                p.roster_notice(s, &g, op);
                assert!(seen.try_recv().is_err() && noted.try_recv().is_err());
                assert!(p.roster.is_none());
                s.locked = false;
                s.monitored = true;
            }
        }
        Ok(())
    })
}

#[test]
fn a_stopped_mark_survives_repeated_cleanup_and_late_success_without_retry() -> Result<()> {
    fixture(|s| {
        for reason in [
            "peer_stop",
            "save",
            "rollback",
            "import_apply",
            "task_mark",
            "private",
            "lock",
        ] {
            let mut p = Peer::default();
            let g = p.begin(s, Ipv4Addr::LOCALHOST, None, READ, true);
            let owner = scope(s, Phase::Marking)?;
            let id = owner.id.clone();
            p.last_roster = Some(id.clone());
            p.roster = Some(owner);
            p.mark = MarkPermit::view(1, true);
            assert!(p.mark.request(0, |_| true));
            let duplicate = p.roster_action(
                "peer_roster_mark",
                s,
                &json!({"id":id}),
                Arc::new(|_| panic!("replayed")),
            );
            assert_eq!(duplicate, Err(BUSY));
            assert!(p.roster.as_ref().is_some_and(Roster::marking));
            let stale = p.entered;
            p.cancel.incoming(&json!({"type":reason}));
            assert!(g.check().is_err());
            p.handle(
                s,
                &json!({"type":"peer_stop"}),
                Arc::new(|_| panic!("resent")),
                false,
            )?;
            assert_eq!(p.state()["status"], UNCERTAIN);
            assert_eq!(p.state()["endedRoster"], id);
            assert!(
                p.event(s, Envelope(g, Event::Roster(Notice::End(Ok(())))))
                    .is_none()
            );
            p.stop(true);
            assert_eq!(p.state()["status"], UNCERTAIN);
            assert_eq!(p.state()["endedRoster"], id);
            let late = Switch::window(PICK);
            p.cancel.bind(stale, &late, true);
            assert!(late.check().is_err());
        }
        Ok(())
    })
}

#[test]
fn acknowledged_mark_ends_the_connection_and_cannot_be_replayed() -> Result<()> {
    fixture(|s| {
        let mut p = Peer::default();
        let g = p.begin(s, Ipv4Addr::LOCALHOST, None, READ, true);
        p.roster = Some(scope(s, Phase::Marking)?);
        p.mark = MarkPermit::view(1, true);
        assert!(p.mark.request(0, |_| true));
        p.roster_notice(s, &g, Notice::End(Ok(())));
        assert!(!p.mark.unconfirmed() && p.roster.is_none() && g.check().is_err());
        assert!(p.status.contains("已收到标注"));
        let old = p.status;
        assert!(
            p.event(s, Envelope(g, Event::Roster(Notice::End(Err(CHANGED)))))
                .is_none()
        );
        assert_eq!(p.status, old);
        Ok(())
    })
}
