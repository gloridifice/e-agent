use std::path::{Path, PathBuf};

#[cfg(test)]
mod tests;

use anyhow::ensure;
use e_runtime::{
    agent::{AgentStatus, AttachedSession, ModelSelection},
    BackendId, NativeContinuation, ParentContinuity, PermissionLevel,
};

use super::{workspace_identity, StaleContinuation};
use crate::{
    history::context,
    live_transcript::{ContextReference, LiveTranscript},
    storage::{Conversation, NativeCandidate, Watermark},
};

/// The host owns the launch scope and delivery boundary. Only the adapter can
/// verify the native context and publish evidence for the next activation.
pub(in crate::shared_session) struct Parent {
    backend: BackendId,
    pub(in crate::shared_session) cwd: PathBuf,
    pub(in crate::shared_session) route: Option<ModelSelection>,
    workspace: Option<String>,
    permission: PermissionLevel,
    scope: String,
    through: Watermark,
    candidate: Option<(NativeCandidate, bool)>,
}

impl Parent {
    #[allow(clippy::too_many_arguments)]
    pub(in crate::shared_session) async fn prepare(
        lease: &Conversation,
        backend: BackendId,
        cwd: &Path,
        executable: Option<&Path>,
        route: Option<ModelSelection>,
        prompts: &crate::prompts::Inputs,
        ordinary: bool,
        resume: bool,
    ) -> anyhow::Result<Self> {
        let cwd = tokio::fs::canonicalize(cwd).await?;
        let cwd = e_agent_adapter::path::native(&cwd).into_owned();
        let through = lease.watermark().await?;
        let permission = crate::permissions::current(lease.id().as_str()).effective();
        let workspace = if ordinary && !prompts.bot && !lease.temporary().await? {
            workspace_identity(cwd.clone()).await
        } else {
            None
        };
        let scope = if workspace.is_some() {
            let digest = ParentContinuity::digest(&serde_json::to_vec(&(
                lease.id().as_str(),
                backend.name(),
                &cwd,
                &workspace,
                executable,
                permission.name(),
                prompts.memory,
                prompts.compose(backend, true).map_err(anyhow::Error::msg)?,
                prompts
                    .compose(backend, false)
                    .map_err(anyhow::Error::msg)?,
            ))?);
            format!("{}-parent-v2:{digest:02x?}", backend.name())
        } else {
            format!("{}-fresh", backend.name())
        };
        let mut parent = Self {
            backend,
            cwd,
            route,
            workspace,
            permission,
            scope,
            through,
            candidate: None,
        };
        if resume && parent.workspace.is_some() {
            // The tool bridge is negotiated during startup. Check the saved mode
            // again before committing; both queries are pinned to the same input.
            let saved = lease
                .shared_route()
                .await?
                .as_deref()
                .map(serde_json::from_str::<e_runtime::shared_session::Route>)
                .transpose()?
                .filter(|route| route.backend == backend)
                .and_then(|route| route.model)
                .filter(|model| parent.accepts(Some(model)));
            let resolved = saved.as_ref().or(parent.route.as_ref());
            for managed in [true, false] {
                if let Some(head) = parent.lookup(lease, managed, resolved).await? {
                    parent.candidate = Some((head, managed));
                    break;
                }
            }
        }
        Ok(parent)
    }

    fn accepts(&self, current: Option<&ModelSelection>) -> bool {
        self.route.as_ref().is_none_or(|expected| {
            current.is_some_and(|actual| {
                actual.provider == expected.provider
                    && actual.model == expected.model
                    && (expected.reasoning_effort.is_none()
                        || actual.reasoning_effort == expected.reasoning_effort)
            })
        })
    }

    fn compatibility(
        &self,
        managed: bool,
        route: Option<&ModelSelection>,
    ) -> anyhow::Result<String> {
        let route = ParentContinuity::digest(&serde_json::to_vec(&route)?);
        Ok(format!("{}:{managed}:{route:02x?}", self.scope))
    }

