//! Explicit, bounded HTTP and local WebSocket transfers. No automatic redirect, proxy, fallback or retry.
pub mod editor;
mod observation;
pub mod realtime;
mod speech;
use crate::config::{Boundary, Fields, Service};
use crate::storage::{Result, local_ref};
use observation::ConnectionTime;
use serde_json::{Value, json};
pub use speech::{Speech, check_speech};
use std::io::{self, Read};
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};
use std::time::{Duration, Instant};

/// A cancellation belongs to one attempt. Check before sending each block and
/// before accepting the reply. Already delivered bytes cannot be recalled.
#[derive(Clone, Default)]
pub struct Cancel(Arc<AtomicU8>);

const STOPPED: u8 = 1;
const WRITING: u8 = 2;

// A stop never waits on a socket, nor can completion clear a concurrent
// cancellation. At most one already-admitted write can be in flight.
struct Admission<'a>(&'a AtomicU8);
impl Drop for Admission<'_> {
    fn drop(&mut self) {
        self.0.fetch_and(!WRITING, Ordering::Release);
    }
}

impl Cancel {
    /// Invalidate this attempt together with any clones held by workers.
    pub fn stop(&self) {
        self.0.fetch_or(STOPPED, Ordering::AcqRel);
    }
    /// Operations are never re-enabled after cancellation.
    pub fn stopped(&self) -> bool {
        self.0.load(Ordering::Acquire) & STOPPED != 0
    }
    fn admit(&self) -> Option<Admission<'_>> {
        self.0
            .compare_exchange(0, WRITING, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Admission(&self.0))
    }
    fn check(&self) -> Result<()> {
        if self.stopped() {
            Err("请求已取消")
        } else {
            Ok(())
        }
    }
}

struct Upload<'a> {
    start_before: Option<Instant>,
    data: &'a [u8],
    cancel: &'a Cancel,
}
impl Read for Upload<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.cancel.stopped() || self.start_before.is_some_and(|v| Instant::now() >= v) {
            return Err(io::Error::other("cancelled"));
        }
        let n = self.data.len().min(buffer.len()).min(16 * 1024);
        if n > 0 {
            self.start_before = None;
        }
        buffer[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// The API credential is supplied just in time by the native vault. Never log
/// this value, request contents, URI, provider error bodies or response text.
pub struct Transfer<'a> {
    /// Explicitly selected and previously reviewed endpoint.
    pub service: &'a Service,
    /// Effective boundary of all participating stages.
    pub allowed: Boundary,
    /// Credential fetched from this computer's secure store for this exact endpoint.
    pub key: Option<&'a str>,
    /// One cancellation token per request.
    pub cancel: &'a Cancel,
}

/// Measurements for a completed response. Network and server time overlap;
/// a missing provider measurement is unknown, not zero.
#[derive(Default, Clone, Copy)]
pub struct Measurement {
    /// Time inside the default connector. Excludes name resolution and host processing.
    pub connect_ms: Option<u64>,
    /// Milliseconds from the start of the HTTP attempt to the response headers.
    pub response_ms: u64,
    /// Time including upload, provider processing and full response transfer.
    pub total_ms: u64,
    /// Model duration explicitly reported by this service (Server-Timing).
    pub model_ms: Option<u64>,
}

fn model_duration(header: &str, total: u64) -> Option<u64> {
    // Accept a single, simple, unquoted metric. Do not guess how to split
    // a quoted description, combine duplicates, or copy arbitrary metadata.
    if header.len() > 4096 || header.contains(['"', '\\']) {
        return None;
    }
    let mut reports = header
        .split(',')
        .map(|entry| entry.split(';'))
        .filter_map(|mut parts| (parts.next()?.trim() == "model").then_some(parts));
    let model = reports.next()?;
    if reports.next().is_some() {
        return None;
    }
    let mut fields = model.map(str::trim).filter(|field| {
        field
            .split('=')
            .next()
            .is_some_and(|k| k.trim().eq_ignore_ascii_case("dur"))
    });
    let value = fields.next()?.split_once('=')?.1.trim();
    if fields.next().is_some()
        || value.is_empty()
        || !value.bytes().all(|b| b.is_ascii_digit() || b == b'.')
    {
        return None;
    }
    let ms = value.parse::<f64>().ok()?.round();
    if !ms.is_finite() || ms < 0.0 || ms > total as f64 {
        return None;
    }
    Some(ms as u64)
}

