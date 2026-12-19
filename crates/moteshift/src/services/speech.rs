//! Explicit speech synthesis. Accept only a bounded, complete PCM16 WAVE.
//! Never hand an arbitrary service response to a platform media decoder.
use super::*;
use zeroize::Zeroizing;

const BAD: &str = "需返回完整的 16 位 PCM WAV，最多两分钟，文件不超过 12 MiB";
const LIMIT: u64 = 12 * 1024 * 1024;

/// In-memory mono samples for local playback. Not a transport DTO.
pub struct Speech {
    rate: u32,
    mono: Zeroizing<Vec<i16>>,
}
impl Speech {
    /// Channel rate in samples per second, independently validated.
    pub fn rate(&self) -> u32 {
        self.rate
    }
    /// Bounded, nonempty, signed PCM16. No metadata or padding.
    pub fn samples(&self) -> &[i16] {
        &self.mono
    }
    /// Device-independent audio duration rounded up to a millisecond.
    pub fn duration_ms(&self) -> u64 {
        (self.mono.len() as u64 * 1000).div_ceil(u64::from(self.rate))
    }

    /// Parse one in-memory RIFF/WAVE body with explicit sizes. Never
    /// infer missing bytes, accept truncated chunks, or synthesize silence.
    pub fn from_wave(bytes: &[u8]) -> Result<Self> {
        fn u32_at(b: &[u8], offset: usize) -> Result<u32> {
            Ok(u32::from_le_bytes(
                b.get(offset..offset + 4)
                    .ok_or(BAD)?
                    .try_into()
                    .map_err(|_| BAD)?,
            ))
        }
        fn u16_at(b: &[u8], offset: usize) -> Result<u16> {
            Ok(u16::from_le_bytes(
                b.get(offset..offset + 2)
                    .ok_or(BAD)?
                    .try_into()
                    .map_err(|_| BAD)?,
            ))
        }
        if bytes.len() < 44
            || bytes.len() as u64 > LIMIT
            || &bytes[..4] != b"RIFF"
            || &bytes[8..12] != b"WAVE"
            || u32_at(bytes, 4)? as usize != bytes.len() - 8
        {
            return Err(BAD);
        }
        let mut rest = &bytes[12..];
        let mut chunks = 0;
        let mut format = None;
        let mut data = None;
        while !rest.is_empty() {
            chunks += 1;
            if chunks > 64 || rest.len() < 8 {
                return Err(BAD);
            }
            let n = u32_at(rest, 4)? as usize;
            let (head, body) = rest.split_at(8);
            let payload = body.get(..n).ok_or(BAD)?;
            rest = body.get(n + n % 2..).ok_or(BAD)?;
            match &head[..4] {
                b"fmt " if format.is_none() && data.is_none() => {
                    if !(n == 16 || n == 18 && u16_at(payload, 16)? == 0)
                        || u16_at(payload, 0)? != 1
                        || u16_at(payload, 14)? != 16
                    {
                        return Err(BAD);
                    }
                    let rate = u32_at(payload, 4)?;
                    let channels = u16_at(payload, 2)?;
                    if !matches!(channels, 1 | 2)
                        || !(8000..=48000).contains(&rate)
                        || u16_at(payload, 12)? != channels * 2
                        || u32_at(payload, 8)? != rate * u32::from(channels) * 2
                    {
                        return Err(BAD);
                    }
                    format = Some((rate, usize::from(channels) * 2));
                }
                b"data" if data.is_none() && format.is_some() => data = Some(payload),
                b"JUNK" | b"LIST" | b"fact" | b"PAD " if n <= 65536 => {}
                _ => return Err(BAD),
            }
        }
        let (rate, alignment) = format.ok_or(BAD)?;
        let payload = data.ok_or(BAD)?;
        if payload.is_empty()
            || !payload.len().is_multiple_of(alignment)
            || payload.len() / alignment > 120 * rate as usize
        {
            return Err(BAD);
        }
        let mut mono = Zeroizing::new(Vec::with_capacity(payload.len() / alignment));
        for frame in payload.chunks_exact(alignment) {
            let sample = i16::from_le_bytes([frame[0], frame[1]]);
            mono.push(if alignment == 4 {
                let other = i16::from_le_bytes([frame[2], frame[3]]);
                ((i32::from(sample) + i32::from(other)) / 2) as i16
            } else {
                sample
            });
        }
        Ok(Self { rate, mono })
    }
}

