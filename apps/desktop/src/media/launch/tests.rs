use super::super::tests::fixture;
use super::*;
use moteshift::config::Term;

fn action(m: &Media, s: &Session) -> Value {
    json!({"type":"voice_start","revision":s.revision,"service":"local-asr",
        "destination":m.state()["destination"]["tag"], "confirmed":true,"terms":false})
}
fn reserve(m: &mut Media, s: &Session, mut take: Value) -> Result<Value> {
    let args = json!({"take":take,"wordToken":take["wordReview"]["token"]});
    let offer = m.reserve_voice(s, &args)?;
    assert_eq!(offer["take"], take_key(&take));
    assert!(m.reserve_voice(s, &args).is_err());
    take["launch"] = offer["token"].clone();
    Ok(take)
}
fn drop_request(r: &Value) -> Value {
    json!({"type":"voice_offer_drop","token":r["launch"]})
}
fn start(m: &mut Media, s: &Session, r: &Value) -> Result<Value> {
    m.stage_take(s, r)?;
    assert!(m.begin_launch(s, r).is_err());
    m.launch_receipt(s)
}

#[test]
fn deadline_crossed_during_final_receipt_keeps_cancellation_addressable() -> Result<()> {
    for at_deadline in [false, true] {
        fixture(|m, s| {
            let r = reserve(m, s, action(m, s))?;
            let cancel = drop_request(&r);
            let other = m.gate.arm(m.entered, "other", "unrelated");
            let view = start(m, s, &r)?;
            let token = m.slots[0].token.clone();
            let expires = m.launch_deadline().ok_or(STALE)?;
            let checked = if at_deadline {
                expires
            } else {
                expires - Duration::from_millis(1)
            };
            let ack = m.finalize_handoff(s, &view["handoff"], || checked);
            assert_eq!(ack.is_ok(), !at_deadline);
            assert_eq!(token.stopped(), at_deadline);
            // Model the interval before the dispatcher's usual fallback
            // cleanup. An unsuccessful transfer must not detach the stop.
            m.gate.incoming(&cancel);
            assert_eq!(
                token.stopped(),
                at_deadline,
                "temporary stop lost before acceptance"
            );
            assert!(!other.stopped());
            assert_eq!(m.drop_launch(s, &cancel), at_deadline);
            assert!(!m.drop_launch(s, &cancel));
            if !at_deadline {
                m.gate
                    .incoming(&json!({"type":"voice_cancel","job":view["job"]}));
                assert!(token.stopped());
            }
            assert!(!other.stopped() && m.workers.is_empty());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn cancel_on_either_side_of_issuing_the_job_expires_only_that_offer() -> Result<()> {
    for phase in [
        "offered",
        "linking",
        "armed",
        "no-ack",
        "accepted",
        "credential",
        "unrelated",
        "focus",
        "late-job",
    ] {
        fixture(|m, s| {
            let r = reserve(m, s, action(m, s))?;
            let cancel = drop_request(&r);
            let other = m.gate.arm(m.entered, "other", "unrelated");
            if phase == "offered" {
                m.gate.incoming(&cancel);
                assert!(m.begin_launch(s, &r).is_err());
            } else if phase == "linking" {
                let a = m.begin_launch(s, &r)?;
                let actual = m.gate.arm(m.entered, "first", "local-asr");
                m.gate.incoming(&cancel);
                assert!(a.link(&m.gate, m.entered, "first", 1, &actual).is_err());
                assert!(actual.stopped());
            } else {
                let started = start(m, s, &r)?;
                let job = &started["job"];
                let token = m.slots[0].token.clone();
                let ack = &started["handoff"];
                assert_eq!(ack["job"], *job);
                assert!(
                    m.handoff_voice(s, &json!({"token":ack["token"],"job":job,"attempt":2}))
                        .is_err()
                );
                assert!(m.begin_launch(s, &r).is_err());
                match phase {
                    "armed" => {
                        m.gate.incoming(&cancel);
                        assert!(token.stopped());
                        m.drop_launch(s, &cancel);
                    }
                    "credential" => m
                        .gate
                        .incoming(&json!({"type":"vault_save","confirmed":true,"id":"local-asr"})),
                    "unrelated" | "accepted" => {
                        m.gate.incoming(
                            &json!({"type":"vault_save","confirmed":true,"id":"unrelated"}),
                        );
                        m.handoff_voice(s, ack)?;
                        m.gate.incoming(&cancel);
                        assert!(!m.drop_launch(s, &cancel));
                        assert!(!token.stopped() && m.capture.is_some());
                        m.gate.incoming(&json!({"type":"voice_cancel","job":job}));
                        assert!(token.stopped());
                        if phase == "accepted" {
                            m.handle(s, &json!({"type":"voice_cancel","job":job}), |_| {})
                                .ok();
                            let next = reserve(m, s, action(m, s))?;
                            let later = start(m, s, &next)?;
                            m.gate.incoming(&cancel);
                            assert!(m.handoff_voice(s, ack).is_err());
                            assert!(!m.drop_launch(s, &cancel));
                            m.handoff_voice(s, &later["handoff"])?;
                            assert!(!m.slots[0].token.stopped());
                        }
                        return Ok(());
                    }
                    "no-ack" => m
                        .launch
                        .as_mut()
                        .ok_or(STALE)?
                        .handoff
                        .restrict(Instant::now()),
                    "focus" => s.view += 1,
                    "late-job" => {
                        m.gate.incoming(&cancel);
                        m.complete(
                            s,
                            Reply {
                                job: job.as_str().ok_or(STALE)?.into(),
                                attempt: 1,
                                answer: Ok(("late".into(), Measurement::default())),
                            },
                        );
                    }
                    _ => return Err(STALE),
                }
                m.expire(s);
                assert!(m.handoff_voice(s, ack).is_err());
                assert!(token.stopped() && m.capture.is_none() && m.slots.is_empty());
            }
            assert!(!other.stopped() && m.launch.is_none() && m.workers.is_empty());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn changed_route_endpoint_or_word_proof_cannot_spend_the_confirmed_offer() -> Result<()> {
    fixture(|m, s| {
        let current = action(m, s);
        assert!(m.offer_voice(s, &json!({"take":current})).is_err());
        for key in [
            "type",
            "job",
            "attempt",
            "destination",
            "service",
            "input",
            "inputName",
            "list",
            "tap",
            "revision",
            "terms",
            "confirmed",
        ] {
            let mut take = reserve(m, s, current.clone())?;
            let original = take.clone();
            take[key] = json!("other");
            assert!(m.begin_launch(s, &take).is_err(), "{key}");
            assert!(m.begin_launch(s, &original).is_err());
        }
        s.preferences.dictionaries.insert(
            "默认".into(),
            vec![Term {
                source: "原词".into(),
                replacement: "保留在本机".into(),
            }],
        );
        s.revision = s.store.save(s.revision, &s.preferences)?;
        for source in [
            "vault_save",
            "vault_remove",
            "unrelated",
            "swap",
            "host",
            "confirmed",
        ] {
            let mut r = action(m, s);
            r["terms"] = json!(true);
            r["wordReview"] =
                m.prepare_words(s, &json!({"project":"默认","indices":[0],"take":r}))?;
            let mut r = reserve(m, s, r)?;
            let token = m.launch.as_ref().ok_or(STALE)?.permit.clone();
            match source {
                "host" => m.changing_key(s, "local-asr", false)?,
                "swap" => r["wordReview"]["token"] = json!("different"),
                "confirmed" | "unrelated" => {
                    m.gate
                        .incoming(&json!({"type":"vault_save","confirmed":true,"id":"another"}));
                    let a = start(m, s, &r)?;
                    assert_eq!(m.slots[0].hints, ["原词"]);
                    if source == "confirmed" {
                        m.handoff_voice(s, &a["handoff"])?;
                        m.gate.incoming(&drop_request(&r));
                        assert!(!m.slots[0].token.stopped());
                        m.capture = None;
                        m.cancel_take(a["job"].as_str().ok_or(STALE)?);
                    } else {
                        m.gate.incoming(&drop_request(&r));
                        m.expire(s);
                    }
                    assert!(m.slots.is_empty());
                    continue;
                }
                _ => m
                    .gate
                    .incoming(&json!({"type":source,"confirmed":true,"id":"local-asr"})),
            }
            assert!(m.begin_launch(s, &r).is_err() && token.stopped());
            assert!(m.audio_target(s, &r).is_err());
        }
        Ok(())
    })
}

#[test]
fn old_ack_and_no_ack_cannot_cancel_a_successor_or_replace_the_previous_text() -> Result<()> {
    fixture(|m, s| {
        let first = m.append(s, selected(s, "asr")?, vec![], String::new())?;
        m.complete(
            s,
            Reply {
                job: first.clone(),
                attempt: 1,
                answer: Ok(("original".into(), Measurement::default())),
            },
        );
        let mut take = action(m, s);
        take["type"] = json!("voice_retake");
        take["job"] = json!(first);
        take["attempt"] = json!(1);
        let r = reserve(m, s, take)?;
        let receipt = start(m, s, &r)?;
        m.launch
            .as_mut()
            .ok_or(STALE)?
            .handoff
            .restrict(Instant::now());
        m.expire(s);
        assert!(m.handoff_voice(s, &receipt["handoff"]).is_err());
        m.complete(
            s,
            Reply {
                job: receipt["job"].as_str().ok_or(STALE)?.into(),
                attempt: 1,
                answer: Ok(("late".into(), Measurement::default())),
            },
        );
        assert_eq!(m.state()["rows"][0]["text"], "original");
        assert!(m.capture.is_none() && m.slots.len() == 1);
        Ok(())
    })
}

#[test]
fn an_unrelated_hid_refresh_preserves_a_plain_computer_take() -> Result<()> {
    for ack in [false, true] {
        fixture(|m, s| {
            s.preferences.microphone = "computer".into();
            s.revision = s.store.save(s.revision, &s.preferences)?;
            let devices =
                m.prepare_inputs(s, &json!({"items":[{"id":"selected","name":"Desk"}]}))?;
            let mut take = action(m, s);
            take["list"] = devices["list"].clone();
            take["input"] = json!("selected");
            take["inputName"] = json!("Desk");
            take["tap"] = json!(true);
            let r = reserve(m, s, take)?;
            let receipt = start(m, s, &r)?;
            assert_eq!(receipt["computer"]["step"], "armed");
            if ack {
                m.handoff_voice(s, &receipt["handoff"])?;
            }
            m.gate.remote_change();
            s.inventory.changes.announce();
            s.inventory.pending();
            m.remote_change(s);
            m.expire(s);
            assert!(m.computer.is_some() && m.capture.is_some());
            m.gate.incoming(&drop_request(&r));
            m.drop_launch(s, &drop_request(&r));
            assert_eq!(m.computer.is_some() && m.capture.is_some(), ack);
            assert_eq!(m.slots.len(), usize::from(ack));
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn retry_handoff_failure_keeps_only_the_still_allowed_original_sample() -> Result<()> {
    for phase in [
        "earlier-error",
        "credential-timeout",
        "expired-at-handoff",
        "late-success",
        "drop",
        "expired",
        "privacy",
        "revoke",
        "forget",
        "new-view",
        "already-done",
        "other-take",
    ] {
        fixture(|m, s| {
            let job = m.append(s, selected(s, "asr")?, vec!["first".into()], String::new())?;
            let mut take = action(m, s);
            take["type"] = json!("voice_retry");
            take["job"] = json!(job);
            take["attempt"] = json!(1);
            let sample = Arc::new(vec![3, 0, 1, 0]);
            let original = Instant::now() - Duration::from_secs(292);
            let slot = &mut m.slots[0];
            slot.unsealed_remote = None;
            slot.failure = Some("previous error");
            slot.sample = Some(sample.clone());
            slot.started = original;
            assert!(m.book.fail(slot.ticket));
            let r = reserve(m, s, take)?;
            let Source::Audio { bytes, hotwords } = m.stage_retry(s, &r)? else {
                return Err(STALE);
            };
            assert!(Arc::ptr_eq(&bytes, &sample) && hotwords.is_empty());
            assert_eq!(
                m.launch.as_ref().and_then(|p| p.deadline_for(&job)),
                Some(original + KEEP)
            );
            let upload = m.slots[0].token.clone();
            let cancel = drop_request(&r);
            let ack = m.launch_receipt(s)?["handoff"].clone();
            assert_eq!(ack["attempt"], 2);
            let late = || Reply {
                job: job.clone(),
                attempt: 2,
                answer: Ok(("late".into(), Measurement::default())),
            };
            match phase {
                "earlier-error" => {
                    m.complete(
                        s,
                        Reply {
                            job: job.clone(),
                            attempt: 2,
                            answer: Err("real cause"),
                        },
                    );
                    m.launch
                        .as_mut()
                        .ok_or(STALE)?
                        .handoff
                        .restrict(Instant::now());
                }
                "credential-timeout" => {
                    m.launch
                        .as_mut()
                        .ok_or(STALE)?
                        .handoff
                        .restrict(Instant::now());
                    assert!(m.workers.is_empty());
                }
                "expired-at-handoff" => {
                    // The sample has only eight seconds left, less than
                    // the normal twelve second offer.
                    let expires = m.launch_deadline().ok_or(STALE)?;
                    m.slots[0].started = Instant::now() - KEEP;
                    assert_eq!(m.finalize_handoff(s, &ack, || expires), Err(STALE));
                    assert!(upload.stopped());
                    assert!(m.drop_launch(s, &cancel));
                }
                "late-success" => {
                    m.gate.incoming(&cancel);
                    m.complete(s, late());
                }
                "drop" => {
                    m.gate.incoming(&cancel);
                    assert!(upload.stopped());
                    m.drop_launch(s, &cancel);
                }
                "expired" => {
                    m.slots[0].started = Instant::now() - KEEP;
                    m.gate.incoming(&cancel);
                }
                "privacy" => s.sensitive = true,
                "revoke" => m.gate.revoke(),
                "forget" => m
                    .gate
                    .incoming(&json!({"type":"vault_remove","id":"local-asr","confirmed":true})),
                "new-view" => s.view += 1,
                "already-done" => {
                    m.complete(s, late());
                    m.gate.incoming(&cancel);
                }
                "other-take" => {
                    let next = m.append(s, selected(s, "asr")?, vec![], String::new())?;
                    m.capture = Some(next.clone());
                    m.gate.incoming(&cancel);
                    m.drop_launch(s, &cancel);
                    assert!(m.capture.as_ref() == Some(&next) && !m.slots[1].token.stopped());
                }
                _ => return Err(STALE),
            }
            m.expire(s);
            assert!(m.handoff_voice(s, &ack).is_err());
            m.complete(s, late());
            let slot = &m.slots[0];
            let keep = matches!(
                phase,
                "earlier-error" | "credential-timeout" | "late-success" | "drop" | "other-take"
            );
            assert!(upload.stopped() && slot.hints.is_empty());
            assert_eq!(slot.sample.is_some(), keep, "{phase}");
            assert_eq!(m.state()["rows"][0]["retry"], keep, "{phase}");
            assert_eq!(
                m.book.preview(slot.ticket),
                if phase == "already-done" {
                    Some("late")
                } else {
                    None
                }
            );
            if keep {
                assert_eq!(slot.started, original);
                assert!(
                    slot.sample
                        .as_ref()
                        .is_some_and(|v| Arc::ptr_eq(v, &sample))
                );
                if phase == "earlier-error" {
                    assert_eq!(slot.failure, Some("real cause"));
                }
                assert!(m.stage_retry(s, &r).is_err());
                let mut next = r.clone();
                next["attempt"] = json!(2);
                let fresh = reserve(m, s, next)?;
                let Source::Audio { hotwords, .. } = m.stage_retry(s, &fresh)? else {
                    return Err(STALE);
                };
                assert!(hotwords.is_empty());
                let next_ack = m.launch_receipt(s)?["handoff"].clone();
                assert_eq!(next_ack["attempt"], 3);
                m.gate.incoming(&cancel);
                assert!(!m.drop_launch(s, &cancel));
                m.handoff_voice(s, &next_ack)?;
                m.complete(s, late());
                assert!(m.book.preview(m.slots[0].ticket).is_none() && !m.slots[0].token.stopped());
            }
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn only_matching_pending_alias_can_attempt_a_local_handoff() {
    for failure in ["detached", "stopped", "refused", "missing"] {
        let gate = Gate::default();
        let old = gate.arm_review(0, "offer", "@launch", "local");
        let actual = gate.arm_take(0, "job", "local", 1);
        let alias = gate.link_take(0, &old, &actual);
        drop(old);
        let check = || panic!("stale offer cannot call accept");
        let drop_offer = json!({"type":"voice_offer_drop","token":"offer"});
        match failure {
            "detached" => {
                assert!(gate.acknowledge(&alias, || true));
                assert!(!gate.acknowledge(&alias, check));
                gate.incoming(&drop_offer);
                assert!(!actual.stopped());
            }
            "stopped" => {
                gate.incoming(&drop_offer);
                assert!(!gate.acknowledge(&alias, check));
                assert!(actual.stopped());
            }
            "refused" => {
                assert!(!gate.acknowledge(&alias, || false));
                assert!(actual.stopped());
                assert!(!gate.acknowledge(&alias, check));
            }
            "missing" => {
                assert!(!Gate::default().acknowledge(&alias, check));
                assert!(!actual.stopped());
                gate.incoming(&drop_offer);
                assert!(actual.stopped());
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn simultaneous_offer_drop_cannot_leave_an_unowned_live_attempt() {
    // Exercise actual contention as well as the order enumeration below.
    // Both orders are legal. No timeout or scheduler preference decides success.
    for timely in [true, false] {
        for _ in 0..16 {
            let gate = Gate::default();
            let old = gate.arm_review(0, "offer", "@launch", "local");
            let worker = gate.arm_take(0, "job", "local", 1);
            let alias = gate.link_take(0, &old, &worker);
            drop(old);
            let mut pending = Handoff::offer(Instant::now());
            let deadline = pending.deadline();
            let early = deadline - Duration::from_millis(1);
            assert!(pending.bind("job", 1, early));
            let checked = if timely { early } else { deadline };
            let ready = std::sync::Barrier::new(2);
            let stop = json!({"type":"voice_offer_drop","token":"offer"});
            let accepted = std::thread::scope(|threads| {
                threads.spawn(|| {
                    ready.wait();
                    gate.incoming(&stop);
                });
                ready.wait();
                gate.acknowledge(&alias, || pending.accept("job", 1, checked))
            });
            assert!(!accepted || timely);
            assert_eq!(worker.stopped(), !accepted);
            assert_eq!(
                pending.cancel(),
                (!accepted).then(|| ("job".to_string(), 1))
            );
            assert!(pending.cancel().is_none());
        }
    }
}

#[test]
fn all_five_step_alias_orders_keep_the_cancel_boundary() {
    // The reference tracks the offer, the live job, and the irreversible
    // stop bit separately. Enumerate duplicate, stale and reordered events.
    for mut code in 0..8_u32.pow(5) {
        let g = Gate::default();
        let mut alias = Some(g.arm_review(0, "ticket", "@launch", "asr"));
        let mut job = None;
        let mut issued = false;
        let mut detached = false;
        let mut stopped = false;
        for _ in 0..5 {
            let step = code % 8;
            code /= 8;
            match step {
                0 if !issued => {
                    let token = g.arm_take(0, "job", "asr", 1);
                    alias = alias.map(|p| g.link_take(0, &p, &token));
                    job = Some(token);
                    issued = true;
                }
                1 => {
                    g.incoming(&json!({"type":"voice_offer_drop","token":"ticket"}));
                    stopped |= !detached;
                }
                2 | 7 if issued && !detached => {
                    let timely = step == 2;
                    let mut checked = false;
                    let accepted = alias.as_ref().is_some_and(|p| {
                        g.acknowledge(p, || {
                            checked = true;
                            timely
                        })
                    });
                    assert_eq!(checked, !stopped);
                    assert_eq!(accepted, !stopped && timely);
                    stopped |= !timely;
                    if accepted {
                        alias = None;
                        detached = true;
                    }
                }
                3 => g.incoming(&json!({"type":"voice_offer_drop","token":"earlier"})),
                4 => {
                    g.incoming(&json!({"type":"vault_save","confirmed":true,"id":"asr"}));
                    stopped |= !detached;
                }
                5 => {
                    g.incoming(&json!({"type":"voice_cancel","job":"job"}));
                    stopped |= issued;
                }
                6 => {
                    g.revoke();
                    stopped = true;
                }
                _ => {}
            }
            if let Some(token) = &job {
                assert_eq!(token.stopped(), stopped);
            }
            if let Some(p) = &alias {
                assert_eq!(p.stopped(), stopped);
            }
        }
    }
}
