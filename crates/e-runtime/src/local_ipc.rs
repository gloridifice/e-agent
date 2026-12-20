//! Same-user transport for the shared-session service. Connect and accept require
//! a Tokio runtime with I/O and time enabled.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadHalf, WriteHalf},
    time::{self, Instant},
};

use crate::session_diagnostics::{Owner, Phase, Scope};

mod frame;
#[cfg_attr(unix, path = "local_ipc/unix.rs")]
#[cfg_attr(windows, path = "local_ipc/windows.rs")]
mod platform;
#[cfg(test)]
mod tests;

pub use frame::{Connection, Reader, Writer, MAX_FRAME_BYTES};

pub const PROTOCOL_VERSION: u32 = 51;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const START_TIMEOUT: Duration = Duration::from_secs(10);
const START_RETRY: Duration = Duration::from_millis(40);
const SERVICE_LOCK: &str = ".e-session-server.lock";
const LAUNCH_LOCK: &str = ".e-session-launch.lock";
#[cfg(unix)]
const SERVICE_EXE: &str = "e-server";
#[cfg(windows)]
const SERVICE_EXE: &str = "e-server.exe";

trait AsyncStream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> AsyncStream for T {}
type Stream = Box<dyn AsyncStream>;
type ReadStream = ReadHalf<Stream>;
type WriteStream = WriteHalf<Stream>;

/// Reuse bounded session framing without conferring same-user endpoint authority.
pub(crate) fn session_frames(
    io: impl AsyncRead + AsyncWrite + Send + Unpin + 'static,
) -> (Reader, Writer) {
    Connection::with_owner(Box::new(io), Owner::new(Scope::Connection))
        .negotiated()
        .split()
}

/// Endpoint identity is scoped to the current OS user and canonical state root.
pub struct Endpoint {
    state_dir: PathBuf,
    platform: platform::Address,
}

impl Endpoint {
    /// Resolve a local absolute state path. Creates a private state directory if
    /// absent; its parent must already exist. This performs synchronous filesystem I/O.
    pub fn new(state_dir: impl AsRef<Path>) -> io::Result<Self> {
        let path = state_dir.as_ref();
        if !path.is_absolute() || path.file_name().is_none() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "session state directory must be an absolute, non-root path",
            ));
        }
        let (state_dir, platform) = platform::address(path)?;
        Ok(Self {
            state_dir,
            platform,
        })
    }

    pub fn state_dir(&self) -> &Path {
        &self.state_dir
    }

    /// Acquire the service lock and bind. `WouldBlock` means another service
    /// owns the state directory. Keep the listener until service shutdown finishes.
    pub fn listen(&self) -> io::Result<Listener> {
        let lock = self.try_lock(SERVICE_LOCK)?;
        let inner = self.platform.listen()?;
        Ok(Listener {
            inner,
            lock: Arc::new(lock),
        })
    }

    /// Connect and negotiate without launching a service.
    pub async fn connect(&self) -> io::Result<Connection> {
        let owner = Owner::new(Scope::Connection);
        let span = owner.span(Phase::Connect);
        let stream = time::timeout(HANDSHAKE_TIMEOUT, self.platform.connect())
            .await
            .map_err(io::Error::from)
            .and_then(|r| r);
        span.finish(stream.is_ok());
        client_handshake(stream?, owner).await
    }

    /// Connect to a compatible service or start the installed sibling with
    /// `--state-dir <canonical path>`. Never searches PATH or replaces a live service.
    pub async fn connect_or_launch(&self) -> io::Result<Connection> {
        time::timeout(START_TIMEOUT, self.start())
            .await
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "timed out waiting for e-server startup",
                )
            })?
    }

    async fn start(&self) -> io::Result<Connection> {
        let mut launched: Option<(fs::File, platform::Child)> = None;
        let owner = Owner::new(Scope::Connection);
        let connected = owner.span(Phase::Connect);
        loop {
            match self.platform.connect().await {
                Ok(stream) => {
                    connected.finish(true);
                    return client_handshake(stream, owner).await;
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    time::sleep(START_RETRY).await;
                    continue;
                }
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                    ) => {}
                Err(error) => return Err(error),
            }

            if let Some((_, child)) = &mut launched {
                if let Some(status) = child.try_wait()? {
                    // An independently started service may have won the bind race.
                    match self.try_lock(SERVICE_LOCK) {
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
                        Err(error) => return Err(error),
                        Ok(_) => {
                            return Err(io::Error::other(format!(
                                "e-server exited before accepting connections ({status})"
                            )))
                        }
                    }
                }
            } else {
                match self.try_lock(LAUNCH_LOCK) {
                    Ok(launch_guard) => match self.try_lock(SERVICE_LOCK) {
                        Ok(lease_probe) => {
                            drop(lease_probe);
                            launched = Some((launch_guard, self.spawn_sibling()?));
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
                        Err(error) => return Err(error),
                    },
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
                    Err(error) => return Err(error),
                }
            }
            time::sleep(START_RETRY).await;
        }
    }

    #[cfg(all(feature = "lan", target_os = "macos"))]
    pub fn offline_service_lock(&self) -> io::Result<fs::File> {
        self.try_lock(SERVICE_LOCK)
    }

    fn try_lock(&self, name: &str) -> io::Result<fs::File> {
        let path = self.state_dir.join(name);
        let file = self.platform.open_lock(&path)?;
        file.try_lock().map_err(|error| match error {
            fs::TryLockError::WouldBlock => {
                io::Error::new(io::ErrorKind::WouldBlock, "session endpoint lock is held")
            }
            fs::TryLockError::Error(error) => error,
        })?;
        Ok(file)
    }

    fn spawn_sibling(&self) -> io::Result<platform::Child> {
        let executable = env::current_exe()?.with_file_name(SERVICE_EXE);
        platform::spawn(&executable, &self.state_dir).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!("could not launch {}: {error}", executable.display()),
            )
        })
    }
}

