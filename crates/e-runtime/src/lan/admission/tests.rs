use super::*;
use crate::lan::Identity;

fn device() -> Result<Identity> {
    Identity::from_der(Identity::generate()?.as_ref())
}

struct Host {
    _root: tempfile::TempDir,
    identity: Peer,
    listener: quinn::Endpoint,
    gate: Gate,
}

impl Host {
    async fn start() -> Result<Self> {
        let root = tempfile::tempdir()?;
        let gate = Gate::open(root.path().into()).await?;
        let key = device()?;
        let listener = key.listen("127.0.0.1:0".parse()?)?;
        let identity = Peer {
            fingerprint: key.fingerprint().into(),
            name: "Host".into(),
        };
        gate.present(identity.clone()).await;
        Ok(Self {
            _root: root,
            identity,
            listener,
            gate,
        })
    }

    async fn restart(&mut self) -> Result<()> {
        self.gate = Gate::open(self._root.path().into()).await?;
        self.gate.present(self.identity.clone()).await;
        Ok(())
    }

    async fn sockets(&self, visitor: &Identity) -> Result<(Connection, Connection)> {
        let (a, b) = tokio::join!(
            async { self.listener.accept().await.unwrap().await },
            visitor.connect(self.listener.local_addr()?, &self.identity.fingerprint)
        );
        Ok((a?, b?))
    }

    async fn connect(
        &self,
        visitor: &Identity,
        password: Option<String>,
        remember: bool,
        token: Option<String>,
    ) -> Result<(Admission, Welcome, Connection, Connection)> {
        let (a, b) = self.sockets(visitor).await?;
        let (accepted, joined) = tokio::join!(
            self.gate.accept(&a),
            join(&b, "Visitor".into(), password, remember, token)
        );
        assert_eq!(accepted.is_ok(), joined.is_ok());
        Ok((accepted?, joined?, a, b))
    }

