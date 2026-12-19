//! Explicit physical route. Never open the operating system default stream.
//! The callback only consumes preallocated blocks and never touches the UI.
use super::{Frame, PACKET, Pipe, Result};
use cpal::{
    Device, DeviceId, DeviceType, InterfaceType, SampleFormat, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::sync::atomic::Ordering;

const ABSENT: &str = "未找到可核对的虚拟设备，未打开默认输出";
const FORMAT: &str = "虚拟通道格式不可用。请检查设备和采样率";

pub struct OutputChoice {
    id: DeviceId,
    pub label: String,
}

fn classify(label: &str, uid: &str, maker: &str, software: bool) -> bool {
    let name = label.to_ascii_lowercase();
    let id = uid.to_ascii_lowercase();
    let vendor = maker.to_ascii_lowercase();
    if cfg!(target_os = "macos") {
        return name.starts_with("blackhole ")
            && id.starts_with("blackhole")
            && software
            && vendor.contains("existential audio");
    }
    if cfg!(windows) {
        return (name.starts_with("cable input")
            || name.starts_with("cable-") && name.contains(" input"))
            && software
            && !id.is_empty()
            && vendor.contains("vb-audio");
    }
    false
}
fn describe(device: &Device) -> Option<OutputChoice> {
    let facts = device.description().ok()?;
    let software = facts.device_type() == DeviceType::Virtual
        || facts.interface_type() == InterfaceType::Virtual;
    let id = device.id().ok()?;
    let maker = format!(
        "{} {}",
        facts.manufacturer().unwrap_or(""),
        facts.driver().unwrap_or("")
    );
    // Full hardware and driver checks are independent of the mutable label.
    #[cfg(target_os = "macos")]
    let (maker, software) = if id.id().to_ascii_lowercase().starts_with("blackhole") {
        let native =
            crate::session::native(serde_json::json!({"type":"cableProfile","uid":id.id()}))
                .ok()?;
        (
            native["maker"].as_str()?.to_owned(),
            native["virtual"] == true,
        )
    } else {
        (maker, software)
    };
    if !classify(facts.name(), id.id(), &maker, software) {
        return None;
    }
    Some(OutputChoice {
        id,
        label: facts.name().to_string(),
    })
}

pub fn list() -> Result<Vec<OutputChoice>> {
    let host = cpal::default_host();
    let mut items = Vec::new();
    for device in host.output_devices().map_err(|_| ABSENT)?.take(128) {
        if let Some(choice) = describe(&device) {
            if items
                .iter()
                .any(|c: &OutputChoice| c.id == choice.id || c.label == choice.label)
            {
                return Err("存在重名虚拟通道，请保留唯一可核对的设备");
            }
            items.push(choice);
        }
    }
    Ok(items)
}

pub struct Output {
    stream: Stream,
    device: Device,
    id: DeviceId,
    checked: std::cell::Cell<Option<std::time::Instant>>,
    label: String,
}
impl Output {
    pub fn open(choice: &OutputChoice, pipe: &Pipe) -> Result<Self> {
        let device = cpal::default_host()
            .device_by_id(&choice.id)
            .ok_or(ABSENT)?;
        let live = describe(&device).ok_or(ABSENT)?;
        if live.id != choice.id || live.label != choice.label {
            return Err(ABSENT);
        }
        let native = device.default_output_config().map_err(|_| FORMAT)?;
        let config = native.config();
        if !(16000..=192000).contains(&config.sample_rate) || !(1..=64).contains(&config.channels) {
            return Err(FORMAT);
        }
        let stream = match native.sample_format() {
            SampleFormat::F32 => stream::<f32>(&device, config, pipe.clone())?,
            SampleFormat::I16 => stream::<i16>(&device, config, pipe.clone())?,
            SampleFormat::I32 => stream::<i32>(&device, config, pipe.clone())?,
            _ => return Err(FORMAT),
        };
        stream.play().map_err(|_| FORMAT)?;
        Ok(Self {
            stream,
            device,
            id: live.id,
            checked: std::cell::Cell::new(None),
            label: live.label,
        })
    }
    pub fn present(&self) -> bool {
        if !self.device.id().is_ok_and(|v| v == self.id) {
            return false;
        }
        // Keep the live stream/error callbacks and short foreground lease,
        // but do not enumerate the full endpoint inventory on every pulse.
        if self
            .checked
            .get()
            .is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(1))
        {
            return true;
        }
        let ok = cpal::default_host()
            .device_by_id(&self.id)
            .and_then(|d| describe(&d))
            .is_some_and(|choice| choice.id == self.id && choice.label == self.label);
        if ok {
            self.checked.set(Some(std::time::Instant::now()));
        }
        ok
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.stream.pause();
    }
}

