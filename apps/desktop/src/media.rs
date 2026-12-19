//! Local speech workspace. Audio never crosses into the WebView.
use crate::session::Session;
use base64::{Engine, engine::general_purpose::STANDARD};
use moteshift::{
    config::{Boundary, Service},
    services::{Cancel, Transfer},
    storage::{Result, local_ref},
    text,
};
use moteshift_core::draft::{Book, Mode, Target, Ticket};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant},
};

const MAX_SLOTS: usize = 16;
const KEEP: Duration = Duration::from_secs(300);

pub struct Reply {
    job: String,
    attempt: u32,
    answer: Result<String>,
}

enum Source {
    Audio {
        bytes: Arc<Vec<u8>>,
        hotwords: Vec<String>,
    },
    Rewrite {
        original: String,
        prompt: String,
    },
}
struct Segment {
    ticket: Ticket,
    job: String,
    revision: u64,
    service: Service,
    policy: Boundary,
    token: Cancel,
    attempt: u32,
    started: Instant,
    sample: Option<Arc<Vec<u8>>>,
    original: String,
    failure: Option<&'static str>,
    hints: Vec<String>,
    adopted: bool,
}

#[derive(Default)]
pub struct Media {
    book: Book,
    slots: Vec<Segment>,
    capture: Option<String>,
    label: String,
    phase: String,
    level: u64,
    battery: Option<(u8, Instant)>,
    workers: BTreeMap<(String, u32), Cancel>,
}

fn scoped(service: &Service) -> String {
    let bytes = format!("{}\n{}\n{}", service.id, service.kind, service.url);
    let digest = ring::digest::digest(&ring::digest::SHA256, bytes.as_bytes());
    digest.as_ref().iter().map(|s| format!("{s:02x}")).collect()
}
fn key(session: &Session, service: &Service) -> Result<Option<String>> {
    if session.testing {
        return Ok(None);
    }
    let data = session.call(json!({"type":"vaultGet","slot":scoped(service)}))?;
    if data["missing"] == true {
        return Ok(None);
    }
    Ok(Some(
        data["value"].as_str().ok_or("无法打开凭据")?.to_string(),
    ))
}

fn selected(session: &Session, kind: &str) -> Result<Service> {
    let prefs = &session.preferences;
    let id = prefs
        .selected
        .get(kind)
        .ok_or("请先在设置中选择对应的服务")?;
    let service = prefs
        .services
        .iter()
        .find(|s| &s.id == id && s.kind == kind)
        .ok_or("当前服务已移除")?;
    service.endpoint(prefs.boundary)?;
    Ok(service.clone())
}

impl Media {
    pub fn state(&self) -> Value {
        let rows:Vec<Value>=self.slots.iter().enumerate().map(|(i,s)|{
            let output=self.book.preview(s.ticket);
            let risk=output.map(|out|text::risks(&s.original,out)).unwrap_or_default();
            json!({"job":s.job,"order":i+1,"text":output,"original":s.original,"service":s.service.name,
                "risk":risk,"error":s.failure,"adopted":s.adopted,"capturing":self.capture.as_ref()==Some(&s.job),
                "retry":s.failure.is_some() && s.sample.is_some() && s.started.elapsed()<KEEP})
        }).collect();
        let battery = self
            .battery
            .filter(|(_, time)| time.elapsed() < Duration::from_secs(120))
            .map(|(v, _)| v);
        json!({"type":"voice","job":self.capture,"phase":if self.capture.is_none(){"idle"}else{&self.phase},
            "label":self.label,"level":self.level,"rows":rows,"battery":battery})
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.slots
            .iter()
            .filter_map(|s| {
                if self.capture.as_ref() == Some(&s.job) {
                    Some(s.started + Duration::from_secs(190))
                } else if s.sample.is_some() && s.failure.is_some() {
                    Some(s.started + KEEP)
                } else {
                    None
                }
            })
            .min()
    }
    pub fn expire(&mut self, session: &Session) {
        if let Some(job) = self.capture.clone()
            && self
                .slots
                .iter()
                .any(|s| s.job == job && s.started.elapsed() >= Duration::from_secs(190))
        {
            self.capture = None;
            self.remove(&job);
            self.label = "收音没有完成回执，已在本机停止".into();
            self.level = 0;
            let _ = session.call(json!({"type":"voice_cancel","job":job}));
        }
        for slot in &mut self.slots {
            if slot.failure.is_some() && slot.started.elapsed() >= KEEP {
                slot.sample = None;
            }
        }
    }
    pub fn needs_foreground(&self) -> bool {
        self.capture.is_some()
            || !self.workers.is_empty()
            || self.slots.iter().any(|s| s.sample.is_some())
    }