// A socket already waiting for bytes may remain blocked until the service
// timeout. A revoked attempt never drains the remaining response.
fn read_limited(mut stream: impl Read, cancel: &Cancel, limit: u64) -> Result<Vec<u8>> {
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    let mut block = zeroize::Zeroizing::new([0u8; 16384]);
    loop {
        cancel.check()?;
        let n = stream.read(&mut *block).map_err(|_| "响应过大或不完整")?;
        cancel.check()?;
        if n == 0 {
            return Ok(std::mem::take(&mut *bytes));
        }
        if (bytes.len() as u64).saturating_add(n as u64) > limit {
            return Err("响应过大或不完整");
        }
        bytes.extend_from_slice(&block[..n]);
    }
}

impl Transfer<'_> {
    fn request(
        &self,
        content_type: &str,
        data: &[u8],
        limit: u64,
    ) -> Result<(Vec<u8>, Measurement)> {
        self.request_before(content_type, data, limit, None)
    }
    fn request_before(
        &self,
        content_type: &str,
        data: &[u8],
        limit: u64,
        start_before: Option<Instant>,
    ) -> Result<(Vec<u8>, Measurement)> {
        self.cancel.check()?;
        if self.service.is_realtime() {
            return Err("实时服务不能用作文件请求");
        }
        let endpoint = self.service.transfer_url(self.allowed)?;
        if data.is_empty() || data.len() > 8 * 1024 * 1024 {
            return Err("请求内容为空或超过上限");
        }

        let config = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .max_redirects_will_error(false)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(u64::from(
                self.service.timeout_secs,
            ))))
            .timeout_connect(Some(Duration::from_secs(6)))
            .user_agent("MoteShift/desktop")
            .build();
        let connection = ConnectionTime::default();
        let agent = connection.agent(config);
        let mut request = agent
            .post(endpoint.as_str())
            .header("content-type", content_type)
            .header("content-length", data.len().to_string());
        if let Some(key) = self.key.filter(|s| !s.is_empty()) {
            if key.len() > 4096 || !key.bytes().all(|c| c.is_ascii_graphic()) {
                return Err("凭据格式无效");
            }
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        let mut reader = Upload {
            start_before,
            data,
            cancel: self.cancel,
        };
        self.cancel.check()?;
        let started = Instant::now();
        if start_before.is_some_and(|d| started >= d) {
            return Err("启动确认或录音已过期，未启动上传");
        }
        let mut response = request
            .send(ureq::SendBody::from_reader(&mut reader))
            .map_err(|_| "连接失败或超时。服务可能收到请求，请核对后决定是否重试。")?;
        self.cancel.check()?;
        let response_ms = started.elapsed().as_millis() as u64;
        match response.status().as_u16() {
            200..=299 => {}
            300..=399 => return Err("服务要求重定向，内容未转发"),
            401 | 403 => return Err("服务未授权，请检查凭据"),
            429 => return Err("服务繁忙或超出额度，已停止重试"),
            _ => return Err("服务未成功处理，请检查接口和模型"),
        }
        if self.service.kind == "tts" {
            let mut types = response.headers().get_all("content-type").iter();
            let mime = types
                .next()
                .and_then(|s| s.to_str().ok())
                .and_then(|s| s.split(';').next())
                .map(|s| s.trim().to_ascii_lowercase());
            if response.status().as_u16() != 200
                || types.next().is_some()
                || !matches!(
                    mime.as_deref(),
                    Some("audio/wav" | "audio/wave" | "audio/x-wav" | "audio/vnd.wave")
                )
            {
                return Err("朗读服务未返回完整的 WAV 音频类型");
            }
        }
        let body = read_limited(
            response.body_mut().with_config().limit(limit).reader(),
            self.cancel,
            limit,
        )?;
        self.cancel.check()?;
        let total_ms = started.elapsed().as_millis() as u64;
        let mut headers = response.headers().get_all("server-timing").iter();
        let model_ms = match (headers.next(), headers.next()) {
            (Some(value), None) => value
                .to_str()
                .ok()
                .and_then(|v| model_duration(v, total_ms)),
            _ => None,
        };
        Ok((
            body,
            Measurement {
                connect_ms: connection.milliseconds().filter(|n| *n <= response_ms),
                response_ms,
                total_ms,
                model_ms,
            },
        ))
    }

    /// A single approved WAV request. Hotwords are transmitted only when the caller supplies them.
    pub fn transcribe(&self, pcm: &[u8], hotwords: &[String]) -> Result<String> {
        Ok(self.transcribe_timed(pcm, hotwords)?.0)
    }

    /// Same authorization and operation, additionally observing transfer timings.
    pub fn transcribe_timed(
        &self,
        pcm: &[u8],
        hotwords: &[String],
    ) -> Result<(String, Measurement)> {
        self.transcribe_before(pcm, hotwords, None)
    }
    /// A manual retry must start before both the handoff and sample
    /// deadlines. Confirm before dispatch and again on the first body read.
    /// After admission the ordinary cancellation checks remain in force.
    pub fn transcribe_before(
        &self,
        pcm: &[u8],
        hotwords: &[String],
        start_before: Option<Instant>,
    ) -> Result<(String, Measurement)> {
        if start_before.is_some_and(|d| Instant::now() >= d) {
            return Err("启动确认或录音已过期，未启动上传");
        }
        let (bytes, metrics) = self.upload_audio(pcm, hotwords, start_before)?;
        Ok((extract_result(self.service, &bytes)?, metrics))
    }

    /// Test only the configured request and response shape. Neither recording nor
    /// user text is accepted here. A silent test can legitimately return "".
    pub fn test_format(&self) -> Result<Measurement> {
        match self.service.kind.as_str() {
            "asr" => {
                let (bytes, metrics) = self.upload_audio(&[0; 16000], &[], None)?;
                read_response(self.service, &bytes, true)?;
                Ok(metrics)
            }
            "llm" => {
                let (_, metrics) = self.rewrite_timed("OK", "Reply OK.")?;
                Ok(metrics)
            }
            _ => Err("这类服务没有可用的测试协议"),
        }
    }

    fn upload_audio(
        &self,
        pcm: &[u8],
        hotwords: &[String],
        start_before: Option<Instant>,
    ) -> Result<(Vec<u8>, Measurement)> {
        if self.service.kind != "asr" {
            return Err("服务类型不是语音识别");
        }
        let wav = wav(pcm)?;
        let boundary = format!("MoteShift{:016x}", local_ref()?);
        let mut data = Vec::with_capacity(wav.len() + 2048);
        let fields = self
            .service
            .mapping
            .clone()
            .unwrap_or_else(|| Fields::standard("asr"));
        fields.check("asr")?;
        check_terms(&fields, hotwords)?;
        let terms = hotwords.join(",");
        for (name, v) in [
            ("model", self.service.model.as_str()),
            (
                "response_format",
                if fields.request_json { "json" } else { "" },
            ),
            ("language", fields.language.as_str()),
            (fields.hints.as_str(), terms.as_str()),
        ] {
            if !v.is_empty() {
                data.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{v}\r\n").as_bytes());
            }
        }
        data.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"utterance.wav\"\r\nContent-Type: audio/wav\r\n\r\n",fields.file).as_bytes());
        data.extend_from_slice(&wav);
        data.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        self.request_before(
            &format!("multipart/form-data; boundary={boundary}"),
            &data,
            512 * 1024,
            start_before,
        )
    }

    /// One explicitly requested text-only transformation, with no tools enabled.
    pub fn rewrite(&self, source: &str, instruction: &str) -> Result<String> {
        Ok(self.rewrite_timed(source, instruction)?.0)
    }

    /// Like rewrite, with separate measured and provider-reported durations.
    pub fn rewrite_timed(&self, source: &str, instruction: &str) -> Result<(String, Measurement)> {
        let body = rewrite_body(self.service, source, instruction)?;
        let (bytes, metrics) = self.request("application/json", body.as_bytes(), 1024 * 1024)?;
        Ok((extract_result(self.service, &bytes)?, metrics))
    }
}

