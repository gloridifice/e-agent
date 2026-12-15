use super::super::{activation, BranchLaunch, Command, Route};
use super::*;
use crate::storage::ConversationId;
use tokio::sync::{oneshot, watch};

pub(super) type Startup = Option<Result<Value, String>>;

impl Actor {
    pub(in crate::shared_session::actor) fn finish_start(&mut self, error: Option<&str>) {
        let Some(reply) = self.tasks.start_reply.take() else {
            return;
        };
        let status = if let Some(reason) = error {
            Err(format!("Session {}: {reason}", self.id.as_str()))
        } else {
            Ok(
                json!({"conversation":self.id.as_str(),"workspace":self.cwd,"agent":self.backend.name(),"route":self.live_model,"submitted":true}),
            )
        };
        reply.send_replace(Some(status));
    }

    pub(super) async fn independent(
        &mut self,
        parent: &Parent,
        caller: &Caller,
        action: Action,
        reply: oneshot::Sender<Response>,
    ) {
        let result = self.start_independent(parent, caller, action).await;
        match result {
            Ok(mut monitor) => {
                tokio::spawn(async move {
                    let response = match monitor.wait_for(|v| v.is_some()).await {
                        Ok(value) => match value.clone().expect("startup status") {
                            Ok(body) => Response::ok(body),
                            Err(e) => Response::error(409, e),
                        },
                        Err(_) => Response::error(
                            409,
                            "Startup unconfirmed; inspect sessions before retrying",
                        ),
                    };
                    let _ = reply.send(response);
                });
            }
            Err(err) => {
                let _ = reply.send(Response::error(409, err));
            }
        }
    }

    async fn start_independent(
        &mut self,
        parent: &Parent,
        caller: &Caller,
        action: Action,
    ) -> anyhow::Result<watch::Receiver<Startup>> {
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
            matches!(self.backend, BackendId::Pi | BackendId::Codex),
            "Unsupported parent"
        );
        let run = parent.run.as_ref().context("No admitted prompt")?;
        let key = self
            .tasks
            .bridge
            .as_ref()
            .context("No bridge")?
            .1
            .task_id(run, caller, &call_id)?;
        self.tasks.launches.retain(|_, (owner, _)| owner == run);
        if let Some((_, monitor)) = self.tasks.launches.get(&key) {
            return Ok(monitor.clone());
        }
        ensure!(
            !workspace.trim().is_empty()
                && !prompt.trim().is_empty()
                && !prompt.trim_start().starts_with('/'),
            "Provide a workspace and ordinary initial prompt"
        );
        let cwd = self.cwd.join(workspace).canonicalize()?;
        ensure!(cwd.is_dir(), "Workspace must be an existing directory");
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
        let backend = match agent.as_deref() {
            Some("pi") => BackendId::Pi,
            Some("codex") => BackendId::Codex,
            _ => anyhow::bail!("Select pi or codex"),
        };
        let route = Route {
            backend,
            model: child_route(self.backend, None, backend, Some(&model), reasoning_effort)?,
        };
        let new = activation::New {
            backend,
            cwd: Some(cwd),
            executable: self.executable_for(backend),
            route: route.model.clone(),
            project_approval: None,
            dsh: None,
        };
        let registry = self.registry.upgrade().context("Session service stopped")?;
        let id = ConversationId::random()?;
        let mut sessions = registry.sessions.lock().unwrap();
        ensure!(
            !registry.lifecycle.stopping(),
            "Session service is stopping"
        );
        sessions
            .entries
            .retain(|_, session| !session.task.is_finished());
        ensure!(!sessions.entries.contains_key(&id), "Session ID collision");
        let origin = sessions
            .entries
            .get(&self.id)
            .context("Parent retired")?
            .tx
            .downgrade();
        let tx = registry.start_actor(
            &mut sessions,
            id.clone(),
            Some(new),
            BranchLaunch::default(),
        )?;
        let (reply, monitor) = watch::channel(None);
        tx.try_send(Command::Start {
            prompt,
            title,
            route,
            reply,
        })
        .map_err(|_| anyhow::anyhow!("Session failed to start"))?;
        let mut started = monitor.clone();
        tokio::spawn(async move {
            let accepted = started
                .wait_for(|value| value.is_some())
                .await
                .is_ok_and(|v| matches!(&*v, Some(Ok(_))));
            if accepted {
                if let Some(tx) = origin.upgrade() {
                    let _ = tx.send(Command::SessionCreated(id.as_str().into())).await;
                }
            }
        });
        self.tasks
            .launches
            .insert(key, (run.clone(), monitor.clone()));
        Ok(monitor)
    }
}
