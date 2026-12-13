use std::{path::PathBuf, time::Duration};

use anyhow::{ensure, Context};
use e_runtime::{
    shared_session::{BranchContinuation, BranchPoint},
    CommandEnvelope, NativeContinuation, OperationId, RuntimeCommand, RuntimeEventKind,
};

use crate::storage::{Binding, BindingId, Conversation, ConversationId, NativeSession};

use super::{Actor, BackendId, BranchLaunch, Route, ServerMessage};

impl Actor {
    pub(super) async fn branch_choices(&self, id: u64) -> anyhow::Result<ServerMessage> {
        let choices = self
            .lease
            .as_ref()
            .context("There is no saved conversation to branch")?
            .branch_choices()
            .await?;
        ensure!(!choices.is_empty(), "No saved user messages to fork");
        Ok(ServerMessage::BranchChoices { id, choices })
    }

    pub(super) async fn branch(
        &mut self,
        id: u64,
        point: BranchPoint,
    ) -> anyhow::Result<ServerMessage> {
        let lease = self
            .lease
            .clone()
            .context("There is no saved conversation to branch")?;
        let registry = self
            .registry
            .upgrade()
            .context("Session service is stopping")?;
        let conversation = ConversationId::random()?;
        let watermark = lease.watermark().await?;
        let mut pi_directory = None;
        let branch = async {
            let native = self
                .prepare_native_branch(&lease, &conversation, point, &mut pi_directory)
                .await?;
            ensure!(
                native.is_none() || lease.watermark().await? == watermark,
                "Source history changed during native branch preparation"
            );
            let continuation = match self.backend {
                BackendId::Dsh if self.dsh.is_some() => BranchContinuation::FreshWithoutHistory,
                BackendId::Dsh => BranchContinuation::HistoryOnly,
                _ if native.is_some() => BranchContinuation::Native,
                _ => BranchContinuation::HistoryHandoff,
            };
            let route = serde_json::to_string(&Route {
                backend: self.backend,
                model: self.send_model.clone(),
            })?;
            let editor = lease
                .branch_history(conversation.clone(), point, route, native)
                .await?;
            Ok::<_, anyhow::Error>((editor, continuation))
        }
        .await;
        if !matches!(branch, Ok((_, BranchContinuation::Native))) {
            if let Some(directory) = pi_directory {
                let _ = tokio::fs::remove_dir_all(directory).await;
            }
        }
        let (editor, continuation) = branch?;
        if self.executable.is_some() || self.dsh.is_some() || self.pi_approval.is_some() {
            registry.start_branch(
                conversation.clone(),
                BranchLaunch {
                    pi_approval: self.pi_approval.clone(),
                    executable: self.executable.clone(),
                    dsh: self.dsh.clone(),
                },
            )?;
        }
        Ok(ServerMessage::Branched {
            id,
            conversation: conversation.as_str().into(),
            editor,
            continuation,
        })
    }

    async fn prepare_native_branch(
        &mut self,
        lease: &Conversation,
        target: &ConversationId,
        point: BranchPoint,
        pi_directory: &mut Option<PathBuf>,
    ) -> anyhow::Result<Option<Binding>> {
        if !matches!(self.backend, BackendId::Codex | BackendId::Pi)
            || !self.verified_idle()
            || self.native_children_unverified
            || (self.backend == BackendId::Pi && lease.has_unsettled_tasks().await?)
        {
            return Ok(None);
        }
        let Some(log) = &self.log else {
            return Ok(None);
        };
        let binding = log.task_parent().0;
        let Some(source) = lease
            .bindings()
            .await?
            .into_iter()
            .find(|entry| entry.id == binding)
        else {
            return Ok(None);
        };
        let Some(native) = source
            .native
            .filter(|native| native.resume_ref == log.session())
        else {
            return Ok(None);
        };
        let anchor = match point {
            BranchPoint::SettledHead => None,
            _ => match lease.branch_anchor(point, binding).await? {
                Some(anchor) => Some(anchor),
                None => return Ok(None),
            },
        };
        let prepared = if self.backend == BackendId::Pi {
            let directory = lease.pi_branch_dir(target.clone()).await?;
            *pi_directory = Some(directory.clone());
            self.prepare_pi_branch(directory, anchor).await?
        } else {
            let executable = self
                .executable
                .as_ref()
                .filter(|(backend, _)| *backend == BackendId::Codex)
                .map(|(_, path)| path.clone());
            crate::backends::codex::branch::prepare(
                &self.cwd,
                executable,
                &native.resume_ref,
                anchor.as_deref(),
            )
            .await?
            .map(|id| NativeContinuation {
                backend: BackendId::Codex,
                resume_ref: id.clone(),
                source_id: id,
            })
        };
        let Some(prepared) = prepared else {
            return Ok(None);
        };
        ensure!(
            prepared.backend == self.backend
                && prepared.source_id != native.source_id
                && prepared.resume_ref != native.resume_ref,
            "Native branch reused the source identity"
        );
        Ok(Some(Binding {
            id: BindingId::random()?,
            agent_instance: source.agent_instance,
            compatibility: source.compatibility,
            native: Some(NativeSession {
                resume_ref: prepared.resume_ref,
                source_id: prepared.source_id,
            }),
        }))
    }

    async fn prepare_pi_branch(
        &mut self,
        directory: PathBuf,
        before_user: Option<String>,
    ) -> anyhow::Result<Option<NativeContinuation>> {
        self.operation = self
            .operation
            .checked_add(1)
            .context("Native operation IDs exhausted")?;
        let operation = OperationId(self.operation);
        let worker = self
            .worker
            .as_ref()
            .context("Source Pi binding is no longer attached")?;
        let binding = worker.binding();
        worker
            .command_sender()
            .try_send(CommandEnvelope {
                operation,
                command: RuntimeCommand::PrepareBranch {
                    directory,
                    before_user,
                },
            })
            .map_err(|_| anyhow::anyhow!("Pi branch request was not queued"))?;
        tokio::time::timeout(Duration::from_secs(100), async {
            loop {
                let event = self
                    .worker
                    .as_mut()
                    .context("Pi branch worker retired")?
                    .recv()
                    .await
                    .context("Pi disconnected during branch preparation")?;
                if event.binding == binding && event.operation == Some(operation) {
                    match event.kind {
                        RuntimeEventKind::PreparedBranch(result) => return Ok(result),
                        RuntimeEventKind::Error(error) => return Err(error.into()),
                        _ => {}
                    }
                }
                self.native(event).await?;
            }
        })
        .await
        .context("Native Pi branch outcome is unknown; it was not retried")?
    }
}
