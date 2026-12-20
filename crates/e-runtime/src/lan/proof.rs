#[cfg(feature = "local")]
use std::sync::Arc;

use rustls::{
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{aws_lc_rs, verify_tls13_signature_with_raw_key},
    pki_types::{CertificateDer, ServerName, SubjectPublicKeyInfoDer, UnixTime},
    CertificateError, DigitallySignedStruct, Error, SignatureScheme,
};
#[cfg(feature = "local")]
use rustls::{
    server::{
        danger::{ClientCertVerified, ClientCertVerifier},
        ClientHello, ResolvesServerCert,
    },
    sign::CertifiedKey,
    DistinguishedName,
};

pub(super) const SCHEME: SignatureScheme = SignatureScheme::ML_DSA_65;

#[cfg(feature = "local")]
#[derive(Debug)]
pub(super) struct HostKey(pub(super) Arc<CertifiedKey>);

#[cfg(feature = "local")]
impl ResolvesServerCert for HostKey {
    fn only_raw_public_keys(&self) -> bool {
        true
    }

    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        hello
            .cipher_suites()
            .contains(&rustls::CipherSuite::TLS13_AES_256_GCM_SHA384)
            .then(|| self.0.clone())
    }
}

#[derive(Debug)]
pub(super) struct Host(pub(super) String);

#[derive(Debug)]
pub(super) struct PairingHost;

#[cfg(feature = "local")]
#[derive(Debug)]
pub(super) struct Visitor;

// Both verifier traits must enforce the same CertificateVerify policy.
macro_rules! raw_key_proof {
    () => {
        fn requires_raw_public_keys(&self) -> bool {
            true
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            vec![SCHEME]
        }

        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            Err(Error::General("TLS 1.3 required".into()))
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            spki: &CertificateDer<'_>,
            signature: &DigitallySignedStruct,
        ) -> Result<HandshakeSignatureValid, Error> {
            // RFC 8446 §4.4.3: 64 spaces, 34-byte context with NUL, transcript hash.
            // Only AES-256-GCM uses SHA-384 in our two-suite provider. Check the
            // locally constructed signed message before releasing client credentials.
            if message.len() != 64 + 34 + 48 {
                return Err(Error::General("AES-256-GCM required".into()));
            }
            if signature.scheme != SCHEME {
                return Err(Error::InvalidCertificate(CertificateError::BadSignature));
            }
            verify_tls13_signature_with_raw_key(
                message,
                &SubjectPublicKeyInfoDer::from(spki.as_ref()),
                signature,
                &aws_lc_rs::default_provider().signature_verification_algorithms,
            )
        }
    };
}

impl ServerCertVerifier for Host {
    raw_key_proof!();

    fn verify_server_cert(
        &self,
        spki: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if !chain.is_empty() || super::fingerprint(spki) != self.0 {
            return Err(Error::InvalidCertificate(
                CertificateError::ApplicationVerificationFailure,
            ));
        }
        Ok(ServerCertVerified::assertion())
    }
}

impl ServerCertVerifier for PairingHost {
    raw_key_proof!();

    fn verify_server_cert(
        &self,
        spki: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        if spki.is_empty() || !chain.is_empty() {
            return Err(Error::InvalidCertificate(CertificateError::BadEncoding));
        }
        Ok(ServerCertVerified::assertion())
    }
}

#[cfg(feature = "local")]
impl ClientCertVerifier for Visitor {
    raw_key_proof!();

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        spki: &CertificateDer<'_>,
        chain: &[CertificateDer<'_>],
        _: UnixTime,
    ) -> Result<ClientCertVerified, Error> {
        // Unpaired keys are eligible to prove possession, not to access data.
        if spki.is_empty() || !chain.is_empty() {
            return Err(Error::InvalidCertificate(CertificateError::BadEncoding));
        }
        Ok(ClientCertVerified::assertion())
    }
}
