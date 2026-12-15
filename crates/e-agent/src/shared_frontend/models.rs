use std::path::PathBuf;

use e_agent::storage::{CatalogRefresh, Inspection};
use e_runtime::{BackendId, RuntimeErrorKind};
use e_server::{composition::pi, delegation::NativeLaunch};
use e_tui::model_picker::ModelDiscovery;
use tokio::{sync::mpsc, task::JoinSet};

const BACKENDS: [BackendId; 5] = [
    BackendId::Pi,
    BackendId::Codex,
    BackendId::Antigravity,
    BackendId::Claude,
    BackendId::Cursor,
];
pub(super) type Updates = mpsc::Receiver<(BackendId, ModelDiscovery)>;

pub(super) fn probe(
    root: PathBuf,
    cwd: PathBuf,
    executable: Option<(BackendId, PathBuf)>,
) -> Updates {
    let (updates, receiver) = mpsc::channel(BACKENDS.len() * 2);
    tokio::spawn(async move {
        tokio::select! {
            _ = updates.closed() => {},
            _ = discover(root, cwd, executable, &updates) => {},
        }
    });
    receiver
}

async fn discover(
    root: PathBuf,
    cwd: PathBuf,
    executable: Option<(BackendId, PathBuf)>,
    updates: &mpsc::Sender<(BackendId, ModelDiscovery)>,
) {
    let mut catalogs = Inspection::new(Some(root.clone()))
        .detached_model_catalogs()
        .await
        .unwrap_or_default();
    let refresh = CatalogRefresh::new(Some(root));
    let mut probes = JoinSet::new();
    for backend in BACKENDS {
        let cached = catalogs
            .iter()
            .position(|(agent, providers)| *agent == backend && !providers.is_empty())
            .map(|index| catalogs.swap_remove(index).1);
        if matches!(backend, BackendId::Claude | BackendId::Cursor) {
            let status = match cached {
                Some(providers) => ModelDiscovery::Cached {
                    providers,
                    refresh_error: None,
                },
                None => ModelDiscovery::Available {
                    providers: Vec::new(),
                    note: Some(format!(
                        "{} reports models after the first connection; use its native default",
                        backend.display_name()
                    )),
                },
            };
            if updates.send((backend, status)).await.is_err() {
                return;
            }
            continue;
        }
        if let Some(providers) = &cached {
            let status = ModelDiscovery::Cached {
                providers: providers.clone(),
                refresh_error: None,
            };
            if updates.send((backend, status)).await.is_err() {
                return;
            }
        }
        let refresh = refresh.clone();
        let cwd = cwd.clone();
        let executable = executable
            .as_ref()
            .filter(|(owner, _)| *owner == backend)
            .map(|(_, path)| path.clone());
        let updates = updates.clone();
        probes.spawn(async move {
            let result = if backend == BackendId::Pi {
                let mut options = pi::process::PiLaunchOptions::for_cwd(cwd);
                if let Some(path) = executable {
                    options.executable = path.to_string_lossy().into_owned();
                }
                pi::discover_models(&options).await
            } else {
                let mut launch = NativeLaunch::defaults(backend, cwd);
                if executable.is_some() {
                    launch = launch.with_executable(executable);
                }
                launch.discover_models().await
            };
            let status = match result {
                Ok(providers) => {
                    let _ = refresh.save(backend, &providers).await;
                    ModelDiscovery::Available {
                        note: providers
                            .is_empty()
                            .then(|| "No detached model catalog; use the backend default".into()),
                        providers,
                    }
                }
                Err(error) => match cached {
                    Some(providers) => ModelDiscovery::Cached {
                        providers,
                        refresh_error: Some(error.message),
                    },
                    None if error.kind == RuntimeErrorKind::Unsupported => {
                        ModelDiscovery::Available {
                            providers: Vec::new(),
                            note: Some(error.message),
                        }
                    }
                    None => ModelDiscovery::Unavailable {
                        reason: error.message,
                    },
                },
            };
            let _ = updates.send((backend, status)).await;
        });
    }
    while probes.join_next().await.is_some() {}
}
