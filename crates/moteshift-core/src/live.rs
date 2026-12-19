//! One foreground streaming exchange. The adapter validates the job, address,
//! payload, sequence, permission and time before applying each effect.
//! Cancel, expiry, a malformed reply or transport failure are terminal.

/// Maximum authorization since the foreground challenge was issued.
pub const LEASE_MS: u64 = 500;

/// A reply can only extend a current lease. An old challenge cannot renew
/// from its arrival time, and half the interval is reserved for delivery.
pub fn renewed_until(previous: u64, now: u64, issued: u64) -> Option<u64> {
    let next = issued.checked_add(LEASE_MS)?;
    (now < previous && next > previous && now.checked_sub(issued)? < LEASE_MS / 2).then_some(next)
}

/// A single ordered event for the current connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Event {
    /// A validated consecutive audio packet.
    Frame,
    /// Interim result or a complete segment, without end of stream.
    Text,
    /// Normal local release after draining all permitted samples.
    Finish,
    /// Explicit final result with a valid end-of-stream flag.
    Final,
    /// Separate server acknowledgement of completion.
    Done,
    /// Revoke permanently, including on timeout and disconnect.
    Cancel,
}

/// The only action authorized by one transition. A send that fails
/// must stop the attempt. Acceptance creates only a local candidate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Hand off a single packet.
    Write,
    /// May show provisional text only.
    Preview,
    /// Send one end-of-audio marker.
    Seal,
    /// May accumulate final text, still no candidate.
    Hold,
    /// May offer one fully validated result for manual review.
    Offer,
    /// Discard all uncommitted data and stop.
    Discard,
    /// No further effects after a terminal transition.
    None,
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    #[default]
    Empty,
    Open,
    Draining,
    Confirmed,
    Closed,
}

/// No reset or clone. A new take requires a new explicit authorization.
#[derive(Default)]
pub struct Order(Phase);

impl Order {
    /// No audio can follow an end marker, invalid input or cancellation.
    pub fn sealed(&self) -> bool {
        !matches!(self.0, Phase::Empty | Phase::Open)
    }

    /// The first rejected event closes the window for all later events.
    pub fn apply(&mut self, event: Event) -> Effect {
        use Phase::*;
        let (next, effect) = match (self.0, event) {
            (Closed, _) => (Closed, Effect::None),
            (Empty | Open, Event::Frame) => (Open, Effect::Write),
            (Open, Event::Text) => (Open, Effect::Preview),
            (Open, Event::Finish) => (Draining, Effect::Seal),
            (Draining, Event::Text) => (Draining, Effect::Hold),
            (Draining, Event::Final) => (Confirmed, Effect::Hold),
            (Confirmed, Event::Done) => (Closed, Effect::Offer),
            _ => (Closed, Effect::Discard),
        };
        self.0 = next;
        effect
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_phase_and_input_including_after_cancel() {
        use Effect::*;
        use Event::*;
        use Phase::*;
        // An independent table specifies both the output and the next state.
        let rejected = (Discard, Closed);
        let specification = [
            (
                Empty,
                [
                    (Write, Open),
                    rejected,
                    rejected,
                    rejected,
                    rejected,
                    rejected,
                ],
            ),
            (
                Open,
                [
                    (Write, Open),
                    (Preview, Open),
                    (Seal, Draining),
                    rejected,
                    rejected,
                    rejected,
                ],
            ),
            (
                Draining,
                [
                    rejected,
                    (Hold, Draining),
                    rejected,
                    (Hold, Confirmed),
                    rejected,
                    rejected,
                ],
            ),
            (
                Confirmed,
                [
                    rejected,
                    rejected,
                    rejected,
                    rejected,
                    (Offer, Closed),
                    rejected,
                ],
            ),
            (Closed, [(Effect::None, Closed); 6]),
        ];
        let mut checked = 0;
        for (start, row) in specification {
            for (input, expected) in [Frame, Text, Finish, Final, Done, Cancel]
                .into_iter()
                .zip(row)
            {
                let mut order = Order(start);
                assert_eq!(
                    (order.apply(input), order.0),
                    expected,
                    "{start:?} {input:?}"
                );
                assert_eq!(order.sealed(), !matches!(order.0, Empty | Open));
                checked += 1;
            }
        }
        assert_eq!(checked, 30);
    }

    #[test]
    fn renewal_is_tied_to_issue_time_and_expiry_is_irreversible() {
        assert_eq!(renewed_until(500, 100, 90), Some(590));
        assert_eq!(renewed_until(590, 180, 90), None);
        assert_eq!(renewed_until(500, 400, 150), None);
        assert_eq!(renewed_until(500, 399, 150), Some(650));
        assert_eq!(renewed_until(500, 500, 499), None);
        assert_eq!(renewed_until(500, 100, 101), None);
        assert_eq!(renewed_until(u64::MAX, u64::MAX - 1, u64::MAX - 1), None);
    }
}