    fn require_front(session: &Session) -> Result<()> {
        if session.testing {
            return Err("自测模式不连接真实服务");
        }
        if session.sensitive
            || session.locked
            || session.preferences.private_apps.iter().any(|s| {
                matches!(
                    s.to_lowercase().as_str(),
                    "moteshift" | "moteshift-desktop" | "io.github.kangyishuai.moteshift" | "轻遥"
                )
            })
        {
            return Err("当前隐私设置禁止处理");
        }
        if session.call(json!({"type":"foreground"}))?["active"] != true {
            return Err("窗口已失焦");
        }
        Ok(())
    }

    fn remove(&mut self, job: &str) {
        if let Some(index) = self.slots.iter().position(|s| s.job == job) {
            let old = self.slots.remove(index);
            old.token.stop();
            self.book.discard(old.ticket.batch());
        }
    }
    pub fn stop(&mut self, session: &Session, clear: bool) {
        if let Some(job) = self.capture.take() {
            self.remove(&job);
        }
        for w in self.workers.values() {
            w.stop();
        }
        for slot in &mut self.slots {
            slot.token.stop();
            slot.sample = None;
            if self.book.preview(slot.ticket).is_none() {
                self.book.fail(slot.ticket);
                slot.failure = Some("已取消，未接纳后续结果");
            }
        }
        if clear {
            self.slots.clear();
            self.book = Book::default();
            self.battery = None;
        }
        self.level = 0;
        self.label = "已停止".into();
        let _ = session.call(json!({"type":"voice_cancel"}));
    }

    fn append(
        &mut self,
        session: &Session,
        service: Service,
        hints: Vec<String>,
        original: String,
    ) -> Result<String> {
        if self.slots.len() >= MAX_SLOTS
            || self.workers.len() + usize::from(self.capture.is_some()) >= 4
        {
            return Err("请先整理已有片段或等待上一段处理结束");
        }
        let job = format!("{:016x}", local_ref()?);
        let dest = Target {
            machine: 1,
            app: 1,
            window: 1,
            field: 1,
            selection: 1,
            edit: 1,
            assistant: None,
            workflow: session.revision,
            privacy: session.revision,
        };
        let ticket = self
            .book
            .begin(dest, Mode::Single)
            .ok_or("请先处理已有草稿")?;
        self.slots.push(Segment {
            ticket,
            job: job.clone(),
            revision: session.revision,
            service,
            policy: session.preferences.boundary,
            token: Cancel::default(),
            attempt: 1,
            started: Instant::now(),
            sample: None,
            original,
            failure: None,
            hints,
            adopted: false,
        });
        Ok(job)
    }

