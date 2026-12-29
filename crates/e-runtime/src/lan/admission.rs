//! Device policy for fully handshaken LAN connections. Only the first client
//! bidirectional stream is admission; no workspace authority is implied.
use super::{peer_id, proof, Identity, IncompatibleAdmission};
use crate::remote::Peer;
use anyhow::{anyhow, ensure, Result};
use quinn::Connection;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::{sync::Semaphore, task::spawn_blocking, time::timeout};
use zeroize::Zeroizing;

#[cfg(feature = "local")]
use crate::remote::{BlockTarget, BlockedPeer, ChallengeStatus, Consent};
#[cfg(feature = "local")]
use anyhow::Context;
#[cfg(feature = "local")]
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Mutex, MutexGuard},
    time::{SystemTime, UNIX_EPOCH},
};
#[cfg(feature = "local")]
use subtle::ConstantTimeEq;
#[cfg(feature = "local")]
use tokio::{
    sync::{oneshot, watch},
    time::Instant,
};

mod pake;
#[cfg(all(test, feature = "local"))]
mod tests;
#[cfg(feature = "local")]
mod trust;
mod wire;

pub use wire::{join, pair};

#[cfg(feature = "local")]
const RECOVERY: Duration = Duration::from_secs(30);
pub const CONSENT: Duration = Duration::from_secs(60);
const IO: Duration = Duration::from_secs(10);
#[cfg(feature = "local")]
const INVITATION: Duration = Duration::from_secs(300);
#[cfg(feature = "local")]
const GUESSES: u8 = 5;
static CLIENT_WORKERS: Semaphore = Semaphore::const_new(2);
#[cfg(feature = "local")]
const MAX_LINKS: usize = 32;
#[cfg(feature = "local")]
const MAX_TRUST: usize = 128;

#[cfg(feature = "local")]
pub struct Status {
    pub pending: Vec<Consent>,
    pub trusted: Vec<Peer>,
    pub blocked: Vec<BlockedPeer>,
    pub incoming: Vec<Peer>,
    pub challenge: Option<ChallengeStatus>,
}

#[cfg(feature = "local")]
pub struct Admission {
    pub peer: Peer,
    pub link: String,
    pub resumed: bool,
}

pub struct Welcome {
    pub peer: Peer,
    pub resume: String,
    pub remembered: bool,
}

#[cfg(feature = "local")]
#[derive(Clone)]
pub struct Gate(Arc<Inner>);

#[cfg(feature = "local")]
struct Inner {
    state: Mutex<State>,
    trust: trust::Store,
    pairing_workers: Arc<Semaphore>,
    admissions: Semaphore,
}

#[cfg(feature = "local")]
#[derive(Default)]
struct State {
    host: Option<Peer>,
    present: bool,
    generation: u64,
    challenge: Option<Challenge>,
    attempts: BTreeMap<u64, Attempt>,
    access: trust::Access,
    links: BTreeMap<String, Link>,
}

#[cfg(feature = "local")]
struct Challenge {
    file: Arc<pake::PasswordFile>,
    status: ChallengeStatus,
    deadline: Instant,
    remaining: u8,
    live: watch::Sender<()>,
}

#[cfg(feature = "local")]
struct Attempt {
    consent: Consent,
    deadline: Instant,
    approve: Option<oneshot::Sender<()>>,
}

#[cfg(feature = "local")]
struct Link {
    peer: Peer,
    id: String,
    token: Zeroizing<String>,
    proposed: Option<Zeroizing<String>>,
    transport: Transport,
}

#[cfg(feature = "local")]
enum Transport {
    Live(Connection),
    Lost(Instant),
}

#[cfg(feature = "local")]
impl State {
    fn invalidate(&mut self) {
        self.generation += 1;
        self.challenge = None;
        self.attempts.clear();
    }

    fn prune(&mut self) {
        let now = Instant::now();
        self.links
            .retain(|_, link| !matches!(link.transport, Transport::Lost(end) if now >= end));
        self.attempts.retain(|_, a| now < a.deadline);
        if self.challenge.as_ref().is_some_and(|c| now >= c.deadline) {
            self.challenge = None;
        }
    }

    fn cut(&mut self, pin: &str) -> Option<Connection> {
        self.attempts
            .retain(|_, a| a.consent.peer.fingerprint != pin);
        match self.links.remove(pin)?.transport {
            Transport::Live(connection) => Some(connection),
            Transport::Lost(_) => None,
        }
    }
}

#[cfg(feature = "local")]
fn close(connection: Option<Connection>) {
    if let Some(connection) = connection {
        connection.close(0u32.into(), b"disconnected");
    }
}

