//! Local dictionary edits, separate from recording and per-take hotword
//! consent. Only a single, reviewed transition may reach configuration storage.
use super::*;
use moteshift::text::dictionary::{self, Plan};

const STALE: &str = "词表或确认已变化，请重新预览";

pub(super) struct Pending {
    token: String,
    revision: u64,
    view: u64,
    until: Instant,
    permit: Arc<Permit>,
    plan: Plan,
}
impl Pending {
    fn current(&self, s: &Session) -> bool {
        self.revision == s.revision
            && self.view == s.view
            && !s.private_context()
            && !self.permit.stopped()
            && Instant::now() < self.until
    }
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.permit.stop();
    }
}

impl Media {
    pub fn drop_dictionary(&mut self, r: &Value) {
        self.dictionary.take_if(|v| v.token == r["token"]);
    }
    pub(super) fn dictionary_deadline(&self) -> Option<Instant> {
        self.dictionary.as_ref().map(|p| p.until)
    }
    pub(super) fn expire_dictionary(&mut self, s: &Session) {
        self.dictionary.take_if(|p| !p.current(s));
    }
    pub fn dictionary_request(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        Self::require_front(s)?;
        if r["type"] == "dictionary_review" {
            self.review_dictionary(s, r)
        } else {
            self.save_dictionary(s, r)
        }
    }
    fn review_dictionary(&mut self, s: &Session, r: &Value) -> Result<Value> {
        self.dictionary = None;
        if r["revision"] != s.revision || s.private_context() || s.store.settings()?.0 != s.revision
        {
            return Err(STALE);
        }
        let source = r["project"].as_str().ok_or(STALE)?;
        let plan = match dictionary::prepare(&s.preferences, source, &r["edit"])? {
            Ok(plan) => plan,
            Err(issue) => return Ok(issue),
        };
        let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let pending = Pending {
            permit: self.gate.arm(self.entered, &token, "@dictionary"),
            token,
            view: s.view,
            revision: s.revision,
            until: Instant::now() + Duration::from_secs(90),
            plan,
        };
        if !pending.current(s) {
            return Err(STALE);
        }
        let response = json!({"token":pending.token,"review":pending.plan.preview(),"revision":s.revision,"remaining":90000});
        self.dictionary = Some(pending);
        Ok(response)
    }
    fn save_dictionary(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        let checked = self
            .dictionary
            .take_if(|v| r["token"] == v.token)
            .ok_or(STALE)?;
        if !checked.current(s)
            || r["revision"] != checked.revision
            || r["confirmed"] != true
            || r["review"] != *checked.plan.preview()
            || r.get("preferences").is_some()
            || r.get("edit").is_some()
        {
            return Err(STALE);
        }
        if !self.can_change_defaults() {
            return Err("请先处理录音或待核对片段，再保存词表");
        }
        let next = checked.plan.apply(&s.preferences)?;
        if !checked.current(s) || self.entered != self.gate.epoch() {
            return Err(STALE);
        }
        let revision = s.store.save(checked.revision, &next)?;
        self.retire_defaults(s);
        let result = s.snapshot()?;
        self.expire(s);
        if revision != s.revision || s.preferences != next || s.private_context() {
            return Err("保存结果已变化，请重新检查词表");
        }
        Ok(result)
    }
}
#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;
    fn review(m: &mut Media, s: &Session) -> Result<Value> {
        m.entered = m.gate.epoch();
        let mut ask = m.review_dictionary(
            s,
            &json!({"project":"默认","revision":s.revision,
            "edit":{"kind":"append","lines":"轻摇 => 轻遥\nOpenCode"}}),
        )?;
        ask["confirmed"] = json!(true);
        Ok(ask)
    }
    #[test]
    fn inspection_is_local_and_only_one_current_review_can_commit() -> Result<()> {
        fixture(|m, s| {
            s.replace_draft("原草稿".into(), false)?;
            let rev = s.revision;
            let old = review(m, s)?;
            let next = review(m, s)?;
            m.gate
                .incoming(&json!({"type":"dictionary_drop","token":old["token"]}));
            m.drop_dictionary(&old);
            assert!(m.save_dictionary(s, &old).is_err());
            assert_eq!(s.store.settings()?.0, rev);
            let result = m.save_dictionary(s, &next)?;
            assert_eq!(result["revision"], rev + 1);
            assert_eq!(s.preferences.dictionaries["默认"].len(), 2);
            assert!(m.save_dictionary(s, &next).is_err());
            let sample=s.handle(&json!({"type":"dictionary_sample","project":"默认","revision":s.revision,"sample":"轻摇 `轻摇`"}))?;
            assert_eq!(sample["text"], "轻遥 `轻摇`");
            assert!(!sample.to_string().contains("原草稿") && m.workers.is_empty());
            assert_eq!(s.scratch, "原草稿");
            assert_eq!(s.store.settings()?.0, rev + 1);
            Ok(())
        })
    }
    #[test]
    fn tampering_busy_or_revocation_never_writes_or_consumes_unfinished_audio() -> Result<()> {
        for reason in [
            "altered",
            "extra",
            "unchecked",
            "revoked",
            "old",
            "private",
            "lock",
            "expired",
            "busy",
            "config",
        ] {
            fixture(|m, s| {
                let mut r = review(m, s)?;
                match reason {
                    "altered" => r["review"]["rows"][0]["source"] = json!("other"),
                    "extra" => r["preferences"] = json!({}),
                    "unchecked" => r["confirmed"] = json!(false),
                    "revoked" => m
                        .gate
                        .incoming(&json!({"type":"dictionary_drop","token":r["token"]})),
                    "old" => s.view += 1,
                    "private" => s.sensitive = true,
                    "lock" => s.locked = true,
                    "expired" => m.dictionary.as_mut().ok_or(STALE)?.until = Instant::now(),
                    "busy" => {
                        m.append(s, selected(s, "asr")?, vec![], String::new())?;
                        m.slots[0].sample = Some(Arc::new(vec![1u8; 4]));
                    }
                    "config" => {
                        s.store.save(s.revision, &s.preferences)?;
                    }
                    _ => return Err(STALE),
                }
                let initial = s.store.settings()?;
                assert!(m.save_dictionary(s, &r).is_err());
                assert_eq!(initial, s.store.settings()?);
                if reason == "busy" {
                    assert!(m.slots[0].sample.is_some());
                }
                assert!(m.dictionary.is_none());
                Ok(())
            })?;
        }
        Ok(())
    }
}
