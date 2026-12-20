use super::super::tests::fixture;
use super::*;

fn finish(m: &mut Media, s: &Session, body: &str) -> Result<String> {
    let id = m.append(s, selected(s, "asr")?, vec![], String::new())?;
    let slot = m.slots.last_mut().ok_or(STALE)?;
    slot.seal_input(s)?;
    m.workers.insert((id.clone(), 1), slot.token.clone());
    m.complete(
        s,
        Reply {
            job: id.clone(),
            attempt: 1,
            answer: Ok((body.into(), Measurement::default())),
        },
    );
    Ok(id)
}
fn adopt(m: &mut Media, s: &mut Session, job: &str) -> Result<()> {
    m.handle(
        s,
        &json!({"type":"voice_adopt","job":job,"before":s.scratch}),
        |_| panic!("service"),
    )?;
    Ok(())
}
fn prepare(m: &mut Media, s: &Session) -> Result<Value> {
    let start = json!({"type":"segments_review","review":true,"inventory":s.inventory.stamp().to_string(),"list":m.list_stamp(s)});
    let mut result = m.review_cleanup(s, &start)?;
    assert!(!result.to_string().contains("样本"));
    result["type"] = json!("segments_apply");
    result["inventory"] = start["inventory"].clone();
    result["confirmed"] = json!(true);
    Ok(result)
}

#[test]
fn sixteen_adoptions_free_all_positions_without_changing_undo_or_saved_service() -> Result<()> {
    fixture(|m, s| {
        let service = selected(s, "asr")?;
        s.store
            .remember_recognizer(s.revision, None, Some(&service))?;
        let mut rows = Vec::new();
        for n in 0..MAX_SLOTS {
            let id = finish(m, s, &format!("样本{n}"))?;
            adopt(m, s, &id)?;
            rows.push(id);
        }
        let before = s.snapshot()?;
        let items = m.state();
        assert_eq!(items["capacity"]["remaining"], 0);
        assert!(
            items["rows"]
                .as_array()
                .is_some_and(|r| r.len() == 16 && r.iter().all(|v| v["rememberable"] == true))
        );
        assert_eq!(
            m.append(s, service.clone(), vec![], String::new()),
            Err(FULL)
        );
        let r = prepare(m, s)?;
        assert_eq!(r["jobs"], json!(rows));
        let reply = m.apply_cleanup(s, &r, || true)?;
        assert_eq!(reply["removed"], r["jobs"]);
        assert_eq!(reply["state"]["capacity"]["remaining"], 16);
        assert!(m.apply_cleanup(s, &r, || true).is_err());
        assert_eq!(s.snapshot()?, before);
        assert!(s.store.recognizer_point(s.revision)?.is_some());
        let next = finish(m, s, "第十七段")?;
        assert!(!rows.contains(&next));
        assert_eq!(m.state()["rows"][0]["text"], "第十七段");
        for job in rows {
            m.complete(
                s,
                Reply {
                    job,
                    attempt: 1,
                    answer: Ok(("旧回复".into(), Measurement::default())),
                },
            );
        }
        assert_eq!(m.state()["rows"][0]["text"], "第十七段");
        let undo = json!({"type":"undo_draft","edit":s.edit.to_string(),"before":s.scratch});
        s.handle(&undo)?;
        assert!(s.scratch.ends_with("样本14"));
        Ok(())
    })
}
#[test]
fn mixed_batch_retry_and_active_worker_keep_their_identity_position_and_sample() -> Result<()> {
    fixture(|m, s| {
        let first = finish(m, s, "样本")?;
        adopt(m, s, &first)?;
        m.group = Some("current".into());
        let a = finish(m, s, "另一批甲")?;
        let failed = m.append(s, selected(s, "asr")?, vec![], String::new())?;
        let sample = Arc::new(vec![0, 1, 2, 3]);
        m.slots[2].sample = Some(sample.clone());
        m.complete(
            s,
            Reply {
                job: failed.clone(),
                attempt: 1,
                answer: Err("合成失败"),
            },
        );
        let z = m.append(s, selected(s, "asr")?, vec![], String::new())?;
        let token = m.slots[3].token.clone();
        m.workers.insert((z.clone(), 1), token.clone());
        let addresses = m.slots[1..].iter().map(|v| v.ticket).collect::<Vec<_>>();
        let r = prepare(m, s)?;
        let reply = m.apply_cleanup(s, &r, || true)?;
        assert_eq!(reply["removed"], json!([first]));
        assert!(m.slots.iter().map(|v| v.ticket).eq(addresses));
        assert_eq!(m.group.as_deref(), Some("current"));
        assert!(
            m.slots[1]
                .sample
                .as_ref()
                .is_some_and(|data| Arc::ptr_eq(data, &sample))
        );
        assert!(reply["state"]["rows"][1]["retry"] == true && !token.stopped());
        m.complete(
            s,
            Reply {
                job: z.clone(),
                attempt: 1,
                answer: Ok(("另一批乙".into(), Measurement::default())),
            },
        );
        m.close_group();
        let missing = json!({"confirmed":true,"group":"current","jobs":[a,failed,z],
            "words":["另一批甲","另一批乙"],"before":s.scratch,"edit":s.edit.to_string()});
        assert!(m.group_change(s, &missing, true).is_err());
        assert_eq!(s.scratch, "样本");
        Ok(())
    })
}

