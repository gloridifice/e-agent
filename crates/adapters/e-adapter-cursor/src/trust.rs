use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use e_runtime::{shared_session::WorkspaceTrustReview, RuntimeError, RuntimeErrorKind as Kind};
use tokio::sync::oneshot;

use e_agent_acp::{RpcError, Transport};

use super::{error, spawn, Launcher, Profile};

pub(super) struct Target {
    workspace: Stamp,
    launcher: Launcher,
    files: Vec<Stamp>,
    package_directory: Option<Stamp>,
}

pub struct Retry {
    target: Target,
    executable: Option<PathBuf>,
    profile: Profile,
    start: oneshot::Sender<TrustedStart>,
}

pub(super) struct TrustedStart {
    pub transport: Transport,
    pub proof: TrustProof,
    pub profile: Profile,
}

#[derive(Clone)]
pub struct TrustProof {
    target: Arc<Target>,
    executable: Option<PathBuf>,
    _guards: Arc<[fs::File]>,
}

pub struct SelectedWorkspace(Stamp);

impl SelectedWorkspace {
    pub fn capture(path: &Path) -> Option<Self> {
        Stamp::read(path, false).ok().map(|(stamp, _)| Self(stamp))
    }

    pub fn matches(&self, path: &Path) -> bool {
        self.0.pin(path).is_ok()
    }
}

struct Stamp {
    path: PathBuf,
    file: bool,
    identity: Identity,
}

impl Target {
    pub(super) fn capture(cwd: &Path, launcher: &Launcher) -> Option<Self> {
        let workspace = Stamp::read(cwd, false).ok()?.0;
        let display = native_path(workspace.path.to_str()?);
        if !WorkspaceTrustReview::reviewable_path(&display) {
            return None;
        }
        #[cfg(windows)]
        if !matches!(Path::new(&display).components().next(), Some(std::path::Component::Prefix(prefix)) if matches!(prefix.kind(), std::path::Prefix::Disk(_)))
        {
            return None;
        }
        let files = launcher
            .files()
            .map(|path| Stamp::read(path, true).map(|p| p.0))
            .collect::<io::Result<_>>()
            .ok()?;
        let package_directory = launcher
            .package
            .as_ref()
            .map(|package| Stamp::read(package.entry.parent().expect("resolved package"), false))
            .transpose()
            .ok()?
            .map(|(stamp, _)| stamp);
        Some(Self {
            workspace,
            launcher: launcher.clone(),
            files,
            package_directory,
        })
    }

    pub(super) fn qualifies(&self, rpc: &RpcError) -> bool {
        let workspace = self.workspace();
        let Some(message) = rpc.message.as_str() else {
            return false;
        };
        let diagnostic = message.strip_prefix("Invalid request: ").unwrap_or(message);
        rpc.code == -32600
            && rpc
                .data
                .get("workspacePath")
                .and_then(serde_json::Value::as_str)
                == Some(workspace.as_str())
            && diagnostic.starts_with(&format!(
                "Workspace Trust Required: {workspace} is not trusted."
            ))
    }

    pub(super) fn wait(
        self,
        executable: Option<PathBuf>,
        profile: Profile,
    ) -> (Retry, oneshot::Receiver<TrustedStart>) {
        let (start, ready) = oneshot::channel();
        (
            Retry {
                target: self,
                executable,
                profile,
                start,
            },
            ready,
        )
    }

    pub(super) fn workspace(&self) -> String {
        native_path(self.workspace.path.to_str().expect("validated workspace"))
    }

    pub(super) fn continuation_scope(&self) -> [u8; 32] {
        // Pin the exact workspace and launcher across processes, not just names.
        let stamps = std::iter::once(&self.workspace)
            .chain(self.package_directory.iter())
            .chain(&self.files)
            .map(|stamp| (&stamp.path, &stamp.identity))
            .collect::<Vec<_>>();
        e_runtime::ParentContinuity::digest(format!("{stamps:?}").as_bytes())
    }

