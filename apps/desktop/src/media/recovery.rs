//! An explicitly remembered service is only a settings shortcut. Changing
//! the selection neither resumes unfinished work nor carries any authority.
use super::*;
use moteshift::storage::RecognizerPoint;
const UNCERTAIN: &str = "记录可能已经改变，请重新核对本机设置。不会自动重试";

fn receipt(s: &mut Session, revision: u64, point: &RecognizerPoint) -> Result<Value> {
    let mut view = s.snapshot().map_err(|_| UNCERTAIN)?;
    let observed = &view["recognizerPoint"];
    let id = point.service.as_ref().map(|v| v.id.as_str());
    if view["revision"] != revision
        || observed["stamp"] != point.stamp
        || observed["id"] != json!(id)
        || observed["unavailable"] == true
        || s.private_context()
    {
        return Err(UNCERTAIN);
    }
    view["pointReceipt"] = json!({"stamp":point.stamp,"id":id,"revision":revision});
    Ok(view)
}

const CHANGED: &str = "识别服务、片段或记录已变化，请重新核对";
const BUSY: &str = "请先处理录音、待重试或未采用的片段，未更改服务";

impl Segment {
    pub(super) fn verified_recognition(&self) -> bool {
        self.adopted
            && self.recognized == Some(self.ticket)
            && self.failure.is_none()
            && self.service.kind == "asr"
            && !self.service.is_realtime()
            && self.original.is_empty()
            && self.timing.transfer.is_some()
            && !self.token.stopped()
    }
}

impl Media {
    fn accepted_service(&self, s: &Session, r: &Value) -> Result<Service> {
        let item = self
            .slots
            .iter()
            .find(|v| r["job"] == v.job && r["attempt"] == v.attempt)
            .ok_or(CHANGED)?;
        if !item.verified_recognition()
            || item.revision != s.revision
            || r["service"] != json!(item.service)
            || self
                .book
                .preview(item.ticket)
                .is_none_or(|v| v.trim().is_empty())
            || !s.preferences.services.contains(&item.service)
        {
            return Err(CHANGED);
        }
        item.service.transfer_url(s.preferences.boundary)?;
        Ok(item.service.clone())
    }

    pub fn recognizer_point(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        Self::require_front(s)?;
        self.select_point(s, r)
    }

