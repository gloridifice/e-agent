use super::*;
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use zeroize::Zeroize;

const VERSION: u8 = 5;
const FRAME: usize = 2048;
const HELLO: u8 = 1;
const MODE: u8 = 2;
const REQUEST: u8 = 3;
const RESPONSE: u8 = 4;
const FINALIZATION: u8 = 5;
const WAIT: u8 = 6;
const WELCOME: u8 = 7;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    name: String,
    admission: Request,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Pair { remember: bool },
    Trusted {},
    Continue { resume: ZeroizingToken },
}

#[derive(Serialize, Deserialize)]
#[serde(transparent)]
struct ZeroizingToken(String);

impl Drop for ZeroizingToken {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl ZeroizingToken {
    fn valid(&self) -> bool {
        self.0.len() == 64 && self.0.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    name: String,
    resume: ZeroizingToken,
    remembered: bool,
}

async fn send(tx: &mut quinn::SendStream, phase: u8, bytes: &[u8]) -> Result<()> {
    ensure!(bytes.len() <= FRAME, "admission frame too large");
    let [hi, lo] = (bytes.len() as u16).to_be_bytes();
    tx.write_all(&[VERSION, phase, hi, lo]).await?;
    tx.write_all(bytes).await?;
    Ok(())
}

async fn receive(rx: &mut quinn::RecvStream) -> Result<(u8, Zeroizing<Vec<u8>>)> {
    let mut header = [0; 4];
    rx.read_exact(&mut header).await?;
    let [version, phase, hi, lo] = header;
    if version != VERSION {
        return Err(IncompatibleAdmission.into());
    }
    let len = u16::from_be_bytes([hi, lo]) as usize;
    ensure!(len <= FRAME, "admission frame too large");
    let mut bytes = Zeroizing::new(vec![0; len]);
    rx.read_exact(&mut bytes).await?;
    Ok((phase, bytes))
}

async fn expect(rx: &mut quinn::RecvStream, expected: u8) -> Result<Zeroizing<Vec<u8>>> {
    let (phase, bytes) = receive(rx).await?;
    ensure!(phase == expected, "unexpected admission phase");
    Ok(bytes)
}

fn json<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    serde_json::from_slice(bytes).map_err(|_| anyhow!("invalid admission frame"))
}

async fn hello(
    connection: &Connection,
    name: String,
    admission: Request,
) -> Result<(quinn::SendStream, quinn::RecvStream)> {
    ensure!(valid_name(&name), "invalid device name");
    let (mut tx, rx) = connection.open_bi().await?;
    ensure!(tx.id().index() == 0, "admission must be first");
    let bytes = Zeroizing::new(serde_json::to_vec(&Hello { name, admission })?);
    send(&mut tx, HELLO, &bytes).await?;
    Ok((tx, rx))
}

async fn welcome(rx: &mut quinn::RecvStream, pairing: bool) -> Result<Reply> {
    for _ in 0..=CONSENT.as_secs() / IO.as_secs() {
        let (phase, bytes) = receive(rx).await?;
        if pairing && phase == WAIT && bytes.is_empty() {
            continue;
        }
        ensure!(phase == WELCOME, "unexpected admission phase");
        let reply: Reply = json(&bytes)?;
        rx.read_to_end(0).await?;
        ensure!(
            valid_name(&reply.name) && reply.resume.valid(),
            "invalid admission reply"
        );
        return Ok(reply);
    }
    Err(anyhow!("admission wait expired"))
}

impl Reply {
    fn into_welcome(mut self, fingerprint: String) -> Welcome {
        Welcome {
            peer: Peer {
                fingerprint,
                name: self.name,
            },
            resume: std::mem::take(&mut self.resume.0),
            remembered: self.remembered,
        }
    }
}

/// First-use admission. The unpinned transport never escapes on failure.
pub async fn pair(
    identity: &Identity,
    address: SocketAddr,
    name: String,
    secret: impl Into<Zeroizing<String>>,
    remember: bool,
) -> Result<(Connection, Welcome)> {
    let secret = secret.into();
    ensure!(
        (8..=128).contains(&secret.len()),
        "invalid pairing password"
    );
    let tls = identity.client_tls_with(Arc::new(proof::PairingHost))?;
    let connection = identity.dial(address, tls).await?;
    let fingerprint = peer_id(&connection)?;
    ensure!(
        fingerprint != identity.fingerprint(),
        "cannot pair with self"
    );
    let mut rx = timeout(IO * 3, async {
        let (mut tx, mut rx) = hello(&connection, name, Request::Pair { remember }).await?;
        let mode = pake::Mode::parse(&expect(&mut rx, MODE).await?)?;
        let context = pake::binding(
            &connection,
            identity.fingerprint(),
            &fingerprint,
            remember,
            mode,
        )?;
        let permit = CLIENT_WORKERS.acquire().await?;
        let (attempt, request) = spawn_blocking(move || {
            let _permit = permit;
            pake::ClientAttempt::start(secret, mode)
        })
        .await??;
        send(&mut tx, REQUEST, &request).await?;
        let response = expect(&mut rx, RESPONSE).await?;
        let permit = CLIENT_WORKERS.acquire().await?;
        let finalization = spawn_blocking(move || {
            let _permit = permit;
            attempt.finish(&response, &context)
        })
        .await??;
        send(&mut tx, FINALIZATION, &finalization).await?;
        tx.finish()?;
        Ok::<_, anyhow::Error>(rx)
    })
    .await??;
    let reply = timeout(CONSENT + IO * 3, welcome(&mut rx, true)).await??;
    ensure!(reply.remembered == remember, "invalid pairing decision");
    Ok((connection, reply.into_welcome(fingerprint)))
}

/// Admission on a pin-verified connection only. Never retries as first pairing.
pub async fn join(
    connection: &Connection,
    name: String,
    resume: Option<String>,
) -> Result<Welcome> {
    let fingerprint = peer_id(connection)?;
    let resuming = resume.is_some();
    let message = match resume {
        Some(resume) => {
            let resume = ZeroizingToken(resume);
            ensure!(resume.valid(), "invalid continuation credential");
            Request::Continue { resume }
        }
        None => Request::Trusted {},
    };
    let mut rx = timeout(IO, async {
        let (mut tx, rx) = hello(connection, name, message).await?;
        tx.finish()?;
        Ok::<_, anyhow::Error>(rx)
    })
    .await??;
    let reply = timeout(IO, welcome(&mut rx, false)).await??;
    if resuming {
        timeout(IO, async {
            let (mut confirm, _rx) = connection.open_bi().await?;
            ensure!(confirm.id().index() == 1, "unexpected continuation stream");
            confirm.write_all(reply.resume.0.as_bytes()).await?;
            confirm.finish()?;
            Ok::<_, anyhow::Error>(())
        })
        .await??;
    } else {
        ensure!(reply.remembered, "device is not remembered");
    }
    Ok(reply.into_welcome(fingerprint))
}

// A cancelled accept must not leave a pending decision or a phantom live link.
#[cfg(feature = "local")]
struct Reservation<'a> {
    gate: &'a Gate,
    request: Option<u64>,
    connection: &'a Connection,
    committed: bool,
    recover_until: Option<Instant>,
}

