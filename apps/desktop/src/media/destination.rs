//! Optional local return destination. No external field is assumed to have
//! atomic edit semantics. Only explicit copy and window placement are offered.
use super::*;
use crate::targets::{Inventory, Local};

const STALE: &str = "目标、选区或编辑内容已变化，请重新核对";
const BUSY: &str = "请先完成收音和正在进行的操作";
const LOCAL: &str = "轻遥草稿";

#[derive(Clone)]
pub(super) struct Origin {
    number: u64,
    label: String,
}
impl Origin {
    pub(super) fn redact(&mut self) {
        if self.label != LOCAL {
            self.label = format!("已解除的本机窗口 · {}", self.number);
        }
    }
    pub(super) fn number(&self) -> u64 {
        self.number
    }
    pub(super) fn tag(&self) -> String {
        self.number.to_string()
    }
    pub(super) fn caption(&self) -> &str {
        &self.label
    }
}
struct Review {
    credential: String,
    permit: Arc<Permit>,
    route: u64,
    epoch: u64,
    view: u64,
    revision: u64,
    edit: u64,
    until: Instant,
    span: Option<Scope>,
}

pub(super) struct Destination {
    version: u64,
    list: Option<Inventory>,
    pinned: Option<Local>,
    review: Option<Review>,
}
impl Default for Destination {
    fn default() -> Self {
        Self {
            version: 1,
            list: None,
            pinned: None,
            review: None,
        }
    }
}
impl Destination {
    pub(super) fn origin(&self) -> Origin {
        Origin {
            number: self.version,
            label: self
                .pinned
                .as_ref()
                .map_or_else(|| LOCAL.into(), Local::label),
        }
    }
    pub(super) fn summary(&self) -> Value {
        json!({"tag":self.version.to_string(),"bound":self.pinned.as_ref().map(Local::summary),
            "picker":self.list.is_some(),"pending":self.review.is_some()})
    }
    pub(super) fn deadline(&self) -> Option<Instant> {
        [
            self.list.as_ref().map(|v| v.until),
            self.pinned.as_ref().map(Local::expires),
            self.review.as_ref().map(|v| v.until),
        ]
        .into_iter()
        .flatten()
        .min()
    }
    pub(super) fn pending(&self) -> bool {
        self.list.is_some() || self.review.is_some()
    }
    pub(super) fn dismiss(&mut self) {
        self.list = None;
        self.review = None;
    }
    pub(super) fn invalidate(&mut self) {
        self.dismiss();
        if self.pinned.take().is_some() {
            self.version = self.version.saturating_add(1);
        }
    }
    pub(super) fn bound(&self) -> bool {
        self.pinned.is_some()
    }
    fn bind(&mut self, target: Local) -> Result<()> {
        if self.pinned.is_some() || self.version >= u64::MAX - 1 {
            return Err(STALE);
        }
        self.version += 1;
        self.pinned = Some(target);
        self.dismiss();
        Ok(())
    }
    fn prepare(&mut self, s: &Session, r: &Value, epoch: u64, gate: &Gate) -> Result<Value> {
        self.review = None;
        let pin = self.pinned.as_ref().ok_or(STALE)?;
        let expires = pin.expires().min(Instant::now() + Duration::from_secs(25));
        if expires <= Instant::now() {
            return Err(STALE);
        }
        let span = if r["copy"].as_bool().ok_or(STALE)? {
            Some(Scope::local(s, &r["span"])?)
        } else {
            None
        };
        let text = span.as_ref().map(|v| v.fragment(s)).transpose()?;
        let credential = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let reply = json!({"token":credential,"destination":pin.summary(),"text":text,
            "selected":span.as_ref().map(Scope::summary)});
        let permit = gate.arm(epoch, &credential, "@return-window");
        if permit.stopped() {
            return Err(STALE);
        }
        self.review = Some(Review {
            credential,
            permit,
            epoch,
            view: s.view,
            revision: s.revision,
            edit: s.edit,
            route: self.version,
            until: expires,
            span,
        });
        Ok(reply)
    }
    fn accept(&mut self, s: &Session, r: &Value, epoch: u64) -> Result<Review> {
        let review = self.review.take().ok_or(STALE)?;
        if s.private_context()
            || review.permit.stopped()
            || r["confirmed"] != true
            || r["token"] != review.credential
            || review.until <= Instant::now()
            || review.route != self.version
            || review.revision != s.revision
            || review.epoch != epoch
            || s.view != review.view
            || review.edit != s.edit
            || self.pinned.is_none()
            || r["copy"] != review.span.is_some()
        {
            return Err(STALE);
        }
        if let Some(expected) = &review.span
            && Scope::local(s, &r["span"])? != *expected
        {
            return Err(STALE);
        }
        Ok(review)
    }
    pub(super) fn permits_move(&self, segment: &Segment, r: &Value, text: &str, edit: u64) -> bool {
        segment.origin.number == self.version
            || (r["move"] == true
                && r["confirmed"] == true
                && r["move_edit"].as_str().and_then(|v| v.parse::<u64>().ok()) == Some(edit)
                && r["from"] == segment.origin.tag()
                && r["to"].as_str().and_then(|n| n.parse::<u64>().ok()) == Some(self.version)
                && r["expected"] == text)
    }
}

