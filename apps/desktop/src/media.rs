//! Local speech workspace. Audio never crosses into the WebView.
mod backup;
mod battery;
mod cleanup;
mod computer;
mod destination;
mod diagnostics;
mod dictionary;
mod draft_receipts;
pub use draft_receipts::DraftIngress;
mod editor;
pub use editor::EditorEvent;
mod equipment;
pub use equipment::AudioReport;
mod gate;
mod history;
mod hotwords;
mod ime;
mod launch;
mod narration;
mod prompts;
mod providers;
mod realtime;
mod recovery;
pub use realtime::StreamEvent;
mod soundcheck;
mod speaker;
pub use narration::Generated;
mod updates;
pub use gate::Gate;
use gate::Permit;
pub use updates::Checked;
mod segments;
mod standby;
mod switcher;
use crate::{selection::Scope, session::Session};
use base64::{Engine, engine::general_purpose::STANDARD};
use moteshift::{
    config::{Boundary, Service},
    services::{Cancel, Measurement, Transfer},
    storage::{Result, local_ref},
    text,
};
use moteshift_core::audio::{RemoteTake, complete_remote_pcm};
use moteshift_core::draft::{Book, Mode, Target, Ticket};
use moteshift_core::soundcheck::PacketTimes;
use serde_json::{Value, json};
pub use standby::Stage;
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
    answer: Result<(String, Measurement)>,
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
// A same-take observation, never an authority to record, release or submit.
// A missing/old/invalid summary cannot invalidate separately verified PCM.
fn packet_times(value: &Value, bytes: usize) -> Option<PacketTimes> {
    if value.as_object()?.len() != 5 {
        return None;
    }
    let times = PacketTimes {
        packets: value["packets"].as_u64()?,
        held_us: value["held_us"].as_u64()?,
        first_us: value["first_us"].as_u64()?,
        last_us: value["last_us"].as_u64()?,
        max_gap_us: match value.get("max_gap_us")? {
            Value::Null => None,
            n => Some(n.as_u64()?),
        },
    };
    times.matches_pcm(bytes).then_some(times)
}

fn packet_snapshot(t: PacketTimes) -> Value {
    json!({"packets":t.packets,"held_us":t.held_us,"first_us":t.first_us,
        "last_us":t.last_us,"max_gap_us":t.max_gap_us})
}

pub(crate) fn packet_probe(reply: &Value) -> bool {
    let expected = PacketTimes {
        packets: 3,
        held_us: 100_000,
        first_us: 0,
        last_us: 179_999,
        max_gap_us: Some(90_000),
    };
    reply["ok"] == true && packet_times(&reply["arrivals"], 3 * 480) == Some(expected)
}

#[derive(Default, Clone, Copy)]
struct Timing {
    arrivals: Option<PacketTimes>,
    ready: Option<u64>,
    first: Option<u64>,
    press: Option<u64>,
    duration: Option<u64>,
    transfer: Option<Measurement>,
}
impl Timing {
    fn snapshot(&self, original: bool) -> Value {
        let arrivals = self.arrivals.filter(|_| original).map(packet_snapshot);
        json!({"arrivals":arrivals,"ready":self.ready,"first":self.first,"pressFrame":self.first.zip(self.press).and_then(|(f,p)|f.checked_sub(p)),"audio":self.duration,
            "connect":self.transfer.and_then(|m|m.connect_ms),
            "response":self.transfer.map(|m|m.response_ms),
            "body":self.transfer.and_then(|m|m.total_ms.checked_sub(m.response_ms)),
            "total":self.transfer.map(|m|m.total_ms),"model":self.transfer.and_then(|m|m.model_ms)})
    }
}
struct PriorSample {
    wait: Option<standby::Wait>,
    sample: Arc<Vec<u8>>,
    started: Instant,
    reason: Option<&'static str>,
}
struct Review {
    workflow: String,
    token: String,
    span: Scope,
    expires: Instant,
}
struct Segment {
    recognized: Option<Ticket>,
    // A presentation hint only. It never grants permission to record or send.
    plain_remote: bool,
    unsealed_remote: Option<RemoteTake>,
    // Computed on the immutable suggestion or its manual revision. Avoid
    // re-scanning prior suggestions on every level-meter repaint.
    changes: Vec<text::Change>,
    origin: destination::Origin,
    wait: Option<standby::Wait>,
    span: Option<Scope>,
    prior: Option<PriorSample>,
    group: Option<String>,
    undo: bool,
    retaking: bool,
    replaced_text: bool,
    timing: Timing,
    edit: u64,
    ticket: Ticket,
    job: String,
    revision: u64,
    service: Service,
    policy: Boundary,
    token: Arc<Permit>,
    attempt: u32,
    started: Instant,
    sample: Option<Arc<Vec<u8>>>,
    original: String,
    failure: Option<&'static str>,
    hints: Vec<String>,
    adopted: bool,
}

impl Segment {
    fn observe_audio(&mut self, bytes: usize, arrivals: &Value) {
        self.timing.duration = Some(bytes as u64 / 32);
        if self.plain_remote && self.unsealed_remote.is_some() && self.wait.is_none() {
            self.timing.arrivals = packet_times(arrivals, bytes);
        }
    }

    // The final atomic generation read orders acceptance with notification
    // callbacks. No OS access or potentially blocking work in this step.
    fn seal_input(&mut self, session: &Session) -> Result<()> {
        if self.token.stopped()
            || self
                .unsealed_remote
                .as_mut()
                .is_some_and(|take| !take.accept(session.inventory.generation()))
        {
            return Err("设备或授权已变化，本次收音已作废");
        }
        self.unsealed_remote = None;
        Ok(())
    }
}

#[derive(Default)]
pub struct Media {
    cleanup: Option<cleanup::Review>,
    edits: moteshift_core::draft::receipts::Receipts,
    observation: std::cell::Cell<u64>,
    reports: diagnostics::Reports,
    live: realtime::Live,
    editor: editor::Transfer,
    narration: narration::Narration,
    input: Option<ime::Input>,
    computer: Option<computer::Panel>,
    mics: Option<computer::Menu>,
    versions: updates::Versions,
    inspection: equipment::Inspection,
    prompt: Option<prompts::Pending>,
    history: Option<history::Browser>,
    next_purge: Option<Instant>,
    local_windows: Option<switcher::List>,
    backups: backup::Backups,
    dictionary: Option<dictionary::Pending>,
    word_review: Option<hotwords::Review>,
    launch: Option<launch::Pending>,
    destination: destination::Destination,
    book: Book,
    preview: Option<Review>,
    probe: Option<providers::Probe>,
    group: Option<String>,
    slots: Vec<Segment>,
    capture: Option<String>,
    label: String,
    phase: String,
    level: u64,
    meter: battery::Meter,
    sound: Option<soundcheck::Trial>,
    sound_stop: Option<soundcheck::Stop>,
    workers: BTreeMap<(String, u32), Arc<Permit>>,
    pub gate: Gate,
    pub entered: u64,
    pub speech_entered: u64,
}

fn scoped(service: &Service) -> String {
    if service.kind == "agent" && service.model == "opencode-v2" {
        return moteshift::opencode::password_slot(service);
    }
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
    if service.is_realtime() {
        return Err("实时识别需单独选择");
    }
    service.transfer_url(prefs.boundary)?;
    Ok(service.clone())
}

