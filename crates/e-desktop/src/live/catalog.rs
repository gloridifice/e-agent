use std::{
    collections::{HashMap, HashSet},
    env,
    path::PathBuf,
};

use super::Preferences;
use crate::{
    i18n::tr,
    port::{Event, Session},
};
use anyhow::{Result, ensure};
use e_agent_store::offline::{Inspection, UsedModel};
use e_client::LocalHost;
use e_runtime::{
    BackendId,
    agent::{ModelProvider, ModelSelection},
    shared_session::{AttachTarget, Route},
};

pub(super) struct Catalog {
    pub(super) prefs: Preferences,
    last_used: Option<UsedModel>,
    directories: HashMap<BackendId, Vec<ModelProvider>>,
}

impl Catalog {
    pub(super) async fn new(inspection: &Inspection, prefs: Preferences) -> Result<Self> {
        let (last_used, directories) = inspection.startup_catalog().await?;
        Ok(Self {
            prefs,
            last_used,
            directories: directories.into_iter().collect(),
        })
    }

    pub(super) async fn preference(
        &mut self,
        inspection: &Inspection,
        route: Route,
        edit: crate::port::ModelPreference,
    ) -> Result<()> {
        let last_used = inspection.last_used_model().await?;
        self.prefs = tokio::task::spawn_blocking(move || Preferences::save(&route, edit)).await??;
        self.last_used = last_used;
        Ok(())
    }

    pub(super) async fn replace(
        &mut self,
        host: &LocalHost,
        backend: BackendId,
        mut providers: Vec<ModelProvider>,
        live: bool,
        current: Option<&ModelSelection>,
    ) -> Result<()> {
        if !self.prefs.agents.contains(backend) {
            return Ok(());
        }
        if matches!(backend, BackendId::Dsh | BackendId::Omp) {
            if providers.iter().all(|p| p.models.is_empty()) {
                return Ok(());
            }
            if live && let Some(previous) = self.directories.get(&backend) {
                enrich_acp_choices(&mut providers, current, previous);
            }
        }
        if live && matches!(backend, BackendId::Claude | BackendId::Cursor) {
            if !providers.is_empty() {
                self.directories.insert(backend, providers);
            }
            return Ok(());
        }
        let saved = host.save_model_catalog(backend, providers.clone()).await;
        self.directories.insert(backend, providers);
        saved?;
        Ok(())
    }

    pub(super) async fn publish(&self, out: &async_channel::Sender<Event>) -> Result<()> {
        let mut choices = Vec::new();
        let mut seen = HashSet::new();
        let mut routes: Vec<_> = self
            .prefs
            .agents
            .iter()
            .map(|backend| Route {
                backend,
                model: None,
            })
            .collect();
        routes.sort_by_key(|r| r.backend == BackendId::Dsh);
        for backend in self.prefs.agents.iter() {
            for provider in self.directories.get(&backend).into_iter().flatten() {
                for model in &provider.models {
                    if !seen.insert((backend, &provider.id, &model.id)) {
                        continue;
                    }
                    let efforts: Vec<_> = model
                        .reasoning
                        .iter()
                        .flat_map(|r| &r.efforts)
                        .map(|level| level.id.clone())
                        .collect();
                    let reasoning_effort = self
                        .prefs
                        .effort(backend, &provider.id, &model.id)
                        .filter(|effort| efforts.iter().any(|e| e == effort))
                        .map(str::to_owned);
                    let route = Route {
                        backend,
                        model: Some(ModelSelection {
                            provider: provider.id.clone(),
                            model: model.id.clone(),
                            reasoning_effort,
                        }),
                    };
                    // Assignment setup must distinguish a discovered model without levels
                    // from a startup preference absent from the directory.
                    if !efforts.is_empty() || matches!(backend, BackendId::Pi | BackendId::Codex) {
                        choices.push((route.clone(), efforts));
                    }
                    routes.push(route);
                }
            }
        }
        let fallback = self.last_used.as_ref().map(|m| Route {
            backend: m.backend,
            model: Some(ModelSelection {
                provider: m.provider.clone(),
                model: m.model.clone(),
                reasoning_effort: None,
            }),
        });
        let preferences = self.prefs.project(&mut routes, fallback);
        out.send(Event::Models(routes)).await?;
        out.send(Event::Efforts(choices)).await?;
        out.send(preferences).await?;
        Ok(())
    }

