//! One-way hints. No query responses, credentials, authority or workspace metadata.
#[cfg(feature = "local")]
use crate::remote::Peer;
#[cfg(feature = "local")]
use anyhow::{ensure, Result};
#[cfg(feature = "local")]
use serde::{Deserialize, Serialize};
#[cfg(feature = "local")]
use std::{
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    time::Duration,
};
#[cfg(feature = "local")]
use tokio::{
    net::UdpSocket,
    time::{timeout_at, Instant},
};

#[cfg(feature = "local")]
const PORT: u16 = 47621;
#[cfg(feature = "local")]
const LIMIT: usize = 512;

#[cfg(feature = "local")]
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Advertisement {
    e_lan: u8,
    peer: Peer,
    port: u16,
}

pub fn local_name() -> String {
    #[cfg(unix)]
    let name = rustix::system::uname()
        .nodename()
        .to_str()
        .ok()
        .map(str::to_owned);
    #[cfg(not(unix))]
    let name = std::env::var("COMPUTERNAME").ok();
    name.filter(|name| valid_name(name))
        .unwrap_or_else(|| "Desktop".into())
}

pub fn valid_name(name: &str) -> bool {
    !name.trim().is_empty()
        && name.len() <= 128
        && crate::tool_data::literal_tool_text(name, 128, false).is_some()
}

#[cfg(feature = "local")]
fn private(ip: &Ipv4Addr) -> bool {
    ip.is_private() || ip.is_link_local()
}

#[cfg(feature = "local")]
pub async fn advertise(peer: Peer, address: SocketAddrV4) -> Result<()> {
    ensure!(
        private(address.ip()) && valid_name(&peer.name),
        "invalid discovery address or name"
    );
    let socket = UdpSocket::bind((*address.ip(), 0)).await?;
    socket.set_broadcast(true)?;
    let bytes = serde_json::to_vec(&Advertisement {
        e_lan: 1,
        peer,
        port: address.port(),
    })?;
    ensure!(bytes.len() <= LIMIT, "discovery hint too long");
    loop {
        socket.send_to(&bytes, (Ipv4Addr::BROADCAST, PORT)).await?;
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

#[cfg(feature = "local")]
pub async fn discover() -> Result<Vec<(Peer, SocketAddrV4)>> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT)).await?;
    let deadline = Instant::now() + Duration::from_millis(2600);
    let mut hints: Vec<(Peer, SocketAddrV4)> = Vec::new();
    let mut buf = [0; LIMIT + 1];
    for _ in 0..256 {
        let Ok(packet) = timeout_at(deadline, socket.recv_from(&mut buf)).await else {
            break;
        };
        let Ok((length, SocketAddr::V4(source))) = packet else {
            continue;
        };
        if length > LIMIT || !private(source.ip()) {
            continue;
        }
        let Ok(Advertisement {
            e_lan: 1,
            peer,
            port,
        }) = serde_json::from_slice(&buf[..length])
        else {
            continue;
        };
        if port == 0
            || !valid_name(&peer.name)
            || peer.fingerprint.len() != 64
            || !peer.fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
        {
            continue;
        }
        let address = SocketAddrV4::new(*source.ip(), port);
        if !hints.iter().any(|(_, addr)| *addr == address) {
            hints.push((peer, address));
            if hints.len() == 32 {
                break;
            }
        }
    }
    Ok(hints)
}
