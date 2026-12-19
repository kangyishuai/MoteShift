//! One-shot tests and explicit retry destinations. Neither accepts an arbitrary
//! request body or credentials from the browser.
use super::*;
use moteshift::services::extract_result;

pub(super) struct Probe {
    job: String,
    service: String,
    revision: u64,
    result: Option<(&'static str, Option<u64>)>,
}
impl Probe {
    pub(super) fn status(&self) -> Value {
        json!({"service":self.service,"job":self.job,"pending":self.result.is_none(),
            "message":self.result.map(|r|r.0),"elapsed":self.result.and_then(|r|r.1)})
    }
}

pub(super) fn sample(r: &Value) -> Result<Value> {
    let service: Service =
        serde_json::from_value(r["service"].clone()).map_err(|_| "服务格式有误")?;
    service.transfer_url(Boundary::Cloud)?;
    let bytes = r["sample"]
        .as_str()
        .filter(|s| s.len() <= 32768)
        .ok_or("示例最多 32 KiB")?
        .as_bytes();
    let text = extract_result(&service, bytes)?;
    Ok(json!({"text":text}))
}

fn hints(session: &Session, service: &Service, agree: bool) -> Result<Vec<String>> {
    if !agree {
        return Ok(Vec::new());
    }
    let p = &session.preferences;
    let words: Vec<_> = p
        .dictionaries
        .get(&p.dictionary)
        .into_iter()
        .flatten()
        .take(100)
        .map(|t| t.source.clone())
        .collect();
    let fields = service
        .mapping
        .clone()
        .unwrap_or_else(|| moteshift::config::Fields::standard("asr"));
    if fields.hints == "off" {
        return Err("该服务没有热词字段");
    }
    moteshift::services::check_terms(&fields, &words)?;
    Ok(words)
}

impl Media {
    // A retake keeps the endpoint displayed for that segment. A retry can
    // explicitly narrow, but never widen, the previous processing boundary.
    pub(super) fn audio_target(
        &self,
        session: &Session,
        r: &Value,
    ) -> Result<(Service, Vec<String>)> {
        let target = r["service"].as_str().ok_or("请重新选择识别服务")?;
        let service = if r["type"] == "voice_start" {
            selected(session, "asr")?
        } else {
            let i = self.index(r["job"].as_str().ok_or("片段已变化")?)?;
            let s = &self.slots[i];
            if s.service.kind != "asr"
                || s.revision != session.revision
                || s.adopted
                || r["attempt"].as_u64() != Some(u64::from(s.attempt))
            {
                return Err("片段或请求已变化，请重新核对");
            }
            let current = session
                .preferences
                .services
                .iter()
                .find(|t| t.kind == "asr" && t.id == target)
                .ok_or("识别服务已移除")?;
            current.transfer_url(
                s.policy
                    .min(session.preferences.boundary)
                    .min(s.service.boundary),
            )?;
            if r["type"] == "voice_retake" && s.origin.number() != self.destination_number() {
                return Err("原去向已变化。请另起一段，或核对后手动修订。");
            }
            if r["type"] != "voice_retry" && current != &s.service {
                return Err("重说时不能更换识别服务");
            }
            current.clone()
        };
        if service.id != target {
            return Err("请核对本次使用的服务");
        }
        if service.is_realtime() {
            return Err("实时服务不接收文件或重试");
        }
        let terms = hints(session, &service, r["terms"] == true)?;
        Ok((service, terms))
    }

