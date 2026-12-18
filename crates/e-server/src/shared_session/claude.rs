use std::path::{Path, PathBuf};

use anyhow::ensure;
use e_runtime::{
    agent::{AgentStatus, AttachedSession, ModelSelection},
    BackendId, Binding, LaunchRequest, RuntimeFactory, RuntimeHandle,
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
}

impl Plan {
    pub async fn open(
        lease: &Conversation,
        cwd: &Path,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
        binding: Binding,
        guidance: Vec<String>,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let cwd = cwd.canonicalize()?;
        let watermark = lease.watermark().await?;
        let worker = ClaudeFactory { executable }.open(LaunchRequest {
            binding,
            cwd: cwd.clone(),
            continuation: None,
            initial_route: route.clone(),
            execution: e_runtime::ExecutionBoundary::Native,
            policy: crate::permissions::registry::launch(BackendId::Claude, lease.id().as_str()),
            host_tools: Vec::new(),
            host_mcp: None,
            system_guidance: guidance,
        })?;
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
        shared_route: Option<String>,
        input: history::context::Input<'_>,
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
                .is_none_or(|expected| Some(expected) == current),
            "Claude Code did not confirm the requested model"
        );
        ensure!(
            lease.watermark().await? == self.watermark && lease.unsettled(None).await?.is_empty(),
            "Source history or delivery changed during startup; nothing was sent"
        );
        let context = history::context::prepare(
            lease,
            BackendId::Claude,
            Watermark::default(),
            self.watermark,
            input,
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