    fn select_point(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        if s.private_context()
            || !s.monitored
            || r["revision"] != s.revision
            || r["confirmed"] != true
            || self.gate.epoch() != self.entered
        {
            return Err(CHANGED);
        }
        let current = s.store.recognizer_point(s.revision)?;
        if r["previous"] != json!(current.as_ref().map(|p| p.stamp.as_str()))
            || r["priorService"] != json!(current.as_ref().and_then(|p| p.service.as_ref()))
        {
            return Err(CHANGED);
        }
        let stamp = current.as_ref().map(|p| p.stamp.as_str());
        let (revision, expected) = match r["operation"].as_str() {
            Some("remember") => {
                let service = self.accepted_service(s, r)?;
                let saved = s
                    .store
                    .remember_recognizer(s.revision, stamp, Some(&service))?;
                (s.revision, saved)
            }
            Some("forget") => {
                if r.get("service").is_some() {
                    return Err(CHANGED);
                }
                let cleared = s.store.remember_recognizer(s.revision, stamp, None)?;
                (s.revision, cleared)
            }
            Some("restore") => {
                if !self.media_idle()
                    || self.needs_foreground()
                    || self.mics.is_some()
                    || self.slots.iter().any(|v| !v.adopted)
                {
                    return Err(BUSY);
                }
                let point = current.as_ref().ok_or(CHANGED)?;
                let mut prefs = s.preferences.clone();
                let active = prefs.selected.get("asr").and_then(|id| {
                    prefs
                        .services
                        .iter()
                        .find(|v| v.id == *id && v.kind == "asr")
                });
                if r["active"] != json!(active)
                    || r["boundary"] != json!(prefs.boundary)
                    || r.get("service").is_some()
                    || r.get("preferences").is_some()
                {
                    return Err(CHANGED);
                }
                let target = point.service.as_ref().ok_or(CHANGED)?;
                target.transfer_url(prefs.boundary)?;
                prefs.selected.insert("asr".into(), target.id.clone());
                let revision = s
                    .store
                    .select_remembered(s.revision, &prefs, &point.stamp)?;
                // This idle-only action cannot start audio. Discard expired
                // configuration-bound permissions even when the draft stays.
                self.gate.revoke();
                self.stop_probe(None);
                self.versions.stop();
                self.reports = diagnostics::Reports::default();
                s.invalidate_import();
                (revision, point.clone())
            }
            _ => return Err(CHANGED),
        };
        let view = receipt(s, revision, &expected);
        self.expire(s);
        view
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    use moteshift_core::agent::{Conversation, Intent};
    fn complete(m: &mut Media, s: &mut Session, worker: bool) -> Result<Value> {
        s.monitored = true;
        let service = selected(s, "asr")?;
        let job = m.append(s, service.clone(), vec![], String::new())?;
        let v = m.slots.last_mut().ok_or(CHANGED)?;
        v.seal_input(s)?;
        if worker {
            m.workers.insert((job.clone(), 1), v.token.clone());
        }
        m.complete(
            s,
            Reply {
                job: job.clone(),
                attempt: 1,
                answer: Ok(("合成样本".into(), Measurement::default())),
            },
        );
        Ok(
            json!({"operation":"remember","confirmed":true,"job":job,"attempt":1,"revision":s.revision,"service":service,"previous":null,"priorService":null}),
        )
    }
    fn adopt(m: &mut Media, s: &mut Session, request: &Value) -> Result<()> {
        m.handle(
            s,
            &json!({"type":"voice_adopt","job":request["job"],"before":s.scratch}),
            |_| panic!("no worker"),
        )?;
        Ok(())
    }
    #[test]
    fn a_synthetic_result_needs_a_matching_completed_attempt_and_actual_adoption() -> Result<()> {
        fixture(|m, s| {
            let r = complete(m, s, true)?;
            assert!(m.select_point(s, &r).is_err());
            assert_eq!(m.state()["rows"][0]["rememberable"], false);
            adopt(m, s, &r)?;
            assert_eq!(m.state()["rows"][0]["rememberable"], true);
            let rev = s.revision;
            for (field, wrong) in [
                ("attempt", json!(9)),
                ("job", json!("other")),
                ("service", Value::Null),
                ("revision", json!(rev + 1)),
                ("confirmed", json!(false)),
                ("operation", json!("restore")),
            ] {
                let mut failed = r.clone();
                failed[field] = wrong;
                assert!(m.select_point(s, &failed).is_err());
            }
            assert!(s.store.recognizer_point(rev)?.is_none());
            let point = m.select_point(s, &r)?;
            assert_eq!(point["recognizerPoint"]["id"], "local-asr");
            assert_eq!(point["revision"], rev);
            assert!(!point["recognizerPoint"].to_string().contains("合成样本"));
            assert!(m.select_point(s, &r).is_err());
            s.sensitive = true;
            assert!(s.snapshot()?["recognizerPoint"].is_null());
            assert!(m.select_point(s, &r).is_err());
            s.sensitive = false;
            s.locked = true;
            assert!(s.snapshot()?["recognizerPoint"].is_null());
            Ok(())
        })
    }
    #[test]
    fn a_manual_replacement_or_detached_response_is_not_service_evidence() -> Result<()> {
        for origin in ["detached", "corrected", "cancelled", "failed", "stale"] {
            fixture(|m, s| {
                let mut r = complete(m, s, origin != "detached")?;
                if origin == "corrected" {
                    let job = r["job"].as_str().ok_or(CHANGED)?;
                    m.revise(s, &json!({"before":"合成样本","text":"手动"}), job, false)?;
                    r["job"] = json!(m.slots[0].job);
                }
                adopt(m, s, &r)?;
                match origin {
                    "cancelled" => m.slots[0].token.stop(),
                    "failed" => m.slots[0].failure = Some("fixture"),
                    "stale" => {
                        s.revision = s.store.save(s.revision, &s.preferences)?;
                        r["revision"] = json!(s.revision);
                    }
                    _ => {}
                }
                assert!(m.select_point(s, &r).is_err(), "{origin}");
                assert!(s.store.recognizer_point(s.revision)?.is_none());
                Ok(())
            })?;
        }
        Ok(())
    }
    #[test]
    fn idle_restore_keeps_draft_ledger_and_original_privacy_limits() -> Result<()> {
        fixture(|m, s| {
            let first = complete(m, s, true)?;
            adopt(m, s, &first)?;
            let point = m.select_point(s, &first)?["recognizerPoint"].clone();
            let mut prefs = s.preferences.clone();
            let mut other = prefs.services[0].clone();
            other.id = "second".into();
            other.name = "第二个".into();
            other.url = "http://127.0.0.1:18082/v1/audio/transcriptions".into();
            prefs.services.push(other.clone());
            prefs.selected.insert("asr".into(), other.id.clone());
            s.store.save(s.revision, &prefs)?;
            s.snapshot()?;
            let restore = json!({"operation":"restore","confirmed":true,"revision":s.revision,
                "previous":point["stamp"],"priorService":first["service"],"active":other,"boundary":"local"});
            let before = s.scratch.clone();
            let draft_id = s.edit;
            let op = s.store.reserve(
                Conversation {
                    device: 1,
                    host: 2,
                    session: 3,
                },
                true,
                Intent::Queue,
                &[Intent::Queue],
            )?;
            let ledger = s.store.journal()?;
            let mut wrong = restore.clone();
            wrong["active"]["model"] = json!("other");
            assert!(m.select_point(s, &wrong).is_err());
            m.group = Some("active".into());
            assert_eq!(m.select_point(s, &restore), Err(BUSY));
            m.group = None;
            let pending = complete(m, s, true)?;
            let index = m.index(pending["job"].as_str().ok_or(CHANGED)?)?;
            m.slots[index].failure = Some("fixture");
            m.slots[index].sample = Some(Arc::new(vec![8, 0]));
            assert_eq!(m.select_point(s, &restore), Err(BUSY));
            assert!(m.slots[index].sample.is_some());
            m.slots.remove(index);
            let saved = m.select_point(s, &restore)?;
            assert_eq!(saved["preferences"]["selected"]["asr"], "local-asr");
            assert_eq!(s.scratch, before);
            assert_eq!(s.edit, draft_id);
            assert_eq!(s.preferences.boundary, Boundary::Local);
            assert_eq!(s.store.journal()?, ledger);
            assert!(ledger.blocked(op.target));
            assert!(m.workers.is_empty() && m.capture.is_none() && !m.streaming());
            assert!(m.select_point(s, &restore).is_err());
            m.entered = m.gate.epoch();
            let erase = json!({"operation":"forget","confirmed":true,"revision":s.revision,
                "previous":point["stamp"],"priorService":first["service"]});
            let empty = m.select_point(s, &erase)?;
            assert!(empty["recognizerPoint"]["id"].is_null());
            assert_ne!(empty["pointReceipt"]["stamp"], point["stamp"]);
            assert!(m.select_point(s, &first).is_err());
            assert_eq!(s.preferences.services, prefs.services);
            Ok(())
        })
    }

    #[test]
    fn concurrent_removal_before_or_after_commit_cannot_be_reported_as_an_active_point()
    -> Result<()> {
        fixture(|_, s| {
            let rev = s.revision;
            let item = selected(s, "asr")?;
            let saved = s.store.remember_recognizer(rev, None, Some(&item))?;
            let cleared = s.store.remember_recognizer(rev, Some(&saved.stamp), None)?;
            assert_eq!(receipt(s, rev, &saved), Err(UNCERTAIN));
            let next = s
                .store
                .remember_recognizer(rev, Some(&cleared.stamp), Some(&item))?;
            assert_eq!(receipt(s, rev, &cleared), Err(UNCERTAIN));
            let new_rev = s.store.save(rev, &s.preferences)?;
            assert_eq!(receipt(s, rev, &next), Err(UNCERTAIN));
            assert!(receipt(s, new_rev, &next).is_ok());
            Ok(())
        })
    }
}