#[cfg(feature = "local")]
impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut state = self.gate.state();
        if let Some(request) = self.request {
            state.attempts.remove(&request);
        }
        if !self.committed {
            state.links.retain(|_, item| {
                if !matches!(&item.transport, Transport::Live(c) if c.stable_id() == self.connection.stable_id()) {
                    return true;
                }
                if let Some(end) = self.recover_until {
                    item.transport = Transport::Lost(end);
                    return true;
                }
                false
            });
        }
    }
}

#[cfg(feature = "local")]
impl Gate {
    pub async fn accept(&self, connection: &Connection) -> Result<Admission> {
        let _slot = self.0.admissions.try_acquire()?;
        let fingerprint = peer_id(connection)?;
        let generation = self.state().generation;
        let (mut tx, mut rx, hello) = timeout(IO, async {
            let (tx, mut rx) = connection.accept_bi().await?;
            ensure!(rx.id().index() == 0, "admission must be first");
            let hello: Hello = json(&expect(&mut rx, HELLO).await?)?;
            ensure!(valid_name(&hello.name), "invalid device name");
            Ok::<_, anyhow::Error>((tx, rx, hello))
        })
        .await??;
        let mut reservation = Reservation {
            gate: self,
            request: None,
            connection,
            committed: false,
            recover_until: None,
        };
        let peer = Peer {
            fingerprint,
            name: hello.name,
        };
        let token = ZeroizingToken(secret()?);
        let name = self
            .state()
            .host
            .as_ref()
            .context("host unavailable")?
            .name
            .clone();
        let (admission, remembered) = match hello.admission {
            Request::Pair { remember } => {
                let consent = Consent {
                    request: u64::from_be_bytes(random()?),
                    peer: peer.clone(),
                    remember,
                };
                self.exchange(connection, &consent, generation, &mut tx, &mut rx)
                    .await?;
                let (deadline, approval) =
                    self.request_consent(consent.clone(), generation, connection)?;
                reservation.request = Some(consent.request);
                wait_for_consent(connection, &mut tx, deadline, approval).await?;
                tokio::select! {
                    biased;
                    _ = tx.stopped() => anyhow::bail!("visitor stopped"),
                    grant = self.activate(connection, peer, Some(consent), &token.0) => grant?,
                }
            }
            Request::Trusted {} => {
                timeout(IO, rx.read_to_end(0)).await??;
                self.activate(connection, peer, None, &token.0).await?
            }
            Request::Continue { mut resume } => {
                timeout(IO, rx.read_to_end(0)).await??;
                let mut state = self.state();
                let remembered = state.access.trusted.contains_key(&peer.fingerprint);
                let link = state
                    .links
                    .get_mut(&peer.fingerprint)
                    .context("no recovery")?;
                let Transport::Lost(end) = link.transport else {
                    anyhow::bail!("no recovery")
                };
                let current = bool::from(link.token.as_bytes().ct_eq(resume.0.as_bytes()));
                let proposed = link
                    .proposed
                    .as_ref()
                    .is_some_and(|next| bool::from(next.as_bytes().ct_eq(resume.0.as_bytes())));
                ensure!(current | proposed, "no recovery");
                reservation.recover_until = Some(end);
                link.token = Zeroizing::new(std::mem::take(&mut resume.0));
                link.proposed = Some(Zeroizing::new(token.0.clone()));
                link.transport = Transport::Live(connection.clone());
                (
                    Admission {
                        peer: link.peer.clone(),
                        link: link.id.clone(),
                        resumed: true,
                    },
                    remembered,
                )
            }
        };
        let reply = Reply {
            name,
            resume: token,
            remembered,
        };
        timeout(IO, async {
            let bytes = Zeroizing::new(serde_json::to_vec(&reply)?);
            send(&mut tx, WELCOME, &bytes).await?;
            tx.finish()?;
            Ok::<_, anyhow::Error>(())
        })
        .await??;
        if let Some(deadline) = reservation.recover_until {
            tokio::time::timeout_at(deadline.min(Instant::now() + IO), async {
                let (_tx, mut rx) = connection.accept_bi().await?;
                ensure!(rx.id().index() == 1, "unexpected continuation stream");
                let received = Zeroizing::new(rx.read_to_end(64).await?);
                ensure!(
                    bool::from(received.as_slice().ct_eq(reply.resume.0.as_bytes())),
                    "unconfirmed continuation"
                );
                Ok::<_, anyhow::Error>(())
            })
            .await??;
            let mut state = self.state();
            let link = state
                .links
                .get_mut(&admission.peer.fingerprint)
                .context("link disconnected")?;
            ensure!(
                Instant::now() < deadline
                    && link.id == admission.link
                    && matches!(&link.transport, Transport::Live(c) if c.stable_id() == connection.stable_id()),
                "link disconnected"
            );
            link.token = link.proposed.take().context("missing rotation")?;
        } else {
            ensure!(self.retained(&admission.link).await, "link disconnected");
        }
        reservation.committed = true;
        Ok(admission)
    }

