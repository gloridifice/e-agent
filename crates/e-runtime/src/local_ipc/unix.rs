use std::{
    fs::{self, File, OpenOptions, Permissions},
    io,
    os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::Stdio,
};

use rustix::{
    fs::OFlags,
    process::{geteuid, setsid},
};
use sha2::{Digest, Sha256};
use tokio::net::{unix::UCred, UnixListener, UnixStream};

use super::{denied, Stream};

pub(super) use tokio::process::Child;

pub(super) struct Address {
    socket: PathBuf,
    uid: u32,
}

pub(super) fn address(path: &Path) -> io::Result<(PathBuf, Address)> {
    let uid = geteuid().as_raw();
    let parent = path.parent().unwrap().canonicalize()?;
    check_ancestors(&parent)?;
    let path = parent.join(path.file_name().unwrap());
    match fs::metadata(&path) {
        Ok(_) => (),
        Err(error) if error.kind() == io::ErrorKind::NotFound => create_dir(&path)?,
        Err(error) => return Err(error),
    }
    let state_dir = path.canonicalize()?;
    check_ancestors(state_dir.parent().ok_or_else(|| denied(&state_dir))?)?;
    check_private_directory(&state_dir, uid)?;

    // A fixed, private runtime directory keeps even long state paths within
    // the OS socket pathname limit and makes discovery independent of TMPDIR.
    let temporary = Path::new("/tmp").canonicalize()?;
    check_ancestors(&temporary)?;
    let directory = temporary.join(format!("e-session-{uid}"));
    create_dir(&directory)?;
    check_private_directory(&directory, uid)?;
    let key = Sha256::digest(state_dir.as_os_str().as_bytes());
    let socket = directory.join(format!("{key:x}"));
    Ok((state_dir, Address { socket, uid }))
}

fn create_dir(path: &Path) -> io::Result<()> {
    match fs::DirBuilder::new().mode(0o700).create(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        result => result,
    }
}

fn check_private_directory(path: &Path, uid: u32) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_dir() || meta.uid() != uid || meta.mode() & 0o077 != 0 {
        return Err(denied(path));
    }
    Ok(())
}

fn check_ancestors(path: &Path) -> io::Result<()> {
    for ancestor in path.ancestors() {
        if !crate::platform::paths::trusted_ancestor(&fs::symlink_metadata(ancestor)?) {
            return Err(denied(ancestor));
        }
    }
    Ok(())
}

impl Address {
    pub(super) fn open_lock(&self, path: &Path) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags((OFlags::NOFOLLOW | OFlags::NONBLOCK).bits() as i32)
            .open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.uid() != self.uid
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
        {
            return Err(denied(path));
        }
        Ok(file)
    }

    pub(super) fn listen(&self) -> io::Result<Listener> {
        match check_socket(&self.socket, self.uid) {
            Ok(()) => fs::remove_file(&self.socket)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => (),
            Err(error) => return Err(error),
        }
        let socket = UnixListener::bind(&self.socket)?;
        let listener = Listener {
            socket,
            path: self.socket.clone(),
            uid: self.uid,
        };
        fs::set_permissions(&self.socket, Permissions::from_mode(0o600))?;
        Ok(listener)
    }

    pub(super) async fn connect(&self) -> io::Result<Stream> {
        check_socket(&self.socket, self.uid)?;
        let stream = UnixStream::connect(&self.socket).await?;
        check_peer(&stream, self.uid)?;
        Ok(Box::new(stream))
    }
}

fn check_socket(path: &Path, uid: u32) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.file_type().is_socket() || meta.uid() != uid {
        return Err(denied(path));
    }
    Ok(())
}

fn check_peer(stream: &UnixStream, uid: u32) -> io::Result<UCred> {
    let credentials = stream.peer_cred()?;
    if credentials.uid() != uid {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "session IPC peer is not the current user",
        ));
    }
    Ok(credentials)
}

pub(super) struct Listener {
    socket: UnixListener,
    path: PathBuf,
    uid: u32,
}

impl Listener {
    pub(super) async fn accept(&mut self) -> io::Result<(Stream, Option<u32>)> {
        let (stream, _) = self.socket.accept().await?;
        let pid = check_peer(&stream, self.uid)?
            .pid()
            .and_then(|pid| u32::try_from(pid).ok());
        Ok((Box::new(stream), pid))
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        if check_socket(&self.path, self.uid).is_ok() {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[allow(unsafe_code)]
pub(super) fn spawn(executable: &Path, state_dir: &Path) -> io::Result<Child> {
    let mut command = crate::background_process::async_command(executable);
    command
        .arg("--state-dir")
        .arg(state_dir)
        .current_dir(executable.parent().unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // SAFETY: setsid is an async-signal-safe OS operation and this closure
    // performs no allocation and accesses no shared state after fork.
    unsafe {
        command
            .as_std_mut()
            .pre_exec(|| setsid().map(|_| ()).map_err(Into::into));
    }
    command.spawn()
}
