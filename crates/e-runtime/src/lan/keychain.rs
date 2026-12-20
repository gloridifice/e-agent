use super::Identity;
use anyhow::{ensure, Context, Result};
use rustix::{
    fs::{open, Mode, OFlags},
    process::geteuid,
};
use security_framework::os::macos::keychain::SecKeychain;
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};
use zeroize::Zeroizing;

const SERVICE: &str = "io.github.gloridifice.e-desktop.lan-identity-v1";
const REFERENCE: &str = "lan-identity-v1.keychain";
const SELECTION: &str = "lan-identity-v1.file";
const PRIVATE: &str = "lan-identity-v1.pk8";

#[derive(Clone, Copy)]
pub enum FileSelection {
    Create,
    Import,
}

pub(super) fn load_or_create(root: &Path) -> Result<Identity> {
    open_identity(root, None, || Ok(SecKeychain::default()?))
        .context("accessing the macOS LAN identity")
}

/// Called by the offline service CLI while it holds the endpoint lock.
pub fn select_file(root: &Path, choice: FileSelection) -> Result<String> {
    let identity = open_identity(root, Some(choice), || Ok(SecKeychain::default()?))?;
    Ok(identity.fingerprint().to_owned())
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

fn fingerprint(root: &Path, name: &str) -> Result<Option<String>> {
    let Some(file) = private_file(root, name, 64)? else {
        return Ok(None);
    };
    let mut account = String::new();
    file.take(65).read_to_string(&mut account)?;
    ensure!(
        account.len() == 64 && account.bytes().all(|c| c.is_ascii_hexdigit()),
        "invalid LAN fingerprint"
    );
    Ok(Some(account))
}

fn verify(der: &[u8], account: &str) -> Result<Identity> {
    let identity = Identity::from_der(der)?;
    ensure!(identity.fingerprint() == account, "LAN identity mismatch");
    Ok(identity)
}

fn reopen(root: &Path, account: &str) -> Result<Identity> {
    let file = private_file(root, PRIVATE, 65536)?.context("missing selected LAN key")?;
    let mut bytes = Zeroizing::new(Vec::with_capacity(65537));
    file.take(65537).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 65536, "oversized LAN key");
    verify(&bytes, account)
}

fn publish(root: &Path, name: &str, bytes: &[u8]) -> Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(bytes)?;
    temp.as_file().sync_all()?;
    temp.persist_noclobber(root.join(name))
        .map_err(|e| e.error)?;
    Ok(())
}

fn install(root: &Path, der: &[u8], account: &str) -> Result<Identity> {
    publish(root, PRIVATE, der)?;
    let result = reopen(root, account).and_then(|identity| {
        publish(root, SELECTION, account.as_bytes())?;
        Ok(identity)
    });
    if result.is_err() {
        let _ = fs::remove_file(root.join(PRIVATE));
    }
    result
}

