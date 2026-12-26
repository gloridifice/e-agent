//! One read-only, multiplexed stream per visiting transport, not per workspace.
use super::*;
use crate::{
    lan::visit::Transport,
    session_activity::{Frame, Mount, MAX_MOUNTS},
};

pub(super) const TAG: u8 = 4;
/// Allow the replacement reader to start while the retired stream drains.
pub const READERS: u32 = 2;
const BOUND: usize = 32 * 1024;

pub fn validate(mounts: &[Mount]) -> Result<()> {
    ensure!(
        (1..=MAX_MOUNTS).contains(&mounts.len()),
        "invalid mount count"
    );
    let mut ids = std::collections::HashSet::new();
    for mount in mounts {
        ensure!(
            mount.workspace.0.len() == 32 && ids.insert(&mount.workspace),
            "invalid mount"
        );
    }
    Ok(())
}

pub(super) async fn accept(send: SendStream, mut recv: RecvStream) -> Result<Incoming> {
    let mounts: Vec<Mount> = serde_json::from_slice(&recv.read_to_end(BOUND).await?)?;
    validate(&mounts)?;
    Ok(Incoming::Activity(mounts, send))
}

pub async fn send(output: &mut SendStream, frame: &Frame) -> Result<()> {
    let bytes = serde_json::to_vec(frame)?;
    ensure!(bytes.len() <= BOUND, "activity frame too large");
    output
        .write_all(&(bytes.len() as u16).to_be_bytes())
        .await?;
    output.write_all(&bytes).await?;
    Ok(())
}

pub enum Reader {
    Direct(RecvStream),
    #[cfg(feature = "local")]
    Local(crate::local_ipc::Connection),
}

impl Transport {
    pub async fn activity(&self, mounts: &[Mount]) -> Result<Reader> {
        validate(mounts)?;
        timeout(DEADLINE, async {
            match self {
                Self::Direct(connection) => {
                    let mut bytes = vec![TAG];
                    serde_json::to_writer(&mut bytes, mounts)?;
                    ensure!(bytes.len() <= BOUND, "activity request too large");
                    let (mut send, recv) = connection.open_bi().await?;
                    send.write_all(&bytes).await?;
                    send.finish()?;
                    Ok(Reader::Direct(recv))
                }
                #[cfg(feature = "local")]
                Self::Local(visit) => Ok(Reader::Local(
                    visit
                        .open(crate::lan::visit::Operation::Activity(mounts.to_vec()))
                        .await?,
                )),
            }
        })
        .await?
    }
}

impl Reader {
    pub async fn next(&mut self) -> Result<Frame> {
        match self {
            Self::Direct(input) => {
                let high = input.read_u8().await?;
                let low = timeout(DEADLINE, input.read_u8()).await??;
                let length = u16::from_be_bytes([high, low]) as usize;
                ensure!(length <= BOUND, "activity frame too large");
                let mut bytes = vec![0; length];
                timeout(DEADLINE, input.read_exact(&mut bytes)).await??;
                Ok(serde_json::from_slice(&bytes)?)
            }
            #[cfg(feature = "local")]
            Self::Local(input) => input
                .recv()
                .await?
                .ok_or_else(|| anyhow::anyhow!("activity stream closed")),
        }
    }
}
