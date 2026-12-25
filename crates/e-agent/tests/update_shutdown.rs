use std::{io, time::Duration};

use e_runtime::{
    local_ipc::Endpoint,
    shared_session::{ClientMessage, ShutdownReply},
};
use tokio::time::{sleep, timeout};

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
                    anyhow::ensure!(child.try_wait()?.is_none(), "service exited before binding");
                    sleep(Duration::from_millis(40)).await;
                }
                Err(error) => return Err(error.into()),
            }
        };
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