    pub(super) fn target(
        &self,
        cwd: PathBuf,
        route: Route,
        existing: Option<String>,
    ) -> Result<AttachTarget> {
        if let Some(conversation) = existing {
            return Ok(AttachTarget::Existing {
                conversation,
                cursor: None,
            });
        }
        ensure!(
            self.prefs.agents.contains(route.backend),
            "{}: {}",
            route.backend.display_name(),
            tr("Agent 已停用", "Agent is disabled")
        );
        let cwd = Some(std::path::absolute(cwd)?);
        let var = match route.backend {
            BackendId::Pi => "EAGENT_PI_EXECUTABLE",
            BackendId::Codex => "EAGENT_CODEX_EXECUTABLE",
            BackendId::Antigravity => "EAGENT_ANTIGRAVITY_EXECUTABLE",
            BackendId::Claude => "EAGENT_CLAUDE_EXECUTABLE",
            BackendId::Cursor => "EAGENT_CURSOR_EXECUTABLE",
            BackendId::Omp => "EAGENT_OMP_ACP_EXECUTABLE",
            BackendId::Dsh => "EAGENT_DSH_ACP_EXECUTABLE",
        };
        let executable = env::var_os(var).map(PathBuf::from);
        ensure!(
            executable.as_ref().is_none_or(|path| path.is_absolute()),
            "{var} {}",
            tr("必须是绝对路径", "must be an absolute path")
        );
        Ok(match route.backend {
            BackendId::Pi => AttachTarget::NewPi {
                cwd,
                executable,
                project_approval: None,
                route: route.model,
            },
            BackendId::Codex => AttachTarget::NewCodex {
                cwd,
                executable,
                route: route.model,
            },
            BackendId::Antigravity => AttachTarget::NewAntigravity {
                cwd,
                executable,
                route: route.model,
            },
            BackendId::Claude => AttachTarget::NewClaude {
                cwd,
                executable,
                route: route.model,
            },
            BackendId::Cursor => AttachTarget::NewCursor {
                cwd,
                executable,
                route: route.model,
            },
            BackendId::Omp => AttachTarget::NewOmp {
                cwd,
                executable,
                route: route.model,
            },
            BackendId::Dsh => AttachTarget::NewDsh { cwd, executable },
        })
    }
}

// ACP reports reasoning only for the current model and no context windows.
// Keep matching metadata without adding routes that ACP did not advertise.
fn enrich_acp_choices(
    providers: &mut [ModelProvider],
    current: Option<&ModelSelection>,
    previous: &[ModelProvider],
) {
    for provider in providers {
        let Some(old) = previous.iter().find(|old| old.id == provider.id) else {
            continue;
        };
        let by_id: HashMap<_, _> = old.models.iter().map(|m| (m.id.as_str(), m)).collect();
        for model in &mut provider.models {
            let Some(old) = by_id.get(model.id.as_str()) else {
                continue;
            };
            model.context_window = model.context_window.or(old.context_window);
            if !current.is_some_and(|c| c.provider == provider.id && c.model == model.id)
                && model.reasoning.is_none()
            {
                model.reasoning.clone_from(&old.reasoning);
            }
        }
    }
}

pub(super) async fn follow(host: LocalHost, changed: async_channel::Sender<()>) {
    use std::time::Duration;
    loop {
        if let Ok(mut watch) = host.watch_catalog().await {
            while let Ok(Some(())) = watch.recv::<()>().await {
                if changed.try_send(()).is_err() && changed.is_closed() {
                    return;
                }
            }
        }
        tokio::select! {
            _ = changed.closed() => return,
            _ = tokio::time::sleep(Duration::from_secs(2)) => (),
        }
    }
}

pub(super) async fn recent(inspection: &Inspection) -> Result<Vec<Session>> {
    let mut before = None;
    let mut sessions = Vec::new();
    let counts = inspection.worktree_counts().await.unwrap_or_else(|err| {
        eprintln!("Cannot load worktree counts: {err}");
        Default::default()
    });
    loop {
        let rows = inspection.picker_page(before).await?;
        let Some(last) = rows.last() else {
            break;
        };
        before = Some((last.activity_unix_ms.unwrap_or_default(), last.id.clone()));
        for row in rows {
            let cwd = PathBuf::from(row.workspace);
            let title = row
                .title
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(100)
                .collect();
            let backend = row
                .last_bound_agent
                .as_deref()
                .and_then(BackendId::from_name)
                .unwrap_or(BackendId::Pi);
            sessions.push(Session {
                temporary: row.temporary,
                bot_created_ms: None,
                worktree_count: counts.get(row.id.as_str()).copied().unwrap_or(0),
                id: row.id.as_str().into(),
                cwd,
                title,
                route: Route {
                    backend,
                    model: None,
                },
            });
        }
    }
    // Read after the last page: every published target already has its origin committed.
    let origins = inspection.bot_target_origins().await?;
    for session in &mut sessions {
        session.bot_created_ms = origins.get(&session.id).copied();
    }
    Ok(sessions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn desktop_discovery_offers_claude_without_live_metadata() {
        let catalog = Catalog {
            prefs: Preferences::default(),
            last_used: None,
            directories: HashMap::new(),
        };
        let (sender, receiver) = async_channel::bounded(3);
        catalog.publish(&sender).await.unwrap();
        let Event::Models(routes) = receiver.recv().await.unwrap() else {
            panic!("expected model routes");
        };
        let claude: Vec<_> = routes
            .iter()
            .filter(|r| r.backend == BackendId::Claude)
            .collect();
        assert!(matches!(claude.as_slice(), [route] if route.model.is_none()));
    }
}
