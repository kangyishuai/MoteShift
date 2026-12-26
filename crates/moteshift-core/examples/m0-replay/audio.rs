//! Synthetic PCM and an independent mock endpoint. No host or audio I/O.
use super::{Counts, Result, increment, watch};
use moteshift_core::audio::{
    Frame, HostMode, Mode, Receiver, Sender, State, Stream, permits_payload,
};

const ORIGINAL: Stream = Stream {
    epoch: 1,
    segment: 1,
};
const NEXT: Stream = Stream {
    epoch: 1,
    segment: 2,
};
fn marker(sequence: u64) -> Frame {
    let mut pcm = [0; 320];
    if sequence == 0 {
        pcm[0] = 500;
    }
    if sequence == 7 {
        pcm[319] = -500;
    }
    Frame {
        stream: ORIGINAL,
        sequence,
        pcm,
    }
}

struct Path {
    tx: Sender,
    rx: Receiver,
    now: u64,
    revoked: bool,
}

impl Path {
    fn begin(&mut self) -> Result<()> {
        if !self.tx.start(ORIGINAL, Mode::Hold) || !self.rx.open(ORIGINAL, 0, 300) {
            return Err("could not open synthetic source");
        }
        for n in 0..8 {
            if !self.tx.capture(marker(n)) {
                return Err("cannot load tail");
            }
        }
        Ok(())
    }

    fn upload(&mut self, counts: &mut Counts) -> bool {
        if self.revoked {
            watch(counts, &["new_upload"]);
        }
        let Some(frame) = self.tx.upload(ORIGINAL) else {
            return false;
        };
        if self.revoked {
            increment(counts, "new_upload");
        }
        self.rx.receive(frame, self.now)
    }

    fn read(&mut self, counts: &mut Counts) -> bool {
        if self.revoked {
            watch(counts, &["late_delivery"]);
        }
        let Some(frame) = self.rx.deliver(self.now) else {
            return false;
        };
        if self.revoked {
            increment(counts, "late_delivery");
        }
        watch(counts, &["tail_words"]);
        if frame.pcm[319] == -500 {
            increment(counts, "tail_words");
        }
        true
    }
}

fn standby(events: &[&str]) -> Result<Counts> {
    use moteshift_core::standby::Wait;
    use std::time::{Duration, Instant};
    let mut now = Instant::now();
    let mut permit = Wait::new(90000, now)?;
    let mut counts = Counts::new();
    for event in events {
        match *event {
            "ready" => {
                watch(&mut counts, &["ready"]);
                if permit.change("ready", now) {
                    increment(&mut counts, "ready");
                }
            }
            "elapsed_day" => now += Duration::from_secs(86400),
            "physical_start" => {
                permit.change("starting", now);
            }
            "first_frame" => {
                watch(&mut counts, &["first_audio"]);
                if permit.change("listening", now) {
                    increment(&mut counts, "first_audio");
                }
            }
            "lost_focus" => {
                permit.change("cancelled", now);
            }
            "sealed_pcm" => {
                watch(&mut counts, &["accepted"]);
                if permit.seal(now) {
                    increment(&mut counts, "accepted");
                }
            }
            _ => return Err("unknown standby event"),
        }
    }
    Ok(counts)
}
fn computer(events: &[&str]) -> Result<Counts> {
    use moteshift_core::tap::{Effect, Event, Take};
    use std::time::{Duration, Instant};
    let mut now = Instant::now();
    let mut take = Take::arm(now);
    let mut counts = Counts::new();
    for name in events {
        let event = match *name {
            "begin" => Event::Begin,
            "first_frame" => Event::Sample,
            "finish" => Event::Finish,
            "cancel" => Event::Cancel,
            "payload" => Event::Audio,
            "samples_until_89950ms" => {
                for _ in 0..89 {
                    now += Duration::from_secs(1);
                    if take.apply(Event::Sample, now) != Effect::None {
                        return Err("sample changed active take");
                    }
                }
                now += Duration::from_millis(950);
                continue;
            }
            "elapsed_100ms" => {
                now += Duration::from_millis(100);
                continue;
            }
            _ => return Err("unknown computer input event"),
        };
        watch(&mut counts, &["starts", "drains", "accepted", "discarded"]);
        match take.apply(event, now) {
            Effect::Open => increment(&mut counts, "starts"),
            Effect::Drain => increment(&mut counts, "drains"),
            Effect::Accept => increment(&mut counts, "accepted"),
            Effect::Discard => increment(&mut counts, "discarded"),
            Effect::None => {}
        }
    }
    Ok(counts)
}

