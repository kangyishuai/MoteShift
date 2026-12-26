//! Keep the last local edit correlation in memory. The editor and media
//! table share one event loop. A check never calls an editing command.
use super::*;
use moteshift_core::draft::receipts::{Operation, Request, Reservation, Version};

const STALE: &str = "原草稿、去向或片段已变化，请重新核对";
const UNKNOWN: &str = "未确认本次修改，请核对本机草稿";

fn version(s: &Session) -> Version {
    Version {
        view: s.view,
        settings: s.revision,
        edit: s.edit,
    }
}

fn decimal(v: &Value) -> Result<u64> {
    let text = v.as_str().ok_or(STALE)?;
    text.parse::<u64>()
        .ok()
        .filter(|n| *n > 0 && n.to_string() == text)
        .ok_or(STALE)
}

fn operation(kind: &str) -> bool {
    matches!(
        kind,
        "voice_adopt"
            | "voice_group_adopt"
            | "correct_apply"
            | "undo_draft"
            | "peer_adopt"
            | "clear_draft"
    )
}

/// The window generation, highest accepted turn and pending typing flag
/// change together. No text, callbacks or I/O under this short lock.
#[derive(Default)]
struct Frame {
    view: u64,
    high: u64,
    marker: u64,
    pending: bool,
}
#[derive(Default)]
pub struct DraftIngress(std::sync::Mutex<Frame>);
impl DraftIngress {
    pub fn published(&self, reply: &Value) {
        let data = &reply["data"];
        if data["draft"].is_string()
            && let Some(view) = data["editorView"].as_str().and_then(|v| v.parse().ok())
        {
            let mut frame = self.0.lock().unwrap_or_else(|e| e.into_inner());
            if frame.view != view {
                *frame = Frame {
                    view,
                    ..Frame::default()
                };
            }
            if data["private"] == true || data["locked"] == true {
                frame.pending = false;
            }
        }
    }
    /// Report only a fresh, active edit from the current editor. A stale
    /// marker or end-of-edit must not cancel a later outbound review.
    pub fn mark(&self, r: &Value) -> bool {
        let (Ok(view), Ok(marker), Some(active)) = (
            decimal(&r["editorView"]),
            decimal(&r["marker"]),
            r["active"].as_bool(),
        ) else {
            return false;
        };
        let mut frame = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if frame.view == view && marker > frame.marker {
            frame.marker = marker;
            frame.pending = active;
            return active;
        }
        false
    }
    pub fn pending(&self, view: u64) -> bool {
        let frame = self.0.lock().unwrap_or_else(|e| e.into_inner());
        frame.view == view && frame.pending
    }
    pub fn allows(&self, r: &Value) -> bool {
        if !operation(r["type"].as_str().unwrap_or_default()) && r["type"] != "draft" {
            return true;
        }
        let (Ok(view), Ok(turn)) = (decimal(&r["editorView"]), decimal(&r["turn"])) else {
            return false;
        };
        let mut frame = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if view != frame.view || turn <= frame.high {
            return false;
        }
        frame.high = turn;
        true
    }
}

fn identity(s: &Session, r: &Value, kind: &str) -> Result<Request> {
    let view = decimal(&r["editorView"])?;
    if view != s.view {
        return Err(STALE);
    }
    let action = match kind {
        "voice_adopt" => Operation::Adopt,
        "voice_group_adopt" => Operation::Merge,
        "correct_apply" => Operation::Correct,
        "undo_draft" => Operation::Undo,
        "clear_draft" => Operation::Clear,
        "peer_adopt" => Operation::Receive,
        _ => return Err(STALE),
    };
    Ok(Request {
        before: Version {
            view,
            settings: r["revision"].as_u64().ok_or(STALE)?,
            edit: decimal(&r["edit"])?,
        },
        turn: decimal(&r["turn"])?,
        action,
    })
}

fn stamp(r: &Value, kind: &str, s: &Session) -> Value {
    json!({"editorView":r["editorView"],"turn":r["turn"],"operation":kind,"prior":r["edit"],"revision":r["revision"],"edit":s.edit.to_string()})
}

fn current(s: &Session, live: &impl Fn() -> bool) -> Result<()> {
    if s.private_context() || !live() || s.store.settings()?.0 != s.revision {
        return Err(STALE);
    }
    if !s.testing {
        Media::require_front(s)?;
    }
    live().then_some(()).ok_or(STALE)
}

