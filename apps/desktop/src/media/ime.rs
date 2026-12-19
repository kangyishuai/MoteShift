//! Manual IME handoff. The system IME owns capture and termination.
//! We accept one frozen text snapshot into a separate local-only review.
//! Never signal a global shortcut, choose a microphone or run recognition.
use super::*;
use zeroize::Zeroizing;

const STALE: &str = "临时输入已失效，原草稿没有改动";
const BUSY: &str = "请先结束听写和连续口述，并解除窗口去向";
const AGE: Duration = Duration::from_secs(120);
const REVIEW: Duration = Duration::from_secs(30);

pub(super) struct Input {
    pub(super) until: Instant,
    key: String,
    permit: Arc<Permit>,
    view: u64,
    config: u64,
    edit: u64,
    destination: u64,
    review: Option<(String, Zeroizing<String>)>,
}

fn nonce() -> Result<String> {
    Ok(format!("{:016x}{:016x}", local_ref()?, local_ref()?))
}
fn remaining(until: Instant) -> u64 {
    until.saturating_duration_since(Instant::now()).as_millis() as u64
}
fn text(s: &Session, r: &Value) -> Result<String> {
    let value = r["text"].as_str().ok_or(STALE)?;
    if value.trim().is_empty()
        || value.len() > 16384
        || value.chars().any(|ch| {
            (ch.is_control() && !matches!(ch, '\n' | '\t'))
                || matches!(ch,'\u{061c}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return Err("请核对文字长度、换行和不可见的控制字符");
    }
    let mut next = s.scratch.clone();
    if !next.is_empty() && !next.ends_with('\n') {
        next.push('\n');
    }
    next.push_str(value);
    if next.len() > 65536 || next.encode_utf16().count() > 16000 {
        return Err("追加后超过编辑上限，请缩短内容");
    }
    Ok(next)
}

impl Input {
    pub(super) fn valid(&self, s: &Session, route: u64) -> bool {
        !s.private_context()
            && self.config == s.revision
            && self.view == s.view
            && self.edit == s.edit
            && self.destination == route
            && !self.permit.stopped()
            && Instant::now() < self.until
    }
}

impl Media {
    pub fn dismiss_input(&mut self, r: &Value) {
        if let Some(active) = self.input.take_if(|v| v.key == r["token"]) {
            active.permit.stop();
        }
    }

    // Without the ordinary IPC path a popup must still be invalidated by
    // deactivation, timeout, a settings change or any new delivery route.
    pub fn has_input(&self) -> bool {
        self.input.is_some()
    }

    fn check_input(&self, s: &Session, r: &Value) -> Result<()> {
        if s.private_context()
            || r["edit"].as_str().and_then(|s| s.parse::<u64>().ok()) != Some(s.edit)
            || r["revision"] != s.revision
            || r["destination"]
                .as_str()
                .and_then(|s| s.parse::<u64>().ok())
                != Some(self.destination_number())
            || self.gate.epoch() != self.entered
            || self.entered == u64::MAX
            || s.store.settings()?.0 != s.revision
        {
            return Err(STALE);
        }
        if self.destination_active()
            || self.group.is_some()
            || self.capture.is_some()
            || !self.workers.is_empty()
            || self.preview.is_some()
        {
            return Err(BUSY);
        }
        if !s.testing {
            Self::require_front(s)?;
        }
        Ok(())
    }

    pub(super) fn manual_input(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        let action = r["type"].as_str().ok_or(STALE)?;
        if action == "ime_drop" {
            self.dismiss_input(r);
            return Ok(Value::Null);
        }
        self.check_input(s, r)?;
        if action == "ime_begin" {
            if r["confirmed"] != true || self.input.is_some() {
                return Err(STALE);
            }
            let key = nonce()?;
            let until = Instant::now() + AGE;
            let permit = self.gate.arm(self.entered, &key, "@ime");
            if permit.stopped() {
                return Err(STALE);
            }
            let response = json!({"token":key,"remaining":remaining(until)});
            self.input = Some(Input {
                key,
                until,
                permit,
                view: s.view,
                config: s.revision,
                edit: s.edit,
                destination: self.destination_number(),
                review: None,
            });
            return Ok(response);
        }
        let route = self.destination_number();
        let mut active = self.input.take_if(|v| v.key == r["token"]).ok_or(STALE)?;
        if !active.valid(s, route) {
            return Err(STALE);
        }
        if action == "ime_review" && active.review.is_none() && r["finished"] == true {
            let next = text(s, r)?;
            let receipt = nonce()?;
            active.until = active.until.min(Instant::now() + REVIEW);
            let response =
                json!({"key":receipt,"append":r["text"],"remaining":remaining(active.until)});
            active.review = Some((receipt, Zeroizing::new(next)));
            self.input = Some(active);
            return Ok(response);
        }
        if action != "ime_adopt" || r["confirmed"] != true {
            return Err(STALE);
        }
        let (receipt, reviewed) = active.review.take().ok_or(STALE)?;
        let next = text(s, r)?;
        if r["key"] != receipt || next.as_str() != reviewed.as_str() {
            return Err(STALE);
        }
        // This one-shot commit checks the original editor under the same
        // cancellation lock. The closure performs an in-memory edit only.
        self.gate.commit_local(&active.permit, || {
            if !active.valid(s, route) {
                return Err(STALE);
            }
            s.replace_draft(next, true)
        })?;
        Ok(json!({"draft":s.scratch,"edit":s.edit.to_string(),"undo":true}))
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    fn begin(m: &mut Media, s: &mut Session) -> Result<Value> {
        let mut r = json!({"type":"ime_begin","confirmed":true,"destination":m.destination_number().to_string(),"edit":s.edit.to_string(),"revision":s.revision});
        let opened = m.manual_input(s, &r)?;
        r["token"] = opened["token"].clone();
        r["type"] = json!("ime_review");
        r["finished"] = json!(true);
        r["text"] = json!("打开设置\n请别发送 🌲");
        Ok(r)
    }
    fn prepare(m: &mut Media, s: &mut Session) -> Result<Value> {
        let mut r = begin(m, s)?;
        let preview = m.manual_input(s, &r)?;
        assert_eq!(preview["append"], r["text"]);
        assert!(preview["remaining"].as_u64().is_some_and(|n| n <= 30000));
        assert!(!m.state().to_string().contains("请别发送"));
        assert!(m.workers.is_empty() && !m.capturing() && m.slots.is_empty());
        r["key"] = preview["key"].clone();
        r["type"] = json!("ime_adopt");
        Ok(r)
    }
    #[test]
    fn one_confirmed_local_append_is_undoable_and_never_a_command() -> Result<()> {
        fixture(|m, s| {
            s.replace_draft("已有草稿".into(), false)?;
            let r = prepare(m, s)?;
            assert_eq!(s.scratch, "已有草稿");
            let v = m.manual_input(s, &r)?;
            assert_eq!(s.scratch, "已有草稿\n打开设置\n请别发送 🌲");
            assert!(m.manual_input(s, &r).is_err());
            assert!(!m.has_input() && s.store.journal()?.blocked_count() == 0);
            assert!(s.store.entries(10)?.is_empty());
            let undo = json!({"type":"undo_draft","before":v["draft"],"edit":v["edit"]});
            s.handle(&undo)?;
            assert_eq!(s.scratch, "已有草稿");
            Ok(())
        })
    }

    #[test]
    fn edits_revocations_and_replaced_views_never_inherit_the_input() -> Result<()> {
        for mode in [
            "edit",
            "view",
            "config",
            "destination",
            "private",
            "lock",
            "drop",
            "urgent",
            "expired",
            "replace",
            "key",
            "consent",
            "route",
            "group",
            "recording",
        ] {
            fixture(|m, s| {
                s.replace_draft("mine".into(), false)?;
                let mut r = prepare(m, s)?;
                match mode {
                    "edit" => s.replace_draft("mine".into(), false)?,
                    "view" => s.end_view(),
                    "config" => s.revision += 1,
                    "destination" => r["destination"] = json!("2"),
                    "private" => s.sensitive = true,
                    "lock" => s.locked = true,
                    "drop" => m.dismiss_input(&r),
                    "urgent" => m
                        .gate
                        .incoming(&json!({"type":"ime_drop","token":r["token"]})),
                    "expired" => m.input.as_mut().ok_or(STALE)?.until = Instant::now(),
                    "replace" => r["text"] = json!("other"),
                    "key" => r["key"] = json!("old"),
                    "consent" => r["confirmed"] = json!(false),
                    "route" => m.input.as_mut().ok_or(STALE)?.destination += 1,
                    "group" => m.group = Some("later".into()),
                    _ => m.capture = Some("another".into()),
                }
                assert!(m.manual_input(s, &r).is_err(), "{mode}");
                assert_eq!(s.scratch, "mine");
                assert!(m.workers.is_empty() && s.store.journal()?.blocked_count() == 0);
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn stale_dismissal_cannot_capture_or_cancel_a_new_section() -> Result<()> {
        fixture(|m, s| {
            let old = prepare(m, s)?;
            m.dismiss_input(&old);
            let live = prepare(m, s)?;
            m.gate
                .incoming(&json!({"type":"ime_drop","token":old["token"]}));
            m.dismiss_input(&old);
            assert!(m.manual_input(s, &old).is_err());
            m.manual_input(s, &live)?;
            assert_eq!(s.scratch, live["text"]);
            Ok(())
        })
    }

    #[test]
    fn unfinished_or_ambiguous_input_has_no_review() -> Result<()> {
        fixture(|m, s| {
            for text in [
                "".to_string(),
                "   ".into(),
                "danger\u{202e}".into(),
                "n\0n".into(),
                "a".repeat(16385),
            ] {
                let mut r = begin(m, s)?;
                r["text"] = json!(text);
                assert!(m.manual_input(s, &r).is_err());
            }
            let mut r = begin(m, s)?;
            r["finished"] = json!(false);
            assert!(m.manual_input(s, &r).is_err());
            s.replace_draft("a".repeat(15999), false)?;
            let r = begin(m, s)?;
            assert!(m.manual_input(s, &r).is_err());
            let r = begin(m, s)?;
            m.gate.revoke();
            m.expire(s);
            assert!(m.manual_input(s, &r).is_err());
            assert!(!m.has_input() && s.scratch.len() == 15999);
            Ok(())
        })
    }
}
