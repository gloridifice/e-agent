use super::{HostCatalog, Registry, WorkspaceId, DENIED};
use crate::storage::{self, root};
use anyhow::{ensure, Result};
use std::{
    fs,
    path::{Component, Path, PathBuf},
};

pub(super) fn local(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::Prefix;
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
            return false;
        };
        let drive = [letter as u16, b':' as u16, b'\\' as u16, 0];
        // SAFETY: drive is a terminated UTF-16 volume root. Only removable, fixed and RAM disks.
        matches!(unsafe { GetDriveTypeW(drive.as_ptr()) }, 2 | 3 | 6)
    }
    #[cfg(not(windows))]
    {
        path.is_absolute() && !path.to_string_lossy().starts_with("//")
    }
}

pub(super) fn ordinary(path: &Path) -> Result<PathBuf> {
    ensure!(
        path.is_absolute()
            && local(path)
            && path.file_name().is_some()
            && path
                .to_str()
                .is_some_and(|s| s.len() <= 8192 && !s.chars().any(char::is_control))
            && !path.components().any(|c| matches!(c, Component::ParentDir)),
        DENIED
    );
    for dir in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
        root::check(dir, true)?;
    }
    let canonical = path.canonicalize()?;
    ensure!(local(&canonical), DENIED);
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use std::os::fd::AsRawFd;
        let dir = fs::File::open(&canonical)?;
        let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
        // SAFETY: the directory stays open and fstatfs initializes info on success.
        let info = unsafe {
            ensure!(
                libc::fstatfs(dir.as_raw_fd(), info.as_mut_ptr()) == 0,
                DENIED
            );
            info.assume_init()
        };
        #[cfg(target_os = "macos")]
        ensure!(info.f_flags & libc::MNT_LOCAL as u32 != 0, DENIED);
        // Linux has no MNT_LOCAL. Unknown, stacked and FUSE mounts can hide remote storage.
        #[cfg(target_os = "linux")]
        ensure!(
            matches!(
                info.f_type,
                libc::EXT4_SUPER_MAGIC
                    | libc::BTRFS_SUPER_MAGIC
                    | libc::F2FS_SUPER_MAGIC
                    | libc::TMPFS_MAGIC
                    | libc::MSDOS_SUPER_MAGIC
                    | 0x58465342 // XFS
                    | 0x2fc12fc1 // ZFS
                    | 0x2011bab0 // exFAT
            ),
            DENIED
        );
    }
    Ok(canonical)
}

fn safe(name: &str) -> bool {
    #[cfg(windows)]
    {
        let base = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        if matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|s| s.chars().count() == 1 && "0123456789¹²³".contains(s))
        {
            return false;
        }
    }
    !name.is_empty()
        && !name.ends_with(['.', ' '])
        && !name.contains([':', '/', '\\', '"'])
        && !name.chars().any(char::is_control)
}

impl Registry {
    fn complete(&self, id: &WorkspaceId, query: &str) -> Result<Vec<String>> {
        let root = self.resolve(id)?;
        let canonical = root.canonicalize()?;
        let mut blocked = self.private.clone();
        let mut stmt = self
            .db
            .prepare("SELECT canonical FROM workspaces WHERE shared=0")?;
        for row in stmt.query_map([], |row| row.get::<_, String>(0))? {
            blocked.push(PathBuf::from(row?));
        }
        let allowed = |path: &Path| {
            path.starts_with(&canonical) && !blocked.iter().any(|p| path.starts_with(p))
        };
        let mut parts = query.split('/').peekable();
        let mut dir = root.clone();
        let mut prefix = String::new();
        #[cfg(windows)]
        let mut guards = Vec::new();
        #[cfg(windows)]
        for ancestor in root
            .ancestors()
            .filter(|p| p.file_name().is_some())
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
        {
            guards.push(storage::directory_handle(ancestor)?);
            root::check(ancestor, true)?;
        }
        ensure!(self.resolve(id)? == root, DENIED);
        let mut fragment = String::new();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                fragment = part.to_lowercase();
                break;
            }
            ensure!(safe(part), DENIED);
            dir.push(part);
            root::check(&dir, true)?;
            #[cfg(windows)]
            {
                guards.push(storage::directory_handle(&dir)?);
                root::check(&dir, true)?;
            }
            ensure!(allowed(&dir.canonicalize()?), DENIED);
            prefix.push_str(part);
            prefix.push('/');
        }
        let identity = storage::directory_identity(&dir)?;
        let mut results = Vec::new();
        for entry in fs::read_dir(&dir)?.take(4096) {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !safe(&name) || !name.to_lowercase().contains(&fragment) {
                continue;
            }
            let is_dir = entry.file_type()?.is_dir();
            if root::check(&entry.path(), is_dir).is_err()
                || (is_dir && !entry.path().canonicalize().is_ok_and(|p| allowed(&p)))
            {
                continue;
            }
            results.push((!is_dir, name));
        }
        ensure!(
            self.resolve(id)? == root
                && storage::directory_identity(&dir)? == identity
                && allowed(&ordinary(&dir)?),
            DENIED
        );
        results.sort_unstable();
        Ok(results
            .into_iter()
            .take(100)
            .map(|(file, name)| format!("{prefix}{name}{}", if file { "" } else { "/" }))
            .collect())
    }
}

impl HostCatalog {
    /// One relative @ fragment, without the leading @. Directories end with '/'.
    pub async fn complete(&self, id: &WorkspaceId, query: &str) -> Result<Vec<String>> {
        ensure!(
            query.len() <= 1024
                && !query.contains([':', '"'])
                && !query.chars().any(char::is_control),
            DENIED
        );
        let query = query.replace('\\', "/");
        ensure!(
            !query.starts_with('/')
                && query.split('/').count() <= 32
                && !query.split('/').any(|p| matches!(p, "." | "..")),
            DENIED
        );
        let id = id.clone();
        self.registry(move |registry| registry.complete(&id, &query))
            .await
    }
}
