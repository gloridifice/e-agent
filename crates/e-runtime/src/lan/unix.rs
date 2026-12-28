use super::Identity;
use anyhow::{ensure, Context, Result};
use rustix::{
    fs::{open, Mode, OFlags},
    process::geteuid,
};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};
use zeroize::Zeroizing;

const FINGERPRINT: &str = "lan-identity-v1.file";
const PRIVATE: &str = "lan-identity-v1.pk8";
const KEY_LIMIT: u64 = 65536;

pub(super) fn load_or_create(root: &Path) -> Result<Identity> {
    let guard = File::from(open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let meta = guard.metadata()?;
    ensure!(
        meta.uid() == geteuid().as_raw() && meta.mode() & 0o077 == 0,
        "unsafe LAN identity directory"
    );
    guard.lock()?;
    if let Some(file) = private_file(root, FINGERPRINT, 64)? {
        let mut fingerprint = String::new();
        file.take(65).read_to_string(&mut fingerprint)?;
        ensure!(
            fingerprint.len() == 64 && fingerprint.bytes().all(|c| c.is_ascii_hexdigit()),
            "invalid LAN fingerprint"
        );
        return reopen(root, &fingerprint);
    }
    ensure!(
        private_file(root, PRIVATE, KEY_LIMIT)?.is_none(),
        "incomplete LAN identity"
    );
    let der = Identity::generate()?;
    let generated = Identity::from_der(der.as_ref())?;
    publish(root, PRIVATE, der.as_ref())?;
    let result = reopen(root, generated.fingerprint()).and_then(|identity| {
        publish(root, FINGERPRINT, identity.fingerprint().as_bytes())?;
        Ok(identity)
    });
    if result.is_err() {
        let _ = fs::remove_file(root.join(PRIVATE));
    }
    result
}

fn private_file(root: &Path, name: &str, limit: u64) -> Result<Option<File>> {
    let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC;
    let file = match open(root.join(name), flags, Mode::empty()).map_err(io::Error::from) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        result => File::from(result?),
    };
    let meta = file.metadata()?;
    ensure!(
        meta.is_file()
            && meta.uid() == geteuid().as_raw()
            && meta.nlink() == 1
            && meta.mode() & 0o077 == 0
            && (1..=limit).contains(&meta.len()),
        "invalid LAN identity file"
    );
    Ok(Some(file))
}

fn reopen(root: &Path, fingerprint: &str) -> Result<Identity> {
    let file = private_file(root, PRIVATE, KEY_LIMIT)?.context("missing LAN key")?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(KEY_LIMIT as usize + 1));
    file.take(KEY_LIMIT + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= KEY_LIMIT as usize, "oversized LAN key");
    let identity = Identity::from_der(&bytes)?;
    ensure!(
        identity.fingerprint() == fingerprint,
        "LAN identity mismatch"
    );
    Ok(identity)
}

fn publish(root: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(root.join(name))
        .map_err(|e| e.error)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        os::unix::fs::{symlink, PermissionsExt},
        thread,
    };

    fn root() -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        Ok(dir)
    }

    #[test]
    fn concurrent_first_use_ignores_legacy_reference_and_reopens() -> Result<()> {
        let dir = root()?;
        let legacy = dir.path().join("lan-identity-v1.keychain");
        fs::write(&legacy, "obsolete")?;
        let open = || Identity::load_or_create(dir.path());
        let first = thread::scope(|s| {
            let visitor = s.spawn(open);
            let host = open()?;
            ensure!(host.fingerprint() == visitor.join().unwrap()?.fingerprint());
            Ok::<_, anyhow::Error>(host)
        })?;
        assert_eq!(open()?.fingerprint(), first.fingerprint());
        assert_eq!(fs::read_to_string(legacy)?, "obsolete");
        assert_ne!(
            first.fingerprint(),
            Identity::load_or_create(root()?.path())?.fingerprint()
        );
        Ok(())
    }

    #[test]
    fn damaged_or_unsafe_files_never_rotate_identity() -> Result<()> {
        let dir = root()?;
        let open = || load_or_create(dir.path());
        let first = open()?;
        let key = dir.path().join(PRIVATE);
        assert_eq!(fs::metadata(&key)?.mode() & 0o777, 0o600);
        let marker = dir.path().join(FINGERPRINT);
        fs::write(&marker, "broken")?;
        assert!(open().is_err());
        fs::remove_file(&marker)?;
        assert!(open().is_err());
        publish(dir.path(), FINGERPRINT, first.fingerprint().as_bytes())?;
        let link = dir.path().join("link");
        fs::hard_link(&key, &link)?;
        assert!(open().is_err());
        fs::remove_file(&link)?;
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644))?;
        assert!(open().is_err());
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
        fs::write(&key, vec![0; 65537])?;
        assert!(open().is_err());
        fs::write(&key, Identity::generate()?.as_ref())?;
        assert!(open().is_err());
        fs::remove_file(&key)?;
        assert!(open().is_err());
        symlink(&marker, &key)?;
        assert!(open().is_err());
        Ok(())
    }
}
