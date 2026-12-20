use super::super::discovery::valid_name;
use anyhow::{anyhow, ensure, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use opaque_ke::{
    ciphersuite::CipherSuite, generic_array::typenum::Unsigned, ClientLogin,
    ClientLoginFinishParameters, CredentialResponse, CredentialResponseLen,
};
#[cfg(feature = "local")]
use opaque_ke::{
    ClientRegistration, ClientRegistrationFinishParameters, CredentialFinalization,
    CredentialFinalizationLen, CredentialRequest, CredentialRequestLen, ServerLogin,
    ServerLoginParameters, ServerRegistration, ServerSetup,
};
#[cfg(feature = "local")]
use rand::distributions::{Distribution, Uniform};
use rand::rngs::OsRng;
use zeroize::{Zeroize, Zeroizing};

struct Suite;
impl CipherSuite for Suite {
    type OprfCs = opaque_ke::Ristretto255;
    type KeyExchange = opaque_ke::TripleDh<opaque_ke::Ristretto255, sha2::Sha512>;
    type Ksf = Argon2<'static>;
}

#[cfg(feature = "local")]
const CREDENTIAL: &[u8] = b"e-remote/5 one-time LAN invitation";

fn ksf() -> Argon2<'static> {
    Argon2::new(
        Algorithm::Argon2id,
        Version::V0x13,
        Params::new(19 * 1024, 2, 1, None).unwrap(),
    )
}

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Code = 1,
    Custom = 2,
}

impl Mode {
    pub(super) fn parse(bytes: &[u8]) -> Result<Self> {
        match bytes {
            [1] => Ok(Self::Code),
            [2] => Ok(Self::Custom),
            _ => Err(anyhow!("invalid invitation mode")),
        }
    }

    fn normalize(self, input: &mut String) {
        if matches!(self, Self::Code) && input.len() == 9 {
            let bytes = input.as_bytes();
            if bytes[4] == b' ' && bytes[..4].iter().chain(&bytes[5..]).all(u8::is_ascii_digit) {
                // Move out first so the original allocation is erased on drop.
                let grouped = Zeroizing::new(std::mem::take(input));
                input.push_str(&grouped[..4]);
                input.push_str(&grouped[5..]);
            }
        }
    }
}

#[cfg(feature = "local")]
pub(super) struct PasswordFile {
    setup: ServerSetup<Suite>,
    record: ServerRegistration<Suite>,
    pub(super) mode: Mode,
}

#[cfg(feature = "local")]
impl PasswordFile {
    pub(super) fn issue(custom: Option<Zeroizing<String>>) -> Result<(Self, Option<String>)> {
        let mut rng = OsRng;
        let (password, mode) = match custom {
            Some(password) => {
                ensure!(
                    (8..=128).contains(&password.len()) && !password.trim().is_empty(),
                    "invalid pairing password"
                );
                (password, Mode::Custom)
            }
            None => {
                let value = Uniform::new(0u32, 100_000_000).sample(&mut rng);
                (Zeroizing::new(format!("{value:08}")), Mode::Code)
            }
        };
        let setup = ServerSetup::new(&mut rng);
        let start =
            ClientRegistration::<Suite>::start(&mut rng, password.as_bytes()).map_err(failed)?;
        let registered =
            ServerRegistration::start(&setup, start.message, CREDENTIAL).map_err(failed)?;
        let mut upload = start
            .state
            .finish(
                &mut rng,
                password.as_bytes(),
                registered.message,
                ClientRegistrationFinishParameters::new(Default::default(), Some(&ksf())),
            )
            .map_err(failed)?;
        upload.export_key.zeroize();
        let record = ServerRegistration::finish(upload.message);
        Ok((
            Self {
                setup,
                record,
                mode,
            },
            matches!(mode, Mode::Code).then(|| password.to_string()),
        ))
    }

    pub(super) fn login(&self, request: &[u8], context: &[u8]) -> Result<(ServerAttempt, Vec<u8>)> {
        ensure!(
            request.len() == CredentialRequestLen::<Suite>::USIZE,
            "invalid credential request length"
        );
        let request = CredentialRequest::deserialize(request).map_err(failed)?;
        let phase = ServerLogin::start(
            &mut OsRng,
            &self.setup,
            Some(self.record.clone()),
            request,
            CREDENTIAL,
            server_parameters(context),
        )
        .map_err(failed)?;
        Ok((
            ServerAttempt(phase.state),
            phase.message.serialize().to_vec(),
        ))
    }
}

fn failed<E>(_: E) -> anyhow::Error {
    anyhow!("password authentication failed")
}

#[cfg(feature = "local")]
fn server_parameters(context: &[u8]) -> ServerLoginParameters<'_, '_> {
    ServerLoginParameters {
        context: Some(context),
        ..Default::default()
    }
}

#[cfg(feature = "local")]
pub(super) struct ServerAttempt(ServerLogin<Suite>);

#[cfg(feature = "local")]
impl ServerAttempt {
    pub(super) fn verify(self, finalization: &[u8], context: &[u8]) -> Result<()> {
        ensure!(
            finalization.len() == CredentialFinalizationLen::<Suite>::USIZE,
            "invalid credential finalization length"
        );
        let finalization = CredentialFinalization::deserialize(finalization).map_err(failed)?;
        let mut result = self
            .0
            .finish(finalization, server_parameters(context))
            .map_err(failed)?;
        result.session_key.zeroize();
        Ok(())
    }
}

pub(super) struct ClientAttempt(ClientLogin<Suite>, Zeroizing<String>);

impl ClientAttempt {
    pub(super) fn start(mut secret: Zeroizing<String>, mode: Mode) -> Result<(Self, Vec<u8>)> {
        mode.normalize(&mut secret);
        let phase = ClientLogin::start(&mut OsRng, secret.as_bytes()).map_err(failed)?;
        Ok((
            Self(phase.state, secret),
            phase.message.serialize().to_vec(),
        ))
    }

    pub(super) fn finish(self, response: &[u8], context: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            response.len() == CredentialResponseLen::<Suite>::USIZE,
            "invalid credential response length"
        );
        let mut result = self
            .0
            .finish(
                &mut OsRng,
                self.1.as_bytes(),
                CredentialResponse::deserialize(response).map_err(failed)?,
                ClientLoginFinishParameters::new(Some(context), Default::default(), Some(&ksf())),
            )
            .map_err(failed)?;
        result.session_key.zeroize();
        result.export_key.zeroize();
        Ok(result.message.serialize().to_vec())
    }
}

pub(super) fn binding(
    connection: &quinn::Connection,
    visitor: &str,
    host: &str,
    remember: bool,
    mode: Mode,
) -> Result<Vec<u8>> {
    ensure!(
        visitor.len() == 64 && host.len() == 64 && valid_name(visitor) && valid_name(host),
        "invalid pairing identities"
    );
    let mut channel = [0u8; 32];
    const DOMAIN: &[u8] = b"e-remote/5 opaque login";
    connection
        .export_keying_material(&mut channel, b"EXPORTER-e-remote-5-opaque", b"")
        .map_err(failed)?;
    Ok([
        DOMAIN,
        &channel,
        visitor.as_bytes(),
        host.as_bytes(),
        &[u8::from(remember), mode as u8],
    ]
    .concat())
}