// Planning and actual transfers share the same serializer. No client,
// credential or connection is constructed when formatting a sample.
pub(crate) fn rewrite_body(service: &Service, source: &str, instruction: &str) -> Result<String> {
    if service.kind != "llm" || service.model.trim().is_empty() {
        return Err("请配置文字服务与模型");
    }
    if source.is_empty() || source.len() > 16384 || instruction.len() > 8192 {
        return Err("正文为空或过长");
    }
    Ok(json!({"model":service.model,"stream":false,
            "messages":[{"role":"system","content":instruction},{"role":"user","content":source}]})
    .to_string())
}

/// Apply exactly the same parser to an offline sample and to a live reply.
/// The selected value must be a bounded, nonempty string.
pub fn extract_result(service: &Service, bytes: &[u8]) -> Result<String> {
    read_response(service, bytes, false)
}

fn read_response(service: &Service, bytes: &[u8], silent: bool) -> Result<String> {
    if !matches!(service.kind.as_str(), "asr" | "llm") || bytes.len() > 1024 * 1024 {
        return Err("服务类型或响应长度无效");
    }
    let fields = service
        .mapping
        .clone()
        .unwrap_or_else(|| Fields::standard(&service.kind));
    fields.check(&service.kind)?;
    let value = crate::response::value(bytes).ok_or("服务返回的 JSON 格式有误或字段重复")?;
    let mut out = &value;
    for field in fields.result.split('/').skip(1) {
        check_meta(out, service.kind == "asr")?;
        out = out
            .pointer(&format!("/{field}"))
            .ok_or("返回文字位置不存在，请检查字段映射")?;
    }
    if silent && out.as_str() == Some("") {
        return Ok(String::new());
    }
    extract_text(out)
}