/// Require an explicit voice and model. Neither can carry a URL, template,
/// custom header or command. The text is the exact user-approved fragment.
pub fn check_speech(service: &Service, text: &str, voice: &str) -> Result<()> {
    let code = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.');
    if service.kind != "tts"
        || service.mapping.is_some()
        || service.model.is_empty()
        || service.model.len() > 128
        || service.model.starts_with('/')
        || service.model.contains("..")
        || service.model.contains("//")
        || !service
            .model
            .bytes()
            .all(|c| code(c) || matches!(c, b'/' | b':'))
        || voice.is_empty()
        || voice.len() > 64
        || !voice.as_bytes()[0].is_ascii_alphanumeric()
        || !voice.bytes().all(code)
    {
        return Err("请核对朗读模型和音色编号");
    }
    if text.trim().is_empty()
        || text.chars().count() > 4096
        || text.chars().any(|c| {
            c.is_control() && !matches!(c, '\n' | '\t' | '\r')
                || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        })
    {
        return Err("请先选择一段不超过 4096 字的有效文字");
    }
    Ok(())
}
impl Transfer<'_> {
    /// One POST, no fallback. A successful response never starts playback.
    pub fn synthesize(&self, text: &str, voice: &str) -> Result<(Speech, Measurement)> {
        self.cancel.check()?;
        check_speech(self.service, text, voice)?;
        let body = Zeroizing::new(
            serde_json::to_vec(&json!({
                "input":text,"model":self.service.model,"voice":voice,"response_format":"wav"
            }))
            .map_err(|_| BAD)?,
        );
        let (data, timing) = self.request("application/json", &body, LIMIT)?;
        let data = Zeroizing::new(data);
        self.cancel.check()?;
        let clip = Speech::from_wave(&data)?;
        self.cancel.check()?;
        Ok((clip, timing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_mono_and_stereo_including_extremes_and_metadata() -> Result<()> {
        let mut data = wav(&[0, 128, 255, 127, 0, 64, 0, 64])?;
        let s = Speech::from_wave(&data)?;
        assert_eq!(s.samples(), [i16::MIN, i16::MAX, 16384, 16384]);
        assert_eq!((s.rate(), s.duration_ms()), (16000, 1));
        data[22] = 2;
        data[28..32].copy_from_slice(&64000u32.to_le_bytes());
        data[32] = 4;
        data.splice(36..36, b"LIST\x03\0\0\0abc\0".iter().copied());
        let n = data.len() as u32 - 8;
        data[4..8].copy_from_slice(&n.to_le_bytes());
        assert_eq!(Speech::from_wave(&data)?.samples(), [0, 16384]);
        Ok(())
    }
    #[test]
    fn partial_compressed_duplicate_and_unbounded_data_never_reach_playback() -> Result<()> {
        let good = wav(&[2; 480])?;
        for len in 0..good.len() {
            assert!(Speech::from_wave(&good[..len]).is_err());
        }
        for (offset, bad) in [
            (0, 0),
            (8, 0),
            (12, 0),
            (16, 17),
            (20, 3),
            (22, 3),
            (24, 0),
            (28, 1),
            (32, 4),
            (34, 24),
            (36, 0),
            (40, 9),
        ] {
            let mut data = good.clone();
            data[offset] = bad;
            assert!(Speech::from_wave(&data).is_err(), "{offset}");
        }
        for extra in [
            &good[36..],
            &good[12..36],
            b"LIST\x01\0\0\0x",
            b"JUNK\xff\xff\xff\xff",
        ] {
            let mut data = good.clone();
            data.extend_from_slice(extra);
            let n = data.len() as u32 - 8;
            data[4..8].copy_from_slice(&n.to_le_bytes());
            assert!(Speech::from_wave(&data).is_err());
        }
        let mut too_long = wav(&vec![0; 1_920_002])?;
        too_long[24..28].copy_from_slice(&8000u32.to_le_bytes());
        too_long[28..32].copy_from_slice(&16000u32.to_le_bytes());
        assert!(Speech::from_wave(&too_long).is_err());
        Ok(())
    }
}
