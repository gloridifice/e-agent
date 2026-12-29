//! Mutual device proof, not authorization. Await `Incoming` to completion (never
//! use `into_0rtt`), then apply host policy before serving any requests.

use std::{net::SocketAddr, path::Path, sync::Arc, time::Duration};

use anyhow::{ensure, Context, Result};
use quinn::crypto::rustls::QuicClientConfig;
#[cfg(feature = "local")]
use quinn::crypto::rustls::QuicServerConfig;
#[cfg(feature = "local")]
use rustls::server::NoServerSessionStorage;
use rustls::{
    client::{AlwaysResolvesClientRawPublicKeys, Resumption},
    crypto::{
        aws_lc_rs::{self as aws, cipher_suite, kx_group},
        CryptoProvider,
    },
    pki_types::CertificateDer,
    sign::CertifiedKey,
};
use sha2::{Digest, Sha256};

pub mod admission;
pub mod discovery;
#[cfg(target_os = "ios")]
mod ios;
mod proof;
#[cfg(windows)]
mod storage;
pub mod streams;
#[cfg(all(test, feature = "local"))]
mod tests;
#[cfg(any(target_os = "macos", target_os = "linux"))]
mod unix;
pub mod visit;

pub use quinn;
pub const SUPPORTED: bool = cfg!(any(windows, target_os = "macos", target_os = "linux"));

const ALPN: &[u8] = b"e-remote/13";

#[derive(Debug)]
pub struct IncompatibleAdmission;

impl std::fmt::Display for IncompatibleAdmission {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("incompatible LAN admission version; both devices need matching builds")
    }
}

impl std::error::Error for IncompatibleAdmission {}

fn provider() -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        // rustls 0.23.49 requires the RFC 9001 Initial suite in this list.
        // proof rejects its use for TLS on both sides, including a malicious host.
        cipher_suites: vec![
            cipher_suite::TLS13_AES_256_GCM_SHA384,
            cipher_suite::TLS13_AES_128_GCM_SHA256,
        ],
        kx_groups: vec![kx_group::X25519MLKEM768],
        ..aws::default_provider()
    })
}

fn transport() -> Arc<quinn::TransportConfig> {
    let mut config = quinn::TransportConfig::default();
    config
        .max_concurrent_bidi_streams((32 + streams::activity::READERS).into())
        .max_concurrent_uni_streams(8u32.into())
        .receive_window((8u32 * 1024 * 1024).into());
    Arc::new(config)
}

fn fingerprint(spki: &[u8]) -> String {
    format!("{:x}", Sha256::digest(spki))
}

#[derive(Clone)]
pub struct Identity {
    key: Arc<CertifiedKey>,
    fingerprint: String,
}

impl Identity {
    /// Blocking. Desktop requires a trusted, owner-only `private_root`.
    /// iOS uses one app-private Keychain identity regardless of the path.
    pub fn load_or_create(private_root: &Path) -> Result<Self> {
        #[cfg(windows)]
        {
            storage::load_or_create(private_root)
        }
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        {
            unix::load_or_create(private_root)
        }
        #[cfg(target_os = "ios")]
        {
            let _ = private_root;
            ios::load_or_create()
        }
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux", target_os = "ios")))]
        {
            let _ = private_root;
            anyhow::bail!("protected LAN identity storage is unavailable on this platform")
        }
    }