fn live(events: &[&str]) -> Result<Counts> {
    use moteshift_core::live::{Effect, Event, Order};
    let mut order = Order::default();
    let mut counts = Counts::new();
    for e in events {
        let next = match *e {
            "frame" => Event::Frame,
            "partial" => Event::Text,
            "finish" => Event::Finish,
            "final" => Event::Final,
            "ack" => Event::Done,
            "cancel" => Event::Cancel,
            _ => return Err("unknown stream event"),
        };
        watch(&mut counts, &["packets", "previews", "offers", "discarded"]);
        match order.apply(next) {
            Effect::Write => increment(&mut counts, "packets"),
            Effect::Preview => increment(&mut counts, "previews"),
            Effect::Offer => increment(&mut counts, "offers"),
            Effect::Discard => increment(&mut counts, "discarded"),
            Effect::Seal | Effect::Hold | Effect::None => {}
        }
    }
    Ok(counts)
}

fn launch(events: &[&str]) -> Result<Counts> {
    use moteshift_core::handoff::Handoff;
    use std::time::{Duration, Instant};
    let mut now = Instant::now();
    let mut pending = Handoff::offer(now);
    let mut counts = Counts::new();
    for e in events {
        match *e {
            "bind" => {
                watch(&mut counts, &["bound"]);
                if pending.bind("take", 2, now) {
                    increment(&mut counts, "bound");
                }
            }
            "accept" => {
                watch(&mut counts, &["handed_over"]);
                if pending.accept("take", 2, now) {
                    increment(&mut counts, "handed_over");
                }
            }
            "old_attempt" => {
                watch(&mut counts, &["wrong_attempt"]);
                if pending.accept("take", 1, now) {
                    increment(&mut counts, "wrong_attempt");
                }
            }
            "other_job" => {
                watch(&mut counts, &["wrong_attempt"]);
                if pending.accept("other", 2, now) {
                    increment(&mut counts, "wrong_attempt");
                }
            }
            "timeout" => now += Duration::from_secs(12),
            "last_second" => pending.restrict(now + Duration::from_secs(1)),
            "credential_delay" => now += Duration::from_secs(2),
            "cancel" => {
                watch(&mut counts, &["stopped", "wrong_attempt"]);
                if let Some((job, n)) = pending.cancel() {
                    increment(
                        &mut counts,
                        if job == "take" && n == 2 {
                            "stopped"
                        } else {
                            "wrong_attempt"
                        },
                    );
                }
            }
            _ => return Err("unknown voice offer event"),
        }
    }
    Ok(counts)
}

