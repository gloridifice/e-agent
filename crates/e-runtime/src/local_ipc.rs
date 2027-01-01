//! Same-user transport for the shared-session service. Connect and accept require
//! a Tokio runtime with I/O and time enabled.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::time::{self, Instant};

use crate::session_diagnostics::{Owner, Phase, Scope};

use crate::session_frame::Stream;
#[cfg_attr(unix, path = "local_ipc/unix.rs")]
#[cfg_attr(windows, path = "local_ipc/windows.rs")]
mod platform;
#[cfg(test)]
mod tests;

pub use crate::session_frame::{Connection, Reader, Writer, MAX_FRAME_BYTES};

pub const PROTOCOL_VERSION: u32 = 74;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(3);
const START_TIMEOUT: Duration = Duration::from_secs(10);
const START_RETRY: Duration = Duration::from_millis(40);
const SERVICE_LOCK: &str = ".e-session-server.lock";
const LAUNCH_LOCK: &str = ".e-session-launch.lock";
const MAINTENANCE_LOCK: &str = ".e-session-maintenance.lock";
#[cfg(unix)]
const SERVICE_EXE: &str = "e-server";
#[cfg(windows)]
const SERVICE_EXE: &str = "e-server.exe";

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

    /// Prevent new launches and binds without disconnecting the current service.
    pub fn lock_maintenance(&self) -> io::Result<fs::File> {
        self.try_lock(MAINTENANCE_LOCK, fs::File::try_lock)
    }

    /// Probe for service shutdown while holding the maintenance guard.
    pub fn try_lock_service(&self) -> io::Result<fs::File> {
        self.try_lock(SERVICE_LOCK, fs::File::try_lock)
    }

    /// Fence startup and take exclusive ownership without accepting any handshakes yet.
    pub fn reserve_service(&self) -> io::Result<ServiceReservation<'_>> {
        Ok(ServiceReservation {
            endpoint: self,
            _startup: self.startup_guard()?,
            lock: self.try_lock_service()?,
        })
    }

    /// Acquire the service lock and bind. `WouldBlock` means a service or
    /// maintenance owns the state directory. Keep the listener through shutdown.
    pub fn listen(&self) -> io::Result<Listener> {
        self.reserve_service()?.listen()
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
                    match self.try_lock_service() {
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
                match self.launch() {
                    Ok(child) => launched = Some(child),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => (),
                    Err(error) => return Err(error),
                }
            }
            time::sleep(START_RETRY).await;
        }
    }

    fn launch(&self) -> io::Result<(fs::File, platform::Child)> {
        let launched = self.try_lock(LAUNCH_LOCK, fs::File::try_lock)?;
        let _startup = self.startup_guard()?;
        drop(self.try_lock_service()?);
        Ok((launched, self.spawn_sibling()?))
    }

    fn startup_guard(&self) -> io::Result<fs::File> {
        // The child can bind before the parent's spawn call returns.
        self.try_lock(MAINTENANCE_LOCK, fs::File::try_lock_shared)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::WouldBlock {
                    io::Error::new(error.kind(), "session service is under maintenance")
                } else {
                    error
                }
            })
    }

    fn try_lock(
        &self,
        name: &str,
        lock: impl FnOnce(&fs::File) -> Result<(), fs::TryLockError>,
    ) -> io::Result<fs::File> {
        let path = self.state_dir.join(name);
        let file = self.platform.open_lock(&path)?;
        lock(&file).map_err(|error| match error {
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

pub struct ServiceReservation<'a> {
    endpoint: &'a Endpoint,
    _startup: fs::File,
    lock: fs::File,
}

impl ServiceReservation<'_> {
    /// Publish only when the service can immediately negotiate with clients.
    pub fn listen(self) -> io::Result<Listener> {
        Ok(Listener {
            inner: self.endpoint.platform.listen()?,
            lock: Arc::new(self.lock),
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
        let (stream, peer_pid) = self.inner.accept().await?;
        Ok(Incoming {
            stream,
            peer_pid,
            deadline: Instant::now() + HANDSHAKE_TIMEOUT,
            lock: self.lock.clone(),
        })
    }
}

pub struct Incoming {
    stream: Stream,
    peer_pid: Option<u32>,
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
                    Ok(connection.negotiated().accepted(self.lock, self.peer_pid))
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
