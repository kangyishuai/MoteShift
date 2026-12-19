//! A complete 160 ms synthetic buffer. No recording, playback or real ASR.
use moteshift_core::audio::{
    Frame, HostMode, Mode, Receiver, Sender, State, Stream, permits_payload,
};

const SOURCE: Stream = Stream {
    epoch: 6,
    segment: 2,
};
const NEXT: Stream = Stream {
    epoch: 6,
    segment: 3,
};

fn frame(sequence: u64) -> Frame {
    let mut pcm = [0; 320];
    pcm[0] = sequence as i16 + 1;
    pcm[319] = -(sequence as i16) - 1;
    Frame {
        stream: SOURCE,
        sequence,
        pcm,
    }
}

fn loaded() -> Sender {
    let mut sender = Sender::default();
    assert!(sender.start(SOURCE, Mode::Hold));
    assert!(!sender.start(SOURCE, Mode::Hold));
    for n in 0..8 {
        assert!(sender.capture(frame(n)));
    }
    sender
}

#[test]
fn release_preserves_every_sample_and_allows_one_final_only() {
    let mut sender = loaded();
    let mut receiver = Receiver::new(SOURCE.epoch);
    assert!(receiver.open(SOURCE, 0, 500));
    assert!(sender.finish(SOURCE, Mode::Hold));
    assert!(!sender.accept_final(SOURCE));
    for n in 0..8 {
        let Some(packet) = sender.upload(SOURCE) else {
            panic!("truncated tail")
        };
        assert!(receiver.receive(packet, n * 20));
    }
    assert!(sender.upload(SOURCE).is_none());
    for n in 0..8 {
        let Some(packet) = receiver.deliver(160) else {
            panic!("missing frame")
        };
        assert_eq!(packet.pcm, frame(n).pcm);
    }
    assert!(receiver.deliver(160).is_none());
    assert_eq!(sender.state(), State::AwaitingFinal);
    assert!(sender.accept_final(SOURCE));
    assert!(!sender.accept_final(SOURCE));
}

#[test]
fn cancel_at_every_drain_boundary_prevents_new_delivery_and_stale_final() {
    for already_sent in 0..=8 {
        let mut sender = loaded();
        let mut receiver = Receiver::new(SOURCE.epoch);
        assert!(receiver.open(SOURCE, 0, 300));
        assert!(sender.finish(SOURCE, Mode::Hold));
        for n in 0..already_sent {
            let Some(packet) = sender.upload(SOURCE) else {
                panic!("missing prefix")
            };
            assert!(receiver.receive(packet, n * 20));
        }
        assert!(sender.cancel(SOURCE));
        receiver.cancel(SOURCE);
        assert!(receiver.deliver(161).is_none());
        assert!(!sender.cancel(SOURCE));
        assert!(!sender.capture(frame(already_sent)));
        assert!(sender.upload(SOURCE).is_none());
        assert!(!sender.accept_final(SOURCE));
        assert!(!sender.start(SOURCE, Mode::Hold));
        assert!(sender.start(NEXT, Mode::Hold));
        assert!(receiver.open(NEXT, 162, 500));
        assert!(!sender.cancel(SOURCE));
        receiver.cancel(SOURCE);
        assert!(!receiver.receive(frame(0), 165));
        assert!(!sender.accept_final(SOURCE));
        assert!(sender.capture(Frame {
            stream: NEXT,
            ..frame(0)
        }));
        let Some(packet) = sender.upload(NEXT) else {
            panic!("new recording damaged")
        };
        assert!(receiver.receive(packet, 166));
        assert_eq!(receiver.deliver(166).map(|f| f.stream), Some(NEXT));
    }
}

#[test]
fn lost_stop_drops_queued_and_late_frames_exactly_at_deadline() {
    let mut receiver = Receiver::new(SOURCE.epoch);
    assert!(receiver.open(SOURCE, 0, 1000));
    assert!(receiver.receive(frame(0), 250));
    assert!(receiver.receive(frame(1), 299));
    assert!(receiver.deliver(299).is_some());
    assert!(receiver.deliver(300).is_none());
    assert!(!receiver.renew(SOURCE, 1, 300, 600));
    assert!(!receiver.receive(frame(2), 301));
    assert!(!receiver.open(SOURCE, 302, 602));
}

#[test]
fn toggle_ignores_physical_release_and_requires_fresh_lease() {
    let mut sender = Sender::default();
    let mut receiver = Receiver::new(SOURCE.epoch);
    assert!(sender.start(SOURCE, Mode::Toggle));
    assert!(!sender.finish(SOURCE, Mode::Hold));
    assert!(receiver.open(SOURCE, 0, 300));
    for n in 0..750 {
        let now = n * 20;
        if now > 0 && now % 200 == 0 {
            assert!(receiver.renew(SOURCE, n, now, now + 300));
        }
        assert!(sender.capture(frame(n)));
        let Some(f) = sender.upload(SOURCE) else {
            panic!("stopped early")
        };
        assert!(receiver.receive(f, now));
        assert!(receiver.deliver(now).is_some());
    }
    assert!(sender.finish(SOURCE, Mode::Toggle));
    assert!(sender.accept_final(SOURCE));
}

