use super::*;
use std::{fs::File, io::Read, path::Component};

/// Anchor a trusted host directory. Never resolve visitor-supplied paths here.
pub(super) struct Directory {
    pub path: PathBuf,
    root: File,
}

impl Directory {
    pub fn open(path: PathBuf) -> Result<Self> {
        ensure!(
            path.is_absolute() && !path.components().any(|c| c == Component::ParentDir),
            "invalid root"
        );
        let root = platform::root(&path)?;
        Ok(Self { path, root })
    }

    pub fn verify(&self) -> Result<()> {
        let current = platform::root(&self.path)?;
        ensure!(
            platform::identity(&current)? == platform::identity(&self.root)?,
            "root changed"
        );
        Ok(())
    }

    pub fn read(&self, relative: &Path, limit: u64) -> Result<Vec<u8>> {
        ensure!(relative.as_os_str().len() <= 4096, "path too long");
        let mut names = Vec::new();
        for part in relative.components() {
            let Component::Normal(name) = part else {
                bail!("invalid relative path")
            };
            let name = name.to_str().context("invalid name")?;
            ensure!(
                !name.contains([':', '\\', '*', '?', '<', '>', '"', '|'])
                    && !name.ends_with(['.', ' '])
                    && !name.chars().any(char::is_control),
                "invalid name"
            );
            names.push(name);
        }
        ensure!((1..=64).contains(&names.len()), "invalid path depth");
        self.verify()?;
        let file = platform::child(self, &names)?;
        let before = file.metadata()?;
        ensure!(
            before.is_file() && before.len() <= limit,
            "invalid resource size or type"
        );
        let mut bytes = Vec::with_capacity(before.len() as usize);
        (&file).take(limit + 1).read_to_end(&mut bytes)?;
        let after = file.metadata()?;
        ensure!(
            bytes.len() as u64 == before.len()
                && before.len() == after.len()
                && before.modified()? == after.modified()?,
            "source changed"
        );
        self.verify()?;
        let current = platform::child(self, &names)?;
        ensure!(
            platform::identity(&current)? == platform::identity(&file)?,
            "source replaced"
        );
        Ok(bytes)
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::os::{
        fd::{AsRawFd, FromRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt},
    };

    pub fn root(path: &Path) -> Result<File> {
        Ok(File::options()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(path)?)
    }

    pub fn identity(file: &File) -> Result<(u64, u64)> {
        let meta = file.metadata()?;
        Ok((meta.dev(), meta.ino()))
    }

    pub fn child(dir: &Directory, names: &[&str]) -> Result<File> {
        let mut file = dir.root.try_clone()?;
        for (i, name) in names.iter().enumerate() {
            let name = std::ffi::CString::new(*name)?;
            let mut flags = libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            if i + 1 != names.len() {
                flags |= libc::O_DIRECTORY;
            }
            // SAFETY: the parent handle and NUL-terminated component live through openat.
            let fd = unsafe { libc::openat(file.as_raw_fd(), name.as_ptr(), flags) };
            if fd < 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            // SAFETY: openat returned an owned descriptor.
            file = unsafe { File::from_raw_fd(fd) };
            ensure!(
                file.metadata()?.dev() == dir.root.metadata()?.dev(),
                "cross-device reference"
            );
        }
        ensure!(file.metadata()?.nlink() == 1, "linked file");
        Ok(file)
    }
}

#[cfg(windows)]
mod platform {
    use super::*;
    use std::{
        os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
        path::Prefix,
    };
    use windows_sys::Win32::Storage::FileSystem::*;

    fn info(file: &File) -> Result<BY_HANDLE_FILE_INFORMATION> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        // SAFETY: the handle remains live and the output points to writable storage.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        Ok(info)
    }

    pub fn identity(file: &File) -> Result<(u32, u32, u32)> {
        let data = info(file)?;
        ensure!(
            data.nFileIndexHigh != 0 || data.nFileIndexLow != 0,
            "missing identity"
        );
        Ok((
            data.dwVolumeSerialNumber,
            data.nFileIndexHigh,
            data.nFileIndexLow,
        ))
    }

    fn open(path: &Path, directory: bool, share: u32) -> Result<File> {
        let file = File::options()
            .read(true)
            .share_mode(share)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
            .open(path)?;
        let data = info(&file)?;
        ensure!(
            data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT == 0
                && (data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY != 0) == directory
                && (directory || data.nNumberOfLinks == 1),
            "invalid file type"
        );
        Ok(file)
    }

    pub fn root(path: &Path) -> Result<File> {
        ensure!(
            matches!(path.components().next(), Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_))),
            "non-local path"
        );
        open(
            path,
            true,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        )
    }

    pub fn child(dir: &Directory, names: &[&str]) -> Result<File> {
        // Pin each ancestor against rename/delete and reject reparse points on the opened handles.
        let mut path = dir.path.canonicalize()?;
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let mut pins = Vec::new();
        for ancestor in path.ancestors().collect::<Vec<_>>().into_iter().rev() {
            pins.push(open(ancestor, true, share)?);
        }
        ensure!(
            identity(pins.last().context("no root")?)? == identity(&dir.root)?,
            "root changed"
        );
        let (last, parents) = names.split_last().context("no name")?;
        for name in parents {
            path.push(name);
            pins.push(open(&path, true, share)?);
        }
        path.push(last);
        open(&path, false, FILE_SHARE_READ)
    }
}
