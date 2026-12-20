//! In-memory record of the last text handoff. The adapter verifies the
//! exact peer and reviewed editor range, then spends a single local turn.
//! No content, network identity or replayable packet is stored here.

/// A positive result only means the other inbox accepted this text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    /// Handed to a worker, with no final receipt yet.
    Sending,
    /// Received at the selected inbox, not necessarily adopted.
    Stored,
    /// The selected receiver explicitly declined.
    Refused,
    /// The adapter knows it did not start the handoff.
    NotStarted,
    /// Delivery cannot be determined. No automatic retry is permitted.
    Unknown,
}

/// Serial, bounded to one review and one observation per running host.
#[derive(Default)]
pub struct Outbox {
    next: u64,
    review: Option<u64>,
    last: Option<(u64, Outcome)>,
}
impl Outbox {
    /// Start a new user-initiated review. Never continue a previous one.
    pub fn preview(&mut self) -> Option<u64> {
        if matches!(self.last, Some((_, Outcome::Sending))) {
            return None;
        }
        self.next = self.next.checked_add(1)?;
        self.review = Some(self.next);
        self.review
    }
    /// Cancel this review. A delayed dismissal cannot target another turn.
    pub fn decline(&mut self, id: u64) {
        self.review.take_if(|v| *v == id);
    }
    /// Must precede dispatch. The adapter separately checks foreground
    /// permission and the original range. A missing manual check consumes
    /// this turn and never releases an earlier operation.
    pub fn submit(&mut self, id: u64, checked_previous: bool) -> bool {
        if self.review.take_if(|v| *v == id).is_none() {
            return false;
        }
        if matches!(self.last, Some((_, Outcome::Unknown))) && !checked_previous {
            return false;
        }
        self.last = Some((id, Outcome::Sending));
        true
    }
    /// Only one terminal observation for this exact handoff is admissible.
    pub fn settle(&mut self, id: u64, outcome: Outcome) -> bool {
        if self.last != Some((id, Outcome::Sending)) || outcome == Outcome::Sending {
            return false;
        }
        self.last = Some((id, outcome));
        true
    }
    /// Stop revokes an unused review and preserves an unknown result.
    pub fn stop(&mut self) {
        self.review = None;
        if let Some((id, Outcome::Sending)) = self.last {
            self.last = Some((id, Outcome::Unknown));
        }
    }
    /// Repeated reads have no side effects and confer no authority.
    pub fn last(&self) -> Option<(u64, Outcome)> {
        self.last
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lost_receipt_cannot_be_retried_or_replaced_by_a_late_success() -> Result<(), &'static str> {
        let mut outbox = Outbox::default();
        let first = outbox.preview().ok_or("first")?;
        assert!(outbox.submit(first, false));
        assert!(outbox.preview().is_none());
        outbox.stop();
        outbox.stop();
        assert_eq!(outbox.last(), Some((first, Outcome::Unknown)));
        let second = outbox.preview().ok_or("next")?;
        assert!(!outbox.submit(first, true));
        assert!(!outbox.submit(second, false));
        assert!(!outbox.submit(second, true));
        let next = outbox.preview().ok_or("reviewed")?;
        assert!(outbox.submit(next, true));
        assert!(!outbox.settle(first, Outcome::Stored));
        assert!(outbox.settle(next, Outcome::Stored));
        assert!(!outbox.settle(next, Outcome::Unknown));
        assert_eq!(outbox.last(), Some((next, Outcome::Stored)));
        Ok(())
    }
    #[test]
    fn every_short_handoff_sequence_respects_the_review_and_terminal_result() {
        for mut trace in 0..8u32.pow(6) {
            let mut out = Outbox::default();
            let mut reviews = 0;
            let mut approved = false;
            let mut used = 0;
            let mut observed = None;
            for _ in 0..6 {
                let step = trace % 8;
                trace /= 8;
                let pending = matches!(observed, Some((_, Outcome::Sending)));
                match step {
                    0 => {
                        let id = out.preview();
                        if !pending {
                            reviews += 1;
                            approved = true;
                            assert_eq!(id, Some(reviews));
                        } else {
                            assert_eq!(id, None);
                        }
                    }
                    1 | 2 => {
                        let allow = approved
                            && (!matches!(observed, Some((_, Outcome::Unknown))) || step == 2);
                        let sent = out.submit(reviews, step == 2);
                        assert_eq!(sent, allow);
                        approved = false;
                        if sent {
                            assert!(reviews > used);
                            used = reviews;
                            observed = Some((used, Outcome::Sending));
                        }
                    }
                    3 | 4 => {
                        let outcome = if step == 3 {
                            Outcome::Stored
                        } else {
                            Outcome::Refused
                        };
                        assert_eq!(out.settle(used, outcome), pending);
                        if pending {
                            observed = Some((used, outcome));
                        }
                    }
                    5 => {
                        out.stop();
                        approved = false;
                        if pending {
                            observed = Some((used, Outcome::Unknown));
                        }
                    }
                    6 => {
                        out.decline(reviews);
                        approved = false;
                    }
                    _ => {
                        assert!(!out.settle(used + 1, Outcome::Stored));
                        assert!(!out.submit(reviews + 1, true));
                        out.decline(reviews + 1);
                    }
                }
                assert_eq!(out.last(), observed);
            }
        }
    }
}