    async fn lookup(
        &self,
        lease: &Conversation,
        managed: bool,
        route: Option<&ModelSelection>,
    ) -> anyhow::Result<Option<NativeCandidate>> {
        Ok(lease
            .native_candidate(
                self.backend.name().into(),
                self.compatibility(managed, route)?,
                self.through,
            )
            .await?)
    }

    pub(in crate::shared_session) fn restoring(&self) -> bool {
        self.candidate.is_some()
    }

    pub(in crate::shared_session) fn request(
        &self,
        lease: &Conversation,
        binding: e_runtime::Binding,
    ) -> e_runtime::LaunchRequest {
        e_runtime::LaunchRequest {
            binding,
            cwd: self.cwd.clone(),
            continuation: None,
            initial_route: self.route.clone(),
            execution: e_runtime::ExecutionBoundary::Native,
            policy: crate::permissions::registry::launch(self.backend, lease.id().as_str()),
            host_tools: Vec::new(),
            host_mcp: None,
            system_guidance: Vec::new(),
        }
    }

    pub(in crate::shared_session) fn continuity(&self) -> Option<ParentContinuity> {
        self.workspace.as_ref()?;
        Some(ParentContinuity {
            resume: self.candidate.as_ref().map(|(head, _)| {
                (
                    NativeContinuation {
                        backend: self.backend,
                        source_id: head.native.source_id.clone(),
                        resume_ref: head.native.resume_ref.clone(),
                    },
                    head.seal,
                )
            }),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::shared_session) async fn commit(
        self,
        lease: &Conversation,
        attached: &AttachedSession,
        current: Option<&ModelSelection>,
        native: Option<NativeContinuation>,
        shared_route: Option<String>,
        input: context::Input<'_>,
        managed: bool,
    ) -> anyhow::Result<(LiveTranscript, Option<String>)> {
        ensure!(
            !attached.id.is_empty()
                && attached.status == AgentStatus::Idle
                && (self.backend == BackendId::Claude || attached.protocol_version == Some(1))
                && attached
                    .workspace
                    .as_deref()
                    .is_some_and(|cwd| crate::worktrees::same_path(Path::new(cwd), &self.cwd)),
            "{} did not confirm an idle session in the requested workspace",
            self.backend.display_name()
        );
        ensure!(
            self.accepts(current),
            "{} did not confirm the requested model and effort",
            self.backend.display_name()
        );
        ensure!(
            native.as_ref().is_none_or(|n| n.backend == self.backend
                && n.source_id == attached.id
                && !n.resume_ref.is_empty()),
            "Unexpected native session identity"
        );
        ensure!(
            lease.watermark().await? == self.through && lease.unsettled(None).await?.is_empty(),
            "History changed during startup; nothing was sent"
        );
        if self.workspace.is_some() {
            ensure!(
                crate::permissions::current(lease.id().as_str()).effective() == self.permission
                    && workspace_identity(self.cwd.clone()).await == self.workspace,
                "Workspace or permissions changed during startup; nothing was sent"
            );
        }
        if let Some((expected, previous_tools)) = &self.candidate {
            ensure!(
                native
                    .as_ref()
                    .is_some_and(|n| n.source_id == expected.native.source_id
                        && n.resume_ref == expected.native.resume_ref),
                "Native restore did not confirm the requested identity; nothing was sent"
            );
            if *previous_tools != managed
                || self.lookup(lease, managed, current).await?.as_ref() != Some(expected)
            {
                return Err(StaleContinuation.into());
            }
        }
        let context = if self.restoring() {
            context::activation(lease, self.backend, true, self.through, input).await?
        } else {
            context::prepare_for(lease, self.backend, self.through, input, managed).await?
        };
        // The saved route contains the resolved model and effort, even when the
        // first launch used native defaults.
        let compatibility = self.compatibility(managed, current)?;
        LiveTranscript::attach_with_route(
            lease.clone(),
            self.backend,
            attached,
            native.filter(|_| self.workspace.is_some()),
            compatibility,
            self.candidate.map(|(head, _)| head.binding),
            context.map(ContextReference::new),
            shared_route,
        )
        .await
    }
}
