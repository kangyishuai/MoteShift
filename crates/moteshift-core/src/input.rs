//! Input attribution and ownership. Platform proofs are explicit inputs.

/// Verified association supplied by an adapter, not a product name or a VID/PID.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[cfg_attr(test, derive(Hash))]
pub struct Binding {
    /// Stable opaque identity from a separately verified association.
    pub device: u64,
    /// Local generation assigned at verification, invalidated on reconnect.
    pub epoch: u64,
}

impl Binding {
    /// Exactly one associated voice endpoint must match the selected key source.
    /// Unknown or conflicting candidates never authorize audio.
    pub fn accepts_voice(self, candidates: &[Option<Self>]) -> bool {
        self.device != 0 && self.epoch != 0 && candidates == [Some(self)]
    }
}

/// Evidence for all keys required by a non-activating panel.
#[derive(Default, Debug, Clone, Copy)]
pub struct Isolation {
    /// All navigation keys.
    pub navigation: bool,
    /// The confirmation key.
    pub confirm: bool,
    /// The escape path.
    pub exit: bool,
    /// The adapter can protect the initial press until its matching release,
    /// even if the primary interceptor disappears midway.
    pub through_release: bool,
}

/// Classification of one physical transition from the platform adapter.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum Edge {
    /// New physical press, not a repeat.
    Down,
    /// Auto-repeat or tail of an earlier press.
    Repeat,
    /// Physical release.
    Up,
}

/// A decision for the adapter. None of these variants injects an input.
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
#[cfg_attr(test, derive(Hash))]
pub enum Route {
    /// Owned by the existing native path.
    Native,
    /// One logical panel selection. Never an approval, reply or send.
    Panel,
    /// Continue holding a previously proven fence through repeat and release.
    Suppress,
}

/// Single confirmation key for one selected device and connection.
#[cfg_attr(test, derive(Clone, Eq, PartialEq, Hash))]
pub struct Panel {
    source: Binding,
    enabled: bool,
    held: Option<Route>,
    suppress_tail: bool,
}

impl Panel {
    /// Initially transparent. A matched device alone does not allow interception.
    pub fn new(source: Binding) -> Self {
        Self {
            source,
            enabled: false,
            held: None,
            suppress_tail: false,
        }
    }

    /// Show an actionable confirmation hint only after complete verification.
    pub fn open(&mut self, proof: Isolation) -> bool {
        self.enabled = self.held.is_none()
            && self.source.device != 0
            && self.source.epoch != 0
            && proof.navigation
            && proof.confirm
            && proof.exit
            && proof.through_release;
        self.enabled
    }

    /// Withdraw the action without transferring an in-flight gesture.
    pub fn invalidate(&mut self) {
        self.enabled = false;
    }

    /// Current hint state.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Keep a physical keyboard, another remote and another epoch independent.
    pub fn edge(&mut self, device: Binding, edge: Edge) -> Route {
        if device != self.source {
            return Route::Native;
        }
        if let Some(route) = self.held {
            if edge == Edge::Up {
                self.held = None;
                self.suppress_tail = route == Route::Suppress;
            }
            return route;
        }
        if edge != Edge::Down {
            return if self.enabled || self.suppress_tail {
                Route::Suppress
            } else {
                Route::Native
            };
        }
        self.suppress_tail = false;
        if self.enabled {
            self.held = Some(Route::Suppress);
            Route::Panel
        } else {
            self.held = Some(Route::Native);
            Route::Native
        }
    }
}

/// One owned held action on a live receiver. Never represents real keyboard state.
#[derive(Debug)]
#[cfg_attr(test, derive(Clone, Eq, PartialEq, Hash))]
pub struct Lease {
    epoch: u64,
    highest: u64,
    active: u64,
    until: Option<u64>,
    renewal: u64,
}

impl Lease {
    /// Create on handshake. Do not reuse the epoch after restart or sleep.
    pub fn new(epoch: u64) -> Self {
        Self {
            epoch,
            highest: 0,
            active: 0,
            until: None,
            renewal: 0,
        }
    }