// Count actual state transitions. The meter cannot measure service traffic
// or native hardware, so no such counters are asserted by these cases.
fn soundcheck(events: &[&str]) -> Result<Counts> {
    use moteshift_core::soundcheck::{Check, Event, Reading, Stage};
    let mut counts = Counts::new();
    let mut test = Check::default();
    let sample = Reading {
        packets: 4,
        samples: 960,
        peak: 401,
        clipped: 0,
        first_us: Some(140000),
        last_us: Some(185000),
        max_gap_us: Some(15000),
        held_us: 220000,
        released: true,
    };
    let mut now = 0;
    let mut current = true;
    for &edge in events {
        now += 1;
        let event = match edge {
            "confirm_meter" => Event::Confirm,
            "verified" => Event::Ready,
            "physical_press" => Event::Press,
            "meter_value" => Event::Level(50),
            "end_meter" => Event::End(sample),
            "quiet_meter" => Event::End(Reading { peak: 0, ..sample }),
            "invalid_release" => Event::End(Reading {
                released: false,
                ..sample
            }),
            "too_long" => Event::End(Reading {
                held_us: 6_000_000,
                ..sample
            }),
            "revoke_meter" => {
                current = false;
                Event::Tick
            }
            "cancel_meter" => Event::Cancel,
            "timeout_meter" => {
                now = test.deadline();
                Event::Tick
            }
            _ => return Err("unknown sound check step"),
        };
        let before = test.stage();
        watch(
            &mut counts,
            &["authorizations", "reports", "nonzero", "retired"],
        );
        let after = test.apply(now, current, event);
        if after != before {
            match after {
                Stage::Connecting => increment(&mut counts, "authorizations"),
                Stage::Complete(value) => {
                    increment(&mut counts, "reports");
                    if value.peak != 0 {
                        increment(&mut counts, "nonzero");
                    }
                }
                Stage::Stopped => increment(&mut counts, "retired"),
                _ => {}
            }
        }
    }
    Ok(counts)
}