    fn spawn(
        &mut self,
        session: &Session,
        job: &str,
        payload: Source,
        callback: impl FnOnce(Reply) + Send + 'static,
    ) -> Result<()> {
        if self.workers.len() + usize::from(self.capture.is_some()) >= 4 {
            return Err("有四段正在处理，请稍后重试");
        }
        let slot = self
            .slots
            .iter_mut()
            .find(|s| s.job == job)
            .ok_or("该段已经失效")?;
        if slot.revision != session.revision
            || slot.token.stopped()
            || session.sensitive
            || session.locked
            || session.store.settings()?.0 != slot.revision
        {
            return Err("授权或配置发生变化，请重新确认");
        }
        let token = slot.token.clone();
        Self::require_front(session)?;
        let auth = key(session, &slot.service)?;
        Self::require_front(session)?;
        let service = slot.service.clone();
        let policy = slot.policy;
        let job = slot.job.clone();
        let attempt = slot.attempt;
        let worker_key = (job.clone(), attempt);
        std::thread::Builder::new()
            .name("media".into())
            .spawn(move || {
                let transfer = Transfer {
                    key: auth.as_deref(),
                    service: &service,
                    allowed: policy,
                    cancel: &token,
                };
                let answer = match payload {
                    Source::Audio { bytes, hotwords } => transfer.transcribe(&bytes, &hotwords),
                    Source::Rewrite { original, prompt } => transfer.rewrite(&original, &prompt),
                };
                callback(Reply {
                    job,
                    attempt,
                    answer,
                });
            })
            .map_err(|_| "无法启动服务请求")?;
        self.workers.insert(worker_key, slot.token.clone());
        Ok(())
    }

    pub fn complete(&mut self, session: &Session, reply: Reply) {
        self.workers.remove(&(reply.job.clone(), reply.attempt));
        let Some(s) = self
            .slots
            .iter_mut()
            .find(|s| s.job == reply.job && s.attempt == reply.attempt)
        else {
            return;
        };
        if s.token.stopped()
            || s.revision != session.revision
            || session.sensitive
            || session.locked
            || !session
                .store
                .settings()
                .is_ok_and(|(rev, _)| rev == s.revision)
        {
            s.sample = None;
            self.book.fail(s.ticket);
            s.failure = Some("本段权限已变化");
            return;
        }
        match reply.answer {
            Ok(result) => {
                s.sample = None;
                if !self.book.complete(s.ticket, &result) {
                    s.failure = Some("结果已作废或过长");
                }
                if self.capture.is_none() {
                    self.label = "文字已返回，请核对".into();
                }
            }
            Err(reason) => {
                self.book.fail(s.ticket);
                s.failure = Some(reason);
                if self.capture.is_none() {
                    self.label = "处理失败，未转发到其他服务".into();
                }
            }
        }
    }

