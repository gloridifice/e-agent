use super::manifest::SERVICE;
use anyhow::{Context as _, Result, bail, ensure};
use e_client::LocalHost;
use e_runtime::{
    local_ipc::{Connection, Endpoint},
    prompt::Frontend,
    shared_session::{ClientMessage, ServiceStatus, ShutdownReply},
};
#[cfg(windows)]
use std::os::windows::process::CommandExt as _;
use std::{
    fs::{self, File},
    io,
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};
use tokio::time::{Instant, sleep, timeout};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const RETRY: Duration = Duration::from_millis(50);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);

fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
}

fn local_host(endpoint: Endpoint) -> LocalHost {
    LocalHost::new(endpoint, Frontend::Desktop, |_| Ok(Vec::new()))
}

fn same_installation(install: &Path, status: &ServiceStatus) -> Result<bool> {
    Ok(status.executable.canonicalize()? == install.join(SERVICE).canonicalize()?)
}

fn verify_installation(install: &Path, status: &ServiceStatus) -> Result<()> {
    ensure!(
        same_installation(install, status)?,
        "The local service is running from another installation: {}",
        status.executable.display()
    );
    Ok(())
}

pub(super) enum Inspection {
    Clear,
    Foreign,
    Active(usize),
    OtherClients,
}

pub(super) fn inspect(state_dir: &Path, install: &Path) -> Result<Inspection> {
    runtime()?.block_on(async {
        let host = local_host(Endpoint::new(state_dir)?);
        let Some(status) = timeout(REQUEST_TIMEOUT, host.inspect_service()).await?? else {
            return Ok(Inspection::Clear);
        };
        Ok(if !same_installation(install, &status)? {
            Inspection::Foreign
        } else if status.active_work > 0 {
            Inspection::Active(status.active_work)
        } else if status.other_clients > 0 {
            Inspection::OtherClients
        } else {
            Inspection::Clear
        })
    })
}

async fn shutdown(mut connection: Connection) -> Result<()> {
    connection.send(&ClientMessage::ShutdownForUpdate).await?;
    match connection
        .recv()
        .await?
        .context("No service shutdown reply")?
    {
        ShutdownReply::Accepted => Ok(()),
        ShutdownReply::Blocked { reason } => bail!("{reason}"),
    }
}

pub(super) fn acquire_maintenance_and_stop(state_dir: &Path, install: &Path) -> Result<File> {
    runtime()?.block_on(async {
        let endpoint = Endpoint::new(state_dir)?;
        let maintenance = endpoint
            .lock_maintenance()
            .context("Cannot start service maintenance")?;
        if let Some(status) = inspect_running(&endpoint).await? {
            verify_installation(install, &status)?;
            #[cfg(target_os = "linux")]
            ensure!(
                status.active_work == 0 && status.other_clients == 0,
                "Local service is busy"
            );
            timeout(REQUEST_TIMEOUT, async {
                shutdown(endpoint.connect().await?).await
            })
            .await??;
        }
        timeout(Duration::from_secs(10), async {
            loop {
                match endpoint.try_lock_service() {
                    Ok(_) => return Ok(()),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => sleep(RETRY).await,
                    Err(error) => return Err(error),
                }
            }
        })
        .await
        .context("The local service did not exit for the update")??;
        Ok(maintenance)
    })
}

async fn inspect_running(endpoint: &Endpoint) -> Result<Option<ServiceStatus>> {
    let mut connection = match endpoint.connect().await {
        Ok(connection) => connection,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None);
        }
        Err(error) => return Err(error.into()),
    };
    Ok(Some(
        timeout(REQUEST_TIMEOUT, request_status(&mut connection)).await??,
    ))
}

async fn request_status(connection: &mut Connection) -> Result<ServiceStatus> {
    connection.send(&ClientMessage::InspectService).await?;
    connection
        .recv()
        .await?
        .context("No service inspection reply")
}

fn require_running(child: &mut Child) -> Result<()> {
    if let Some(exit) = child.try_wait()? {
        bail!("Candidate service exited before binding ({exit})");
    }
    Ok(())
}

pub(super) fn probe(install: &Path, stage: &Path) -> Result<()> {
    let runtime = runtime()?;
    let state = stage.join("probe-state");
    ensure!(
        !state.try_exists()?,
        "Candidate service probe state already exists"
    );
    let mut command = Command::new(install.join(SERVICE));
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    let mut child = command
        .arg("--state-dir")
        .arg(&state)
        .arg("--update-probe")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("Cannot start candidate service probe")?;
    let deadline = Instant::now() + Duration::from_secs(17);
    let verified = runtime.block_on(async {
        timeout(Duration::from_secs(8), async {
            while !state.try_exists()? {
                require_running(&mut child)?;
                sleep(RETRY).await;
            }
            let endpoint = Endpoint::new(&state)?;
            let mut connection = loop {
                match endpoint.connect().await {
                    Ok(connection) => break connection,
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::NotFound
                                | io::ErrorKind::ConnectionRefused
                                | io::ErrorKind::WouldBlock
                        ) =>
                    {
                        require_running(&mut child)?;
                        sleep(RETRY).await;
                    }
                    Err(error) => return Err(error.into()),
                }
            };
            let status = request_status(&mut connection).await?;
            verify_installation(install, &status)?;
            ensure!(
                status.pid == child.id(),
                "Unexpected process answered the candidate probe"
            );
            drop(connection);
            shutdown(endpoint.connect().await?).await
        })
        .await
        .context("Candidate service probe timed out")?
    });
    drop(child.stdin.take());
    let exit = runtime.block_on(async {
        loop {
            if let Some(exit) = child.try_wait()? {
                return Ok::<_, anyhow::Error>(exit);
            }
            ensure!(
                Instant::now() < deadline,
                "Candidate service probe did not exit"
            );
            sleep(RETRY).await;
        }
    })?;
    match fs::remove_dir_all(state) {
        Ok(()) => (),
        Err(error) if error.kind() == io::ErrorKind::NotFound => (),
        Err(error) => return Err(error).context("Cannot remove disposable service probe state"),
    }
    verified?;
    ensure!(exit.success(), "Candidate service probe failed ({exit})");
    Ok(())
}
