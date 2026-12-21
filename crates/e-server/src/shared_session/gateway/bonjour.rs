use anyhow::{ensure, Result};
use e_runtime::remote::Peer;
use mdns_sd::{IfKind, ServiceDaemon, ServiceInfo};
use std::net::{IpAddr, SocketAddrV4};

pub(super) struct Announcement {
    daemon: ServiceDaemon,
    fullname: String,
}

impl Announcement {
    pub fn publish(peer: &Peer, address: SocketAddrV4) -> Result<Self> {
        let ip = *address.ip();
        ensure!(ip.is_private() || ip.is_link_local());
        let instance = format!("e-{}", &peer.fingerprint[..16]);
        let endpoint = address.to_string();
        let properties = [
            ("id", peer.fingerprint.as_str()),
            ("name", peer.name.as_str()),
            ("addr", endpoint.as_str()),
        ];
        let interface = IfKind::Addr(IpAddr::V4(ip));
        let mut service = ServiceInfo::new(
            "_e-agent._udp.local.",
            &instance,
            &format!("{instance}.local."),
            IpAddr::V4(ip),
            address.port(),
            &properties[..],
        )?;
        service.set_interfaces(vec![interface.clone()]);
        service.set_host_ttl(30)?;
        service.set_other_ttl(30)?;
        let announcement = Self {
            daemon: ServiceDaemon::new()?,
            fullname: service.get_fullname().to_owned(),
        };
        announcement.daemon.disable_interface(IfKind::All)?;
        announcement.daemon.enable_interface(interface)?;
        announcement.daemon.register(service)?;
        Ok(announcement)
    }
}

impl Drop for Announcement {
    fn drop(&mut self) {
        let _ = self.daemon.unregister(&self.fullname);
        let _ = self.daemon.shutdown();
    }
}