impl Media {
    pub(super) fn check_pin(&mut self, s: &Session) -> Result<()> {
        if self
            .destination
            .pinned
            .as_ref()
            .is_some_and(|pin| !pin.valid(s))
        {
            self.leave_destination(s);
            return Err("原窗口已变化，去向已解除。草稿还在轻遥。");
        }
        Ok(())
    }
    pub fn destination_active(&self) -> bool {
        self.destination.bound() || self.destination.pending()
    }
    pub fn leave_destination(&mut self, s: &Session) {
        if self.destination.bound() {
            self.close_group();
            self.preview = None;
            self.destination.invalidate();
            self.book.focus(Self::identify(s, self.destination.version));
        } else {
            self.destination.dismiss();
        }
    }
    pub(super) fn expire_destination(&mut self, s: &Session) {
        let now = Instant::now();
        let d = &mut self.destination;
        if d.list.as_ref().is_some_and(|v| v.until <= now) {
            d.list = None;
        }
        if d.review.as_ref().is_some_and(|v| v.until <= now) {
            d.review = None;
        }
        if d.pinned.as_ref().is_some_and(|v| v.expires() <= now) {
            self.leave_destination(s);
        }
    }
    pub(super) fn destination_number(&self) -> u64 {
        self.destination.version
    }
    pub(super) fn destination_request(&mut self, s: &Session, r: &Value) -> Result<Value> {
        let cmd = r["type"].as_str().ok_or(STALE)?;
        if cmd == "destination_cancel" {
            let d = &mut self.destination;
            if d.list.as_ref().is_some_and(|v| v.matches(&r["list"])) {
                d.list = None;
            }
            if d.review
                .as_ref()
                .is_some_and(|v| r["token"] == v.credential)
            {
                d.review = None;
            }
            // The bind may have completed while the picker was being dismissed.
            // Only retire that exact binding. Never echo transcripts on cancel.
            if d.pinned
                .as_ref()
                .is_some_and(|v| v.matches_picker(&r["list"]))
            {
                self.leave_destination(s);
            }
            return Ok(Value::Null);
        }
        Self::require_front(s)?;
        if self.capture.is_some() || !self.workers.is_empty() {
            return Err(BUSY);
        }
        if r["revision"] != s.revision
            || s.store.settings()?.0 != s.revision
            || r["tag"].as_str().and_then(|n| n.parse::<u64>().ok())
                != Some(self.destination.version)
            || r["edit"].as_str().and_then(|n| n.parse::<u64>().ok()) != Some(s.edit)
            || self.entered != self.gate.epoch()
        {
            return Err(STALE);
        }
        match cmd {
            "destination_list" if r["confirmed"] == true && !self.destination.bound() => {
                self.destination.dismiss();
                let list = Inventory::query(s)?;
                let result = list.view();
                self.destination.list = Some(list);
                Ok(result)
            }
            "destination_bind" if r["confirmed"] == true => {
                let list = self.destination.list.take().ok_or(STALE)?;
                let pin = list.bind(s, r)?;
                Self::require_front(s)?;
                if self.gate.epoch() != self.entered {
                    return Err(STALE);
                }
                self.close_group();
                self.preview = None;
                self.destination.bind(pin)?;
                self.book.focus(Self::identify(s, self.destination.version));
                Ok(self.state())
            }
            "destination_clear" if r["confirmed"] == true => {
                self.leave_destination(s);
                Ok(self.state())
            }
            "destination_preview" => {
                self.check_pin(s)?;
                self.destination.prepare(s, r, self.entered, &self.gate)
            }
            "destination_return" => {
                let review = self.destination.accept(s, r, self.entered)?;
                self.check_pin(s)?;
                let target = self.destination.pinned.as_ref().ok_or(STALE)?;
                if review.permit.stopped() || s.store.settings()?.0 != s.revision {
                    return Err(STALE);
                }
                Self::require_front(s)?;
                let epoch = review.epoch;
                let until = review.until;
                if until <= Instant::now() || self.gate.epoch() != epoch {
                    return Err(STALE);
                }
                let copied = if let Some(span) = &review.span {
                    let text = span.fragment(s)?;
                    let gate = self.gate.clone();
                    let data = json!({"type":"targetCopy","text":text}).to_string();
                    let permit = review.permit.clone();
                    let response = moteshift_platform::guarded(&data, move || {
                        if permit.stopped() {
                            return false;
                        }
                        gate.epoch() == epoch && Instant::now() < until
                    });
                    if !response.is_ok_and(|raw| {
                        serde_json::from_str::<Value>(&raw).is_ok_and(|v| v["ok"] == true)
                    }) {
                        return Err("复制结果未确认，未切窗。请先核对剪贴板。");
                    }
                    true
                } else {
                    false
                };
                let gate = self.gate.clone();
                let requested = target.raise(s, move || {
                    !review.permit.stopped() && gate.epoch() == epoch && Instant::now() < until
                });
                self.leave_destination(s);
                let message = match (copied, requested) {
                    (true, true) => "已复制，已请求置顶。请在目标窗口核对后手动粘贴。",
                    (true, false) => "已复制，但未确认窗口切换。请自行核对目标。",
                    (false, true) => "已请求置顶，未复制或输入文字。",
                    (false, false) => "系统未确认置顶，未复制或输入文字。",
                };
                Ok(json!({"state":self.state(),"message":message}))
            }
            _ => Err(STALE),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    fn span(s: &Session) -> Value {
        json!({"edit":s.edit.to_string(),"revision":s.revision,"selected":true,"start":2,"end":4,"text":"目标"})
    }
    #[test]
    fn cancellation_never_returns_recognized_content_or_window_metadata() -> Result<()> {
        fixture(|m, s| {
            m.destination.bind(Local::example("synthetic-editor"))?;
            let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            m.complete(
                s,
                Reply {
                    job,
                    attempt: 1,
                    answer: Ok(("synthetic-transcript".into(), Measurement::default())),
                },
            );
            assert!(m.state().to_string().contains("synthetic-transcript"));
            let review = m
                .destination
                .prepare(s, &json!({"copy":false}), 0, &m.gate)?;
            s.handle(&json!({"type":"lock"}))?;
            for token in [json!("wrong"), Value::Null, review["token"].clone()] {
                let cmd = json!({"type":"destination_cancel","token":token});
                let answer = m.handle(s, &cmd, |_| panic!("no external call"))?;
                assert_eq!(answer, Some(Value::Null));
            }
            assert!(!m.destination.pending());
            s.tray_unlock()?;
            s.handle(&json!({"type":"private","enabled":true}))?;
            assert_eq!(
                m.handle(s, &json!({"type":"destination_cancel"}), |_| {})?,
                Some(Value::Null)
            );
            Ok(())
        })
    }

    #[test]
    fn a_released_picker_allows_reviewing_the_old_segment_again() -> Result<()> {
        fixture(|m, s| {
            let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            let packet = json!({"packets":1,"held_us":40000,"first_us":17000,"last_us":17000,"max_gap_us":null});
            let slot = &mut m.slots[0];
            slot.observe_audio(480, &packet);
            slot.seal_input(s)?;
            m.workers.insert((job.clone(), 1), slot.token.clone());
            m.complete(
                s,
                Reply {
                    job: job.clone(),
                    attempt: 1,
                    answer: Ok(("draft".into(), Measurement::default())),
                },
            );
            assert_eq!(m.state()["rows"][0]["time"]["arrivals"], packet);
            let old = m.state()["destination"]["tag"].clone();
            m.destination.bind(Local::example("old"))?;
            m.book.focus(Media::identify(s, m.destination_number()));
            m.handle(
                s,
                &json!({"type":"destination_cancel","list":"picker-old"}),
                |_| {},
            )?;
            let now = m.state();
            assert_eq!(now["rows"][0]["moved"], true);
            assert!(now["rows"][0]["time"]["arrivals"].is_null());
            let mut r = json!({"type":"voice_adopt","job":job,"before":"","expected":"draft","confirmed":true,
                "from":old,"to":old,"move":true,"move_edit":s.edit.to_string()});
            assert!(m.handle(s, &r, |_| {}).is_err());
            r["to"] = now["destination"]["tag"].clone();
            m.handle(s, &r, |_| {})?;
            assert_eq!(s.scratch, "draft");
            Ok(())
        })
    }

    #[test]
    fn delayed_picker_cancellation_cannot_release_a_newer_binding() -> Result<()> {
        fixture(|m, s| {
            let stop = json!({"type":"destination_cancel","list":"picker-old"});
            m.destination.bind(Local::example("old"))?;
            let before = m.destination_number();
            assert_eq!(m.handle(s, &stop, |_| {})?, Some(Value::Null));
            assert!(!m.destination_active() && m.destination_number() > before);
            m.destination.bind(Local::example("new"))?;
            let later = m.destination_number();
            assert_eq!(m.handle(s, &stop, |_| {})?, Some(Value::Null));
            assert!(m.destination_active() && m.destination_number() == later);
            Ok(())
        })
    }

    #[test]
    fn stale_destination_and_cancel_retire_all_local_permits() -> Result<()> {
        fixture(|m, s| {
            m.destination.bind(Local::example("owner"))?;
            let rev = m.destination_number();
            let preview = m
                .destination
                .prepare(s, &json!({"copy":false}), 0, &m.gate)?;
            let approve = json!({"confirmed":true,"token":preview["token"],"copy":false});
            let taken = m.destination.accept(s, &approve, 0)?;
            m.gate
                .incoming(&json!({"type":"destination_cancel","token":"wrong"}));
            assert!(!taken.permit.stopped());
            m.gate
                .incoming(&json!({"type":"destination_cancel","token":preview["token"]}));
            assert!(taken.permit.stopped());
            assert!(m.check_pin(s).is_err());
            assert!(!m.destination_active() && rev != m.destination_number());
            Ok(())
        })
    }
    #[test]
    fn private_app_list_change_clears_old_target_material_only_after_acknowledgement() -> Result<()>
    {
        fixture(|m, s| {
            m.destination.bind(Local::example("owner"))?;
            let id = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            m.complete(
                s,
                Reply {
                    job: id,
                    attempt: 1,
                    answer: Ok(("old word".into(), Measurement::default())),
                },
            );
            s.replace_draft("old phrase".into(), true)?;
            let mut p = s.preferences.clone();
            p.private_apps = vec!["owner".into()];
            let mut request = json!({"type":"save","revision":s.revision,"preferences":p});
            assert!(m.handle(s, &request, |_| {}).is_err());
            assert_eq!(m.slots.len(), 1);
            assert_eq!(s.scratch, "old phrase");
            request["clear_session"] = json!(true);
            request["editorView"] = json!(s.view.to_string());
            request["edit"] = json!(s.edit.to_string());
            // Returning to identical text still has a different edit number.
            s.replace_draft("new phrase".into(), true)?;
            s.replace_draft("old phrase".into(), true)?;
            for (key, wrong) in [
                ("edit", request["edit"].clone()),
                ("editorView", json!((s.view + 1).to_string())),
                ("revision", json!(s.revision + 1)),
                ("clear_session", json!(false)),
            ] {
                let mut stale = request.clone();
                stale["edit"] = json!(s.edit.to_string());
                stale[key] = wrong;
                assert!(m.handle(s, &stale, |_| {}).is_err());
                assert!(m.destination_active() && s.snapshot()?["undo"] == true);
                assert_eq!(m.slots.len(), 1);
                assert_eq!(s.scratch, "old phrase");
                assert_eq!(s.store.settings()?.0, s.revision);
            }
            request["edit"] = json!(s.edit.to_string());
            let reply = m.handle(s, &request, |_| {})?.ok_or(STALE)?;
            assert_eq!(reply["draft"], "");
            assert!(m.slots.is_empty() && !m.destination_active() && s.scratch.is_empty());
            Ok(())
        })
    }
    #[test]
    fn return_needs_an_unchanged_selection_and_a_fresh_physical_context() -> Result<()> {
        fixture(|m, s| {
            s.replace_draft("前文目标后文".into(), false)?;
            m.destination.bind(Local::example("editor"))?;
            let review = json!({"copy":true,"span":span(s)});
            let p = m.destination.prepare(s, &review, 0, &m.gate)?;
            assert_eq!(p["text"], "目标");
            assert!(!p.to_string().contains("前文"));
            let mut r = json!({"copy":true,"span":span(s),"token":p["token"],"confirmed":true});
            assert!(m.destination.accept(s, &r, 4).is_err());
            assert!(m.destination.accept(s, &r, 0).is_err());
            r["token"] = m.destination.prepare(s, &review, 0, &m.gate)?["token"].clone();
            r["span"]["start"] = json!(0);
            assert!(m.destination.accept(s, &r, 0).is_err());
            r["span"] = span(s);
            r["token"] = m.destination.prepare(s, &review, 0, &m.gate)?["token"].clone();
            assert!(m.destination.accept(s, &r, 0).is_ok());
            assert!(m.destination.accept(s, &r, 0).is_err());
            r["token"] = m.destination.prepare(s, &review, 0, &m.gate)?["token"].clone();
            s.replace_draft("前文目标后文".into(), false)?;
            assert!(m.destination.accept(s, &r, 0).is_err());
            assert!(
                m.destination_request(s, &json!({"type":"destination_list","confirmed":true}))
                    .is_err()
            );
            Ok(())
        })
    }
    #[test]
    fn old_audio_cannot_silently_move_into_a_reselected_destination() -> Result<()> {
        fixture(|m, s| {
            m.destination.bind(Local::example("editor"))?;
            let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            let first = m.slots[0].origin.tag();
            m.leave_destination(s);
            m.destination.bind(Local::example("editor"))?;
            let next = m.destination.origin().tag();
            assert_ne!(first, next);
            m.complete(
                s,
                Reply {
                    job: job.clone(),
                    attempt: 1,
                    answer: Ok(("text".into(), Measurement::default())),
                },
            );
            assert_eq!(m.state()["rows"][0]["moved"], true);
            let mut r = json!({"type":"voice_adopt","job":job,"before":"","expected":"text","confirmed":true});
            assert!(m.handle(s, &r, |_| {}).is_err());
            assert!(s.scratch.is_empty());
            r["from"] = json!(first);
            r["to"] = json!(next);
            r["move"] = json!(true);
            assert!(m.handle(s, &r, |_| {}).is_err());
            r["move_edit"] = json!(s.edit.to_string());
            r["expected"] = json!("stale");
            assert!(m.handle(s, &r, |_| {}).is_err());
            r["expected"] = json!("text");
            m.handle(s, &r, |_| {})?;
            assert_eq!(s.scratch, "text");
            assert!(m.handle(s, &r, |_| {}).is_err());
            Ok(())
        })
    }
}