impl Media {
    fn original_take(&self, r: &Value, operation: Operation) -> bool {
        match operation {
            Operation::Adopt => {
                let Some(slot) = self.slots.iter().find(|s| r["job"] == s.job) else {
                    return false;
                };
                let to = self.destination_number();
                r["attempt"] == slot.attempt
                    && !slot.adopted
                    && !slot.retaking
                    && decimal(&r["from"]) == Ok(slot.origin.number())
                    && decimal(&r["to"]) == Ok(to)
                    && r["move"] == (slot.origin.number() != to)
                    && self
                        .book
                        .preview(slot.ticket)
                        .is_some_and(|text| r["expected"] == text)
            }
            Operation::Merge => {
                let Some(id) = r["group"].as_str() else {
                    return false;
                };
                let attempts = self
                    .slots
                    .iter()
                    .filter(|s| s.group.as_deref() == Some(id))
                    .map(|s| s.attempt)
                    .collect::<Vec<_>>();
                !attempts.is_empty()
                    && r["attempts"] == json!(attempts)
                    && decimal(&r["to"]) == Ok(self.destination_number())
            }
            Operation::Clear => r["before"].as_str().is_some_and(|text| !text.is_empty()),
            Operation::Correct | Operation::Undo | Operation::Receive => true,
        }
    }

    /// Consume valid turns before the generic router can reject an edit or
    /// interrupt another task. Dropping a reservation is a refusal.
    pub fn reserve_draft(&mut self, s: &Session, r: &Value) -> Result<Option<Reservation>> {
        let kind = r["type"].as_str().unwrap_or_default();
        if !operation(kind) {
            return Ok(None);
        }
        let request = identity(s, r, kind)?;
        let reservation = self.edits.reserve(request, version(s)).ok_or(STALE)?;
        if r["confirmed"] != true
            || r["before"] != s.scratch
            || s.private_context()
            || self.has_input()
            || self.editor_busy()
            || !self.original_take(r, request.action)
        {
            return Err(STALE);
        }
        Ok(Some(reservation))
    }

    /// The peer owns the receive permission. This path owns the local
    /// edit receipt. A lost view reply never grants a second append.
    pub fn append_letter(
        &mut self,
        s: &mut Session,
        r: &Value,
        permit: Reservation,
        live: impl Fn() -> bool,
        accept: impl FnOnce(&mut Session) -> Result<Value>,
    ) -> Result<Value> {
        let req = identity(s, r, "peer_adopt")?;
        if r["type"] != "peer_adopt"
            || permit.request() != req
            || req.before != version(s)
            || r["before"] != s.scratch
        {
            return Err(STALE);
        }
        current(s, &live)?;
        let response = accept(s);
        let applied = self.edits.commit(permit, version(s));
        let letter = response?;
        if !applied {
            return Err(UNKNOWN);
        }
        self.close_group();
        current(s, &live)?;
        let mut data = s.draft_snapshot();
        data["letter"] = letter;
        data["state"] = self.state();
        data["draftReceipt"] = stamp(r, "peer_adopt", s);
        Ok(data)
    }

    /// Called after normal routing and exclusivity checks. A successful
    /// local write is observable even if building or delivering its reply fails.
    pub fn draft_action(
        &mut self,
        s: &mut Session,
        r: &Value,
        reservation: Reservation,
        live: impl Fn() -> bool,
        complete: impl FnOnce(Reply) + Send + 'static,
    ) -> Result<Value> {
        let kind = r["type"].as_str().ok_or(STALE)?;
        let request = identity(s, r, kind)?;
        if request != reservation.request()
            || request.before != version(s)
            || r["confirmed"] != true
            || r["before"] != s.scratch
            || !self.original_take(r, request.action)
        {
            return Err(STALE);
        }
        current(s, &live)?;
        let result = match self.handle(s, r, complete) {
            Ok(Some(data)) => Ok(data),
            Ok(None) if request.action == Operation::Clear => {
                // The reset is local and final. Never leave a second body
                // in the undo slot or mint a new authorization to deliver.
                current(s, &live)?;
                s.clear_draft();
                Ok(s.draft_snapshot())
            }
            Ok(None) if matches!(request.action, Operation::Correct | Operation::Undo) => {
                s.handle(r)
            }
            Ok(None) => Err(STALE),
            Err(reason) => Err(reason),
        };
        let observed = self.edits.commit(reservation, version(s));
        let mut data = result?;
        if !observed || !data.is_object() || decimal(&data["edit"]) != Ok(s.edit) {
            return Err(UNKNOWN);
        }
        current(s, &live)?;
        data["draftReceipt"] = stamp(r, kind, s);
        Ok(data)
    }