#[cfg(feature = "local")]
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    aws_lc_rs::rand::fill(&mut bytes).map_err(|_| anyhow!("device randomness unavailable"))?;
    Ok(bytes)
}

#[cfg(feature = "local")]
fn secret() -> Result<String> {
    Ok(format!(
        "{:032x}{:032x}",
        u128::from_be_bytes(random()?),
        u128::from_be_bytes(random()?)
    ))
}

use super::discovery::valid_name;

#[cfg(feature = "local")]
impl Gate {
    /// One gate per private, owner-only state directory.
    pub async fn open(private_root: PathBuf) -> Result<Self> {
        let (trust, access) = trust::Store::open(private_root).await?;
        Ok(Self(Arc::new(Inner {
            state: Mutex::new(State {
                access,
                ..State::default()
            }),
            trust,
            pairing_workers: Arc::new(Semaphore::new(2)),
            admissions: Semaphore::new(16),
        })))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        let mut state = self.0.state.lock().expect("admission state poisoned");
        state.prune();
        state
    }

    pub async fn present(&self, identity: Peer) {
        let mut state = self.state();
        if !state.present
            || state
                .host
                .as_ref()
                .is_none_or(|host| host.fingerprint != identity.fingerprint)
        {
            state.invalidate();
        }
        state.present = true;
        state.host = Some(identity);
    }

    /// Synchronous so dropping the local IPC owner cannot leave admission open.
    pub fn absent(&self) {
        let mut state = self.state();
        state.present = false;
        state.invalidate();
    }

    pub async fn issue(
        &self,
        password: Option<String>,
    ) -> Result<(ChallengeStatus, Option<String>)> {
        let password = password.map(Zeroizing::new);
        let deadline = Instant::now() + INVITATION;
        let expires_at_ms = (SystemTime::now() + INVITATION)
            .duration_since(UNIX_EPOCH)?
            .as_millis()
            .try_into()?;
        let generation = {
            let mut state = self.state();
            ensure!(state.present, "host absent");
            state.invalidate();
            state.generation
        };
        let permit = self.0.pairing_workers.clone().try_acquire_owned()?;
        let (file, code) = timeout(
            IO,
            spawn_blocking(move || {
                let _permit = permit;
                pake::PasswordFile::issue(password)
            }),
        )
        .await???;
        let status = ChallengeStatus {
            generation,
            expires_at_ms,
        };
        let mut state = self.state();
        ensure!(
            state.generation == generation && Instant::now() < deadline,
            "challenge cancelled"
        );
        state.challenge = Some(Challenge {
            file: Arc::new(file),
            status,
            deadline,
            remaining: GUESSES,
            live: watch::channel(()).0,
        });
        Ok((status, code))
    }

    pub async fn decide(&self, request: u64, allow: bool) -> Result<()> {
        let mut state = self.state();
        let attempt = state
            .attempts
            .get_mut(&request)
            .context("expired request")?;
        let approve = attempt.approve.take().context("already decided")?;
        if !allow {
            state.attempts.remove(&request);
            return Ok(());
        }
        approve.send(()).map_err(|_| anyhow!("request closed"))
    }

    pub async fn disconnect(&self, fingerprint: &str) {
        let connection = self.state().cut(fingerprint);
        close(connection);
    }

    pub async fn revoke(&self, fingerprint: &str) -> Result<()> {
        let gate = self.clone();
        let fingerprint = fingerprint.to_owned();
        tokio::spawn(async move { gate.remove_trust(&fingerprint).await }).await?
    }

    pub async fn status(&self) -> Status {
        let state = self.state();
        Status {
            pending: state
                .attempts
                .values()
                .filter(|a| a.approve.is_some())
                .map(|a| a.consent.clone())
                .collect(),
            trusted: state.access.trusted.values().cloned().collect(),
            blocked: state.access.blocked.values().cloned().collect(),
            incoming: state.links.values().map(|link| link.peer.clone()).collect(),
            challenge: state
                .challenge
                .as_ref()
                .filter(|c| c.remaining != 0)
                .map(|c| c.status),
        }
    }

    pub async fn lost(&self, link: &str, connection: &Connection) {
        let mut state = self.state();
        if let Some(current) = state.links.values_mut().find(|item| item.id == link) {
            if matches!(&current.transport, Transport::Live(c) if c.stable_id() == connection.stable_id())
            {
                current.transport = Transport::Lost(Instant::now() + RECOVERY);
            }
        }
    }

    pub async fn retained(&self, link: &str) -> bool {
        self.state().links.values().any(|item| item.id == link)
    }
}