#[test]
fn consumed_groups_and_individual_adoptions_after_a_split_never_reopen_a_batch() -> Result<()> {
    for split in [true, false] {
        fixture(|m, s| {
            m.group = Some("set".into());
            let a = finish(m, s, "先")?;
            let b = finish(m, s, "后")?;
            let batch = m.slots[0].ticket.batch();
            m.close_group();
            let take = json!({"group":"set","confirmed":true,"jobs":[a,b],"words":["先","后"],
                "before":s.scratch,"edit":s.edit.to_string()});
            m.group_change(s, &take, !split)?;
            if split {
                adopt(m, s, &a)?;
            }
            let r = prepare(m, s)?;
            m.apply_cleanup(s, &r, || true)?;
            if split {
                assert_eq!(m.slots.len(), 1);
                assert_eq!(m.slots[0].job, b);
                assert_eq!(m.book.preview(m.slots[0].ticket), Some("后"));
                adopt(m, s, &b)?;
                let r = prepare(m, s)?;
                m.apply_cleanup(s, &r, || true)?;
            }
            assert!(m.slots.is_empty() && !m.book.contains(batch));
            assert_eq!(s.scratch, "先\n后");
            assert!(m.group_change(s, &take, true).is_err());
            Ok(())
        })?;
    }
    Ok(())
}