    async fn exchange(
        &self,
        connection: &Connection,
        consent: &Consent,
        generation: u64,
        tx: &mut quinn::SendStream,
        rx: &mut quinn::RecvStream,
    ) -> Result<()> {
        let pin = &consent.peer.fingerprint;
        let (host, file, deadline, mut live) = {
            let mut state = self.state();
            let host = state
                .host
                .as_ref()
                .context("host unavailable")?
                .fingerprint
                .clone();
            ensure!(
                state.present && state.generation == generation,
                "host unavailable"
            );
            ensure!(&host != pin, "cannot pair with self");
            ensure!(
                !state.access.blocked.contains_key(pin),
                "device unavailable"
            );
            ensure!(
                state.links.len() < MAX_LINKS && !state.links.contains_key(pin),
                "device busy"
            );
            let challenge = state.challenge.as_mut().context("no invitation")?;
            ensure!(challenge.remaining > 0, "no invitation");
            // Reserve before replying, even if the client abandons the exchange.
            challenge.remaining -= 1;
            (
                host,
                challenge.file.clone(),
                challenge.deadline,
                challenge.live.subscribe(),
            )
        };
        let context = pake::binding(connection, pin, &host, consent.remember, file.mode)?;
        let exchange = async {
            send(tx, MODE, &[file.mode as u8]).await?;
            let request = expect(rx, REQUEST).await?;
            let permit = self.0.pairing_workers.clone().acquire_owned().await?;
            let ctx = context.clone();
            let (attempt, response) = spawn_blocking(move || {
                let _permit = permit;
                file.login(&request, &ctx)
            })
            .await??;
            send(tx, RESPONSE, &response).await?;
            let finalization = expect(rx, FINALIZATION).await?;
            rx.read_to_end(0).await?;
            let permit = self.0.pairing_workers.clone().acquire_owned().await?;
            spawn_blocking(move || {
                let _permit = permit;
                attempt.verify(&finalization, &context)
            })
            .await?
        };
        tokio::select! {
            result = tokio::time::timeout_at(deadline.min(Instant::now() + IO * 3), exchange) => result??,
            _ = live.changed() => anyhow::bail!("invitation ended"),
            _ = connection.closed() => anyhow::bail!("visitor closed"),
        }
        Ok(())
    }

