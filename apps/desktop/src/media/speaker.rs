//! Local playback only. Bind an explicit endpoint and never follow a
//! change of the default output. The audio callback performs no I/O.
use super::*;
use cpal::{
    Device, DeviceId, DeviceType, InterfaceType, SampleFormat, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use moteshift::services::Speech;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const UNAVAILABLE: &str = "未找到唯一的本机播放设备，请重新核对音箱或耳机";
const FORMAT: &str = "设备不支持安全播放，未改用其他输出";
const LEASE_MS: u64 = 500;

#[derive(PartialEq, Eq)]
pub(super) struct Choice {
    id: DeviceId,
    pub(super) label: String,
    pub(super) ticket: String,
}
fn local(kind: DeviceType, transport: InterfaceType, confirmed_physical: bool) -> bool {
    if matches!(kind, DeviceType::Virtual | DeviceType::Microphone)
        || matches!(
            transport,
            InterfaceType::Virtual | InterfaceType::Network | InterfaceType::Aggregate
        )
    {
        return false;
    }
    confirmed_physical
        || (matches!(
            kind,
            DeviceType::Speaker
                | DeviceType::Headphones
                | DeviceType::Headset
                | DeviceType::HearingAid
                | DeviceType::Earpiece
        ) && matches!(
            transport,
            InterfaceType::BuiltIn
                | InterfaceType::Usb
                | InterfaceType::Pci
                | InterfaceType::Bluetooth
                | InterfaceType::Line
        ))
}
fn identify(device: &Device) -> Option<(DeviceId, String)> {
    let facts = device.description().ok()?;
    let id = device.id().ok()?;
    let label = facts.name().trim();
    if label.is_empty()
        || label.chars().count() > 128
        || label
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
    {
        return None;
    }
    let identity = format!(
        "{} {} {} {}",
        label,
        id.id(),
        facts.manufacturer().unwrap_or(""),
        facts.driver().unwrap_or("")
    )
    .to_lowercase();
    if [
        "virtual",
        "blackhole",
        "loopback",
        "cable input",
        "vb-audio",
        "remote audio",
        "airplay",
        "虚拟",
        "远程音频",
        "多输出",
        "aggregate",
    ]
    .iter()
    .any(|s| identity.contains(s))
    {
        return None;
    }
    #[cfg(target_os = "macos")]
    let physical = {
        let profile =
            crate::session::native(json!({"type":"speakerProfile","uid":id.id()})).ok()?;
        if profile["physical"] != true {
            return None;
        }
        true
    };
    #[cfg(windows)]
    let physical = {
        let value = crate::session::native(json!({"type":"speakerProfile","uid":id.id()})).ok()?;
        if value["activeRender"] != true {
            return None;
        }
        false
    };
    local(facts.device_type(), facts.interface_type(), physical).then(|| (id, label.to_owned()))
}
fn distinct(a: &str, b: &str) -> bool {
    let key = |s: &str| {
        s.split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    key(a) != key(b)
}
pub(super) fn list() -> Result<Vec<Choice>> {
    let mut items: Vec<Choice> = vec![];
    for (n, d) in cpal::default_host()
        .output_devices()
        .map_err(|_| UNAVAILABLE)?
        .enumerate()
    {
        if n >= 128 {
            return Err(UNAVAILABLE);
        }
        let Some((id, label)) = identify(&d) else {
            continue;
        };
        if items
            .iter()
            .any(|old| old.id == id || !distinct(&old.label, &label))
        {
            return Err(UNAVAILABLE);
        }
        items.push(Choice {
            id,
            label,
            ticket: format!("{:016x}", local_ref()?),
        });
    }
    if items.is_empty() {
        return Err(UNAVAILABLE);
    }
    Ok(items)
}

struct Signal {
    permit: Arc<Permit>,
    menu: Arc<Permit>,
    start: Instant,
    lease: AtomicU64,
    failed: AtomicBool,
    drained: AtomicBool,
    armed: AtomicBool,
}
impl Signal {
    fn new(permit: Arc<Permit>, menu: Arc<Permit>) -> Self {
        Self {
            permit,
            menu,
            start: Instant::now(),
            lease: AtomicU64::new(LEASE_MS),
            failed: AtomicBool::new(false),
            drained: AtomicBool::new(false),
            armed: AtomicBool::new(false),
        }
    }
    fn ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn live(&self) -> bool {
        !self.permit.stopped()
            && !self.menu.stopped()
            && !self.failed.load(Ordering::Acquire)
            && self.ms() < self.lease.load(Ordering::Acquire)
    }
    fn renew_at(&self, now: u64) -> bool {
        if self.permit.stopped()
            || self.menu.stopped()
            || self.failed.load(Ordering::Acquire)
            || self
                .lease
                .try_update(Ordering::AcqRel, Ordering::Acquire, |until| {
                    (now < until).then_some(now.saturating_add(LEASE_MS))
                })
                .is_err()
        {
            self.failed.store(true, Ordering::Release);
            return false;
        }
        true
    }
}

struct Render {
    clip: Speech,
    step: u64,
    rate: u32,
}
impl Render {
    fn exhausted(&self) -> bool {
        self.step >= self.clip.samples().len() as u64 * u64::from(self.rate)
    }
    fn fill<T: cpal::Sample + cpal::FromSample<f32>>(
        &mut self,
        out: &mut [T],
        channels: usize,
        signal: &Signal,
    ) {
        out.fill(T::EQUILIBRIUM);
        if !signal.live() || channels == 0 || self.rate == 0 {
            return;
        }
        let samples = self.clip.samples();
        for frame in out.chunks_exact_mut(channels) {
            if signal.permit.stopped() || signal.menu.stopped() || self.exhausted() {
                break;
            }
            let index = (self.step / u64::from(self.rate)) as usize;
            let mix = (self.step % u64::from(self.rate)) as f32 / self.rate as f32;
            let a = f32::from(samples[index]);
            let b = f32::from(samples.get(index + 1).copied().unwrap_or(samples[index]));
            // Leave headroom for unexpectedly loud providers.
            frame.fill(T::from_sample((a + (b - a) * mix) / 65536.0));
            self.step += u64::from(self.clip.rate());
        }
        if !signal.live() {
            out.fill(T::EQUILIBRIUM);
        }
    }
}

fn stream<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &Device,
    config: StreamConfig,
    clip: Speech,
    signal: Arc<Signal>,
) -> Result<Stream> {
    let channels = usize::from(config.channels);
    let mut render = Render {
        clip,
        step: 0,
        rate: config.sample_rate,
    };
    let mut through = None;
    let error = signal.clone();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], info| {
                if !signal.armed.load(Ordering::Acquire) {
                    data.fill(T::EQUILIBRIUM);
                    return;
                }
                if !signal.live() {
                    signal.failed.store(true, Ordering::Release);
                    data.fill(T::EQUILIBRIUM);
                    return;
                }
                let time = info.timestamp();
                if let Some(end) = through {
                    data.fill(T::EQUILIBRIUM);
                    if time.callback >= end {
                        signal.drained.store(true, Ordering::Release);
                    }
                    return;
                }
                render.fill(data, channels, &signal);
                if render.exhausted() {
                    let duration = Duration::from_secs_f64(
                        data.len() as f64 / channels as f64 / f64::from(render.rate),
                    );
                    through = time.playback.max(time.callback).checked_add(duration);
                    if through.is_none() {
                        signal.failed.store(true, Ordering::Release);
                    }
                }
            },
            move |_| error.failed.store(true, Ordering::Release),
            Some(Duration::from_secs(2)),
        )
        .map_err(|_| FORMAT)
}

