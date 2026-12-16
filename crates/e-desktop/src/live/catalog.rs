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
use e_runtime::{
    BackendId,
    agent::{ModelProvider, ModelSelection},
    shared_session::{AttachTarget, Route},
};
use e_server::storage::{CatalogRefresh, Inspection, UsedModel};

pub(super) struct Catalog {
    pub(super) prefs: Preferences,
    last_used: Option<UsedModel>,
    directories: HashMap<BackendId, Vec<ModelProvider>>,
}

impl Catalog {
    pub(super) async fn new(inspection: &Inspection, prefs: Preferences) -> Result<Self> {
        Ok(Self {
            prefs,
            last_used: inspection.last_used_model().await?,
            directories: inspection
                .detached_model_catalogs()
                .await?
                .into_iter()
                .collect(),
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
        refresh: &CatalogRefresh,
        backend: BackendId,
        providers: Vec<ModelProvider>,
        live: bool,
    ) -> Result<()> {
        if !self.prefs.agents.contains(backend) || backend == BackendId::Dsh {
            return Ok(());
        }
        if live && matches!(backend, BackendId::Claude | BackendId::Cursor) {
            if !providers.is_empty() {
                self.directories.insert(backend, providers);
            }
            return Ok(());
        }
        let saved = refresh.save(backend, &providers).await;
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
        for backend in self.prefs.agents.iter().filter(|id| *id != BackendId::Dsh) {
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
                    if !efforts.is_empty() {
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
            BackendId::Dsh => {
                ensure!(
                    route.model.is_none(),
                    "{}",
                    tr("DSH 不支持指定模型", "DSH does not support exact models")
                );
                return Ok(AttachTarget::NewDsh {
                    cwd,
                    url: "ws://127.0.0.1:3080/dsh-tui".into(),
                    mode: self
                        .prefs
                        .default_mode
                        .clone()
                        .unwrap_or_else(|| "standard".into()),
                });
            }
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
            BackendId::Dsh => unreachable!(),
        })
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
