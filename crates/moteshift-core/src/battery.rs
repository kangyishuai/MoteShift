//! One real percentage from a verified source. The adapter must also retire
//! the sample on loss of identity or focus. No extrapolation or polling.
use std::time::Duration;

/// Maximum age, exclusive. This does not renew the connection.
pub const FRESH: Duration = Duration::from_secs(120);

/// Valid single-octet Battery Level percentage. Zero is a real reading.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Level(u8);

impl Level {
    /// Reject missing or invalid data rather than clamping it.
    pub fn read(percent: Option<u64>) -> Option<Self> {
        percent.filter(|&n| n <= 100).map(|n| Self(n as u8))
    }
    /// Return the percentage and low warning only when the age is known and fresh.
    pub fn visible(self, age: Option<Duration>) -> Option<(u8, bool)> {
        (age? < FRESH).then_some((self.0, self.0 <= 20))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_byte_and_both_sides_of_the_age_limit() {
        assert_eq!(Level::read(None), None);
        assert_eq!(Level::read(Some(u64::MAX)), None);
        for byte in 0..=u8::MAX {
            let level = Level::read(Some(byte as u64));
            assert_eq!(level.is_some(), byte <= 100);
            if let Some(level) = level {
                let expected = Some((byte, byte <= 20));
                assert_eq!(level.visible(Some(Duration::ZERO)), expected);
                assert_eq!(
                    level.visible(Some(FRESH - Duration::from_nanos(1))),
                    expected
                );
                assert_eq!(level.visible(Some(FRESH)), None);
                assert_eq!(level.visible(Some(FRESH + Duration::from_nanos(1))), None);
                assert_eq!(level.visible(None), None);
            }
        }
    }
}
