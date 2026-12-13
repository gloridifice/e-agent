use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::PathBuf,
};

use anyhow::{Result, ensure};
use e_runtime::{
    BackendId,
    agent::{ModelProvider, ModelSelection},
    model_preferences::{
        ModelDefaultEfforts, ModelMarks, unique_backend_scope, unique_marked_route,
    },
    shared_session::{AttachTarget, Route},
};
use e_server::storage::{Store, UsedModel};
use serde::Deserialize;

use crate::port::{Event, Session};

#[derive(Default, Deserialize)]
#[serde(default)]
pub(super) struct Preferences {
    startup_model: Option<Startup>,
    runtime_models: Vec<Scope>,
    default_mode: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Startup {
    agent: String,
    provider: String,
    model: String,
}

#[derive(Deserialize)]
struct Scope {
    backend: String,
    #[serde(default)]
    model_default_efforts: ModelDefaultEfforts,
    #[serde(default)]
    model_marks: ModelMarks,
}

impl Preferences {
    pub(super) fn load() -> Result<Self> {
        let dir =
            crate::settings::config_dir().ok_or_else(|| anyhow::anyhow!("无法确定配置目录"))?;
        match fs::read_to_string(dir.join("config.toml")) {
            Ok(text) => Ok(toml::from_str(&text)?),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    fn scope(&self, backend: BackendId) -> Option<&Scope> {
        unique_backend_scope(&self.runtime_models, backend, |scope| &scope.backend)
            .ok()
            .flatten()
    }
}

pub(super) struct Catalog {
    prefs: Preferences,
    startup: Option<UsedModel>,
    directories: HashMap<BackendId, Vec<ModelProvider>>,
}

impl Catalog {
    pub(super) async fn new(store: &Store, prefs: Preferences) -> Result<Self> {
        let mut startup = store.last_used_model().await?;
        if let Some(model) = &prefs.startup_model
            && let Some(backend) = BackendId::from_name(&model.agent)
            && backend != BackendId::Dsh
            && [&model.provider, &model.model]
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
        {
            startup = Some(UsedModel {
                backend,
                provider: model.provider.clone(),
                model: model.model.clone(),
            });
        }
        Ok(Self {
            prefs,
            startup,
            directories: store.detached_model_catalogs().await?.into_iter().collect(),
        })
    }

    pub(super) fn replace(&mut self, backend: BackendId, providers: Vec<ModelProvider>) {
        self.directories.insert(backend, providers);
    }

    pub(super) async fn publish(&self, out: &async_channel::Sender<Event>) -> Result<()> {
        let mut supported = HashMap::new();
        for (&backend, providers) in &self.directories {
            for provider in providers {
                for model in &provider.models {
                    if let Some(reasoning) = &model.reasoning {
                        supported.insert(
                            (backend, provider.id.as_str(), model.id.as_str()),
                            &reasoning.efforts,
                        );
                    }
                }
            }
        }
        let mut choices = Vec::new();
        let mut seen = HashSet::new();
        let mut routes = Vec::new();
        let mut add = |backend: BackendId, provider: &str, model: &str| {
            if backend == BackendId::Dsh
                || !seen.insert((backend, provider.to_owned(), model.to_owned()))
            {
                return;
            }
            let efforts: Vec<_> = supported
                .get(&(backend, provider, model))
                .into_iter()
                .flat_map(|levels| levels.iter().map(|level| level.id.clone()))
                .collect();
            let reasoning_effort = self
                .prefs
                .scope(backend)
                .and_then(|scope| scope.model_default_efforts.get(provider, model))
                .filter(|effort| efforts.iter().any(|e| e == effort))
                .map(str::to_owned);
            let route = Route {
                backend,
                model: Some(ModelSelection {
                    provider: provider.into(),
                    model: model.into(),
                    reasoning_effort,
                }),
            };
            if !efforts.is_empty() {
                choices.push((route.clone(), efforts));
            }
            routes.push(route);
        };
        if let Some(model) = &self.startup {
            add(model.backend, &model.provider, &model.model);
        }
        for letter in 'a'..='z' {
            if let Some((backend, mark)) = unique_marked_route(letter, |backend| {
                Some(&self.prefs.scope(backend)?.model_marks)
            }) {
                add(backend, &mark.provider, &mark.model);
            }
        }
        for backend in [BackendId::Pi, BackendId::Codex, BackendId::Antigravity] {
            for provider in self.directories.get(&backend).into_iter().flatten() {
                for model in &provider.models {
                    add(backend, &provider.id, &model.id);
                }
            }
        }
        let defaults = [
            BackendId::Pi,
            BackendId::Codex,
            BackendId::Antigravity,
            BackendId::Dsh,
        ]
        .map(|backend| Route {
            backend,
            model: None,
        });
        if self.startup.is_some() {
            routes.extend(defaults);
        } else {
            routes.splice(0..0, defaults);
        }
        out.send(Event::Models(routes)).await?;
        out.send(Event::Efforts(choices)).await?;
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
        let cwd = Some(std::path::absolute(cwd)?);
        let var = match route.backend {
            BackendId::Pi => "EAGENT_PI_EXECUTABLE",
            BackendId::Codex => "EAGENT_CODEX_EXECUTABLE",
            BackendId::Antigravity => "EAGENT_ANTIGRAVITY_EXECUTABLE",
            BackendId::Dsh => {
                ensure!(route.model.is_none(), "DSH 不支持指定模型");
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
            "{var} 必须是绝对路径"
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
            BackendId::Dsh => unreachable!(),
        })
    }
}

pub(super) async fn recent(store: &Store) -> Result<Vec<Session>> {
    let mut before = None;
    let mut sessions = Vec::new();
    loop {
        let rows = store.picker_page(before).await?;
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
