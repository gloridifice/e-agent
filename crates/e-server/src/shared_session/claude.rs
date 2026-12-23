use std::path::{Path, PathBuf};

use anyhow::ensure;
use e_runtime::{
    agent::{AgentStatus, AttachedSession, ModelSelection},
    BackendId, Binding, LaunchRequest, RuntimeHandle,
};

use crate::{
    backends::claude::ClaudeFactory,
    history,
    live_transcript::{ContextReference, LiveTranscript},
    storage::{Conversation, Watermark},
};

pub(super) struct Plan {
    cwd: PathBuf,
    route: Option<ModelSelection>,
    watermark: Watermark,
    pub(super) bridge: tokio::sync::oneshot::Receiver<Option<crate::delegation::Bridge>>,
}

impl Plan {
    pub async fn open(
        lease: &Conversation,
        cwd: &Path,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
        binding: Binding,
        guidance: crate::backends::Guidance,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let cwd = cwd.canonicalize()?;
        let watermark = lease.watermark().await?;
        let (parent, bridge) = super::parent_mcp(BackendId::Claude, guidance);
        let worker = ClaudeFactory { executable }.open_dispatch_with_parent(
            LaunchRequest {
                binding,
                cwd: cwd.clone(),
                continuation: None,
                initial_route: route.clone(),
                execution: e_runtime::ExecutionBoundary::Native,
                policy: crate::permissions::registry::launch(
                    BackendId::Claude,
                    lease.id().as_str(),
                ),
                host_tools: Vec::new(),
                host_mcp: None,
                system_guidance: Vec::new(),
            },
            Some((parent, crate::delegation::mcp_stdio::helper)),
        )?;
        Ok((
            Self {
                cwd,
                route,
                watermark,
                bridge,
            },
            worker,
        ))
    }

    pub async fn commit(
        self,
        lease: &Conversation,
        attached: &AttachedSession,
        current: Option<&ModelSelection>,
        shared_route: Option<String>,
        input: history::context::Input<'_>,
        retrieval: bool,
    ) -> anyhow::Result<(LiveTranscript, Option<String>)> {
        ensure!(
            attached.status == AgentStatus::Idle
                && attached
                    .workspace
                    .as_deref()
                    .is_some_and(|cwd| crate::worktrees::same_path(Path::new(cwd), &self.cwd)),
            "Claude Code did not confirm an idle binding in the requested workspace"
        );
        ensure!(
            self.route
                .as_ref()
                .is_none_or(|expected| current.is_some_and(|actual| expected.provider
                    == actual.provider
                    && expected.model == actual.model
                    && (expected.reasoning_effort.is_none()
                        || expected.reasoning_effort == actual.reasoning_effort))),
            "Claude Code did not confirm the requested model and effort"
        );
        ensure!(
            lease.watermark().await? == self.watermark && lease.unsettled(None).await?.is_empty(),
            "Source history or delivery changed during startup; nothing was sent"
        );
        let context = history::context::prepare_for(
            lease,
            BackendId::Claude,
            Watermark::default(),
            self.watermark,
            input,
            retrieval,
        )
        .await?
        .map(ContextReference::new);
        LiveTranscript::attach_with_route(
            lease.clone(),
            BackendId::Claude,
            attached,
            None,
            "claude-stream-json-fresh-v1".into(),
            None,
            context,
            shared_route,
        )
        .await
    }
}
