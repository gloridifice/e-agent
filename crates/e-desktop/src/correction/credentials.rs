use super::{Error, Result};

pub(super) const ENV: &str = "DEEPSEEK_API_KEY";

pub(super) fn validate(key: &str) -> Result<&str> {
    let key = key.trim();
    if key.is_empty() || key.len() > 1024 || !key.bytes().all(|b| b.is_ascii_graphic()) {
        return Err(Error::InvalidKey);
    }
    Ok(key)
}

pub(super) async fn load() -> Result<String> {
    match native::read().await? {
        Some(blob) => String::from_utf8(blob).map_err(|_| Error::InvalidKey),
        None => std::env::var(ENV).map_err(|_| Error::MissingKey),
    }
}

pub(super) async fn save(key: &str) -> Result<()> {
    native::save(validate(key)?.as_bytes()).await
}

pub(super) use native::remove;

#[cfg(windows)]
mod native {
    use super::{Error, Result};
    use std::{io, ptr, slice};
    use windows_sys::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*};

    const TARGET: &str = "e-agent/Desktop/DeepSeek Dictation";

    fn wide(name: &str) -> Vec<u16> {
        name.encode_utf16().chain([0]).collect()
    }

    fn not_found() -> bool {
        io::Error::last_os_error().raw_os_error() == Some(ERROR_NOT_FOUND as i32)
    }

    pub(super) async fn read() -> Result<Option<Vec<u8>>> {
        read_at(TARGET)
    }

    fn read_at(name: &str) -> Result<Option<Vec<u8>>> {
        let target = wide(name);
        let mut credential = ptr::null_mut();
        // The target is NUL terminated. A successful read returns a buffer owned by CredFree.
        unsafe {
            if CredReadW(target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) == 0 {
                return if not_found() {
                    Ok(None)
                } else {
                    Err(Error::KeyStore)
                };
            }
            let item = &*credential;
            let bytes = if item.CredentialBlobSize == 0 {
                Vec::new()
            } else {
                slice::from_raw_parts(item.CredentialBlob, item.CredentialBlobSize as usize)
                    .to_vec()
            };
            CredFree(credential.cast());
            Ok(Some(bytes))
        }
    }

    pub(super) async fn save(key: &[u8]) -> Result<()> {
        save_at(TARGET, key)
    }

    fn save_at(name: &str, key: &[u8]) -> Result<()> {
        let mut target = wide(name);
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: key.len() as u32,
            CredentialBlob: key.as_ptr().cast_mut(),
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            ..Default::default()
        };
        // The buffers outlive this synchronous call; CredWrite copies their contents.
        if unsafe { CredWriteW(&credential, 0) } == 0 {
            Err(Error::KeyStore)
        } else {
            Ok(())
        }
    }

    pub(in crate::correction) async fn remove() -> Result<()> {
        remove_at(TARGET)
    }

    fn remove_at(name: &str) -> Result<()> {
        let target = wide(name);
        // The target is NUL terminated and remains valid for the duration of the call.
        if unsafe { CredDeleteW(target.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 && !not_found() {
            Err(Error::KeyStore)
        } else {
            Ok(())
        }
    }

    #[test]
    #[ignore = "writes a synthetic value to an isolated Windows credential entry"]
    fn windows_vault_synthetic_round_trip() -> anyhow::Result<()> {
        let scratch = tempfile::tempdir()?;
        let target = format!(
            "e-agent/Dictation Test/{}",
            scratch.path().file_name().unwrap().to_string_lossy()
        );
        let sample = b"synthetic-not-an-api-key";
        assert!(read_at(&target).expect("isolated vault read").is_none());
        save_at(&target, sample).expect("isolated vault write");
        let saved = read_at(&target);
        remove_at(&target).expect("isolated vault removal");
        assert!(saved.is_ok_and(|entry| entry.as_deref() == Some(sample)));
        assert!(
            read_at(&target)
                .expect("isolated vault read after removal")
                .is_none()
        );
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod native {
    use super::{Error, Result};
    use security_framework::passwords::{
        delete_generic_password, get_generic_password, set_generic_password,
    };

    const SERVICE: &str = "e-agent Desktop";
    const ACCOUNT: &str = "DeepSeek Dictation";
    const ITEM_NOT_FOUND: i32 = -25300;

    pub(super) async fn read() -> Result<Option<Vec<u8>>> {
        match get_generic_password(SERVICE, ACCOUNT) {
            Ok(key) => Ok(Some(key)),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
            Err(_) => Err(Error::KeyStore),
        }
    }

    pub(super) async fn save(key: &[u8]) -> Result<()> {
        set_generic_password(SERVICE, ACCOUNT, key).map_err(|_| Error::KeyStore)
    }

    pub(in crate::correction) async fn remove() -> Result<()> {
        match delete_generic_password(SERVICE, ACCOUNT) {
            Ok(()) => Ok(()),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(()),
            Err(_) => Err(Error::KeyStore),
        }
    }
}

#[cfg(target_os = "linux")]
mod native {
    use super::{Error, Result};
    use oo7::dbus::{Item, Service};

    const ATTRIBUTES: [(&str, &str); 2] = [
        ("application", "e-desktop"),
        ("account", "deepseek-dictation"),
    ];

    impl From<oo7::dbus::Error> for Error {
        fn from(_: oo7::dbus::Error) -> Self {
            Self::KeyStore
        }
    }

    async fn existing() -> Result<Vec<Item>> {
        let service = Service::new().await?;
        let Some(collection) = service.with_alias(Service::DEFAULT_COLLECTION).await? else {
            return Ok(Vec::new());
        };
        Ok(collection.search_items(&ATTRIBUTES).await?)
    }

    pub(super) async fn read() -> Result<Option<Vec<u8>>> {
        let items = existing().await?;
        match items.as_slice() {
            [] => Ok(None),
            [item] => {
                item.unlock(None).await?;
                Ok(Some(item.secret().await?.to_vec()))
            }
            _ => Err(Error::KeyStore),
        }
    }

    pub(super) async fn save(key: &[u8]) -> Result<()> {
        let collection = Service::new().await?.default_collection().await?;
        collection.unlock(None).await?;
        collection
            .create_item(
                "e Desktop: DeepSeek Dictation",
                &ATTRIBUTES,
                key,
                true,
                None,
            )
            .await?;
        Ok(())
    }

    pub(in crate::correction) async fn remove() -> Result<()> {
        for item in existing().await? {
            item.unlock(None).await?;
            item.delete(None).await?;
        }
        Ok(())
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod native {
    use super::{Error, Result};

    pub(super) async fn read() -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    pub(super) async fn save(_: &[u8]) -> Result<()> {
        Err(Error::KeyStore)
    }
    pub(in crate::correction) async fn remove() -> Result<()> {
        Err(Error::KeyStore)
    }
}
