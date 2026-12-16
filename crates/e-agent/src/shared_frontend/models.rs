use std::{collections::HashMap, path::PathBuf, time::Duration};

use e_agent::storage::{CatalogRefresh, Inspection};
use e_runtime::{agent::ModelProvider, AgentRegistry, BackendId, RuntimeErrorKind};
use e_server::model_probes::ModelProbes;
use e_tui::model_picker::ModelDiscovery;
use tokio::sync::mpsc;

pub(super) enum Update {
    Agents(AgentRegistry),
    Models(BackendId, ModelDiscovery),
}

pub(super) type Updates = mpsc::Receiver<Update>;

pub(super) fn probe(
    root: PathBuf,
    cwd: PathBuf,
    executable: Option<(BackendId, PathBuf)>,
    agents: AgentRegistry,
) -> Updates {
    let (updates, receiver) = mpsc::channel(BackendId::ALL.len() * 2);
    tokio::spawn(async move {
        tokio::select! {
            _ = updates.closed() => {},
            _ = discover(root, cwd, executable, agents, &updates) => {},
        }
    });
    receiver
}

fn initial(backend: BackendId, cached: Option<&Vec<ModelProvider>>) -> Option<Update> {
    if backend == BackendId::Dsh {
        return None;
    }
    let status = if let Some(providers) = cached.filter(|p| !p.is_empty()) {
        ModelDiscovery::Cached {
            providers: providers.clone(),
            refresh_error: None,
        }
    } else if !ModelProbes::supported(backend) {
        ModelDiscovery::Available {
            providers: Vec::new(),
            note: Some(format!(
                "{} reports models after the first connection; use its native default",
                backend.display_name()
            )),
        }
    } else {
        ModelDiscovery::Checking
    };
    Some(Update::Models(backend, status))
}

async fn discover(
    root: PathBuf,
    cwd: PathBuf,
    executable: Option<(BackendId, PathBuf)>,
    mut agents: AgentRegistry,
    updates: &mpsc::Sender<Update>,
) {
    let inspection = Inspection::new(Some(root.clone()));
    let mut catalogs: HashMap<_, _> = inspection
        .detached_model_catalogs()
        .await
        .unwrap_or_default()
        .into_iter()
        .collect();
    let refresh = CatalogRefresh::new(Some(root));
    for backend in agents.iter() {
        if let Some(update) = initial(backend, catalogs.get(&backend)) {
            let _ = updates.send(update).await;
        }
    }
    let mut probes = ModelProbes::new(&agents, cwd, executable);
    let mut changes = registry_changes();
    loop {
        let (backend, result) = tokio::select! {
            Some(pair) = probes.next() => pair,
            Some(next) = changes.recv() => {
                if agents == next { continue; }
                next.apply(Some(&agents), &mut probes);
                let _ = updates.send(Update::Agents(next.clone())).await;
                for id in next.iter().filter(|&id| !agents.contains(id)) {
                    if let Some(update) = initial(id, catalogs.get(&id)) { let _ = updates.send(update).await; }
                }
                agents = next;
                continue;
            }
            else => return,
        };
        let status = match result {
            Ok(providers) => {
                let _ = refresh.save(backend, &providers).await;
                catalogs.insert(backend, providers.clone());
                ModelDiscovery::Available {
                    note: providers
                        .is_empty()
                        .then(|| "No detached model catalog; use the backend default".into()),
                    providers,
                }
            }
            Err(error) => match catalogs.get(&backend).filter(|p| !p.is_empty()) {
                Some(providers) => ModelDiscovery::Cached {
                    providers: providers.clone(),
                    refresh_error: Some(error.message),
                },
                None if error.kind == RuntimeErrorKind::Unsupported => ModelDiscovery::Available {
                    providers: Vec::new(),
                    note: Some(error.message),
                },
                None => ModelDiscovery::Unavailable {
                    reason: error.message,
                },
            },
        };
        if updates.send(Update::Models(backend, status)).await.is_err() {
            return;
        }
    }
}

fn registry_changes() -> mpsc::Receiver<AgentRegistry> {
    let (tx, rx) = mpsc::channel(1);
    tokio::spawn(async move {
        let path = crate::frontend_config::config_path();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut last = None;
        loop {
            tokio::select! { _ = tx.closed() => return, _ = tick.tick() => {} }
            let Ok(meta) = tokio::fs::metadata(&path).await else {
                continue;
            };
            let signature = (meta.modified().ok(), meta.len());
            if last == Some(signature) {
                continue;
            }
            let Ok(text) = tokio::fs::read_to_string(&path).await else {
                continue;
            };
            if let Ok(settings) = toml::from_str::<e_runtime::AgentSettings>(&text) {
                last = Some(signature);
                if tx.send(settings.agents).await.is_err() {
                    return;
                }
            }
        }
    });
    rx
}
