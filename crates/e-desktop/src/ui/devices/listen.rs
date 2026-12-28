use super::*;
use if_addrs::Interface;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};

pub(super) fn field(
    listening: Option<SocketAddrV4>,
    demo: bool,
    w: &mut Window,
    cx: &mut Cx,
) -> Entity<InputState> {
    if let Some(address) = listening {
        return cx.new(|cx| InputState::new(w, cx).default_value(address.to_string()));
    }
    if demo {
        return cx.new(|cx| InputState::new(w, cx).default_value("192.168.1.10:8443"));
    }
    let input = cx.new(|cx| InputState::new(w, cx));
    let id = input.entity_id();
    let job = cx.background_spawn(async { suggest() });
    cx.spawn_in(w, async move |view, cx| {
        let Some(address) = job.await else { return };
        let _ = view.update_in(cx, |s, w, cx| {
            if let Some(panel) = &s.devices.panel
                && panel.listen.entity_id() == id
                && panel.listen.read(cx).value().is_empty()
            {
                panel
                    .listen
                    .update(cx, |field, cx| field.set_value(address.to_string(), w, cx));
            }
        });
    })
    .detach();
    input
}

fn suggest() -> Option<SocketAddrV4> {
    let mut addresses = if_addrs::get_if_addrs()
        .ok()?
        .into_iter()
        .filter_map(|interface| {
            let IpAddr::V4(ip) = interface.ip() else {
                return None;
            };
            (ip.is_private() && interface.is_oper_up() && !interface.is_p2p() && lan(&interface))
                .then_some(ip)
        });
    let first = addresses.next()?;
    // A VPN can own the default route. Only use it to break ties between LAN addresses.
    let route = std::cell::LazyCell::new(route_source);
    let preferred = addresses.find(|&ip| Some(IpAddr::V4(ip)) == *route);
    Some(SocketAddrV4::new(preferred.unwrap_or(first), 8443))
}

fn route_source() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    Some(socket.local_addr().ok()?.ip())
}

#[cfg(windows)]
fn lan(interface: &Interface) -> bool {
    use windows_sys::Win32::NetworkManagement::{
        IpHelper::{GetIfEntry2, IF_TYPE_ETHERNET_CSMACD, IF_TYPE_IEEE80211, MIB_IF_ROW2},
        Ndis::NIIF_HARDWARE_INTERFACE,
    };
    let Some(index) = interface.index else {
        return false;
    };
    let mut row = MIB_IF_ROW2 {
        InterfaceIndex: index,
        ..Default::default()
    };
    // SAFETY: the initialized row supplies the interface index and receives the result.
    (unsafe { GetIfEntry2(&mut row) }) == 0
        && matches!(row.Type, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211)
        && u32::from(row.InterfaceAndOperStatusFlags._bitfield) & NIIF_HARDWARE_INTERFACE != 0
}

#[cfg(target_os = "linux")]
fn lan(interface: &Interface) -> bool {
    // Virtual bridges, veth and tunnels have no backing hardware device.
    std::path::Path::new("/sys/class/net")
        .join(&interface.name)
        .join("device")
        .exists()
}

#[cfg(not(any(windows, target_os = "linux")))]
fn lan(interface: &Interface) -> bool {
    !cfg!(target_os = "macos") || interface.name.starts_with("en")
}
