use std::path::{Path, PathBuf};

use anyhow::{ensure, Context};
use e_runtime::{
    agent::{AgentStatus, AttachedSession, ModelSelection, TimelineFact, TimelineRecord},
    BackendId, Binding, HostMcpServer, LaunchRequest, NativeContinuation, RuntimeHandle,
};
use sha2::{Digest, Sha256};

use super::continuation::{unsafe_suffix, workspace_identity, StaleContinuation};
use crate::{
    backends::codex::{
        CodexFactory, CodexPermissions, ContinuationCheck, MAX_CONTINUATION_CONTEXT_BYTES,
    },
    history,
    live_transcript::{ContextReference, LiveTranscript},
    storage::{Conversation, NativeCandidate, Watermark},
};

pub(super) fn observed_collaboration(event: &e_runtime::RuntimeEventKind) -> bool {
    use e_runtime::{
        agent::{TimelineEvent, ToolCapability},
        AgentEvent, RuntimeEventKind,
    };
    let collaboration = |record: &TimelineRecord| {
        let fact = match &record.fact {
            TimelineFact::ToolSnapshot { fact, .. } => fact.as_ref(),
            fact => fact,
        };
        matches!(fact, TimelineFact::ToolCall(tool) if matches!(&tool.capability,
            ToolCapability::Custom { namespace, name } if namespace == "codex" && name == "collaboration"))
    };
    match event {
        RuntimeEventKind::NativeCollaboration => true,
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Snapshot {
            records, ..
        })) => records.iter().any(collaboration),
        RuntimeEventKind::Agent(AgentEvent::Timeline(TimelineEvent::Append(record))) => {
            collaboration(record)
        }
        _ => false,
    }
}

