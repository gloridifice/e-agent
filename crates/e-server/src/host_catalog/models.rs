use super::{HostCatalog, WorkspaceId, DENIED};
use anyhow::{ensure, Context, Result};
use e_runtime::{
    agent::ModelSelection,
    host_catalog::{ModelChoice, Models},
    model_preferences::{
        unique_backend_scope, unique_marked_route, ModelDefaultEfforts, ModelMarks,
    },
    shared_session::{AttachTarget, Route},
    AgentRegistry, BackendId,
};
use serde::Deserialize;
use std::{collections::HashSet, env, fs, io::ErrorKind, path::PathBuf};

#[derive(Default, Deserialize)]
#[serde(default)]
struct Preferences {
    agents: AgentRegistry,
    startup_model: Option<Startup>,
    runtime_models: Vec<Scope>,
    default_mode: Option<String>,
}

#[derive(Deserialize)]
struct Startup {
    agent: String,
    provider: String,
    model: String,
}

#[derive(Deserialize)]
struct Scope {
    backend: String,
    #[serde(default)]
    model_marks: ModelMarks,
    #[serde(default)]
    model_default_efforts: ModelDefaultEfforts,
}

fn valid(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control)
}

impl Preferences {
    fn scope(&self, backend: BackendId) -> Option<&Scope> {
        unique_backend_scope(&self.runtime_models, backend, |s| &s.backend)
            .ok()
            .flatten()
    }

    fn choice(
        &self,
        backend: BackendId,
        provider: String,
        model: String,
        efforts: Vec<String>,
    ) -> ModelChoice {
        let scope = self.scope(backend);
        let mark = scope
            .and_then(|s| s.model_marks.letter(&provider, &model))
            .filter(|letter| {
                unique_marked_route(*letter, |b| Some(&self.scope(b)?.model_marks)).is_some()
            });
        let reasoning_effort = scope
            .and_then(|s| s.model_default_efforts.get(&provider, &model))
            .filter(|effort| efforts.iter().any(|e| e == effort))
            .map(str::to_owned);
        ModelChoice {
            route: Route {
                backend,
                model: Some(ModelSelection {
                    provider,
                    model,
                    reasoning_effort,
                }),
            },
            efforts,
            mark,
        }
    }
}

impl HostCatalog {
    async fn load_models(&self) -> Result<(Models, Option<String>)> {
        let _permit = self.workers.acquire().await?;
        let file = self.config_file.clone();
        let prefs = tokio::task::spawn_blocking(move || -> Result<Preferences> {
            match fs::read_to_string(file) {
                Ok(text) => {
                    toml::from_str(&text).map_err(|_| anyhow::anyhow!("invalid host settings"))
                }
                Err(err) if err.kind() == ErrorKind::NotFound => Ok(Preferences::default()),
                Err(err) => Err(err.into()),
            }
        })
        .await??;
        let mut choices: Vec<_> = prefs
            .agents
            .iter()
            .map(|backend| ModelChoice {
                route: Route {
                    backend,
                    model: None,
                },
                efforts: vec![],
                mark: None,
            })
            .collect();
        choices.sort_by_key(|c| c.route.backend == BackendId::Dsh);
        let mut seen = HashSet::new();
        for (backend, providers) in self.inspection.detached_model_catalogs().await? {
            if !prefs.agents.contains(backend) || backend == BackendId::Dsh {
                continue;
            }
            for provider in providers {
                if !valid(&provider.id) {
                    continue;
                }
                for model in provider.models {
                    if !valid(&model.id)
                        || !seen.insert((backend, provider.id.clone(), model.id.clone()))
                    {
                        continue;
                    }
                    let efforts = model
                        .reasoning
                        .into_iter()
                        .flat_map(|r| r.efforts)
                        .map(|e| e.id)
                        .filter(|s| valid(s))
                        .collect();
                    choices.push(prefs.choice(backend, provider.id.clone(), model.id, efforts));
                }
            }
        }
        let startup = prefs
            .startup_model
            .as_ref()
            .and_then(|s| Some((BackendId::from_name(&s.agent)?, &s.provider, &s.model)))
            .filter(|(b, p, m)| {
                *b != BackendId::Dsh && prefs.agents.contains(*b) && valid(p) && valid(m)
            })
            .map(|(backend, provider, model)| {
                let first = choices
                    .iter()
                    .position(|c| {
                        c.route.backend == backend
                            && c.route
                                .model
                                .as_ref()
                                .is_some_and(|r| r.provider == *provider && r.model == *model)
                    })
                    .map(|index| choices.remove(index))
                    .unwrap_or_else(|| {
                        prefs.choice(backend, provider.clone(), model.clone(), vec![])
                    });
                let route = first.route.clone();
                choices.insert(0, first);
                route
            });
        Ok((Models { startup, choices }, prefs.default_mode))
    }

