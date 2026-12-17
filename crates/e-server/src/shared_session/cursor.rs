use std::path::{Path, PathBuf};

use anyhow::ensure;
use e_runtime::{
    agent::{AgentStatus, AttachedSession, ModelSelection},
    BackendId, Binding, LaunchRequest, RuntimeError, RuntimeErrorKind, RuntimeHandle,
};

pub(super) use crate::backends::cursor::TrustProof;

use crate::{
    backends::cursor::{self, Retry},
    history,
    live_transcript::{ContextReference, LiveTranscript},
    storage::{Conversation, Watermark},
};

pub(super) struct Plan {
    cwd: PathBuf,
    route: Option<ModelSelection>,
    watermark: Watermark,
    review: tokio::sync::oneshot::Receiver<Retry>,
    retry: Option<Retry>,
}

impl Plan {
    pub async fn open(
        lease: &Conversation,
        cwd: &Path,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
        binding: Binding,
        previous_workspace: bool,
        desktop_guidance: Option<&str>,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let cwd = cwd.canonicalize()?;
        let watermark = lease.watermark().await?;
        let mut guidance = vec!["In user-facing replies, prefer inline Markdown links for local files and web URLs. Use the exact filename as the label and the file path alone as its destination, without line or column suffixes. Put line/column descriptions outside the link.".into()];
        guidance.extend(desktop_guidance.map(str::to_owned));
        if previous_workspace {
            guidance.push("This conversation has switched worktrees. Its current working directory is authoritative. Verify historical file references against the current checkout before acting.".into());
        }
        let (worker, review) = cursor::open(
            executable,
            LaunchRequest {
                binding,
                cwd: cwd.clone(),
                continuation: None,
                initial_route: route.clone(),
                policy: crate::permissions::launch(BackendId::Cursor),
                host_tools: Vec::new(),
                host_mcp: None,
                system_guidance: guidance,
            },
        )?;
        Ok((
            Self {
                cwd,
                route,
                watermark,
                review,
                retry: None,
            },
            worker,
        ))
    }

    pub fn review_trust(&mut self) -> anyhow::Result<String> {
        let retry = self
            .review
            .try_recv()
            .map_err(|_| anyhow::anyhow!("Cursor workspace trust evidence is unavailable"))?;
        let workspace = retry.workspace();
        self.retry = Some(retry);
        Ok(workspace)
    }

    pub async fn trust(&mut self, cwd: &Path) -> Result<TrustProof, RuntimeError> {
        let retry = self.retry.take().ok_or_else(|| {
            RuntimeError::new(
                RuntimeErrorKind::Rejected,
                "Cursor workspace trust is no longer pending",
            )
        })?;
        retry.start(cwd).await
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
                && attached.protocol_version == Some(1)
                && attached
                    .workspace
                    .as_deref()
                    .is_some_and(|cwd| crate::worktrees::same_path(Path::new(cwd), &self.cwd)),
            "Cursor did not confirm a fresh ACP v1 binding in the requested workspace"
        );
        ensure!(
            self.route
                .as_ref()
                .is_none_or(|route| Some(route) == current),
            "Cursor did not confirm the requested model"
        );
        ensure!(
            lease.watermark().await? == self.watermark && lease.unsettled(None).await?.is_empty(),
            "Source history or delivery changed during startup; nothing was sent"
        );
        let context = history::context::prepare(
            lease,
            BackendId::Cursor,
            Watermark::default(),
            self.watermark,
            input,
        )
        .await?
        .map(ContextReference::new);
        LiveTranscript::attach_with_route(
            lease.clone(),
            BackendId::Cursor,
            attached,
            None,
            "cursor-shared-fresh-v1".into(),
            None,
            context,
            shared_route,
        )
        .await
    }
}
