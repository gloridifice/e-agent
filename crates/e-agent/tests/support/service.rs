use e_runtime::local_ipc::{Connection, Endpoint};
use std::{io::ErrorKind, time::Duration};
use tokio::{process::Child, time};

pub async fn connect(endpoint: &Endpoint, server: &mut Child) -> Connection {
    let mut last = None;
    time::timeout(Duration::from_secs(10), async {
        loop {
            if let Some(status) = server.try_wait().unwrap() {
                panic!("e-server exited during startup: {status} (last IPC error: {last:?})");
            }
            match endpoint.connect().await {
                Ok(client) => return client,
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::NotFound
                            | ErrorKind::ConnectionRefused
                            | ErrorKind::WouldBlock
                            | ErrorKind::TimedOut
                    ) =>
                {
                    last = Some(error.kind());
                }
                Err(error) => panic!("could not connect to e-server: {error}"),
            }
            time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("e-server startup timeout (last IPC error: {last:?})"))
}