    fn request_consent(
        &self,
        consent: Consent,
        generation: u64,
        connection: &Connection,
    ) -> Result<(Instant, oneshot::Receiver<()>)> {
        let mut state = self.state();
        ensure!(
            state.present && state.generation == generation && state.challenge.is_some(),
            "invitation ended"
        );
        ensure!(connection.close_reason().is_none(), "visitor closed");
        ensure!(
            state.links.len() < MAX_LINKS
                && !state.access.blocked.contains_key(&consent.peer.fingerprint)
                && !state.links.contains_key(&consent.peer.fingerprint)
                && !state.attempts.contains_key(&consent.request),
            "device busy"
        );
        state.challenge = None;
        let deadline = Instant::now() + CONSENT;
        let (approve, approval) = oneshot::channel();
        state.attempts.insert(
            consent.request,
            Attempt {
                consent,
                deadline,
                approve: Some(approve),
            },
        );
        Ok((deadline, approval))
    }

    async fn activate(
        &self,
        connection: &Connection,
        peer: Peer,
        consent: Option<Consent>,
        token: &str,
    ) -> Result<(Admission, bool)> {
        let remember = consent.as_ref().is_some_and(|c| c.remember);
        let store = &self.0.trust;
        let _writer = if remember {
            Some(store.writer.lock().await)
        } else {
            None
        };
        let prepared = if remember {
            let pins = {
                let mut access = self.state().access.clone();
                ensure!(
                    access.trusted.len() < MAX_TRUST
                        || access.trusted.contains_key(&peer.fingerprint),
                    "trust store full"
                );
                access
                    .trusted
                    .insert(peer.fingerprint.clone(), peer.clone());
                access
            };
            Some(store.prepare(pins).await?)
        } else {
            None
        };
        let id = secret()?;
        let mut state = self.state();
        ensure!(
            state.present && connection.close_reason().is_none(),
            "request closed"
        );
        let pin = peer.fingerprint.clone();
        ensure!(
            !state.access.blocked.contains_key(&pin),
            "device unavailable"
        );
        ensure!(
            state.links.len() < MAX_LINKS && !state.links.contains_key(&pin),
            "device busy"
        );
        let (peer, remembered) = if let Some(consent) = consent {
            let attempt = state
                .attempts
                .remove(&consent.request)
                .context("request closed")?;
            ensure!(
                attempt.approve.is_none() && attempt.consent == consent,
                "request closed"
            );
            if let Some(file) = prepared {
                // Serialize and fsync outside the lock; publish only after revalidating consent.
                store.commit(file)?;
                state.access.trusted.insert(pin.clone(), peer.clone());
            }
            (peer, remember)
        } else {
            (
                state
                    .access
                    .trusted
                    .get(&pin)
                    .context("device is not remembered")?
                    .clone(),
                true,
            )
        };
        state.links.insert(
            pin,
            Link {
                peer: peer.clone(),
                id: id.clone(),
                token: Zeroizing::new(token.to_owned()),
                proposed: None,
                transport: Transport::Live(connection.clone()),
            },
        );
        Ok((
            Admission {
                peer,
                link: id,
                resumed: false,
            },
            remembered,
        ))
    }
}

#[cfg(feature = "local")]
async fn wait_for_consent(
    connection: &Connection,
    tx: &mut quinn::SendStream,
    deadline: Instant,
    mut approval: oneshot::Receiver<()>,
) -> Result<()> {
    let waiting = async {
        loop {
            tokio::select! {
                result = &mut approval => return Ok(result?),
                _ = tx.stopped() => anyhow::bail!("visitor stopped"),
                // Stay live beyond QUIC's idle timeout without treating a wait as approval.
                _ = tokio::time::sleep(IO) => timeout(IO, send(tx, WAIT, &[])).await??,
            }
        }
    };
    tokio::select! {
        result = tokio::time::timeout_at(deadline, waiting) => result?,
        _ = connection.closed() => Err(anyhow!("visitor closed")),
    }
}