    fn pin(
        &self,
        cwd: &Path,
        executable: Option<PathBuf>,
    ) -> Result<Arc<[fs::File]>, RuntimeError> {
        let launcher = Launcher::resolve(executable).ok_or_else(changed)?;
        if launcher != self.launcher {
            return Err(changed());
        }
        let mut guards = vec![self.workspace.pin(cwd).map_err(|_| changed())?];
        if let (Some(stamp), Some(package)) = (&self.package_directory, &launcher.package) {
            guards.push(
                stamp
                    .pin(package.entry.parent().expect("resolved package"))
                    .map_err(|_| changed())?,
            );
        }
        for (stamp, path) in self.files.iter().zip(launcher.files()) {
            guards.push(stamp.pin(path).map_err(|_| changed())?);
        }
        Ok(guards.into())
    }
}

impl Retry {
    pub fn workspace(&self) -> String {
        self.target.workspace()
    }

    pub async fn start(self, cwd: &Path) -> Result<TrustProof, RuntimeError> {
        if self.start.is_closed() {
            return Err(changed());
        }
        let guards = self.target.pin(cwd, self.executable.clone())?;
        let transport = spawn(self.target.launcher.command(
            &self.target.workspace.path,
            true,
            &self.profile,
        ))?;
        let proof = TrustProof {
            target: Arc::new(self.target),
            executable: self.executable,
            _guards: guards,
        };
        if let Err(start) = self.start.send(TrustedStart {
            transport,
            proof: proof.clone(),
            profile: self.profile,
        }) {
            super::close(start.transport).await?;
            return Err(changed());
        }
        Ok(proof)
    }
}

impl TrustProof {
    pub fn verify(&self, cwd: &Path) -> Result<(), RuntimeError> {
        self.target.pin(cwd, self.executable.clone()).map(drop)
    }
}

fn changed() -> RuntimeError {
    error(
        Kind::Rejected,
        "Cursor workspace or launcher changed; the message was not sent",
    )
}

impl Stamp {
    fn read(path: &Path, file: bool) -> io::Result<(Self, fs::File)> {
        let path = path.canonicalize()?;
        let (identity, guard) = open(&path, file)?;
        Ok((
            Self {
                path,
                file,
                identity,
            },
            guard,
        ))
    }

    fn pin(&self, path: &Path) -> io::Result<fs::File> {
        let (now, guard) = Self::read(path, self.file)?;
        if now.path == self.path && now.identity == self.identity {
            Ok(guard)
        } else {
            Err(io::Error::other("launch target changed"))
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Identity {
    volume: u64,
    index: u64,
    birth: Option<std::time::SystemTime>,
    change: Option<(u64, std::time::SystemTime)>,
}

#[cfg(windows)]
fn open(path: &Path, file: bool) -> io::Result<(Identity, fs::File)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::*;
    let guard = fs::OpenOptions::new()
        .read(true)
        .share_mode(if file {
            FILE_SHARE_READ
        } else {
            FILE_SHARE_READ | FILE_SHARE_WRITE
        })
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the live file handle and writable output remain valid through the call.
    if unsafe { GetFileInformationByHandle(guard.as_raw_handle(), &mut info) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT != 0
        || (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY == 0) != file
    {
        return Err(io::Error::other("unexpected launch target type"));
    }
    let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    if index == 0 {
        return Err(io::Error::other("missing launch target identity"));
    }
    let meta = guard.metadata()?;
    let change = if file {
        Some((meta.len(), meta.modified()?))
    } else {
        None
    };
    Ok((
        Identity {
            volume: u64::from(info.dwVolumeSerialNumber),
            index,
            birth: Some(meta.created()?),
            change,
        },
        guard,
    ))
}

#[cfg(unix)]
fn open(path: &Path, file: bool) -> io::Result<(Identity, fs::File)> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let guard = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = guard.metadata()?;
    if (file && !meta.is_file()) || (!file && !meta.is_dir()) {
        return Err(io::Error::other("unexpected launch target type"));
    }
    let change = if file {
        Some((meta.len(), meta.modified()?))
    } else {
        None
    };
    Ok((
        Identity {
            volume: meta.dev(),
            index: meta.ino(),
            birth: meta.created().ok(),
            change,
        },
        guard,
    ))
}

pub(super) fn native_path(path: &str) -> String {
    #[cfg(windows)]
    {
        if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        path.strip_prefix(r"\\?\").unwrap_or(path).to_owned()
    }
    #[cfg(not(windows))]
    path.to_owned()
}
