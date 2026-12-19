use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

use super::{Error, Result};

pub(super) fn resolve(override_path: Option<PathBuf>, create: bool) -> Result<PathBuf> {
    let default_root = override_path.is_none();
    let path = match override_path {
        Some(path) => path,
        None => directories::BaseDirs::new()
            .ok_or(Error::Invalid(
                "no platform local data directory; specify a state root",
            ))?
            .data_local_dir()
            .join("e-agent"),
    };
    let path = e_runtime::platform::paths::storage_path(path);
    if !path.is_absolute()
        || path.file_name().is_none()
        || !path
            .to_str()
            .is_some_and(|text| !text.contains('\0') && text.len() <= 8192)
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(Error::Invalid(
            "state root must be a non-root, absolute UTF-8 path without traversal",
        ));
    }
    #[cfg(windows)]
    if !matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
    {
        return Err(Error::Invalid("state root must use a local drive path"));
    }
    let path: PathBuf = path.components().collect();
    prepare_directory(&path, create, default_root)?;
    if create {
        for child in ["artifacts", "locks"] {
            ensure_directory(&path.join(child))?;
        }
    }
    for file in [
        "history.sqlite3",
        "history.sqlite3-wal",
        "history.sqlite3-shm",
        "history.sqlite3-journal",
    ] {
        check_if_exists(&path.join(file), false)?;
    }
    Ok(path)
}

pub(super) fn prepare_directory(path: &Path, create: bool, create_parents: bool) -> Result<()> {
    let parents: Vec<_> = path.ancestors().skip(1).collect();
    for parent in parents.into_iter().rev() {
        if create && create_parents && !check_if_exists(parent, true)? {
            private_directory(parent, true)?;
        } else {
            #[cfg(target_os = "macos")]
            if !e_runtime::platform::paths::trusted_ancestor(&fs::symlink_metadata(parent)?) {
                return Err(Error::UnsafePath(parent.to_owned()));
            }
            #[cfg(not(target_os = "macos"))]
            check(parent, true)?;
        }
    }
    private_directory(path, create)
}

pub(super) fn create_scratch(root: &Path) -> Result<PathBuf> {
    let parent = root.join("workspace");
    ensure_directory(&parent)?;
    let now = chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now());
    let prefix = format!("{}-", now.format("%Y%m%d-%H%M%S"));
    let path = tempfile::Builder::new()
        .prefix(&prefix)
        .rand_bytes(6)
        .tempdir_in(parent)?
        .keep();
    sync_parent(&path)?;
    Ok(path)
}

pub(super) fn is_scratch(root: &Path, path: &Path) -> bool {
    path.parent()
        .is_some_and(|parent| parent == root.join("workspace"))
        && path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| {
                let bytes = name.as_bytes();
                bytes.len() == 22
                    && bytes[8] == b'-'
                    && bytes[15] == b'-'
                    && bytes[..8]
                        .iter()
                        .chain(&bytes[9..15])
                        .all(u8::is_ascii_digit)
                    && bytes[16..].iter().all(u8::is_ascii_alphanumeric)
            })
}

pub(super) fn remove_empty_scratch(root: &Path, path: &Path) -> Result<()> {
    if !is_scratch(root, path) {
        return Err(Error::UnsafePath(path.to_owned()));
    }
    if !check_if_exists(&root.join("workspace"), true)? || !check_if_exists(path, true)? {
        return Ok(());
    }
    match fs::remove_dir(path) {
        Ok(()) => sync_parent(path),
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound
            ) =>
        {
            Ok(())
        }
        #[cfg(windows)]
        Err(error)
            if error.raw_os_error()
                == Some(windows_sys::Win32::Foundation::ERROR_SHARING_VIOLATION as i32) =>
        {
            Ok(())
        }
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn ensure_directory(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => sync_parent(path)?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
        Err(e) => return Err(e.into()),
    }
    check(path, true)
}

pub(crate) fn check(path: &Path, directory: bool) -> Result<()> {
    let metadata = fs::symlink_metadata(path)?;
    #[cfg(windows)]
    let reparse = {
        use std::os::windows::fs::MetadataExt;
        metadata.file_attributes()
            & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT
            != 0
    };
    #[cfg(not(windows))]
    let reparse = metadata.file_type().is_symlink();
    if reparse
        || (if directory {
            !metadata.is_dir()
        } else {
            !metadata.is_file()
        })
    {
        return Err(Error::UnsafePath(path.to_owned()));
    }
    Ok(())
}

pub(crate) fn check_if_exists(path: &Path, directory: bool) -> Result<bool> {
    match check(path, directory) {
        Ok(()) => Ok(true),
        Err(Error::Io(e)) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

pub(crate) fn sync_parent(path: &Path) -> Result<()> {
    #[cfg(unix)]
    fs::File::open(
        path.parent()
            .ok_or(Error::Invalid("missing parent directory"))?,
    )?
    .sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(unix)]
pub(super) fn private_directory(path: &Path, create: bool) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    if create {
        match fs::DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => sync_parent(path)?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
    }
    check(path, true)?;
    let metadata = fs::symlink_metadata(path)?;
    // SAFETY: geteuid does not take any pointers or alter process state.
    if metadata.mode() & 0o077 != 0 || metadata.uid() != unsafe { libc::geteuid() } {
        return Err(Error::UnsafePath(path.to_owned()));
    }
    Ok(())
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) fn private_directory(path: &Path, create: bool) -> Result<()> {
    windows::private_directory(path, create)
}

#[cfg(not(any(unix, windows)))]
pub(super) fn private_directory(_: &Path, _: bool) -> Result<()> {
    Err(Error::Invalid(
        "private history storage is unsupported on this platform",
    ))
}
