use std::path::{Path, PathBuf};

use anyhow::ensure;
use e_runtime::{
    agent::{AgentStatus, AttachedSession, ModelSelection},
    delegation_guidance::parent_orchestration_sections,
    BackendId, Binding, HostMcpServer, LaunchPolicy, NativeContinuation, RuntimeHandle,
};

use crate::{
    delegation::NativeLaunch,
    history,
    live_transcript::{ContextReference, LiveTranscript},
    storage::{Conversation, Watermark},
};

pub(super) struct Plan {
    cwd: PathBuf,
    route: Option<ModelSelection>,
    watermark: Watermark,
}

impl Plan {
    #[allow(clippy::too_many_arguments)]
    pub async fn open(
        lease: &Conversation,
        cwd: &Path,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
        binding: Binding,
        previous_workspace: bool,
        host_mcp: HostMcpServer,
        delegation: bool,
        chart_guidance: Option<&str>,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let cwd = cwd.canonicalize()?;
        let watermark = lease.watermark().await?;
        let mut launch = NativeLaunch::defaults(BackendId::Antigravity, cwd.clone());
        if executable.is_some() {
            launch = launch.with_executable(executable);
        }
        let mut guidance = if delegation {
            parent_orchestration_sections(None)
        } else {
            vec!["In user-facing replies, prefer inline Markdown links for local files and web URLs. Use the exact filename as the label and the file path alone as its destination, without line or column suffixes. Put line/column descriptions outside the link.".into()]
        };
        guidance.push(history::context::GUIDANCE.into());
        guidance.extend(chart_guidance.map(str::to_owned));
        if previous_workspace {
            guidance.push("This conversation has switched worktrees. Its current working directory is authoritative. Verify historical file references against the current checkout before acting.".into());
        }
        let worker = launch.open(
            binding,
            None,
            route.clone(),
            if delegation {
                LaunchPolicy::NativeDefault
            } else {
                LaunchPolicy::FullAccess
            },
            Some(host_mcp),
            guidance,
        )?;
        Ok((
            Self {
                cwd,
                route,
                watermark,
            },
            worker,
        ))
    }

    pub async fn commit(
        self,
        lease: &Conversation,
        attached: &AttachedSession,
        current: Option<&ModelSelection>,
        continuation: Option<NativeContinuation>,
        shared_route: Option<String>,
        input: &str,
    ) -> anyhow::Result<(LiveTranscript, Option<String>)> {
        ensure!(
            attached.status == AgentStatus::Idle
                && attached.protocol_version == Some(1)
                && attached
                    .workspace
                    .as_deref()
                    .is_some_and(|cwd| crate::worktrees::same_path(Path::new(cwd), &self.cwd)),
            "Antigravity did not confirm a fresh ACP v1 session in the requested workspace"
        );
        ensure!(
            self.route
                .as_ref()
                .is_none_or(|expected| current.is_some_and(|actual| actual.provider
                    == expected.provider
                    && actual.model == expected.model
                    && (expected.reasoning_effort.is_none()
                        || expected.reasoning_effort == actual.reasoning_effort))),
            "Antigravity did not confirm the requested model and effort"
        );
        ensure!(
            continuation.is_none_or(|candidate| candidate.backend == BackendId::Antigravity
                && candidate.resume_ref == attached.id
                && candidate.source_id == attached.id),
            "Antigravity continuation candidate does not match the fresh session"
        );
        ensure!(
            lease.watermark().await? == self.watermark && lease.unsettled(None).await?.is_empty(),
            "Source history or delivery changed during startup; nothing was sent"
        );
        let context = history::context::prepare(
            lease,
            BackendId::Antigravity,
            Watermark::default(),
            self.watermark,
            input,
        )
        .await?
        .map(ContextReference::new);
        LiveTranscript::attach_with_route(
            lease.clone(),
            BackendId::Antigravity,
            attached,
            None,
            "antigravity-shared-fresh-v1".into(),
            None,
            context,
            shared_route,
        )
        .await
    }
}
