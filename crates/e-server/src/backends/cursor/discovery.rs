use std::time::Duration;

use e_runtime::{
    agent::{ModelProvider, MODEL_DISCOVERY_TIMEOUT},
    RuntimeError, RuntimeErrorKind as Kind,
};
use tokio::{sync::oneshot, time::timeout};

use super::{close, configured_launcher, error, spawn, wire, Launcher, Profile, MISSING};

pub(crate) async fn discover_models() -> Result<Vec<ModelProvider>, RuntimeError> {
    let path = configured_launcher(None)?;
    let launcher = timeout(
        Duration::from_secs(5),
        tokio::task::spawn_blocking(move || Launcher::resolve(path)),
    )
    .await
    .ok()
    .and_then(Result::ok)
    .flatten()
    .ok_or_else(|| error(Kind::Rejected, MISSING))?;
    let profile = Profile::prepare().await?;
    let cwd = profile.probe_directory().map_err(|_| {
        error(
            Kind::Rejected,
            "Could not prepare an isolated Cursor model probe",
        )
    })?;
    let (mut send, receive) = oneshot::channel();
    // The requester can cancel discovery, but the process must stop before its profile is removed.
    tokio::spawn(async move {
        if send.is_closed() {
            return;
        }
        let mut command = launcher.command(&cwd, false, &profile);
        command
            .env("CURSOR_DATA_DIR", &cwd)
            .env("NO_OPEN_BROWSER", "1");
        let result = async {
            let mut transport = spawn(command)?;
            let result = tokio::select! {
                biased;
                _ = send.closed() => None,
                result = timeout(MODEL_DISCOVERY_TIMEOUT, async {
                    wire::initialize(&mut transport, wire::CONTROL).await?;
                    wire::read_metadata(&mut transport, wire::CONTROL, |_, _| Ok(())).await
                }) => Some(result),
            };
            close(transport).await?;
            match result {
                Some(Ok(Err(err))) if err.kind == Kind::Uncertain => Err(probe_timeout()),
                Some(Ok(result)) => result.map(|provider| vec![provider]),
                Some(Err(_)) => Err(probe_timeout()),
                None => Err(error(Kind::Cancelled, "Cursor model probe was cancelled")),
            }
        }
        .await;
        let _ = send.send(result);
    });
    receive
        .await
        .map_err(|_| error(Kind::Transport, "Cursor model probe stopped"))?
}

fn probe_timeout() -> RuntimeError {
    error(Kind::Transport, "Cursor ACP model discovery timed out")
}
