//! A list change invalidates a previously observed HID candidate even if
//! the same model immediately reappears. Never pass native IDs to a view.
use moteshift::storage::{Result, local_ref};
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

#[derive(Clone, Default)]
pub struct Changes(Arc<AtomicU64>, Arc<AtomicBool>, Arc<AtomicBool>);
impl Changes {
    pub fn lost(&self) {
        self.2.store(true, Ordering::Release);
    }
    pub fn announce(&self) -> bool {
        let _ = self
            .0
            .try_update(Ordering::AcqRel, Ordering::Acquire, |v| v.checked_add(1));
        !self.1.swap(true, Ordering::AcqRel)
    }
    pub fn matches(&self, stamp: u64) -> bool {
        stamp != u64::MAX && self.current() == stamp
    }
    fn current(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
}
struct Follow {
    token: String,
    view: u64,
    revision: u64,
    last: u64,
    issued: Instant,
    next: Instant,
    left: u8,
}
const STALE: &str = "连接核对已失效，请手动检查";
#[derive(Default)]
pub struct Inventory {
    pub changes: Changes,
    pub watching: bool,
    handled: u64,
    serial: u64,
    checked: Option<u64>,
    follow: Option<Follow>,
}
impl Inventory {
    pub fn end(&mut self) {
        self.follow = None;
    }
    pub fn drop_token(&mut self, request: &Value) {
        if self
            .follow
            .as_ref()
            .is_some_and(|f| f.token == request["token"])
        {
            self.end();
        }
    }
    pub fn start(&mut self, view: u64, revision: u64, now: Instant) -> Result<Value> {
        if !self.watching || self.handled != self.generation() || self.handled == u64::MAX {
            return Err(STALE);
        }
        let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let result = json!({"token":token,"generation":self.handled.to_string()});
        self.follow = Some(Follow {
            token,
            view,
            revision,
            last: self.handled,
            issued: now,
            next: now,
            left: 4,
        });
        Ok(result)
    }
    pub fn spend(&mut self, view: u64, revision: u64, r: &Value, now: Instant) -> Result<u8> {
        let version = self.generation();
        let f = self.follow.as_mut().ok_or(STALE)?;
        if !self.watching
            || self.handled != version
            || version == u64::MAX
            || f.last >= version
            || f.token != r["token"]
            || f.view != view
            || f.revision != revision
            || f.left == 0
            || r["inventory"].as_str().and_then(|n| n.parse().ok()) != Some(version)
            || now < f.next
            || now.saturating_duration_since(f.issued) >= Duration::from_secs(120)
        {
            return Err(STALE);
        }
        f.last = version;
        f.next = now + Duration::from_secs(2);
        f.left -= 1;
        Ok(f.left)
    }
    pub fn pending(&mut self) -> Option<Value> {
        self.changes.1.store(false, Ordering::Release);
        let version = self.changes.current();
        if version == self.handled {
            return None;
        }
        self.handled = version;
        self.checked = None;
        if self.changes.2.swap(false, Ordering::AcqRel) {
            self.watching = false;
            self.end();
        }
        Some(
            json!({"type":"inventoryChange","generation":version.to_string(),"watching":self.watching}),
        )
    }
    pub fn observe(&mut self, read: impl FnOnce() -> Result<Value>) -> Result<Value> {
        let version = self.changes.current();
        let error = "设备列表已变化，请重新检查连接";
        if self.handled != version || version == u64::MAX {
            return Err(error);
        }
        self.serial = self.serial.checked_add(1).ok_or(error)?;
        self.checked = None;
        let mut result = read()?;
        if !result.is_object() || self.changes.current() != version {
            return Err(error);
        }
        result["generation"] = json!(version.to_string());
        result["turn"] = json!(self.serial.to_string());
        result["watching"] = json!(self.watching);
        if result["identity"] == "single" && result["inventory_complete"] == true {
            self.checked = Some(version);
        }
        Ok(result)
    }
    pub fn verified(&self) -> bool {
        let version = self.changes.current();
        version != u64::MAX && self.handled == version && self.checked == Some(version)
    }
    pub fn current(&self, command: &Value) -> bool {
        self.verified()
            && command["inventory"]
                .as_str()
                .and_then(|v| v.parse::<u64>().ok())
                == Some(self.handled)
    }
    /// Return the generation last processed on the application thread.
    /// A pending notification must not be mistaken for an accepted refresh.
    pub fn stamp(&self) -> u64 {
        self.handled
    }
    pub fn unchanged(&self, stamp: u64) -> bool {
        self.handled == stamp && self.changes.matches(stamp)
    }
    pub fn generation(&self) -> u64 {
        self.changes.current()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn one() -> Result<Value> {
        Ok(json!({"identity":"single","inventory_complete":true}))
    }
    #[test]
    fn temporary_refresh_needs_a_change_and_cannot_poll() -> Result<()> {
        let mut list = Inventory::default();
        let now = Instant::now();
        assert!(list.start(1, 3, now).is_err());
        list.watching = true;
        let mut r = list.start(1, 3, now)?;
        r["inventory"] = json!("0");
        assert!(list.spend(1, 3, &r, now).is_err());
        for n in 1..=5 {
            list.changes.announce();
            list.pending();
            let when = now + Duration::from_secs(n * 2);
            assert!(list.spend(1, 3, &r, when).is_err());
            r["inventory"] = json!(n.to_string());
            assert!(list.spend(1, 4, &r, when).is_err());
            assert!(list.spend(2, 3, &r, when).is_err());
            if n > 1 {
                assert!(
                    list.spend(1, 3, &r, when - Duration::from_millis(1))
                        .is_err()
                );
            }
            if n < 5 {
                assert_eq!(list.spend(1, 3, &r, when)?, 4 - n as u8);
            }
            assert!(list.spend(1, 3, &r, when).is_err());
        }
        let mut second = list.start(1, 3, now)?;
        list.drop_token(&r);
        list.changes.announce();
        list.pending();
        second["inventory"] = json!("6");
        assert_eq!(
            list.spend(1, 3, &second, now + Duration::from_secs(119))?,
            3
        );
        list.changes.announce();
        list.pending();
        second["inventory"] = json!("7");
        assert!(
            list.spend(1, 3, &second, now + Duration::from_secs(122))
                .is_err()
        );
        let mut third = list.start(1, 3, now)?;
        list.changes.announce();
        list.pending();
        third["inventory"] = json!("8");
        assert!(
            list.spend(1, 3, &third, now + Duration::from_secs(120))
                .is_err()
        );
        list.drop_token(&third);
        assert!(list.spend(1, 3, &third, now).is_err());
        Ok(())
    }
    #[test]
    fn subscription_loss_ends_follow_and_preserves_manual_checks() -> Result<()> {
        let mut list = Inventory {
            watching: true,
            ..Inventory::default()
        };
        let request = list.start(1, 1, Instant::now())?;
        list.changes.lost();
        list.changes.announce();
        let change = list.pending().ok_or("event not observed")?;
        assert_eq!(change["watching"], false);
        assert!(!list.watching && list.follow.is_none());
        assert!(list.spend(1, 1, &request, Instant::now()).is_err());
        let one = list.observe(one)?;
        assert!(list.current(&json!({"inventory":one["generation"]})));
        Ok(())
    }
    #[test]
    fn reconnect_and_out_of_order_reads_do_not_revive_a_command() -> Result<()> {
        let mut list = Inventory::default();
        let request = json!({"inventory":"0"});
        assert!(!list.current(&request));
        let ok = list.observe(one)?;
        assert_eq!(ok["generation"], "0");
        assert!(list.current(&request));
        let signal = list.changes.clone();
        signal.announce();
        assert!(!list.current(&request));
        assert!(list.observe(one).is_err());
        assert!(list.pending().is_some() && list.pending().is_none());
        let same = list.observe(one)?;
        assert_eq!(same["generation"], "1");
        assert!(!list.current(&request));
        let next = json!({"inventory":"1"});
        assert!(list.current(&next));
        assert!(
            list.observe(|| {
                signal.announce();
                one()
            })
            .is_err()
        );
        assert!(!list.current(&next));
        Ok(())
    }
    #[test]
    fn burst_is_coalesced_but_each_distinct_change_retires_an_old_read() -> Result<()> {
        let mut list = Inventory::default();
        for n in 0..500 {
            assert_eq!(list.changes.announce(), n == 0);
        }
        assert_eq!(list.generation(), 500);
        assert_eq!(list.pending().ok_or("missing")?["generation"], "500");
        assert!(list.pending().is_none());
        let r = json!({"inventory":"500"});
        for state in ["absent", "uncertain", "multiple", "single"] {
            list.observe(one)?;
            assert!(list.current(&r));
            list.observe(|| Ok(json!({"identity":state,"inventory_complete":state!="single"})))?;
            assert!(!list.current(&r));
        }
        list.observe(one)?;
        assert!(list.observe(|| Err("lost")).is_err());
        assert!(!list.current(&r));
        list.changes.0.store(u64::MAX, Ordering::Release);
        list.changes.announce();
        list.pending();
        assert!(list.observe(one).is_err());
        assert!(!list.current(&json!({"inventory":u64::MAX.to_string()})));
        Ok(())
    }
}