#[test]
fn revision_expiry_cancel_and_newer_rows_retire_only_the_reviewed_set() -> Result<()> {
    for case in 0..18 {
        fixture(|m, s| {
            let first = finish(m, s, "样本 A")?;
            adopt(m, s, &first)?;
            let other = finish(m, s, "样本 B")?;
            let mut r = prepare(m, s)?;
            let original = r.clone();
            let generation = s.inventory.changes.clone();
            let gate = m.gate.clone();
            match case {
                0 => r["confirmed"] = json!(false),
                1 => r["jobs"] = json!([other]),
                2 => r["list"]["rows"][1]["adopted"] = json!(true),
                3 => r["jobs"] = json!([first, first]),
                4 => m.cleanup.as_mut().ok_or(STALE)?.until = Instant::now(),
                5 => s.locked = true,
                6 => s.sensitive = true,
                7 => s.end_view(),
                8 => s.replace_draft(s.scratch.clone(), true)?,
                9 => {
                    s.store.save(s.revision, &s.preferences)?;
                }
                10 => {
                    finish(m, s, "新样本")?;
                }
                11 => adopt(m, s, &other)?,
                12 => m.capture = Some(other.clone()),
                13 => m
                    .gate
                    .incoming(&json!({"type":"voice_discard","job":other})),
                14 => m
                    .gate
                    .incoming(&json!({"type":"segments_drop","token":r["token"]})),
                _ => {}
            }
            let before = m.slots.iter().map(|v| v.ticket).collect::<Vec<_>>();
            assert!(
                m.apply_cleanup(s, &r, || {
                    if case == 15 {
                        generation.announce();
                    }
                    if case == 16 {
                        gate.revoke();
                    }
                    case != 17
                })
                .is_err(),
                "{case}"
            );
            assert!(m.apply_cleanup(s, &original, || true).is_err());
            assert!(m.slots.iter().map(|v| v.ticket).eq(before));
            assert_eq!(m.book.preview(m.slots[0].ticket), Some("样本 A"));
            Ok(())
        })?;
    }
    Ok(())
}
#[test]
fn all_subsets_preserve_the_order_and_versions_of_every_pending_entry() -> Result<()> {
    fixture(|m, s| {
        for mask in 0u16..256 {
            let mut original = Vec::new();
            for n in 0..8 {
                let id = finish(m, s, "样本")?;
                if mask & (1 << n) != 0 {
                    adopt(m, s, &id)?;
                } else {
                    original.push((id, m.slots[n].ticket));
                }
            }
            let before = s.draft_snapshot();
            if mask == 0 {
                assert!(prepare(m, s).is_err());
            } else {
                let stale = prepare(m, s)?;
                let current = prepare(m, s)?;
                m.drop_cleanup(&stale);
                assert!(m.apply_cleanup(s, &stale, || true).is_err());
                m.apply_cleanup(s, &current, || true)?;
            }
            assert_eq!(s.draft_snapshot(), before);
            assert!(
                m.slots
                    .iter()
                    .map(|v| (v.job.clone(), v.ticket))
                    .eq(original)
            );
            while let Some(slot) = m.slots.last() {
                let id = slot.job.clone();
                m.remove(&id);
            }
            s.clear_draft();
        }
        Ok(())
    })
}
#[test]
fn no_free_position_is_distinct_from_the_four_request_limit_and_replacement() -> Result<()> {
    fixture(|m, s| {
        for _ in 0..4 {
            let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            let token = m.slots.last().ok_or(STALE)?.token.clone();
            m.workers.insert((job, 1), token);
        }
        assert_eq!(m.capacity()["remaining"], 12);
        assert_eq!(m.new_slot(true), Err(BUSY));
        m.workers.clear();
        for _ in 4..16 {
            finish(m, s, "测试")?;
        }
        assert_eq!(m.new_slot(true), Err(FULL));
        let existing = m.slots[4].job.clone();
        let retry = m.retake(s, &existing, vec![])?;
        assert_eq!(m.slots.len(), 16);
        m.cancel_take(&retry);
        assert_eq!(m.book.preview(m.slots[4].ticket), Some("测试"));
        Ok(())
    })
}

fn single(m: &mut Media, s: &Session, job: &str) -> Result<Value> {
    let r = json!({"type":"segments_review","review":true,"inventory":s.inventory.stamp().to_string(),
        "only":job,"list":m.list_stamp(s)});
    let mut issued = m.review_cleanup(s, &r)?;
    issued["type"] = json!("segments_apply");
    issued["inventory"] = r["inventory"].clone();
    issued["confirmed"] = json!(true);
    Ok(issued)
}
#[test]
fn removing_one_failure_never_discards_its_neighbor_or_allows_a_bulk_substitution() -> Result<()> {
    fixture(|m, s| {
        let first = finish(m, s, "已采用")?;
        adopt(m, s, &first)?;
        for _ in 0..2 {
            let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            m.slots.last_mut().ok_or(STALE)?.sample = Some(Arc::new(vec![5, 7]));
            m.complete(
                s,
                Reply {
                    job,
                    attempt: 1,
                    answer: Err("未识别"),
                },
            );
        }
        let a = m.slots[1].job.clone();
        let b = m.slots[2].job.clone();
        let sample = m.slots[2].sample.clone().ok_or(STALE)?;
        for job in [&first, &a, &b] {
            let unreviewed = json!({"type":"voice_discard","job":job,"attempt":1});
            m.gate.incoming(&unreviewed);
            assert!(m.handle(s, &unreviewed, |_| panic!("service")).is_err());
            m.gate.incoming(&json!({"type":"voice_cancel","job":job}));
        }
        let mut mixed = single(m, s, &a)?;
        mixed["only"] = json!(null);
        mixed["jobs"] = json!([first]);
        assert!(m.apply_cleanup(s, &mixed, || true).is_err());
        let mut again = prepare(m, s)?;
        again["only"] = json!(b);
        again["jobs"] = json!([b]);
        assert!(m.apply_cleanup(s, &again, || true).is_err());
        assert_eq!(m.slots.len(), 3);
        let r = single(m, s, &a)?;
        assert_eq!(m.apply_cleanup(s, &r, || true)?["removed"], json!([a]));
        assert!(m.apply_cleanup(s, &r, || true).is_err());
        assert!(single(m, s, &a).is_err());
        assert_eq!(m.slots.len(), 2);
        assert_eq!(m.slots[1].job, b);
        assert!(
            m.slots[1]
                .sample
                .as_ref()
                .is_some_and(|v| Arc::ptr_eq(v, &sample))
        );
        assert_eq!(m.state()["rows"][1]["retry"], true);
        Ok(())
    })
}

