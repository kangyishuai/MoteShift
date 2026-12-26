//! A public introduction never grants draft, audio or control access.
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Invitation {
    Open { discover: bool },
    From(Ipv4Addr),
}
impl Invitation {
    pub(super) fn discover(self) -> bool {
        matches!(self, Self::Open { discover: true })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Plan {
    Listen(Invitation),
    Connect(Ipv4Addr),
}

impl Plan {
    fn parse(action: &str, r: &Value) -> Result<Self> {
        let ip = addr(r, "local")?;
        if r["name"].as_str().is_none_or(|v| v.trim().is_empty()) {
            return Err("请填本机别名");
        }
        match action {
            "peer_invite" if r.get("mode").is_none() && r.get("remote").is_none() => {
                let discover = r["discover"].as_bool().ok_or(CHANGED)?;
                Ok(Self::Listen(Invitation::Open { discover }))
            }
            "peer_pair" if r.get("discover").is_none() => {
                let remote = addr(r, "remote")?;
                if ip == remote {
                    return Err("请填写另一台电脑的地址");
                }
                match r["mode"].as_str() {
                    Some("wait") => Ok(Self::Listen(Invitation::From(remote))),
                    Some("join") => Ok(Self::Connect(remote)),
                    _ => Err(CHANGED),
                }
            }
            _ => Err(CHANGED),
        }
    }

    fn remote(self) -> Option<Ipv4Addr> {
        match self {
            Self::Listen(Invitation::Open { .. }) => None,
            Self::Listen(Invitation::From(ip)) | Self::Connect(ip) => Some(ip),
        }
    }

    fn run(self, ip: Ipv4Addr, card: link::Card, gate: Switch, post: Notify) {
        if gate.check().is_err() {
            return;
        }
        match self {
            Self::Connect(remote) => {
                let event = match link::exchange(ip, remote, &card, &gate) {
                    Ok(c) => Event::Offer(remote, c),
                    Err(e) => Event::Closed(e),
                };
                transmit(event, &gate, &post);
            }
            Self::Listen(source) => match Listener::pairing(ip, &gate) {
                Ok(listener) => {
                    transmit(Event::Listening, &gate, &post);
                    invitation(listener, ip, card, source, gate, post);
                }
                Err(e) => transmit(Event::Closed(e), &gate, &post),
            },
        }
    }
}

impl Interlock {
    // Removal is not an emergency stop. Claim it only on a still-idle
    // generation after validating the user review and foreground again.
    pub(super) fn commit_removal(
        &self,
        epoch: u64,
        deadline: Instant,
        clock: impl FnOnce() -> Instant,
    ) -> bool {
        let Ok(mut live) = self.0.lock() else {
            return false;
        };
        if live.epoch != epoch
            || epoch >= u64::MAX - 1
            || live.route.as_ref().is_some_and(|gate| gate.check().is_ok())
            || clock() >= deadline
        {
            return false;
        }
        live.epoch += 1;
        live.letter = None;
        live.outgoing = None;
        live.route = None;
        true
    }

    // Claim the handoff once under the same lock as ingress cancellation.
    // The credential manager call itself runs afterwards, outside the lock.
    pub(super) fn commit_pairing(
        &self,
        epoch: u64,
        gate: &Switch,
        deadline: Instant,
        clock: impl FnOnce() -> Instant,
    ) -> bool {
        let Ok(mut live) = self.0.lock() else {
            return false;
        };
        if epoch == u64::MAX
            || live.epoch != epoch
            || gate.check().is_err()
            || !live.route.as_ref().is_some_and(|g| g.same(gate))
            || clock() >= deadline
        {
            return false;
        }
        live.route = None;
        gate.stop();
        true
    }
}

impl Peer {
    pub(super) fn idle_for_removal(&self) -> bool {
        !self.pair_unconfirmed
            && self.gate.is_none()
            && !self.sending
            && self.received.is_none()
            && self.receiver.is_none()
            && self.selected.is_none()
            && self.listing.is_none()
            && self.shared.is_none()
            && self.roster.is_none()
            && self.invitation.is_none()
            && self.pickup.name().is_none()
    }

    pub(super) fn pair_write(&mut self, apply: impl FnOnce() -> Result<Value>) -> Result<()> {
        if self.pair_unconfirmed || self.pair.is_some() || self.gate.is_some() {
            return Err(CHANGED);
        }
        self.checked = false;
        self.pair_unconfirmed = true;
        self.status = "系统配对状态未确认。请点「检查本机」读取结果，不会自动重试。";
        if !apply().is_ok_and(|answer| answer == json!({"ok":true})) {
            return Err(self.status);
        }
        self.pair_unconfirmed = false;
        self.checked = true;
        Ok(())
    }

    pub(super) fn restore_pair(&mut self, mut item: Value) -> Result<()> {
        const INVALID: &str = "系统配对记录不可用";
        if item == json!({"missing":true}) {
            self.pair = None;
            self.pair_unconfirmed = false;
            self.status = "本机尚未配对";
        } else {
            if item.as_object().is_none_or(|o| o.len() != 1) {
                return Err(INVALID);
            }
            let Value::String(raw) = item["value"].take() else {
                return Err(INVALID);
            };
            let raw = zeroize::Zeroizing::new(raw);
            // A record is present. Even a damaged one must be explicitly
            // removed before a fresh identity can be created.
            self.pair_unconfirmed = false;
            self.pair = Some(Pair::from_vault(raw.as_str())?);
            self.status = "已恢复配对，接收权限仍然关闭";
        }
        self.checked = true;
        Ok(())
    }

    pub(super) fn offer_plan(&self, kind: &str, r: &Value) -> Result<Plan> {
        if !self.checked
            || self.pair.is_some()
            || self.pair_unconfirmed
            || self.gate.is_some()
            || self.sending
        {
            return Err(CHANGED);
        }
        Plan::parse(kind, r)
    }

    pub(super) fn expects_offer(&self, ip: Ipv4Addr) -> bool {
        self.invitation.is_some()
            && self.candidate.is_none()
            && self.gate().is_ok()
            && self.local.is_some_and(|local| local != ip)
            && self.remote.is_none_or(|remote| remote == ip)
    }

    pub(super) fn exchange_target(&self, r: &Value) -> Result<Ipv4Addr> {
        self.gate()?;
        if self.invitation.is_none() || self.candidate.is_some() || self.remote.is_some() {
            return Err(CHANGED);
        }
        addr(r, "remote")
    }

    pub(super) fn trust_proof(&self, r: &Value) -> Result<()> {
        self.gate()?;
        let own = self.invitation.as_ref().ok_or(CHANGED)?.public();
        let other = self.candidate.as_ref().ok_or(CHANGED)?.card();
        if Some(addr(r, "local")?) != self.local
            || Some(addr(r, "remote")?) != self.remote
            || r["mine"] != own.fingerprint()?
            || r["fingerprint"] != other.fingerprint()?
        {
            return Err(CHANGED);
        }
        Ok(())
    }

    pub(super) fn start_pairing(
        &mut self,
        kind: &str,
        s: &Session,
        r: &Value,
        post: Notify,
    ) -> Result<()> {
        confirm(r)?;
        let plan = self.offer_plan(kind, r)?;
        let ip = local(r)?;
        if let Some(remote) = plan.remote() {
            link::validate_route(ip, remote)?;
        }
        let identity = Identity::create(r["name"].as_str().ok_or(CHANGED)?)?;
        self.refresh_allowed(s, r)?;
        let gate = self.begin(s, ip, plan.remote(), Duration::from_secs(120), false);
        gate.check()?;
        self.invitation = Some(identity);
        self.pair_start = Some(r["pairStart"].as_str().ok_or(CHANGED)?.to_owned());
        self.pair_mode = Some(match plan {
            Plan::Listen(Invitation::From(_)) => "wait",
            Plan::Connect(_) => "join",
            Plan::Listen(Invitation::Open { .. }) => "open",
        });
        self.launch_pairing(plan, gate, post)
    }

    pub(super) fn exchange_open(&mut self, s: &Session, r: &Value, post: Notify) -> Result<()> {
        confirm(r)?;
        let remote = self.exchange_target(r)?;
        let gate = self.gate()?.clone();
        let ip = self.local.ok_or(CHANGED)?;
        link::validate_route(ip, remote)?;
        if !self.current(s) || gate.check().is_err() {
            self.stop(false);
            return Err(CHANGED);
        }
        self.pair_start = Some(r["pairStart"].as_str().ok_or(CHANGED)?.to_owned());
        self.remote = Some(remote);
        self.launch_pairing(Plan::Connect(remote), gate, post)
    }

    fn launch_pairing(&mut self, plan: Plan, gate: Switch, post: Notify) -> Result<()> {
        let ip = self.local.ok_or(CHANGED)?;
        let card = self.invitation.as_ref().ok_or(CHANGED)?.public();
        if std::thread::Builder::new()
            .name("mote-pair".into())
            .spawn(move || plan.run(ip, card, gate, post))
            .is_err()
        {
            self.stop(false);
            return Err("未能启动配对，本次已停止");
        }
        self.sending = true;
        self.status = match plan {
            Plan::Listen(_) => "正在准备配对，请等本机就绪",
            Plan::Connect(_) => "正在与这台电脑交换公开身份",
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn direct(mode: &str) -> Value {
        json!({"mode":mode,"name":"合成","local":"10.1.2.3","remote":"10.1.2.4"})
    }

    #[test]
    fn direct_pairing_does_not_fall_back_to_discovery_or_an_open_listener() -> Result<()> {
        let ip = Ipv4Addr::new(10, 1, 2, 4);
        let mut p = Peer::default();
        assert!(p.offer_plan("peer_pair", &direct("wait")).is_err());
        p.checked = true;
        let plan = |v: &Value| p.offer_plan("peer_pair", v);
        assert_eq!(plan(&direct("join"))?, Plan::Connect(ip));
        assert_eq!(plan(&direct("wait"))?, Plan::Listen(Invitation::From(ip)));
        assert!(!Invitation::From(ip).discover());
        assert!(plan(&direct("open")).is_err());
        for (key, value) in [
            ("remote", json!(null)),
            ("local", json!("10.1.2.4")),
            ("remote", json!("example.invalid")),
            ("remote", json!("127.0.0.1")),
            ("name", json!("  ")),
            ("discover", json!(false)),
            ("discover", json!(true)),
            ("mode", json!(null)),
        ] {
            for mode in ["join", "wait"] {
                let mut request = direct(mode);
                request[key] = value.clone();
                assert!(plan(&request).is_err());
                assert!(p.offer_plan("peer_invite", &request).is_err());
            }
        }
        for discover in [false, true] {
            let open = json!({"local":"10.1.2.3","name":"合成","discover":discover});
            assert_eq!(
                p.offer_plan("peer_invite", &open)?,
                Plan::Listen(Invitation::Open { discover })
            );
            assert!(plan(&open).is_err());
        }
        Ok(())
    }

    #[test]
    fn pairing_keeps_the_approved_direction_and_never_accepts_a_different_source() -> Result<()> {
        let mut p = Peer::default();
        p.review = Some(Review {
            action: Action::Pair,
            token: "this".into(),
            epoch: 0,
            revision: 4,
            deadline: Instant::now() + Duration::from_secs(1),
            parameters: direct("join"),
        });
        let mut later = direct("wait");
        later["grant"] = json!("this");
        later["confirmed"] = json!(true);
        later["remote"] = json!("10.1.2.99");
        let frozen = p.authorize("peer_pair", &later, 4)?;
        let remote = Ipv4Addr::new(10, 1, 2, 4);
        assert_eq!(Plan::parse("peer_pair", &frozen)?, Plan::Connect(remote));
        assert!(p.authorize("peer_pair", &later, 4).is_err());
        p.local = Some(Ipv4Addr::new(10, 1, 2, 3));
        p.remote = Some(remote);
        let gate = Switch::window(Duration::from_secs(3));
        p.gate = Some(gate.clone());
        p.invitation = Some(Identity::create("synthetic")?);
        assert!(p.expects_offer(remote));
        assert!(!p.expects_offer(Ipv4Addr::new(10, 1, 2, 99)));
        assert!(p.exchange_target(&later).is_err());
        p.remote = None;
        assert_eq!(p.exchange_target(&direct("join"))?, remote);
        gate.stop();
        assert!(!p.expects_offer(remote));
        assert!(p.exchange_target(&later).is_err());
        p.stop(false);
        assert!(p.invitation.is_none());
        Ok(())
    }

    #[test]
    fn missing_or_ambiguous_pairing_receipts_require_a_read_before_another_write() -> Result<()> {
        for result in [
            Err("lost"),
            Ok(json!({})),
            Ok(json!({"ok":false})),
            Ok(json!({"ok":true,"missing":true})),
            Ok(json!({"ok":1})),
        ] {
            let mut p = Peer::default();
            p.checked = true;
            assert!(p.pair_write(|| result).is_err());
            assert!(p.pair_unconfirmed && !p.checked && p.pair.is_none());
            assert!(p.pair_write(|| panic!("must not repeat")).is_err());
            assert!(p.offer_plan("peer_pair", &direct("join")).is_err());
            assert!(
                p.restore_pair(json!({"missing":true,"value":"conflict"}))
                    .is_err()
            );
            assert!(p.restore_pair(json!({"missing":false})).is_err());
            assert!(p.pair_unconfirmed && !p.checked);
            p.restore_pair(json!({"missing":true}))?;
            assert!(!p.pair_unconfirmed && p.checked);
            p.offer_plan("peer_pair", &direct("join"))?;
        }
        let mut p = Peer::default();
        p.pair_write(|| Ok(json!({"ok":true})))?;
        assert!(p.checked && !p.pair_unconfirmed);
        Ok(())
    }

    #[test]
    fn revoked_expired_or_older_contacts_never_claim_the_pairing_handoff() {
        let lock = Interlock::default();
        let deadline = Instant::now() + Duration::from_secs(3);
        let old = Switch::window(Duration::from_secs(10));
        lock.bind(0, &old, false);
        lock.revoke();
        assert!(!lock.commit_pairing(0, &old, deadline, Instant::now));
        let expired = Switch::window(Duration::ZERO);
        lock.bind(1, &expired, false);
        assert!(!lock.commit_pairing(1, &expired, deadline, Instant::now));
        let now = Switch::window(Duration::from_secs(10));
        lock.bind(1, &now, false);
        assert!(!lock.commit_pairing(
            1,
            &Switch::window(Duration::from_secs(10)),
            deadline,
            Instant::now
        ));
        assert!(!lock.commit_pairing(0, &now, deadline, Instant::now));
        assert!(lock.commit_pairing(1, &now, deadline, Instant::now));
        assert!(now.check().is_err());
        assert!(!lock.commit_pairing(1, &now, deadline, Instant::now));
    }

    #[test]
    fn both_vault_changes_recheck_the_original_deadline_after_the_last_lookup() {
        let limit = Instant::now() + Duration::from_secs(3);
        for now in [limit, limit + Duration::from_nanos(1)] {
            let lock = Interlock::default();
            assert!(!lock.commit_removal(0, limit, || now));
            assert_eq!(lock.epoch(), 0);
            let gate = Switch::window(Duration::from_secs(5));
            lock.bind(0, &gate, false);
            assert!(!lock.commit_pairing(0, &gate, limit, || now));
            assert!(gate.check().is_ok());
            lock.revoke();
        }
        let live = Interlock::default();
        assert!(live.commit_removal(0, limit, || limit - Duration::from_nanos(1)));
    }

    #[test]
    fn a_stale_forget_cannot_interrupt_a_new_route_or_a_pending_review() {
        let active = Interlock::default();
        let current = Switch::window(Duration::from_secs(10));
        active.bind(0, &current, false);
        active.incoming(&json!({"type":"peer_forget","grant":"old","confirmed":true}));
        assert!(current.check().is_ok());
        assert_eq!(active.epoch(), 0);
        active.incoming(&json!({"type":"peer_stop"}));
        assert!(current.check().is_err());
        assert_eq!(active.epoch(), 1);

        let mut p = Peer::default();
        p.review = Some(Review {
            action: Action::Receive,
            token: "first".into(),
            epoch: 0,
            revision: 4,
            deadline: Instant::now() + Duration::from_secs(3),
            parameters: json!({"text":true}),
        });
        let wrong = json!({"type":"peer_forget","grant":"second","confirmed":true});
        p.cancel.incoming(&wrong);
        p.entered = p.cancel.epoch();
        assert!(p.authorize("peer_forget", &wrong, 4).is_err());
        let original = json!({"grant":"first","confirmed":true});
        assert!(p.authorize("peer_receive", &original, 4).is_ok());
    }

    #[test]
    fn only_an_idle_current_review_can_advance_the_epoch_for_removal() {
        let deadline = Instant::now() + Duration::from_secs(3);
        for revoked in 0..3 {
            let mut p = Peer::default();
            p.review = Some(Review {
                action: Action::Forget,
                token: "remove".into(),
                epoch: 0,
                revision: 4,
                deadline: Instant::now() + Duration::from_secs(3),
                parameters: json!({}),
            });
            for _ in 0..revoked {
                p.cancel.incoming(&json!({"type":"emergency"}));
            }
            p.entered = p.cancel.epoch();
            let r = json!({"grant":"remove","confirmed":true});
            p.cancel
                .incoming(&json!({"type":"peer_forget","grant":"remove","confirmed":true}));
            assert_eq!(p.authorize("peer_forget", &r, 4).is_ok(), revoked == 0);
            if revoked == 0 {
                assert!(p.cancel.commit_removal(0, deadline, Instant::now));
                assert!(!p.cancel.commit_removal(0, deadline, Instant::now));
            }
        }
    }

    #[test]
    fn removal_rechecks_after_foreground_and_never_cancels_a_live_gate() {
        let live = Interlock::default();
        let deadline = Instant::now() + Duration::from_secs(3);
        let gate = Switch::window(Duration::from_secs(5));
        live.bind(0, &gate, false);
        assert!(!live.commit_removal(0, deadline, Instant::now));
        assert!(gate.check().is_ok());
        gate.stop();
        let approved = live.epoch();
        live.revoke();
        assert!(!live.commit_removal(approved, deadline, Instant::now));
        assert!(live.commit_removal(live.epoch(), deadline, Instant::now));
        assert_eq!(live.epoch(), 2);
        for request in ["lock", "private", "emergency", "peer_stop"] {
            let gate = Switch::window(Duration::from_secs(5));
            live.bind(live.epoch(), &gate, false);
            live.incoming(&json!({"type":request}));
            assert!(gate.check().is_err());
        }
    }
}
