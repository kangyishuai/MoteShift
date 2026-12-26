//! Deterministic marker source and verifier. No device or file adapters.
use moteshift::{
    link::sound::{Piece, Sink, Source},
    storage::Result,
};
use std::time::{Duration, Instant};

pub(super) const BLOCKS: u32 = 67;
const INVALID: &str = "标记、回执或顺序不符合预期";

fn marker(side: u8, n: u32) -> [u8; 480] {
    // Direction, sequence, and sample position all affect the payload.
    // Never pass these bytes to a real audio sink.
    let mut bytes = [0u8; 480];
    for (i, pair) in bytes.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        let sample = (i as i16 * 67 + n as i16 * 151 + i16::from(side) * 503) - 13000;
        *pair = sample.to_le_bytes();
    }
    bytes
}

#[derive(Default)]
pub(super) struct Markers {
    side: u8,
    ready: bool,
    count: u32,
    tail: bool,
    end: bool,
    sent: Vec<Instant>,
    ack_ms: Vec<u64>,
}
impl Markers {
    pub(super) fn new(side: u8) -> Self {
        Self {
            side,
            ..Default::default()
        }
    }
    fn start(&mut self) -> Result<()> {
        if self.ready || !(1..=2).contains(&self.side) {
            return Err(INVALID);
        }
        self.ready = true;
        Ok(())
    }
    pub(super) fn sealed(&self) -> bool {
        self.ready && self.count == BLOCKS && self.tail && self.end
    }
    pub(super) fn observed(&self) -> (u32, usize, u8, u8) {
        (
            self.count,
            self.ack_ms.len(),
            u8::from(self.tail),
            u8::from(self.end),
        )
    }
    pub(super) fn summary(&self) -> Result<(u64, u64)> {
        if !self.sealed() || self.ack_ms.len() != BLOCKS as usize {
            return Err(INVALID);
        }
        let mut sorted = self.ack_ms.clone();
        sorted.sort_unstable();
        Ok((
            sorted[(sorted.len() * 95).div_ceil(100) - 1],
            sorted[sorted.len() - 1],
        ))
    }
}
impl Source for Markers {
    fn ready(&mut self) -> Result<()> {
        self.start()
    }
    fn next(&mut self, n: u32) -> Result<Piece> {
        if !self.ready || self.count != n || self.end {
            return Err(INVALID);
        }
        if n < BLOCKS {
            if let Some(last) = self.sent.last() {
                std::thread::sleep(Duration::from_millis(15).saturating_sub(last.elapsed()));
            }
            self.sent.push(Instant::now());
            self.count += 1;
            return Ok(Piece::Audio(Box::new(marker(self.side, n))));
        }
        if !self.tail {
            self.tail = true;
            return Ok(Piece::Tail);
        }
        if self.ack_ms.len() != BLOCKS as usize {
            return Err(INVALID);
        }
        self.end = true;
        Ok(Piece::End)
    }
    fn acknowledged(&mut self, count: u32) -> Result<()> {
        if count as usize != self.ack_ms.len() + 1 || count > self.count || self.end {
            return Err(INVALID);
        }
        let at = self.sent.get(self.ack_ms.len()).ok_or(INVALID)?;
        self.ack_ms.push(at.elapsed().as_millis() as u64);
        Ok(())
    }
}
impl Sink for Markers {
    fn ready(&mut self) -> Result<()> {
        self.start()
    }
    fn block(&mut self, n: u32, block: [u8; 480]) -> Result<()> {
        if !self.ready
            || self.tail
            || self.count != n
            || n >= BLOCKS
            || block != marker(self.side, n)
        {
            return Err(INVALID);
        }
        self.count += 1;
        Ok(())
    }
    fn tail(&mut self, count: u32) -> Result<()> {
        if !self.ready || self.count != BLOCKS || count != BLOCKS || self.tail {
            return Err(INVALID);
        }
        self.tail = true;
        Ok(())
    }
    fn drain(&mut self, count: u32) -> Result<()> {
        if !self.tail || count != BLOCKS || self.end {
            return Err(INVALID);
        }
        self.end = true;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn direction_middle_bytes_and_tail_are_all_checked() -> Result<()> {
        let mut sink = Markers::new(1);
        assert!(sink.block(0, marker(1, 0)).is_err());
        Sink::ready(&mut sink)?;
        assert!(sink.block(0, marker(2, 0)).is_err());
        let mut wrong = marker(1, 0);
        wrong[231] ^= 1;
        assert!(sink.block(0, wrong).is_err());
        assert!(sink.block(1, marker(1, 1)).is_err());
        assert!(sink.tail(BLOCKS).is_err());
        for n in 0..BLOCKS {
            sink.block(n, marker(1, n))?;
        }
        assert!(sink.drain(BLOCKS).is_err());
        sink.tail(BLOCKS)?;
        assert!(sink.tail(BLOCKS).is_err());
        sink.drain(BLOCKS)?;
        assert!(sink.drain(BLOCKS).is_err() && sink.sealed());
        Ok(())
    }
    #[test]
    fn both_directions_verify_the_last_three_acknowledgements() -> Result<()> {
        for side in [1, 2] {
            let mut tx = Markers::new(side);
            let mut rx = Markers::new(side);
            Source::ready(&mut tx)?;
            Sink::ready(&mut rx)?;
            let mut acknowledged = 0;
            for n in 0..BLOCKS {
                let Piece::Audio(block) = tx.next(n)? else {
                    return Err(INVALID);
                };
                rx.block(n, *block)?;
                if (n + 1) % 4 == 0 {
                    for next in acknowledged + 1..=n + 1 {
                        tx.acknowledged(next)?;
                    }
                    acknowledged = n + 1;
                }
            }
            assert!(matches!(tx.next(BLOCKS)?, Piece::Tail));
            rx.tail(BLOCKS)?;
            assert!(tx.next(BLOCKS).is_err());
            for next in acknowledged + 1..=BLOCKS {
                tx.acknowledged(next)?;
            }
            assert!(matches!(tx.next(BLOCKS)?, Piece::End));
            rx.drain(BLOCKS)?;
            assert_eq!(rx.observed(), (BLOCKS, 0, 1, 1));
            assert_eq!(tx.observed(), (BLOCKS, BLOCKS as usize, 1, 1));
            let (p95, max) = tx.summary()?;
            assert!(p95 <= max && rx.sealed() && tx.next(BLOCKS).is_err());
        }
        Ok(())
    }
    #[test]
    fn a_receipt_cannot_precede_or_repeat_a_marker() -> Result<()> {
        let mut tx = Markers::new(2);
        Source::ready(&mut tx)?;
        assert!(tx.acknowledged(1).is_err() && tx.next(1).is_err());
        assert!(matches!(tx.next(0)?, Piece::Audio(_)));
        tx.acknowledged(1)?;
        assert!(tx.acknowledged(1).is_err() && tx.summary().is_err());
        Ok(())
    }
}
