use std::path::{Path, PathBuf};

use anyhow::{ensure, Context};
use e_runtime::{shared_session::Route, BackendId};
use tokio::sync::{oneshot, watch};

use super::{child_route, Action, Caller, Parent, Response, RunId, Startup, TaskId, Tasks};

pub(super) enum Launch {
    Existing(watch::Receiver<Startup>),
    New(Plan),
}

pub(super) struct Plan {
    pub key: TaskId,
    pub run: RunId,
    pub cwd: PathBuf,
    pub route: Route,
    pub prompt: String,
    pub title: Option<String>,
}

impl Tasks {
    pub(super) async fn prepare_session(
        &mut self,
        backend: BackendId,
        cwd: &Path,
        parent: &Parent,
        caller: &Caller,
        action: Action,
    ) -> anyhow::Result<Launch> {
        let Action::SpawnSession {
            workspace,
            mut agent,
            mut model,
            mut reasoning_effort,
            title,
            prompt,
            call_id,
        } = action
        else {
            unreachable!()
        };
        ensure!(
            matches!(backend, BackendId::Pi | BackendId::Codex),
            "Unsupported parent"
        );
        let run = parent.run.as_ref().context("No admitted prompt")?;
        let key = self
            .bridge
            .as_ref()
            .context("No bridge")?
            .1
            .task_id(run, caller, &call_id)?;
        self.launches.retain(|_, (owner, _)| owner == run);
        if let Some((_, monitor)) = self.launches.get(&key) {
            return Ok(Launch::Existing(monitor.clone()));
        }
        ensure!(
            !workspace.trim().is_empty()
                && !prompt.trim().is_empty()
                && !prompt.trim_start().starts_with('/'),
            "Provide a workspace and ordinary initial prompt"
        );
        let cwd = tokio::fs::canonicalize(cwd.join(workspace)).await?;
        ensure!(
            tokio::fs::metadata(&cwd).await?.is_dir(),
            "Workspace must be an existing directory"
        );
        if model.len() == 1 && model.as_bytes()[0].is_ascii_lowercase() {
            let (target, route, effort) =
                crate::model_aliases::resolve(model.as_bytes()[0] as char).await?;
            ensure!(
                agent.as_ref().is_none_or(|a| a == &target),
                "Agent conflicts with model letter"
            );
            agent = Some(target);
            model = route;
            reasoning_effort = reasoning_effort.or(effort);
        }
        let target = match agent.as_deref() {
            Some("pi") => BackendId::Pi,
            Some("codex") => BackendId::Codex,
            _ => anyhow::bail!("Select pi or codex"),
        };
        let route = Route {
            backend: target,
            model: child_route(backend, None, target, Some(&model), reasoning_effort)?,
        };
        Ok(Launch::New(Plan {
            key,
            run: run.clone(),
            cwd,
            route,
            prompt,
            title,
        }))
    }

    pub(super) fn remember_session(
        &mut self,
        key: TaskId,
        run: RunId,
        monitor: watch::Receiver<Startup>,
    ) {
        self.launches.insert(key, (run, monitor));
    }
}

pub(super) fn reply_to_launch(
    mut monitor: watch::Receiver<Startup>,
    reply: oneshot::Sender<Response>,
) {
    tokio::spawn(async move {
        let response = match monitor.wait_for(|v| v.is_some()).await {
            Ok(value) => match value.clone().expect("startup status") {
                Ok(body) => Response::ok(body),
                Err(e) => Response::error(409, e),
            },
            Err(_) => Response::error(409, "Startup unconfirmed; inspect sessions before retrying"),
        };
        let _ = reply.send(response);
    });
}
