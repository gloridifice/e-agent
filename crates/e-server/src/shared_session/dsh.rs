use std::path::{Path, PathBuf};

use anyhow::ensure;
use e_runtime::{
    agent::{AgentStatus, AttachedSession, ModelSelection},
    BackendId, Binding, HostMcpServer, RuntimeHandle,
};

use crate::{
    backends::dsh,
    live_transcript::{ContextReference, LiveTranscript},
    storage::{Conversation, Watermark},
};

pub(super) struct Plan {
    cwd: PathBuf,
    watermark: Watermark,
}

impl Plan {
    pub async fn open(
        lease: &Conversation,
        cwd: &Path,
        executable: Option<PathBuf>,
        route: Option<ModelSelection>,
        binding: Binding,
        host_mcp: HostMcpServer,
        prompts: crate::prompts::Inputs,
    ) -> anyhow::Result<(Self, RuntimeHandle)> {
        let watermark = lease.watermark().await?;
        ensure!(cwd.to_str().is_some(), "DSH ACP requires a UTF-8 workspace");
        let worker = dsh::open_dispatch(
            binding,
            cwd.to_owned(),
            executable.or_else(dsh::configured_executable),
            route,
            Some(host_mcp),
            Some(prompts.for_backend(BackendId::Dsh)),
        )?;
        Ok((
            Self {
                cwd: cwd.into(),
                watermark,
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
        let context = crate::history::context::prepare_for(
            lease,
            BackendId::Dsh,
            Watermark::default(),
            self.watermark,
            input,
            true,
        )
        .await?
        .map(ContextReference::new);
        LiveTranscript::attach_with_route(
            lease.clone(),
            BackendId::Dsh,
            attached,
            None,
            "dsh-acp-v1".into(),
            None,
            context,
            shared_route,
        )
        .await
    }
}