    /// Accept an ordered start within its receiver-local validity window.
    /// A rejected old start cannot displace or resurrect any active action.
    pub fn begin(&mut self, epoch: u64, id: u64, now: u64, valid_until: u64) -> bool {
        if epoch == 0 || self.epoch != epoch || id <= self.highest {
            return false;
        }
        self.highest = id;
        if now >= valid_until || self.until.is_some() {
            return false;
        }
        self.renewal = 0;
        self.active = id;
        self.until = Some(valid_until.min(now.saturating_add(300)));
        true
    }

    /// Renew only the live action, with a fresh sequenced heartbeat.
    pub fn renew(
        &mut self,
        epoch: u64,
        id: u64,
        sequence: u64,
        now: u64,
        valid_until: u64,
    ) -> bool {
        if self.epoch != epoch
            || self.active != id
            || sequence <= self.renewal
            || now >= valid_until
            || self.until.is_none_or(|deadline| now >= deadline)
        {
            return false;
        }
        self.renewal = sequence;
        self.until = Some(valid_until.min(now.saturating_add(300)));
        true
    }

    /// Return a release for our own action at most once. Poll before processing input.
    pub fn tick(&mut self, now: u64) -> Option<u64> {
        if self.until.is_some_and(|deadline| now >= deadline) {
            self.until = None;
            Some(self.active)
        } else {
            None
        }
    }

    /// A late release must not release a later action or a real keyboard key.
    pub fn release(&mut self, epoch: u64, id: u64) -> bool {
        if epoch != self.epoch {
            return false;
        }
        // A release arriving before the matching press retires that press.
        self.highest = self.highest.max(id);
        id == self.active && self.until.take().is_some()
    }
}

/// One receiver-issued, session-local window choice. Never copied or reused.
/// Native handles and user-readable names are held by the calling adapter.
pub struct WindowPermit<T> {
    choices: Vec<T>,
    chosen: Option<T>,
    spent: bool,
}
impl<T: Eq> WindowPermit<T> {
    /// The caller has reviewed one to three different aliases as a group.
    pub fn offer(choices: Vec<T>) -> Option<Self> {
        if !(1..=3).contains(&choices.len())
            || choices
                .iter()
                .enumerate()
                .any(|(i, t)| choices[..i].contains(t))
        {
            return None;
        }
        Some(Self {
            choices,
            chosen: None,
            spent: false,
        })
    }
    /// Reserve an offered identifier exactly once, without acting on the OS.
    pub fn reserve(&mut self, target: T) -> bool {
        if self.spent || self.chosen.is_some() || !self.choices.contains(&target) {
            return false;
        }
        self.chosen = Some(target);
        true
    }
    /// Consumes even on a failed recheck. The caller must still verify the
    /// native instance and application focus immediately before the request.
    pub fn take(&mut self, authorized: bool) -> Option<T> {
        self.spent = true;
        self.choices.clear();
        let choice = self.chosen.take();
        choice.filter(|_| authorized)
    }
}

/// Evidence for one edge of the optional shortcut that opens the workspace.
/// It never authorizes control of the originating app.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin<T> {
    /// The adapter could not validate the original instance.
    Unknown,
    /// The app is on the local private list.
    Private,
    /// Exact application and instance observed on this edge.
    App(T),
}

/// Only one result is allowed for the complete pair of edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opening<T> {
    /// Do not bring draft contents into view on uncertain origin.
    Suppress,
    /// Open the private workspace after clearing sensitive material.
    Private,
    /// Use ordinary controls without applying any app override.
    General,
    /// Allow the same original app's local navigation preset.
    Profile(T),
}

/// Private wins on either edge. Missing evidence cannot turn into a
/// verified app. With a privacy list it also cannot reveal drafts.
pub fn opening<T: Eq>(down: Origin<T>, up: Origin<T>, restricted: bool) -> Opening<T> {
    match (down, up) {
        (Origin::Private, _) | (_, Origin::Private) => Opening::Private,
        (Origin::App(a), Origin::App(b)) if a == b => Opening::Profile(a),
        _ if restricted => Opening::Suppress,
        _ => Opening::General,
    }
}
