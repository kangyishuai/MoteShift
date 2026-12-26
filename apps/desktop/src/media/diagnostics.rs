//! A review owns the exact UTF-8 to export. Only fixed fields, counts and
//! intervals get here. No segment, host, task or settings object is serialized.
use super::*;

const EXPIRED: &str = "摘要已失效，请重新打开预览";
const REVIEW_FOR: Duration = Duration::from_secs(90);
const PAINT_FOR: Duration = Duration::from_secs(5);

struct Preview {
    device: Option<u64>,
    body: String,
    token: String,
    view: u64,
    config: u64,
    permit: Arc<Permit>,
    expires: Instant,
}

struct Draft {
    start: Instant,
    commit_ms: u64,
    acknowledgement_ms: Option<u64>,
    view: u64,
    edit: u64,
    receipt: Option<String>,
}

#[derive(Default)]
pub(super) struct Reports {
    preview: Option<Preview>,
    draft: Option<Draft>,
}

fn stats(values: impl Iterator<Item = Option<u64>>) -> Value {
    let mut values = values.flatten().collect::<Vec<_>>();
    if values.is_empty() {
        return Value::Null;
    }
    values.sort_unstable();
    let n = values.len();
    let median = values[(n - 1) / 2].midpoint(values[n / 2]);
    json!({"count":n,"median_ms":median,"max_ms":values[n-1]})
}

fn requests(items: &[Timing]) -> Value {
    let successful = || items.iter().filter_map(|t| t.transfer);
    json!({
        "connect":stats(successful().map(|m|m.connect_ms)),
        "to_headers":stats(successful().map(|m|Some(m.response_ms))),
        "response_body":stats(successful().map(|m|m.total_ms.checked_sub(m.response_ms))),
        "model_reported":stats(successful().map(|m|m.model_ms)),
        "total":stats(successful().map(|m|Some(m.total_ms)))
    })
}

impl Reports {
    pub(super) fn deadline(&self) -> Option<Instant> {
        self.preview.as_ref().map(|p| p.expires)
    }

    pub(super) fn expire(&mut self, s: &Session, gate: &Gate) {
        if self.preview.as_ref().is_some_and(|p| {
            p.view != s.view
                || p.config != s.revision
                || p.device.is_some_and(|d| !s.inventory.unchanged(d))
                || p.permit.stopped()
                || p.expires <= Instant::now()
                || s.private_context()
                || gate.epoch() == u64::MAX
        }) {
            self.preview = None;
        }
        if self
            .draft
            .as_ref()
            .is_some_and(|d| d.view != s.view || d.edit != s.edit || s.private_context())
        {
            self.draft = None;
        }
        if let Some(d) = &mut self.draft
            && d.start.elapsed() >= PAINT_FOR
        {
            d.receipt = None;
        }
    }

    fn consume(&mut self, s: &Session, r: &Value) -> Result<Preview> {
        let pending = self.preview.take().ok_or(EXPIRED)?;
        if r["token"] != pending.token
            || r["confirmed"] != true
            || r["preview"] != pending.body
            || pending.device.is_some_and(|d| !s.inventory.unchanged(d))
            || s.private_context()
            || pending.permit.stopped()
            || pending.expires <= Instant::now()
            || pending.view != s.view
            || pending.config != s.revision
            || s.store.settings()?.0 != pending.config
        {
            return Err(EXPIRED);
        }
        Ok(pending)
    }

    fn painted(&mut self, s: &Session, r: &Value) -> Result<Value> {
        let d = self.draft.as_mut().ok_or(EXPIRED)?;
        if d.receipt.is_none()
            || d.receipt.as_deref() != r["receipt"].as_str()
            || r["edit"].as_str().and_then(|n| n.parse::<u64>().ok()) != Some(d.edit)
            || d.view != s.view
            || d.edit != s.edit
            || d.start.elapsed() >= PAINT_FOR
            || s.private_context()
        {
            return Err(EXPIRED);
        }
        d.receipt = None;
        d.acknowledgement_ms = Some(d.start.elapsed().as_millis() as u64);
        Ok(Value::Null)
    }
}

impl Media {
    /// The UI may acknowledge a specific draft revision once. This measures
    /// through two local frame callbacks, not a physical display or another app.
    pub(super) fn adoption(&mut self, s: &Session, start: Instant) -> Value {
        let marker = local_ref().ok().map(|n| format!("{n:016x}"));
        self.reports.draft = Some(Draft {
            start,
            commit_ms: start.elapsed().as_millis() as u64,
            acknowledgement_ms: None,
            view: s.view,
            edit: s.edit,
            receipt: marker.clone(),
        });
        let mut state = self.draft_state(s);
        state["paint"] = json!(marker);
        state
    }