    pub async fn models(&self, id: &WorkspaceId) -> Result<Models> {
        self.resolve(id, None).await?;
        Ok(self.load_models().await?.0)
    }

    async fn selection(&self, requested: Option<&Route>) -> Result<(Route, Option<String>)> {
        let (models, mode) = self.load_models().await?;
        let mut choice = match requested {
            None => models.choices.into_iter().next(),
            Some(route) => models.choices.into_iter().find(|choice| {
                choice.route.backend == route.backend
                    && match (&choice.route.model, &route.model) {
                        (None, None) => true,
                        (Some(a), Some(b)) => {
                            a.provider == b.provider
                                && a.model == b.model
                                && b.reasoning_effort
                                    .as_ref()
                                    .is_none_or(|e| choice.efforts.contains(e))
                        }
                        _ => false,
                    }
            }),
        }
        .context(DENIED)?;
        if let (Some(model), Some(effort)) = (
            &mut choice.route.model,
            requested
                .and_then(|r| r.model.as_ref())
                .and_then(|m| m.reasoning_effort.as_ref()),
        ) {
            model.reasoning_effort = Some(effort.clone());
        }
        Ok((choice.route, mode))
    }

    pub(crate) async fn route(&self, requested: &Route) -> Result<Route> {
        Ok(self.selection(Some(requested)).await?.0)
    }

    /// Only match an advertised host choice. Never forward launch parameters from a client.
    pub async fn new_target(
        &self,
        id: &WorkspaceId,
        requested: Option<&Route>,
    ) -> Result<AttachTarget> {
        let cwd = Some(self.resolve(id, None).await?);
        let (
            Route {
                backend,
                model: route,
            },
            mode,
        ) = self.selection(requested).await?;
        if backend == BackendId::Dsh {
            return Ok(AttachTarget::NewDsh {
                cwd,
                url: "ws://127.0.0.1:3080/dsh-tui".into(),
                mode: mode.unwrap_or_else(|| "standard".into()),
            });
        }
        let var = format!("EAGENT_{}_EXECUTABLE", backend.name().to_ascii_uppercase());
        let executable = env::var_os(var).map(PathBuf::from);
        ensure!(
            executable.as_ref().is_none_or(|p| p.is_absolute()),
            "invalid host executable"
        );
        Ok(match backend {
            BackendId::Pi => AttachTarget::NewPi {
                cwd,
                executable,
                route,
                project_approval: None,
            },
            BackendId::Codex => AttachTarget::NewCodex {
                cwd,
                executable,
                route,
            },
            BackendId::Antigravity => AttachTarget::NewAntigravity {
                cwd,
                executable,
                route,
            },
            BackendId::Claude => AttachTarget::NewClaude {
                cwd,
                executable,
                route,
            },
            BackendId::Cursor => AttachTarget::NewCursor {
                cwd,
                executable,
                route,
            },
            BackendId::Dsh => unreachable!(),
        })
    }
}
