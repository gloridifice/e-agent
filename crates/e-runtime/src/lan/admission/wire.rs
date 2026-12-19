use super::*;
use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

const VERSION: u8 = 4;
const FRAME: usize = 2048;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hello {
    version: u8,
    name: String,
    password: Option<String>,
    remember: bool,
    resume: Option<String>,
}

impl Drop for Hello {
    fn drop(&mut self) {
        self.password.zeroize();
        self.resume.zeroize();
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Reply {
    version: u8,
    name: String,
    resume: String,
    remembered: bool,
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.resume.zeroize();
    }
}

async fn send(stream: &mut quinn::SendStream, message: &impl Serialize) -> Result<()> {
    let bytes = Zeroizing::new(serde_json::to_vec(message)?);
    ensure!(bytes.len() <= FRAME, "admission frame too large");
    stream.write_all(&bytes).await?;
    stream.finish()?;
    Ok(())
}

async fn receive<T: serde::de::DeserializeOwned>(stream: &mut quinn::RecvStream) -> Result<T> {
    let bytes = Zeroizing::new(stream.read_to_end(FRAME).await?);
    serde_json::from_slice(&bytes).map_err(|_| anyhow!("invalid admission frame"))
}

pub async fn join(
    connection: &Connection,
    name: String,
    password: Option<String>,
    remember: bool,
    resume: Option<String>,
) -> Result<Welcome> {
    let hello = Hello {
        version: VERSION,
        name,
        password,
        remember,
        resume,
    };
    ensure!(
        valid_name(&hello.name)
            && hello.password.as_ref().is_none_or(|p| p.len() <= 128)
            && hello
                .resume
                .as_ref()
                .is_none_or(|s| s.len() == 64 && hello.password.is_none()),
        "invalid admission request"
    );
    let fingerprint = peer_id(connection)?;
    let mut rx = timeout(IO, async {
        let (mut tx, rx) = connection.open_bi().await?;
        ensure!(tx.id().index() == 0, "admission must be first");
        send(&mut tx, &hello).await?;
        Ok::<_, anyhow::Error>(rx)
    })
    .await??;
    let resuming = hello.resume.is_some();
    drop(hello);
    let mut reply: Reply = timeout(CONSENT + IO * 3, receive(&mut rx)).await??;
    ensure!(
        reply.version == VERSION
            && valid_name(&reply.name)
            && reply.resume.len() == 64
            && reply.resume.bytes().all(|b| b.is_ascii_hexdigit()),
        "invalid admission reply"
    );
    if resuming {
        timeout(IO, async {
            let (mut confirm, _rx) = connection.open_bi().await?;
            ensure!(confirm.id().index() == 1, "unexpected continuation stream");
            confirm.write_all(reply.resume.as_bytes()).await?;
            confirm.finish()?;
            Ok::<_, anyhow::Error>(())
        })
        .await??;
    }
    Ok(Welcome {
        peer: Peer {
            fingerprint,
            name: std::mem::take(&mut reply.name),
        },
        resume: std::mem::take(&mut reply.resume),
        remembered: reply.remembered,
    })
}

// A cancelled accept must not leave a pending decision or a phantom live link.
struct Reservation<'a> {
    gate: &'a Gate,
    request: u64,
    connection: &'a Connection,
    committed: bool,
    recover_until: Option<Instant>,
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        let mut state = self.gate.state();
        state.attempts.remove(&self.request);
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

impl Gate {
    pub async fn accept(&self, connection: &Connection) -> Result<Admission> {
        let _slot = self.0.admissions.try_acquire()?;
        let fingerprint = peer_id(connection)?;
        let generation = self.state().generation;
        let (mut tx, mut hello) = timeout(IO, async {
            let (tx, mut rx) = connection.accept_bi().await?;
            ensure!(rx.id().index() == 0, "admission must be first");
            let hello: Hello = receive(&mut rx).await?;
            ensure!(
                hello.version == VERSION && valid_name(&hello.name),
                "invalid admission request"
            );
            Ok::<_, anyhow::Error>((tx, hello))
        })
        .await??;
        let request = u64::from_be_bytes(random()?);
        let mut reservation = Reservation {
            gate: self,
            request,
            connection,
            committed: false,
            recover_until: None,
        };
        let peer = Peer {
            fingerprint,
            name: std::mem::take(&mut hello.name),
        };
        let resume = hello.resume.take().map(Zeroizing::new);
        if resume.is_none() {
            let password = hello.password.take().map(Zeroizing::new);
            let consent = Consent {
                request,
                peer: peer.clone(),
                remember: hello.remember,
            };
            let approval = self.authorize(consent, generation, password);
            tokio::pin!(approval);
            loop {
                tokio::select! {
                    result = &mut approval => { result?; break; }
                    _ = connection.closed() => anyhow::bail!("visitor closed"),
                    _ = tx.stopped() => anyhow::bail!("visitor stopped"),
                    // JSON whitespace keeps Quinn's 30s idle timeout from cutting consent short.
                    _ = tokio::time::sleep(IO) => timeout(IO, tx.write_all(b" ")).await??,
                }
            }
        } else {
            ensure!(hello.password.is_none(), "ambiguous admission");
        }
        ensure!(connection.close_reason().is_none(), "visitor closed");
        let token = secret()?;
        let id = secret()?;
        let (admission, reply) = {
            let mut state = self.state();
            let name = state
                .host
                .as_ref()
                .context("host unavailable")?
                .name
                .clone();
            ensure!(valid_name(&name), "invalid host name");
            let pin = peer.fingerprint.clone();
            let remembered = state.trusted.contains_key(&pin);
            let admission = if let Some(resume) = resume {
                let link = state.links.get_mut(&pin).context("no recovery")?;
                let Transport::Lost(end) = link.transport else {
                    anyhow::bail!("no recovery")
                };
                let current = bool::from(link.token.as_bytes().ct_eq(resume.as_bytes()));
                let proposed = link
                    .proposed
                    .as_ref()
                    .is_some_and(|next| bool::from(next.as_bytes().ct_eq(resume.as_bytes())));
                ensure!(current | proposed, "no recovery");
                // Until confirmed, loss can strand either side of the rotation. Neither
                // candidate grants workspace access without finishing a new handshake.
                reservation.recover_until = Some(end);
                link.token = resume;
                link.proposed = Some(Zeroizing::new(token.clone()));
                link.transport = Transport::Live(connection.clone());
                Admission {
                    peer: link.peer.clone(),
                    link: link.id.clone(),
                    resumed: true,
                }
            } else {
                ensure!(
                    state.present
                        && state.attempts.remove(&request).is_some()
                        && !state.links.contains_key(&pin),
                    "request closed"
                );
                let peer = state.trusted.get(&pin).cloned().unwrap_or(peer);
                state.links.insert(
                    pin,
                    Link {
                        peer: peer.clone(),
                        id: id.clone(),
                        token: Zeroizing::new(token.clone()),
                        proposed: None,
                        transport: Transport::Live(connection.clone()),
                    },
                );
                Admission {
                    peer,
                    link: id,
                    resumed: false,
                }
            };
            (
                admission,
                Reply {
                    version: VERSION,
                    name,
                    resume: token,
                    remembered,
                },
            )
        };
        timeout(IO, send(&mut tx, &reply)).await??;
        if let Some(deadline) = reservation.recover_until {
            tokio::time::timeout_at(deadline.min(Instant::now() + IO), async {
                let (_tx, mut rx) = connection.accept_bi().await?;
                ensure!(rx.id().index() == 1, "unexpected continuation stream");
                let received = Zeroizing::new(rx.read_to_end(64).await?);
                ensure!(
                    bool::from(received.as_slice().ct_eq(reply.resume.as_bytes())),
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

    async fn authorize(
        &self,
        consent: Consent,
        generation: u64,
        password: Option<Zeroizing<String>>,
    ) -> Result<()> {
        let request = consent.request;
        let (approve, approval) = oneshot::channel();
        let (mut challenge, password, permit) = {
            let mut state = self.state();
            let pin = &consent.peer.fingerprint;
            ensure!(
                state.present && state.generation == generation,
                "host unavailable"
            );
            ensure!(
                state.links.len() + state.attempts.len() < MAX_LINKS
                    && !state.links.contains_key(pin)
                    && !state
                        .attempts
                        .values()
                        .any(|a| &a.consent.peer.fingerprint == pin)
                    && !state.attempts.contains_key(&request),
                "device busy"
            );
            let known = state.trusted.contains_key(pin);
            state.attempts.insert(
                request,
                Attempt {
                    consent,
                    approve: Some(approve),
                    deadline: None,
                },
            );
            if known {
                return Ok(());
            }
            let password = password.context("password required")?;
            let permit = self.0.hashing.clone().try_acquire_owned()?;
            (
                state.challenge.take().context("no challenge")?,
                password,
                permit,
            )
        };
        // A visitor dropping the socket mid-hash still spends exactly one guess.
        let gate = self.clone();
        timeout(
            IO,
            spawn_blocking(move || {
                let _permit = permit;
                if !challenge.verify(&password)? {
                    let mut state = gate.state();
                    if state.generation == generation && challenge.is_active() {
                        state.challenge = Some(challenge);
                    }
                    anyhow::bail!("invalid password");
                }
                Ok::<_, anyhow::Error>(())
            }),
        )
        .await???;
        let deadline = Instant::now() + CONSENT;
        {
            let mut state = self.state();
            ensure!(state.generation == generation, "challenge replaced");
            state
                .attempts
                .get_mut(&request)
                .context("request closed")?
                .deadline = Some(deadline);
        }
        tokio::time::timeout_at(deadline, approval).await??;
        Ok(())
    }
}
