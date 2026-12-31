use std::path::{Path, PathBuf};

use anyhow::{ensure, Context};
use e_runtime::{
    agent::{AgentStatus, AttachedSession, ModelSelection},
    BackendId, Binding, HostMcpServer, NativeContinuation, RuntimeHandle,
};
use sha2::{Digest, Sha256};

use super::continuation::{unsafe_suffix, workspace_identity, StaleContinuation};
use crate::{
    backends::dsh::{self, continuation},
    live_transcript::{ContextReference, LiveTranscript},
    storage::{Conversation, NativeCandidate, Watermark},
};

pub(super) struct Plan {
    cwd: PathBuf,
    identity: Option<String>,
    watermark: Watermark,
    scope: Option<continuation::Scope>,
    permission: &'static str,
    reuse: Option<NativeCandidate>,
}

impl Plan {
    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        lease: &Conversation,
        cwd: &Path,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
        binding: Binding,
        host_mcp: HostMcpServer,
        prompts: crate::prompts::Inputs,
        fresh: bool,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let watermark = lease.watermark().await?;
        let cwd = tokio::fs::canonicalize(cwd)
            .await
            .context("Cannot resolve DSH workspace")?;
        let cwd = e_agent_adapter::path::native(&cwd).into_owned();
        ensure!(cwd.to_str().is_some(), "DSH ACP requires a UTF-8 workspace");
        let executable = executable.or_else(dsh::configured_executable);
        let permission = crate::permissions::current(lease.id().as_str())
            .effective()
            .name();
        let mut scope = None;
        let mut identity = None;
        let mut reuse = None;
        let worker = if let Some(located) = dsh::locate_executable(executable.clone()) {
            let instructions = prompts
                .compose(BackendId::Dsh, true)
                .map_err(anyhow::Error::msg)?;
            if !prompts.bot && !lease.temporary().await? {
                identity = workspace_identity(cwd.clone()).await;
            }
            if let Some(identity) = &identity {
                let digest: [u8; 32] = Sha256::digest(serde_json::to_vec(&(
                    lease.id().as_str(),
                    identity,
                    &host_mcp.name,
                    prompts.memory,
                    permission,
                    &instructions,
                ))?)
                .into();
                scope =
                    continuation::Scope::qualify(&located, &cwd, format!("{digest:02x?}")).await?;
                if let Some(scope) = scope.as_ref().filter(|_| !fresh) {
                    reuse = lease
                        .native_candidate(
                            BackendId::Dsh.name().into(),
                            scope.compatibility().into(),
                            watermark,
                        )
                        .await?
                        .filter(|candidate| {
                            candidate.native.source_id == candidate.native.resume_ref
                                && continuation::Scope::valid_id(&candidate.native.source_id)
                        });
                }
            }
            dsh::open_shared_dispatch(
                binding,
                cwd.clone(),
                located,
                route,
                host_mcp,
                instructions,
                scope.clone(),
                reuse.as_ref().map(candidate),
            )?
        } else {
            dsh::open_dispatch(
                binding,
                cwd.clone(),
                executable,
                route,
                Some(host_mcp),
                Some(prompts.for_backend(BackendId::Dsh)),
            )?
        };
        Ok((
            Self {
                cwd,
                identity,
                watermark,
                scope,
                permission,
                reuse,
            },
            worker,
        ))
    }

    pub async fn commit(
        self,
        lease: &Conversation,
        attached: &AttachedSession,
        shared_route: Option<String>,
        input: crate::history::context::Input<'_>,
        bridge: &crate::delegation::Bridge,
    ) -> anyhow::Result<(LiveTranscript, Option<String>)> {
        ensure!(
            !attached.id.is_empty()
                && attached.status == AgentStatus::Idle
                && attached.protocol_version == Some(1)
                && attached
                    .workspace
                    .as_deref()
                    .is_some_and(|cwd| crate::worktrees::same_path(Path::new(cwd), &self.cwd)),
            "DSH did not confirm an idle native session in the requested workspace"
        );
        ensure!(
            lease.watermark().await? == self.watermark && lease.unsettled(None).await?.is_empty(),
            "Source history or delivery changed during startup; nothing was sent"
        );
        let compatibility = self
            .scope
            .as_ref()
            .map_or("dsh-acp-v1", continuation::Scope::compatibility);
        let current = crate::permissions::current(lease.id().as_str())
            .effective()
            .name();
        ensure!(
            self.scope.is_none() || bridge.listed(),
            "DSH did not list the new application tools; no input was sent"
        );
        if let Some(expected) = &self.reuse {
            if attached.id != expected.native.source_id || current != self.permission {
                return Err(StaleContinuation.into());
            }
        } else {
            ensure!(
                self.scope.is_none() || current == self.permission,
                "DSH permission scope changed during startup; no input was sent"
            );
        }
        let after = self
            .reuse
            .as_ref()
            .map_or_else(Watermark::default, |saved| saved.covered);
        let context = match crate::history::context::prepare_for(
            lease,
            BackendId::Dsh,
            after,
            self.watermark,
            input,
            true,
        )
        .await
        {
            Err(error) if self.reuse.is_some() && unsafe_suffix(&error) => {
                return Err(anyhow::Error::new(error).context(StaleContinuation));
            }
            result => result?,
        };
        if let Some(expected) = &self.reuse {
            match self
                .scope
                .as_ref()
                .expect("qualified candidate")
                .confirm(&candidate(expected))
                .await
            {
                Ok(resident) => input
                    .check_resident(
                        BackendId::Dsh,
                        context.as_ref(),
                        resident,
                        continuation::MAX_COMBINED_BYTES,
                    )
                    .context(StaleContinuation)?,
                Err(continuation::Refusal::Stale) => return Err(StaleContinuation.into()),
                Err(continuation::Refusal::Unverified) => {
                    anyhow::bail!("DSH could not recheck native continuation; no input was sent")
                }
            }
            let actual = lease
                .native_candidate(
                    BackendId::Dsh.name().into(),
                    compatibility.into(),
                    self.watermark,
                )
                .await?;
            ensure!(
                actual.as_ref() == Some(expected)
                    && workspace_identity(self.cwd.clone()).await == self.identity
                    && crate::permissions::current(lease.id().as_str()).effective().name() == self.permission,
                "Source ownership, history or permission changed during DSH verification; no input was sent"
            );
        }
        let native =
            (self.scope.is_some() && continuation::Scope::valid_id(&attached.id)).then(|| {
                NativeContinuation {
                    backend: BackendId::Dsh,
                    source_id: attached.id.clone(),
                    resume_ref: attached.id.clone(),
                }
            });
        LiveTranscript::attach_with_route(
            lease.clone(),
            BackendId::Dsh,
            attached,
            native,
            compatibility.into(),
            self.reuse.map(|saved| saved.binding),
            context.map(ContextReference::new),
            shared_route,
        )
        .await
    }
}

fn candidate(saved: &NativeCandidate) -> continuation::Candidate {
    continuation::Candidate {
        session: saved.native.source_id.clone(),
        seal: saved.seal,
    }
}