    async fn pending(&self) -> Result<Consent> {
        Ok(timeout(Duration::from_secs(15), async {
            loop {
                if let Some(consent) = self.gate.status().await.pending.pop() {
                    return consent;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await?)
    }

    async fn pair(
        &self,
        visitor: &Identity,
        remember: bool,
    ) -> Result<(Admission, Welcome, Connection, Connection)> {
        let password = self.gate.issue(None).await?.context("missing code")?;
        let (connected, approved) = tokio::join!(
            self.connect(visitor, Some(password), remember, None),
            async {
                let consent = self.pending().await?;
                assert_eq!(consent.peer.fingerprint, visitor.fingerprint());
                assert_eq!(consent.remember, remember);
                self.gate.decide(consent.request, true).await
            }
        );
        approved?;
        let result = connected?;
        assert_eq!(result.1.peer.fingerprint, self.identity.fingerprint);
        assert_eq!(result.1.remembered, remember);
        Ok(result)
    }
}

#[tokio::test]
async fn loss_requires_one_use_token_and_same_key_even_without_host_ui() -> Result<()> {
    let host = Host::start().await?;
    let visitor = device()?;
    let (first, welcome, old, _visitor) = host.pair(&visitor, false).await?;
    let gate = &host.gate;
    gate.absent();
    assert!(gate.status().await.trusted.is_empty());
    assert!(gate.retained(&first.link).await);
    let resume = || host.connect(&visitor, None, false, Some(welcome.resume.clone()));
    assert!(resume().await.is_err());
    old.close(0u32.into(), b"loss");
    gate.lost(&first.link, &old).await;
    assert!(host
        .connect(&device()?, None, false, Some(welcome.resume.clone()))
        .await
        .is_err());
    let (next, rotated, current, _new_visitor) = resume().await?;
    assert!(next.resumed && next.link == first.link && rotated.resume != welcome.resume);
    gate.lost(&first.link, &old).await;
    let retry = || host.connect(&visitor, None, false, Some(rotated.resume.clone()));
    assert!(retry().await.is_err());
    current.close(0u32.into(), b"loss");
    gate.lost(&next.link, &current).await;
    assert!(resume().await.is_err());
    assert!(gate.retained(&next.link).await);
    gate.disconnect(visitor.fingerprint()).await;
    assert!(!gate.retained(&next.link).await);
    assert!(retry().await.is_err());
    Ok(())
}

#[tokio::test]
async fn interrupted_welcome_never_grants_access_or_strands_the_recovering_peer() -> Result<()> {
    let host = Host::start().await?;
    let visitor = device()?;
    let (first, welcome, old, _client) = host.pair(&visitor, false).await?;
    host.gate.absent();
    host.gate.lost(&first.link, &old).await;
    let mut token = welcome.resume;
    for reply_received in [false, true] {
        let (server, client) = host.sockets(&visitor).await?;
        let (mut tx, mut rx) = client.open_bi().await?;
        let hello =
            serde_json::json!({"version":4, "name":"Visitor", "remember":false, "resume":token});
        tx.write_all(&serde_json::to_vec(&hello)?).await?;
        tx.finish()?;
        let (result, lost) = tokio::join!(host.gate.accept(&server), async {
            let reply: serde_json::Value = serde_json::from_slice(&rx.read_to_end(2048).await?)?;
            if reply_received {
                token = reply["resume"].as_str().context("missing rotation")?.into();
            }
            client.close(1u32.into(), b"lost before confirmation");
            Ok::<_, anyhow::Error>(())
        });
        lost?;
        assert!(result.is_err());
        assert!(host.gate.retained(&first.link).await);
        let (resumed, next, current, _peer) = host
            .connect(&visitor, None, false, Some(token.clone()))
            .await?;
        assert!(resumed.resumed && resumed.link == first.link);
        host.gate.lost(&first.link, &current).await;
        assert!(host
            .connect(&visitor, None, false, Some(token))
            .await
            .is_err());
        token = next.resume;
    }
    Ok(())
}

#[tokio::test]
async fn remembered_pin_survives_disconnect_but_not_revocation() -> Result<()> {
    let mut host = Host::start().await?;
    let visitor = device()?;
    let (first, _, _, client) = host.pair(&visitor, true).await?;
    host.gate.disconnect(visitor.fingerprint()).await;
    timeout(IO, client.closed()).await?;
    assert!(!host.gate.retained(&first.link).await);
    host.restart().await?;
    assert!(host.connect(&device()?, None, true, None).await.is_err());
    host.gate.absent();
    assert!(host.connect(&visitor, None, true, None).await.is_err());
    host.gate.present(host.identity.clone()).await;
    let (next, welcome, _, client) = host.connect(&visitor, None, true, None).await?;
    assert!(welcome.remembered && !next.resumed && next.link != first.link);
    host.gate.revoke(visitor.fingerprint()).await?;
    timeout(IO, client.closed()).await?;
    assert!(!host.gate.retained(&next.link).await);
    host.restart().await?;
    assert!(host.connect(&visitor, None, true, None).await.is_err());
    Ok(())
}

#[tokio::test]
async fn trusted_device_still_needs_a_bounded_versioned_admission_frame() -> Result<()> {
    let host = Host::start().await?;
    let visitor = device()?;
    host.pair(&visitor, true).await?;
    host.gate.disconnect(visitor.fingerprint()).await;
    for frame in [
        br#"{"version":1,"name":"Visitor","remember":true}"#.to_vec(),
        br#"{"version":2,"name":"Visitor","remember":true}"#.to_vec(),
        br#"{"version":3,"name":"Visitor","remember":true}"#.to_vec(),
        br#"{"version":4,"name":"Visitor","remember":true,"host":"stop"}"#.to_vec(),
        format!(
            r#"{{"version":4,"name":"Visitor","remember":true}}{}"#,
            " ".repeat(4096)
        )
        .into_bytes(),
    ] {
        let (server, client) = host.sockets(&visitor).await?;
        let (mut tx, _rx) = client.open_bi().await?;
        tx.write_all(&frame).await?;
        tx.finish()?;
        assert!(host.gate.accept(&server).await.is_err());
        assert!(host.gate.status().await.incoming.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn host_departure_cancels_consent_and_burns_the_challenge() -> Result<()> {
    let host = Host::start().await?;
    let visitor = device()?;
    let gate = &host.gate;
    let password = || Some("custom password".into());
    assert!(gate.issue(password()).await?.is_none());
    assert!(host
        .connect(&visitor, Some("bad guess".into()), true, None)
        .await
        .is_err());
    let (connected, cancelled) =
        tokio::join!(host.connect(&visitor, password(), true, None), async {
            let consent = host.pending().await?;
            assert!(!gate.status().await.challenge_active);
            gate.absent();
            gate.present(host.identity.clone()).await;
            assert!(gate.decide(consent.request, true).await.is_err());
            Ok::<_, anyhow::Error>(())
        });
    cancelled?;
    assert!(connected.is_err());
    assert!(gate.status().await.trusted.is_empty());
    assert!(host
        .connect(&visitor, password(), true, None)
        .await
        .is_err());
    Ok(())
}