#[test]
fn gap_and_overflow_cannot_be_mistaken_for_success() {
    for n in [8, 11] {
        let mut sender = loaded();
        assert!(!sender.capture(frame(n)));
        assert_eq!(sender.state(), State::Idle);
        assert!(!sender.accept_final(SOURCE));
    }
    let mut receiver = Receiver::new(SOURCE.epoch);
    assert!(receiver.open(SOURCE, 0, 300));
    assert!(receiver.receive(frame(0), 20));
    assert!(!receiver.receive(frame(0), 21));
    assert!(!receiver.receive(frame(2), 41));
    assert!(receiver.deliver(50).is_none());
}

#[test]
fn unverified_hosts_and_payload_redirects_are_closed_by_default() {
    assert!(HostMode::Draft.may_trigger(false));
    assert!(!HostMode::Direct.may_trigger(false));
    assert!(HostMode::Direct.may_trigger(true));
    assert!(!HostMode::Unknown.may_trigger(true));
    assert!(permits_payload(7, 7, false));
    for (dest, redirect) in [(8, false), (8, true), (7, true)] {
        assert!(!permits_payload(7, dest, redirect));
    }
    assert!(!permits_payload(0, 0, false));
}
#[test]
fn cancellation_overtaking_capture_never_opens_the_old_microphone() {
    let mut sender = Sender::default();
    assert!(!sender.cancel(SOURCE));
    assert!(!sender.start(SOURCE, Mode::Hold));
    assert!(sender.start(NEXT, Mode::Hold));
    assert!(!sender.cancel(SOURCE));
    assert_eq!(sender.state(), State::Recording);
}
#[test]
fn release_and_busy_rejection_retire_the_delayed_start() {
    let mut first = Sender::default();
    assert!(!first.finish(SOURCE, Mode::Hold));
    assert!(!first.start(SOURCE, Mode::Hold));
    let mut busy = loaded();
    assert!(!busy.start(NEXT, Mode::Hold));
    assert!(busy.cancel(SOURCE));
    assert!(!busy.start(NEXT, Mode::Hold));
}
#[test]
fn three_recordings_finish_out_of_order_with_the_same_live_sender() {
    let mut sender = Sender::default();
    let mut rx = Receiver::new(SOURCE.epoch);
    let mut pending = vec![];
    for segment in 1..=3 {
        let stream = Stream { segment, ..SOURCE };
        assert!(sender.start(stream, Mode::Hold));
        assert!(rx.open(stream, segment, 200));
        assert!(sender.capture(Frame { stream, ..frame(0) }));
        assert!(sender.finish(stream, Mode::Hold));
        let Some(f) = sender.upload(stream) else {
            panic!("upload")
        };
        assert!(rx.receive(f, segment));
        assert!(!rx.finish(stream, 1, segment));
        assert!(rx.deliver(segment).is_some());
        assert!(rx.finish(stream, 1, segment));
        assert!(sender.detach(stream));
        pending.push(stream);
    }
    for index in [1, 2, 0] {
        assert!(sender.accept_final(pending[index]));
        assert!(!sender.accept_final(pending[index]));
    }
}

#[test]
fn revocation_reaches_detached_callbacks() {
    let mut tx = loaded();
    assert!(tx.finish(SOURCE, Mode::Hold));
    while tx.upload(SOURCE).is_some() {}
    assert!(tx.detach(SOURCE));
    assert!(tx.start(NEXT, Mode::Hold));
    assert!(tx.cancel(SOURCE));
    assert!(!tx.accept_final(SOURCE));
    assert_eq!(tx.state(), State::Recording);
    tx.revoke();
    assert_eq!(tx.state(), State::Idle);
}
#[test]
fn duplicate_release_keeps_pending_but_revocation_needs_a_new_grant() {
    let mut tx = loaded();
    tx.finish(SOURCE, Mode::Hold);
    while tx.upload(SOURCE).is_some() {}
    assert!(tx.detach(SOURCE));
    assert!(!tx.finish(SOURCE, Mode::Hold));
    assert!(tx.accept_final(SOURCE));
    tx.revoke();
    assert!(!tx.start(NEXT, Mode::Hold));
    assert!(!tx.authorize(SOURCE.epoch));
    assert!(tx.authorize(SOURCE.epoch + 1));
    assert!(!tx.start(NEXT, Mode::Hold));
    assert!(tx.start(
        Stream {
            epoch: SOURCE.epoch + 1,
            segment: 1
        },
        Mode::Hold
    ));
}

#[test]
fn old_or_duplicate_heartbeat_does_not_extend_delivery() {
    let s = Stream {
        epoch: 1,
        segment: 1,
    };
    for (first, late) in [(1, 1), (2, 1)] {
        let mut rx = Receiver::new(1);
        assert!(rx.open(s, 0, 300));
        assert!(rx.renew(s, first, 1, 301));
        assert!(rx.receive(
            Frame {
                stream: s,
                sequence: 0,
                pcm: [1; 320]
            },
            5
        ));
        assert!(!rx.renew(s, late, 299, 599));
        assert!(rx.deliver(301).is_none());
    }
}