fn check_meta(value: &Value, audio: bool) -> Result<()> {
    if value.get("error").is_some_and(|e| !e.is_null()) {
        return Err("服务返回错误，未接受正文");
    }
    if audio {
        for (name, expected) in [
            ("sample_rate", 16000),
            ("sample_rate_hz", 16000),
            ("channels", 1),
        ] {
            if value
                .get(name)
                .is_some_and(|v| v.as_u64() != Some(expected))
            {
                return Err("服务回报的采样率或声道不是 16 kHz 单声道");
            }
        }
    }
    Ok(())
}

/// Validate the encoded form, including delimiter bytes, before collecting audio.
pub fn check_terms(fields: &Fields, hotwords: &[String]) -> Result<()> {
    if fields.hints == "off" && !hotwords.is_empty() {
        return Err("该服务不接受热词");
    }
    if hotwords.len() > 100
        || hotwords.iter().map(String::len).sum::<usize>() + hotwords.len().saturating_sub(1) > 8192
    {
        return Err("热词最多 100 个，总长度不能超过 8 KiB");
    }
    if hotwords.iter().any(|term| {
        term.trim().is_empty() || term.chars().any(char::is_control) || term.contains(',')
            || term.trim()!=term
            || term.chars().any(|c|matches!(c,'\u{ad}'|'\u{61c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
    }) {
        return Err("热词包含分隔逗号、空白项或不支持的字符");
    }
    Ok(())
}

fn extract_text(value: &Value) -> Result<String> {
    value
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 16384 && !s.contains('\0'))
        .map(str::to_string)
        .ok_or("没有可用文字，请检查响应格式或重说")
}

/// Wrap exact 16 kHz mono PCM16 little-endian samples without padding partial tails.
pub fn wav(pcm: &[u8]) -> Result<Vec<u8>> {
    if pcm.is_empty() || !pcm.len().is_multiple_of(2) || pcm.len() > 32000 * 90 {
        return Err("无声音、采样格式错误或超过 90 秒");
    }
    let n = pcm.len() as u32;
    let mut data = Vec::with_capacity(pcm.len() + 44);
    data.extend_from_slice(b"RIFF");
    data.extend_from_slice(&(n + 36).to_le_bytes());
    data.extend_from_slice(b"WAVEfmt ");
    data.extend_from_slice(&16u32.to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes());
    data.extend_from_slice(&1u16.to_le_bytes());
    data.extend_from_slice(&16000u32.to_le_bytes());
    data.extend_from_slice(&32000u32.to_le_bytes());
    data.extend_from_slice(&2u16.to_le_bytes());
    data.extend_from_slice(&16u16.to_le_bytes());
    data.extend_from_slice(b"data");
    data.extend_from_slice(&n.to_le_bytes());
    data.extend_from_slice(pcm);
    Ok(data)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_late_first_read_cannot_start_upload_and_a_zero_read_cannot_admit_it() {
        use super::*;
        let cancel = Cancel::default();
        let mut buffer = [0; 1];
        let mut body = Upload {
            data: b"sample",
            start_before: Some(Instant::now() + Duration::from_secs(4)),
            cancel: &cancel,
        };
        assert_eq!(body.read(&mut []).ok(), Some(0));
        assert!(body.start_before.is_some());
        body.start_before = Some(Instant::now());
        assert!(body.read(&mut buffer).is_err());
        assert_eq!(body.data, b"sample");
        let mut on_time = Upload {
            data: b"sample",
            start_before: Some(Instant::now() + Duration::from_secs(4)),
            cancel: &cancel,
        };
        assert_eq!(on_time.read(&mut buffer).ok(), Some(1));
        assert!(on_time.start_before.is_none());
        cancel.stop();
        assert!(on_time.read(&mut buffer).is_err());
        assert_eq!(on_time.data, b"ample");
    }
    #[test]
    fn revoked_response_is_not_read_to_the_end() {
        use super::*;
        struct Blocks(Cancel, usize);
        impl Read for Blocks {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.1 += 1;
                if self.1 == 2 {
                    self.0.stop();
                }
                if self.1 > 2 {
                    panic!("must not drain after revocation");
                }
                buffer[0] = 1;
                Ok(1)
            }
        }
        let cancel = Cancel::default();
        let mut input = Blocks(cancel.clone(), 0);
        assert!(read_limited(&mut input, &cancel, 100).is_err());
        assert_eq!(input.1, 2);
        assert_eq!(
            read_limited(&b"safe"[..], &Cancel::default(), 4)
                .ok()
                .as_deref(),
            Some(&b"safe"[..])
        );
        assert!(read_limited(&b"large"[..], &Cancel::default(), 4).is_err());
    }
    #[test]
    fn reported_model_duration_is_optional_bounded_and_unambiguous() {
        assert_eq!(
            super::model_duration("app;dur=5, model;dur=21.8", 43),
            Some(22)
        );
        for input in [
            "",
            "request;dur=10",
            "model;dur=NaN",
            "model;dur=300",
            "model;dur=-1",
            "model;dur=2,model;dur=4",
            "model;dur=2;dur=bad",
            "model;dur=3,model;dur=NaN",
            "model;dur=2;DUR=5",
            "model;dur=2;dur",
            "model;dur=20.9",
            "model;dur=1e1",
            "app;desc=\"other,model;dur=10\"",
        ] {
            assert_eq!(super::model_duration(input, 20), None);
        }
    }
}
