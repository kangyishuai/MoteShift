//! Optional mDNS discovery strictly scoped to the invitation window.
use super::{Switch, private, wire::INVITE};
use crate::storage::{Result, local_ref};
use mdns_sd::{IfKind, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::net::{IpAddr, Ipv4Addr};

const KIND: &str = "_moteshift._tcp.local.";
const FAILURE: &str = "暂时无法发现附近电脑，可以手动填写内网地址";

// IPv4 host bits depend on the configured mask, not the last octet.
// For a routed, private destination outside that subnet we have no remote
// mask; the address remains a candidate, never an authority.
pub(super) fn unicast(local: Ipv4Addr, mask: Ipv4Addr, remote: Ipv4Addr) -> bool {
    let bits = u32::from(mask);
    let inverted = !bits;
    if !private(local) || !private(remote) || bits == 0 || inverted & inverted.wrapping_add(1) != 0
    {
        return false;
    }
    let address = u32::from(remote);
    let same = u32::from(local) & bits == address & bits;
    let host = address & inverted;
    !same || inverted < 2 || (host != 0 && host != inverted)
}

/// Verify the local interface and reject local or direct broadcast addresses.
pub fn route(local: Ipv4Addr, remote: Ipv4Addr) -> Result<()> {
    let list = if_addrs::get_if_addrs().map_err(|_| FAILURE)?;
    if list.iter().any(|i| i.ip() == IpAddr::V4(remote)) {
        return Err("请选择另一台电脑");
    }
    if !list.iter().any(|i| {
        matches!(&i.addr,if_addrs::IfAddr::V4(v)
        if v.ip==local&&unicast(local,v.netmask,remote))
    }) {
        return Err("所选网卡已变化或对方地址无效");
    }
    Ok(())
}

/// List private IPv4 addresses only when the user opens network settings.
/// No computer name, other interface metadata or outgoing probes.
pub fn interfaces() -> Result<Vec<Ipv4Addr>> {
    let mut found: Vec<_> = if_addrs::get_if_addrs()
        .map_err(|_| FAILURE)?
        .into_iter()
        .filter_map(|i| {
            if let if_addrs::IfAddr::V4(v) = i.addr
                && unicast(v.ip, v.netmask, v.ip)
            {
                Some(v.ip)
            } else {
                None
            }
        })
        .collect();
    found.sort_unstable();
    found.dedup();
    Ok(found)
}

/// Does not convey any permission. Advertises only a random instance and
/// protocol identifier, never the host name, application list or certificate.
pub struct Announcement {
    stop: Switch,
    daemon: ServiceDaemon,
    events: mdns_sd::Receiver<ServiceEvent>,
    local: Ipv4Addr,
}

impl Announcement {
    /// Opt in on one selected interface only.
    pub fn start(local: Ipv4Addr, stop: &Switch) -> Result<Self> {
        stop.check()?;
        if !private(local) {
            return Err(FAILURE);
        }
        let instance = format!("ms-{:016x}", local_ref()?);
        let address = IpAddr::V4(local);
        let properties = [("v", "1")];
        let info = ServiceInfo::new(
            KIND,
            &instance,
            &format!("{instance}.local."),
            address,
            INVITE,
            &properties[..],
        )
        .map_err(|_| FAILURE)?;
        let daemon = ServiceDaemon::new().map_err(|_| FAILURE)?;
        let start = (|| {
            daemon.disable_interface(IfKind::All).map_err(|_| FAILURE)?;
            daemon
                .enable_interface(IfKind::Addr(address))
                .map_err(|_| FAILURE)?;
            stop.check()?;
            daemon.register(info).map_err(|_| FAILURE)?;
            daemon.browse(KIND).map_err(|_| FAILURE)
        })();
        match start {
            Ok(events) => Ok(Self {
                stop: stop.clone(),
                daemon,
                events,
                local,
            }),
            Err(e) => {
                let _ = daemon.shutdown();
                Err(e)
            }
        }
    }

    /// Poll a bounded number of public suggestions. The user must choose the target.
    pub fn candidates(&self) -> Vec<Ipv4Addr> {
        let mut found = Vec::new();
        if self.stop.check().is_err() {
            return found;
        }
        for _ in 0..16 {
            let Ok(event) = self.events.try_recv() else {
                break;
            };
            if let ServiceEvent::ServiceResolved(service) = event
                && service.get_port() == INVITE
                && service.get_property_val_str("v") == Some("1")
            {
                for ip in service.get_addresses_v4() {
                    if found.len() >= 16 {
                        break;
                    }
                    if private(ip) && ip != self.local && !found.contains(&ip) {
                        found.push(ip);
                    }
                }
            }
        }
        found
    }
}
impl Drop for Announcement {
    fn drop(&mut self) {
        let _ = self.daemon.stop_browse(KIND);
        let _ = self.daemon.shutdown();
    }
}