    pub fn native_event(
        &mut self,
        session: &Session,
        event: &Value,
        callback: impl FnOnce(Reply) + Send + 'static,
    ) -> Result<bool> {
        let Some(job) = event["job"].as_str() else {
            return Ok(false);
        };
        if self.capture.as_deref() != Some(job) || session.locked || session.sensitive {
            return Ok(false);
        }
        match event["type"].as_str() {
            Some("capture") => {
                let phase = event["phase"].as_str().ok_or("声音状态缺失")?;
                self.label = event["label"].as_str().unwrap_or("").to_string();
                self.phase = phase.to_string();
                self.level = event["level"].as_f64().unwrap_or(0.).clamp(0., 100.) as u64;
                if phase == "cancelled" {
                    self.capture = None;
                    self.remove(job);
                }
            }
            Some("battery") => {
                self.battery = event["value"]
                    .as_u64()
                    .filter(|v| *v <= 100)
                    .map(|v| (v as u8, Instant::now()));
            }
            Some("pcm") => {
                self.capture = None;
                self.level = 0;
                let Some(bytes) = event["data"]
                    .as_str()
                    .and_then(|v| STANDARD.decode(v).ok())
                    .filter(|v| {
                        v.len() <= 2_880_000 && v.iter().any(|b| *b != 0) && v.len() % 2 == 0
                    })
                else {
                    self.remove(job);
                    return Err("音频格式不正确");
                };
                let s = self
                    .slots
                    .iter_mut()
                    .find(|s| s.job == job)
                    .ok_or("片段已失效")?;
                let bytes = Arc::new(bytes);
                s.sample = Some(bytes.clone());
                s.started = Instant::now();
                let hotwords = s.hints.clone();
                if let Err(e) =
                    self.spawn(session, job, Source::Audio { bytes, hotwords }, callback)
                {
                    self.remove(job);
                    return Err(e);
                }
                self.label = "上一段正在识别，可继续录音".into();
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    pub fn handle(
        &mut self,
        session: &mut Session,
        r: &Value,
        callback: impl FnOnce(Reply) + Send + 'static,
    ) -> Result<Option<Value>> {
        let cmd = r["type"].as_str().unwrap_or("");
        self.expire(session);
        if matches!(
            cmd,
            "lock" | "private" | "emergency" | "save" | "rollback" | "import_apply"
        ) {
            self.stop(session, matches!(cmd, "private" | "lock"));
            return Ok(None);
        }
        if !matches!(
            cmd,
            "voice_state"
                | "voice_start"
                | "voice_finish"
                | "voice_cancel"
                | "voice_discard"
                | "voice_retry"
                | "rewrite"
                | "speak"
                | "speech_stop"
                | "vault_save"
                | "vault_remove"
                | "voice_adopt"
                | "inputs"
        ) {
            return Ok(None);
        }
        if session.locked || session.sensitive {
            return Err("当前不允许使用语音或外部服务");
        }
        if cmd == "voice_state" {
            return Ok(Some(self.state()));
        }
        if matches!(
            cmd,
            "voice_start" | "voice_retry" | "rewrite" | "vault_save" | "vault_remove"
        ) && (r["confirmed"] != true
            || r["revision"].as_u64() != Some(session.revision)
            || session.store.settings()?.0 != session.revision)
        {
            return Err("请重新确认内容和处理位置");
        }
        let job = r["job"].as_str().unwrap_or("");
        if matches!(
            cmd,
            "voice_start" | "voice_retry" | "rewrite" | "speak" | "inputs"
        ) {
            Self::require_front(session)?;
        }
        if cmd == "inputs" {
            return session.call(json!({"type":"inputs"})).map(Some);
        }
        if matches!(cmd, "rewrite" | "speak") && r["text"].as_str() != Some(&session.scratch) {
            return Err("草稿已变化，请重新核对正文");
        }
        match cmd {
            "voice_start" => {
                if self.capture.is_some() {
                    return Err("当前仍在收音");
                }
                let service = selected(session, "asr")?;
                let p = &session.preferences;
                let hints = if r["terms"] == true {
                    p.dictionaries
                        .get(&p.dictionary)
                        .into_iter()
                        .flatten()
                        .take(100)
                        .map(|t| t.source.clone())
                        .collect()
                } else {
                    Vec::new()
                };
                let id = self.append(session, service, hints, String::new())?;
                self.capture = Some(id.clone());
                self.phase = "connecting".into();
                self.label = "准备收音".into();
                if let Err(e) =
                    session.call(json!({"type":"voice_start","source":p.microphone,"job":id,"input":r["input"].as_str().unwrap_or("")}))
                {
                    self.capture = None;
                    self.remove(&id);
                    return Err(e);
                }
            }
            "voice_finish" => {
                if self.capture.as_deref() != Some(job)
                    || session.preferences.microphone != "computer"
                {
                    return Err("原录音已结束");
                }
                session.call(json!({"type":"voice_finish","job":job}))?;
            }
            "voice_cancel" | "voice_discard" => {
                if self.capture.as_deref() == Some(job) {
                    self.capture = None;
                    self.level = 0;
                    self.label = "已取消本段".into();
                    self.remove(job);
                    session.call(json!({"type":"voice_cancel","job":job}))?;
                } else if cmd == "voice_discard" {
                    self.remove(job);
                } else {
                    return Err("原录音已结束");
                }
            }
            "voice_adopt" => {
                let s = self
                    .slots
                    .iter_mut()
                    .find(|s| s.job == job)
                    .ok_or("片段不存在")?;
                if s.adopted {
                    return Err("本段已添加过");
                }
                let text = self.book.preview(s.ticket).ok_or("文字未完成")?;
                if r["before"].as_str() != Some(session.scratch.as_str()) {
                    return Err("草稿已经变化，请重新核对");
                }
                let draft = if s.original.is_empty() && !session.scratch.is_empty() {
                    format!("{}\n{text}", session.scratch)
                } else {
                    text.to_string()
                };
                if draft.len() > 65536 {
                    return Err("草稿过长，请先保存已有内容");
                }
                session.scratch = draft;
                s.adopted = true;
                return Ok(Some(json!({"text":session.scratch,"state":self.state()})));
            }
            "voice_retry" => {
                if self.workers.len() + usize::from(self.capture.is_some()) >= 4 {
                    return Err("请稍后重试");
                }
                let s = self
                    .slots
                    .iter_mut()
                    .find(|s| s.job == job)
                    .ok_or("片段不存在")?;
                if s.token.stopped() || s.revision != session.revision || s.failure.is_none() {
                    return Err("请重说这一段");
                }
                let bytes = s.sample.clone().ok_or("音频未保留，请重说")?;
                let hotwords = if r["terms"] == true {
                    s.hints.clone()
                } else {
                    Vec::new()
                };
                s.ticket = self.book.retry(s.ticket).ok_or("重试已失效")?;
                s.failure = None;
                s.attempt += 1;
                if let Err(e) =
                    self.spawn(session, job, Source::Audio { bytes, hotwords }, callback)
                {
                    self.remove(job);
                    return Err(e);
                }
            }
            "rewrite" => {
                let service = selected(session, "llm")?;
                let prompt = text::instruction(
                    &session.preferences.workflow,
                    &session.preferences.custom_prompt,
                )
                .ok_or("请先选择需要整理的工作流")?;
                let original = session.scratch.clone();
                if original.trim().is_empty() || original.len() > 16384 {
                    return Err("请选择有效的短文本");
                }
                let id = self.append(session, service, Vec::new(), original.clone())?;
                if let Err(e) =
                    self.spawn(session, &id, Source::Rewrite { original, prompt }, callback)
                {
                    self.remove(&id);
                    return Err(e);
                }
            }
            "speak" => {
                session.call(json!({"type":"speak","text":session.scratch}))?;
            }
            "speech_stop" => {
                session.call(json!({"type":"speech_stop"}))?;
            }
            "vault_save" | "vault_remove" => {
                let service = session
                    .preferences
                    .services
                    .iter()
                    .find(|s| s.id == r["id"])
                    .ok_or("服务不存在")?;
                if self.slots.iter().any(|s| {
                    s.service.id == service.id
                        && (s.sample.is_some()
                            || self.capture.as_ref() == Some(&s.job)
                            || self.workers.contains_key(&(s.job.clone(), s.attempt)))
                }) {
                    self.stop(session, false);
                }
                let mut action = json!({"type":"vaultForget","slot":scoped(service)});
                if cmd == "vault_save" {
                    let secret = r["value"]
                        .as_str()
                        .filter(|s| {
                            !s.is_empty()
                                && s.len() <= 2048
                                && s.bytes().all(|b| b.is_ascii_graphic())
                        })
                        .ok_or("凭据格式无效")?;
                    action["type"] = json!("vaultSet");
                    action["value"] = json!(secret);
                }
                session.call(action)?;
            }
            _ => return Err("不支持的操作"),
        }
        Ok(Some(self.state()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moteshift::storage::Store;

    fn fixture(run: impl FnOnce(&mut Media, &mut Session) -> Result<()>) -> Result<()> {
        let path = std::env::temp_dir().join(format!("mote-media-{}", local_ref()?));
        let mut session = Session::new(Store::open(&path)?, true)?;
        let result = run(&mut Media::default(), &mut session);
        drop(session);
        std::fs::remove_dir_all(path).map_err(|_| "cleanup")?;
        result
    }

    #[test]
    fn a_cancelled_job_is_local_to_its_segment_and_ignore_is_idempotent() -> Result<()> {
        fixture(|media, session| {
            let service = selected(session, "asr")?;
            let a = media.append(session, service.clone(), vec![], String::new())?;
            let b = media.append(session, service, vec![], String::new())?;
            media.capture = Some(b.clone());
            let req = json!({"type":"voice_cancel","job":a});
            assert!(media.handle(session, &req, |_| {}).is_err());
            assert_eq!(media.capture.as_ref(), Some(&b));
            // Test mode blocks all native effects. Local invalidation still precedes dispatch.
            let _ = media.handle(session, &json!({"type":"voice_discard","job":b}), |_| {});
            assert!(media.capture.is_none());
            assert_eq!(media.slots.len(), 1);
            media.complete(
                session,
                Reply {
                    job: a,
                    attempt: 1,
                    answer: Ok("kept".into()),
                },
            );
            assert_eq!(media.state()["rows"][0]["text"], "kept");
            assert!(!media.native_event(
                session,
                &json!({"type":"pcm","job":b,"data":"AQE="}),
                |_| {}
            )?);
            Ok(())
        })
    }

    #[test]
    fn adoption_is_atomic_with_compare_and_set_and_does_not_consume_a_rejected_choice() -> Result<()>
    {
        fixture(|media, session| {
            let make = |m: &mut Media, s: &Session, word: &str| -> Result<String> {
                let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
                m.complete(
                    s,
                    Reply {
                        job: job.clone(),
                        attempt: 1,
                        answer: Ok(word.to_string()),
                    },
                );
                Ok(job)
            };
            let a = make(media, session, "A")?;
            let b = make(media, session, "B")?;
            let take =
                |id: &str, before: &str| json!({"type":"voice_adopt","job":id,"before":before});
            media.handle(session, &take(&a, ""), |_| {})?;
            assert!(media.handle(session, &take(&b, ""), |_| {}).is_err());
            assert_eq!(session.scratch, "A");
            media.handle(session, &take(&b, "A"), |_| {})?;
            assert_eq!(session.scratch, "A\nB");
            assert!(media.handle(session, &take(&a, "A\nB"), |_| {}).is_err());
            Ok(())
        })
    }

    #[test]
    fn loss_of_context_invalidates_active_and_retryable_work() -> Result<()> {
        fixture(|media, session| {
            let job = media.append(session, selected(session, "asr")?, vec![], String::new())?;
            media.slots[0].sample = Some(Arc::new(vec![1u8, 0]));
            media.stop(session, false);
            media.complete(
                session,
                Reply {
                    job,
                    attempt: 1,
                    answer: Ok("late".into()),
                },
            );
            assert!(media.slots[0].sample.is_none());
            assert!(media.state()["rows"][0]["text"].is_null());
            media.stop(session, true);
            assert!(media.slots.is_empty());
            assert!(!media.needs_foreground());
            Ok(())
        })
    }

    #[test]
    fn no_real_transfer_in_synthetic_mode_and_credentials_bind_to_endpoint() -> Result<()> {
        fixture(|media, session| {
            let mut service = selected(session, "asr")?;
            let first = scoped(&service);
            service.url.push_str("/elsewhere");
            assert_ne!(scoped(&service), first);
            for cmd in ["voice_start", "rewrite", "speak", "inputs"] {
                assert_eq!(
                    media.handle(
                        session,
                        &json!({"type":cmd,"revision":1,"confirmed":true}),
                        |_| {}
                    ),
                    Err("自测模式不连接真实服务")
                );
            }
            Ok(())
        })
    }
}