pub(super) struct Plan {
    cwd: PathBuf,
    compatibility: String,
    pub route: Option<ModelSelection>,
    watermark: Watermark,
    reuse: Option<NativeCandidate>,
    commit_check: Option<ContinuationCheck>,
    permissions: CodexPermissions,
    level: e_runtime::PermissionLevel,
    workspace_identity: Option<String>,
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
        let permanent = !prompts.bot && !lease.temporary().await?;
        let system_guidance = prompts
            .compose(BackendId::Codex, true)
            .map_err(anyhow::Error::msg)?;
        let cwd = cwd.canonicalize()?;
        let executable =
            executable.or_else(|| std::env::var_os("EAGENT_CODEX_EXECUTABLE").map(PathBuf::from));
        ensure!(
            executable
                .as_ref()
                .is_none_or(|path| e_runtime::platform::is_executable(path)
                    && (!cfg!(windows)
                        || path
                            .extension()
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe")))),
            "Configure an absolute native Codex executable path"
        );
        let resolved = executable.clone().or_else(CodexFactory::locate_executable);
        let native_executable = resolved.as_ref().and_then(|path| path.canonicalize().ok());
        let workspace_identity = if permanent && native_executable.is_some() {
            workspace_identity(cwd.clone()).await
        } else {
            None
        };
        let qualified = workspace_identity.is_some();
        let permissions = crate::permissions::Policy::session(lease.id().as_str()).snapshot();
        let level = permissions.level();
        let scope = serde_json::json!([
            "codex-paginated-text-v1",
            lease.id().as_str(),
            &cwd,
            native_executable,
            &workspace_identity,
            "managed-native-parent",
            level.name(),
            prompts.memory,
            &host_mcp.name,
            &system_guidance,
        ]);
        let digest: [u8; 32] = Sha256::digest(serde_json::to_vec(&scope)?).into();
        let compatibility = format!("codex-paginated-text-v1:{digest:02x?}");
        let watermark = lease.watermark().await?;
        let reuse = if fresh || !qualified {
            None
        } else {
            lease
                .native_candidate(
                    BackendId::Codex.name().into(),
                    compatibility.clone(),
                    watermark,
                )
                .await?
                .filter(|candidate| candidate.native.resume_ref == candidate.native.source_id)
        };
        let commit_check = reuse.as_ref().map(|_| ContinuationCheck::default());
        let mut factory = resolved
            .map(CodexFactory::new)
            .unwrap_or_default()
            .with_approval_review()
            .with_shared_steering();
        if qualified {
            factory = factory.with_shared_context(
                digest,
                reuse.as_ref().map(|candidate| candidate.seal),
                commit_check.clone(),
            );
        }
        let worker = factory.open_dispatch_managed(
            LaunchRequest {
                binding,
                cwd: cwd.clone(),
                continuation: reuse.as_ref().map(|candidate| NativeContinuation {
                    backend: BackendId::Codex,
                    source_id: candidate.native.source_id.clone(),
                    resume_ref: candidate.native.resume_ref.clone(),
                }),
                initial_route: route.clone(),
                execution: e_runtime::ExecutionBoundary::Native,
                policy: e_runtime::LaunchPolicy::NativeDefault,
                host_tools: Vec::new(),
                host_mcp: Some(host_mcp),
                system_guidance,
            },
            permissions.clone(),
        )?;
        Ok((
            Self {
                cwd,
                compatibility,
                route,
                watermark,
                reuse,
                commit_check,
                permissions,
                level,
                workspace_identity,
            },
            worker,
        ))
    }

    pub fn validate_snapshot(
        &self,
        records: &[TimelineRecord],
        truncated: bool,
    ) -> anyhow::Result<()> {
        ensure!(
            !truncated
                && !records.iter().any(|record| matches!(
                    record.fact,
                    TimelineFact::UserMessage { .. }
                        | TimelineFact::AssistantMessage { .. }
                        | TimelineFact::ToolCall(_)
                        | TimelineFact::ToolResult { .. }
                )),
            "Native startup did not confirm a fresh session; nothing was sent"
        );
        Ok(())
    }

    pub async fn commit(
        self,
        lease: &Conversation,
        attached: &AttachedSession,
        current: Option<&ModelSelection>,
        continuation: Option<NativeContinuation>,
        shared_route: Option<String>,
        input: history::context::Input<'_>,
    ) -> anyhow::Result<(LiveTranscript, Option<String>)> {
        let cwd = Path::new(
            attached
                .workspace
                .as_deref()
                .context("Missing native workspace on readiness")?,
        );
        ensure!(
            attached.status == AgentStatus::Idle && crate::worktrees::same_path(cwd, &self.cwd),
            "Native startup did not confirm an idle session in the requested workspace"
        );
        ensure!(
            self.route
                .as_ref()
                .is_none_or(|expected| current.is_some_and(|actual| actual.provider
                    == expected.provider
                    && actual.model == expected.model
                    && (expected.reasoning_effort.is_none()
                        || expected.reasoning_effort == actual.reasoning_effort))),
            "Native startup did not confirm the requested model and effort"
        );
        let native = continuation.context("Missing persisted Codex continuation")?;
        ensure!(
            native.backend == BackendId::Codex
                && native.source_id == attached.id
                && native.source_id == native.resume_ref,
            "Native continuation does not match the verified attachment"
        );
        ensure!(
            self.permissions.level() == self.level,
            "Codex permissions changed during startup; nothing was sent"
        );
        ensure!(
            lease.watermark().await? == self.watermark && lease.unsettled(None).await?.is_empty(),
            "Source history or delivery changed during startup; nothing was sent"
        );
        let after = self
            .reuse
            .as_ref()
            .map_or(Watermark::default(), |candidate| candidate.covered);
        let context = match history::context::prepare_for(
            lease,
            BackendId::Codex,
            after,
            self.watermark,
            input,
            true,
        )
        .await
        {
            Ok(context) => context,
            Err(error) if self.reuse.is_some() && unsafe_suffix(&error) => {
                return Err(anyhow::Error::new(error).context(StaleContinuation));
            }
            Err(error) => return Err(error.into()),
        };
        if let (Some(check), Some(candidate)) = (&self.commit_check, &self.reuse) {
            let Some(resident) = check.recheck().await? else {
                return Err(StaleContinuation.into());
            };
            input
                .check_resident(
                    BackendId::Codex,
                    context.as_ref(),
                    resident,
                    MAX_CONTINUATION_CONTEXT_BYTES,
                )
                .context(StaleContinuation)?;
            if workspace_identity(self.cwd.clone()).await != self.workspace_identity {
                return Err(StaleContinuation.into());
            }
            ensure!(
                self.permissions.level() == self.level
                    && lease.watermark().await? == self.watermark,
                "Source history or permissions changed during startup; nothing was sent"
            );
            let current = lease
                .native_candidate(
                    BackendId::Codex.name().into(),
                    self.compatibility.clone(),
                    self.watermark,
                )
                .await?;
            if candidate.native.source_id != native.source_id || current.as_ref() != Some(candidate)
            {
                return Err(StaleContinuation.into());
            }
        }
        let context = context.map(ContextReference::new);
        LiveTranscript::attach_with_route(
            lease.clone(),
            BackendId::Codex,
            attached,
            Some(native),
            self.compatibility,
            self.reuse.map(|candidate| candidate.binding),
            context,
            shared_route,
        )
        .await
    }
}
