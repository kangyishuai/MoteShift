//! A mark is a hint presented inside a peer's foreground panel, never an
//! assistant command. Each instance belongs to just one authenticated view.

#[derive(Default, Debug, PartialEq, Eq)]
enum Stage {
    #[default]
    Closed,
    Offered(usize),
    Waiting,
    Unconfirmed,
    Acknowledged,
}

/// Single-use, non-cloneable permission. The caller binds this object to a
/// live connection and discards old connection events before applying them.
#[derive(Debug, Default)]
pub struct MarkPermit(Stage);

impl MarkPermit {
    /// Allocate only for the approved sheet. An absent grant, an empty
    /// sheet and an unsupported row count all mean read-only.
    pub fn view(rows: usize, granted: bool) -> Self {
        if granted && (1..=8).contains(&rows) {
            Self(Stage::Offered(rows))
        } else {
            Self::default()
        }
    }

    /// Run the non-blocking local handoff at most once on an eligible row.
    /// False from the callback means it definitely did not enqueue anything.
    /// The grant is spent even on this failure. Enqueueing is not a receipt.
    pub fn request(&mut self, slot: usize, offer: impl FnOnce(usize) -> bool) -> bool {
        if !matches!(self.0, Stage::Offered(n) if slot<n) {
            return false;
        }
        self.0 = Stage::Closed;
        if !offer(slot) {
            return false;
        }
        self.0 = Stage::Waiting;
        true
    }

    /// The transport must have checked this slot on the original live socket.
    /// Late success cannot settle a request whose connection was retired.
    pub fn acknowledge(&mut self) -> bool {
        if self.0 != Stage::Waiting {
            return false;
        }
        self.0 = Stage::Acknowledged;
        true
    }

    /// Cancel, disconnect, or expire. Repetition cannot erase uncertainty.
    pub fn retire(&mut self) {
        match self.0 {
            Stage::Offered(_) => self.0 = Stage::Closed,
            Stage::Waiting => self.0 = Stage::Unconfirmed,
            _ => {}
        }
    }

    /// The local handoff happened, but no matching receipt has been observed.
    pub fn unconfirmed(&self) -> bool {
        matches!(self.0, Stage::Waiting | Stage::Unconfirmed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mark_contract_is_single_use_for_every_short_trace() {
        // Independent history-based oracle. Two legal slots, one illegal
        // slot, a local rejection, cancellation and a verified receipt.
        for (rows, allowed) in [(0, true), (2, false), (2, true), (9, true)] {
            for mut trace in 0..6_usize.pow(6) {
                let mut mark = MarkPermit::view(rows, allowed);
                let (mut closed, mut asked, mut enqueued, mut acknowledged) =
                    (false, false, false, false);
                for _ in 0..6 {
                    let op = trace % 6;
                    trace /= 6;
                    match op {
                        0..=3 => {
                            let slot = if op == 3 { 0 } else { op };
                            let may_offer =
                                allowed && rows == 2 && slot < rows && !asked && !closed;
                            let mut offered = None;
                            let result = mark.request(slot, |index| {
                                offered = Some(index);
                                op != 3
                            });
                            assert_eq!(offered, may_offer.then_some(slot));
                            assert_eq!(result, may_offer && op != 3);
                            asked |= may_offer;
                            enqueued |= result;
                        }
                        4 => {
                            closed = true;
                            mark.retire();
                        }
                        _ => {
                            let may_accept = enqueued && !acknowledged && !closed;
                            assert_eq!(mark.acknowledge(), may_accept);
                            acknowledged |= may_accept;
                        }
                    }
                    assert_eq!(mark.unconfirmed(), enqueued && !acknowledged);
                }
            }
        }
        let mut eight = MarkPermit::view(8, true);
        assert!(!eight.request(8, |_| panic!("outside offer")));
        assert!(eight.request(7, |slot| slot == 7));
    }
}
