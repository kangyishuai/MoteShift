//! One-shot foreground reviews for paired workstations. The host creates a
//! fresh, nonempty token for each new sheet, captures the revision and
//! monotonic deadline, and invalidates the generation at permission loss.
//! A successful check returns only the parameters frozen on the original
//! sheet. The adapter must still check the live target before any I/O.
use std::time::Instant;

/// The specific action shown to the user. No action grants another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    /// Advertise a local pairing invitation.
    Invite,
    /// Exchange cards with a specified address.
    Pair,
    /// Exchange a card in an existing open invitation.
    Exchange,
    /// Save the two reviewed identities.
    Trust,
    /// Remove a reviewed identity only when no connection is active.
    Forget,
    /// Allow the reviewed operations on this receiver.
    Receive,
    /// Select a remote receiver with the reviewed purpose.
    Select,
    /// Offer one draft for collection.
    Offer,
    /// Request one draft from a waiting peer.
    Collect,
    /// Request one permitted local page change.
    Page,
    /// Request one previously selected window.
    Focus,
}

/// One pending review. Only the host constructs this value. Replacing or
/// dropping the slot retires the old review without using its parameters.
#[cfg_attr(test, derive(Clone, PartialEq, Eq, Hash))]
pub struct Review<T> {
    /// Unique within this running workspace. Never recycled.
    pub token: String,
    /// The operation offered by the host.
    pub action: Action,
    /// Frozen host-checked arguments. The reply cannot supply replacements.
    pub parameters: T,
    /// Foreground generation at preparation.
    pub epoch: u64,
    /// Configuration version at preparation.
    pub revision: u64,
    /// Exclusive expiration time from the host's monotonic clock.
    pub deadline: Instant,
}

/// Evidence at delivery. The host takes both generation readings, not the
/// remote peer. No action may preempt a subsequent generation.
pub struct Confirmation<'a> {
    /// Review identifier supplied on this reply.
    pub token: &'a str,
    /// Actual operation requested.
    pub action: Action,
    /// User explicitly accepted the review.
    pub confirmed: bool,
    /// Generation at request ingress.
    pub entered: u64,
    /// Generation when consuming the review.
    pub current: u64,
    /// Current configuration version.
    pub revision: u64,
    /// Current time on the original clock.
    pub now: Instant,
}

impl<T> Review<T> {
    /// Consume a matching review even if its recheck fails. A stale reply
    /// for another token must leave the newer sheet intact. A missing reply
    /// never reconstructs the consumed review.
    pub fn consume(slot: &mut Option<Self>, reply: Confirmation<'_>) -> Option<(String, T)> {
        let review = slot.take_if(|pending| pending.token == reply.token)?;
        if reply.token.is_empty()
            || !reply.confirmed
            || review.action != reply.action
            || review.revision != reply.revision
            || reply.now >= review.deadline
            || reply.entered == u64::MAX
            || reply.entered != review.epoch
            || reply.entered != reply.current
        {
            return None;
        }
        Some((review.token, review.parameters))
    }

    /// A delayed timer checks the currently displayed deadline, not the
    /// deadline of the sheet that originally scheduled it.
    pub fn expire(slot: &mut Option<Self>, now: Instant) -> bool {
        slot.take_if(|pending| pending.deadline <= now).is_some()
    }

    /// A late dismissal must not retire another sheet or its window list.
    pub fn dismiss(slot: &mut Option<Self>, token: &str) -> bool {
        slot.take_if(|pending| pending.token == token).is_some()
    }
}
