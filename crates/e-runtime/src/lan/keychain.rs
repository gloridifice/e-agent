use super::Identity;
use anyhow::{ensure, Context, Result};
use rustix::fs::{open, Mode, OFlags};
use security_framework::os::macos::keychain::SecKeychain;
use std::{
    fs::File,
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

const SERVICE: &str = "io.github.gloridifice.e-desktop.lan-identity-v1";
const REFERENCE: &str = "lan-identity-v1.keychain";

pub(super) fn load_or_create(root: &Path) -> Result<Identity> {
    open_identity(root, &SecKeychain::default()?).context("accessing the macOS LAN identity")
}

fn open_identity(root: &Path, keychain: &SecKeychain) -> Result<Identity> {
    let path = root.join(REFERENCE);
    let reference = || {
        open(
            &path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(io::Error::from)
    };
    match reference() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        result => return load(result?, keychain),
    }

    let der = Identity::generate()?;
    let identity = Identity::from_der(der.as_ref())?;
    let account = identity.fingerprint();
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(account.as_bytes())?;
    temp.as_file().sync_all()?;
    // Each contender owns a distinct item. Only publish a reference once its key exists.
    keychain.add_generic_password(SERVICE, account, der.as_ref())?;
    match temp.persist_noclobber(path.as_path()) {
        Ok(_) => Ok(identity),
        Err(e) => {
            if let Ok((_, item)) = keychain.find_generic_password(SERVICE, account) {
                item.delete();
            }
            if e.error.kind() == io::ErrorKind::AlreadyExists {
                load(reference()?, keychain)
            } else {
                Err(e.error.into())
            }
        }
    }
}

fn load(file: File, keychain: &SecKeychain) -> Result<Identity> {
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.mode() & 0o077 == 0,
        "invalid LAN identity reference"
    );
    let mut account = String::new();
    file.take(65).read_to_string(&mut account)?;
    ensure!(
        account.len() == 64 && account.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid LAN fingerprint"
    );
    let (der, _) = keychain.find_generic_password(SERVICE, &account)?;
    let identity = Identity::from_der(der.as_ref())?;
    ensure!(identity.fingerprint() == account, "LAN identity mismatch");
    Ok(identity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use security_framework::os::macos::keychain::CreateOptions;
    use std::{fs, os::unix::fs::symlink, thread};

    #[test]
    fn concurrent_first_use_persists_only_a_verified_public_reference() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let other = tempfile::tempdir()?;
        let keys = tempfile::tempdir()?;
        let keychain = CreateOptions::new()
            .password("disposable")
            .create(keys.path().join("test.keychain"))?;
        let reopen = || open_identity(dir.path(), &keychain);
        let first = thread::scope(|s| {
            let visitor = s.spawn(reopen);
            let host = reopen()?;
            ensure!(host.fingerprint() == visitor.join().unwrap()?.fingerprint());
            Ok::<_, anyhow::Error>(host)
        })?;
        let second = open_identity(other.path(), &keychain)?;
        assert_ne!(first.fingerprint(), second.fingerprint());
        assert_eq!(first.fingerprint(), reopen()?.fingerprint());
        let path = dir.path().join(REFERENCE);
        assert_eq!(fs::read_to_string(&path)?, first.fingerprint());
        assert_eq!(dir.path().read_dir()?.count(), 1);
        let (_, item) = keychain.find_generic_password(SERVICE, first.fingerprint())?;
        item.delete();
        assert!(reopen().is_err());
        assert_eq!(fs::read_to_string(&path)?, first.fingerprint());
        fs::write(&path, "broken")?;
        assert!(reopen().is_err());
        fs::remove_file(&path)?;
        symlink(other.path().join(REFERENCE), path)?;
        assert!(reopen().is_err());
        Ok(())
    }
}
