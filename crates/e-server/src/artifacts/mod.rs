//! Conversation-owned immutable text files. Native visibility is not implied.
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::storage::{
    error::{Error, Result},
    root,
};

pub use crate::storage::model::ArtifactId;

pub const MAX_PASTE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_PART_BYTES: usize = 256 * 1024;
pub const MAX_INDEX_BYTES: usize = 512 * 1024;
pub(crate) const MAX_CONVERSATION_BYTES: i64 = 256 * 1024 * 1024;
pub(crate) const MAX_TOTAL_BYTES: i64 = 2 * 1024 * 1024 * 1024;
pub(crate) const MAX_FILES: usize = 1024;
pub(crate) const MAX_TOTAL_FILES: usize = 16_384;
const MAX_DIRECTORY_ENTRIES: usize = MAX_FILES + 130;
const STAGE_PREFIX: &str = ".stage-";

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[repr(i64)]
pub enum ArtifactKind {
    Paste = 0,
    HistoryPart = 1,
    HistoryIndex = 2,
}

impl ArtifactKind {
    pub(crate) fn decode(value: i64) -> Result<Self> {
        match value {
            0 => Ok(Self::Paste),
            1 => Ok(Self::HistoryPart),
            2 => Ok(Self::HistoryIndex),
            _ => Err(Error::Invalid("invalid persisted artifact kind")),
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Paste | Self::HistoryPart => "txt",
            Self::HistoryIndex => "json",
        }
    }

    fn max_bytes(self) -> usize {
        match self {
            Self::Paste => MAX_PASTE_BYTES,
            Self::HistoryPart => MAX_PART_BYTES,
            Self::HistoryIndex => MAX_INDEX_BYTES,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Artifact {
    pub id: ArtifactId,
    pub kind: ArtifactKind,
    pub path: PathBuf,
    pub bytes: usize,
    pub sha256: [u8; 32],
}

impl Artifact {
    pub(crate) fn new(
        dir: &Path,
        id: ArtifactId,
        kind: ArtifactKind,
        bytes: usize,
        sha256: [u8; 32],
    ) -> Result<Self> {
        if bytes == 0 || bytes > kind.max_bytes() {
            return Err(Error::Limit("empty or oversized text artifact"));
        }
        let path = dir.join(format!("{}.{}", id.as_str(), kind.extension()));
        Ok(Self {
            id,
            kind,
            path,
            bytes,
            sha256,
        })
    }
}

/// Plain-text path token, not shell syntax or native attachment syntax. Callers
/// must obtain a verified artifact and separately qualify native read access.
pub fn quoted_path(path: &Path) -> Result<String> {
    if !path.is_absolute() {
        return Err(Error::Invalid("artifact path is not absolute"));
    }
    let text = path
        .to_str()
        .ok_or(Error::Invalid("artifact path is not UTF-8"))?;
    #[cfg(windows)]
    let text = text.replace('\\', "/");
    Ok(serde_json::to_string(&text)?)
}

pub(crate) fn describe(
    dir: &Path,
    id: ArtifactId,
    kind: ArtifactKind,
    text: &str,
) -> Result<Artifact> {
    Artifact::new(
        dir,
        id,
        kind,
        text.len(),
        Sha256::digest(text.as_bytes()).into(),
    )
}

/// Publish without clobbering. A matching file left by a previous attempt can be adopted;
/// a changed file (or any special file) is never mistaken for the original.
pub(crate) fn publish(artifact: &Artifact, text: &str) -> Result<()> {
    let path = &artifact.path;
    let dir = path
        .parent()
        .ok_or(Error::Invalid("missing artifact directory"))?;
    root::ensure_directory(dir)?;
    if !root::check_if_exists(path, false)? {
        let mut temp = tempfile::Builder::new()
            .prefix(STAGE_PREFIX)
            .tempfile_in(dir)?;
        temp.write_all(text.as_bytes())?;
        temp.as_file().sync_all()?;
        move_no_clobber(temp, path)?;
    } else {
        verify(artifact)?;
    }
    root::sync_parent(path)
}

#[cfg(not(windows))]
fn move_no_clobber(temp: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    temp.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(())
}

#[cfg(windows)]
fn move_no_clobber(temp: tempfile::NamedTempFile, path: &Path) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH};
    let temp = temp.into_temp_path();
    let from: Vec<_> = temp.as_os_str().encode_wide().chain([0]).collect();
    let to: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
    // SAFETY: both paths point to live NUL-terminated UTF-16 buffers.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } == 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

fn open_verified_size(artifact: &Artifact) -> Result<File> {
    let path = &artifact.path;
    let dir = path
        .parent()
        .ok_or(Error::Invalid("missing artifact directory"))?;
    if !root::check_if_exists(dir, true)? || !root::check_if_exists(path, false)? {
        return Err(Error::Integrity(path.clone()));
    }
    let file = File::open(path)?;
    if file.metadata()?.len() != artifact.bytes as u64 {
        return Err(Error::Integrity(path.clone()));
    }
    Ok(file)
}

pub(crate) fn verify(artifact: &Artifact) -> Result<()> {
    let mut input = open_verified_size(artifact)?.take(artifact.bytes as u64 + 1);
    let mut buf = [0; 8192];
    let mut digest = Sha256::new();
    let mut read = 0;
    loop {
        let count = input.read(&mut buf)?;
        if count == 0 {
            break;
        }
        read += count;
        digest.update(&buf[..count]);
    }
    if read != artifact.bytes || digest.finalize()[..] != artifact.sha256 {
        return Err(Error::Integrity(artifact.path.clone()));
    }
    Ok(())
}

pub(crate) fn read(artifact: &Artifact) -> Result<String> {
    let mut bytes = Vec::with_capacity(artifact.bytes);
    open_verified_size(artifact)?
        .take(artifact.bytes as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() != artifact.bytes || Sha256::digest(&bytes)[..] != artifact.sha256 {
        return Err(Error::Integrity(artifact.path.clone()));
    }
    String::from_utf8(bytes).map_err(|_| Error::Integrity(artifact.path.clone()))
}

/// Only consider files in the flat application-owned namespace. Never follow
/// symlinks, recurse or remove unknown files even during explicit deletion.
pub(crate) fn reconcile(dir: &Path, retain: impl Fn(&ArtifactId, &str) -> bool) -> Result<()> {
    if !root::check_if_exists(dir, true)? {
        return Ok(());
    }
    let mut changed = false;
    for (offset, entry) in fs::read_dir(dir)?.enumerate() {
        if offset == MAX_DIRECTORY_ENTRIES {
            return Err(Error::Limit(
                "too many files in conversation artifact directory",
            ));
        }
        let path = entry?.path();
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .ok_or_else(|| Error::UnsafePath(path.clone()))?;
        let remove = if name.strip_prefix(STAGE_PREFIX).is_some_and(|suffix| {
            suffix.len() == 6 && suffix.bytes().all(|b| b.is_ascii_alphanumeric())
        }) {
            true
        } else if let Some((id, ext @ ("txt" | "json"))) = name.split_once('.') {
            !retain(
                &ArtifactId::parse(id).map_err(|_| Error::UnsafePath(path.clone()))?,
                ext,
            )
        } else {
            return Err(Error::UnsafePath(path));
        };
        root::check(&path, false)?;
        if remove {
            fs::remove_file(&path)?;
            changed = true;
        }
    }
    if changed {
        root::sync_parent(&dir.join("sync"))?;
    }
    Ok(())
}
