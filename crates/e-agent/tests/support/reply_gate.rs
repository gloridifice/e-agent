use std::{
    net::{SocketAddr, SocketAddrV4},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};
use tokio::{net::UdpSocket, task::JoinSet};

/// Drop replies without inspecting packets or interrupting visitor-to-host traffic.
pub struct ReplyGate {
    pub address: SocketAddrV4,
    blocked: Arc<AtomicBool>,
    _relay: JoinSet<std::io::Result<()>>,
}

impl ReplyGate {
    pub async fn open(host: SocketAddrV4) -> anyhow::Result<Self> {
        let socket = UdpSocket::bind("127.0.0.1:0").await?;
        let SocketAddr::V4(address) = socket.local_addr()? else {
            anyhow::bail!("expected IPv4")
        };
        let target = SocketAddr::V4(host);
        let blocked = Arc::new(AtomicBool::new(false));
        let cut = blocked.clone();
        let mut relay = JoinSet::new();
        relay.spawn(async move {
            let mut guest = None;
            let mut packet = [0; 65_507];
            loop {
                let (n, from) = socket.recv_from(&mut packet).await?;
                if from != target {
                    guest = Some(from);
                    socket.send_to(&packet[..n], target).await?;
                } else if let Some(address) = guest.filter(|_| !cut.load(Ordering::Relaxed)) {
                    socket.send_to(&packet[..n], address).await?;
                }
            }
        });
        Ok(Self {
            address,
            blocked,
            _relay: relay,
        })
    }

    pub fn block(&self, blocked: bool) {
        self.blocked.store(blocked, Ordering::Relaxed);
    }
}