/// Service-side listener. Only this lock owner may change the endpoint.
pub struct Listener {
    // Close/unlink the endpoint before releasing its lock.
    inner: platform::Listener,
    lock: Arc<fs::File>,
}

impl Listener {
    /// Accept an OS-authorized peer. Each handshake can run in a separate
    /// bounded handler so a silent peer cannot stall the accept loop.
    pub async fn accept(&mut self) -> io::Result<Incoming> {
        Ok(Incoming {
            stream: self.inner.accept().await?,
            deadline: Instant::now() + HANDSHAKE_TIMEOUT,
            lock: self.lock.clone(),
        })
    }
}

pub struct Incoming {
    stream: Stream,
    deadline: Instant,
    lock: Arc<fs::File>,
}

impl Incoming {
    /// Complete version negotiation before exchanging application messages.
    pub async fn negotiate(self) -> io::Result<Connection> {
        let owner = Owner::new(Scope::Connection);
        let span = owner.span(Phase::Handshake);
        let result = time::timeout_at(self.deadline, async {
            let mut connection = Connection::with_owner(self.stream, owner);
            match connection.recv().await? {
                Some(Handshake::Hello {
                    version: PROTOCOL_VERSION,
                }) => {
                    connection
                        .send(&Handshake::Welcome {
                            version: PROTOCOL_VERSION,
                        })
                        .await?;
                    Ok(connection.negotiated().hold_lock(self.lock))
                }
                Some(Handshake::Hello { version }) => {
                    connection
                        .send(&Handshake::Incompatible {
                            version: PROTOCOL_VERSION,
                        })
                        .await?;
                    Err(version_error(version))
                }
                _ => Err(invalid_data("expected session protocol hello")),
            }
        })
        .await
        .map_err(io::Error::from)
        .and_then(|r| r);
        span.finish(result.is_ok());
        result
    }
}

async fn client_handshake(stream: Stream, owner: Owner) -> io::Result<Connection> {
    let span = owner.span(Phase::Handshake);
    let result = time::timeout(HANDSHAKE_TIMEOUT, async {
        let mut connection = Connection::with_owner(stream, owner);
        connection
            .send(&Handshake::Hello {
                version: PROTOCOL_VERSION,
            })
            .await?;
        match connection.recv().await? {
            Some(Handshake::Welcome {
                version: PROTOCOL_VERSION,
            }) => Ok(connection.negotiated()),
            Some(Handshake::Welcome { version } | Handshake::Incompatible { version }) => {
                Err(version_error(version))
            }
            _ => Err(invalid_data("expected session protocol welcome")),
        }
    })
    .await
    .map_err(io::Error::from)
    .and_then(|r| r);
    span.finish(result.is_ok());
    result
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Handshake {
    Hello { version: u32 },
    Welcome { version: u32 },
    Incompatible { version: u32 },
}

fn version_error(peer: u32) -> io::Error {
    invalid_data(format!(
        "incompatible session protocol: local version {PROTOCOL_VERSION}, peer version {peer}"
    ))
}

fn invalid_data(message: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn denied(path: &Path) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("unsafe session IPC path: {}", path.display()),
    )
}