impl Media {
    pub fn state(&self) -> Value {
        self.observation
            .set(self.observation.get().saturating_add(1));
        let rows:Vec<Value>=self.slots.iter().enumerate().map(|(i,s)|{
            let output=self.book.preview(s.ticket);
            let original=s.reading_source()&&s.origin.number()==self.destination_number();
            let risk=if s.original.is_empty(){
                output.map(|out|text::risks("",out)).unwrap_or_default()
            }else{s.changes.iter().map(|item|item.label).collect::<Vec<_>>()};
            json!({"job":s.job,"from":s.origin.tag(),"intended":s.origin.caption(),"moved":s.origin.number()!=self.destination_number(),"order":i+1,"text":output,"original":s.original,"service":s.service.name,"serviceId":s.service.id,"attempt":s.attempt,
                "span":s.span.as_ref().map(Scope::summary),"group":s.group,"retaking":s.retaking,"undo":s.undo,"kind":s.service.kind,"realtime":s.service.is_realtime(),"time":s.timing.snapshot(original),
                "risk":risk,"changes":s.changes,"error":s.failure,"adopted":s.adopted,"capturing":self.capture.as_ref()==Some(&s.job),
                "readingSource":original,
                "rememberable":s.verified_recognition(),"deferred":s.deferred(),"retry":!s.token.stopped()&&s.failure.is_some() && s.sample.is_some() && s.started.elapsed()<KEEP})
        }).collect();
        json!({"type":"voice","capacity":self.capacity(),"live":self.live.status(),"observation":self.observation.get().to_string(),"computer":self.computer.as_ref().map(computer::Panel::info),"speech":self.narration.state(),"destination":self.destination.summary(),"probe":self.probe.as_ref().map(providers::Probe::status),"group":self.group,"job":self.capture,"phase":if self.capture.is_none(){"idle"}else{&self.phase},
            "label":self.label,"level":self.level,"rows":rows,"meter":self.meter.state()})
    }
    pub fn deadline(&self) -> Option<Instant> {
        self.slots
            .iter()
            .filter_map(|s| {
                if self.capture.as_ref() == Some(&s.job) {
                    Some(
                        s.prior
                            .as_ref()
                            .map(|a| a.started + KEEP)
                            .map_or(s.cutoff(), |t| t.min(s.cutoff())),
                    )
                } else if s.sample.is_some() && s.failure.is_some() {
                    Some(s.started + KEEP)
                } else {
                    None
                }
            })
            .chain(self.preview.as_ref().map(|v| v.expires))
            .chain(self.input.as_ref().map(|v| v.until))
            .chain(self.destination.deadline())
            .chain(self.reports.deadline())
            .chain(self.versions.deadline())
            .chain(self.inspection.deadline())
            .chain(self.prompt_deadline())
            .chain(self.history_deadline())
            .chain(self.switch_deadline())
            .chain(self.cleanup_deadline())
            .chain(self.backups.deadline())
            .chain(self.dictionary_deadline())
            .chain(self.words_deadline())
            .chain(self.launch_deadline())
            .chain(self.narration.deadline())
            .chain(self.live.deadline())
            .chain(self.editor.deadline())
            .chain(self.computer.as_ref().map(computer::Panel::deadline))
            .chain(self.mics.as_ref().map(|v| v.until))
            .chain(self.meter.deadline())
            .chain(self.sound.as_ref().map(soundcheck::Trial::deadline))
            .min()
    }
    pub fn expire(&mut self, session: &Session) {
        if self
            .input
            .as_ref()
            .is_some_and(|v| !v.valid(session, self.destination_number()))
        {
            self.input = None;
        }
        self.expire_destination(session);
        if self
            .mics
            .as_ref()
            .is_some_and(|m| !m.valid(session, self.destination_number()))
        {
            self.mics = None;
            let _ = session.call(json!({"type":"inputs_clear"}));
        }
        if self
            .computer
            .as_ref()
            .is_some_and(|p| !p.valid(session, self.destination_number()))
        {
            self.end_panel(session, "授权已过期或上下文发生变化，电脑麦录音已取消");
        }
        self.reports.expire(session, &self.gate);
        self.versions.expire(session);
        self.inspection.expire(session);
        self.expire_prompt(session);
        self.expire_history(session);
        self.expire_switch(session);
        self.expire_cleanup(session);
        self.backups.expire(session);
        self.expire_dictionary(session);
        self.expire_words(session);
        self.expire_launch(session);
        self.narration.expire(session, self.destination_number());
        self.live.expire(session, self.destination_number());
        self.editor.expire(session, self.destination_number());
        if self
            .preview
            .as_ref()
            .is_some_and(|v| v.expires <= Instant::now())
        {
            self.preview = None;
        }
        self.meter.expire(session);
        if let Some(job) = self.capture.clone()
            && self
                .slots
                .iter()
                .any(|s| s.job == job && Instant::now() >= s.cutoff())
        {
            self.capture = None;
            self.cancel_take(&job);
            self.label = "收音没有完成回执，已在本机停止".into();
            self.level = 0;
            let _ = session.call(json!({"type":"voice_cancel","job":job}));
        }
        for slot in &mut self.slots {
            if slot
                .prior
                .as_ref()
                .is_some_and(|a| a.started.elapsed() >= KEEP)
            {
                slot.prior = None;
            }
            if slot.failure.is_some() && slot.started.elapsed() >= KEEP {
                if slot.wait.take().is_some() {
                    slot.failure = Some("录音已过期，未发送声音");
                }
                slot.sample = None;
            }
        }
    }
    /// Only the remote input in progress depends on the live HID match.
    /// Keep the PC microphone, sealed drafts and unrelated tasks intact.
    pub fn remote_change(&mut self, session: &Session) -> bool {
        let reason = "设备列表已变化。遥控器收音已中断，请重新核对";
        let changed = self.forget_battery(session);
        self.live.retire();
        if self.streaming() {
            self.cancel_stream(session, reason);
            return true;
        }
        if self.computer.is_none()
            && let Some(job) = self.capture.take()
        {
            self.level = 0;
            self.cancel_take(&job);
            self.label = if session
                .call(json!({"type":"voice_cancel","job":job}))
                .is_ok()
            {
                reason
            } else {
                "未确认停止遥控器收音，已拒绝本段。请从托盘急停并核对状态"
            }
            .into();
            return true;
        }
        changed
    }
    pub fn capturing(&self) -> bool {
        self.capture.is_some()
    }
    #[cfg(any(target_os = "macos", windows))]
    pub fn command_ready(&self) -> bool {
        !self.battery_busy() && !self.sound_busy() && self.media_idle()
    }
    fn media_idle(&self) -> bool {
        !self.editor_busy()
            && self.launch.is_none()
            && !self.capturing()
            && !self.has_input()
            && !self.speech_active()
            && self.group.is_none()
            && !self.destination_active()
            && self.preview.is_none()
            && self.workers.is_empty()
    }
    fn can_change_defaults(&self) -> bool {
        self.media_idle()
            && !self.needs_foreground()
            && self.mics.is_none()
            && self.slots.iter().all(|v| v.adopted)
    }

    fn retire_defaults(&mut self) {
        self.gate.revoke();
        self.stop_probe(None);
        self.versions.stop();
        self.dictionary = None;
        self.word_review = None;
        self.forget_prompt();
        self.forget_history();
        self.clear_switch();
        self.retire_cleanup();
        self.backups = backup::Backups::default();
        self.reports = diagnostics::Reports::default();
    }

    pub fn workflow_default(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        Self::require_front(s)?;
        self.save_workflow(s, r)
    }
    fn save_workflow(&mut self, s: &mut Session, r: &Value) -> Result<Value> {
        if !self.can_change_defaults() {
            return Err("请先处理当前录音、重试或待采用片段。也可以先选「本页使用」");
        }
        let next = r["workflow"].as_str().ok_or("请选择工作流")?;
        if self.gate.epoch() != self.entered
            || s.private_context()
            || !s.monitored
            || r["confirmed"] != true
            || s.revision != r["revision"]
            || s.preferences.workflow != r["previous"]
            || next == s.preferences.workflow
            || !moteshift::workflow::selectable(next, &s.preferences)
        {
            return Err("工作流或设置已变化，请重新核对");
        }
        let mut prefs = s.preferences.clone();
        prefs.workflow = next.to_string();
        let rev = s.store.save(s.revision, &prefs)?;
        self.retire_defaults();
        let fresh = s.snapshot()?;
        self.expire(s);
        if fresh["revision"] != rev || s.preferences != prefs || s.private_context() {
            return Err("请重新检查工作流是否已保存");
        }
        Ok(fresh)
    }

    pub fn has_local_work(&self) -> bool {
        self.needs_foreground()
            || self.unresolved_sound_stop()
            || !self.slots.is_empty()
            || self.group.is_some()
            || self.backups.deadline().is_some()
    }

    pub fn needs_foreground(&self) -> bool {
        self.inspection.deadline().is_some() || self.working_foreground()
    }
    fn working_foreground(&self) -> bool {
        self.sound_busy()
            || self.battery_busy()
            || self.launch.is_some()
            || self.editor_busy()
            || self.capture.is_some()
            || self.has_input()
            || self.speech_active()
            || self.preview.is_some()
            || !self.workers.is_empty()
            || self.slots.iter().any(|s| s.sample.is_some())
    }