    fn measurements(&self) -> Value {
        let timings = |kind: &str| {
            self.slots
                .iter()
                .filter(|s| s.service.kind == kind)
                .map(|s| s.timing)
                .collect::<Vec<_>>()
        };
        let audio = timings("asr");
        let draft = self.reports.draft.as_ref();
        json!({
            "capture":{
                "ready":stats(audio.iter().map(|t|t.ready)),
                "request_to_first":stats(audio.iter().map(|t|t.first)),
                "press_to_first":stats(audio.iter().map(|t|t.first.zip(t.press).and_then(|(f,p)|f.checked_sub(p)))),
                "audio_length":stats(audio.iter().map(|t|t.duration)),
            },
            "recognition":requests(&audio),
            "rewrite":requests(&timings("llm")),
            "draft":{
                "commit_ms":draft.map(|d|d.commit_ms),
                "frame_ack_ms":draft.and_then(|d|d.acknowledgement_ms),
                "external_display_ms":Value::Null
            }
        })
    }

    fn prepare_report(&mut self, session: &mut Session) -> Result<Value> {
        self.reports.preview = None;
        if !session.testing {
            Self::require_front(session)?;
        }
        let mut info = session.handle(&json!({"type":"diagnostics"}))?;
        info["schema"] = json!(2);
        info["timings"] = self.measurements();
        self.arm_report(session, info, Instant::now() + REVIEW_FOR, None)
    }
    pub fn key_report(&mut self, s: &Session, sample: crate::keys::KeyReport) -> Result<Value> {
        self.reports.preview = None;
        if !s.testing {
            Self::require_front(s)?;
        }
        let (info, until, device) = sample.into_parts();
        if !s.inventory.unchanged(device) || s.private_context() {
            return Err(EXPIRED);
        }
        self.arm_report(s, info, until, Some(device))
    }
    fn arm_report(
        &mut self,
        session: &Session,
        info: Value,
        expires: Instant,
        device: Option<u64>,
    ) -> Result<Value> {
        if expires <= Instant::now() {
            return Err(EXPIRED);
        }
        let body = serde_json::to_string_pretty(&info).map_err(|_| "无法生成摘要")?;
        let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let permit = self.gate.arm(
            self.entered,
            &token,
            if device.is_some() {
                "@practice-report"
            } else {
                "@report"
            },
        );
        if permit.stopped() {
            return Err(EXPIRED);
        }
        let result = json!({"token":token,"preview":body,"remaining":expires.saturating_duration_since(Instant::now()).as_millis() as u64});
        self.reports.preview = Some(Preview {
            body,
            token,
            permit,
            view: session.view,
            config: session.revision,
            expires,
            device,
        });
        Ok(result)
    }