    #[cfg(any(
        windows,
        target_os = "macos",
        target_os = "linux",
        target_os = "ios",
        test
    ))]
    fn generate() -> Result<aws_lc_rs::pkcs8::Document> {
        use aws_lc_rs::signature::{PqdsaKeyPair, ML_DSA_65_SIGNING};
        PqdsaKeyPair::generate(&ML_DSA_65_SIGNING)
            .and_then(|pair| pair.to_pkcs8v1())
            .map_err(|_| anyhow::anyhow!("ML-DSA-65 key generation failed"))
    }

    #[cfg(any(
        windows,
        target_os = "macos",
        target_os = "linux",
        target_os = "ios",
        test
    ))]
    fn from_der(der: &[u8]) -> Result<Self> {
        use rustls::pki_types::PrivatePkcs8KeyDer;
        let signer = aws::sign::any_supported_type(&PrivatePkcs8KeyDer::from(der).into())?;
        ensure!(
            signer.choose_scheme(&[proof::SCHEME]).is_some(),
            "expected ML-DSA-65 identity"
        );
        let spki = signer
            .public_key()
            .context("missing identity public key")?
            .to_vec();
        Ok(Self {
            fingerprint: fingerprint(&spki),
            key: Arc::new(CertifiedKey::new(vec![spki.into()], signer)),
        })
    }

    /// Lowercase SHA-256 hex of the DER SubjectPublicKeyInfo.
    pub fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    fn check_address(addr: SocketAddr) -> Result<()> {
        let private = match addr.ip().to_canonical() {
            std::net::IpAddr::V4(ip) => ip.is_private() || ip.is_link_local(),
            std::net::IpAddr::V6(ip) => ip.is_unique_local() || ip.is_unicast_link_local(),
        };
        ensure!(
            private || addr.ip().to_canonical().is_loopback(),
            "expected private LAN address"
        );
        Ok(())
    }

    /// Bind only to an explicit loopback or private address selected by the host.
    /// The caller must bound pending handshakes and admission time independently.
    #[cfg(feature = "local")]
    pub fn listen(&self, addr: SocketAddr) -> Result<quinn::Endpoint> {
        ensure!(!cfg!(target_os = "ios"), "iOS LAN identity is visitor-only");
        Self::check_address(addr)?;
        let crypto = QuicServerConfig::try_from(self.server_tls()?)?;
        let mut config = quinn::ServerConfig::with_crypto(Arc::new(crypto));
        config
            .transport_config(transport())
            .migration(false)
            .max_incoming(32)
            .incoming_buffer_size_total(1024 * 1024);
        Ok(quinn::Endpoint::server(config, addr)?)
    }

    #[cfg(feature = "local")]
    fn server_tls(&self) -> Result<rustls::ServerConfig> {
        let mut tls = rustls::ServerConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(Arc::new(proof::Visitor))
            .with_cert_resolver(Arc::new(proof::HostKey(self.key.clone())));
        tls.ignore_client_order = true;
        tls.alpn_protocols = vec![ALPN.to_vec()];
        tls.max_early_data_size = 0;
        tls.send_tls13_tickets = 0;
        tls.session_storage = Arc::new(NoServerSessionStorage {});
        Ok(tls)
    }

    fn client_tls(&self, expected_pin: &str) -> Result<rustls::ClientConfig> {
        ensure!(
            expected_pin.len() == 64 && expected_pin.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid host fingerprint"
        );
        self.client_tls_with(Arc::new(proof::Host(expected_pin.to_ascii_lowercase())))
    }

    fn client_tls_with(
        &self,
        verifier: Arc<dyn rustls::client::danger::ServerCertVerifier>,
    ) -> Result<rustls::ClientConfig> {
        let mut tls = rustls::ClientConfig::builder_with_provider(provider())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(verifier)
            .with_client_cert_resolver(Arc::new(AlwaysResolvesClientRawPublicKeys::new(
                self.key.clone(),
            )));
        tls.alpn_protocols = vec![ALPN.to_vec()];
        tls.enable_early_data = false;
        tls.resumption = Resumption::disabled();
        Ok(tls)
    }

    /// Returning links require the stored key, never a discovery hint.
    pub async fn connect(&self, addr: SocketAddr, expected_pin: &str) -> Result<quinn::Connection> {
        self.dial(addr, self.client_tls(expected_pin)?).await
    }

    async fn dial(&self, addr: SocketAddr, tls: rustls::ClientConfig) -> Result<quinn::Connection> {
        Self::check_address(addr)?;
        ensure!(addr.port() != 0, "missing host port");
        let crypto = QuicClientConfig::try_from(tls)?;
        let mut config = quinn::ClientConfig::new(Arc::new(crypto));
        config.transport_config(transport());
        let bind = match (addr.is_ipv4(), addr.ip().is_loopback()) {
            (true, true) => "127.0.0.1:0",
            (true, false) => "0.0.0.0:0",
            (false, true) => "[::1]:0",
            (false, false) => "[::]:0",
        };
        let endpoint = quinn::Endpoint::client(bind.parse()?)?;
        let connecting = endpoint.connect_with(config, addr, "e-remote.invalid")?;
        match tokio::time::timeout(Duration::from_secs(10), connecting).await? {
            Err(quinn::ConnectionError::TransportError(e))
                if e.code == quinn::TransportErrorCode::crypto(120) =>
            {
                Err(IncompatibleAdmission.into())
            }
            result => Ok(result?),
        }
    }
}

/// For fully handshaken connections from this module only. The fingerprint
/// identifies the proved device key; it confers no access rights.
pub fn peer_id(connection: &quinn::Connection) -> Result<String> {
    let keys = connection
        .peer_identity()
        .and_then(|identity| identity.downcast::<Vec<CertificateDer<'static>>>().ok())
        .context("missing peer identity")?;
    let [spki] = keys.as_slice() else {
        anyhow::bail!("expected one peer public key")
    };
    Ok(fingerprint(spki))
}