fn open_identity(
    root: &Path,
    choice: Option<FileSelection>,
    keychain: impl FnOnce() -> Result<SecKeychain>,
) -> Result<Identity> {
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
    if let Some(account) = fingerprint(root, SELECTION)? {
        return reopen(root, &account);
    }
    ensure!(
        private_file(root, PRIVATE, 65536)?.is_none(),
        "incomplete LAN file selection"
    );
    if let Some(account) = fingerprint(root, REFERENCE)? {
        ensure!(
            !matches!(choice, Some(FileSelection::Create)),
            "existing identity requires explicit import"
        );
        let (der, _) = keychain()?.find_generic_password(SERVICE, &account)?;
        let identity = verify(der.as_ref(), &account)?;
        return match choice {
            None => Ok(identity),
            Some(_) => install(root, der.as_ref(), &account),
        };
    }
    ensure!(
        !matches!(choice, Some(FileSelection::Import)),
        "no LAN Keychain reference to import"
    );
    let der = Identity::generate()?;
    let identity = Identity::from_der(der.as_ref())?;
    let account = identity.fingerprint();
    if choice.is_some() {
        return install(root, der.as_ref(), account);
    }
    let chain = keychain()?;
    chain.add_generic_password(SERVICE, account, der.as_ref())?;
    if let Err(error) = publish(root, REFERENCE, account.as_bytes()) {
        if let Ok((_, item)) = chain.find_generic_password(SERVICE, account) {
            item.delete();
        }
        return Err(error);
    }
    Ok(identity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use security_framework::os::macos::keychain::CreateOptions;
    use std::{
        os::unix::fs::{symlink, PermissionsExt},
        thread,
    };

    fn forbidden() -> Result<SecKeychain> {
        panic!("unexpected Keychain access")
    }

    fn root() -> Result<tempfile::TempDir> {
        let dir = tempfile::tempdir()?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        Ok(dir)
    }

    #[test]
    fn concurrent_first_use_and_explicit_import_preserve_the_original() -> Result<()> {
        let dir = root()?;
        let other = root()?;
        let keys = root()?;
        let chain = CreateOptions::new()
            .password("disposable")
            .create(keys.path().join("test.keychain"))?;
        let keychain = || Ok(chain.clone());
        let reopen = || open_identity(dir.path(), None, keychain);
        let first = thread::scope(|s| {
            let visitor = s.spawn(reopen);
            let host = reopen()?;
            ensure!(host.fingerprint() == visitor.join().unwrap()?.fingerprint());
            Ok::<_, anyhow::Error>(host)
        })?;
        let second = open_identity(other.path(), None, keychain)?;
        assert_ne!(first.fingerprint(), second.fingerprint());
        let path = dir.path().join(REFERENCE);
        assert_eq!(fs::read_to_string(&path)?, first.fingerprint());
        assert_eq!(dir.path().read_dir()?.count(), 1);
        assert!(open_identity(dir.path(), Some(FileSelection::Create), forbidden).is_err());
        let import = Some(FileSelection::Import);
        assert!(open_identity(dir.path(), import, || anyhow::bail!("denied")).is_err());
        assert_eq!(reopen()?.fingerprint(), first.fingerprint());
        assert_eq!(
            open_identity(dir.path(), import, keychain)?.fingerprint(),
            first.fingerprint()
        );
        assert_eq!(
            open_identity(dir.path(), None, forbidden)?.fingerprint(),
            first.fingerprint()
        );
        assert_eq!(fs::read_to_string(&path)?, first.fingerprint());
        chain.find_generic_password(SERVICE, first.fingerprint())?;
        let (_, item) = chain.find_generic_password(SERVICE, second.fingerprint())?;
        item.delete();
        let path = other.path().join(REFERENCE);
        assert!(open_identity(other.path(), None, keychain).is_err());
        assert!(open_identity(other.path(), import, keychain).is_err());
        assert_eq!(fs::read_to_string(&path)?, second.fingerprint());
        fs::write(&path, "broken")?;
        assert!(open_identity(other.path(), None, forbidden).is_err());
        fs::remove_file(&path)?;
        symlink(dir.path().join(REFERENCE), path)?;
        assert!(open_identity(other.path(), None, forbidden).is_err());
        Ok(())
    }

    #[test]
    fn selected_file_never_falls_back_or_rotates() -> Result<()> {
        let dir = root()?;
        let open = |choice| open_identity(dir.path(), choice, forbidden);
        assert!(open(Some(FileSelection::Import)).is_err());
        let first = open(Some(FileSelection::Create))?;
        let key = dir.path().join(PRIVATE);
        assert_eq!(fs::metadata(&key)?.mode() & 0o777, 0o600);
        assert_eq!(open(None)?.fingerprint(), first.fingerprint());
        let marker = dir.path().join(SELECTION);
        fs::write(&marker, "broken")?;
        assert!(open(None).is_err());
        fs::remove_file(&marker)?;
        assert!(open(None).is_err());
        publish(dir.path(), SELECTION, first.fingerprint().as_bytes())?;
        let link = dir.path().join("link");
        fs::hard_link(&key, &link)?;
        assert!(open(None).is_err());
        fs::remove_file(&link)?;
        fs::set_permissions(&key, fs::Permissions::from_mode(0o644))?;
        assert!(open(None).is_err());
        fs::set_permissions(&key, fs::Permissions::from_mode(0o600))?;
        fs::write(&key, vec![0; 65537])?;
        assert!(open(None).is_err());
        fs::write(&key, Identity::generate()?.as_ref())?;
        assert!(open(None).is_err());
        fs::remove_file(&key)?;
        assert!(open(Some(FileSelection::Create)).is_err());
        symlink(dir.path().join(SELECTION), &key)?;
        assert!(open(None).is_err());
        Ok(())
    }
}