    pub(crate) fn report_action(&mut self, session: &mut Session, r: &Value) -> Result<Value> {
        match r["type"].as_str() {
            Some("diagnostic_drop") => {
                if self
                    .reports
                    .preview
                    .as_ref()
                    .is_some_and(|p| r["token"] == p.token)
                {
                    self.reports.preview = None;
                }
                Ok(Value::Null)
            }
            Some("diagnostic_preview") => self.prepare_report(session),
            Some("draft_painted") => self.reports.painted(session, r),
            Some("diagnostic_export") => {
                let job = self.reports.consume(session, r)?;
                Self::require_front(session)?;
                let changes = session.inventory.changes.clone();
                let request = json!({"type":"export","name":"report","text":job.body}).to_string();
                let response = moteshift_platform::guarded_export(&request, move || {
                    !job.permit.stopped()
                        && Instant::now() < job.expires
                        && job.device.is_none_or(|d| changes.matches(d))
                })?;
                let result: Value =
                    serde_json::from_str(&response).map_err(|_| "请核对导出文件")?;
                if result["cancelled"] == true {
                    return Ok(json!({"cancelled":true}));
                }
                if result["ok"] != true {
                    return Err("未确认摘要已保存，请核对目标文件");
                }
                Ok(json!({"ok":true}))
            }
            _ => Err(EXPIRED),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::fixture;
    use super::*;

    fn approve(v: &Value) -> Value {
        json!({"type":"diagnostic_export","token":v["token"],"preview":v["preview"],"confirmed":true})
    }

    #[test]
    fn practice_preview_has_its_own_source_and_gate() -> Result<()> {
        for case in 0..6 {
            fixture(|m, s| {
                let sample = crate::keys::sample_report(s)?;
                let preview = m.key_report(s, sample)?;
                let text = preview["preview"].as_str().ok_or("sample")?;
                let data: Value = serde_json::from_str(text).map_err(|_| "preview")?;
                assert_eq!(data["source"], "selected_hid");
                assert_eq!(data.as_object().map(serde_json::Map::len), Some(4));
                assert!(!text.contains("sensitive") && !text.contains("timings"));
                let mut cmd = approve(&preview);
                match case {
                    0 => {
                        assert_eq!(m.reports.consume(s, &cmd)?.body, text);
                    }
                    1 => cmd["preview"] = json!("another report"),
                    2 => {
                        s.inventory.changes.announce();
                    }
                    3 => m.gate.remote_change(),
                    4 => m.gate.incoming(&json!({"type":"practice_start"})),
                    _ => m
                        .gate
                        .incoming(&json!({"type":"diagnostic_drop","token":preview["token"]})),
                }
                assert!(m.reports.consume(s, &cmd).is_err());
                Ok(())
            })?;
        }
        Ok(())
    }
    #[test]
    fn same_take_arrivals_stay_out_of_the_actual_diagnostic_document() -> Result<()> {
        fixture(|m, s| {
            let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            let counts = json!({"packets":3,"held_us":100_000,"first_us":0,
                "last_us":179_999,"max_gap_us":90_000});
            let item = m.slots.first_mut().ok_or(EXPIRED)?;
            item.timing.press = Some(10);
            item.timing.first = Some(65);
            item.observe_audio(1440, &counts);
            item.seal_input(s)?;
            m.workers.insert((job.clone(), 1), item.token.clone());
            assert!(m.state()["rows"][0]["time"]["arrivals"].is_null());
            m.complete(
                s,
                Reply {
                    job: job.clone(),
                    attempt: 1,
                    answer: Ok(("synthetic-transcript".into(), Measurement::default())),
                },
            );
            let observations = m.state();
            let row = &observations["rows"][0];
            assert_eq!(row["readingSource"], true);
            assert_eq!(row["time"]["audio"], 45);
            assert_eq!(row["time"]["pressFrame"], 55);
            assert_eq!(row["time"]["arrivals"], counts);
            let data = m.prepare_report(s)?;
            let saved = m.reports.consume(s, &approve(&data))?;
            for word in [
                "synthetic-transcript",
                "arrivals",
                "packets",
                "first_us",
                "last_us",
                "max_gap_us",
                "held_us",
                &job,
            ] {
                assert!(!saved.body.contains(word), "{word}");
            }
            let report: Value = serde_json::from_str(&saved.body).map_err(|_| EXPIRED)?;
            assert_eq!(
                report["timings"]["capture"]["press_to_first"]["median_ms"],
                55
            );
            assert_eq!(
                report["timings"]["capture"]["audio_length"]["median_ms"],
                45
            );
            Ok(())
        })
    }

    #[test]
    fn only_fixed_measurements_enter_the_exact_export_bytes() -> Result<()> {
        fixture(|m, s| {
            s.replace_draft("synthetic-secret".into(), false)?;
            s.preferences.custom_prompt = "synthetic-prompt".into();
            let mut service = selected(s, "asr")?;
            service.name = "synthetic-name".into();
            service.url = "http://127.0.0.1:8123/private-path".into();
            let job = m.append(s, service, vec!["synthetic-hotword".into()], String::new())?;
            let item = m.slots.first_mut().ok_or(EXPIRED)?;
            item.timing.press = Some(10);
            item.timing.first = Some(65);
            item.timing.duration = Some(1250);
            m.complete(
                s,
                Reply {
                    job: job.clone(),
                    attempt: 1,
                    answer: Ok((
                        "transcript-marker".into(),
                        Measurement {
                            connect_ms: Some(6),
                            response_ms: 70,
                            total_ms: 110,
                            model_ms: Some(30),
                        },
                    )),
                },
            );
            let data = m.prepare_report(s)?;
            let body = data["preview"].as_str().ok_or(EXPIRED)?;
            for secret in [
                "synthetic-secret",
                "synthetic-prompt",
                "synthetic-name",
                "synthetic-hotword",
                "transcript-marker",
                "private-path",
                "127.0.0.1",
                &job,
                data["token"].as_str().ok_or(EXPIRED)?,
            ] {
                assert!(!body.contains(secret));
            }
            let v: Value = serde_json::from_str(body).map_err(|_| EXPIRED)?;
            let t = &v["timings"];
            assert_eq!(v["schema"], 2);
            assert_eq!(t["capture"]["press_to_first"]["median_ms"], 55);
            assert_eq!(t["recognition"]["connect"]["median_ms"], 6);
            assert_eq!(t["recognition"]["response_body"]["median_ms"], 40);
            assert_eq!(t["recognition"]["model_reported"]["median_ms"], 30);
            assert!(t["rewrite"]["total"].is_null() && t["draft"]["external_display_ms"].is_null());
            m.slots.clear();
            let r = approve(&data);
            let prepared = m.reports.consume(s, &r)?;
            assert_eq!(body.as_bytes(), prepared.body.as_bytes());
            assert!(m.reports.consume(s, &r).is_err());
            m.gate
                .incoming(&json!({"type":"diagnostic_drop","token":r["token"]}));
            assert!(prepared.permit.stopped());
            Ok(())
        })
    }

    #[test]
    fn report_intents_are_single_use_and_do_not_survive_context_changes() -> Result<()> {
        fixture(|m, s| {
            for case in [
                "token",
                "preview",
                "confirmed",
                "time",
                "window",
                "config",
                "lock",
                "private",
                "signal",
            ] {
                let mut r = approve(&m.prepare_report(s)?);
                match case {
                    "token" => r["token"] = json!("wrong"),
                    "preview" => r["preview"] = json!("synthetic-payload"),
                    "confirmed" => r["confirmed"] = json!(false),
                    "time" => m.reports.preview.as_mut().ok_or(EXPIRED)?.expires = Instant::now(),
                    "window" => s.end_view(),
                    "config" => s.revision += 1,
                    "lock" => s.locked = true,
                    "private" => s.sensitive = true,
                    _ => m.gate.incoming(&json!({"type":"emergency"})),
                }
                assert!(m.reports.consume(s, &r).is_err());
                assert!(m.reports.preview.is_none());
                s.locked = false;
                s.sensitive = false;
                s.revision = s.store.settings()?.0;
            }
            assert!(
                s.handle(&json!({"type":"diagnostics","export":true}))
                    .is_err()
            );
            Ok(())
        })
    }

    #[test]
    fn draft_ack_is_bound_to_one_editor_revision_and_never_means_external_display() -> Result<()> {
        fixture(|m, s| {
            s.replace_draft("example".into(), false)?;
            let result = m.adoption(s, Instant::now());
            let task =
                json!({"type":"draft_painted","receipt":result["paint"],"edit":result["edit"]});
            assert!(m.report_action(s, &task).is_ok());
            assert!(m.report_action(s, &task).is_err());
            let t = m.measurements();
            assert!(
                t["draft"]["frame_ack_ms"].is_number()
                    && t["draft"]["external_display_ms"].is_null()
            );
            let previous = m.adoption(s, Instant::now());
            s.replace_draft("example".into(), false)?;
            let old =
                json!({"type":"draft_painted","receipt":previous["paint"],"edit":previous["edit"]});
            assert!(m.handle(s, &old, |_| {}).is_err());
            assert!(m.measurements()["draft"]["frame_ack_ms"].is_null());
            let delayed = m.adoption(s, Instant::now() - Duration::from_secs(6));
            assert!(m.report_action(s,&json!({"type":"draft_painted","receipt":delayed["paint"],"edit":delayed["edit"]})).is_err());
            Ok(())
        })
    }

    #[test]
    fn ui_queue_delay_does_not_mask_the_interval_between_notifications() -> Result<()> {
        fixture(|m, s| {
            let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            m.capture = Some(job.clone());
            let start = Instant::now()
                .checked_sub(Duration::from_secs(1))
                .ok_or(EXPIRED)?;
            m.slots[0].started = start;
            for (phase, ms) in [
                ("ready", 50),
                ("starting", 250),
                ("listening", 650),
                ("listening", 900),
            ] {
                let input = json!({"type":"capture","phase":phase,"job":job});
                assert!(m.native_at(s, &input, start + Duration::from_millis(ms), |_| {})?);
            }
            let timings = m.measurements();
            assert_eq!(timings["capture"]["press_to_first"]["median_ms"], 400);
            assert_eq!(timings["capture"]["request_to_first"]["median_ms"], 650);
            Ok(())
        })
    }

    #[test]
    fn missing_and_zero_are_distinct_and_even_median_cannot_overflow() {
        assert_eq!(stats([None, None].into_iter()), Value::Null);
        let result = stats([Some(0), None, Some(3), Some(9), Some(8)].into_iter());
        assert_eq!(result, json!({"count":4,"median_ms":5,"max_ms":9}));
        assert_eq!(
            stats([Some(u64::MAX); 2].into_iter())["median_ms"],
            u64::MAX
        );
    }
}
