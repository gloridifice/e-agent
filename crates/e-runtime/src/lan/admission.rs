//! Device policy for fully handshaken LAN connections. Only the first client
//! bidirectional stream is admission; no workspace authority is implied.
use super::{peer_id, PairingPassword};
use crate::remote::{Consent, Peer};
use anyhow::{anyhow, ensure, Context, Result};
use quinn::Connection;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex, MutexGuard},
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{
    sync::{oneshot, Semaphore},
    task::spawn_blocking,
    time::{timeout, Instant},
};
use zeroize::Zeroizing;

#[cfg(test)]
mod tests;
mod trust;
mod wire;

pub use wire::join;

const RECOVERY: Duration = Duration::from_secs(30);
const CONSENT: Duration = Duration::from_secs(60);
const IO: Duration = Duration::from_secs(10);
const MAX_LINKS: usize = 32;
const MAX_TRUST: usize = 128;

pub struct Status {
    pub pending: Vec<Consent>,
    pub trusted: Vec<Peer>,
    pub incoming: Vec<Peer>,
    pub challenge_active: bool,
}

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

#[derive(Clone)]
pub struct Gate(Arc<Inner>);

struct Inner {
    state: Mutex<State>,
    trust: trust::Store,
    hashing: Arc<Semaphore>,
    admissions: Semaphore,
}

#[derive(Default)]
struct State {
    host: Option<Peer>,
    present: bool,
    generation: u64,
    challenge: Option<PairingPassword>,
    attempts: BTreeMap<u64, Attempt>,
    trusted: BTreeMap<String, Peer>,
    links: BTreeMap<String, Link>,
}

struct Attempt {
    consent: Consent,
    deadline: Option<Instant>,
    approve: Option<oneshot::Sender<()>>,
}

struct Link {
    peer: Peer,
    id: String,
    token: Zeroizing<String>,
    proposed: Option<Zeroizing<String>>,
    transport: Transport,
}

enum Transport {
    Live(Connection),
    Lost(Instant),
}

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
        self.attempts
            .retain(|_, a| a.deadline.is_none_or(|end| now < end));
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

fn close(connection: Option<Connection>) {
    if let Some(connection) = connection {
        connection.close(0u32.into(), b"disconnected");
    }
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    aws_lc_rs::rand::fill(&mut bytes).map_err(|_| anyhow!("device randomness unavailable"))?;
    Ok(bytes)
}

fn secret() -> Result<String> {
    Ok(format!(
        "{:032x}{:032x}",
        u128::from_be_bytes(random()?),
        u128::from_be_bytes(random()?)
    ))
}

use super::discovery::valid_name;

impl Gate {
    /// One gate per private, owner-only state directory.
    pub async fn open(private_root: PathBuf) -> Result<Self> {
        let (trust, trusted) = trust::Store::open(private_root).await?;
        Ok(Self(Arc::new(Inner {
            state: Mutex::new(State {
                trusted,
                ..State::default()
            }),
            trust,
            hashing: Arc::new(Semaphore::new(1)),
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

    pub async fn issue(&self, password: Option<String>) -> Result<Option<String>> {
        let password = password.map(Zeroizing::new);
        let permit = self.0.hashing.clone().try_acquire_owned()?;
        let generation = {
            let mut state = self.state();
            ensure!(state.present, "host absent");
            state.invalidate();
            state.generation
        };
        let (challenge, code) = timeout(
            IO,
            spawn_blocking(move || {
                let _permit = permit;
                match password {
                    Some(password) => {
                        Ok::<_, anyhow::Error>((PairingPassword::custom(&password)?, None))
                    }
                    None => {
                        let (challenge, code) = PairingPassword::generate()?;
                        Ok((challenge, Some(code)))
                    }
                }
            }),
        )
        .await???;
        let mut state = self.state();
        ensure!(state.generation == generation, "challenge cancelled");
        state.challenge = Some(challenge);
        Ok(code.map(|code| code.to_string()))
    }

    pub async fn decide(&self, request: u64, allow: bool) -> Result<()> {
        let (approve, consent) = {
            let mut state = self.state();
            let attempt = state
                .attempts
                .get_mut(&request)
                .context("expired request")?;
            ensure!(attempt.deadline.is_some(), "not pending");
            let approve = attempt.approve.take().context("already decided")?;
            if !allow {
                state.attempts.remove(&request);
                return Ok(());
            }
            (approve, attempt.consent.clone())
        };
        if consent.remember {
            let gate = self.clone();
            // Complete the atomic write even if the management caller goes away.
            tokio::spawn(async move { gate.remember(consent).await }).await??;
        }
        approve.send(()).map_err(|_| anyhow!("request closed"))
    }

    pub async fn disconnect(&self, fingerprint: &str) {
        let connection = self.state().cut(fingerprint);
        close(connection);
    }

    pub async fn revoke(&self, fingerprint: &str) -> Result<()> {
        let connection = {
            let mut state = self.state();
            state.trusted.remove(fingerprint);
            state.cut(fingerprint)
        };
        close(connection);
        let gate = self.clone();
        tokio::spawn(async move { gate.flush_trust().await }).await?
    }

    pub async fn status(&self) -> Status {
        let state = self.state();
        Status {
            pending: state
                .attempts
                .values()
                .filter(|a| a.deadline.is_some() && a.approve.is_some())
                .map(|a| a.consent.clone())
                .collect(),
            trusted: state.trusted.values().cloned().collect(),
            incoming: state.links.values().map(|link| link.peer.clone()).collect(),
            challenge_active: state
                .challenge
                .as_ref()
                .is_some_and(PairingPassword::is_active),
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
