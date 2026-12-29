use super::*;
use crate::lan::Identity;

fn device() -> Result<Identity> {
    Identity::from_der(Identity::generate()?.as_ref())
}

fn frame(version: u8, phase: u8, payload: &[u8]) -> Vec<u8> {
    let [hi, lo] = (payload.len() as u16).to_be_bytes();
    [&[version, phase, hi, lo][..], payload].concat()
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
        let address = self.listener.local_addr()?;
        let (accepted, joined) = tokio::join!(self.accept(), async {
            if let Some(password) = password {
                return pair(visitor, address, "Visitor".into(), password, remember).await;
            }
            let connection = visitor.connect(address, &self.identity.fingerprint).await?;
            let welcome = join(&connection, "Visitor".into(), token).await?;
            Ok((connection, welcome))
        });
        assert_eq!(accepted.is_ok(), joined.is_ok());
        let (accepted, a) = accepted?;
        let (b, joined) = joined?;
        Ok((accepted, joined, a, b))
    }

    async fn accept(&self) -> Result<(Admission, Connection)> {
        let connection = self
            .listener
            .accept()
            .await
            .context("listener stopped")?
            .await?;
        let admission = self.gate.accept(&connection).await.inspect_err(|_| {
            connection.close(1u32.into(), b"unavailable");
        })?;
        Ok((admission, connection))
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
        let password = self.gate.issue(None).await?.1.context("missing code")?;
        assert!(password.len() == 8 && password.bytes().all(|b| b.is_ascii_digit()));
        let password = format!("{} {}", &password[..4], &password[4..]);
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
            serde_json::json!({"name":"Visitor", "admission":{"kind":"continue", "resume":token}});
        tx.write_all(&frame(5, 1, &serde_json::to_vec(&hello)?))
            .await?;
        tx.finish()?;
        let (result, lost) = tokio::join!(host.gate.accept(&server), async {
            let bytes = rx.read_to_end(2052).await?;
            assert_eq!(&bytes[..2], &[5, 7]);
            let reply: serde_json::Value = serde_json::from_slice(&bytes[4..])?;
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
    let valid = br#"{"name":"Visitor","admission":{"kind":"trusted"}}"#;
    for frame in [
        br#"{"version":4,"name":"Visitor","remember":true}"#.to_vec(),
        frame(4, 1, valid),
        frame(
            5,
            1,
            br#"{"name":"Visitor","admission":{"kind":"trusted","remember":true}}"#,
        ),
        frame(5, 1, &[b' '; 2049]),
        [frame(5, 1, valid), vec![0]].concat(),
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
    let password = || Some("  custom password  ".into());
    assert!(gate.issue(password()).await?.1.is_none());
    assert!(host
        .connect(&visitor, Some("custom password".into()), true, None)
        .await
        .is_err());
    let (connected, cancelled) =
        tokio::join!(host.connect(&visitor, password(), true, None), async {
            let consent = host.pending().await?;
            assert!(gate.status().await.challenge.is_none());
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

#[tokio::test]
async fn guesses_span_keys_and_abandoned_connections() -> Result<()> {
    let host = Host::start().await?;
    let visitor = device()?;
    assert!(host
        .connect(&visitor, Some("no invitation".into()), false, None)
        .await
        .is_err());
    let (_, code) = host.gate.issue(None).await?;
    let code = code.context("missing code")?;
    let wrong = if code == "00000000" {
        "11111111"
    } else {
        "00000000"
    };
    for _ in 0..3 {
        assert!(host
            .connect(&device()?, Some(wrong.into()), false, None)
            .await
            .is_err());
    }
    for _ in 0..2 {
        let (server, client) = host.sockets(&device()?).await?;
        let (mut tx, mut rx) = client.open_bi().await?;
        tx.write_all(&frame(
            5,
            1,
            br#"{"name":"Visitor","admission":{"kind":"pair","remember":false}}"#,
        ))
        .await?;
        let (result, seen_mode) = tokio::join!(host.gate.accept(&server), async {
            let mut mode = [0; 5];
            rx.read_exact(&mut mode).await?;
            assert_eq!(mode, [5, 2, 0, 1, 1]);
            client.close(1u32.into(), b"cancelled");
            Ok::<_, anyhow::Error>(())
        });
        seen_mode?;
        assert!(result.is_err());
    }
    assert!(host.gate.status().await.challenge.is_none());
    assert!(host
        .connect(&visitor, Some(code), false, None)
        .await
        .is_err());
    assert!(host.gate.status().await.pending.is_empty());
    assert!(host.gate.status().await.incoming.is_empty());
    Ok(())
}

#[tokio::test]
async fn only_one_concurrent_pair_can_request_consent_and_denial_burns_it() -> Result<()> {
    let host = Host::start().await?;
    let first = device()?;
    let second = device()?;
    let code = host.gate.issue(None).await?.1.context("missing code")?;
    let (a, b, denied) = tokio::join!(
        host.connect(&first, Some(code.clone()), true, None),
        host.connect(&second, Some(code.clone()), true, None),
        async {
            let consent = host.pending().await?;
            assert!(host.gate.status().await.incoming.is_empty());
            assert!(host.gate.status().await.trusted.is_empty());
            host.gate.decide(consent.request, false).await?;
            Ok::<_, anyhow::Error>(())
        },
    );
    denied?;
    assert!(a.is_err() && b.is_err());
    assert!(host.gate.status().await.pending.is_empty());
    assert!(host.connect(&first, Some(code), true, None).await.is_err());
    assert!(host.gate.status().await.trusted.is_empty());
    Ok(())
}

#[tokio::test]
async fn blocked_request_survives_restart_without_consuming_another_invitation() -> Result<()> {
    let mut host = Host::start().await?;
    let visitor = device()?;
    let code = host.gate.issue(None).await?.1.unwrap();
    let (attempt, denied) = tokio::join!(host.connect(&visitor, Some(code), true, None), async {
        let request = host.pending().await?.request;
        host.gate.block(BlockTarget::Request(request)).await?;
        assert!(host.gate.decide(request, true).await.is_err());
        Ok::<_, anyhow::Error>(())
    });
    denied?;
    assert!(attempt.is_err());
    host.restart().await?;
    let blocked = host.gate.status().await.blocked;
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].peer.fingerprint, visitor.fingerprint());
    let code = host.gate.issue(None).await?.1.unwrap();
    for _ in 0..GUESSES {
        assert!(host
            .connect(&visitor, Some(code.clone()), false, None)
            .await
            .is_err());
    }
    let other = device()?;
    let (joined, allowed) = tokio::join!(host.connect(&other, Some(code), true, None), async {
        host.gate.decide(host.pending().await?.request, true).await
    });
    allowed?;
    joined?;
    host.restart().await?;
    assert_eq!(
        host.gate.status().await.blocked[0].peer.fingerprint,
        visitor.fingerprint()
    );
    host.gate.unblock(visitor.fingerprint().into()).await?;
    host.restart().await?;
    assert!(host.gate.status().await.blocked.is_empty());
    assert!(host.connect(&visitor, None, false, None).await.is_err());
    host.pair(&visitor, false).await?;
    Ok(())
}

#[tokio::test]
async fn failed_block_write_still_denies_the_request_without_publishing_a_block() -> Result<()> {
    let host = Host::start().await?;
    let visitor = device()?;
    let code = host.gate.issue(None).await?.1.unwrap();
    std::fs::create_dir(host._root.path().join("lan-trust-v1.json"))?;
    let (attempt, denied) = tokio::join!(host.connect(&visitor, Some(code), true, None), async {
        let request = host.pending().await?.request;
        assert!(host
            .gate
            .block(BlockTarget::Request(request))
            .await
            .is_err());
        assert!(host.gate.decide(request, true).await.is_err());
        Ok::<_, anyhow::Error>(())
    });
    denied?;
    assert!(attempt.is_err());
    let status = host.gate.status().await;
    assert!(status.pending.is_empty() && status.blocked.is_empty() && status.trusted.is_empty());
    Ok(())
}

#[tokio::test]
async fn expiry_and_reissue_retire_old_pairing_without_authority() -> Result<()> {
    let host = Host::start().await?;
    let visitor = device()?;
    let gate = &host.gate;
    let old = "old custom password";
    let new = "new custom password";
    gate.issue(Some(old.into())).await?;
    gate.state().challenge.as_mut().unwrap().deadline = Instant::now();
    assert!(host
        .connect(&visitor, Some(old.into()), true, None)
        .await
        .is_err());
    gate.issue(Some(old.into())).await?;
    let (connected, reissued) = tokio::join!(
        host.connect(&visitor, Some(old.into()), true, None),
        async {
            let proposal = host.pending().await?;
            gate.issue(Some(new.into())).await?;
            assert!(gate.decide(proposal.request, true).await.is_err());
            Ok::<_, anyhow::Error>(())
        },
    );
    reissued?;
    assert!(connected.is_err());
    assert!(gate.status().await.trusted.is_empty());
    assert!(host
        .connect(&visitor, Some(old.into()), false, None)
        .await
        .is_err());
    let (connected, approved) = tokio::join!(
        host.connect(&visitor, Some(new.into()), false, None),
        async { gate.decide(host.pending().await?.request, true).await },
    );
    approved?;
    let (_, welcome, _, _) = connected?;
    assert!(!welcome.remembered);
    gate.disconnect(visitor.fingerprint()).await;
    assert!(host.connect(&visitor, None, false, None).await.is_err());
    Ok(())
}

#[tokio::test]
async fn canceled_or_timed_out_consent_cannot_remember_a_device() -> Result<()> {
    let host = Host::start().await?;
    let visitor = device()?;
    for cancel in [true, false] {
        let code = host.gate.issue(None).await?.1.context("missing code")?;
        let (admission, checked) = tokio::join!(host.accept(), async {
            let mut joining = Box::pin(pair(
                &visitor,
                host.listener.local_addr()?,
                "Visitor".into(),
                code,
                true,
            ));
            let request = tokio::select! {
                pending = host.pending() => pending?.request,
                _ = &mut joining => anyhow::bail!("pairing ended before consent"),
            };
            if cancel {
                drop(joining);
                timeout(IO, async {
                    while !host.gate.status().await.pending.is_empty() {
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                })
                .await?;
                assert!(host.gate.decide(request, true).await.is_err());
            } else {
                tokio::time::pause();
                tokio::time::advance(CONSENT + Duration::from_millis(1)).await;
                assert!(host.gate.decide(request, true).await.is_err());
                tokio::time::resume();
                assert!(timeout(IO, joining).await?.is_err());
            }
            assert!(host
                .gate
                .block(BlockTarget::Request(request))
                .await
                .is_err());
            Ok::<_, anyhow::Error>(())
        });
        checked?;
        assert!(admission.is_err());
        assert!(host.gate.status().await.incoming.is_empty());
        assert!(host.gate.status().await.trusted.is_empty());
    }
    Ok(())
}

#[tokio::test]
async fn pairing_context_binds_transport_roles_and_persistence() -> Result<()> {
    let host = Host::start().await?;
    let visitor = device()?;
    let (server, client) = host.sockets(&visitor).await?;
    let (_other_server, other_client) = host.sockets(&visitor).await?;
    let host_pin = &host.identity.fingerprint;
    let visitor_pin = visitor.fingerprint();
    let (record, _) = pake::PasswordFile::issue(Some("custom password".to_owned().into()))?;
    let context = pake::binding(&server, visitor_pin, host_pin, false, record.mode)?;
    for (connection, visitor_pin, host_pin, remember, succeeds) in [
        (&client, visitor_pin, host_pin.as_str(), false, true),
        (&other_client, visitor_pin, host_pin.as_str(), false, false),
        (&client, host_pin.as_str(), visitor_pin, false, false),
        (&client, visitor_pin, host_pin.as_str(), true, false),
    ] {
        let client_context =
            pake::binding(connection, visitor_pin, host_pin, remember, record.mode)?;
        let (attempt, request) =
            pake::ClientAttempt::start("custom password".to_owned().into(), record.mode)?;
        let (server, response) = record.login(&request, &context)?;
        let result = attempt.finish(&response, &client_context);
        assert_eq!(result.is_ok(), succeeds);
        if let Ok(finalization) = result {
            server.verify(&finalization, &context)?;
        }
    }
    Ok(())
}
