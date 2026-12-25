#![forbid(unsafe_code)]

use std::{env, io, path::PathBuf, process::ExitCode};

use e_runtime::local_ipc::Endpoint;
use tokio::task::JoinSet;

use crate::{shared_session::Service, storage::Store};

// Allow outbound owners, subscriptions and short-lived stream requests in addition to local sessions.
const MAX_CLIENTS: usize = if cfg!(feature = "lan") { 128 } else { 32 };
const USAGE: &str = "Usage: e-server --state-dir <absolute path>";

#[tokio::main(flavor = "current_thread")]
pub async fn main() -> ExitCode {
    let _diagnostics = (!env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == crate::delegation::mcp_stdio::ARG))
    .then(|| {
        e_runtime::session_diagnostics::start(e_runtime::session_diagnostics::Process::Service)
    })
    .flatten();
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("e-server: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> io::Result<()> {
    let mut args = env::args_os().skip(1);
    let option = args.next();
    let path = match (option.as_deref(), args.next(), args.next()) {
        (Some(option), None, None) if option == crate::delegation::mcp_stdio::ARG => {
            return crate::delegation::mcp_stdio::run().await;
        }
        (Some(option), Some(path), None) if option == "--state-dir" => PathBuf::from(path),
        #[cfg(all(feature = "acceptance", windows, debug_assertions))]
        (Some(option), None, None) if option == "--acceptance-build" => {
            println!("desktop-acceptance-v1");
            return Ok(());
        }
        (Some(option), None, None) if option == "--help" || option == "-h" => {
            println!("{USAGE}");
            return Ok(());
        }
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, USAGE)),
    };
    crate::storage::initialize_environment().map_err(io::Error::other)?;
    #[cfg(target_os = "macos")]
    let path = crate::storage::resolve_state_root(Some(path)).map_err(io::Error::other)?;
    let endpoint = Endpoint::new(path)?;
    let mut listener = endpoint.listen()?;
    #[cfg(all(feature = "acceptance", windows, debug_assertions))]
    crate::acceptance::initialize(endpoint.state_dir()).map_err(io::Error::other)?;
    let service = Service::new(
        Store::open(Some(endpoint.state_dir().to_owned()))
            .await
            .map_err(io::Error::other)?,
    );
    let mut handlers = JoinSet::new();
    let shutdown = shutdown();
    let idle = service.stop_when_idle();
    tokio::pin!(shutdown, idle);
    let result = loop {
        tokio::select! {
            result = &mut shutdown => break result,
            _ = &mut idle => break Ok(()),
            _ = service.wait_stopped() => break Ok(()),
            _ = handlers.join_next(), if !handlers.is_empty() => (),
            incoming = listener.accept(), if handlers.len() < MAX_CLIENTS => {
                match incoming {
                    Ok(incoming) => {
                        let service = service.clone();
                        handlers.spawn(async move {
                            if let Ok(connection) = incoming.negotiate().await {
                                let _ = service.serve(connection).await;
                            }
                        });
                    }
                    #[cfg(unix)]
                    Err(error) if error.kind() == io::ErrorKind::PermissionDenied => continue,
                    Err(error) => break Err(error),
                }
            }
        }
    };
    handlers.shutdown().await;
    service.shutdown().await;
    result
}

#[cfg(unix)]
async fn shutdown() -> io::Result<()> {
    use tokio::signal::unix::{signal, SignalKind};

    let mut terminate = signal(SignalKind::terminate())?;
    tokio::select! {
        result = tokio::signal::ctrl_c() => result,
        _ = terminate.recv() => Ok(()),
    }
}

#[cfg(windows)]
async fn shutdown() -> io::Result<()> {
    tokio::signal::ctrl_c().await
}