    /// Check both sides of the local view in one turn. Never retain text,
    /// update preferences, stop a capture or invoke another application here.
    pub fn draft_check(&self, s: &Session, r: &Value, live: impl Fn() -> bool) -> Result<Value> {
        if s.private_context() || s.store.settings()?.0 != s.revision {
            return Ok(json!({"protected":true}));
        }
        if r["type"] != "draft_check" {
            return Err(STALE);
        }
        let kind = r["operation"].as_str().ok_or(STALE)?;
        // Manual typing is optimistic. Read the current text on a conflict,
        // without treating an observed value as a receipt for a manual edit.
        let request = if kind == "draft" {
            if decimal(&r["editorView"])? != s.view {
                return Err(STALE);
            }
            decimal(&r["turn"])?;
            None
        } else {
            Some(identity(s, r, kind)?)
        };
        current(s, &live)?;
        let mut reply = s.draft_snapshot();
        reply["turn"] = r["turn"].clone();
        reply["operation"] = r["operation"].clone();
        reply["state"] = self.state();
        if request.is_some_and(|request| self.edits.confirms(request, version(s))) {
            reply["draftReceipt"] = stamp(r, kind, s);
        }
        if !live() {
            return Err(STALE);
        }
        Ok(reply)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::tests::fixture;

    fn envelope(s: &Session, kind: &str, turn: u64) -> Value {
        json!({"type":kind,"editorView":s.view.to_string(),"revision":s.revision,"before":s.scratch,"edit":s.edit.to_string(),
            "turn":turn.to_string(),"confirmed":true})
    }
    fn query(r: &Value) -> Value {
        json!({"type":"draft_check","editorView":r["editorView"],"revision":r["revision"],"edit":r["edit"],
            "operation":r["type"],"turn":r["turn"]})
    }
    fn apply(m: &mut Media, s: &mut Session, r: &Value) -> Result<Value> {
        dispatch(m, s, r, || true)
    }
    fn dispatch(
        m: &mut Media,
        s: &mut Session,
        r: &Value,
        live: impl Fn() -> bool,
    ) -> Result<Value> {
        let permit = m.reserve_draft(s, r)?.ok_or(STALE)?;
        m.draft_action(s, r, permit, live, |_| panic!("unexpected service"))
    }
    fn read(m: &Media, s: &Session, r: &Value) -> Result<Value> {
        m.draft_check(s, &query(r), || true)
    }
    fn finished(m: &mut Media, s: &Session, text: &str) -> Result<String> {
        let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
        m.complete(
            s,
            Reply {
                job: job.clone(),
                attempt: 1,
                answer: Ok((text.into(), Measurement::default())),
            },
        );
        Ok(job)
    }
    fn take(m: &mut Media, s: &Session) -> Result<Value> {
        let job = finished(m, s, "合成甲")?;
        let mut r = envelope(s, "voice_adopt", 1);
        r["job"] = json!(job);
        r["expected"] = json!("合成甲");
        r["attempt"] = json!(1);
        r["from"] = json!("1");
        r["to"] = json!("1");
        r["move"] = json!(false);
        Ok(r)
    }

    #[test]
    fn clear_after_an_identical_edit_is_refused_before_taking_the_undo_entry() -> Result<()> {
        fixture(|m, s| {
            s.replace_draft("A".into(), false)?;
            let stale = envelope(s, "clear_draft", 1);
            s.replace_draft("A and X".into(), true)?;
            assert!(apply(m, s, &stale).is_err());
            assert_eq!(s.scratch, "A and X");
            s.replace_draft("A".into(), true)?;
            let mut later = stale.clone();
            later["turn"] = json!("2");
            assert!(apply(m, s, &later).is_err());
            let edit = s.edit;
            let mut wrong = envelope(s, "clear_draft", 3);
            wrong["before"] = json!("B");
            assert!(apply(m, s, &wrong).is_err());
            let denied = envelope(s, "clear_draft", 4);
            assert!(dispatch(m, s, &denied, || false).is_err());
            assert!(apply(m, s, &denied).is_err());
            assert_eq!(s.edit, edit);
            assert_eq!(s.scratch, "A");
            assert_eq!(s.draft_snapshot()["undo"], true);
            let undo = envelope(s, "undo_draft", 5);
            apply(m, s, &undo)?;
            assert_eq!(s.scratch, "A and X");
            Ok(())
        })
    }

    #[test]
    fn explicit_clear_is_local_final_and_observable_after_a_lost_reply() -> Result<()> {
        fixture(|m, s| {
            let job = finished(m, s, "synthetic take")?;
            s.replace_draft("first".into(), false)?;
            s.replace_draft("A🪶X".into(), true)?;
            let clear = envelope(s, "clear_draft", 1);
            let edit = s.edit;
            drop(apply(m, s, &clear)?);
            assert_eq!(s.edit, edit + 1);
            assert!(s.scratch.is_empty() && m.slots.iter().any(|v| v.job == job));
            assert!(apply(m, s, &clear).is_err());
            let mut other = query(&clear);
            other["operation"] = json!("voice_group_adopt");
            assert!(m.draft_check(s, &other, || true)?["draftReceipt"].is_null());
            for _ in 0..2 {
                let proof = read(m, s, &clear)?;
                assert_eq!(proof["draftReceipt"]["operation"], "clear_draft");
                assert_eq!(proof["draft"], "");
                assert_eq!(proof["undo"], false);
            }
            for (turn, kind) in [(2, "clear_draft"), (3, "undo_draft")] {
                let denied = envelope(s, kind, turn);
                assert!(apply(m, s, &denied).is_err());
            }
            assert_eq!(s.edit, edit + 1);
            s.replace_draft("new input".into(), false)?;
            assert!(read(m, s, &clear)?["draftReceipt"].is_null());
            assert!(apply(m, s, &clear).is_err());
            assert_eq!(s.scratch, "new input");
            Ok(())
        })
    }

    #[test]
    fn single_attempt_is_bound_to_reviewed_job_text_and_destination() -> Result<()> {
        fixture(|m, s| {
            let mut original = take(m, s)?;
            let mut turn = 0;
            for (key, value) in [
                ("confirmed", json!(false)),
                ("job", json!("other")),
                ("expected", json!("合成乙")),
                ("attempt", json!(2)),
                ("move", json!(true)),
                ("from", json!("2")),
                ("to", json!("2")),
                ("to", json!(1)),
                ("to", json!("01")),
                ("edit", json!(1)),
                ("before", json!("other")),
                ("turn", json!("0")),
                ("turn", json!(1)),
                ("turn", json!("01")),
                ("turn", json!("18446744073709551616")),
                ("revision", json!(s.revision + 1)),
            ] {
                turn += 1;
                let mut r = original.clone();
                r["turn"] = json!(turn.to_string());
                r[key] = value;
                assert!(apply(m, s, &r).is_err(), "{key}");
                assert!(s.scratch.is_empty() && !m.slots[0].adopted);
            }
            original["turn"] = json!((turn + 1).to_string());
            assert!(dispatch(m, s, &original, || false).is_err());
            assert!(apply(m, s, &original).is_err());
            original["turn"] = json!((turn + 2).to_string());
            let saved = apply(m, s, &original)?;
            assert!(!saved["draftReceipt"].to_string().contains("合成"));
            assert_eq!(saved["text"], "合成甲");
            assert_eq!(saved["draftReceipt"]["operation"], "voice_adopt");
            assert!(apply(m, s, &original).is_err());
            let now = read(m, s, &original)?;
            assert_eq!(now["draftReceipt"], saved["draftReceipt"]);
            assert_eq!(now["state"]["rows"][0]["adopted"], true);
            assert_eq!(now["draft"], "合成甲");
            let mut wrong = query(&original);
            wrong["operation"] = json!("undo_draft");
            assert!(m.draft_check(s, &wrong, || true)?["draftReceipt"].is_null());
            wrong["turn"] = json!("01");
            assert!(m.draft_check(s, &wrong, || true).is_err());
            s.replace_draft("合成甲".into(), false)?;
            assert!(read(m, s, &original)?["draftReceipt"].is_null());
            Ok(())
        })
    }

    #[test]
    fn sealed_batch_and_one_undo_survive_lost_replies_without_reapplying() -> Result<()> {
        fixture(|m, s| {
            s.replace_draft("开头".into(), false)?;
            m.group = Some("group".into());
            let a = finished(m, s, "先")?;
            let b = finished(m, s, "后")?;
            m.close_group();
            let mut r = envelope(s, "voice_group_adopt", 1);
            r["group"] = json!("group");
            r["jobs"] = json!([a, b]);
            r["words"] = json!(["先", "后"]);
            r["to"] = json!("1");
            r["attempts"] = json!([1, 2]);
            assert!(apply(m, s, &r).is_err());
            r["attempts"] = json!([1, 1]);
            assert!(apply(m, s, &r).is_err());
            r["turn"] = json!("2");
            let calls = std::cell::Cell::new(0);
            let live = || {
                calls.set(calls.get() + 1);
                calls.get() <= 2
            };
            // The editor changed but its reply can no longer reach the old view.
            assert!(dispatch(m, s, &r, live).is_err());
            assert_eq!(s.scratch, "开头\n先\n后");
            let after = s.edit;
            for _ in 0..3 {
                let new = read(m, s, &r)?;
                assert!(new["draftReceipt"].is_object());
                assert!(new["state"]["rows"].as_array().is_some_and(
                    |rows| rows.len() == 2 && rows.iter().all(|v| v["adopted"] == true)
                ));
                assert!(apply(m, s, &r).is_err());
                assert_eq!(s.edit, after);
            }
            let undo = envelope(s, "undo_draft", 3);
            let _lost = apply(m, s, &undo)?;
            let now = read(m, s, &undo)?;
            assert!(now["draftReceipt"].is_object());
            assert_eq!(now["draft"], "开头");
            assert_eq!(now["undo"], false);
            assert!(read(m, s, &r)?["draftReceipt"].is_null());
            assert!(apply(m, s, &undo).is_err());
            assert!(m.slots.iter().all(|v| v.adopted));
            Ok(())
        })
    }

    #[test]
    fn correction_and_undo_preserve_the_selected_copy_of_repeated_text() -> Result<()> {
        fixture(|m, s| {
            let mut prefs = s.preferences.clone();
            prefs
                .dictionaries
                .get_mut(&prefs.dictionary)
                .ok_or("terms")?
                .push(moteshift::config::Term {
                    source: "别发布".into(),
                    replacement: "发布".into(),
                });
            s.store.save(s.revision, &prefs)?;
            s.snapshot()?;
            s.replace_draft("别发布🪶别发布".into(), false)?;
            let span = json!({"text":"别发布","start":5,"end":8,"selected":true,"revision":s.revision,"edit":s.edit.to_string()});
            let proposal = s.handle(&json!({"type":"correct","span":span}))?;
            let mut r = envelope(s, "correct_apply", 1);
            r["token"] = proposal["token"].clone();
            r["proposed"] = proposal["text"].clone();
            r["reviewed"] = json!(["negative"]);
            r["span"] = span;
            let _lost = apply(m, s, &r)?;
            let now = read(m, s, &r)?;
            assert_eq!(now["draft"], "别发布🪶发布");
            assert_eq!(
                now["restoredSelection"],
                json!({"edit":s.edit.to_string(),"start":5,"end":7})
            );
            let undo = envelope(s, "undo_draft", 2);
            apply(m, s, &undo)?;
            let again = read(m, s, &undo)?;
            assert_eq!(again["draft"], "别发布🪶别发布");
            assert_eq!(
                again["restoredSelection"],
                json!({"edit":s.edit.to_string(),"start":5,"end":8})
            );
            Ok(())
        })
    }
    #[test]
    fn refused_future_edit_and_retired_view_never_gain_a_second_opportunity() -> Result<()> {
        fixture(|m, s| {
            let mut future = take(m, s)?;
            future["edit"] = json!((s.edit + 1).to_string());
            future["before"] = json!("手动");
            assert!(apply(m, s, &future).is_err());
            s.replace_draft("手动".into(), true)?;
            assert!(apply(m, s, &future).is_err());
            let old = envelope(s, "undo_draft", 2);
            assert!(dispatch(m, s, &old, || false).is_err());
            let before = s.edit;
            s.end_view();
            assert!(apply(m, s, &old).is_err());
            assert_eq!(s.edit, before);
            let new = envelope(s, "undo_draft", 2);
            apply(m, s, &new)?;
            assert!(read(m, s, &old).is_err());
            assert!(read(m, s, &new)?["draftReceipt"].is_object());
            assert_eq!(s.scratch, "");
            Ok(())
        })
    }

    #[test]
    fn repeated_messages_are_inert_before_any_interruption_or_exclusivity_check() -> Result<()> {
        fixture(|m, s| {
            let incoming = DraftIngress::default();
            let r = take(m, s)?;
            assert!(!incoming.allows(&r));
            incoming.published(&json!({"data":s.snapshot()?}));
            assert!(incoming.allows(&r));
            let ime = json!({"type":"ime_begin","confirmed":true,"revision":s.revision,
                "edit":s.edit.to_string(),"destination":"1"});
            let prompt = m.manual_input(s, &ime)?;
            assert!(m.reserve_draft(s, &r).is_err());
            m.dismiss_input(&prompt);
            assert!(!m.has_input());
            let gate = m.gate.arm(m.gate.epoch(), "new-work", "@history");
            if incoming.allows(&r) {
                m.gate.incoming(&r);
            }
            assert!(!gate.stopped());
            assert!(m.reserve_draft(s, &r).is_err());
            let mut fresh = r.clone();
            fresh["turn"] = json!("2");
            assert!(incoming.allows(&fresh));
            m.gate.incoming(&fresh);
            assert!(gate.stopped());
            apply(m, s, &fresh)?;
            assert!(incoming.allows(&query(&fresh)));
            assert!(incoming.allows(&json!({"type":"lock"})));
            let mark = json!({"editorView":s.view.to_string(),"marker":"1","active":true});
            assert!(incoming.mark(&mark));
            assert!(incoming.pending(s.view));
            let stale = json!({"editorView":s.view.to_string(),"marker":"1","active":false});
            assert!(!incoming.mark(&stale));
            assert!(incoming.pending(s.view));
            let mut retired = stale.clone();
            retired["marker"] = json!("2");
            assert!(!incoming.mark(&retired));
            assert!(!incoming.pending(s.view));
            let old_input = envelope(s, "draft", 3);
            assert!(incoming.allows(&old_input));
            assert!(!incoming.allows(&old_input));
            let another = DraftIngress::default();
            s.handle(&json!({"type":"emergency"}))?;
            incoming.published(&json!({"data":s.snapshot()?}));
            assert!(!incoming.allows(&old_input) && !s.draft_origin(&old_input));
            assert!(incoming.allows(&envelope(s, "draft", 1)));
            assert!(!incoming.mark(&mark));
            assert!(!incoming.pending(s.view));
            another.published(&json!({"data":s.snapshot()?}));
            assert!(!another.allows(&fresh));
            assert!(another.allows(&envelope(s, "undo_draft", 1)));
            Ok(())
        })
    }

    #[test]
    fn passive_read_preserves_other_work_and_retires_protected_or_old_views() -> Result<()> {
        fixture(|m, s| {
            let r = take(m, s)?;
            apply(m, s, &r)?;
            m.group = Some("still-open".into());
            let edit = s.edit;
            assert!(m.draft_check(s, &query(&r), || false).is_err());
            assert!(read(m, s, &r)?["draftReceipt"].is_object());
            assert_eq!(m.group.as_deref(), Some("still-open"));
            assert_eq!(edit, s.edit);
            s.end_view();
            assert!(read(m, s, &r).is_err());
            for (locked, sensitive) in [(true, false), (false, true)] {
                s.locked = locked;
                s.sensitive = sensitive;
                assert_eq!(read(m, s, &r)?, json!({"protected":true}));
            }
            s.sensitive = false;
            let mut prefs = s.preferences.clone();
            prefs.private_apps.push("Other".into());
            s.store.save(s.revision, &prefs)?;
            assert_eq!(read(m, s, &r)?, json!({"protected":true}));
            Ok(())
        })
    }
}
