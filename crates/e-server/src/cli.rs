#![forbid(unsafe_code)]

use std::{env, future, io, path::PathBuf, process::ExitCode, time::Duration};

use e_runtime::local_ipc::Endpoint;
use tokio::task::JoinSet;

use crate::{shared_session::Service, storage::Store};

// Allow outbound owners, subscriptions and short-lived stream requests in addition to local sessions.
const MAX_CLIENTS: usize =
    crate::shared_session::ACTIVITY_CONNECTIONS + if cfg!(feature = "lan") { 128 } else { 32 };
const USAGE: &str = "Usage: e-server --state-dir <absolute path> [--update-probe]";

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
    let (path, probe) = match (option.as_deref(), args.next(), args.next()) {
        (Some(option), None, None) if option == crate::delegation::mcp_stdio::ARG => {
            return crate::delegation::mcp_stdio::run().await;
        }
        (Some(option), Some(path), None) if option == "--state-dir" => (PathBuf::from(path), false),
        (Some(option), Some(path), Some(mode))
            if option == "--state-dir" && mode == "--update-probe" && args.next().is_none() =>
        {
            (PathBuf::from(path), true)
        }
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
    let probe_lifetime = async {
        if probe {
            wait_for_probe_parent().await
        } else {
            future::pending().await
        }
    };
    tokio::pin!(probe_lifetime);
    crate::storage::initialize_environment().map_err(io::Error::other)?;
    #[cfg(target_os = "macos")]
    let path = if probe {
        path
    } else {
        crate::storage::resolve_state_root(Some(path)).map_err(io::Error::other)?
    };
    let endpoint = Endpoint::new(path)?;
    let mut listener = endpoint.listen()?;
    #[cfg(all(feature = "acceptance", windows, debug_assertions))]
    if !probe {
        crate::acceptance::initialize(endpoint.state_dir()).map_err(io::Error::other)?;
    }
    let config = (!probe).then(|| crate::permissions::path().ok()).flatten();
    let existing_settings = config
        .as_deref()
        .and_then(std::path::Path::parent)
        .is_some_and(has_existing_settings);
    let store = tokio::select! {
        result = &mut probe_lifetime => return result,
        store = Store::open_with_settings(Some(endpoint.state_dir().to_owned()), existing_settings) => store.map_err(io::Error::other)?,
    };
    if !probe {
        store.recover_bot_tasks().await.map_err(io::Error::other)?;
    }
    let service = if probe {
        Service::new(store)
    } else {
        Service::with_project_memory(store, config)
    };
    let mut handlers = JoinSet::new();
    let shutdown = shutdown();
    let idle = service.stop_when_idle();
    tokio::pin!(shutdown, idle);
    let result = loop {
        tokio::select! {
            result = &mut shutdown => break result,
            result = &mut probe_lifetime => break result,
            _ = &mut idle, if !probe => break Ok(()),
            _ = service.wait_stopped() => break Ok(()),
            _ = handlers.join_next(), if !handlers.is_empty() => (),
            incoming = listener.accept(), if handlers.len() < MAX_CLIENTS => {
                match incoming {
                    Ok(incoming) => {
                        let service = service.clone();
                        handlers.spawn(async move {
                            if let Ok(connection) = incoming.negotiate().await {
                                let _ = if probe {
                                    service.serve_probe(connection).await
                                } else {
                                    service.serve(connection).await
                                };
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

fn has_existing_settings(dir: &std::path::Path) -> bool {
    ["config.toml", "desktop-v1.json", "key_mapping.toml", "desktop-theme.toml", "compaction-model.json", "themes"]
        .iter().any(|file| !matches!(std::fs::symlink_metadata(dir.join(file)), Err(e) if e.kind() == io::ErrorKind::NotFound))
}

async fn wait_for_probe_parent() -> io::Result<()> {
    let (done, eof) = tokio::sync::oneshot::channel();
    // A blocking stdin read must not keep the Tokio runtime alive after shutdown.
    std::thread::Builder::new()
        .name("update-probe-stdin".into())
        .spawn(move || {
            let _ = done.send(io::copy(&mut io::stdin().lock(), &mut io::sink()).map(|_| ()));
        })?;
    match tokio::time::timeout(Duration::from_secs(15), eof).await {
        Ok(result) => result.map_err(io::Error::other)?,
        Err(_) => Ok(()),
    }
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