    pub(super) fn start_probe(
        &mut self,
        session: &Session,
        r: &Value,
        callback: impl FnOnce(Reply) + Send + 'static,
    ) -> Result<()> {
        if self.capture.is_some()
            || self.workers.len() >= 4
            || self.workers.values().any(|v| !v.stopped())
        {
            return Err("请先等待进行中的请求结束或停止中的连接释放");
        }
        let service = session
            .preferences
            .services
            .iter()
            .find(|s| {
                s.id == r["service"] && !s.is_realtime() && matches!(s.kind.as_str(), "asr" | "llm")
            })
            .ok_or("请选择已保存的识别或整理服务")?
            .clone();
        let allowed = session.preferences.boundary;
        service.transfer_url(allowed)?;
        let job = format!("test-{:016x}", local_ref()?);
        let token = self.gate.arm(self.entered, &job, &service.id);
        if token.stopped() {
            return Err("已取消测试");
        }
        let auth = key(session, &service)?;
        Self::require_front(session)?;
        if token.stopped() || session.store.settings()?.0 != session.revision {
            return Err("请重新核对服务");
        }
        let probe = Probe {
            job: job.clone(),
            service: service.id.clone(),
            revision: session.revision,
            result: None,
        };
        let cancel = token.clone();
        let worker_key = (job.clone(), 0);
        std::thread::Builder::new()
            .name("service-format".into())
            .spawn(move || {
                let transfer = Transfer {
                    service: &service,
                    allowed,
                    key: auth.as_deref(),
                    cancel: &cancel,
                };
                let answer = transfer
                    .test_format()
                    .map(|metrics| (String::new(), metrics));
                callback(Reply {
                    job,
                    attempt: 0,
                    answer,
                });
            })
            .map_err(|_| "无法启动测试")?;
        self.probe = Some(probe);
        self.workers.insert(worker_key, token);
        Ok(())
    }

    pub(super) fn changing_key(
        &mut self,
        session: &Session,
        service: &str,
        remove: bool,
    ) -> Result<()> {
        let relevant_test = self.probe.as_ref().is_some_and(|v| v.service == service);
        if !remove {
            let active = self.slots.iter().any(|s| {
                s.service.id == service
                    && (self.capture.as_ref() == Some(&s.job)
                        || self.workers.contains_key(&(s.job.clone(), s.attempt)))
            });
            if active || relevant_test && self.probe.as_ref().is_some_and(|p| p.result.is_none()) {
                return Err("这项服务正在使用，请先停止对应请求");
            }
            if relevant_test {
                self.stop_probe(None);
            }
            return Ok(());
        }
        if relevant_test {
            self.stop_probe(None);
        }
        let mut cancel = None;
        for s in self.slots.iter_mut().filter(|s| s.service.id == service) {
            if self.capture.as_ref() == Some(&s.job) {
                cancel = self.capture.take();
                self.level = 0;
                self.label = "移除凭据，已停止本段".into();
            }
            s.token.stop();
            s.sample = None;
            s.wait = None;
            s.prior = None;
            s.retaking = false;
            if self.book.preview(s.ticket).is_none() {
                self.book.fail(s.ticket);
                s.failure = Some("凭据已撤销，已停止本次请求");
            }
        }
        if let Some(job) = cancel {
            let _ = session.call(json!({"type":"voice_cancel","job":job}));
        }
        Ok(())
    }

    pub(super) fn stop_probe(&mut self, job: Option<&str>) {
        if self
            .probe
            .as_ref()
            .is_some_and(|p| job.is_none_or(|k| k == p.job))
            && let Some(p) = self.probe.take()
            && let Some(token) = self.workers.get(&(p.job, 0))
        {
            token.stop();
        }
    }

    pub(super) fn finish_probe(
        &mut self,
        session: &Session,
        reply: Reply,
        worker: Option<Arc<Permit>>,
    ) {
        let Some(p) = self
            .probe
            .as_mut()
            .filter(|p| p.job == reply.job && p.result.is_none())
        else {
            return;
        };
        if worker.is_none_or(|c| c.stopped())
            || session.private_context()
            || session.revision != p.revision
            || !session
                .store
                .settings()
                .is_ok_and(|(rev, _)| rev == p.revision)
        {
            self.probe = None;
            return;
        }
        p.result = Some(match reply.answer {
            Ok((_, metrics)) => (
                "接口已响应，返回格式符合设置。实际内容效果待核对。",
                Some(metrics.total_ms),
            ),
            Err(reason) => (reason, None),
        });
    }
}