    fn require_front(session: &Session) -> Result<()> {
        if session.testing {
            return Err("自测模式不连接真实服务");
        }
        if session.private_context() {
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
            if self
                .slots
                .iter()
                .any(|s| s.ticket.batch() == old.ticket.batch())
            {
                if !self.book.omit(old.ticket) && old.adopted {
                    self.book.forget_consumed(old.ticket);
                }
            } else {
                if old.group.is_some() && self.group == old.group {
                    self.close_group();
                }
                self.book.discard(old.ticket.batch());
            }
        }
    }
    pub fn stop(&mut self, session: &Session, clear: bool) {
        self.stop_sound(session);
        self.cancel_stream(session, "实时听写已停止");
        self.live.retire();
        self.editor.stop();
        self.forget_battery(session);
        self.input = None;
        self.end_panel(session, "已停止");
        if self.mics.take().is_some() {
            let _ = session.call(json!({"type":"inputs_clear"}));
        }
        self.reports = diagnostics::Reports::default();
        self.versions.stop();
        self.dictionary = None;
        self.word_review = None;
        self.forget_prompt();
        self.forget_history();
        self.clear_switch();
        self.retire_cleanup();
        self.backups = backup::Backups::default();
        self.launch = None;
        self.inspection.stop();
        let _ = self.narration.stop(session, true);
        self.leave_destination(session);
        self.stop_probe(None);
        self.preview = None;
        self.close_group();
        if let Some(job) = self.capture.take() {
            self.cancel_take(&job);
        }
        let retakes = self
            .slots
            .iter()
            .filter(|s| s.retaking)
            .map(|s| s.job.clone())
            .collect::<Vec<_>>();
        for id in retakes {
            self.cancel_take(&id);
        }
        for w in self.workers.values() {
            w.stop();
        }
        for slot in &mut self.slots {
            slot.token.stop();
            slot.hints.clear();
            slot.origin.redact();
            slot.wait = None;
            slot.sample = None;
            slot.prior = None;
            if self.book.preview(slot.ticket).is_none() {
                self.book.fail(slot.ticket);
                slot.failure = Some("已取消，未接纳后续结果");
            }
        }
        if clear {
            self.slots.clear();
            self.book = Book::default();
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
        self.new_slot(original.is_empty())?;
        let job = format!("{:016x}", local_ref()?);
        let token = self.gate.arm_take(
            self.entered,
            &job,
            if service.is_realtime() {
                "@realtime"
            } else {
                &service.id
            },
            1,
        );
        if token.stopped() {
            return Err("处理已取消");
        }
        let dest = Self::identify(session, self.destination_number());
        if !original.is_empty() {
            self.close_group();
        }
        let mode = if self.group.is_some() {
            Mode::Continuous
        } else {
            Mode::Single
        };
        let ticket = self.book.begin(dest, mode).ok_or("请先处理已有草稿")?;
        self.slots.push(Segment {
            recognized: None,
            plain_remote: session.preferences.microphone == "remote"
                && service.kind == "asr"
                && service.boundary == Boundary::Local
                && !service.is_realtime()
                && original.is_empty()
                && self.group.is_none()
                && !self.destination_active()
                && hints.is_empty(),
            unsealed_remote: (service.kind == "asr" && session.preferences.microphone == "remote")
                .then(|| RemoteTake::new(session.inventory.stamp())),
            changes: Vec::new(),
            origin: self.destination.origin(),
            wait: None,
            prior: None,
            span: None,
            group: self.group.clone(),
            undo: false,
            retaking: false,
            replaced_text: false,
            timing: Timing::default(),
            edit: session.edit,
            ticket,
            job: job.clone(),
            revision: session.revision,
            service,
            policy: session.preferences.boundary,
            token,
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
        self.work_room()?;
        let launch_limit = self.launch.as_ref().and_then(|v| v.deadline_for(job));
        let slot = self
            .slots
            .iter_mut()
            .find(|s| s.job == job)
            .ok_or("该段已经失效")?;
        if slot.revision != session.revision
            || slot.token.stopped()
            || session.no_retention()
            || session.locked
            || session.store.settings()?.0 != slot.revision
        {
            return Err("授权或配置发生变化，请重新确认");
        }
        let token = slot.token.clone();
        Self::require_front(session)?;
        let auth = key(session, &slot.service)?;
        Self::require_front(session)?;
        if launch_limit.is_some_and(|v| Instant::now() >= v) {
            token.stop();
        }
        if token.stopped() || session.store.settings()?.0 != slot.revision {
            return Err("处理已取消或授权已变化");
        }
        let service = slot.service.clone();
        let policy = slot.policy;
        let job = slot.job.clone();
        let attempt = slot.attempt;
        let worker_key = (job.clone(), attempt);
        if matches!(&payload, Source::Audio { .. }) {
            slot.seal_input(session)?;
        }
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
                    Source::Audio { bytes, hotwords } => {
                        transfer.transcribe_before(&bytes, &hotwords, launch_limit)
                    }
                    Source::Rewrite { original, prompt } => {
                        transfer.rewrite_timed(&original, &prompt)
                    }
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
        self.expire_launch(session);
        let worker = self.workers.remove(&(reply.job.clone(), reply.attempt));
        if reply.attempt == 0 {
            self.finish_probe(session, reply, worker);
            return;
        }
        let Some(s) = self
            .slots
            .iter_mut()
            .find(|s| s.job == reply.job && s.attempt == reply.attempt)
        else {
            return;
        };
        if self.book.preview(s.ticket).is_some() || s.failure.is_some() {
            return;
        }
        let live = self.gate.finish_take(&s.token);
        if s.token.discarded() {
            self.cancel_take(&reply.job);
            if self.capture.is_none() {
                self.label = "已取消这段处理".into();
            }
            return;
        }
        if !live
            || s.revision != session.revision
            || session.no_retention()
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
        s.retaking = false;
        match reply.answer {
            Ok((result, metrics)) => {
                s.timing.transfer = Some(metrics);
                s.sample = None;
                if !self.book.complete(s.ticket, &result) {
                    s.failure = Some("结果已作废或过长");
                } else if !s.original.is_empty() {
                    s.changes = text::changes(&s.original, &result);
                } else if !result.trim().is_empty()
                    && s.service.kind == "asr"
                    && s.unsealed_remote.is_none()
                    && !s.service.is_realtime()
                    && worker.as_ref().is_some_and(|w| Arc::ptr_eq(w, &s.token))
                {
                    s.recognized = Some(s.ticket);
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

    #[cfg(test)]
    fn native_event(
        &mut self,
        session: &Session,
        event: &Value,
        callback: impl FnOnce(Reply) + Send + 'static,
    ) -> Result<bool> {
        self.native_at(session, event, Instant::now(), callback)
    }

    pub fn native_at(
        &mut self,
        session: &Session,
        event: &Value,
        received: Instant,
        callback: impl FnOnce(Reply) + Send + 'static,
    ) -> Result<bool> {
        let Some(job) = event["job"].as_str() else {
            return Ok(false);
        };
        if event["type"] == "battery_result" {
            return Ok(self.meter.result(session, event, received, &self.gate, || {
                Self::require_front(session).is_ok()
            }));
        }
        if self.capture.as_deref() != Some(job) || session.locked || session.no_retention() {
            return Ok(false);
        }
        if self.streaming() && !matches!(event["type"].as_str(), Some("capture" | "battery")) {
            self.cancel_stream(session, "实时收音格式异常，未采用临时文字");
            return Ok(true);
        }
        if self.streaming() && event["phase"] == "cancelled" {
            self.cancel_stream(session, "遥控器收音已停止，未采用临时文字");
            return Ok(true);
        }
        if self.computer_event(session, event, received)? {
            return Ok(true);
        }
        if event["type"] == "capture"
            && let Some(slot) = self.slots.iter_mut().find(|s| s.job == job)
            && let Some(hold) = slot.wait.as_mut()
            && (slot.token.stopped()
                || !hold.change(event["phase"].as_str().unwrap_or(""), Instant::now()))
        {
            self.cancel_standby(session, job);
            self.label = event["label"].as_str().unwrap_or("等待已中断").to_string();
            return Ok(true);
        }
        match event["type"].as_str() {
            Some("capture") => {
                let phase = event["phase"].as_str().ok_or("声音状态缺失")?;
                self.label = event["label"].as_str().unwrap_or("").to_string();
                self.phase = phase.to_string();
                if let Some(s) = self.slots.iter_mut().find(|s| s.job == job)
                    && let Some(elapsed) = received.checked_duration_since(s.started)
                {
                    // Use arrival time for observation only. Consent deadlines
                    // above always use the current monotonic clock.
                    let ms = elapsed.as_millis() as u64;
                    if phase == "ready" && s.timing.ready.is_none() {
                        s.timing.ready = Some(ms);
                    }
                    if phase == "starting" && s.timing.press.is_none() {
                        s.timing.press = Some(ms);
                    }
                    if phase == "listening" && s.timing.first.is_none() {
                        s.timing.first = Some(ms);
                    }
                }
                self.level = event["level"].as_f64().unwrap_or(0.).clamp(0., 100.) as u64;
                if phase == "cancelled" {
                    self.meter.reset();
                    self.capture = None;
                    self.cancel_take(job);
                }
            }
            Some("battery") => {
                self.capture_battery(event, received);
            }
            Some("pcm") => {
                self.capture = None;
                self.level = 0;
                let i = self.index(job)?;
                let deferred = self.slots[i].wait.is_some();
                let remote = self.slots[i].unsealed_remote.is_some() || deferred;
                let Some(bytes) = event["data"]
                    .as_str()
                    .filter(|v| v.len() <= 3_840_000)
                    .and_then(|v| STANDARD.decode(v).ok())
                    .filter(|v| {
                        if remote {
                            complete_remote_pcm(v)
                        } else {
                            v.len() <= 2_880_000
                                && v.len().is_multiple_of(2)
                                && v.iter().any(|b| *b != 0)
                        }
                    })
                else {
                    if deferred {
                        self.cancel_standby(session, job);
                    } else {
                        self.cancel_take(job);
                    }
                    return Err("音频格式不正确");
                };
                if deferred {
                    return self.retain_standby(session, job, bytes);
                }
                let s = &mut self.slots[i];
                s.observe_audio(bytes.len(), &event["arrivals"]);
                let bytes = Arc::new(bytes);
                s.sample = Some(bytes.clone());
                s.started = Instant::now();
                let hotwords = std::mem::take(&mut s.hints);
                if let Err(e) =
                    self.spawn(session, job, Source::Audio { bytes, hotwords }, callback)
                {
                    if let Some(s) = self.slots.iter_mut().find(|s| s.job == job) {
                        // Early errors (including a credential dialog) may leave
                        // a local retry only after the *same* acceptance check.
                        if let Err(changed) = s.seal_input(session) {
                            self.cancel_take(job);
                            return Err(changed);
                        }
                        s.prior = None;
                        self.gate.finish_take(&s.token);
                        self.book.fail(s.ticket);
                        s.failure = Some(e);
                        s.retaking = false;
                        if session.private_context() || s.revision != session.revision {
                            s.sample = None;
                        }
                    }
                    return Err(e);
                }
                if let Some(s) = self.slots.iter_mut().find(|s| s.job == job) {
                    s.prior = None;
                }
                self.label = "上一段正在识别，可继续录音".into();
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn consume_rewrite(
        &mut self,
        session: &Session,
        r: &Value,
    ) -> Result<(Service, Scope, String, String)> {
        if r["confirmed"] != true
            || session.private_context()
            || r["revision"] != session.revision
            || session.store.settings()?.0 != session.revision
        {
            return Err("请重新核对文字和处理位置");
        }
        let preview = self
            .preview
            .take_if(|p| p.token == r["token"])
            .ok_or("请先预览要发送的文字")?;
        if preview.expires <= Instant::now()
            || preview.token != r["token"]
            || r["workflow"] != preview.workflow
            || Scope::read(session, &r["span"])? != preview.span
        {
            return Err("确认已失效，请重新核对选区");
        }
        let service = selected(session, "llm")?;
        let prompt = text::instruction(&preview.workflow, &session.preferences.custom_prompt)
            .ok_or("请先选择需要整理的工作流")?;
        if r["service"] != json!(service) || r["instruction"] != prompt {
            return Err("本次流程、要求或服务已变化，请重新预览");
        }
        let original = preview.span.fragment(session)?.to_string();
        if original.trim().is_empty() || original.len() > 16384 {
            return Err("请选择有效的短文本");
        }
        Ok((service, preview.span, original, prompt))
    }

    pub fn handle(
        &mut self,
        session: &mut Session,
        r: &Value,
        callback: impl FnOnce(Reply) + Send + 'static,
    ) -> Result<Option<Value>> {
        let cmd = r["type"].as_str().unwrap_or("");
        if self.streaming() {
            if matches!(cmd, "voice_cancel" | "voice_discard")
                && self.capture.as_deref() == r["job"].as_str()
            {
                self.cancel_stream(session, "已取消实时听写，不会采用迟到的结果。");
                return Ok(Some(self.state()));
            }
            if matches!(
                cmd,
                "draft"
                    | "voice_leave"
                    | "undo_draft"
                    | "clear_draft"
                    | "correct_apply"
                    | "voice_adopt"
                    | "voice_group_adopt"
                    | "voice_group"
            ) {
                self.cancel_stream(session, "上下文改变，已结束本次实时听写。");
            }
        }
        if matches!(cmd, "voice_undo" | "voice_cancel" | "voice_discard")
            && self.capture.is_some()
            && self.capture.as_deref() == r["job"].as_str()
            && self.computer.is_some()
        {
            self.end_panel(session, "已取消本段，未继续识别");
            return Ok(Some(self.state()));
        }
        self.expire(session);
        if cmd.starts_with("ime_") {
            return self.manual_input(session, r).map(Some);
        }
        if !matches!(
            cmd,
            "voice_state"
                | "snapshot"
                | "device"
                | "draft_painted"
                | "diagnostic_drop"
                | "rewrite_drop"
        ) {
            self.input = None;
        }
        if matches!(
            cmd,
            "diagnostic_preview" | "diagnostic_export" | "diagnostic_drop" | "draft_painted"
        ) {
            return self.report_action(session, r).map(Some);
        }
        if cmd.starts_with("destination_") {
            return self.destination_request(session, r).map(Some);
        }
        if cmd == "voice_leave" {
            self.leave_destination(session);
        }
        if matches!(
            cmd,
            "draft"
                | "voice_leave"
                | "undo_draft"
                | "clear_draft"
                | "voice_adopt"
                | "correct_apply"
                | "voice_group_adopt"
                | "voice_start"
                | "voice_retake"
        ) {
            self.preview = None;
        }
        if cmd == "rewrite_drop" {
            if self.preview.as_ref().is_some_and(|p| r["token"] == p.token) {
                self.preview = None;
            }
            return Ok(Some(Value::Null));
        }
        if matches!(
            cmd,
            "draft"
                | "voice_adopt"
                | "undo_draft"
                | "clear_draft"
                | "correct_apply"
                | "rewrite"
                | "voice_leave"
        ) {
            self.close_group();
        }
        if matches!(
            cmd,
            "lock" | "private" | "emergency" | "save" | "rollback" | "import_apply"
        ) {
            let privacy_change = cmd == "save"
                && r["preferences"]["private_apps"] != json!(session.preferences.private_apps);
            let discards_text =
                cmd == "save" && session.no_retention() && !session.scratch.is_empty();
            if (privacy_change || discards_text)
                && (r["clear_session"] != true
                    || r["revision"] != session.revision
                    || !session.draft_origin(r)
                    || r["edit"]
                        .as_str()
                        .is_none_or(|v| v != session.edit.to_string()))
            {
                return Err("请先按当前版本确认清空草稿，再保存隐私设置");
            }
            self.stop(session, session.no_retention() || cmd == "private");
            if cmd == "save" {
                if let Some(marks) = session.save_marks.as_mut() {
                    marks.stopped = Some(Instant::now());
                }
                let previous = session.preferences.private_apps.clone();
                let saved = match session.handle(r) {
                    Ok(v) => v,
                    Err(e) => {
                        if privacy_change
                            && !session
                                .store
                                .settings()
                                .is_ok_and(|(_, p)| p.private_apps == previous)
                        {
                            self.stop(session, true);
                            session.clear_draft();
                            return Err(
                                "私密设置状态未能确认，已清除本次临时内容。请重新打开轻遥核对。",
                            );
                        }
                        return Err(e);
                    }
                };
                if privacy_change || session.no_retention() {
                    self.stop(session, true);
                    session.clear_draft();
                    return Ok(Some(session.snapshot()?));
                }
                return Ok(Some(saved));
            }
            return Ok(None);
        }
        if !matches!(
            cmd,
            "voice_state"
                | "service_probe"
                | "service_sample"
                | "service_stop"
                | "rewrite_preview"
                | "voice_group"
                | "voice_group_adopt"
                | "voice_split"
                | "voice_edit"
                | "voice_undo"
                | "voice_retake"
                | "voice_leave"
                | "voice_start"
                | "voice_finish"
                | "voice_begin"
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
        if session.private_context() {
            return Err("当前不允许使用语音或外部服务");
        }
        if cmd == "voice_state" {
            return Ok(Some(self.state()));
        }
        if cmd == "service_sample" {
            return providers::sample(r).map(Some);
        }
        if cmd == "service_stop" {
            self.stop_probe(Some(r["job"].as_str().ok_or("请选择要取消的测试")?));
            return Ok(Some(self.state()));
        }
        if matches!(
            cmd,
            "voice_start"
                | "voice_retake"
                | "voice_retry"
                | "rewrite"
                | "service_probe"
                | "vault_save"
                | "vault_remove"
        ) && (r["confirmed"] != true
            || r["revision"].as_u64() != Some(session.revision)
            || session.store.settings()?.0 != session.revision)
        {
            return Err("请重新确认内容和处理位置");
        }
        let job = r["job"].as_str().unwrap_or("");
        if matches!(
            cmd,
            "voice_start"
                | "voice_retake"
                | "voice_retry"
                | "rewrite"
                | "speak"
                | "inputs"
                | "service_probe"
        ) {
            Self::require_front(session)?;
        }
        if matches!(cmd, "voice_start" | "voice_retake")
            && r["destination"]
                .as_str()
                .and_then(|n| n.parse::<u64>().ok())
                != Some(self.destination_number())
        {
            return Err("本次去向已变化，请重新准备");
        }
        if matches!(
            cmd,
            "voice_start" | "voice_retake" | "voice_retry" | "rewrite_preview" | "rewrite"
        ) {
            self.check_pin(session)?;
        }
        if cmd == "inputs" {
            if self.capturing()
                || session.preferences.microphone != "computer"
                || r["revision"] != session.revision
            {
                return Err("请在本机选择电脑麦克风并结束上次录音");
            }
            let list = session.call(json!({"type":"inputs"}))?;
            return self.prepare_inputs(session, &list).map(Some);
        }
        match cmd {
            "service_probe" => self.start_probe(session, r, callback)?,
            "voice_group" => {
                if self.capture.is_some() {
                    return Err("请先完成本段");
                }
                if r["enabled"] == true {
                    self.new_slot(false)?;
                    if self.group.is_some() || r["confirmed"] != true {
                        return Err("请明确开始新的多段草稿");
                    }
                    self.book.finish();
                    self.group = Some(format!("{:016x}", local_ref()?));
                } else {
                    self.close_group();
                }
            }
            "voice_leave" => {}
            "voice_undo" if self.slots.iter().any(|s| s.job == job && s.retaking) => {
                let recording = self.capture.as_deref() == Some(job);
                if recording {
                    self.capture = None;
                    self.level = 0;
                }
                self.cancel_take(job);
                if recording {
                    session.call(json!({"type":"voice_cancel","job":job}))?;
                }
            }
            "voice_edit" | "voice_undo" => self.revise(session, r, job, cmd == "voice_undo")?,
            "voice_group_adopt" | "voice_split" => {
                let before = Instant::now();
                self.group_change(session, r, cmd == "voice_group_adopt")?;
                if cmd == "voice_group_adopt" {
                    return Ok(Some(self.adoption(session, before)));
                }
            }
            "voice_start" | "voice_retake" => {
                if let Some(id) = self.stage_take(session, r)? {
                    if !session.inventory.current(r) || !self.launch_valid(session) {
                        self.launch = None;
                        self.capture = None;
                        self.cancel_take(&id);
                        return Err("设备或授权已改变，请重新确认");
                    }
                    let observe = self.slots.iter().any(|s| s.job == id && s.plain_remote);
                    if let Err(e) = session.call(json!({"type":"voice_start","source":"remote",
                        "job":id,"trackArrivals":observe}))
                    {
                        self.launch = None;
                        self.capture = None;
                        self.cancel_take(&id);
                        return Err(e);
                    }
                }
                return self.launch_receipt(session).map(Some);
            }
            "voice_begin" | "voice_finish" => self.press_panel(session, r)?,

            "voice_cancel" | "voice_discard" => {
                if self.capture.as_deref() == Some(job) {
                    self.capture = None;
                    self.level = 0;
                    self.label = "已取消本段".into();
                    self.cancel_take(job);
                    session.call(json!({"type":"voice_cancel","job":job}))?;
                } else if self.slots.iter().any(|s| s.job == job && s.retaking) {
                    self.cancel_take(job);
                    self.label = "重说已撤销".into();
                } else if cmd == "voice_discard"
                    && self.slots.iter().any(|v| {
                        v.job == job
                            && v.attempt == r["attempt"]
                            && !v.adopted
                            && v.failure.is_none()
                            && self.book.preview(v.ticket).is_none()
                    })
                {
                    // Immediate stop is only for a pending job. A retained
                    // result or failure needs its own reviewed removal.
                    self.remove(job);
                } else if cmd != "voice_discard" || self.slots.iter().any(|v| v.job == job) {
                    return Err("原录音已结束");
                }
            }
            "voice_adopt" => {
                let s = self
                    .slots
                    .iter_mut()
                    .find(|s| s.job == job)
                    .ok_or("片段不存在")?;
                if s.group.is_some() {
                    return Err("请先结束这一批，按序合并或拆分");
                }
                if !s.original.is_empty()
                    && (s.span.is_none()
                        || s.edit != session.edit
                        || s.revision != session.revision
                        || r["confirmed"] != true
                        || r["expected"] != json!(self.book.preview(s.ticket)))
                {
                    return Err("改写前的草稿已变化。请保留现稿并重新整理。");
                }
                if s.adopted {
                    return Err("本段已添加过");
                }
                let text = self.book.preview(s.ticket).ok_or("文字未完成")?;
                if !self.destination.permits_move(s, r, text, session.edit) {
                    return Err("这一段属于先前的去向，请逐段重新确认");
                }
                if r["before"].as_str() != Some(session.scratch.as_str()) {
                    return Err("草稿已经变化，请重新核对");
                }
                let draft = if let Some(span) = s.span.as_ref() {
                    if &Scope::read(session, &r["span"])? != span
                        || session.store.settings()?.0 != s.revision
                    {
                        return Err("请重新核对原选区和工作流");
                    }
                    crate::selection::require_review(&s.original, text, &r["reviewed"])?;
                    span.replace(session, &s.original, text)?
                } else if s.original.is_empty() && !session.scratch.is_empty() {
                    format!("{}\n{text}", session.scratch)
                } else {
                    text.to_string()
                };
                if draft.len() > 65536 {
                    return Err("草稿过长，请先保存已有内容");
                }
                let before = Instant::now();
                session.replace_reviewed(draft, s.span.as_ref(), text)?;
                s.adopted = true;
                return Ok(Some(self.adoption(session, before)));
            }
            "voice_retry" => {
                let source = self.stage_retry(session, r)?;
                if let Err(e) = self.spawn(session, job, source, callback) {
                    self.expire_launch(session);
                    self.launch = None;
                    if let Some(s) = self.slots.iter_mut().find(|s| s.job == job) {
                        self.gate.finish_take(&s.token);
                        self.book.fail(s.ticket);
                        s.failure = Some(e);
                        s.retaking = false;
                        if session.private_context() || s.revision != session.revision {
                            s.sample = None;
                        }
                    }
                    return Err(e);
                }
                return self.launch_receipt(session).map(Some);
            }
            "rewrite_preview" => {
                self.preview = None;
                self.new_slot(false)?;
                let service = selected(session, "llm")?;
                let span = Scope::read(session, &r["span"])?;
                let workflow = r["workflow"].as_str().ok_or("请先选择需要整理的工作流")?;
                let prompt = text::instruction(workflow, &session.preferences.custom_prompt)
                    .ok_or("请先选择需要整理的工作流")?;
                let original = span.fragment(session)?;
                let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
                let reply = json!({"token":token,"workflow":workflow,"span":span.summary(),"original":original,"prompt":prompt,"service":service});
                self.preview = Some(Review {
                    workflow: workflow.to_string(),
                    token,
                    span,
                    expires: Instant::now() + Duration::from_secs(60),
                });
                return Ok(Some(reply));
            }
            "rewrite" => {
                let (service, span, original, prompt) = self.consume_rewrite(session, r)?;
                let id = self.append(session, service, Vec::new(), original.clone())?;
                let index = self.index(&id)?;
                self.slots[index].span = Some(span);
                if let Err(e) =
                    self.spawn(session, &id, Source::Rewrite { original, prompt }, callback)
                {
                    self.cancel_take(&id);
                    return Err(e);
                }
            }
            "speak" => {
                let span = Scope::local(session, &r["span"])?;
                if self.capturing() {
                    return Err("请先结束收音");
                }
                if !self.gate.speech_allowed(self.speech_entered) {
                    return Err("朗读已取消");
                }
                self.narration.system_started();
                let outcome = session.call(json!({"type":"speak","text":span.fragment(session)?}));
                if !self.gate.speech_allowed(self.speech_entered) {
                    self.stop_reading(session)?;
                    return Err("朗读已取消");
                }
                if !outcome.is_ok_and(|v| v["ok"] == true) {
                    return Err("系统未确认朗读，请先点停读");
                }
            }
            "speech_stop" => {
                self.stop_reading(session)?;
            }
            "vault_save" | "vault_remove" => {
                let service = session
                    .preferences
                    .services
                    .iter()
                    .find(|s| s.id == r["id"])
                    .ok_or("服务不存在")?;
                if cmd == "vault_save" && service.is_realtime() {
                    return Err("本机实时协议不使用密钥");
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
                Self::require_front(session)?;
                self.changing_key(session, &service.id, cmd == "vault_remove")?;
                session.call(action)?;
            }
            _ => return Err("不支持的操作"),
        }
        Ok(Some(self.state()))
    }
}

#[cfg(test)]
mod workflow_tests;
#[cfg(test)]
mod tests {
    use super::*;
    use moteshift::storage::Store;

    pub(super) fn fixture(run: impl FnOnce(&mut Media, &mut Session) -> Result<()>) -> Result<()> {
        let path = std::env::temp_dir().join(format!("mote-media-{}", local_ref()?));
        let mut session = Session::new(Store::open(&path)?, true)?;
        let result = run(&mut Media::default(), &mut session);
        drop(session);
        std::fs::remove_dir_all(path).map_err(|_| "cleanup")?;
        result
    }

    #[test]
    fn partial_first_remote_take_leaves_no_audio_to_retry() -> Result<()> {
        fixture(|m, s| {
            let id = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            m.capture = Some(id.clone());
            let event = json!({"type":"pcm","job":id,"data":STANDARD.encode([1u8;478])});
            assert_eq!(
                m.native_event(s, &event, |_| panic!("partial")),
                Err("音频格式不正确")
            );
            assert!(!m.capturing() && m.workers.is_empty() && m.slots.is_empty());
            Ok(())
        })
    }

    #[test]
    fn partial_remote_take_cannot_start_recognition_or_destroy_the_prior_take() -> Result<()> {
        fixture(|m, s| {
            let id = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            assert!(m.book.complete(m.slots[0].ticket, "原识别"));
            let id = m.retake(s, &id, vec![])?;
            m.capture = Some(id.clone());
            let event = json!({"type":"pcm","job":id,"data":STANDARD.encode([1u8;482])});
            assert_eq!(
                m.native_event(s, &event, |_| panic!("partial")),
                Err("音频格式不正确")
            );
            assert!(!m.capturing() && m.workers.is_empty() && m.slots[0].sample.is_none());
            assert_eq!(m.book.preview(m.slots[0].ticket), Some("原识别"));
            Ok(())
        })
    }

    #[test]
    fn stale_pcm_during_validation_cannot_become_a_retry_or_replace_the_draft() -> Result<()> {
        for retake in [false, true] {
            fixture(|m, s| {
                s.replace_draft("原草稿".into(), false)?;
                let mut id = m.append(s, selected(s, "asr")?, vec![], String::new())?;
                if retake {
                    assert!(m.book.complete(m.slots[0].ticket, "原识别"));
                    id = m.retake(s, &id, vec![])?;
                }
                m.capture = Some(id.clone());
                let packet = json!({"job":id,"type":"pcm","data":STANDARD.encode([1u8;480])});
                let signal = s.inventory.changes.clone();
                std::thread::spawn(move || signal.announce())
                    .join()
                    .map_err(|_| "signal")?;
                // The dispatcher has not yet reached its usual cleanup pass.
                assert!(
                    m.native_event(s, &packet, |_| panic!("stale sample"))
                        .is_err()
                );
                assert!(!m.capturing() && m.workers.is_empty());
                assert!(m.slots.iter().all(|slot| slot.sample.is_none()));
                assert_eq!(s.scratch, "原草稿");
                if retake {
                    assert_eq!(m.book.preview(m.slots[0].ticket), Some("原识别"));
                }
                assert!(!m.native_event(s, &packet, |_| panic!("late sample"))?);
                Ok(())
            })?;
        }
        Ok(())
    }
    #[test]
    fn packet_observations_cannot_make_a_late_or_invalid_input_eligible() -> Result<()> {
        for (hints, packets, recorded) in [(false, 1, true), (true, 1, false), (false, 2, false)] {
            fixture(|m, s| {
                let terms = if hints {
                    vec!["synthetic".into()]
                } else {
                    vec![]
                };
                let job = m.append(s, selected(s, "asr")?, terms, String::new())?;
                let mut event = json!({"type":"pcm","job":"old","data":STANDARD.encode([1u8;480]),
                    "arrivals":{"packets":packets,"held_us":15000,"first_us":0,"last_us":0,"max_gap_us":null}});
                m.capture = Some(job.clone());
                assert!(!m.native_event(s, &event, |_| panic!("wrong job"))?);
                assert!(m.slots[0].timing.arrivals.is_none());
                event["job"] = json!(job);
                assert_eq!(
                    m.native_event(s, &event, |_| panic!("offline")),
                    Err("自测模式不连接真实服务")
                );
                assert_eq!(m.slots[0].timing.arrivals.is_some(), recorded);
                assert_eq!(m.slots[0].sample.as_deref().map(Vec::len), Some(480));
                assert!(m.workers.is_empty() && m.state()["rows"][0]["time"]["arrivals"].is_null());
                assert!(!m.native_event(s, &event, |_| panic!("duplicate"))?);
                Ok(())
            })?;
        }
        Ok(())
    }

    #[test]
    fn receipt_only_reports_complete_same_take_timing() -> Result<()> {
        let value = json!({"packets":3,"held_us":100_000,"first_us":0,
            "last_us":179_999,"max_gap_us":90_000});
        let probe = json!({"ok":true,"arrivals":value});
        assert!(packet_probe(&probe));
        assert_eq!(
            packet_times(&value, 1440).map(packet_snapshot),
            Some(value.clone())
        );
        for bytes in [0, 480, 1439, 1441, 1920] {
            assert_eq!(packet_times(&value, bytes), None);
        }
        for name in ["packets", "held_us", "first_us", "last_us", "max_gap_us"] {
            let mut old = value.clone();
            old.as_object_mut().ok_or("fixture object")?.remove(name);
            assert!(packet_times(&old, 1440).is_none());
            for wrong in [json!(null), json!(-1), json!(0.1), json!(false), json!("1")] {
                old[name] = wrong;
                assert_eq!(packet_times(&old, 1440), None);
            }
        }
        for (name, wrong) in [
            ("arbitrary", json!(1)),
            ("first_us", json!(180_000)),
            ("held_us", json!(99_999)),
            ("max_gap_us", json!(89_999)),
        ] {
            let mut bad = value.clone();
            bad[name] = wrong;
            assert_eq!(packet_times(&bad, 1440), None);
        }
        let mut one = json!({"packets":1,"first_us":0,"last_us":0,"max_gap_us":null,"held_us":0});
        assert_eq!(
            packet_times(&one, 480).map(packet_snapshot),
            Some(one.clone())
        );
        one["max_gap_us"] = json!(0);
        assert_eq!(packet_times(&one, 480), None);
        Ok(())
    }

    #[test]
    fn credential_repair_preserves_retry_and_unrelated_work() -> Result<()> {
        fixture(|m, s| {
            let a = selected(s, "asr")?;
            let mut b = a.clone();
            b.id = "alternate".into();
            b.url.push_str("/alt");
            assert_ne!(scoped(&a), scoped(&b));
            let a_id = m.append(s, a.clone(), vec![], String::new())?;
            let b_id = m.append(s, b.clone(), vec![], String::new())?;
            m.slots[0].sample = Some(Arc::new(vec![0, 0]));
            m.complete(
                s,
                Reply {
                    job: a_id,
                    attempt: 1,
                    answer: Err("服务未授权"),
                },
            );
            m.workers
                .insert((b_id.clone(), 1), m.slots[1].token.clone());
            let invalid = json!({"type":"vault_save","confirmed":true,"value":"invalid key","revision":s.revision,"id":a.id});
            assert_eq!(m.handle(s, &invalid, |_| {}).err(), Some("凭据格式无效"));
            m.changing_key(s, &a.id, false)?;
            assert!(m.slots[0].sample.is_some() && !m.slots[0].token.stopped());
            assert!(m.changing_key(s, &b.id, false).is_err());
            m.changing_key(s, &a.id, true)?;
            assert!(m.slots[0].sample.is_none() && m.slots[0].token.stopped());
            assert!(!m.slots[1].token.stopped());
            m.complete(
                s,
                Reply {
                    job: b_id,
                    attempt: 1,
                    answer: Ok(("independent".into(), Measurement::default())),
                },
            );
            assert_eq!(m.book.preview(m.slots[1].ticket), Some("independent"));
            Ok(())
        })
    }

    #[test]
    fn retry_checks_endpoint_attempt_and_renewed_term_consent() -> Result<()> {
        fixture(|m, s| {
            use moteshift::config::{Fields, Term};
            s.preferences.boundary = Boundary::Cloud;
            let a = selected(s, "asr")?;
            let mut alternate = a.clone();
            alternate.id = "alternate".into();
            alternate.mapping = Some(Fields {
                hints: "off".into(),
                ..Fields::standard("asr")
            });
            let mut cloud = a.clone();
            cloud.id = "outside".into();
            cloud.boundary = Boundary::Cloud;
            s.preferences.services.extend([alternate.clone(), cloud]);
            s.preferences.dictionaries.insert(
                s.preferences.dictionary.clone(),
                vec![Term {
                    source: "demo".into(),
                    replacement: String::new(),
                }],
            );
            s.revision = s.store.save(s.revision, &s.preferences)?;
            let job = m.append(s, a.clone(), vec!["demo".into()], String::new())?;
            let mut r = json!({"type":"voice_retry","attempt":1,"job":job,"service":"outside","terms":false});
            assert!(m.audio_target(s, &r).is_err());
            r["service"] = json!("alternate");
            let (actual, words) = m.audio_target(s, &r)?;
            assert_eq!(actual.id, alternate.id);
            assert!(words.is_empty());
            r["terms"] = json!(true);
            assert!(m.audio_target(s, &r).is_err());
            r["service"] = json!(a.id);
            assert!(m.audio_target(s, &r).is_err());
            r["confirmed"] = json!(true);
            r["revision"] = json!(s.revision);
            r["destination"] = m.state()["destination"]["tag"].clone();
            r["wordReview"] = m.prepare_words(
                s,
                &json!({"take":r,"project":s.preferences.dictionary,"indices":[0]}),
            )?;
            assert_eq!(m.audio_target(s, &r)?.1, vec!["demo"]);
            assert!(m.audio_target(s, &r).is_err());
            m.slots[0].service = alternate;
            m.slots[0].attempt = 2;
            assert!(m.audio_target(s, &r).is_err());
            r["type"] = json!("voice_retake");
            r["attempt"] = json!(2);
            r["terms"] = json!(false);
            r.as_object_mut().ok_or("fixture")?.remove("wordReview");
            assert!(m.audio_target(s, &r).is_err());
            r["service"] = json!("alternate");
            assert_eq!(m.audio_target(s, &r)?.0.id, "alternate");
            Ok(())
        })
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
                    answer: Ok(("kept".into(), Measurement::default())),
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
                        answer: Ok((word.to_string(), Measurement::default())),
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
                    answer: Ok(("late".into(), Measurement::default())),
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

#[cfg(test)]
mod sequence_tests {
    use super::*;

    fn exercise(run: impl FnOnce(&mut Media, &mut Session) -> Result<()>) -> Result<()> {
        let path = std::env::temp_dir().join(format!("ms-revision-{}", local_ref()?));
        let mut s = Session::new(moteshift::storage::Store::open(&path)?, true)?;
        let out = run(&mut Media::default(), &mut s);
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "cleanup")?;
        out
    }
    fn receive(media: &mut Media, s: &Session, id: &str, text: &str) {
        media.complete(
            s,
            Reply {
                job: id.to_owned(),
                attempt: 1,
                answer: Ok((text.to_string(), Measurement::default())),
            },
        );
    }
    #[test]
    fn dictionary_correction_and_manual_revision_cannot_reuse_old_categories() -> Result<()> {
        exercise(|m, s| {
            let mut p = s.preferences.clone();
            let terms = p.dictionaries.get_mut(&p.dictionary).ok_or("dictionary")?;
            terms.push(moteshift::config::Term {
                source: "别发布".into(),
                replacement: "发布".into(),
            });
            s.store.save(s.revision, &p)?;
            s.snapshot()?;
            s.replace_draft("甲 别发布 乙".into(), false)?;
            let span = json!({"text":"别发布","start":2,"end":5,"selected":true,"revision":s.revision,"edit":s.edit.to_string()});
            let preview = s.handle(&json!({"type":"correct","span":span}))?;
            assert_eq!(preview["text"], "发布");
            assert_eq!(preview["changes"][0]["kind"], "negative");
            let mut req = json!({"type":"correct_apply","span":span,"token":preview["token"],"confirmed":true,"proposed":"发布","reviewed":[]});
            assert!(s.handle(&req).is_err());
            assert_eq!(s.scratch, "甲 别发布 乙");
            req["reviewed"] = json!(["negative"]);
            req["token"] = s.handle(&json!({"type":"correct","span":span}))?["token"].clone();
            s.handle(&req)?;
            assert_eq!(s.scratch, "甲 发布 乙");
            assert_eq!(
                s.snapshot()?["restoredSelection"],
                json!({"start":2,"end":4,"edit":s.edit.to_string()})
            );
            assert!(s.handle(&req).is_err());
            let undo = s.handle(
                &json!({"type":"undo_draft","before":s.scratch,"edit":s.edit.to_string()}),
            )?;
            assert_eq!(
                undo["restoredSelection"],
                json!({"start":2,"end":5,"edit":s.edit.to_string()})
            );
            assert_eq!(undo["draft"], "甲 别发布 乙");

            let id = m.append(s, selected(s, "asr")?, vec![], "不要写".into())?;
            receive(m, s, &id, "写");
            assert_eq!(m.state()["rows"][0]["changes"][0]["kind"], "negative");
            m.revise(s, &json!({"before":"写","text":"写 0.5"}), &id, false)?;
            let pending = m.state();
            let reviewed = &pending["rows"][0]["changes"];
            assert_eq!(reviewed[0]["kind"], "quantity");
            assert_eq!(reviewed[1]["kind"], "negative");
            let next = m.slots[0].job.clone();
            m.revise(s, &json!({"before":"写 0.5"}), &next, true)?;
            assert_eq!(
                m.state()["rows"][0]["changes"].as_array().map(Vec::len),
                Some(1)
            );
            Ok(())
        })
    }
    fn three(m: &mut Media, s: &Session) -> Result<Vec<String>> {
        m.group = Some("the-group".into());
        (0..3)
            .map(|_| m.append(s, selected(s, "asr")?, vec![], String::new()))
            .collect()
    }
    fn cmd(m: &Media, s: &Session) -> Value {
        json!({"type":"voice_group_adopt","group":"the-group","before":s.scratch,"confirmed":true,
            "edit":s.edit.to_string(),"jobs":m.slots.iter().filter(|v|v.group.as_deref()==Some("the-group")).map(|v|&v.job).collect::<Vec<_>>(),
            "words":["A","B","C"]})
    }
    #[test]
    fn no_partial_merge_or_double_adoption_even_when_results_arrive_backwards() -> Result<()> {
        exercise(|m, s| {
            let ids = three(m, s)?;
            receive(m, s, &ids[2], "C");
            receive(m, s, &ids[0], "A");
            m.close_group();
            let old = cmd(m, s);
            assert!(m.group_change(s, &old, true).is_err());
            assert!(s.scratch.is_empty());
            receive(m, s, &ids[1], "B");
            m.group_change(s, &old, true)?;
            assert_eq!(s.scratch, "A\nB\nC");
            assert!(m.group_change(s, &old, true).is_err());
            let undo = json!({"type":"undo_draft","before":s.scratch,"edit":s.edit.to_string()});
            s.handle(&undo)?;
            assert!(s.scratch.is_empty() && s.handle(&undo).is_err());
            Ok(())
        })
    }

    #[test]
    fn cancelling_during_retake_transcription_restores_only_that_slot() -> Result<()> {
        exercise(|m, s| {
            let ids = three(m, s)?;
            for (job, name) in ids.iter().zip(["A", "B", "C"]) {
                receive(m, s, job, name);
            }
            let take = m.retake(s, &ids[1], vec![])?;
            m.workers
                .insert((take.clone(), 1), m.slots[1].token.clone());
            let discard = json!({"type":"voice_discard","job":take});
            m.handle(s, &discard, |_| {})?;
            let _ = m.handle(s, &discard, |_| {});
            assert_eq!(m.slots.len(), 3);
            assert_ne!(m.slots[1].job, take);
            receive(m, s, &take, "late");
            assert_eq!(m.book.preview(m.slots[1].ticket), Some("B"));
            m.close_group();
            m.group_change(s, &cmd(m, s), true)?;
            assert_eq!(s.scratch, "A\nB\nC");
            Ok(())
        })
    }

    #[test]
    fn adopting_a_previous_group_cannot_split_an_open_group_in_two() -> Result<()> {
        exercise(|m, s| {
            let ids = three(m, s)?;
            for (job, name) in ids.iter().zip(["A", "B", "C"]) {
                receive(m, s, job, name);
            }
            m.close_group();
            m.group = Some("second".into());
            let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            let req = cmd(m, s);
            let applied = m.group_change(s, &req, true);
            assert!(applied.is_err() || m.group.is_none());
            receive(m, s, &job, "D");
            m.close_group();
            let split = json!({"group":"second","jobs":[job],"confirmed":true});
            m.group_change(s, &split, false)
        })
    }

    #[test]
    fn ordinary_lock_roundtrip_preserves_draft_and_old_editor_message_cannot_erase_adoption()
    -> Result<()> {
        exercise(|_, s| {
            s.replace_draft("A".into(), false)?;
            let old = json!({"type":"draft","editorView":s.view.to_string(),"text":"AB","before":"A","edit":s.edit.to_string()});
            s.handle(&json!({"type":"lock"}))?;
            s.handle(&json!({"type":"unlock"}))?;
            assert_eq!(s.scratch, "A");
            assert!(s.handle(&old).is_err());
            let mut current = old.clone();
            current["editorView"] = json!(s.view.to_string());
            s.replace_draft("AX".into(), true)?;
            assert!(s.handle(&current).is_err());
            assert!(s.handle(&old).is_err());
            assert_eq!(s.scratch, "AX");
            Ok(())
        })
    }

    #[test]
    fn restored_audio_keeps_its_original_expiration_and_never_survives_revocation() -> Result<()> {
        exercise(|m, s| {
            let job = m.append(
                s,
                selected(s, "asr")?,
                vec!["synthetic".into()],
                String::new(),
            )?;
            m.slots[0].sample = Some(Arc::new(vec![1, 0]));
            m.complete(
                s,
                Reply {
                    job: job.clone(),
                    attempt: 1,
                    answer: Err("offline"),
                },
            );
            let start = m.slots[0].started;
            let id = m.retake(s, &job, vec![])?;
            m.capture = Some(id.clone());
            m.native_event(
                s,
                &json!({"type":"capture","phase":"cancelled","job":id}),
                |_| {},
            )?;
            assert_eq!(m.slots[0].started, start);
            assert!(m.slots[0].hints.is_empty());
            assert!(m.slots[0].sample.is_some());
            let job = m.slots[0].job.clone();
            let id = m.retake(s, &job, vec![])?;
            m.capture = Some(id);
            m.stop(s, false);
            assert!(m.slots[0].sample.is_none() && m.slots[0].prior.is_none());
            Ok(())
        })
    }
    #[test]
    fn cancelling_the_third_take_preserves_the_failed_second_before_older_text() -> Result<()> {
        exercise(|m, s| {
            let a = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            receive(m, s, &a, "first-text");
            let b = m.retake(s, &a, vec!["term".into()])?;
            let sample = Arc::new(vec![1, 0, 2, 0]);
            m.slots[0].sample = Some(sample.clone());
            m.complete(
                s,
                Reply {
                    job: b.clone(),
                    attempt: 1,
                    answer: Err("first retry"),
                },
            );
            let began = m.slots[0].started;
            let c = m.retake(s, &b, vec![])?;
            m.capture = Some(c.clone());
            m.native_event(
                s,
                &json!({"type":"capture","phase":"cancelled","job":c}),
                |_| panic!("no transfer"),
            )?;
            let restored = &m.slots[0];
            assert_eq!(restored.sample, Some(sample));
            assert_eq!(restored.started, began);
            assert_eq!(restored.failure, Some("first retry"));
            assert!(restored.hints.is_empty());
            assert!(
                restored.undo
                    && m.book.preview(restored.ticket).is_none()
                    && !restored.token.stopped()
            );
            assert!(!m.native_event(
                s,
                &json!({"type":"pcm","data":"AQE=","job":c}),
                |_| panic!("stale")
            )?);
            let id = m.slots[0].job.clone();
            m.handle(
                s,
                &json!({"type":"voice_undo","job":id,"before":null}),
                |_| panic!("no transfer"),
            )?;
            assert_eq!(m.book.preview(m.slots[0].ticket), Some("first-text"));
            assert!(m.slots[0].sample.is_none());
            Ok(())
        })
    }

    #[test]
    fn late_cancel_after_completed_retake_is_never_a_delete() -> Result<()> {
        exercise(|m, s| {
            let id = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            receive(m, s, &id, "before");
            let next = m.retake(s, &id, vec![])?;
            receive(m, s, &next, "after");
            assert!(
                m.handle(s, &json!({"type":"voice_cancel","job":next}), |_| {})
                    .is_err()
            );
            assert_eq!(m.book.preview(m.slots[0].ticket), Some("after"));
            m.handle(
                s,
                &json!({"type":"voice_undo","job":next,"before":"after"}),
                |_| {},
            )?;
            assert_eq!(m.book.preview(m.slots[0].ticket), Some("before"));
            Ok(())
        })
    }
    #[test]
    fn settings_timing_brackets_only_an_attempted_write_and_readback() -> Result<()> {
        exercise(|m, s| {
            assert!(s.save_marks.is_none());
            let first = s.revision;
            let mut next = s.preferences.clone();
            next.theme = "dark".to_owned();
            let request = json!({"type":"save","revision":first,"preferences":next});
            s.save_marks = Some(crate::session::SaveMarks::default());
            let response = m.handle(s, &request, |_| {})?.ok_or("missing result")?;
            assert_eq!(response["revision"], first + 1);
            assert_eq!(s.store.settings()?.1, next);
            let times = s.save_marks.take().ok_or("missing timing")?;
            let points = [times.stopped, times.writing, times.written, times.snapshot];
            assert!(points.iter().all(Option::is_some) && points.is_sorted());
            s.save_marks = Some(crate::session::SaveMarks::default());
            assert!(m.handle(s, &request, |_| {}).is_err());
            let stale = s.save_marks.take().ok_or("missing timing")?;
            assert!(
                stale.stopped.is_some()
                    && stale.writing.is_none()
                    && stale.written.is_none()
                    && stale.snapshot.is_none()
            );
            assert_eq!(s.store.settings()?.0, first + 1);
            let mut invalid = request;
            invalid["revision"] = json!(s.revision);
            invalid["preferences"]["theme"] = json!("not-a-theme");
            s.save_marks = Some(crate::session::SaveMarks::default());
            assert!(m.handle(s, &invalid, |_| {}).is_err());
            let invalid = s.save_marks.take().ok_or("missing timing")?;
            assert!(
                invalid.writing.is_some()
                    && invalid.written.is_some()
                    && invalid.snapshot.is_none()
            );
            assert_eq!(s.store.settings()?, (first + 1, next));
            Ok(())
        })
    }

    #[test]
    fn invalid_preferences_and_ordinary_lock_preserve_reviewable_text() -> Result<()> {
        exercise(|m, s| {
            let id = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            receive(m, s, &id, "retained");
            let mut p = s.preferences.clone();
            p.private_apps = vec!["other".into()];
            assert!(
                m.handle(
                    s,
                    &json!({"type":"save","preferences":p,"revision":100}),
                    |_| {}
                )
                .is_err()
            );
            assert_eq!(m.slots.len(), 1);
            m.handle(s, &json!({"type":"lock"}), |_| {})?;
            assert_eq!(m.book.preview(m.slots[0].ticket), Some("retained"));
            Ok(())
        })
    }
    #[test]
    fn private_text_needs_its_own_current_edit_before_saving_preferences() -> Result<()> {
        exercise(|m, s| {
            s.handle(&json!({"type":"private","enabled":true}))?;
            s.replace_draft("not public".into(), false)?;
            let mut r = json!({"type":"save","preferences":s.preferences,"revision":s.revision,
                "editorView":s.view.to_string(),"edit":s.edit.to_string()});
            assert!(m.handle(s, &r, |_| {}).is_err());
            r["clear_session"] = json!(true);
            s.replace_draft("second".into(), false)?;
            assert!(m.handle(s, &r, |_| {}).is_err());
            assert_eq!(s.scratch, "second");
            r["edit"] = json!(s.edit.to_string());
            let saved = m.handle(s, &r, |_| {})?.ok_or("missing result")?;
            assert!(s.no_retention() && s.scratch.is_empty());
            assert_eq!(saved["wipe"], saved["edit"]);
            Ok(())
        })
    }

    #[test]
    fn private_listing_revokes_transfer_history_and_old_segments() -> Result<()> {
        exercise(|m, s| {
            let job = m.append(s, selected(s, "asr")?, vec![], String::new())?;
            receive(m, s, &job, "A");
            s.replace_draft("sensitive".into(), false)?;
            let mut next = s.preferences.clone();
            next.private_apps = vec!["MoteShift".into()];
            next.history_minutes = 1;
            let update = json!({"type":"save","preferences":next,"revision":s.revision,"clear_session":true,
                "editorView":s.view.to_string(),"edit":s.edit.to_string()});
            m.handle(s, &update, |_| {})?;
            assert!(s.private_context() && s.scratch.is_empty() && m.slots.is_empty());
            assert!(s.handle(&json!({"type":"history"})).is_err());
            assert!(
                s.handle(&json!({"type":"remember","text":"sensitive","revision":s.revision}))
                    .is_err()
            );
            Ok(())
        })
    }
}

#[cfg(test)]
mod rewrite_tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    #[test]
    fn history_limits_persistence_to_the_selected_fragment() -> Result<()> {
        let path = std::env::temp_dir().join(format!("history-scope-{}", local_ref()?));
        let mut session = Session::new(moteshift::storage::Store::open(&path)?, true)?;
        let mut prefs = session.preferences.clone();
        prefs.history_minutes = 5;
        session.store.save(session.revision, &prefs)?;
        session.snapshot()?;
        session.replace_draft("hiddenA chosen hiddenB".into(), false)?;
        let span = json!({"start":8,"end":14,"selected":true,"revision":session.revision,"edit":session.edit.to_string(),"text":"chosen"});
        let mut m = Media::default();
        let mut r = json!({"type":"history_save_review","revision":session.revision,"edit":session.edit.to_string(),"span":span});
        let plan = m.history_request(&mut session, &r)?;
        assert_eq!(plan["proof"]["data"]["text"], "chosen");
        r = json!({"type":"history_apply","token":plan["token"],"proof":plan["proof"],"revision":session.revision,"edit":session.edit.to_string(),"confirmed":true});
        m.history_request(&mut session, &r)?;
        assert!(m.history_request(&mut session, &r).is_err());
        r = json!({"type":"history_open","revision":session.revision,"edit":session.edit.to_string()});
        let list = m.history_request(&mut session, &r)?;
        assert_eq!(list["list"]["total"], 1);
        r["type"] = json!("history_detail");
        r["id"] = list["list"]["items"][0]["id"].clone();
        r["token"] = list["token"].clone();
        let item = m.history_request(&mut session, &r)?;
        assert_eq!(item["record"]["text"], "chosen");
        assert!(!item.to_string().contains("hidden"));
        drop(session);
        std::fs::remove_dir_all(path).map_err(|_| "cleanup")
    }
    #[test]
    fn selected_rewrite_transmits_only_the_span_and_applies_only_once()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let path = std::env::temp_dir().join(format!("rewrite-boundary-{}", local_ref()?));
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let mut s = Session::new(moteshift::storage::Store::open(&path)?, true)?;
        let mut prefs = s.preferences.clone();
        let mut svc = prefs.services[0].clone();
        svc.id = "test-llm".into();
        svc.kind = "llm".into();
        svc.model = "synthetic".into();
        svc.url = format!("http://{}/complete", listener.local_addr()?);
        prefs.selected.insert("llm".into(), svc.id.clone());
        prefs.services.push(svc);
        prefs.workflow = "W03".into();
        s.store.save(s.revision, &prefs)?;
        s.snapshot()?;
        let prefix = "private-before🧰 ";
        let original = "不要改 Git";
        let suffix = " private-after";
        s.replace_draft(format!("{prefix}{original}{suffix}"), false)?;
        let mut m = Media::default();
        let low = prefix.encode_utf16().count();
        let span = json!({"start":low,"end":low+original.encode_utf16().count(),"edit":s.edit.to_string(),
            "selected":true,"revision":s.revision,"text":original});
        let preview = m
            .handle(
                &mut s,
                &json!({"type":"rewrite_preview","span":span,"workflow":"W03"}),
                |_| {},
            )?
            .ok_or("missing preview")?;
        assert_eq!(preview["original"], original);
        let request = json!({"token":preview["token"],"confirmed":true,"revision":s.revision,"span":span,
                "workflow":preview["workflow"],"instruction":preview["prompt"],"service":preview["service"]});
        let (service, range, slice, prompt) = m.consume_rewrite(&s, &request)?;
        assert!(m.consume_rewrite(&s, &request).is_err());
        let server = std::thread::spawn(move || -> std::io::Result<Vec<u8>> {
            let (mut stream, _) = listener.accept()?;
            stream.set_read_timeout(Some(Duration::from_secs(2)))?;
            let mut total = Vec::new();
            let mut packet = [0u8; 1024];
            while total.len() < 65536 {
                let n = stream.read(&mut packet)?;
                if n == 0 {
                    break;
                }
                total.extend_from_slice(&packet[..n]);
                if let Some(at) = total.windows(4).position(|b| b == b"\r\n\r\n") {
                    let body = &total[at + 4..];
                    if serde_json::from_slice::<Value>(body).is_ok() {
                        break;
                    }
                }
            }
            let answer = r#"{"choices":[{"message":{"content":"请保留 Git"}}]}"#;
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                answer.len()
            )?;
            Ok(total)
        });
        let cancel = Cancel::default();
        let response = Transfer {
            service: &service,
            allowed: Boundary::Local,
            key: None,
            cancel: &cancel,
        }
        .rewrite_timed(&slice, &prompt)?;
        let bytes = server.join().map_err(|_| "server")??;
        let actual = String::from_utf8(bytes)?;
        assert!(actual.contains(original));
        assert!(!actual.contains("private-before") && !actual.contains("private-after"));
        let job = m.append(&s, service, vec![], slice)?;
        m.slots[0].span = Some(range);
        m.complete(
            &s,
            Reply {
                job: job.clone(),
                attempt: 1,
                answer: Ok(response),
            },
        );
        let mut apply = json!({"type":"voice_adopt","job":job,"confirmed":true,"expected":"请保留 Git","before":s.scratch,"span":span});
        let preview = m.state();
        let changes = &preview["rows"][0]["changes"];
        assert_eq!(changes[0]["kind"], "negative");
        assert_eq!(changes[1]["kind"], "term");
        assert!(!changes.to_string().contains("private-"));
        for bad in [
            Value::Null,
            json!([]),
            json!(true),
            json!(["negative"]),
            json!(["term", "negative"]),
            json!(["negative", "negative"]),
        ] {
            apply["reviewed"] = bad;
            assert!(m.handle(&mut s, &apply, |_| {}).is_err());
            assert_eq!(s.scratch, format!("{prefix}{original}{suffix}"));
        }
        apply["reviewed"] = json!(["negative", "term"]);
        apply["span"]["start"] = json!(0);
        assert!(m.handle(&mut s, &apply, |_| {}).is_err());
        apply["span"] = span;
        m.handle(&mut s, &apply, |_| {})?;
        assert_eq!(s.scratch, format!("{prefix}请保留 Git{suffix}"));
        assert!(m.handle(&mut s, &apply, |_| {}).is_err());
        let undo =
            s.handle(&json!({"type":"undo_draft","edit":s.edit.to_string(),"before":s.scratch}))?;
        assert_eq!(undo["restoredSelection"]["start"], low);
        assert_eq!(
            undo["restoredSelection"]["end"],
            low + original.encode_utf16().count()
        );
        assert_eq!(undo["draft"], format!("{prefix}{original}{suffix}"));
        drop(s);
        std::fs::remove_dir_all(path)?;
        Ok(())
    }
}
