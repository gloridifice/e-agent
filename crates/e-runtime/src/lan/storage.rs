use std::{
    fs::File,
    io::{self, Read, Write},
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    path::Path,
};

use anyhow::{ensure, Result};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};
use zeroize::{Zeroize, Zeroizing};

use super::Identity;

const FILE_NAME: &str = "lan-identity-v1.dpapi";

pub(super) fn load_or_create(root: &Path) -> Result<Identity> {
    let path = root.join(FILE_NAME);
    let mut options = File::options();
    options
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    match options.open(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        result => return load(result?),
    }
    let der = Identity::generate()?;
    let identity = Identity::from_der(der.as_ref())?;
    let encrypted = dpapi(der.as_ref(), Operation::Protect)?;
    let mut temp = tempfile::NamedTempFile::new_in(root)?;
    temp.write_all(&encrypted)?;
    temp.as_file().sync_all()?;
    match temp.persist_noclobber(&path) {
        Ok(_) => Ok(identity),
        Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => load(options.open(&path)?),
        Err(e) => Err(e.error.into()),
    }
}

fn load(file: File) -> Result<Identity> {
    let metadata = file.metadata()?;
    ensure!(
        metadata.is_file() && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "invalid LAN key file"
    );
    let mut blob = Vec::new();
    file.take(65537).read_to_end(&mut blob)?;
    ensure!((1..=65536).contains(&blob.len()), "invalid LAN key size");
    Identity::from_der(&dpapi(&blob, Operation::Unprotect)?)
}

enum Operation {
    Protect,
    Unprotect,
}

#[allow(unsafe_code)]
fn dpapi(data: &[u8], operation: Operation) -> Result<Zeroizing<Vec<u8>>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
        },
    };
    fn input(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: bytes.len().try_into()?,
            pbData: bytes.as_ptr().cast_mut(),
        })
    }
    let data = input(data)?;
    let entropy = input(b"e-remote/1 ML-DSA-65 identity")?;
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI only reads the live input slices. Successful outputs are
    // LocalAlloc buffers owned by this call; clear plaintext before LocalFree.
    unsafe {
        let ok = match operation {
            Operation::Protect => CryptProtectData(
                &data,
                null(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            ),
            Operation::Unprotect => CryptUnprotectData(
                &data,
                null_mut(),
                &entropy,
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            ),
        };
        if ok == 0 {
            return Err(io::Error::last_os_error().into());
        }
        ensure!(!out.pbData.is_null(), "empty DPAPI output");
        let buffer = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let result = Zeroizing::new(buffer.to_vec());
        buffer.zeroize();
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}
