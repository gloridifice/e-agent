use std::time::{Duration, Instant};

use anyhow::{anyhow, ensure, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

/// One in-memory pairing challenge shared across all attempts, not per socket.
/// Run creation and verification on a bounded blocking worker, outside state locks.
pub struct PairingPassword {
    salt: [u8; 16],
    hash: Zeroizing<[u8; 32]>,
    expires: Instant,
    remaining: u8,
}

impl PairingPassword {
    pub const LIFETIME: Duration = Duration::from_secs(300);
    pub const ATTEMPTS: u8 = 5;

    /// The returned display code is secret. Do not log or persist it.
    pub fn generate() -> Result<(Self, Zeroizing<String>)> {
        let mut random = Zeroizing::new([0u8; 12]);
        aws_lc_rs::rand::fill(&mut *random).map_err(|_| anyhow!("code generation failed"))?;
        let alphabet = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut code = Zeroizing::new(String::with_capacity(random.len()));
        for b in random.iter() {
            code.push(alphabet[usize::from(b & 31)] as char);
        }
        Ok((Self::custom(&code)?, code))
    }

    /// Custom passwords use exact UTF-8 bytes (8 to 128 bytes).
    pub fn custom(password: &str) -> Result<Self> {
        ensure!(
            (8..=128).contains(&password.len()) && !password.trim().is_empty(),
            "invalid pairing password"
        );
        let mut salt = [0; 16];
        aws_lc_rs::rand::fill(&mut salt).map_err(|_| anyhow!("salt generation failed"))?;
        Ok(Self {
            salt,
            hash: derive(password, &salt)?,
            expires: Instant::now() + Self::LIFETIME,
            remaining: Self::ATTEMPTS,
        })
    }

    pub fn is_active(&self) -> bool {
        self.remaining != 0 && Instant::now() < self.expires
    }

    /// Every attempt consumes budget. Success consumes the entire challenge.
    pub fn verify(&mut self, candidate: &str) -> Result<bool> {
        if !self.is_active() {
            return Ok(false);
        }
        self.remaining -= 1;
        if !(8..=128).contains(&candidate.len()) {
            return Ok(false);
        }
        let digest = derive(candidate, &self.salt)?;
        if bool::from(self.hash.ct_eq(&*digest)) && Instant::now() < self.expires {
            self.remaining = 0;
            return Ok(true);
        }
        Ok(false)
    }
}

fn derive(password: &str, salt: &[u8; 16]) -> Result<Zeroizing<[u8; 32]>> {
    let mut hash = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, Params::DEFAULT)
        .hash_password_into(password.as_bytes(), salt, &mut *hash)
        .map_err(|_| anyhow!("pairing password hashing failed"))?;
    Ok(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pairing_is_single_use_expires_and_limits_guesses() -> Result<()> {
        let (mut generated, code) = PairingPassword::generate()?;
        assert!(generated.verify(&code)?);
        assert!(!generated.verify(&code)?);

        let mut custom = PairingPassword::custom("correct password")?;
        assert!(!custom.verify("wrong password")?);
        for _ in 1..PairingPassword::ATTEMPTS {
            assert!(custom.is_active());
            assert!(!custom.verify(&"x".repeat(129))?);
        }
        assert!(!custom.verify("correct password")?);

        let mut expired = PairingPassword::custom("another password")?;
        expired.expires = Instant::now();
        assert!(!expired.verify("another password")?);
        Ok(())
    }
}