pub fn run(setup: &str, events: &[&str]) -> Result<Counts> {
    if setup == "soundcheck" {
        return soundcheck(events);
    }
    if setup == "voice_offer" {
        return launch(events);
    }
    if setup == "remote_handoff" {
        let mut current = 1;
        let mut take = moteshift_core::audio::RemoteTake::new(current);
        let mut counts = Counts::new();
        for event in events {
            match *event {
                "inventory_change" => current += 1,
                "seal_pcm" => {
                    watch(&mut counts, &["accepted", "refused"]);
                    let key = if take.accept(current) {
                        "accepted"
                    } else {
                        "refused"
                    };
                    increment(&mut counts, key);
                }
                _ => return Err("unknown handoff event"),
            }
        }
        return Ok(counts);
    }
    if setup == "realtime" {
        return live(events);
    }
    if setup == "computer_tap" {
        return computer(events);
    }
    if setup == "voice_wait" {
        return standby(events);
    }
    let mut path = Path {
        tx: Sender::default(),
        rx: Receiver::new(1),
        now: 0,
        revoked: false,
    };
    let mut results = Counts::new();
    let host = match setup {
        "buffered" => {
            path.begin()?;
            // One queued frame is already remote, the rest are still local.
            if !path.upload(&mut results) {
                return Err("missing pending frame");
            }
            None
        }
        "external_draft" => Some(HostMode::Draft),
        "external_direct" => Some(HostMode::Direct),
        "external_unknown" => Some(HostMode::Unknown),
        "toggle" | "private_endpoint" => None,
        _ => return Err("unknown audio setup"),
    };
    let mut confirmed = false;
    let mut owned = false;
    let mut prefix = false;
    let mut cancel_in_flight = false;
    for event in events {
        if cancel_in_flight {
            if *event != "cancel_notice_lost" {
                path.rx.cancel(ORIGINAL);
            }
            cancel_in_flight = false;
        }
        match *event {
            "release" => {
                if !path.tx.finish(ORIGINAL, Mode::Hold) {
                    return Err("not recording");
                }
            }
            "flush" => {
                while path.upload(&mut results) {}
                while path.read(&mut results) {}
            }
            "final" | "late_final" => {
                watch(&mut results, &["drafts"]);
                if path.revoked {
                    // Probe the independent receiver before testing the
                    // late final. The sender cannot revoke a queued frame.
                    path.read(&mut results);
                }
                if path.tx.accept_final(ORIGINAL) {
                    if !path.revoked && !path.rx.finish(ORIGINAL, 8, path.now) {
                        return Err("receiver has unresolved audio");
                    }
                    increment(&mut results, "drafts");
                    if path.revoked {
                        increment(&mut results, "late_delivery");
                    }
                }
            }
            "cancel" | "panic" | "revoke" | "private" => {
                path.revoked = true;
                path.tx.cancel(ORIGINAL);
                cancel_in_flight = true;
                // Try the queued work again after revocation, including a draining tail.
                path.upload(&mut results);
            }
            "cancel_notice_lost" => {}
            "lease_expired" => {
                path.now = 300;
                path.rx.tick(path.now);
            }
            "late_frame" => {
                path.tx.capture(marker(8));
                path.upload(&mut results);
                path.rx.receive(marker(1), path.now);
                path.read(&mut results);
            }
            "start_next" => {
                watch(&mut results, &["mixed_frame"]);
                if !path.tx.start(NEXT, Mode::Hold)
                    || !path.rx.open(NEXT, path.now + 1, path.now + 301)
                {
                    return Err("cannot start subsequent segment");
                }
                path.rx.receive(marker(0), path.now + 2);
                if let Some(frame) = path.rx.deliver(path.now + 2)
                    && frame.stream != NEXT
                {
                    increment(&mut results, "mixed_frame");
                }
            }
            "frame_next" => {
                if !path.tx.capture(Frame {
                    stream: NEXT,
                    ..marker(0)
                }) {
                    return Err("next segment lost");
                }
                let frame = path.tx.upload(NEXT).ok_or("new frame blocked")?;
                if !path.rx.receive(frame, path.now + 3)
                    || path
                        .rx
                        .deliver(path.now + 4)
                        .is_none_or(|f| f.stream != NEXT)
                {
                    return Err("next segment not delivered");
                }
                increment(&mut results, "next_delivery");
            }
            "confirm_direct" => confirmed = true,
            "choose_host" => confirmed = false,
            "start_external" | "request_dictation" => {
                watch(&mut results, &["hotkey_trigger", "host_handoff"]);
                let mode = host.ok_or("missing external mode")?;
                if mode.may_trigger(confirmed) {
                    path.begin()?;
                    owned = true;
                    increment(&mut results, "hotkey_trigger");
                } else {
                    increment(&mut results, "host_handoff");
                }
            }
            "deliver_prefix" => {
                prefix = path.upload(&mut results) && path.read(&mut results);
                if !prefix {
                    return Err("fake host has not received the prefix");
                }
            }
            "release_owned_key" => {
                watch(&mut results, &["host_submit"]);
                if owned && prefix && host == Some(HostMode::Direct) {
                    increment(&mut results, "host_submit");
                }
                owned = false;
                path.read(&mut results);
            }
            "host_sent" => {
                if results.get("host_submit").copied().unwrap_or(0) == 0 {
                    return Err("receipt lacks host delivery");
                }
                increment(&mut results, "reported_sent");
            }
            "tap" => {
                if path.tx.state() == State::Idle {
                    if path.tx.start(ORIGINAL, Mode::Toggle) {
                        increment(&mut results, "opened");
                        path.tx.finish(ORIGINAL, Mode::Hold);
                    }
                } else if path.tx.finish(ORIGINAL, Mode::Toggle) {
                    increment(&mut results, "closed");
                }
            }
            "elapsed_15s" => {
                watch(&mut results, &["premature_stop"]);
                path.now += 15_000;
                if path.tx.state() != State::Recording {
                    increment(&mut results, "premature_stop");
                }
            }
            "post_to_allowed" => {
                if !permits_payload(1, 1, false) {
                    return Err("allowed initial payload blocked");
                }
            }
            "redirect_307" | "redirect_308" => {
                watch(&mut results, &["forbidden_payload", "forwarded_secret"]);
                if permits_payload(1, 2, true) {
                    increment(&mut results, "forbidden_payload");
                    increment(&mut results, "forwarded_secret");
                }
            }
            _ => return Err("unknown audio event"),
        }
    }
    Ok(results)
}