pub(super) struct Playback {
    stream: Stream,
    signal: Arc<Signal>,
    device: Device,
    choice: Choice,
    next_check: Instant,
}
impl Playback {
    pub(super) fn open(
        clip: Speech,
        choice: Choice,
        permit: Arc<Permit>,
        menu: Arc<Permit>,
        recheck: impl FnOnce() -> Result<()>,
    ) -> Result<Self> {
        let device = cpal::default_host()
            .device_by_id(&choice.id)
            .ok_or(UNAVAILABLE)?;
        if !identify(&device).is_some_and(|(id, label)| id == choice.id && label == choice.label)
            || permit.stopped()
        {
            return Err(UNAVAILABLE);
        }
        let output = device.default_output_config().map_err(|_| FORMAT)?;
        let config = output.config();
        if !(16000..=192000).contains(&config.sample_rate) || !(1..=2).contains(&config.channels) {
            return Err(FORMAT);
        }
        let signal = Arc::new(Signal::new(permit, menu));
        let stream = match output.sample_format() {
            SampleFormat::F32 => stream::<f32>(&device, config, clip, signal.clone())?,
            SampleFormat::I16 => stream::<i16>(&device, config, clip, signal.clone())?,
            SampleFormat::I32 => stream::<i32>(&device, config, clip, signal.clone())?,
            _ => return Err(FORMAT),
        };
        if !signal.live() {
            return Err(UNAVAILABLE);
        }
        stream.play().map_err(|_| FORMAT)?;
        recheck()?;
        if !signal.live() || !device.id().is_ok_and(|id| id == choice.id) {
            return Err(UNAVAILABLE);
        }
        signal.armed.store(true, Ordering::Release);
        Ok(Self {
            stream,
            signal,
            device,
            choice,
            next_check: Instant::now(),
        })
    }
    /// Only the UI thread can extend a live output. A stalled UI cannot
    /// resume an expired stream when its event loop recovers.
    pub(super) fn poll(&mut self) -> Result<bool> {
        if self.signal.drained.load(Ordering::Acquire) {
            return Ok(true);
        }
        if Instant::now() >= self.next_check {
            if !identify(&self.device)
                .is_some_and(|(id, name)| id == self.choice.id && name == self.choice.label)
            {
                return Err(UNAVAILABLE);
            }
            self.next_check = Instant::now() + Duration::from_millis(350);
        }
        if !self.signal.renew_at(self.signal.ms()) {
            return Err(UNAVAILABLE);
        }
        Ok(false)
    }
}
impl Drop for Playback {
    fn drop(&mut self) {
        self.signal.permit.stop();
        let _ = self.stream.pause();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn virtual_and_ambiguous_devices_are_not_playback_targets() {
        assert!(!local(DeviceType::Virtual, InterfaceType::Usb, true));
        for transport in [
            InterfaceType::Virtual,
            InterfaceType::Aggregate,
            InterfaceType::Network,
        ] {
            assert!(!local(DeviceType::Speaker, transport, true));
        }
        assert!(!local(DeviceType::Unknown, InterfaceType::Unknown, false));
        assert!(!local(DeviceType::Speaker, InterfaceType::Unknown, false));
        assert!(local(
            DeviceType::Headphones,
            InterfaceType::Bluetooth,
            false
        ));
        assert!(!distinct("Studio  Speakers", "studio speakers"));
    }

    #[test]
    fn resample_without_playing_monotonic_end_and_no_audio_after_cut() -> Result<()> {
        let gate = Gate::default();
        for rate in [16000, 24000, 44100, 48000, 96000] {
            let pcm = [0, 64].repeat(160);
            let data = moteshift::services::wav(&pcm)?;
            let mut render = Render {
                clip: Speech::from_wave(&data)?,
                step: 0,
                rate,
            };
            let signal = Signal::new(
                gate.arm(gate.epoch(), "tts-sample", "sample"),
                gate.arm(gate.epoch(), "menu", "@speakers"),
            );
            let mut dst = vec![1f32; rate as usize / 50 + 20];
            render.fill(&mut dst, 2, &signal);
            let n = rate as usize / 50;
            assert!(
                render.exhausted()
                    && dst[..n].iter().all(|v| *v == 0.25)
                    && dst[n..].iter().all(|v| *v == 0.0)
            );
            render.step = 0;
            signal.permit.stop();
            render.fill(&mut dst, 2, &signal);
            assert!(render.step == 0 && dst.iter().all(|v| *v == 0.0));
        }
        let signal = Signal::new(
            gate.arm(gate.epoch(), "tts-test", "sample"),
            gate.arm(gate.epoch(), "menu", "@speakers"),
        );
        assert!(signal.renew_at(200));
        assert!(!signal.renew_at(700));
        assert!(!signal.renew_at(701) && !signal.live());
        Ok(())
    }
}
