use std::{io, path::Path, process::Stdio, time::Duration};

use e_runtime::{
    local_ipc::{Connection, Endpoint},
    shared_session::{ClientMessage, ServiceStatus, ShutdownReply},
};
use tokio::{
    process::{Child, Command},
    time::{sleep, timeout},
};

async fn connect(endpoint: &Endpoint, child: &mut Child) -> anyhow::Result<Connection> {
    loop {
        match endpoint.connect().await {
            Ok(connection) => return Ok(connection),
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound
                        | io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::WouldBlock
                ) =>
            {
                anyhow::ensure!(child.try_wait()?.is_none(), "service exited before binding");
                sleep(Duration::from_millis(40)).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn launch_probe(path: &Path) -> io::Result<Child> {
    Command::new(env!("CARGO_BIN_EXE_e-server"))
        .arg("--state-dir")
        .arg(path)
        .arg("--update-probe")
        .stdin(Stdio::piped())
        .spawn()
}

#[tokio::test]
async fn update_shutdown_exits_the_service_process_and_releases_its_lock() -> anyhow::Result<()> {
    let root = tempfile::tempdir()?;
    let endpoint = Endpoint::new(root.path().join("state"))?;
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_e-server"))
        .arg("--state-dir")
        .arg(endpoint.state_dir())
        .kill_on_drop(true)
        .spawn()?;
    timeout(Duration::from_secs(10), async {
        let mut connection = connect(&endpoint, &mut child).await?;
        let _maintenance = endpoint.lock_maintenance()?;
        connection.send(&ClientMessage::ShutdownForUpdate).await?;
        assert!(matches!(
            connection.recv().await?,
            Some(ShutdownReply::Accepted)
        ));
        assert!(child.wait().await?.success());
        let _service = endpoint.try_lock_service()?;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn probe_rejects_catalog_but_reports_identity_and_shuts_down_with_stdin_open(
) -> anyhow::Result<()> {
    timeout(Duration::from_secs(10), async {
        let root = tempfile::tempdir()?;
        let state = root.path().join("probe");
        let mut child = launch_probe(&state)?;
        let stdin = child.stdin.take().unwrap();
        let endpoint = Endpoint::new(&state)?;
        let mut denied = connect(&endpoint, &mut child).await?;
        denied.send(&ClientMessage::WatchCatalog).await?;
        assert!(denied.recv::<()>().await?.is_none());
        let mut inspect = endpoint.connect().await?;
        inspect.send(&ClientMessage::InspectService).await?;
        let status = inspect.recv::<ServiceStatus>().await?.unwrap();
        assert_eq!(
            status.executable.canonicalize()?,
            Path::new(env!("CARGO_BIN_EXE_e-server")).canonicalize()?
        );
        assert_eq!(Some(status.pid), child.id());
        assert_eq!((status.active_work, status.other_clients), (0, 0));
        let mut shutdown = endpoint.connect().await?;
        shutdown.send(&ClientMessage::ShutdownForUpdate).await?;
        assert!(matches!(
            shutdown.recv().await?,
            Some(ShutdownReply::Accepted)
        ));
        assert!(child.wait().await?.success());
        drop(stdin);
        let _service = endpoint.try_lock_service()?;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn probe_exits_on_parent_eof_after_binding() -> anyhow::Result<()> {
    timeout(Duration::from_secs(10), async {
        let root = tempfile::tempdir()?;
        let endpoint = Endpoint::new(root.path().join("probe"))?;
        let mut child = launch_probe(endpoint.state_dir())?;
        let _connection = connect(&endpoint, &mut child).await?;
        drop(child.stdin.take());
        assert!(child.wait().await?.success());
        let _service = endpoint.try_lock_service()?;
        Ok(())
    })
    .await?
}

#[tokio::test]
async fn probe_times_out_without_eof_or_shutdown() -> anyhow::Result<()> {
    timeout(Duration::from_secs(20), async {
        let root = tempfile::tempdir()?;
        let endpoint = Endpoint::new(root.path().join("probe"))?;
        let mut child = launch_probe(endpoint.state_dir())?;
        let stdin = child.stdin.take().unwrap();
        let _connection = connect(&endpoint, &mut child).await?;
        assert!(child.wait().await?.success());
        drop(stdin);
        let _service = endpoint.try_lock_service()?;
        Ok(())
    })
    .await?
}
