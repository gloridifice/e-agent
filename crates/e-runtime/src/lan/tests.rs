use super::*;
use rustls::{quic::*, CertificateError, CipherSuite, Error, NamedGroup, PeerIncompatible};

fn device() -> Identity {
    Identity::from_der(Identity::generate().unwrap().as_ref()).unwrap()
}

#[tokio::test]
async fn loopback_proves_both_keys_and_rejects_changed_pin() -> Result<()> {
    let host = device();
    let guest = device();
    let listener = host.listen("127.0.0.1:0".parse()?)?;
    let addr = listener.local_addr()?;
    tokio::time::timeout(Duration::from_secs(15), async {
        let accept = || async { listener.accept().await.unwrap().await };
        let (incoming, outgoing) = tokio::join!(accept(), guest.connect(addr, host.fingerprint()));
        let (incoming, outgoing) = (incoming?, outgoing?);
        assert_eq!(peer_id(&incoming)?, guest.fingerprint());
        assert_eq!(peer_id(&outgoing)?, host.fingerprint());
        let mut send = outgoing.open_uni().await?;
        send.write_all(b"after connect returned").await?;
        send.finish()?;
        assert_eq!(
            incoming.accept_uni().await?.read_to_end(64).await?,
            b"after connect returned"
        );

        let (rejected, wrong_pin) =
            tokio::join!(accept(), guest.connect(addr, guest.fingerprint()));
        assert!(rejected.is_err());
        assert!(matches!(
            wrong_pin
                .unwrap_err()
                .downcast_ref::<quinn::ConnectionError>(),
            Some(quinn::ConnectionError::TransportError(_))
        ));
        Ok::<_, anyhow::Error>(())
    })
    .await?
}

// Drive the actual TLS flights directly: Quinn doesn't expose the negotiated
// suite/group, or distinguish a bad proof from a lost connection on both ends.
fn negotiate(
    client: rustls::ClientConfig,
    server: rustls::ServerConfig,
) -> Result<ClientConnection, Error> {
    let mut client = ClientConnection::new(
        Arc::new(client),
        Version::V1,
        "e-remote.invalid".try_into().unwrap(),
        vec![],
    )?;
    let mut server = ServerConnection::new(Arc::new(server), Version::V1, vec![])?;
    let mut buf = vec![];
    client.write_hs(&mut buf);
    server.read_hs_in_space(&buf, Space::Initial)?;
    for space in [Space::Initial, Space::Handshake] {
        buf.clear();
        server.write_hs(&mut buf);
        client.read_hs_in_space(&buf, space)?;
    }
    buf.clear();
    client.write_hs(&mut buf);
    server.read_hs_in_space(&buf, Space::Handshake)?;
    buf.clear();
    server.write_hs(&mut buf);
    client.read_hs_in_space(&buf, Space::ApplicationData)?;
    assert!(!client.is_handshaking() && !server.is_handshaking());
    Ok(client)
}

#[test]
fn full_hybrid_handshake_rejects_forged_proofs_on_either_side() -> Result<()> {
    let host = device();
    let guest = device();
    let client = guest.client_tls(host.fingerprint())?;
    let server = host.server_tls()?;
    let session = negotiate(client.clone(), server.clone())?;
    assert_eq!(
        session.negotiated_key_exchange_group().unwrap().name(),
        NamedGroup::X25519MLKEM768
    );
    assert_eq!(
        session.negotiated_cipher_suite().unwrap().suite(),
        CipherSuite::TLS13_AES_256_GCM_SHA384
    );
    assert_eq!(session.alpn_protocol(), Some(b"e-remote/10".as_slice()));
    assert_eq!(session.tls13_tickets_received(), 0);

    let forge = |identity: &Identity| Identity {
        key: Arc::new(CertifiedKey::new(
            identity.key.cert.clone(),
            device().key.key.clone(),
        )),
        fingerprint: identity.fingerprint.clone(),
    };
    let bad_signature = Error::InvalidCertificate(CertificateError::BadSignature);
    assert_eq!(
        negotiate(client.clone(), forge(&host).server_tls()?).unwrap_err(),
        bad_signature
    );
    assert_eq!(
        negotiate(
            forge(&guest).client_tls(host.fingerprint())?,
            server.clone()
        )
        .unwrap_err(),
        bad_signature
    );
    let provisional = guest.client_tls_with(Arc::new(proof::PairingHost))?;
    assert_eq!(
        negotiate(provisional, forge(&host).server_tls()?).unwrap_err(),
        bad_signature
    );
    let mut legacy = server;
    legacy.alpn_protocols = vec![b"e-remote/1".to_vec()];
    assert!(matches!(
        negotiate(client, legacy),
        Err(Error::NoApplicationProtocol)
    ));
    Ok(())
}

#[test]
fn an_anonymous_peer_cannot_finish_even_with_the_right_pin() -> Result<()> {
    #[derive(Debug)]
    struct Anonymous;
    impl rustls::client::ResolvesClientCert for Anonymous {
        fn only_raw_public_keys(&self) -> bool {
            true
        }
        fn has_certs(&self) -> bool {
            false
        }
        fn resolve(&self, _: &[&[u8]], _: &[rustls::SignatureScheme]) -> Option<Arc<CertifiedKey>> {
            None
        }
    }
    let host = device();
    let mut client = device().client_tls(host.fingerprint())?;
    client.client_auth_cert_resolver = Arc::new(Anonymous);
    assert_eq!(
        negotiate(client, host.server_tls()?).unwrap_err(),
        Error::NoCertificatesPresented
    );
    Ok(())
}

#[test]
fn rejects_a_classical_only_client_and_an_aes128_only_server() -> Result<()> {
    let host = device();
    let guest = device();
    let mut classical = provider();
    Arc::make_mut(&mut classical).kx_groups = vec![kx_group::X25519];
    let mut client = rustls::ClientConfig::builder_with_provider(classical)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(proof::Host(host.fingerprint.clone())))
        .with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(
            guest.key.clone(),
        )));
    client.alpn_protocols = vec![ALPN.to_vec()];
    assert_eq!(
        negotiate(client, host.server_tls()?).unwrap_err(),
        Error::PeerIncompatible(PeerIncompatible::NoKxGroupsInCommon)
    );

    let mut weak = provider();
    Arc::make_mut(&mut weak).cipher_suites = vec![cipher_suite::TLS13_AES_128_GCM_SHA256];
    let mut server = rustls::ServerConfig::builder_with_provider(weak)
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_client_cert_verifier(Arc::new(proof::Visitor))
        .with_cert_resolver(Arc::new(
            rustls::server::AlwaysResolvesServerRawPublicKeys::new(host.key.clone()),
        ));
    server.alpn_protocols = vec![ALPN.to_vec()];
    assert_eq!(
        negotiate(guest.client_tls(host.fingerprint())?, server).unwrap_err(),
        Error::General("AES-256-GCM required".into())
    );
    Ok(())
}

#[cfg(windows)]
#[test]
fn persisted_identity_survives_restart_but_not_corruption() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let original = Identity::load_or_create(dir.path())?;
    let reopened = Identity::load_or_create(dir.path())?;
    assert_eq!(original.fingerprint(), reopened.fingerprint());
    let path = dir.path().read_dir()?.next().unwrap()?.path();
    let mut bytes = std::fs::read(&path)?;
    *bytes.last_mut().unwrap() ^= 1;
    std::fs::write(&path, &bytes)?;
    assert!(Identity::load_or_create(dir.path()).is_err());
    assert_eq!(std::fs::read(path)?, bytes);
    Ok(())
}