#[test]
fn removing_the_final_member_closes_an_exhausted_continuous_group() -> Result<()> {
    fixture(|m, s| {
        m.group = Some("continuous".into());
        let first = finish(m, s, "保留")?;
        for _ in 1..32 {
            let id = finish(m, s, "补充")?;
            let one = single(m, s, &id)?;
            m.apply_cleanup(s, &one, || true)?;
        }
        assert_eq!(m.group.as_deref(), Some("continuous"));
        assert_eq!(m.capacity()["batchLeft"], 0);
        assert!(m.new_slot(true).is_err());
        let one = single(m, s, &first)?;
        let state = m.apply_cleanup(s, &one, || true)?;
        assert!(state["state"]["group"].is_null());
        assert!(m.group.is_none());
        let id = finish(m, s, "下一批")?;
        assert!(m.slots[m.index(&id)?].group.is_none());
        Ok(())
    })
}

#[test]
fn stop_is_bound_to_the_live_attempt_and_completion_is_the_cutoff() {
    let gate = Gate::default();
    for n in 1..=32 {
        for completed_first in [true, false] {
            let token = gate.arm_take(gate.epoch(), "same-job", "fixture", n);
            let retained = gate.arm(gate.epoch(), "same-job", "fixture");
            let discard =
                |attempt: u32| json!({"type":"voice_discard","job":"same-job","attempt":attempt});
            gate.incoming(&discard(n - 1));
            gate.incoming(&discard(n + 1));
            if n > 1 {
                gate.incoming(&json!({"type":"voice_cancel","job":"same-job"}));
            }
            assert!(!token.stopped());
            if completed_first {
                assert!(gate.finish_take(&token));
            }
            gate.incoming(&discard(n));
            assert_eq!(token.stopped(), !completed_first);
            assert_eq!(gate.finish_take(&token), completed_first);
            assert!(!retained.stopped());
            gate.revoke();
            assert!(token.stopped() && retained.stopped());
        }
    }
}

#[test]
fn cancel_before_the_callback_cannot_create_a_failure_or_remove_the_next_slot() -> Result<()> {
    for early in [false, true] {
        for success in [false, true] {
            fixture(|m, s| {
                let a = m.append(s, selected(s, "asr")?, vec![], String::new())?;
                m.slots[0].sample = Some(Arc::new(vec![2, 3]));
                let b = finish(m, s, "下一段")?;
                let request = json!({"type":"voice_discard","job":a,"attempt":1});
                let answer = if success {
                    Ok(("迟到".into(), Measurement::default()))
                } else {
                    Err("失败")
                };
                if early {
                    m.gate.incoming(&request);
                }
                m.complete(
                    s,
                    Reply {
                        job: a.clone(),
                        attempt: 1,
                        answer,
                    },
                );
                if !early {
                    m.gate.incoming(&request);
                }
                let result = m.handle(s, &request, |_| panic!("service"));
                assert_eq!(result.is_ok(), early);
                assert_eq!(m.slots.len(), if early { 1 } else { 2 });
                assert_eq!(m.book.preview(m.slots[m.index(&b)?].ticket), Some("下一段"));
                if !early {
                    assert_eq!(m.state()["rows"][0]["retry"], !success);
                    assert_eq!(m.book.preview(m.slots[0].ticket), success.then_some("迟到"));
                } else {
                    assert!(m.index(&a).is_err());
                }
                Ok(())
            })?;
        }
    }
    Ok(())
}