fn stream<T>(device: &Device, config: StreamConfig, pipe: Pipe) -> Result<Stream>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let mut renderer = Renderer::new(pipe.clone(), config.sample_rate);
    device
        .build_output_stream(
            config,
            move |data: &mut [T], info| renderer.render(data, channels, info.timestamp()),
            move |_| pipe.cancel(),
            Some(std::time::Duration::from_secs(2)),
        )
        .map_err(|_| FORMAT)
}

/// Resample the mono RC003 signal without padding a final packet. The exact
/// phase is carried between callbacks and between 15 ms source packets.
struct Renderer {
    pipe: Pipe,
    rate: u32,
    phase: u32,
    offset: usize,
    current: Option<Frame>,
    audible_until: Option<cpal::StreamInstant>,
}
impl Renderer {
    fn new(pipe: Pipe, rate: u32) -> Self {
        Self {
            pipe,
            rate,
            phase: 0,
            offset: 0,
            current: None,
            audible_until: None,
        }
    }
    fn sample(&mut self) -> f32 {
        if !self.pipe.permitted() {
            self.current = None;
            return 0.0;
        }
        if self.current.is_none() {
            self.current = self.pipe.0.queue.pop().and_then(|(born, frame)| {
                if born.elapsed() >= std::time::Duration::from_millis(160) {
                    self.pipe.cancel();
                    None
                } else {
                    Some(frame)
                }
            });
            if self.current.is_none() {
                return 0.0;
            }
        }
        let Some(block) = self.current.as_ref() else {
            return 0.0;
        };
        let a = f32::from(block.0[self.offset]);
        let b = f32::from(block.0[(self.offset + 1).min(PACKET - 1)]);
        let sample = (a + (b - a) * (self.phase as f32 / self.rate as f32)) / 32768.0;
        self.phase += 16000;
        if self.phase >= self.rate {
            self.phase -= self.rate;
            self.offset += 1;
            if self.offset == PACKET {
                self.pipe.0.consumed.fetch_add(1, Ordering::AcqRel);
                self.offset = 0;
                self.current = None;
            }
        }
        sample
    }
    fn render<T: cpal::Sample + cpal::FromSample<f32>>(
        &mut self,
        output: &mut [T],
        channels: usize,
        time: cpal::OutputStreamTimestamp,
    ) {
        if !self.pipe.present() {
            self.pipe.cancel();
            output.fill(T::EQUILIBRIUM);
            return;
        }
        self.pipe.0.heartbeat.store(
            (self.pipe.0.start.elapsed().as_millis() as u64).max(1),
            Ordering::Release,
        );
        let already = self.pipe.0.consumed.load(Ordering::Acquire);
        // Completion is checked only on a later callback, after the entire
        // last output block reached its estimated presentation time.
        if self.pipe.0.finished.load(Ordering::Acquire)
            && self.pipe.0.queue.is_empty()
            && self.current.is_none()
            && self.pipe.0.count.load(Ordering::Acquire) == already
            && self.audible_until.is_some_and(|end| time.callback >= end)
        {
            self.pipe.0.drained.store(true, Ordering::Release);
        }
        self.fill(output, channels);
        if already != self.pipe.0.consumed.load(Ordering::Acquire) {
            let span = std::time::Duration::from_secs_f64(
                output.len() as f64 / channels as f64 / self.rate as f64,
            );
            self.audible_until = time.playback.max(time.callback).checked_add(span);
            if self.audible_until.is_none() {
                self.pipe.cancel();
            }
        }
    }
    fn fill<T: cpal::Sample + cpal::FromSample<f32>>(&mut self, output: &mut [T], channels: usize) {
        if !self.pipe.completed() && !self.pipe.present() {
            self.pipe.cancel();
        }
        for frame in output.chunks_mut(channels) {
            let value = T::from_sample(self.sample());
            // Feed only the first stereo pair. Silence every remaining lane.
            for (i, channel) in frame.iter_mut().enumerate() {
                *channel = if i < 2 { value } else { T::EQUILIBRIUM };
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn final_block_is_not_complete_until_its_playback_deadline() -> Result<()> {
        let p = Pipe::new();
        p.push(0, Frame([1200; PACKET]))?;
        p.finish(1)?;
        let mut renderer = Renderer::new(p.clone(), 48000);
        let mut data = [0i16; 2048];
        renderer.render(&mut data, 2, stamp(0, 10));
        assert!(!p.completed());
        assert_eq!(data[1439], 1200);
        assert_eq!(data[1440], 0);
        renderer.render(&mut data, 2, stamp(22, 32));
        assert!(!p.completed());
        renderer.render(&mut data, 2, stamp(44, 54));
        assert!(p.completed());
        Ok(())
    }
    fn stamp(now: u64, play: u64) -> cpal::OutputStreamTimestamp {
        cpal::OutputStreamTimestamp {
            callback: cpal::StreamInstant::from_millis(now),
            playback: cpal::StreamInstant::from_millis(play),
        }
    }
    #[test]
    fn short_tails_convert_at_common_device_rates_and_never_feed_extra_channels() -> Result<()> {
        for rate in [16000, 44100, 48000, 96000] {
            let pipe = Pipe::new();
            pipe.push(0, Frame([1234; PACKET]))?;
            pipe.push(1, Frame([2718; PACKET]))?;
            pipe.finish(2)?;
            let mut reader = Renderer::new(pipe.clone(), rate);
            let n = (rate as usize) * 30 / 1000;
            let mut out = vec![0i16; 4 * (n + 10)];
            for segment in out.chunks_mut(17 * 4) {
                reader.render(segment, 4, stamp(0, 10));
            }
            assert_eq!(out[0], 1234);
            assert_eq!(out[(n - 1) * 4], 2718);
            assert!(out[n * 4..].iter().all(|s| *s == 0));
            assert!(
                out.as_chunks::<4>()
                    .0
                    .iter()
                    .all(|f| f[0] == f[1] && f[2] == 0 && f[3] == 0)
            );
            assert!(!pipe.completed());
            reader.render(&mut [0i16; 16], 4, stamp(40, 60));
            assert!(pipe.completed());
        }
        Ok(())
    }
    #[test]
    fn cancelling_while_draining_removes_pending_samples_and_cannot_reopen() -> Result<()> {
        let p = Pipe::new();
        p.push(0, Frame([1000; PACKET]))?;
        p.finish(1)?;
        let mut reader = Renderer::new(p.clone(), 48000);
        assert_ne!(reader.sample(), 0.0);
        p.cancel();
        for _ in 0..1000 {
            assert_eq!(reader.sample(), 0.0);
        }
        assert!(!p.completed());
        assert!(!classify("speakers", "default", "ordinary", false));
        assert!(!classify("BlackHole 2ch", "physical", "", false));
        assert!(!classify(
            "BlackHole 2ch",
            "BlackHole2ch_UID",
            "Existential Audio Inc.",
            false
        ));
        assert!(!classify(
            "CABLE Input (VB-Audio Virtual Cable)",
            "physical",
            "ordinary",
            true
        ));
        if cfg!(target_os = "macos") {
            assert!(classify(
                "BlackHole 2ch",
                "BlackHole2ch_UID",
                "Existential Audio Inc.",
                true
            ));
        }
        if cfg!(windows) {
            assert!(classify(
                "CABLE Input",
                "software",
                "VB-Audio Virtual Cable",
                true
            ));
        }
        assert!(!classify("CABLE Input", "speakers", "", false));
        assert!(!classify("CABLE Input", "physical", "VB-Audio", false));
        Ok(())
    }
}
